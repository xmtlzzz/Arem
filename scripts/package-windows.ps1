[CmdletBinding()]
param([switch] $Offline, [string] $OutputDir = '')

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS

function Get-PeImageInfo([string] $Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 64) { throw "Truncated PE file: $Path" }
    if ([BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) { throw "Missing MZ header: $Path" }
    $header = [BitConverter]::ToInt32($bytes, 60)
    if ($header -lt 0 -or ($header + 24) -gt $bytes.Length) { throw "Truncated PE header: $Path" }
    if ([BitConverter]::ToUInt32($bytes, $header) -ne 0x4550) { throw "Missing PE signature: $Path" }
    if ([BitConverter]::ToUInt16($bytes, $header + 4) -ne 0x8664) {
        throw "Expected an x64 PE file for $Path"
    }
    $optional = $header + 24
    if (($optional + 2) -gt $bytes.Length) { throw "Truncated optional header: $Path" }
    if ([BitConverter]::ToUInt16($bytes, $optional) -ne 0x20B) {
        throw "Expected a PE32+ image for $Path"
    }
    $sectionCount = [BitConverter]::ToUInt16($bytes, $header + 6)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $header + 20)
    $table = $optional + $optionalSize
    $sections = @()
    for ($i = 0; $i -lt $sectionCount; $i++) {
        $offset = $table + ($i * 40)
        if (($offset + 40) -gt $bytes.Length) { throw "Truncated section table: $Path" }
        $sections += [pscustomobject]@{
            VirtualAddress = [BitConverter]::ToUInt32($bytes, $offset + 12)
            VirtualSize = [BitConverter]::ToUInt32($bytes, $offset + 8)
            RawSize = [BitConverter]::ToUInt32($bytes, $offset + 16)
            RawPointer = [BitConverter]::ToUInt32($bytes, $offset + 20)
        }
    }
    [pscustomobject]@{ Path = $Path; Bytes = $bytes; Optional = $optional; Sections = $sections }
}

function Get-PeFileOffset($Image, [uint32] $Rva) {
    foreach ($section in $Image.Sections) {
        $span = [Math]::Max([int64] $section.VirtualSize, [int64] $section.RawSize)
        if ($Rva -ge $section.VirtualAddress -and [int64] $Rva -lt ([int64] $section.VirtualAddress + $span)) {
            $delta = [int64] $Rva - [int64] $section.VirtualAddress
            if ($delta -ge [int64] $section.RawSize) {
                throw "RVA $Rva is not backed by file data in $($Image.Path)"
            }
            $fileOffset = [int64] $section.RawPointer + $delta
            if ($fileOffset -lt 0 -or $fileOffset -ge $Image.Bytes.Length) {
                throw "RVA $Rva points outside $($Image.Path)"
            }
            return [int] $fileOffset
        }
    }
    throw "RVA $Rva is outside the PE sections of $($Image.Path)"
}

function Read-PeAscii($Image, [uint32] $Rva) {
    $offset = Get-PeFileOffset $Image $Rva
    $builder = [Text.StringBuilder]::new()
    for ($i = 0; $i -lt 512; $i++) {
        $at = $offset + $i
        if ($at -ge $Image.Bytes.Length) { throw "Truncated import name in $($Image.Path)" }
        $value = $Image.Bytes[$at]
        if ($value -eq 0) { return $builder.ToString() }
        $null = $builder.Append([char] $value)
    }
    throw "Unterminated import name in $($Image.Path)"
}

function Get-PeImports([string] $Path) {
    $image = Get-PeImageInfo $Path
    $bytes = $image.Bytes
    if (($image.Optional + 128) -gt $bytes.Length) { throw "Truncated data directories: $Path" }
    # PE32+ data directory 1 is the static import table.
    $importRva = [BitConverter]::ToUInt32($bytes, $image.Optional + 120)
    if ($importRva -eq 0) { return @() }
    $offset = Get-PeFileOffset $image $importRva
    $names = @()
    for ($i = 0; $i -lt 4096; $i++) {
        $descriptor = $offset + ($i * 20)
        if (($descriptor + 20) -gt $bytes.Length) { throw "Truncated import table in $Path" }
        $originalFirstThunk = [BitConverter]::ToUInt32($bytes, $descriptor)
        $nameRva = [BitConverter]::ToUInt32($bytes, $descriptor + 12)
        $firstThunk = [BitConverter]::ToUInt32($bytes, $descriptor + 16)
        if ($originalFirstThunk -eq 0 -and $nameRva -eq 0 -and $firstThunk -eq 0) {
            return $names
        }
        if ($nameRva -eq 0) { throw "Invalid import descriptor in $Path" }
        $names += Read-PeAscii $image $nameRva
    }
    throw "Unterminated import table in $Path"
}

try {
    $options = @('--locked')
    if ($Offline) { $options += '--offline' }
    $hostTarget = (rustc -vV | Select-String '^host: ').Line -replace '^host: ', ''
    if ($hostTarget -ne 'x86_64-pc-windows-msvc') { throw "Expected an x64 Windows MSVC host, got $hostTarget" }
    $metadata = cargo metadata --no-deps --format-version 1 @options | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cannot read workspace metadata' }
    $versions = @{}
    foreach ($packageName in @('arem-app', 'arem-runtime', 'arem-hook')) {
        $package = @($metadata.packages | Where-Object { $_.name -eq $packageName })
        if ($package.Count -ne 1) { throw "Cannot find $packageName in workspace metadata" }
        $versions[$packageName] = $package[0].version
    }
    $version = $versions['arem-app']
    if ($versions['arem-runtime'] -ne $version -or $versions['arem-hook'] -ne $version) {
        throw 'arem-app, arem-runtime, and arem-hook must use the same version'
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
    # A sandboxed/Low-IL repository can make Cargo outputs inherit Low Mandatory
    # Level. That only affects local execution; ZIP extraction strips the SACL.
    try {
        $outAcl = (& icacls.exe (Join-Path $out 'arem-app.exe') 2>$null | Out-String)
        if ($LASTEXITCODE -eq 0 -and $outAcl -match 'Low Mandatory Level') {
            Write-Warning ("Local binaries under '$out' inherited Windows Low Integrity Level. Launching them directly from '$out' blocks writes to %APPDATA%\Arem. The packaged ZIP is unaffected when extracted to a normal folder. For local testing, set `$env:CARGO_TARGET_DIR to a normal folder or use scripts/dev-studio.ps1.")
        }
    } catch {}
    $output = $out
    if ($OutputDir) {
        $output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
    }
    if (!(Test-Path -LiteralPath $output)) {
        $null = New-Item -ItemType Directory -Path $output
    }
    if ((Get-Item -LiteralPath $output) -isnot [IO.DirectoryInfo]) {
        throw "Package output is not a directory: $output"
    }
    $name = "Arem-$version-windows-x64"
    $archive = Join-Path $output "$name.zip"
    $staging = Join-Path $output ("staging-" + [guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $staging
    # Only ship the matching trio from this build. Never package a working folder.
    $files = @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md', 'Update-Arem.ps1')
    foreach ($file in $files) {
        $source = switch ($file) {
            'LICENSE' { Join-Path $root 'LICENSE' }
            'PORTABLE.md' { Join-Path $root 'docs\PORTABLE.md' }
            'Update-Arem.ps1' { Join-Path $PSScriptRoot $file }
            default { Join-Path $out $file }
        }
        if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing $file" }
        if ($file -match '\.(exe|dll)$') {
            $image = Get-PeImageInfo $source
            if ([Text.Encoding]::UTF8.GetString($image.Bytes).IndexOf(
                    $env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "Unmapped user profile in $file"
            }
        }
        Copy-Item -LiteralPath $source -Destination $staging
    }
    # The resident runtime must stay free of the GPUI renderer's graphics DLLs.
    $graphicsImports = @('d3d11.dll', 'dxgi.dll', 'd2d1.dll', 'dwrite.dll', 'dcomp.dll')
    foreach ($import in (Get-PeImports (Join-Path $out 'arem-runtime.exe'))) {
        $leaf = [IO.Path]::GetFileName($import).ToLowerInvariant()
        if ($leaf -cin $graphicsImports) {
            throw "arem-runtime.exe statically imports $leaf"
        }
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
    # Validate both executables without touching a running Studio or its settings.
    $probe = Join-Path $verify 'config.toml'
    $imports = Join-Path $verify 'imports'
    $null = New-Item -ItemType Directory -Path $imports
    $example = Join-Path $imports 'batch-copy.toml'
    Copy-Item -LiteralPath (Join-Path $root 'examples\batch-copy.toml') -Destination $example
    foreach ($binary in @('arem-app.exe', 'arem-runtime.exe')) {
        foreach ($case in @(
            @{ File = 'batch-copy.toml'; Expected = 0 }
            @{ File = 'missing.toml'; Expected = 1 }
        )) {
            Set-Content -LiteralPath $probe -Value "imports = [{ file = '$($case.File)' }]" -Encoding ascii
            $proc = Start-Process -FilePath (Join-Path $verify $binary) -WindowStyle Hidden -PassThru -Wait -ArgumentList @('--check-config', ('"' + $probe + '"'))
            if ($proc.ExitCode -ne $case.Expected) {
                throw "$binary configuration probe $($case.File) returned $($proc.ExitCode)"
            }
        }
    }
    Remove-Item -LiteralPath $probe, $example
    [IO.Directory]::Delete($imports)
    $checksum = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    Set-Content -LiteralPath "$archive.sha256" -Value "$checksum  $name.zip" -Encoding ascii
    & (Join-Path $PSScriptRoot 'Update-Arem.ps1') -InstallDir $verify -Package $archive -VerifyOnly | Out-Null
    $runtimeBytes = (Get-Item -LiteralPath (Join-Path $staging 'arem-runtime.exe')).Length
    $hookBytes = (Get-Item -LiteralPath (Join-Path $staging 'arem_hook.dll')).Length
    $appBytes = (Get-Item -LiteralPath (Join-Path $staging 'arem-app.exe')).Length
    $zipBytes = (Get-Item -LiteralPath $archive).Length
    $commonBytes = $runtimeBytes + $hookBytes
    Write-Output ("Common path: arem-runtime.exe {0:N0} bytes ({1:N2} MiB) + arem_hook.dll {2:N0} bytes ({3:N2} MiB) = {4:N0} bytes ({5:N2} MiB)" -f
        $runtimeBytes, ($runtimeBytes / 1MB), $hookBytes, ($hookBytes / 1MB), $commonBytes, ($commonBytes / 1MB))
    Write-Output ("Studio/compat: arem-app.exe {0:N0} bytes ({1:N2} MiB)" -f $appBytes, ($appBytes / 1MB))
    Write-Output ("Portable ZIP: {0:N0} bytes ({1:N2} MiB)" -f $zipBytes, ($zipBytes / 1MB))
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
