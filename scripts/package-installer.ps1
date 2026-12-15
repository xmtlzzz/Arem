#Requires -Version 5.1
# Build the single-file, current-user Arem installer from an already verified
# portable package. No elevation, no GPUI and no Explorer automation is used.
[CmdletBinding()]
param(
    [switch] $Offline,
    [switch] $Lean,
    [string] $DistDir = '',
    [string] $OutputDir = '',
    [string] $IsccPath = ''
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$staging = $null

function Get-WorkspaceVersion {
    $cargo = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
    $section = [regex]::Match($cargo, '(?ms)^\[workspace\.package\]\s*(.*?)(?=^\[|\Z)')
    if (!$section.Success) { throw 'Cargo.toml has no [workspace.package] section' }
    $version = [regex]::Match($section.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"')
    if (!$version.Success) { throw 'Cannot read [workspace.package] version from Cargo.toml' }
    return $version.Groups[1].Value
}

function Get-FileSha256([string] $Path) {
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Read-PeHeader([string] $Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 64) { throw "Truncated PE file: $Path" }
    if ([BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) { throw "Missing MZ header: $Path" }
    $header = [BitConverter]::ToInt32($bytes, 60)
    if ($header -lt 0 -or ($header + 24) -gt $bytes.Length) { throw "Truncated PE header: $Path" }
    if ([BitConverter]::ToUInt32($bytes, $header) -ne 0x4550) { throw "Missing PE signature: $Path" }
    $optional = $header + 24
    if (($optional + 2) -gt $bytes.Length) { throw "Truncated optional header: $Path" }
    return [pscustomobject]@{
        Path = $Path
        Machine = [BitConverter]::ToUInt16($bytes, $header + 4)
        Magic = [BitConverter]::ToUInt16($bytes, $optional)
    }
}

function Assert-X64Pe([string] $Path) {
    $image = Read-PeHeader $Path
    if ($image.Machine -ne 0x8664) { throw "Expected an x64 PE image: $Path" }
    if ($image.Magic -ne 0x20B) { throw "Expected a PE32+ image: $Path" }
}

function Assert-SetupPe([string] $Path) {
    $image = Read-PeHeader $Path
    if ($image.Machine -ne 0x14C -and $image.Machine -ne 0x8664) {
        throw "Unexpected setup machine type 0x$('{0:X4}' -f $image.Machine): $Path"
    }
    if ($image.Magic -ne 0x10B -and $image.Magic -ne 0x20B) {
        throw "Unexpected setup optional-header magic: $Path"
    }
}

function Assert-Manifest([string] $Folder) {
    $manifest = Join-Path $Folder 'SHA256SUMS.txt'
    if (!(Test-Path -LiteralPath $manifest -PathType Leaf)) { throw "Missing $manifest" }
    $listed = @{}
    foreach ($line in Get-Content -LiteralPath $manifest) {
        if ([string]::IsNullOrWhiteSpace($line)) { continue }
        if ($line -notmatch '^([0-9A-Fa-f]{64})\s\s(.+)$') { throw "Malformed SHA256SUMS.txt line: $line" }
        $expected = $Matches[1].ToLowerInvariant()
        $name = $Matches[2].Trim()
        $file = Join-Path $Folder $name
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Manifest lists a missing file: $name" }
        $actual = Get-FileSha256 $file
        if ($actual -ne $expected) { throw "SHA-256 mismatch for $name" }
        $listed[$name] = $true
    }
    foreach ($name in @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md', 'AREM-VERSION.txt')) {
        if (!$listed.ContainsKey($name)) { throw "SHA256SUMS.txt does not cover $name" }
    }
}

function Find-Iscc([string] $Explicit) {
    if ($Explicit) {
        $resolved = (Resolve-Path -LiteralPath $Explicit -ErrorAction Stop).Path
        if (!(Test-Path -LiteralPath $resolved -PathType Leaf)) { throw "ISCC.exe not found: $Explicit" }
        return $resolved
    }
    $command = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($command -and $command.Source) { return $command.Source }
    $candidates = @()
    if (${env:ProgramFiles(x86)}) {
        $candidates += (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe')
    }
    if ($env:ProgramFiles) {
        $candidates += (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    }
    if ($env:LOCALAPPDATA) {
        $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    throw @'
Inno Setup 6 compiler (ISCC.exe) was not found.
Install it with one of:
  winget install --id JRSoftware.InnoSetup -e
  choco install innosetup --no-progress -y
or pass -IsccPath <path-to-ISCC.exe>.
'@
}

Push-Location -LiteralPath $root
try {
    $version = Get-WorkspaceVersion
    $archiveName = "Arem-$version-windows-x64.zip"
    $setupName = "Arem-$version-windows-x64-setup.exe"
    $target = Join-Path $root 'target'
    $dist = Join-Path $target 'dist'
    if ($OutputDir) {
        $output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
    } else {
        $output = Join-Path $target 'installer'
    }

    if ($DistDir) {
        $resolvedDist = (Resolve-Path -LiteralPath $DistDir -ErrorAction Stop).Path
        if (Test-Path -LiteralPath $resolvedDist -PathType Leaf) {
            $archive = $resolvedDist
            if ([IO.Path]::GetFileName($archive) -ne $archiveName) {
                throw "Expected $archiveName, got $([IO.Path]::GetFileName($archive))"
            }
        } else {
            $archive = Join-Path $resolvedDist $archiveName
        }
        if (!(Test-Path -LiteralPath $archive -PathType Leaf)) {
            throw "The verified portable package is missing: $archive"
        }
    } else {
        if ($Lean) {
            $dist = Join-Path $target 'dist-lean'
            & (Join-Path $PSScriptRoot 'package-lean.ps1') -Offline:$Offline -OutputDir $dist
        } else {
            & (Join-Path $PSScriptRoot 'package-windows.ps1') -Offline:$Offline -OutputDir $dist
        }
        $archive = Join-Path $dist $archiveName
    }

    $checksumFile = "$archive.sha256"
    if (!(Test-Path -LiteralPath $checksumFile -PathType Leaf)) {
        throw "Missing portable checksum file: $checksumFile"
    }
    $checksumLine = (Get-Content -LiteralPath $checksumFile -TotalCount 1)
    if ($checksumLine -notmatch '^([0-9A-Fa-f]{64})\s\s(.+)$') {
        throw "Malformed checksum file: $checksumFile"
    }
    $expectedArchiveHash = $Matches[1].ToLowerInvariant()
    if ($Matches[2].Trim() -ne [IO.Path]::GetFileName($archive)) {
        throw "Checksum file names the wrong archive: $checksumFile"
    }
    if ((Get-FileSha256 $archive) -ne $expectedArchiveHash) {
        throw "Portable ZIP checksum mismatch: $archive"
    }

    $staging = Join-Path ([IO.Path]::GetTempPath()) ('Arem-installer-' + [guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $staging
    Expand-Archive -LiteralPath $archive -DestinationPath $staging

    foreach ($name in @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md', 'AREM-VERSION.txt', 'SHA256SUMS.txt')) {
        if (!(Test-Path -LiteralPath (Join-Path $staging $name) -PathType Leaf)) {
            throw "The portable package is missing $name"
        }
    }
    $stagedVersion = ([IO.File]::ReadAllText((Join-Path $staging 'AREM-VERSION.txt'))).Trim()
    if ($stagedVersion -ne $version) {
        throw "AREM-VERSION.txt is '$stagedVersion', expected '$version'"
    }
    Assert-Manifest $staging
    # The installer payload intentionally does not include Update-Arem.ps1, so
    # write a manifest that exactly covers the files placed in {app}.
    $installedFiles = @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md', 'AREM-VERSION.txt')
    $installedManifest = foreach ($name in $installedFiles) {
        "$(Get-FileSha256 (Join-Path $staging $name))  $name"
    }
    Set-Content -LiteralPath (Join-Path $staging 'SHA256SUMS.txt') -Value $installedManifest -Encoding ascii
    foreach ($binary in @('arem-app.exe', 'arem-runtime.exe', 'arem_hook.dll')) {
        Assert-X64Pe (Join-Path $staging $binary)
    }

    $iscc = Find-Iscc $IsccPath
    if (!(Test-Path -LiteralPath $output)) {
        $null = New-Item -ItemType Directory -Path $output
    }
    if ((Get-Item -LiteralPath $output) -isnot [IO.DirectoryInfo]) {
        throw "Installer output is not a directory: $output"
    }

    $iss = Join-Path $root 'installer\arem.iss'
    if (!(Test-Path -LiteralPath $iss -PathType Leaf)) { throw "Missing installer script: $iss" }
    & $iscc "/DSourceDir=$staging" "/DMyAppVersion=$version" "/DOutputDir=$output" $iss
    if ($LASTEXITCODE) { throw "ISCC failed with exit code $LASTEXITCODE" }

    $setup = Join-Path $output $setupName
    if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { throw "ISCC did not produce $setup" }
    Assert-SetupPe $setup
    $setupHash = Get-FileSha256 $setup
    Set-Content -LiteralPath "$setup.sha256" -Value "$setupHash  $setupName" -Encoding ascii

    $setupBytes = (Get-Item -LiteralPath $setup).Length
    Write-Output ("Installer: {0:N0} bytes ({1:N2} MiB)" -f $setupBytes, ($setupBytes / 1MB))
    Write-Output "$setupHash  $setup"
} finally {
    Pop-Location
    if ($staging -and (Test-Path -LiteralPath $staging)) {
        $resolved = (Resolve-Path -LiteralPath $staging).Path
        $tempRoot = [IO.Path]::GetTempPath()
        if ([IO.Path]::GetFileName($resolved) -match '^Arem-installer-[0-9a-f]{32}$' -and
            $resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase)) {
            Remove-Item -LiteralPath $resolved -Recurse -Force
        }
    }
}
