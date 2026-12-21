#Requires -Version 5.1
# Synthetic PE headers only. No Arem binaries, settings, or Explorer integration needed.
$ErrorActionPreference = 'Stop'
$updater = Join-Path $PSScriptRoot 'Update-Arem.ps1'
$signer = Join-Path $PSScriptRoot 'sign-release.ps1'
$sampleSignature = Join-Path (Split-Path $PSScriptRoot -Parent) 'assets\update-test.sig'
$publicKeyAsset = Join-Path (Split-Path $PSScriptRoot -Parent) 'assets\update-p256.pub'
$root = Join-Path ([IO.Path]::GetTempPath()) ("Arem update " + [guid]::NewGuid().ToString('N'))
$installPath = Join-Path $root 'My portable app'
$source = Join-Path $root 'Package files'
$archive = Join-Path $root 'Arem-2.0.0-windows-x64.zip'
$legacy = @('arem-app.exe', 'arem_hook.dll', 'LICENSE', 'PORTABLE.md')
$payload = $legacy + @('AREM-VERSION.txt', 'Update-Arem.ps1')

function Write-TestManifest($Folder, $Files) {
    $lines = foreach ($file in $Files) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $Folder $file)).Hash
        "$hash  $file"
    }
    Set-Content -LiteralPath (Join-Path $Folder 'SHA256SUMS.txt') -Value $lines -Encoding ascii
}

function Write-TestPackage {
    [IO.File]::Delete($archive)
    [IO.Compression.ZipFile]::CreateFromDirectory($source, $archive)
    $hash = (Get-FileHash -LiteralPath $archive).Hash
    Set-Content -LiteralPath "$archive.sha256" -Value "$hash  $([IO.Path]::GetFileName($archive))" -Encoding ascii
}

function Assert-Rejected($Pattern) {
    try { & $updater -InstallDir $installPath -Package $archive | Out-Null }
    catch {
        if ($_.Exception.Message -notmatch $Pattern) { throw }
        return
    }
    throw "Expected rejection: $Pattern"
}

function Assert-Throws([scriptblock] $Action, [string] $Pattern) {
    try { & $Action | Out-Null }
    catch {
        if ($_.Exception.Message -notmatch $Pattern) { throw }
        return
    }
    throw "Expected rejection: $Pattern"
}

function Assert-Installation($Expected) {
    $actual = (Get-FileHash -LiteralPath (Join-Path $installPath 'SHA256SUMS.txt')).Hash
    if ($actual -ne $Expected) { throw 'Wrong installed manifest' }
    if ([IO.File]::ReadAllText((Join-Path $installPath 'local notes.txt')) -ne 'user data') {
        throw 'Unmanaged file changed'
    }
}

function Read-RunArem {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($runKeyPath)
    if ($null -eq $key) { return $null }
    try {
        return $key.GetValue('Arem', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    } finally { $key.Dispose() }
}

function Set-RunArem([string] $Value) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($runKeyPath)
    try { $key.SetValue('Arem', $Value, [Microsoft.Win32.RegistryValueKind]::String) }
    finally { $key.Dispose() }
}

function Clear-RunArem {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($runKeyPath, $true)
    if ($null -eq $key) { return }
    try { $key.DeleteValue('Arem', $false) }
    finally { $key.Dispose() }
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$runKeyPath = 'Software\Microsoft\Windows\CurrentVersion\Run'
$savedAremExists = $false
$savedAremValue = $null
$existingRun = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($runKeyPath)
if ($null -ne $existingRun) {
    try {
        $savedAremValue = $existingRun.GetValue('Arem', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $savedAremExists = $null -ne $savedAremValue
    } finally { $existingRun.Dispose() }
}
$null = New-Item -ItemType Directory -Path $root
try {
    $null = New-Item -ItemType Directory -Path $installPath, $source
    & {
        # Load the helper functions without starting the updater.
        . $updater -InstallDir $installPath -Package (Join-Path $root 'not-used.zip')
        $assetPublicKey = [IO.File]::ReadAllBytes($publicKeyAsset)
        if ($assetPublicKey.Length -ne 72 -or $updatePublicKey.Length -ne 72 -or
            $updatePublicKeyBase64 -cne [Convert]::ToBase64String($assetPublicKey) -or
            [Convert]::ToBase64String($updatePublicKey) -cne [Convert]::ToBase64String($assetPublicKey)) {
            throw 'Update public key does not match assets/update-p256.pub'
        }
        $abc = Join-Path $root 'abc.bin'
        [IO.File]::WriteAllBytes($abc, [Text.Encoding]::ASCII.GetBytes('abc'))
        $abcHash = (Get-FileHash -LiteralPath $abc -Algorithm SHA256).Hash.ToLowerInvariant()
        $sample = [IO.File]::ReadAllBytes($sampleSignature)
        if ($sample.Length -ne 64) { throw 'Unexpected test signature length' }
        if (!(Test-UpdateSignature -Digest $abcHash -Name 'Arem-signature-test.bin' -Signature $sample)) {
            throw 'Rejected the valid release signature sample'
        }
        if (Test-UpdateSignature -Digest $abcHash -Name 'Arem-9.9.9-windows-x64.zip' -Signature $sample) {
            throw 'Accepted a signature for another filename'
        }
        if (Test-UpdateSignature -Digest ('0' * 64) -Name 'Arem-signature-test.bin' -Signature $sample) {
            throw 'Accepted a signature for another digest'
        }
        if (Test-UpdateSignature -Digest $abcHash -Name 'Arem-signature-test.bin' -Signature $sample[0..62]) {
            throw 'Accepted a truncated signature'
        }
        $changed = [byte[]]$sample.Clone()
        $changed[7] = [byte]($changed[7] -bxor 1)
        if (Test-UpdateSignature -Digest $abcHash -Name 'Arem-signature-test.bin' -Signature $changed) {
            throw 'Accepted a tampered signature'
        }
    }
    [IO.File]::WriteAllText((Join-Path $installPath 'local notes.txt'), 'user data')
    foreach ($folder in @($installPath, $source)) {
        foreach ($file in $legacy) {
            $bytes = New-Object byte[] 128
            $bytes[0] = 77
            $bytes[1] = 90
            $bytes[60] = 64
            $bytes[64] = 80
            $bytes[65] = 69
            $bytes[68] = 100
            $bytes[69] = 134
            if ($file -eq 'arem_hook.dll') { $bytes[87] = 32 }
            if ($folder -eq $source) { $bytes[127] = 2 }
            [IO.File]::WriteAllBytes((Join-Path $folder $file), $bytes)
        }
    }
    Write-TestManifest $installPath $legacy
    $old = (Get-FileHash -LiteralPath (Join-Path $installPath 'SHA256SUMS.txt')).Hash
    Copy-Item -LiteralPath $updater -Destination $source
    $version = Join-Path $source 'AREM-VERSION.txt'
    Set-Content -LiteralPath $version -Value '1.0.0' -Encoding ascii
    Write-TestManifest $source $payload
    Write-TestPackage
    Assert-Rejected 'Package version mismatch'
    Set-Content -LiteralPath $version -Value '2.0.0' -Encoding ascii
    Write-TestPackage
    Assert-Rejected 'SHA256 mismatch'
    $dll = Join-Path $source 'arem_hook.dll'
    $originalBytes = [IO.File]::ReadAllBytes($dll)
    [IO.File]::Copy((Join-Path $source 'arem-app.exe'), $dll, $true)
    Write-TestManifest $source $payload
    Write-TestPackage
    Assert-Rejected 'Wrong EXE/DLL type'
    [IO.File]::WriteAllBytes($dll, $originalBytes)
    Write-TestManifest $source $payload
    $new = (Get-FileHash -LiteralPath (Join-Path $source 'SHA256SUMS.txt')).Hash
    Write-TestPackage
    # A local package is allowed to be unsigned, but an accompanying signature
    # is never ignored.
    [IO.File]::WriteAllBytes("$archive.sha256.sig", (New-Object byte[] 64))
    Assert-Rejected 'Invalid package signature'
    [IO.File]::WriteAllBytes("$archive.sha256.sig", (New-Object byte[] 63))
    Assert-Rejected 'Invalid signature length'
    [IO.File]::Delete("$archive.sha256.sig")
    Assert-Installation $old
    # Creating the fixture loads ZIP assemblies in this process. Verify in
    # a clean Windows PowerShell session too, before any other ZIP calls.
    $winPS = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    & $winPS -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $updater -InstallDir $installPath -Package $archive -VerifyOnly | Out-Null
    if ($LASTEXITCODE) { throw 'Fresh Windows PowerShell verification failed' }
    Add-Content -LiteralPath $archive -Value 'corrupt' -Encoding ascii
    Assert-Rejected 'ZIP checksum'
    $extra = Join-Path $source 'local notes.txt'
    [IO.File]::WriteAllText($extra, 'do not install')
    Write-TestPackage
    Assert-Rejected 'Unexpected ZIP file count'
    [IO.File]::Delete($extra)
    Write-TestPackage
    $check = & $updater -InstallDir $installPath -Package $archive -VerifyOnly
    if (!$check.VerifiedOnly -or $check.Backup) { throw 'Verify-only created a backup' }
    $fresh = Join-Path $root 'New installation'
    $null = & $updater -InstallDir $fresh -Package $archive -Install -VerifyOnly
    if (Test-Path -LiteralPath $fresh) { throw 'Verify-only created the installation' }
    $null = & $updater -InstallDir $fresh -Package $archive -Install
    $startup = & $updater -InstallDir $fresh -Startup Enable -VerifyOnly
    if ($startup.Enabled -or $startup.Command -ne ('"' + $fresh + '\arem-app.exe" --runtime')) { throw 'Wrong startup command' }
    [IO.File]::WriteAllText((Join-Path $fresh 'notes.txt'), 'untouched')
    $removed = & $updater -InstallDir $fresh -Uninstall
    if (!(Test-Path -LiteralPath (Join-Path $removed.Backup 'arem_hook.dll')) -or
        (Test-Path -LiteralPath (Join-Path $fresh 'arem-app.exe')) -or
        [IO.File]::ReadAllText((Join-Path $fresh 'notes.txt')) -ne 'untouched') { throw 'Unsafe uninstall' }
    & {
        $name = [IO.Path]::GetFileName($archive)
        $url = "https://github.com/xmtlzzz/Arem/releases/download/v2.0.0/$name"
        $expected = (Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()
        $sigName = "$name.sha256.sig"
        $sigUrl = "$url.sha256.sig"
        function Invoke-RestMethod {
            @{ tag_name = 'v2.0.0'; assets = @(
                @{ name = $name; browser_download_url = $url; digest = "sha256:$expected" }
                @{ name = "$name.sha256"; browser_download_url = "$url.sha256" }
            ) }
        }
        function Invoke-WebRequest {
            param([switch] $UseBasicParsing, $Uri, $OutFile, $TimeoutSec)
            throw 'Unexpected download'
        }
        $latest = & $updater -InstallDir $installPath -Latest -CheckOnly
        if (!$latest.Available -or $latest.To -ne '2.0.0') { throw 'Update detection failed' }
        Assert-Throws { & $updater -InstallDir $installPath -Latest -VerifyOnly } 'Missing release signature'
        Assert-Installation $old

        [IO.File]::WriteAllBytes((Join-Path $root $sigName), (New-Object byte[] 64))
        function Invoke-RestMethod {
            @{ tag_name = 'v2.0.0'; assets = @(
                @{ name = $name; browser_download_url = $url; digest = "sha256:$expected" }
                @{ name = "$name.sha256"; browser_download_url = "$url.sha256" }
                @{ name = $sigName; browser_download_url = $sigUrl }
            ) }
        }
        function Invoke-WebRequest {
            param([switch] $UseBasicParsing, $Uri, $OutFile, $TimeoutSec)
            [IO.File]::Copy((Join-Path $root ([IO.Path]::GetFileName($Uri))), $OutFile)
        }
        Assert-Throws { & $updater -InstallDir $installPath -Latest -VerifyOnly } 'Invalid package signature'
        Assert-Installation $old

        $expected = '0' * 64
        Assert-Throws { & $updater -InstallDir $installPath -Latest } 'Release digest mismatch'
        Assert-Installation $old
        [IO.File]::Delete((Join-Path $root $sigName))
    }
    Assert-Installation $old
    $handle = [IO.File]::OpenRead((Join-Path $installPath 'arem_hook.dll'))
    try { Assert-Rejected 'Open' } finally { $handle.Dispose() }
    Assert-Installation $old
    # Inject a failure only in the final verification of the newly installed files.
    & {
        function Get-FileHash {
            param($LiteralPath, $InputStream, $Algorithm)
            if ($LiteralPath -eq (Join-Path $installPath 'AREM-VERSION.txt')) { throw 'Injected post-install failure' }
            Microsoft.PowerShell.Utility\Get-FileHash @PSBoundParameters
        }
        Assert-Rejected 'Injected post-install failure'
    }
    Assert-Installation $old
    $update = & $updater -InstallDir $installPath -Package $archive
    Assert-Installation $new
    if ($update.From -ne 'legacy' -or $update.To -ne '2.0.0') { throw 'Unexpected versions' }
    $archive = Join-Path $root 'Arem-1.0.0-windows-x64.zip'
    Set-Content -LiteralPath $version -Value '1.0.0' -Encoding ascii
    Write-TestManifest $source $payload
    Write-TestPackage
    Assert-Rejected 'Downgrade'
    Assert-Installation $new
    $restore = & $updater -InstallDir $installPath -RollbackFrom $update.Backup
    Assert-Installation $old
    if (Test-Path -LiteralPath (Join-Path $installPath 'AREM-VERSION.txt')) { throw 'Legacy restore was incomplete' }
    $restoreBack = & $updater -InstallDir $installPath -RollbackFrom $restore.Backup
    Assert-Installation $new
    $legacyBackup = $restoreBack.Backup

    # Build the split-runtime package (7 managed files plus SHA256SUMS.txt).
    $splitFiles = $payload + @('arem-runtime.exe')
    $runtime = Join-Path $source 'arem-runtime.exe'
    $runtimeBytes = [IO.File]::ReadAllBytes((Join-Path $source 'arem-app.exe'))
    $runtimeBytes[127] = 3
    [IO.File]::WriteAllBytes($runtime, $runtimeBytes)
    $archive = Join-Path $root 'Arem-3.0.0-windows-x64.zip'
    Set-Content -LiteralPath $version -Value '3.0.0' -Encoding ascii
    Write-TestManifest $source $splitFiles
    Write-TestPackage
    $splitManifest = (Get-FileHash -LiteralPath (Join-Path $source 'SHA256SUMS.txt')).Hash

    # A runtime byte change without a matching manifest entry is rejected.
    $runtimeBytes[127] = 9
    [IO.File]::WriteAllBytes($runtime, $runtimeBytes)
    Write-TestPackage
    Assert-Rejected 'SHA256 mismatch'
    $runtimeBytes[127] = 3
    [IO.File]::WriteAllBytes($runtime, $runtimeBytes)
    Write-TestManifest $source $splitFiles
    Write-TestPackage

    # A DLL must never masquerade as the runtime executable.
    [IO.File]::Copy((Join-Path $source 'arem_hook.dll'), $runtime, $true)
    Write-TestManifest $source $splitFiles
    Write-TestPackage
    Assert-Rejected 'Wrong EXE/DLL type'
    [IO.File]::WriteAllBytes($runtime, $runtimeBytes)
    Write-TestManifest $source $splitFiles
    Write-TestPackage

    # The same entry count with a renamed member is still not a valid package.
    $license = Join-Path $source 'LICENSE'
    $unknown = Join-Path $source 'UNKNOWN.bin'
    [IO.File]::Move($license, $unknown)
    Write-TestPackage
    Assert-Rejected 'Unexpected ZIP file count'
    [IO.File]::Move($unknown, $license)
    Write-TestPackage

    $splitUpdate = & $updater -InstallDir $installPath -Package $archive
    Assert-Installation $splitManifest
    if ($splitUpdate.From -ne '2.0.0' -or $splitUpdate.To -ne '3.0.0') { throw 'Unexpected split versions' }
    if (!(Test-Path -LiteralPath (Join-Path $installPath 'arem-runtime.exe'))) { throw 'Runtime was not installed' }
    $runtimeHandle = [IO.File]::OpenRead((Join-Path $installPath 'arem-runtime.exe'))
    try { Assert-Rejected 'Open' } finally { $runtimeHandle.Dispose() }
    Assert-Installation $splitManifest
    $toSingle = & $updater -InstallDir $installPath -RollbackFrom $splitUpdate.Backup
    Assert-Installation $new
    if (Test-Path -LiteralPath (Join-Path $installPath 'arem-runtime.exe')) {
        throw 'Runtime survived a split-to-single rollback'
    }
    if ($toSingle.From -ne '3.0.0' -or $toSingle.To -ne '2.0.0') { throw 'Unexpected single rollback versions' }
    # A stale runtime next to a six-file manifest is unmanaged, not silently kept.
    $orphan = Join-Path $installPath 'arem-runtime.exe'
    [IO.File]::WriteAllBytes($orphan, $runtimeBytes)
    Assert-Rejected 'Unmanaged file'
    [IO.File]::Delete($orphan)
    Assert-Installation $new
    $toLegacy = & $updater -InstallDir $installPath -RollbackFrom $legacyBackup
    Assert-Installation $old
    foreach ($name in @('arem-runtime.exe', 'AREM-VERSION.txt', 'Update-Arem.ps1')) {
        if (Test-Path -LiteralPath (Join-Path $installPath $name)) { throw "Legacy rollback left $name" }
    }
    $null = & $updater -InstallDir $installPath -RollbackFrom $toSingle.Backup
    Assert-Installation $splitManifest
    if (!(Test-Path -LiteralPath (Join-Path $installPath 'arem-runtime.exe'))) { throw 'Runtime was not restored' }

    # Inject a failure only while the newly installed runtime is verified.
    $runtimeBytes[127] = 4
    [IO.File]::WriteAllBytes($runtime, $runtimeBytes)
    $archive = Join-Path $root 'Arem-4.0.0-windows-x64.zip'
    Set-Content -LiteralPath $version -Value '4.0.0' -Encoding ascii
    Write-TestManifest $source $splitFiles
    Write-TestPackage
    & {
        function Get-FileHash {
            param($LiteralPath, $InputStream, $Algorithm)
            if (!$InputStream -and $LiteralPath -eq (Join-Path $installPath 'arem-runtime.exe')) {
                $bytes = [IO.File]::ReadAllBytes($LiteralPath)
                if ($bytes[127] -eq 4) { throw 'Injected runtime post-install failure' }
            }
            Microsoft.PowerShell.Utility\Get-FileHash @PSBoundParameters
        }
        Assert-Rejected 'Injected runtime post-install failure'
    }
    Assert-Installation $splitManifest
    if ([IO.File]::ReadAllBytes((Join-Path $installPath 'arem-runtime.exe'))[127] -ne 3) {
        throw 'Atomic rollback left the wrong runtime'
    }

    # Rebuild the 3.0.0 split package for the fresh-process and uninstall checks.
    $runtimeBytes[127] = 3
    [IO.File]::WriteAllBytes($runtime, $runtimeBytes)
    $archive = Join-Path $root 'Arem-3.0.0-windows-x64.zip'
    Set-Content -LiteralPath $version -Value '3.0.0' -Encoding ascii
    Write-TestManifest $source $splitFiles
    Write-TestPackage
    $splitArchive = $archive
    $winPS = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    & $winPS -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $updater -InstallDir $installPath -Package $splitArchive -VerifyOnly | Out-Null
    if ($LASTEXITCODE) { throw 'Fresh Windows PowerShell split verification failed' }

    $freshSplit = Join-Path $root 'New split installation'
    $null = & $updater -InstallDir $freshSplit -Package $splitArchive -Install -VerifyOnly
    if (Test-Path -LiteralPath $freshSplit) { throw 'Verify-only created the split installation' }
    $null = & $updater -InstallDir $freshSplit -Package $splitArchive -Install
    $splitStartup = & $updater -InstallDir $freshSplit -Startup Enable -VerifyOnly
    if ($splitStartup.Enabled -or $splitStartup.Command -ne ('"' + $freshSplit + '\arem-runtime.exe" --runtime')) {
        throw 'Wrong split startup command'
    }
    $splitRuntimeStartup = '"' + (Join-Path $freshSplit 'arem-runtime.exe') + '" --runtime'
    $splitLegacyStartup = '"' + (Join-Path $freshSplit 'arem-app.exe') + '" --runtime'
    Clear-RunArem
    $startup = & $updater -InstallDir $freshSplit -Startup Status
    if ($startup.Enabled -or $startup.Command -ne $splitRuntimeStartup) {
        throw 'Wrong disabled split startup status'
    }
    $startup = & $updater -InstallDir $freshSplit -Startup Enable
    if (!$startup.Enabled -or $startup.Command -ne $splitRuntimeStartup -or
        (Read-RunArem) -ne $splitRuntimeStartup) {
        throw 'Wrong direct runtime startup enable'
    }
    $startup = & $updater -InstallDir $freshSplit -Startup Status
    if (!$startup.Enabled -or $startup.Command -ne $splitRuntimeStartup) {
        throw 'Wrong direct runtime startup status'
    }
    $startup = & $updater -InstallDir $freshSplit -Startup Disable
    if ($startup.Enabled -or (Read-RunArem)) {
        throw 'Wrong direct runtime startup disable'
    }
    # A legacy same-folder arem-app.exe --runtime entry is owned, reported as
    # active, and migrated in place by Enable.
    Set-RunArem $splitLegacyStartup
    $startup = & $updater -InstallDir $freshSplit -Startup Status
    if (!$startup.Enabled -or $startup.Command -ne $splitLegacyStartup) {
        throw 'Legacy same-folder startup was not recognized'
    }
    $startup = & $updater -InstallDir $freshSplit -Startup Enable
    if (!$startup.Enabled -or $startup.Command -ne $splitRuntimeStartup -or
        (Read-RunArem) -ne $splitRuntimeStartup) {
        throw 'Legacy startup was not migrated to the runtime'
    }
    Set-RunArem $splitLegacyStartup
    $startup = & $updater -InstallDir $freshSplit -Startup Disable
    if ($startup.Enabled -or (Read-RunArem)) {
        throw 'Legacy same-folder startup was not disabled'
    }
    # Foreign-folder entries are rejected by both Enable and Disable.
    $foreignStartup = '"' + (Join-Path $root 'Other Arem') + '\arem-runtime.exe" --runtime'
    Set-RunArem $foreignStartup
    Assert-Throws { & $updater -InstallDir $freshSplit -Startup Enable } 'another installation'
    Assert-Throws { & $updater -InstallDir $freshSplit -Startup Disable } 'another installation'
    if ((Read-RunArem) -ne $foreignStartup) { throw 'Foreign startup entry changed' }
    $startup = & $updater -InstallDir $freshSplit -Startup Status
    if ($startup.Enabled) { throw 'Foreign startup entry was reported enabled' }
    # Uninstall must refuse either same-folder entry while it is active.
    Set-RunArem $splitLegacyStartup
    Assert-Throws { & $updater -InstallDir $freshSplit -Uninstall } 'Disable startup'
    Set-RunArem $splitRuntimeStartup
    Assert-Throws { & $updater -InstallDir $freshSplit -Uninstall } 'Disable startup'
    Clear-RunArem
    [IO.File]::WriteAllText((Join-Path $freshSplit 'user note.txt'), 'keep me')
    $removedSplit = & $updater -InstallDir $freshSplit -Uninstall
    if (!(Test-Path -LiteralPath (Join-Path $removedSplit.Backup 'arem-runtime.exe')) -or
        (Test-Path -LiteralPath (Join-Path $freshSplit 'arem-runtime.exe')) -or
        (Test-Path -LiteralPath (Join-Path $freshSplit 'arem-app.exe')) -or
        [IO.File]::ReadAllText((Join-Path $freshSplit 'user note.txt')) -ne 'keep me') {
        throw 'Unsafe split uninstall'
    }

    Add-Content -LiteralPath (Join-Path $installPath 'arem_hook.dll') -Value 'changed' -Encoding ascii
    Assert-Rejected 'SHA256 mismatch'

    # VERIFY-ONLY MUST never need or open the private key.
    $releaseDir = Join-Path $root 'Release assets'
    $releaseSource = Join-Path $root 'Release source'
    $null = New-Item -ItemType Directory -Path $releaseDir, $releaseSource
    Set-Content -LiteralPath (Join-Path $releaseSource 'AREM-VERSION.txt') -Value '9.9.9' -Encoding ascii
    $releaseZip = Join-Path $releaseDir 'Arem-9.9.9-windows-x64.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($releaseSource, $releaseZip)
    $releaseSetup = Join-Path $releaseDir 'Arem-9.9.9-windows-x64-setup.exe'
    [IO.File]::WriteAllBytes($releaseSetup, [byte[]](1..16))
    foreach ($path in @($releaseZip, $releaseSetup)) {
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        Set-Content -LiteralPath "$path.sha256" -Value "$hash  $([IO.Path]::GetFileName($path))" -Encoding ascii
    }
    Assert-Throws { & $signer -Directory $releaseDir -Version '9.9.9' -VerifyOnly } 'Missing signature'
    if (Get-ChildItem -LiteralPath $releaseDir -Filter '*.sig') {
        throw 'Verify-only generated a signature'
    }
    $zipSignature = "$releaseZip.sha256.sig"
    $setupSignature = "$releaseSetup.sha256.sig"
    [IO.File]::WriteAllBytes($zipSignature, (New-Object byte[] 64))
    [IO.File]::WriteAllBytes($setupSignature, (New-Object byte[] 64))
    $before = (Get-FileHash -LiteralPath $zipSignature).Hash
    Assert-Throws { & $signer -Directory $releaseDir -Version '9.9.9' -VerifyOnly } 'Invalid signature'
    if ((Get-FileHash -LiteralPath $zipSignature).Hash -ne $before) {
        throw 'Verify-only changed an existing signature'
    }

    if (Get-ChildItem -LiteralPath $root | Where-Object Name -Match '\.staging-|\.update\.lock$') {
        throw 'Temporary files left behind'
    }
    Write-Output 'Portable verification, signing checks, upgrade, rollback, and restore passed.'
} finally {
    $restoreKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($runKeyPath)
    if ($null -ne $restoreKey) {
        try {
            if ($savedAremExists) {
                $restoreKey.SetValue('Arem', $savedAremValue, [Microsoft.Win32.RegistryValueKind]::String)
            } else {
                $restoreKey.DeleteValue('Arem', $false)
            }
        } finally { $restoreKey.Dispose() }
    }
    $resolved = (Resolve-Path -LiteralPath $root).Path
    if ($resolved -eq $root -and [IO.Path]::GetFileName($resolved) -match '^Arem update [0-9a-f]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
