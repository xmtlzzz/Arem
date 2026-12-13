[CmdletBinding()]
param([switch] $Offline)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $options = @('--locked')
    if ($Offline) { $options += '--offline' }
    $hostTarget = (rustc -vV | Select-String '^host: ').Line -replace '^host: ', ''
    if ($hostTarget -ne 'x86_64-pc-windows-msvc') { throw "Expected an x64 Windows MSVC host, got $hostTarget" }
    $metadata = cargo metadata --no-deps --format-version 1 @options | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cannot read workspace metadata' }
    $version = ($metadata.packages | Where-Object name -eq 'arem-app').version
    if (!$version) { throw 'Cannot determine Arem version' }
    if (($metadata.packages | Where-Object name -eq 'arem-hook').version -ne $version) {
        throw 'The app and hook must use the same version'
    }
    # Keep developer paths out of panic locations embedded by rustc.
    if ($env:RUSTFLAGS -and !$previousFlags) {
        throw 'Use CARGO_ENCODED_RUSTFLAGS instead of RUSTFLAGS when packaging'
    }
    $flags = @()
    if ($previousFlags) { $flags += $previousFlags }
    $flags += "--remap-path-prefix=$env:USERPROFILE=/home/builder"
    $flags += "--remap-path-prefix=$root=/src/arem"
    $flags += "--remap-path-prefix=$($metadata.target_directory)=/build"
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --workspace --profile dist @options
    if ($LASTEXITCODE) { throw 'Distribution build failed' }

    $out = Join-Path $metadata.target_directory 'dist'
    $name = "Arem-$version-windows-x64"
    $archive = Join-Path $out "$name.zip"
    $staging = Join-Path $out ("staging-" + [guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $staging
    # Only ship a matching pair from this build. Never package a working folder.
    $files = @('arem-app.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md', 'Update-Arem.ps1')
    foreach ($file in $files) {
        $source = switch ($file) {
            'LICENSE' { Join-Path $root 'LICENSE' }
            'PORTABLE.md' { Join-Path $root 'docs\PORTABLE.md' }
            'Update-Arem.ps1' { Join-Path $PSScriptRoot $file }
            default { Join-Path $out $file }
        }
        if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing $file" }
        if ($file -match '\.(exe|dll)$') {
            $bytes = [IO.File]::ReadAllBytes($source)
            if ([Text.Encoding]::UTF8.GetString($bytes).IndexOf($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "Unmapped user profile in $file"
            }
            $header = [BitConverter]::ToInt32($bytes, 60)
            if ([BitConverter]::ToUInt32($bytes, $header) -ne 0x4550 -or [BitConverter]::ToUInt16($bytes, ($header+4)) -ne 0x8664) {
                throw "Expected an x64 PE file for $file"
            }
        }
        Copy-Item -LiteralPath $source -Destination $staging
    }
    Set-Content -LiteralPath (Join-Path $staging 'AREM-VERSION.txt') -Value $version -Encoding ascii
    $files += 'AREM-VERSION.txt'
    $manifest = foreach ($file in $files) {
        $digest = (Get-FileHash -LiteralPath (Join-Path $staging $file) -Algorithm SHA256).Hash
        "$digest  $file"
    }
    Set-Content -LiteralPath (Join-Path $staging 'SHA256SUMS.txt') -Value $manifest -Encoding ascii
    $entries = Get-ChildItem -LiteralPath $staging -File
    # Standard ZIP/Deflate. .NET Framework (Windows PowerShell 5.1) exposes
    # Optimal, while recent PowerShell builds also support SmallestSize.
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $compression = [IO.Compression.CompressionLevel]::Optimal
    if ('SmallestSize' -in [Enum]::GetNames([IO.Compression.CompressionLevel])) {
        $compression = [IO.Compression.CompressionLevel]::SmallestSize
    }
    $stream = [IO.File]::Open($archive, 'Create', 'Write', 'None')
    try {
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($entry in $entries) {
                $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $zip, $entry.FullName, $entry.Name, $compression)
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
    $verify = Join-Path $staging 'Verify from path with spaces'
    Expand-Archive -LiteralPath $archive -DestinationPath $verify
    if (@(Get-ChildItem -LiteralPath $verify -Recurse -File).Count -ne $entries.Count) { throw 'Archive contents mismatch' }
    foreach ($entry in $entries) {
        $copy = Join-Path $verify $entry.Name
        if ((Get-FileHash -LiteralPath $copy).Hash -ne (Get-FileHash -LiteralPath $entry.FullName).Hash) {
            throw "Checksum mismatch for $($entry.Name)"
        }
    }
    # Validate the extracted executable without touching a running Studio or its settings.
    $probe = Join-Path $verify 'config.toml'
    $imports = Join-Path $verify 'imports'
    $null = New-Item -ItemType Directory -Path $imports
    $example = Join-Path $imports 'batch-copy.toml'
    Copy-Item -LiteralPath (Join-Path $root 'examples\batch-copy.toml') -Destination $example
    foreach ($case in @(
        @{ File = 'batch-copy.toml'; Expected = 0 }
        @{ File = 'missing.toml'; Expected = 1 }
    )) {
        Set-Content -LiteralPath $probe -Value "imports = [{ file = '$($case.File)' }]" -Encoding ascii
        $proc = Start-Process -FilePath (Join-Path $verify 'arem-app.exe') -WindowStyle Hidden -PassThru -Wait -ArgumentList @('--check-config', ('"' + $probe + '"'))
        if ($proc.ExitCode -ne $case.Expected) { throw "Configuration probe $($case.File) returned $($proc.ExitCode)" }
    }
    Remove-Item -LiteralPath $probe, $example
    [IO.Directory]::Delete($imports)
    $checksum = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    Set-Content -LiteralPath "$archive.sha256" -Value "$checksum  $name.zip" -Encoding ascii
    & (Join-Path $PSScriptRoot 'Update-Arem.ps1') -InstallDir $verify -Package $archive -VerifyOnly | Out-Null
    Write-Output "$checksum  $archive"
    # Delete only the known verified staging files and their now-empty folders.
    foreach ($entry in $entries) {
        Remove-Item -LiteralPath (Join-Path $verify $entry.Name)
        Remove-Item -LiteralPath $entry.FullName
    }
    [IO.Directory]::Delete($verify)
    [IO.Directory]::Delete($staging)
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    Pop-Location
}
