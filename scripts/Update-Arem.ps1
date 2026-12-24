#Requires -Version 5.1
[CmdletBinding(DefaultParameterSetName = 'Update')]
param(
    [Parameter(Mandatory)] [string] $InstallDir,
    [Parameter(Mandatory, ParameterSetName = 'Update')] [string] $Package,
    [Parameter(ParameterSetName = 'Update')] [switch] $Install,
    [Parameter(Mandatory, ParameterSetName = 'Remove')] [switch] $Uninstall,
    [Parameter(ParameterSetName = 'Remove')] [switch] $ForceCleanup,
    [Parameter(Mandatory, ParameterSetName = 'Startup')]
    [ValidateSet('Enable', 'Disable', 'Status')] [string] $Startup,
    [Parameter(Mandatory, ParameterSetName = 'Latest')] [switch] $Latest,
    [Parameter(ParameterSetName = 'Latest')] [switch] $CheckOnly,
    [Parameter(Mandatory, ParameterSetName = 'Restore')] [string] $RollbackFrom,
    [switch] $VerifyOnly
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
try { Add-Type -AssemblyName System.Security.Cryptography.Cng -ErrorAction Stop } catch { }
$updatePublicKeyBase64 = 'RUNTMSAAAAB2EFSjBRgguEyol3PCU9EtJv2XLeppo5pD0bJKvsqCLfMcksRMyBoGmBT00yfLyBqzU8NYq3y+MtvoHyHS7vOZ'
$updatePublicKey = [Convert]::FromBase64String($updatePublicKeyBase64)
$legacyFiles = @('arem-app.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md')
$singleExeFiles = $legacyFiles + @('Update-Arem.ps1', 'AREM-VERSION.txt')
$splitRuntimeFiles = $singleExeFiles + @('arem-runtime.exe')
$manifest = 'SHA256SUMS.txt'
$allFiles = $splitRuntimeFiles + $manifest
$generations = @(
    [pscustomobject]@{ Name = 'legacy'; Files = $legacyFiles }
    [pscustomobject]@{ Name = 'single'; Files = $singleExeFiles }
    [pscustomobject]@{ Name = 'split'; Files = $splitRuntimeFiles }
)

function Test-UpdateSignature {
    param(
        [Parameter(Mandatory)] [string] $Digest,
        [Parameter(Mandatory)] [string] $Name,
        [Parameter(Mandatory)] [byte[]] $Signature
    )
    if ($Digest -cnotmatch '^[a-f0-9]{64}$' -or
        $Name -cnotmatch '^[\x20-\x7E]+$' -or
        $updatePublicKey.Length -ne 72 -or
        $Signature.Length -ne 64) {
        return $false
    }
    $message = [Text.Encoding]::ASCII.GetBytes("$Digest  $Name")
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $hash = $sha.ComputeHash($message) } finally { $sha.Dispose() }
        $pub = $null
        $ecdsa = $null
        try {
            $pub = [Security.Cryptography.CngKey]::Import(
                $updatePublicKey,
                [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
            $ecdsa = [Security.Cryptography.ECDsaCng]::new($pub)
            return $ecdsa.VerifyHash($hash, $Signature)
        } finally {
            if ($ecdsa) { $ecdsa.Dispose() }
            if ($pub) { $pub.Dispose() }
        }
    } catch {
        return $false
    }
}

function Read-PackageSignature([string] $Path) {
    Assert-RegularFile $Path
    $signature = [IO.File]::ReadAllBytes($Path)
    if ($signature.Length -ne 64) { throw "Invalid signature length: $Path" }
    return ,$signature
}

function Assert-PackageSignature([string] $Path, [string] $Digest, [string] $Name, [switch] $Required) {
    $signaturePath = "$Path.sha256.sig"
    if (!(Test-Path -LiteralPath $signaturePath)) {
        if ($Required) { throw "Missing package signature: $signaturePath" }
        return $false
    }
    $signature = Read-PackageSignature $signaturePath
    if (!(Test-UpdateSignature -Digest $Digest -Name $Name -Signature $signature)) {
        throw "Invalid package signature: $signaturePath"
    }
    return $true
}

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
    $generation = @($generations | Where-Object { $_.Files.Count -eq $lines.Length })
    if ($generation.Count -ne 1) { throw "Invalid manifest entry count in $list" }
    $files = @($generation[0].Files)
    # The installation directory may keep user files, but never a managed file
    # from another generation (for example an orphaned arem-runtime.exe).
    foreach ($managed in $splitRuntimeFiles) {
        if ($managed -cnotin $files -and (Test-Path -LiteralPath (Join-Path $Folder $managed))) {
            throw "Unmanaged file: $managed"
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
    $version = 'legacy'
    if ('AREM-VERSION.txt' -cin $files) {
        $version = [IO.File]::ReadAllText((Join-Path $Folder 'AREM-VERSION.txt')).Trim()
        if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "Invalid version in $Folder" }
    }
    Assert-Binary (Join-Path $Folder 'arem-app.exe') $false
    Assert-Binary (Join-Path $Folder 'arem_hook.dll') $true
    if ('arem-runtime.exe' -cin $files) { Assert-Binary (Join-Path $Folder 'arem-runtime.exe') $false }
    [pscustomobject]@{
        Files = $files + $manifest
        Version = $version
        Generation = $generation[0].Name
        Hash = (Get-FileHash -LiteralPath $list).Hash
    }
}

function Expand-PortablePackage(
    [string] $Archive,
    [string] $Folder,
    [string] $ExpectedVersion,
    [string] $ExpectedHash,
    [switch] $RequireSignature
) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = Get-Item -LiteralPath $Archive
    $sidecar = [IO.File]::ReadAllText("$($zip.FullName).sha256").Trim()
    if ($sidecar -cnotmatch '^([0-9A-Fa-f]{64})  (.+)$') {
        throw 'ZIP checksum or filename mismatch'
    }
    $expectedDigest = $Matches[1].ToLowerInvariant()
    if ($Matches[2] -cne $zip.Name) { throw 'ZIP checksum or filename mismatch' }
    # Keep the verified archive open without write sharing during extraction.
    $stream = [IO.File]::OpenRead($zip.FullName)
    try {
        $digest = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($expectedDigest -cne $digest) { throw 'ZIP checksum or filename mismatch' }
        if ($ExpectedHash -and $digest -cne $ExpectedHash.ToLowerInvariant()) {
            throw 'Release digest mismatch'
        }
        $null = Assert-PackageSignature -Path $zip.FullName -Digest $digest -Name $zip.Name `
            -Required:$RequireSignature
        $stream.Position = 0
        $reader = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            $entries = @($reader.Entries)
            $expected = $null
            $checkVersion = $ExpectedVersion
            if (!$checkVersion -and $zip.Name -cmatch '^Arem-(\d+\.\d+\.\d+)-windows-x64\.zip$') {
                $checkVersion = $Matches[1]
            }
            foreach ($generation in $generations) {
                if ($entries.Count -eq $generation.Files.Count + 1) {
                    $expected = @($generation.Files) + $manifest
                    break
                }
            }
            if ($null -eq $expected) { throw 'Unexpected ZIP file count' }
            $names = @($entries | ForEach-Object { $_.FullName })
            foreach ($expectedName in $expected) {
                if ($expectedName -cnotin $names) { throw 'Unexpected ZIP file count' }
            }
            if ($ExpectedVersion -and 'AREM-VERSION.txt' -cnotin $expected) {
                throw 'Package version mismatch'
            }
            if ($checkVersion -and 'AREM-VERSION.txt' -cin $expected) {
                $versionEntries = @($entries | Where-Object { $_.FullName -ceq 'AREM-VERSION.txt' })
                if ($versionEntries.Count -ne 1 -or $versionEntries[0].Length -gt 64) {
                    throw 'Package version mismatch'
                }
                $versionReader = [IO.StreamReader]::new(
                    $versionEntries[0].Open(), [Text.Encoding]::ASCII, $true)
                try { $packedVersion = $versionReader.ReadToEnd().Trim() }
                finally { $versionReader.Dispose() }
                if ($packedVersion -cne $checkVersion) { throw 'Package version mismatch' }
            }
            $seen = @{}
            foreach ($entry in $entries) {
                if ([string]::IsNullOrEmpty($entry.Name) -or $entry.FullName -cnotin $expected) {
                    throw "Unexpected ZIP entry: $($entry.FullName)"
                }
                if ($entry.Length -gt 128MB) { throw "ZIP entry is too large: $($entry.FullName)" }
                if ($seen.ContainsKey($entry.FullName)) { throw "Duplicate ZIP entry: $($entry.FullName)" }
                $seen[$entry.FullName] = $true
                $dest = Join-Path $Folder $entry.FullName
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $false)
            }
            if ($seen.Count -ne $expected.Count) { throw 'Incomplete ZIP package' }
        } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
    $info = Read-PortableDirectory $Folder
    if ($info.Version -ne 'legacy' -and $zip.Name -cne "Arem-$($info.Version)-windows-x64.zip") {
        throw 'Package version mismatch'
    }
    if ($ExpectedVersion -and $info.Version -cne $ExpectedVersion) { throw 'Package version mismatch' }
    $info
}

function Get-MoveOutOrder([string[]] $Files) {
    # An EXE leaves first so a half-moved directory cannot launch a mixed pair.
    $order = @('arem-app.exe')
    if ('arem-runtime.exe' -cin $Files) { $order += 'arem-runtime.exe' }
    foreach ($name in $Files) { if ($name -cnotin $order) { $order += $name } }
    $order | Where-Object { $_ -cin $Files }
}

function Get-InstallOrder([string[]] $Files) {
    # Non-EXEs land first, then the runtime, and arem-app.exe lands last.
    $order = @()
    foreach ($name in $Files) { if ($name -cnotmatch '\.exe$') { $order += $name } }
    if ('arem-runtime.exe' -cin $Files) { $order += 'arem-runtime.exe' }
    $order += 'arem-app.exe'
    $order | Where-Object { $_ -cin $Files }
}

function Get-StartupCommand([string] $Folder) {
    $runtime = Join-Path $Folder 'arem-runtime.exe'
    if (Test-Path -LiteralPath $runtime -PathType Leaf) {
        return '"' + $runtime + '" --runtime'
    }
    return '"' + (Join-Path $Folder 'arem-app.exe') + '" --runtime'
}

function Get-OwnedStartupCommands([string] $Folder) {
    # Recognize the legacy arem-app.exe --runtime entry and the canonical
    # arem-runtime.exe --runtime entry for this folder regardless of which
    # binaries are currently present, so upgrades migrate in place and
    # Disable/Uninstall never leave or remove a foreign installation's entry.
    return @(
        '"' + (Join-Path $Folder 'arem-runtime.exe') + '" --runtime'
        '"' + (Join-Path $Folder 'arem-app.exe') + '" --runtime'
    )
}

function Test-OwnedStartup([string] $Folder, $Command) {
    if ($null -eq $Command) { return $false }
    foreach ($owned in @(Get-OwnedStartupCommands $Folder)) {
        if ($Command -eq $owned) { return $true }
    }
    return $false
}

function Read-Startup {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    if ($null -eq $key) { return $null }
    try { $key.GetValue('Arem', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) }
    finally { $key.Dispose() }
}

function Set-StartupCommand([string] $Folder, [string] $Command, [string] $Mode) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    try {
        $old = $key.GetValue('Arem', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($null -ne $old -and !(Test-OwnedStartup $Folder $old)) {
            throw 'Startup belongs to another installation'
        }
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
    $signatureAssets = @($release.assets | Where-Object { $_.name -ceq "$name.sha256.sig" })
    if ($signatureAssets.Count -gt 1) { throw 'Unexpected release signature assets' }
    $signatureUrl = $null
    if ($signatureAssets.Count -eq 1 -and
        $signatureAssets[0].browser_download_url -ceq "$url.sha256.sig") {
        $signatureUrl = "$url.sha256.sig"
    }
    [pscustomobject]@{
        Version = $version
        Name = $name
        Url = $url
        Hash = $digest
        SignatureUrl = $signatureUrl
    }
}

# Tests dot-source this file to exercise the signature helpers without running
# an update. Normal invocations never use a dot-source invocation name.
if ($MyInvocation.InvocationName -eq '.') { return }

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
        if ($Startup -ne 'Status' -and !$VerifyOnly) {
            Set-StartupCommand $dir $command $Startup
        }
        $startupValue = Read-Startup
        $enabled = Test-OwnedStartup $dir $startupValue
        if ($enabled) { $command = $startupValue }
        return [pscustomobject]@{ Enabled = $enabled; Command = $command }
    }
    if ($Latest) {
        $release = Get-ReleaseInfo
        $available = $current.Version -eq 'legacy' -or [version]$release.Version -gt [version]$current.Version
        if ($CheckOnly -or !$available) {
            return [pscustomobject]@{ From = $current.Version; To = $release.Version; Available = $available }
        }
        if (!$release.SignatureUrl) { throw 'Missing release signature' }
    }
    $null = New-Item -ItemType Directory -Path $stage
    try {
        if ($Uninstall) {
            if ($ForceCleanup -and !$VerifyOnly) {
                $cleanupRuntime = Join-Path $dir 'arem-runtime.exe'
                if (Test-Path -LiteralPath $cleanupRuntime -PathType Leaf) {
                    & $cleanupRuntime --cleanup
                    if ($LASTEXITCODE) {
                        throw "arem-runtime.exe --cleanup failed with exit code $LASTEXITCODE"
                    }
                }
            }
            $registered = [Microsoft.Win32.Registry]::GetValue('HKEY_CURRENT_USER\Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32', '', '')
            if ($registered -eq (Join-Path $dir 'arem_hook.dll')) {
                throw 'Unregister the hook in Studio before removing Arem (or use -ForceCleanup with arem-runtime.exe)'
            }
            if (Test-OwnedStartup $dir (Read-Startup)) {
                throw 'Disable startup before removing Arem (or use -ForceCleanup with arem-runtime.exe)'
            }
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
                    foreach ($suffix in @('', '.sha256', '.sha256.sig')) {
                        Invoke-WebRequest -UseBasicParsing -Uri ($release.Url + $suffix) -OutFile "$Package$suffix" -TimeoutSec 90
                    }
                    $next = Expand-PortablePackage -Archive $Package -Folder $stage `
                        -ExpectedVersion $release.Version -ExpectedHash $release.Hash -RequireSignature
                } finally {
                    [IO.File]::Delete($Package)
                    [IO.File]::Delete("$Package.sha256")
                    [IO.File]::Delete("$Package.sha256.sig")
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
            # Move the EXEs out first and put them back last to avoid launching a mixed pair.
            foreach ($name in (Get-MoveOutOrder $current.Files)) {
                [IO.File]::Move((Join-Path $dir $name), (Join-Path $backup $name))
                $saved += $name
            }
            if ((Read-PortableDirectory $backup).Hash -ne $current.Hash) { throw 'Backup mismatch' }
            foreach ($name in (Get-InstallOrder $next.Files)) {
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
