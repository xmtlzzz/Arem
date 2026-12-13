#Requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Update')]
param(
    [Parameter(Mandatory)] [string] $InstallDir,
    [Parameter(Mandatory, ParameterSetName = 'Update')] [string] $Package,
    [Parameter(ParameterSetName = 'Update')] [switch] $Install,
    [Parameter(Mandatory, ParameterSetName = 'Remove')] [switch] $Uninstall,
    [Parameter(Mandatory, ParameterSetName = 'Startup')]
    [ValidateSet('Enable', 'Disable', 'Status')] [string] $Startup,
    [Parameter(Mandatory, ParameterSetName = 'Latest')] [switch] $Latest,
    [Parameter(ParameterSetName = 'Latest')] [switch] $CheckOnly,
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

function Get-StartupCommand([string] $Folder) {
    '"' + (Join-Path $Folder 'arem-app.exe') + '" --runtime'
}

function Read-Startup {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    if ($null -eq $key) { return $null }
    try { $key.GetValue('Arem', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) }
    finally { $key.Dispose() }
}

function Set-StartupCommand([string] $Command, [string] $Mode) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    try {
        $old = $key.GetValue('Arem', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($null -ne $old -and $old -ne $Command) { throw 'Startup belongs to another installation' }
        if ($Mode -eq 'Enable') {
            $key.SetValue('Arem', $Command, [Microsoft.Win32.RegistryValueKind]::String)
        } else {
            $key.DeleteValue('Arem', $false)
        }
    } finally { $key.Dispose() }
}

function Get-ReleaseInfo {
    $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/xmtlzzz/Arem/releases/latest' -TimeoutSec 20
    if ($release.draft -or $release.prerelease -or $release.tag_name -cnotmatch '^v([0-9]+\.[0-9]+\.[0-9]+)$') {
        throw 'Unexpected release tag'
    }
    $version = $Matches[1]
    $name = "Arem-$version-windows-x64.zip"
    $url = "https://github.com/xmtlzzz/Arem/releases/download/v$version/$name"
    foreach ($suffix in @('', '.sha256')) {
        $assets = @($release.assets | Where-Object { $_.name -ceq "$name$suffix" })
        if ($assets.Count -ne 1 -or $assets[0].browser_download_url -cne "$url$suffix") {
            throw 'Missing or unexpected release assets'
        }
        if ($suffix -eq '') {
            if ($assets[0].digest -cnotmatch '^sha256:([a-f0-9]{64})$') { throw 'Missing release digest' }
            $digest = $Matches[1]
        }
    }
    [pscustomobject]@{ Version = $version; Name = $name; Url = $url; Hash = $digest }
}

if ($Install) {
    $dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallDir).TrimEnd('\')
    if (Test-Path -LiteralPath $dir) { throw 'Installation requires a new directory' }
    $parent = Get-Item -LiteralPath ([IO.Path]::GetDirectoryName($dir))
    if ($parent -isnot [IO.DirectoryInfo] -or ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Select a regular parent directory'
    }
    $stage = "$dir.staging-$([guid]::NewGuid().ToString('N'))"
    $null = New-Item -ItemType Directory -Path $stage
    try {
        $next = Expand-PortablePackage $Package $stage
        if (!$VerifyOnly) { [IO.Directory]::Move($stage, $dir); $stage = $null }
        return [pscustomobject]@{ To = $next.Version; VerifiedOnly = [bool]$VerifyOnly; Directory = $dir }
    } finally {
        if ($stage) {
            foreach ($name in $allFiles) { [IO.File]::Delete((Join-Path $stage $name)) }
            [IO.Directory]::Delete($stage)
        }
    }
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
    if ($Startup) {
        $command = Get-StartupCommand $dir
        if ($Startup -ne 'Status' -and !$VerifyOnly) { Set-StartupCommand $command $Startup }
        return [pscustomobject]@{ Enabled = ((Read-Startup) -eq $command); Command = $command }
    }
    if ($Latest) {
        $release = Get-ReleaseInfo
        $available = $current.Version -eq 'legacy' -or [version]$release.Version -gt [version]$current.Version
        if ($CheckOnly -or !$available) {
            return [pscustomobject]@{ From = $current.Version; To = $release.Version; Available = $available }
        }
    }
    $null = New-Item -ItemType Directory -Path $stage
    try {
        if ($Uninstall) {
            $registered = [Microsoft.Win32.Registry]::GetValue('HKEY_CURRENT_USER\Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32', '', '')
            if ($registered -eq (Join-Path $dir 'arem_hook.dll')) { throw 'Unregister the hook in Studio before removing Arem' }
            if ((Read-Startup) -eq (Get-StartupCommand $dir)) { throw 'Disable startup before removing Arem' }
            $next = [pscustomobject]@{ Files = @(); Version = 'removed' }
        } elseif ($PSCmdlet.ParameterSetName -eq 'Restore') {
            $source = (Get-Item -LiteralPath $RollbackFrom).FullName
            $original = Read-PortableDirectory $source
            foreach ($name in $original.Files) {
                [IO.File]::Copy((Join-Path $source $name), (Join-Path $stage $name))
            }
            $next = Read-PortableDirectory $stage
            if ($original.Hash -ne $next.Hash) { throw 'Backup changed during copy' }
        } else {
            if ($Latest) {
                $Package = Join-Path $stage $release.Name
                try {
                    foreach ($suffix in @('', '.sha256')) {
                        Invoke-WebRequest -UseBasicParsing -Uri ($release.Url + $suffix) -OutFile "$Package$suffix" -TimeoutSec 90
                    }
                    if ((Get-FileHash -LiteralPath $Package).Hash -ne $release.Hash) { throw 'Release digest mismatch' }
                    $next = Expand-PortablePackage $Package $stage
                } finally {
                    [IO.File]::Delete($Package)
                    [IO.File]::Delete("$Package.sha256")
                }
            } else {
                $next = Expand-PortablePackage $Package $stage
            }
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
            if (!$Uninstall -and (Read-PortableDirectory $dir).Hash -ne $next.Hash) { throw 'Post-install mismatch' }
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
