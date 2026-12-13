#Requires -Version 5.1
# Synthetic PE headers only. No Arem binaries, settings, or Explorer integration needed.
$ErrorActionPreference = 'Stop'
$updater = Join-Path $PSScriptRoot 'Update-Arem.ps1'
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

function Assert-Installation($Expected) {
    $actual = (Get-FileHash -LiteralPath (Join-Path $installPath 'SHA256SUMS.txt')).Hash
    if ($actual -ne $Expected) { throw 'Wrong installed manifest' }
    if ([IO.File]::ReadAllText((Join-Path $installPath 'local notes.txt')) -ne 'user data') {
        throw 'Unmanaged file changed'
    }
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$null = New-Item -ItemType Directory -Path $root
try {
    $null = New-Item -ItemType Directory -Path $installPath, $source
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
        function Invoke-RestMethod {
            @{ tag_name = 'v2.0.0'; assets = @(
                @{ name = $name; browser_download_url = $url; digest = "sha256:$expected" }
                @{ name = "$name.sha256"; browser_download_url = "$url.sha256" }
            ) }
        }
        function Invoke-WebRequest {
            param([switch] $UseBasicParsing, $Uri, $OutFile, $TimeoutSec)
            [IO.File]::Copy((Join-Path $root ([IO.Path]::GetFileName($Uri))), $OutFile)
        }
        $latest = & $updater -InstallDir $installPath -Latest -CheckOnly
        if (!$latest.Available -or $latest.To -ne '2.0.0') { throw 'Update detection failed' }
        $null = & $updater -InstallDir $installPath -Latest -VerifyOnly
        $expected = '0' * 64
        try {
            $null = & $updater -InstallDir $installPath -Latest
            throw 'Accepted wrong digest'
        } catch { if ($_.Exception.Message -notmatch 'Release digest mismatch') { throw } }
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
    $null = & $updater -InstallDir $installPath -RollbackFrom $restore.Backup
    Assert-Installation $new
    Add-Content -LiteralPath (Join-Path $installPath 'arem_hook.dll') -Value 'changed' -Encoding ascii
    Assert-Rejected 'SHA256 mismatch'
    if (Get-ChildItem -LiteralPath $root | Where-Object Name -Match '\.staging-|\.update\.lock$') {
        throw 'Temporary files left behind'
    }
    Write-Output 'Portable verification, rejection, upgrade, rollback, and restore passed.'
} finally {
    $resolved = (Resolve-Path -LiteralPath $root).Path
    if ($resolved -eq $root -and [IO.Path]::GetFileName($resolved) -match '^Arem update [0-9a-f]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
