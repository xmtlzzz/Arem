#Requires -Version 5.1
# Optional Windows packaging experiment. Only edit disposable copies of two
# pinned dependency manifests. Never edit the working tree or Cargo's cache.
[CmdletBinding()]
param([switch]$Offline, [switch]$Test, [string]$OutputDir)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$oldTarget = $env:CARGO_TARGET_DIR
$encoding = [Text.UTF8Encoding]::new($false)
Push-Location $root
try {
    $opts = @('--locked','--format-version','1','--filter-platform','x86_64-pc-windows-msvc')
    if ($Offline) { $opts += '--offline' }
    $meta = cargo metadata @opts | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
    $env:CARGO_TARGET_DIR = $meta.target_directory
    $stage = Join-Path $meta.target_directory ('lean-' + [guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory $stage
    foreach ($name in 'Cargo.toml','Cargo.lock','rust-toolchain.toml','crates','docs','scripts','assets','examples','LICENSE') {
        Copy-Item -LiteralPath (Join-Path $root $name) -Destination $stage -Recurse
    }
    $patch = @('', '[patch.crates-io]')
    foreach ($name in 'gpui-pre','gpui-pre-windows') {
        $pkg = @($meta.packages | Where-Object { $_.name -eq $name })
        if ($pkg.Count -ne 1 -or $pkg[0].version -ne '0.3.16') { throw "Review updated $name image features before packaging" }
        $dir = Join-Path $stage $name
        Copy-Item -LiteralPath (Split-Path $pkg[0].manifest_path) -Destination $dir -Recurse
        $file = Join-Path $dir 'Cargo.toml'
        $source = [IO.File]::ReadAllText($file)
        $features = [regex]'(?ms)(^\[[^\]\r\n]*dependencies\.image\]\r?\nversion = "0\.25\.1"\r?\nfeatures = \[).*?(\]\r?\ndefault-features = false)'
        if ($features.Matches($source).Count -ne 1) { throw "Unexpected $name manifest" }
        [IO.File]::WriteAllText($file, $features.Replace($source, '$1"bmp","gif","ico","jpeg","png","webp"$2'), $encoding)
        $patch += "$name = { path = '$name' }"
    }
    [IO.File]::AppendAllLines((Join-Path $stage 'Cargo.toml'), [string[]]$patch, $encoding)
    Set-Location $stage
    # Re-resolve only the disposable lock. Never silently update another dependency.
    $after = cargo metadata --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Could not resolve trimmed manifests' }
    $allowed = @{}
    foreach ($pkg in $meta.packages) { $allowed[$pkg.id] = $true }
    foreach ($pkg in $after.packages) {
        if ($pkg.source -and !$allowed.ContainsKey($pkg.id)) { throw "Unexpected new dependency $($pkg.id)" }
    }
    $deps = cargo tree --locked --offline -p arem-app --prefix none -e normal
    if ($LASTEXITCODE -or ($deps -match '^(exr|tiff) v')) { throw 'Unused decoders still enabled' }
    $runtimeDeps = cargo tree --locked --offline -p arem-runtime --prefix none -e normal
    if ($LASTEXITCODE -or ($runtimeDeps -match '(?m)^gpui([-\s]|$)')) {
        throw 'GPUI remains in the arem-runtime dependency tree'
    }
    if ($Test) { & ./scripts/test-background.ps1 -Offline }
    $leanOut = if ($OutputDir) { $OutputDir } else { Join-Path $meta.target_directory 'dist-lean' }
    & ./scripts/package-windows.ps1 -Offline -OutputDir $leanOut
    try {
        $leanAcl = (& icacls.exe $leanOut 2>$null | Out-String)
        if ($LASTEXITCODE -eq 0 -and $leanAcl -match 'Low Mandatory Level') {
            Write-Warning ("'$leanOut' has Windows Low Integrity Level; binaries launched directly from it cannot write %APPDATA%\Arem. For local testing, pass -OutputDir or set CARGO_TARGET_DIR to a normal folder.")
        }
    } catch {}
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $oldTarget
}
