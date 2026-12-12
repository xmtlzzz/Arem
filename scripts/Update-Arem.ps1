#Requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Update')]
param(
    [Parameter(Mandatory)] [string] $InstallDir,
    [Parameter(Mandatory, ParameterSetName = 'Update')] [string] $Package,
    [Parameter(Mandatory, ParameterSetName = 'Restore')] [string] $RollbackFrom,
    [switch] $VerifyOnly
)

$ErrorActionPreference = 'Stop'
$legacyFiles = @('arem-app.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md')
$payload = $legacyFiles + @('Update-Arem.ps1', 'AREM-VERSION.txt')
$manifest = 'SHA256SUMS.txt'
$allFiles = $payload + $manifest

function Assert-RegularFile([string] $Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item -isnot [IO.FileInfo] -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular file: $Path"
    }
}

function Assert-Binary([string] $Path, [bool] $IsDll) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw "Missing MZ header: $Path" }
        $reader.BaseStream.Position = 60
        $offset = $reader.ReadUInt32()
        $reader.BaseStream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected x64 PE: $Path"
        }
        $reader.BaseStream.Position = $offset + 22
        if ([bool]($reader.ReadUInt16() -band 0x2000) -ne $IsDll) { throw "Wrong EXE/DLL type: $Path" }
    } finally { $reader.Dispose() }
}

function Read-PortableDirectory([string] $Folder) {
    $list = Join-Path $Folder $manifest
    Assert-RegularFile $list
    $lines = [IO.File]::ReadAllLines($list)
    $files = $payload
    $version = 'legacy'
    if ($lines.Length -eq $legacyFiles.Count) {
        $files = $legacyFiles
        foreach ($extra in @('Update-Arem.ps1', 'AREM-VERSION.txt')) {
            if (Test-Path -LiteralPath (Join-Path $Folder $extra)) { throw "Unmanaged file: $extra" }
        }
    }
    $seen = @{}
    foreach ($line in $lines) {
        if ($line -notmatch '^([a-f0-9]{64})  (.+)$') { throw "Invalid checksum line in $list" }
        $name = $Matches[2]
        $digest = $Matches[1]
        if ($name -cnotin $files -or $seen.ContainsKey($name)) { throw "Unexpected entry: $name" }
        $seen[$name] = $true
        $path = Join-Path $Folder $name
        Assert-RegularFile $path
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $digest) {
            throw "SHA256 mismatch: $path"
        }
    }
    if ($seen.Count -ne $files.Count) { throw "Incomplete manifest: $list" }
    if ('AREM-VERSION.txt' -in $files) {
        $version = [IO.File]::ReadAllText((Join-Path $Folder 'AREM-VERSION.txt')).Trim()
        if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "Invalid version in $Folder" }
    }
    Assert-Binary (Join-Path $Folder 'arem-app.exe') $false
    Assert-Binary (Join-Path $Folder 'arem_hook.dll') $true
    [pscustomobject]@{ Files = $files + $manifest; Version = $version; Hash = (Get-FileHash -LiteralPath $list).Hash }
}

function Expand-PortablePackage([string] $Archive, [string] $Folder) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = Get-Item -LiteralPath $Archive
    $sidecar = [IO.File]::ReadAllText("$($zip.FullName).sha256").Trim()
    # Keep the verified archive open without write sharing during extraction.
    $stream = [IO.File]::OpenRead($zip.FullName)
    try {
        $digest = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash
        if ($sidecar -ne "$digest  $($zip.Name)") { throw 'ZIP checksum or filename mismatch' }
        $stream.Position = 0
        $reader = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            if ($reader.Entries.Count -ne $allFiles.Count) { throw 'Unexpected ZIP file count' }
            foreach ($entry in $reader.Entries) {
                if ($entry.FullName -cnotin $allFiles -or $entry.Length -gt 128MB) {
                    throw "Unexpected ZIP entry: $($entry.FullName)"
                }
                $dest = Join-Path $Folder $entry.FullName
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $false)
            }
        } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
    $info = Read-PortableDirectory $Folder
    if ($zip.Name -cne "Arem-$($info.Version)-windows-x64.zip") { throw 'Package version mismatch' }
    $info
}

$target = Get-Item -LiteralPath $InstallDir
if ($target -isnot [IO.DirectoryInfo] -or !$target.Parent -or ($target.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Select a regular portable installation directory'
}
$dir = $target.FullName.TrimEnd('\')
$id = [guid]::NewGuid().ToString('N')
$stage = "$dir.staging-$id"
$backup = "$dir.backup-$(Get-Date -Format yyyyMMdd-HHmmss)-$id"
$lock = [IO.FileStream]::new("$dir.update.lock", [IO.FileMode]::CreateNew,
    [IO.FileAccess]::Write, [IO.FileShare]::None, 1, [IO.FileOptions]::DeleteOnClose)
try {
    $current = Read-PortableDirectory $dir
    $null = New-Item -ItemType Directory -Path $stage
    try {
        if ($PSCmdlet.ParameterSetName -eq 'Restore') {
            $source = (Get-Item -LiteralPath $RollbackFrom).FullName
            $original = Read-PortableDirectory $source
            foreach ($name in $original.Files) {
                [IO.File]::Copy((Join-Path $source $name), (Join-Path $stage $name))
            }
            $next = Read-PortableDirectory $stage
            if ($original.Hash -ne $next.Hash) { throw 'Backup changed during copy' }
        } else {
            $next = Expand-PortablePackage $Package $stage
            if ($current.Version -ne 'legacy' -and [version]$next.Version -lt [version]$current.Version) {
                throw 'Downgrade requires -RollbackFrom and a verified backup'
            }
        }
        $result = [pscustomobject]@{ From = $current.Version; To = $next.Version; VerifiedOnly = [bool]$VerifyOnly; Backup = $null }
        if ($VerifyOnly) { return $result }

        # Refuse locked files before changing the installation.
        foreach ($name in $current.Files) {
            [IO.File]::Open((Join-Path $dir $name), 'Open', 'ReadWrite', 'None').Dispose()
        }
        $null = New-Item -ItemType Directory -Path $backup
        $saved = @()
        $installed = @()
        $complete = $false
        try {
            # Move the EXE out first and put it back last to avoid launching a mixed pair.
            foreach ($name in $current.Files) {
                [IO.File]::Move((Join-Path $dir $name), (Join-Path $backup $name))
                $saved += $name
            }
            if ((Read-PortableDirectory $backup).Hash -ne $current.Hash) { throw 'Backup mismatch' }
            [array]::Reverse($next.Files)
            foreach ($name in $next.Files) {
                [IO.File]::Move((Join-Path $stage $name), (Join-Path $dir $name))
                $installed += $name
            }
            if ((Read-PortableDirectory $dir).Hash -ne $next.Hash) { throw 'Post-install mismatch' }
            $complete = $true
        } finally {
            if (!$complete) {
                Write-Warning "Restoring original files from $backup"
                [array]::Reverse($installed)
                [array]::Reverse($saved)
                foreach ($name in $installed) {
                    [IO.File]::Move((Join-Path $dir $name), (Join-Path $stage $name))
                }
                foreach ($name in $saved) {
                    [IO.File]::Move((Join-Path $backup $name), (Join-Path $dir $name))
                }
                [IO.Directory]::Delete($backup)
            }
        }
        $result.Backup = $backup
        $result
    } finally {
        foreach ($name in $allFiles) { [IO.File]::Delete((Join-Path $stage $name)) }
        [IO.Directory]::Delete($stage)
    }
} finally { $lock.Dispose() }
