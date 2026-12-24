#Requires -Version 5.1
<#
.SYNOPSIS
    Roadmap Wave 5 D-01 dual-layer 150ms performance retest:
    - Layer 1 (Arem-controlled): service probe -> popup visible (internal --menu-timings).
    - Layer 2 (User-perceived): right-button release -> popup window hit -> screen pixel change.
    - Standard scenario (local TXT, fresh isolated Explorer, active 3rd-party COM extensions,
      ready arem-runtime.exe with Studio closed) vs No-3rd-Party-COM-Extensions control
      (isolated strictly via HKCU\Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked).
    - Alternating comparison against Windows Native classic menu and Nilesoft Shell 1.9.18.
    - Never drops or hides slow/failed samples. Always restores HKCU registry, Blocked key,
      %APPDATA%\Arem\config.toml, and the user's original tray in finally.
    - -StandardOnly runs only steps 2 (standard cold) and 4 (standard warm) for all three
      products, with native_renderer="enabled", no COM blocking, and a compact samples JSON.
      It refuses to start while Arem is running, stops only the runtime it launched, and
      never kills Explorer, restarts the desktop shell, or closes other windows/processes.
    - -StandardOnly also accepts -Scene File|Folder|Background|Png|Zip|Exe (default File; explicit
      -Scene requires -StandardOnly) and -AremOnly (arem_runtime cold/warm only; requires
      -StandardOnly and cannot be combined with -BaselineDistDir). Png/Zip/Exe create a single
      temporary sample: embedded valid 1x1 PNG, tiny ZIP with a plain TXT entry, or a copy of this
      build's runtime as sample.exe that is never executed.
    - -FileMode CustomFirst uses 220 ms pointer dwell for all products and opts Arem into
      custom-first for the selected extension. Use popup_height_px to distinguish full menus.
    - Optional runtime --menu-timings line "AremShellPhasesUs 123 456 789 1011" (microseconds)
      populates shell_selection_ms / shell_setup_ms / shell_wait_query_ms / shell_query_to_probe_ms
      and click_to_shell_init_ms (release -> this extension's Initialize estimate) per sample.
      Missing, malformed, or overflowing phase data yields null fields; click_to_shell_init_ms is
      also null when unestimable, negative, or not from the same round. SampleObservation
      OwnerThreadCpuMs / ExplorerCpuMs populate owner_thread_cpu_ms / explorer_cpu_ms for valid
      samples (0 preserved; missing, negative, or unavailable -> null).
#>
[CmdletBinding()]
param(
    [string] $DistDir = 'D:\cargo-target\Arem-wave1\dist',
    [string] $LeanDir = 'D:\cargo-target\Arem-wave1\dist-lean',
    [string] $OutDir = 'docs\baselines\wave1-cedb8a7',
    [int] $ColdCount = 15,
    [int] $RecycledCount = 15,
    [int] $WarmCount = 30,
    [int] $ControlColdCount = 15,
    [int] $ControlWarmCount = 15,
    [string] $RunId = '',
    [string] $BaselineDistDir = '',
    [ValidateSet('File', 'Folder', 'Background', 'Png', 'Zip', 'Exe')]
    [string] $Scene = 'File',
    [ValidateSet('Normal', 'Fast', 'Light', 'CustomFirst')]
    [string] $FileMode = 'Normal',
    [switch] $AremOnly,
    [switch] $StandardOnly,
    [switch] $ProfileModules
)

$ErrorActionPreference = 'Stop'
if ($PSBoundParameters.ContainsKey('Scene') -and -not $StandardOnly) {
    throw '-Scene is only valid together with -StandardOnly.'
}
if ($AremOnly -and -not $StandardOnly) {
    throw '-AremOnly is only valid together with -StandardOnly.'
}
if ($ProfileModules -and (-not $StandardOnly -or -not $AremOnly)) {
    throw '-ProfileModules is only valid together with -StandardOnly -AremOnly.'
}
if ($FileMode -in @('Fast','Light') -and (-not $StandardOnly -or -not $AremOnly)) {
    throw 'Fast and Light modes are only valid together with -StandardOnly -AremOnly.'
}
if ($AremOnly -and $PSBoundParameters.ContainsKey('BaselineDistDir')) {
    throw '-AremOnly cannot be combined with -BaselineDistDir.'
}
if ($PSBoundParameters.ContainsKey('BaselineDistDir') -and -not $StandardOnly) {
    throw '-BaselineDistDir is only valid together with -StandardOnly.'
}
if (Get-Process -Name 'LogonUI' -ErrorAction SilentlyContinue) {
    throw "Windows lock screen (LogonUI) is active. Unlock the desktop before running live D-01 benchmarks."
}
$script:standardOnly = [bool]$StandardOnly
$script:aremOnly = [bool]$AremOnly
$script:scene = switch ($Scene.ToLowerInvariant()) {
    'folder' { 'Folder' }
    'background' { 'Background' }
    'png' { 'Png' }
    'zip' { 'Zip' }
    'exe' { 'Exe' }
    default { 'File' }
}
if ($PSBoundParameters.ContainsKey('FileMode') -and $script:scene -notin @('File', 'Png', 'Zip', 'Exe')) {
    throw '-FileMode is only valid with -Scene File, Png, Zip, or Exe.'
}
$script:fileMode = switch ($FileMode.ToLowerInvariant()) {
    'customfirst' { 'CustomFirst' }
    'fast' { 'Fast' }
    'light' { 'Light' }
    default { 'Normal' }
}
if ($script:fileMode -eq 'CustomFirst' -and -not $StandardOnly) {
    throw 'CustomFirst requires -StandardOnly.'
}
$script:hoverMs = if ($script:fileMode -eq 'CustomFirst') { 220 } else { 35 }
$script:profileModules = [bool]$ProfileModules
$script:compareMode = [bool]($script:standardOnly -and $PSBoundParameters.ContainsKey('BaselineDistDir'))
if ($script:compareMode -and [string]::IsNullOrWhiteSpace($BaselineDistDir)) {
    throw '-BaselineDistDir must be a non-empty directory path when used with -StandardOnly.'
}
$script:activeBuild = $null
$script:activeBuildLabel = $null
$script:activeHookSha256 = $null
$script:startedRuntimePids = [System.Collections.Generic.List[int]]::new()
if ($script:standardOnly) {
    $runningArem = @(Get-Process -Name 'arem-app','arem-runtime' -ErrorAction SilentlyContinue)
    if ($runningArem.Count -gt 0) {
        $detail = ($runningArem | ForEach-Object { "$($_.ProcessName)(PID $($_.Id))" }) -join ', '
        throw "-StandardOnly refuses to run while Arem is already running ($detail). Exit Arem first."
    }
}
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$distPath = (Resolve-Path -LiteralPath $DistDir).Path
$baselineDistPath = $null
$baselineRuntimeExe = $null
$baselineAppExe = $null
$baselineHookDll = $null
if ($script:compareMode) {
    if (-not (Test-Path -LiteralPath $BaselineDistDir -PathType Container)) {
        throw "Missing baseline dist directory: $BaselineDistDir"
    }
    $baselineDistPath = (Resolve-Path -LiteralPath $BaselineDistDir).Path
    $baselineRuntimeExe = Join-Path $baselineDistPath 'arem-runtime.exe'
    $baselineAppExe = Join-Path $baselineDistPath 'arem-app.exe'
    $baselineHookDll = Join-Path $baselineDistPath 'arem_hook.dll'
}
$leanPath = if (Test-Path -LiteralPath $LeanDir) { (Resolve-Path -LiteralPath $LeanDir).Path } else { $null }
$runtimeExe = Join-Path $distPath 'arem-runtime.exe'
$appExe = Join-Path $distPath 'arem-app.exe'
$hookDll = Join-Path $distPath 'arem_hook.dll'
$minimalBase = Join-Path $repoRoot 'docs\baselines\wave1-cedb8a7\minimal-equivalent.toml'
$nilesoftDll = Join-Path $env:ProgramFiles 'Nilesoft Shell\shell.dll'

$requiredFiles = @($runtimeExe, $appExe, $hookDll, $minimalBase)
if ($script:compareMode) { $requiredFiles += @($baselineRuntimeExe, $baselineAppExe, $baselineHookDll) }
foreach ($req in $requiredFiles) {
    if (-not (Test-Path -LiteralPath $req -PathType Leaf)) { throw "Missing required file: $req" }
}
$hasNilesoft = Test-Path -LiteralPath $nilesoftDll -PathType Leaf
if ($script:standardOnly -and -not $script:compareMode -and -not $script:aremOnly -and -not $hasNilesoft) {
    throw "-StandardOnly needs Nilesoft Shell at $nilesoftDll to measure all three products."
}
$script:rendererMode = if ($script:standardOnly) { 'enabled' } else { 'trial_local_files' }

$builds = [ordered]@{}
if ($script:compareMode) {
    $buildSpecs = @(
        @{ Label = 'baseline'; Dist = $baselineDistPath; Runtime = $baselineRuntimeExe; App = $baselineAppExe; Hook = $baselineHookDll },
        @{ Label = 'candidate'; Dist = $distPath; Runtime = $runtimeExe; App = $appExe; Hook = $hookDll }
    )
    foreach ($spec in $buildSpecs) {
        $builds[$spec.Label] = [pscustomobject]@{
            label = $spec.Label
            dist_dir = $spec.Dist
            runtime_exe = $spec.Runtime
            app_exe = $spec.App
            hook_dll = $spec.Hook
            runtime_sha256 = (Get-FileHash -LiteralPath $spec.Runtime -Algorithm SHA256).Hash.ToLowerInvariant()
            app_sha256 = (Get-FileHash -LiteralPath $spec.App -Algorithm SHA256).Hash.ToLowerInvariant()
            hook_sha256 = (Get-FileHash -LiteralPath $spec.Hook -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
}

if (-not $RunId) { $RunId = 'd01-retest-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') }
$outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName WindowsBase

$a02Source = Get-Content -LiteralPath (Join-Path $repoRoot 'scripts\run-a02-baseline.ps1') -Raw
if ($a02Source -match '(?s)\$nativeCs = @"\r?\n(.*?)\r?\n"@') {
    $nativeCs = $Matches[1]
    if ($nativeCs -notmatch '(?m)^\s*public\s+long\s+ClickUpUnixUs\s*;') {
        throw 'A02Native SampleObservation is missing the ClickUpUnixUs field.'
    }
    Add-Type -TypeDefinition $nativeCs -ErrorAction Stop
    $observationType = [A02Native].GetNestedType('SampleObservation')
    $clickUpField = if ($observationType) { $observationType.GetField('ClickUpUnixUs') } else { $null }
    if (-not $clickUpField) { throw 'A02Native SampleObservation.ClickUpUnixUs field was not compiled.' }
} else {
    throw "Could not extract A02Native helper from run-a02-baseline.ps1"
}
[A02Native]::InitDpi()
if (-not ('AremBench.TestFocus' -as [type])) {
    Add-Type -Name TestFocus -Namespace AremBench -MemberDefinition '[DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr hWnd, bool fAltTab);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd,IntPtr after,int x,int y,int w,int h,uint flags);
[DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int v,int cb);'
}

$desktopShellPid = [A02Native]::GetDesktopShellPid()
if ($desktopShellPid -eq 0) { throw "Could not identify desktop shell Explorer PID." }

$runTempSuffix = [Guid]::NewGuid().ToString('N').Substring(0, 12)
$benchDir = Join-Path ([IO.Path]::GetTempPath()) "arem-d01-bench-$runTempSuffix"
$benchTitle = "arem-d01-bench-$runTempSuffix"
New-Item -ItemType Directory -Path $benchDir | Out-Null
$benchFolder = if ($script:scene -eq 'Folder') { Join-Path $benchDir 'AremBenchFolder' } else { $null }
$benchSampleName = $null
$benchSamplePath = $null
$benchLocatorNames = @()
if ($script:scene -eq 'Folder') {
    New-Item -ItemType Directory -Path $benchFolder | Out-Null
} elseif ($script:scene -ne 'Background') {
    $benchSampleName = switch ($script:scene) {
        'Png' { 'sample.png' }
        'Zip' { 'sample.zip' }
        'Exe' { 'sample.exe' }
        default { 'sample.txt' }
    }
    $benchSamplePath = Join-Path $benchDir $benchSampleName
    $benchLocatorNames = @($benchSampleName, [IO.Path]::GetFileNameWithoutExtension($benchSampleName))
    if ($script:scene -eq 'Png') {
        $pngBase64 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII='
        [IO.File]::WriteAllBytes($benchSamplePath, [Convert]::FromBase64String($pngBase64))
    } elseif ($script:scene -eq 'Zip') {
        $zip = [IO.Compression.ZipFile]::Open($benchSamplePath, [IO.Compression.ZipArchiveMode]::Create)
        try {
            $entry = $zip.CreateEntry('note.txt')
            $stream = $entry.Open()
            try {
                $bytes = [Text.UTF8Encoding]::new($false).GetBytes("Arem Wave 5 D-01 deterministic local ZIP sample.`r`n")
                $stream.Write($bytes, 0, $bytes.Length)
            } finally { $stream.Dispose() }
        } finally { $zip.Dispose() }
    } elseif ($script:scene -eq 'Exe') {
        Copy-Item -LiteralPath $runtimeExe -Destination $benchSamplePath -Force
    } else {
        [IO.File]::WriteAllText($benchSamplePath, "Arem Wave 5 D-01 deterministic local TXT sample.`r`n", [Text.UTF8Encoding]::new($false))
    }
}

$backupDir = Join-Path ([IO.Path]::GetTempPath()) "arem-d01-backup-$RunId-$runTempSuffix"
New-Item -ItemType Directory -Path $backupDir | Out-Null

$configPath = Join-Path $env:APPDATA 'Arem\config.toml'
$configDir = Split-Path -Parent $configPath
$hadConfigDir = Test-Path -LiteralPath $configDir -PathType Container
$configBackup = Join-Path $backupDir 'config.toml.bak'
$hadConfig = Test-Path -LiteralPath $configPath -PathType Leaf
if ($hadConfig) { Copy-Item -LiteralPath $configPath -Destination $configBackup -Force }

$origAremProcs = @(Get-Process -Name 'arem-app','arem-runtime' -ErrorAction SilentlyContinue | ForEach-Object {
    $p = ''; try { $p = $_.MainModule.FileName } catch {}
    [pscustomobject]@{ Pid = $_.Id; Name = $_.ProcessName; Path = $p }
})
$gitSha = (& git -C $repoRoot rev-parse --short HEAD 2>$null).Trim()

# Back up HKCU Shell Extensions\Blocked state (for 100% safe HKCU-only no-3rd-party-COM control)
$blockedSubKey = 'Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked'
$blockedPsPath = "HKCU:\$blockedSubKey"
$hadBlockedKey = Test-Path -LiteralPath $blockedPsPath
$origBlockedValues = [ordered]@{}
if ($hadBlockedKey) {
    $props = Get-ItemProperty -LiteralPath $blockedPsPath -ErrorAction SilentlyContinue
    if ($props) {
        foreach ($prop in $props.PSObject.Properties) {
            if ($prop.Name -notlike 'PS*') { $origBlockedValues[$prop.Name] = [string]$prop.Value }
        }
    }
}

# Third-party COM ContextMenuHandlers detected on this machine (never blocks Arem/Nilesoft/Windows built-ins)
$thirdPartyComClsids = [ordered]@{
    '{5B69A6B4-393B-459C-8EBB-214237A9E7AC}' = 'Bandizip (AABdzCtx)'
    '{AF1D7D2F-6AE8-4BAA-ABFA-738201F4871C}' = 'WPS (kwpsshellext)'
    '{67F4D210-BFC2-4ADD-9A2A-C9B9E1F42C4F}' = 'Qing (qingshellext)'
    '{AA147FFB-0B1F-4BB1-9B1E-8D062B35C146}' = 'Qing (QingNseContextMenu)'
    '{CB3D0F55-BC2C-4C1A-85ED-23ED75B5106B}' = 'OneDrive (FileSyncEx)'
    '{5C6A637C-9780-4D0F-A379-4732EDCCE7C3}' = 'CloudMusic (cloudmusic)'
    '{18A3E590-F219-4105-9079-93DAFA51B9D6}' = 'Huorong (HRShell)'
    '{9F012318-CAA5-402C-9BF6-28EB36F61496}' = 'Huorong (HRShredShell)'
    '{6D85624F-305A-491d-8848-C1927AA0D790}' = 'BaiduNetdisk (YunShellExt)'
    '{58B6AAE3-C0BC-49E8-BEB1-751726BBD0D2}' = 'QuarkCloudDrive'
}
$thirdPartyModulePattern = 'bdz|kwps|qing|filesync|cloudmusic|hrshell|hrshred|yunshell|quark'

function Set-HkcuValue([string] $SubKey, [string] $Name, [string] $Value) {
    $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($SubKey, $true)
    try { $k.SetValue($Name, $Value, [Microsoft.Win32.RegistryValueKind]::String) } finally { $k.Close() }
}

function Delete-HkcuSubKeyTree([string] $SubKey) {
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($SubKey, $false)
}

function Set-ThirdPartyComBlocked([bool] $Block) {
    if ($Block) {
        $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($blockedSubKey, $true)
        try {
            foreach ($clsid in $thirdPartyComClsids.Keys) {
                $k.SetValue($clsid, '', [Microsoft.Win32.RegistryValueKind]::String)
            }
        } finally { $k.Close() }
    } else {
        Delete-HkcuSubKeyTree $blockedSubKey
        if ($hadBlockedKey) {
            $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($blockedSubKey, $true)
            try {
                foreach ($name in $origBlockedValues.Keys) {
                    $k.SetValue($name, $origBlockedValues[$name], [Microsoft.Win32.RegistryValueKind]::String)
                }
            } finally { $k.Close() }
        }
    }
    [A02Native]::NotifyAssocChanged()
    Start-Sleep -Milliseconds 120
}

function Set-HandlerMode([ValidateSet('windows_native', 'arem_runtime', 'nilesoft')][string] $Mode) {
    $targets = @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground', 'Folder')
    foreach ($t in $targets) {
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\Arem"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\@nilesoft.shell"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\ @nilesoft.shell"
    }
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'
    # Keep Win11 classic HMENU active across all products for apples-to-apples comparison
    Set-HkcuValue 'Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32' '' ''

    if ($Mode -eq 'arem_runtime') {
        Set-HkcuValue 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32' '' $hookDll
        Set-HkcuValue 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32' 'ThreadingModel' 'Apartment'
        foreach ($t in @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground')) {
            Set-HkcuValue "Software\Classes\$t\shellex\ContextMenuHandlers\Arem" '' '{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
        }
    } elseif ($Mode -eq 'nilesoft') {
        Set-HkcuValue 'Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}\InprocServer32' '' $nilesoftDll
        Set-HkcuValue 'Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}\InprocServer32' 'ThreadingModel' 'Apartment'
        foreach ($t in @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground')) {
            Set-HkcuValue "Software\Classes\$t\shellex\ContextMenuHandlers\@nilesoft.shell" '' '{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'
        }
    }
    [A02Native]::NotifyAssocChanged()
    Start-Sleep -Milliseconds 120
}

function Set-ActiveBuild($Build) {
    if (-not $Build) { throw 'Missing comparison build descriptor.' }
    foreach ($req in @($Build.runtime_exe, $Build.app_exe, $Build.hook_dll)) {
        if (-not (Test-Path -LiteralPath $req -PathType Leaf)) {
            throw "Missing required file for $($Build.label) build: $req"
        }
    }
    $script:runtimeExe = $Build.runtime_exe
    $script:appExe = $Build.app_exe
    $script:hookDll = $Build.hook_dll
    $script:activeBuild = $Build
    $script:activeBuildLabel = $Build.label
    $script:activeHookSha256 = $Build.hook_sha256
}

function Restore-RegistryFromBackup([string] $Dir) {
    $metaPath = Join-Path $Dir 'backup-manifest.json'
    if (-not (Test-Path -LiteralPath $metaPath)) { return }
    $meta = Get-Content -LiteralPath $metaPath -Raw | ConvertFrom-Json
    $targets = @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground', 'Folder')
    foreach ($t in $targets) {
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\Arem"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\@nilesoft.shell"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\ @nilesoft.shell"
    }
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'
    foreach ($entry in $meta) {
        if ($entry.existed -and $entry.exported) {
            $regFile = Join-Path $Dir $entry.name
            if (Test-Path -LiteralPath $regFile) {
                $null = Start-Process -FilePath 'reg.exe' -ArgumentList @('import', ('"' + $regFile + '"')) -WindowStyle Hidden -Wait -PassThru
            }
        }
    }
    [A02Native]::NotifyAssocChanged()
}

function Backup-StandardOnlyRegistry([string] $Dir) {
    $keys = [ordered]@{
        classic_clsid                = 'HKCU\Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}'
        arem_clsid                   = 'HKCU\Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
        nilesoft_clsid               = 'HKCU\Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'
        handlers_star                = 'HKCU\Software\Classes\*\shellex\ContextMenuHandlers'
        handlers_directory           = 'HKCU\Software\Classes\Directory\shellex\ContextMenuHandlers'
        handlers_directory_background = 'HKCU\Software\Classes\Directory\Background\shellex\ContextMenuHandlers'
        handlers_drive               = 'HKCU\Software\Classes\Drive\shellex\ContextMenuHandlers'
        handlers_desktopbackground   = 'HKCU\Software\Classes\DesktopBackground\shellex\ContextMenuHandlers'
        handlers_folder              = 'HKCU\Software\Classes\Folder\shellex\ContextMenuHandlers'
    }
    $manifest = @()
    foreach ($name in $keys.Keys) {
        $regKey = $keys[$name]
        $psPath = 'HKCU:\' + $regKey.Substring(5)
        $existed = Test-Path -LiteralPath $psPath
        $file = "$name.reg"
        if ($existed) {
            $dest = Join-Path $Dir $file
            $rp = Start-Process -FilePath 'reg.exe' -ArgumentList @('export', ('"' + $regKey + '"'), ('"' + $dest + '"'), '/y') -WindowStyle Hidden -Wait -PassThru
            if ($rp.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $dest -PathType Leaf) -or (Get-Item -LiteralPath $dest).Length -le 0) {
                throw "Registry export failed (exit $($rp.ExitCode)) for $regKey. Aborting -StandardOnly before any registry change."
            }
        }
        $manifest += [pscustomobject]@{
            name = $name
            key = $regKey
            file = $file
            existed = $existed
            kind = if ($name -like 'handlers_*') { 'handlers' } else { 'clsid' }
        }
    }
    $manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $Dir 'backup-manifest.json') -Encoding UTF8
    return $manifest
}

function Restore-StandardOnlyRegistry([string] $Dir, $Manifest) {
    $entries = @($Manifest)
    if ($entries.Count -eq 0) {
        throw 'StandardOnly registry backup manifest is empty; refusing to delete HKCU keys.'
    }
    $missingFiles = @($entries | Where-Object { $_.existed -and -not (Test-Path -LiteralPath (Join-Path $Dir $_.file) -PathType Leaf) })
    if ($missingFiles.Count -gt 0) {
        throw ("StandardOnly backup files are missing; refusing to delete HKCU keys: " + (($missingFiles | ForEach-Object { $_.file }) -join ', '))
    }
    $targets = @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground', 'Folder')
    foreach ($t in $targets) {
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\Arem"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\@nilesoft.shell"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\ @nilesoft.shell"
    }
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}'

    $failures = [System.Collections.Generic.List[string]]::new()
    foreach ($entry in $entries) {
        if (-not $entry.existed) { continue }
        $regFile = Join-Path $Dir $entry.file
        if (-not (Test-Path -LiteralPath $regFile -PathType Leaf)) {
            $failures.Add("missing backup $($entry.file) for $($entry.key)")
            continue
        }
        $rp = Start-Process -FilePath 'reg.exe' -ArgumentList @('import', ('"' + $regFile + '"')) -WindowStyle Hidden -Wait -PassThru
        if ($rp.ExitCode -ne 0) { $failures.Add("import failed (exit $($rp.ExitCode)) for $($entry.key)") }
    }
    foreach ($entry in @($entries | Where-Object { -not $_.existed -and $_.kind -eq 'handlers' })) {
        $psPath = 'HKCU:\' + $entry.key.Substring(5)
        if (-not (Test-Path -LiteralPath $psPath)) { continue }
        $hasChildren = @(Get-ChildItem -LiteralPath $psPath -ErrorAction SilentlyContinue).Count -gt 0
        $hasValues = @((Get-Item -LiteralPath $psPath).GetValueNames()).Count -gt 0
        if (-not $hasChildren -and -not $hasValues) { Remove-Item -LiteralPath $psPath -Force }
    }
    [A02Native]::NotifyAssocChanged()
    if ($failures.Count -gt 0) { throw ("Registry restore incomplete: " + ($failures -join '; ')) }
}

function Stop-AllArem {
    if ($script:standardOnly) { throw 'Stop-AllArem is not permitted in -StandardOnly mode.' }
    foreach ($p in (Get-Process -Name 'arem-app','arem-runtime' -ErrorAction SilentlyContinue)) {
        try { $p.Kill(); $p.WaitForExit(3000) | Out-Null } catch {}
    }
    Start-Sleep -Milliseconds 140
}

function Stop-TrackedRuntime {
    foreach ($procId in @($script:startedRuntimePids)) {
        $p = Get-Process -Id $procId -ErrorAction SilentlyContinue
        if ($p -and $p.ProcessName -eq 'arem-runtime') {
            try { $p.Kill(); $p.WaitForExit(3000) | Out-Null } catch {}
        }
        $script:startedRuntimePids.Remove($procId) | Out-Null
    }
    Start-Sleep -Milliseconds 140
}

function Stop-AremForMode {
    if ($script:standardOnly) { Stop-TrackedRuntime } else { Stop-AllArem }
}

function Invoke-RuntimeCli([string] $Arguments) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $runtimeExe
    $psi.Arguments = $Arguments
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    $p = [System.Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEnd()
    $err = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    [pscustomobject]@{
        ExitCode = $p.ExitCode
        Lines = @($out -split "`r?`n" | Where-Object { $_ -ne '' })
        StdErr = $err
    }
}

function Write-TrialConfig([string] $Renderer = 'trial_local_files') {
    $raw = Get-Content -LiteralPath $minimalBase -Raw -Encoding UTF8
    $cleaned = [regex]::Replace($raw, '(?m)^\s*native_renderer\s*=.*\r?\n?', '')
    $behaviorText = "[behavior]`nnative_renderer = `"$Renderer`""
    if ($script:fileMode -ne 'Normal') {
        $fileExt = switch ($script:scene) {
            'Png' { 'png' }
            'Zip' { 'zip' }
            'Exe' { 'exe' }
            default { 'txt' }
        }
        $fileModeKey = switch ($script:fileMode) {
            'CustomFirst' { 'custom_first_extensions' }
            'Fast' { 'fast_menu_extensions' }
            default { 'light_icon_extensions' }
        }
        $behaviorText += "`n$fileModeKey = [`"$fileExt`"]"
    }
    $patched = [regex]::Replace($cleaned, '(?m)^\[behavior\][ \t]*\r?$', $behaviorText, 1)
    if ($script:standardOnly -and $patched -notmatch '(?m)^native_renderer\s*=\s*"enabled"') {
        throw "Failed to apply native_renderer=`"enabled`" to the StandardOnly trial config."
    }
    if ($script:standardOnly -and -not (Test-Path -LiteralPath $configDir -PathType Container)) {
        New-Item -ItemType Directory -Path $configDir -Force | Out-Null
    }
    [IO.File]::WriteAllText($configPath, $patched, [Text.UTF8Encoding]::new($false))
}

function Start-FreshRuntime {
    Stop-AremForMode
    Write-TrialConfig $script:rendererMode
    $proc = Start-Process -FilePath $runtimeExe -ArgumentList '--runtime' -WindowStyle Hidden -PassThru
    if ($script:standardOnly) { $script:startedRuntimePids.Add($proc.Id) | Out-Null }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 5000) {
        $cli = Invoke-RuntimeCli '--menu-timings'
        if ($cli.ExitCode -eq 0 -and $cli.Lines.Count -gt 0) {
            Start-Sleep -Milliseconds 120
            return $proc
        }
        Start-Sleep -Milliseconds 40
    }
    throw "arem-runtime --runtime did not become ready within 5s"
}

function Get-RuntimeSnapshot([int] $ProcessId) {
    try {
        $p = Get-Process -Id $ProcessId -ErrorAction Stop
        $p.Refresh()
        $allMods = @()
        try { $allMods = @($p.Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() } | Sort-Object -Unique) } catch {}
        $gfxMods = @($allMods | Where-Object { $_ -in @('d3d11.dll','dxgi.dll','d2d1.dll','dwrite.dll','dcomp.dll','gdiplus.dll','uiautomationcore.dll') })
        return [ordered]@{
            pid = $ProcessId
            private_kib = [math]::Round($p.PrivateMemorySize64 / 1024.0, 1)
            private_mib = [math]::Round($p.PrivateMemorySize64 / 1MB, 3)
            working_set_kib = [math]::Round($p.WorkingSet64 / 1024.0, 1)
            handles = $p.HandleCount
            total_modules = $allMods.Count
            graphics_modules = $gfxMods
        }
    } catch {
        return [ordered]@{ pid = $ProcessId; private_kib = $null; private_mib = $null; working_set_kib = $null; handles = $null; total_modules = 0; graphics_modules = @() }
    }
}

function Get-ExplorerExtensionAudit([int] $PidValue) {
    $hooks = @()
    $thirdParty = @()
    try {
        $p = Get-Process -Id $PidValue -ErrorAction Stop
        foreach ($m in $p.Modules) {
            $mn = $m.ModuleName.ToLowerInvariant()
            $fn = $m.FileName
            if ($mn -in @('arem_hook.dll', 'shell.dll') -or $fn -match 'Nilesoft|Arem') {
                $hooks += [ordered]@{
                    name = $m.ModuleName
                    path = $fn
                    sha256 = (Get-FileHash -LiteralPath $fn -Algorithm SHA256).Hash.ToLowerInvariant()
                }
            }
            if ($mn -match $thirdPartyModulePattern) {
                $thirdParty += $m.ModuleName
            }
        }
    } catch {}
    [ordered]@{
        hook_modules = $hooks
        third_party_loaded = @($thirdParty | Sort-Object -Unique)
    }
}

function Get-ThirdPartyModuleNames([int] $PidValue) {
    try {
        $p = Get-Process -Id $PidValue -ErrorAction Stop
        $thirdParty = @()
        foreach ($m in $p.Modules) {
            $mn = $m.ModuleName.ToLowerInvariant()
            if ($mn -match $thirdPartyModulePattern) {
                $thirdParty += $m.ModuleName
            }
        }
        return ,@($thirdParty | Sort-Object -Unique)
    } catch {
        return $null
    }
}

function Test-ExplorerHookMatch([int] $PidValue, [string] $ExpectedPath, [string] $ExpectedSha256) {
    $audit = Get-ExplorerExtensionAudit $PidValue
    $hooks = @($audit.hook_modules | Where-Object { $_.name -ieq 'arem_hook.dll' })
    if ($hooks.Count -eq 0) {
        return [pscustomobject]@{ Ok = $false; Reason = 'hook_not_loaded'; Modules = @() }
    }
    $expectedFull = if ($ExpectedPath) { [IO.Path]::GetFullPath($ExpectedPath) } else { '' }
    foreach ($h in $hooks) {
        $actualFull = ''
        if ($h.path) { try { $actualFull = [IO.Path]::GetFullPath([string]$h.path) } catch {} }
        if ($actualFull -and $expectedFull -and $actualFull -ieq $expectedFull) {
            return [pscustomobject]@{ Ok = $true; Reason = ''; Modules = $hooks }
        }
        if ($ExpectedSha256 -and $h.sha256 -and ([string]$h.sha256 -ieq $ExpectedSha256)) {
            return [pscustomobject]@{ Ok = $true; Reason = ''; Modules = $hooks }
        }
    }
    return [pscustomobject]@{ Ok = $false; Reason = 'hook_mismatch'; Modules = $hooks }
}

function Locate-Item([IntPtr] $Hwnd, [string[]] $Names) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 6000) {
        try {
            $rootEl = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
            $cond = New-Object System.Windows.Automation.PropertyCondition(
                [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                [System.Windows.Automation.ControlType]::ListItem
            )
            $items = $rootEl.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
            for ($i = 0; $i -lt $items.Count; $i++) {
                $el = $items.Item($i)
                if ($Names -contains $el.Current.Name) {
                    $r = $el.Current.BoundingRectangle
                    if (-not $r.IsEmpty -and $r.Width -gt 10) {
                        return [pscustomobject]@{
                            X = [int][math]::Round($r.Left + [math]::Min(110.0, $r.Width / 2.0))
                            Y = [int][math]::Round($r.Top + ($r.Height / 2.0))
                            Element = $el
                        }
                    }
                }
            }
        } catch {}
        Start-Sleep -Milliseconds 100
    }
    throw "Could not locate Explorer item ($($Names -join ', '))"
}

function Find-BackgroundBlankPoint([IntPtr] $Hwnd, [int] $ExpectedPid) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $unsafeTypeNames = @(
        'ControlType.ListItem', 'ControlType.DataItem', 'ControlType.TreeItem',
        'ControlType.ScrollBar', 'ControlType.Thumb'
    )
    while ($sw.ElapsedMilliseconds -lt 6000) {
        try {
            $rootEl = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
            $rootOk = $false
            if ($rootEl) {
                $rootOk = ([int64]$rootEl.Current.NativeWindowHandle -eq $Hwnd.ToInt64())
                if ($rootOk -and $ExpectedPid -gt 0 -and [int]$rootEl.Current.ProcessId -ne $ExpectedPid) { $rootOk = $false }
            }
            if ($rootOk) {
                $idCond = [System.Windows.Automation.PropertyCondition]::new(
                    [System.Windows.Automation.AutomationElement]::AutomationIdProperty, 'ItemsView')
                $classCond = [System.Windows.Automation.PropertyCondition]::new(
                    [System.Windows.Automation.AutomationElement]::ClassNameProperty, 'UIItemsView')
                $listCond = [System.Windows.Automation.OrCondition]::new($idCond, $classCond)
                $itemCond = [System.Windows.Automation.PropertyCondition]::new(
                    [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                    [System.Windows.Automation.ControlType]::ListItem)
                $lists = $rootEl.FindAll([System.Windows.Automation.TreeScope]::Descendants, $listCond)
                $fractions = @(
                    @(0.35, 0.5), @(0.4, 0.5), @(0.5, 0.5), @(0.35, 0.4),
                    @(0.35, 0.6), @(0.45, 0.4), @(0.45, 0.6), @(0.25, 0.5),
                    @(0.5, 0.4), @(0.5, 0.6)
                )
                for ($li = 0; $li -lt $lists.Count; $li++) {
                    try {
                        $listEl = $lists.Item($li)
                        $lr = $listEl.Current.BoundingRectangle
                        if ($listEl.Current.IsOffscreen -or $lr.IsEmpty -or $lr.Width -lt 80 -or $lr.Height -lt 80) { continue }
                        if ([int]$listEl.Current.ProcessId -ne [int]$rootEl.Current.ProcessId) { continue }
                        if ($listEl.FindAll([System.Windows.Automation.TreeScope]::Descendants, $itemCond).Count -gt 0) { continue }
                        foreach ($frac in $fractions) {
                            $x = [int][math]::Round($lr.Left + $lr.Width * [double]$frac[0])
                            $y = [int][math]::Round($lr.Top + $lr.Height * [double]$frac[1])
                            if ($x -lt ($lr.Left + 6) -or $x -gt ($lr.Right - 6) -or $y -lt ($lr.Top + 6) -or $y -gt ($lr.Bottom - 6)) { continue }
                            if ([A02Native]::RootAt($x, $y).ToInt64() -ne $Hwnd.ToInt64()) { continue }
                            $hit = [System.Windows.Automation.AutomationElement]::FromPoint([System.Windows.Point]::new([double]$x, [double]$y))
                            if (-not $hit) { continue }
                            if ([int]$hit.Current.ProcessId -ne [int]$rootEl.Current.ProcessId -or $hit.Current.IsOffscreen) { continue }
                            $cur = $hit
                            $insideView = $false
                            $unsafe = $false
                            for ($depth = 0; $depth -lt 40 -and $null -ne $cur; $depth++) {
                                $ct = $cur.Current.ControlType
                                if ($unsafeTypeNames -contains $ct.ProgrammaticName) { $unsafe = $true; break }
                                if ([int]$cur.Current.ProcessId -ne [int]$rootEl.Current.ProcessId) { $unsafe = $true; break }
                                if ([System.Windows.Automation.Automation]::Compare($cur, $listEl)) { $insideView = $true; break }
                                $cur = [System.Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($cur)
                            }
                            if ($unsafe -or -not $insideView) { continue }
                            return [pscustomobject]@{ X = $x; Y = $y }
                        }
                    } catch {}
                }
            }
        } catch {}
        Start-Sleep -Milliseconds 100
    }
    throw 'Could not locate and verify a safe blank ItemsView point in the empty benchmark folder; refusing blind click.'
}

function Assert-ForegroundTarget([IntPtr] $Hwnd, [string] $Context) {
    if ($Hwnd -eq [IntPtr]::Zero) {
        throw "$Context aborted: target window handle is zero."
    }
    $title = [A02Native]::GetTitle($Hwnd)
    if ($title.IndexOf($benchTitle, [StringComparison]::OrdinalIgnoreCase) -lt 0) {
        throw "$Context aborted: refusing to activate a window whose title does not match this run's isolated benchmark window."
    }
    if ([int][A02Native]::GetPid($Hwnd) -eq [int]$desktopShellPid) {
        throw "$Context aborted: refusing to activate the desktop shell window."
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    if (([A02Native]::GetForegroundWindow()).ToInt64() -ne $Hwnd.ToInt64()) {
        $cloaked = 0
        $null = [AremBench.TestFocus]::DwmGetWindowAttribute($Hwnd, 14, [ref]$cloaked, 4)
        if ($cloaked -ne 0) {
            throw "$Context aborted: isolated test window is cloaked (another virtual desktop)."
        }
        [A02Native]::ShowWindow($Hwnd, 6) | Out-Null
        Start-Sleep -Milliseconds 90
        [A02Native]::ShowWindow($Hwnd, 9) | Out-Null
        [AremBench.TestFocus]::SetWindowPos($Hwnd, [IntPtr](-1), 0, 0, 0, 0, 67) | Out-Null
        [AremBench.TestFocus]::SwitchToThisWindow($Hwnd, $true)
        [AremBench.TestFocus]::SetWindowPos($Hwnd, [IntPtr](-2), 0, 0, 0, 0, 67) | Out-Null
        Start-Sleep -Milliseconds 150
        try { [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd).SetFocus() } catch {}
    }
    while ($sw.ElapsedMilliseconds -lt 2400) {
        if (([A02Native]::GetForegroundWindow()).ToInt64() -eq $Hwnd.ToInt64()) { return }
        [A02Native]::SetForegroundWindow($Hwnd) | Out-Null
        Start-Sleep -Milliseconds 50
    }
    $fg = [A02Native]::GetForegroundWindow()
    Write-Host "Window class $([A02Native]::GetClass($fg)), target $([A02Native]::GetClass($Hwnd))."
    throw "$Context aborted: isolated test window is not in the foreground (target=$($Hwnd.ToInt64()), foreground=$($fg.ToInt64()))."
}

function Invoke-MeasureRightClick([IntPtr] $Hwnd, [int] $X, [int] $Y, [string] $Expected, [int] $TimeoutMs) {
    if ($script:standardOnly) { Assert-ForegroundTarget $Hwnd 'Right-click measurement' }
    $root = [A02Native]::RootAt($X, $Y)
    if ($root.ToInt64() -ne $Hwnd.ToInt64()) {
        throw "test item covered before right-click (target=$($Hwnd.ToInt64()), root=$($root.ToInt64()))."
    }
    [A02Native]::MeasureRightClick($Hwnd, $X, $Y, $Expected, $TimeoutMs, $script:hoverMs)
}

function Open-IsolatedExplorer {
    if (-not $script:standardOnly) {
        foreach ($stale in [A02Native]::FindExplorerWindows($benchTitle, $desktopShellPid)) {
            $spid = [A02Native]::GetPid($stale)
            [A02Native]::CloseWindowAsync($stale)
            if ($spid -ne 0 -and $spid -ne $desktopShellPid) {
                try { (Get-Process -Id $spid -ErrorAction SilentlyContinue).WaitForExit(1500) | Out-Null } catch {}
            }
        }
    }
    $beforePids = @(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    Start-Process -FilePath "$env:SystemRoot\explorer.exe" -ArgumentList '/separate,shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}' | Out-Null
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $hwnd = [IntPtr]::Zero; $expPid = 0; $navigated = $false
    $shell = New-Object -ComObject Shell.Application
    while ($sw.ElapsedMilliseconds -lt 10000) {
        if (-not $navigated) {
            foreach ($w in @($shell.Windows())) {
                try {
                    $h = [IntPtr]([int64]$w.HWND)
                    if ($h -eq [IntPtr]::Zero) { continue }
                    $wpid = [int][A02Native]::GetPid($h)
                    if ($wpid -ne 0 -and $wpid -ne $desktopShellPid -and ($beforePids -notcontains $wpid)) {
                        $hwnd = $h; $expPid = $wpid; $w.Navigate($benchDir); $navigated = $true; break
                    }
                } catch {}
            }
        } else {
            if ([A02Native]::GetTitle($hwnd).IndexOf($benchTitle, [StringComparison]::OrdinalIgnoreCase) -ge 0) { break }
        }
        Start-Sleep -Milliseconds 60
    }
    if ($hwnd -eq [IntPtr]::Zero -or -not $navigated -or ([A02Native]::GetTitle($hwnd)).IndexOf($benchTitle, [StringComparison]::OrdinalIgnoreCase) -lt 0) { throw "Failed to open isolated Explorer" }
    try {
        [A02Native]::ShowWindow($hwnd, 9) | Out-Null
        [A02Native]::MoveWindow($hwnd, 60, 60, 1400, 960, $true) | Out-Null
        [A02Native]::SetForegroundWindow($hwnd) | Out-Null
        Start-Sleep -Milliseconds 250
        $pt = if ($script:scene -eq 'Background') {
            Assert-ForegroundTarget $hwnd 'Locating empty ItemsView'
            Find-BackgroundBlankPoint $hwnd $expPid
        } elseif ($script:scene -eq 'Folder') {
            Locate-Item $hwnd @('AremBenchFolder')
        } else {
            Locate-Item $hwnd $benchLocatorNames
        }
        [A02Native]::SetForegroundWindow($hwnd) | Out-Null
        $selectContext = if ($script:scene -eq 'Background') { 'Checking background point' } elseif ($script:scene -eq 'Folder') { 'Selecting AremBenchFolder' } else { "Selecting $benchSampleName" }
        if ($script:standardOnly) { Assert-ForegroundTarget $hwnd $selectContext }
        $root = [A02Native]::RootAt($pt.X, $pt.Y)
        if ($script:standardOnly -and $root.ToInt64() -ne $hwnd.ToInt64()) {
            # A restore animation may briefly leave the previous foreground
            # window at the hit point even though Explorer already has focus.
            for ($attempt = 0; $attempt -lt 12; $attempt++) {
                Start-Sleep -Milliseconds 50
                if ([A02Native]::GetForegroundWindow() -ne $hwnd) { break }
                $root = [A02Native]::RootAt($pt.X, $pt.Y)
                if ($root -eq $hwnd) { break }
            }
        }
        if ($root.ToInt64() -ne $hwnd.ToInt64()) {
            throw "test item covered before left-click (target=$($hwnd.ToInt64()), root=$($root.ToInt64()))."
        }
        if ($script:scene -ne 'Background') {
            if ($script:standardOnly) {
                $sel = $pt.Element.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
                if ($null -eq $sel) { throw "$selectContext aborted: SelectionItemPattern is unavailable." }
                $sel.Select()
            } else {
                [A02Native]::SendLeftClick($pt.X, $pt.Y)
            }
            Start-Sleep -Milliseconds 300
        }
        [pscustomobject]@{ Hwnd = $hwnd; Pid = $expPid; ClickX = $pt.X; ClickY = $pt.Y }
    } catch {
        if ($script:standardOnly) {
            try { Close-IsolatedExplorer ([pscustomobject]@{ Hwnd = $hwnd; Pid = $expPid }) } catch {}
        }
        throw
    }
}

function Close-IsolatedExplorer($Exp) {
    if ($null -eq $Exp) { return }
    if ($Exp.Hwnd -eq [IntPtr]::Zero -or $Exp.Pid -eq 0 -or $Exp.Pid -eq $desktopShellPid) { return }
    if ([int][A02Native]::GetPid($Exp.Hwnd) -ne [int]$Exp.Pid) { return }
    [A02Native]::CloseWindowAsync($Exp.Hwnd)
    Start-Sleep -Milliseconds 150
    if (-not $script:standardOnly -and $Exp.Pid -ne 0 -and $Exp.Pid -ne $desktopShellPid) {
        try {
            $p = Get-Process -Id $Exp.Pid -ErrorAction SilentlyContinue
            if ($p -and $p.ProcessName -eq 'explorer' -and -not $p.HasExited) { $p.Kill(); $p.WaitForExit(3000) | Out-Null }
        } catch {}
    }
    Start-Sleep -Milliseconds 90
}

function Remove-SelfCreatedFile([string] $Path, [int] $RetryMs = 1500) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        try {
            Remove-Item -LiteralPath $Path -Force -ErrorAction Stop
            return
        } catch {
            if ($sw.ElapsedMilliseconds -ge $RetryMs) { throw }
            Start-Sleep -Milliseconds 100
        }
    }
}

function Remove-SelfCreatedEmptyDir([string] $Path, [int] $RetryMs = 3000) {
    if (-not $Path -or -not [IO.Directory]::Exists($Path)) { return }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        if (-not [IO.Directory]::Exists($Path)) { return }
        $remaining = @(Get-ChildItem -LiteralPath $Path -Force -ErrorAction SilentlyContinue)
        if ($remaining.Count -gt 0) {
            throw "Refusing to remove non-empty directory (no recursive delete): $Path"
        }
        try {
            [IO.Directory]::Delete($Path, $false)
            return
        } catch {
            if ($sw.ElapsedMilliseconds -ge $RetryMs) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
}

function Clear-SelfCreatedRunArtifacts {
    # Full mode keeps registry/config backups; only StandardOnly cleans them after confirmed restore.
    if ($script:standardOnly) {
        Remove-SelfCreatedFile $configBackup 1500
        if ($stdBackupDir -and [IO.Directory]::Exists($stdBackupDir)) {
            foreach ($entry in @($stdBackupManifest)) {
                if ($entry.file) { Remove-SelfCreatedFile (Join-Path $stdBackupDir ([string]$entry.file)) 1500 }
            }
            Remove-SelfCreatedFile (Join-Path $stdBackupDir 'backup-manifest.json') 1500
            Remove-SelfCreatedEmptyDir $stdBackupDir 1500
        }
        Remove-SelfCreatedEmptyDir $backupDir 1500
    }
    # Delete only this run's sample and then wait up to 75s for Explorer to release the empty sample directory.
    if ($benchSamplePath) {
        Remove-SelfCreatedFile $benchSamplePath 2500
    } elseif ($script:scene -eq 'Folder' -and $benchFolder) {
        Remove-SelfCreatedEmptyDir $benchFolder 75000
    }
    Remove-SelfCreatedEmptyDir $benchDir 75000
}

function Parse-Timings([string[]] $Lines) {
    $r = [ordered]@{
        capture_ms = $null; queue_ms = $null; model_ms = $null; display_ms = $null; internal_total_ms = $null
        probe_ms = $null; icons_ms = $null; delivery_ms = $null; receipt_to_visible_ms = $null; initialization_ms = $null
        shell_selection_ms = $null; shell_setup_ms = $null; shell_wait_query_ms = $null; shell_query_to_probe_ms = $null
        shell_phases_total_us = $null
        probe_start_unix_us = $null
        native_displays = 0; gpui_displays = 0; native_fallbacks = 0
    }
    $stagePatterns = [ordered]@{
        probe_ms = '^(?:服务探测|Service probe)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        capture_ms = '^(?:菜单采集（含图标）|Capture including icons)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        icons_ms = '^(?:其中图标耗时|Of which icons)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        delivery_ms = '^(?:请求传输（估算）|Request delivery \(estimated\))\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        receipt_to_visible_ms = '^(?:收到请求至窗口可见|Receipt to visible window)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        initialization_ms = '^(?:采集中的系统与扩展初始化|Shell and extension initialization within capture)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        queue_ms = '^(?:请求排队与配置准备|Queue and settings preparation)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        model_ms = '^(?:规则解析与菜单构建|Rules and menu model)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        display_ms = '^(?:构建完成至窗口可见|Model ready to visible window)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
        internal_total_ms = '^(?:探测至窗口可见（估算）|Probe to visible window \(estimated\))\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)'
    }
    foreach ($line in $Lines) {
        if ($line -match '^(?:上次显示（毫秒）· 采集|Last display \(ms\) · capture)\s+([0-9.]+)\s*·\s*(?:排队|queue)\s+([0-9.—]+)\s*·\s*(?:构建|model)\s+([0-9.—]+)\s*·\s*(?:显示|display)\s+([0-9.—]+)\s*·\s*(?:总计约|estimated total)\s+([0-9.]+)') {
            $r.capture_ms = [double]$Matches[1]
            if ($Matches[2] -ne '—') { $r.queue_ms = [double]$Matches[2] }
            if ($Matches[3] -ne '—') { $r.model_ms = [double]$Matches[3] }
            if ($Matches[4] -ne '—') { $r.display_ms = [double]$Matches[4] }
            $r.internal_total_ms = [double]$Matches[5]
        }
        if ($line -match '^(?:渲染器统计 · Win32 原生|Renderer usage · Win32 native)\s+(\d+)(?:\s*次)?\s*·\s*GPUI\s+(\d+)(?:\s*次)?\s*·\s*(?:展示前回退|pre-display fallbacks)\s+(\d+)') {
            $r.native_displays = [int]$Matches[1]
            $r.gpui_displays = [int]$Matches[2]
            $r.native_fallbacks = [int]$Matches[3]
        }
        if ($line -match '^\s*AremProbeStartUs(?:\s|$)') {
            $r.probe_start_unix_us = $null
            if ($line -match '^\s*AremProbeStartUs\s+([0-9]+)\s*$') {
                [long]$probeStartUs = 0
                if ([long]::TryParse($Matches[1], [ref]$probeStartUs)) { $r.probe_start_unix_us = $probeStartUs }
            }
        }
        if ($line -match '^\s*AremShellPhasesUs(?:\s|$)') {
            $r.shell_selection_ms = $null
            $r.shell_setup_ms = $null
            $r.shell_wait_query_ms = $null
            $r.shell_query_to_probe_ms = $null
            $r.shell_phases_total_us = $null
            if ($line -match '^\s*AremShellPhasesUs\s+([0-9]+)\s+([0-9]+)\s+([0-9]+)\s+([0-9]+)\s*$') {
                $phaseUs = [long[]]@(0, 0, 0, 0)
                $phaseOk = $true
                for ($phaseIndex = 0; $phaseIndex -lt 4; $phaseIndex++) {
                    [long]$phaseValue = 0
                    if (-not [long]::TryParse($Matches[$phaseIndex + 1], [ref]$phaseValue)) { $phaseOk = $false; break }
                    $phaseUs[$phaseIndex] = $phaseValue
                }
                if ($phaseOk) {
                    $r.shell_selection_ms = [math]::Round($phaseUs[0] / 1000.0, 3)
                    $r.shell_setup_ms = [math]::Round($phaseUs[1] / 1000.0, 3)
                    $r.shell_wait_query_ms = [math]::Round($phaseUs[2] / 1000.0, 3)
                    $r.shell_query_to_probe_ms = [math]::Round($phaseUs[3] / 1000.0, 3)
                    $r.shell_phases_total_us = [decimal]$phaseUs[0] + [decimal]$phaseUs[1] + [decimal]$phaseUs[2] + [decimal]$phaseUs[3]
                }
            }
        }
        foreach ($field in $stagePatterns.Keys) {
            if ($line -match $stagePatterns[$field]) {
                if ([int]$Matches[3] -eq 1) { $r[$field] = [double]$Matches[1] }
            }
        }
    }
    return $r
}

function Get-ClickToShellInitMs($Obs, $Timings) {
    if ($null -eq $Obs -or -not [bool]$Obs.Valid -or $null -eq $Timings) { return $null }
    $clickUp = $Obs.ClickUpUnixUs
    $probeStart = $Timings.probe_start_unix_us
    $phaseTotal = $Timings.shell_phases_total_us
    $pixelChange = $Obs.PixelChangeMs
    if ($null -eq $clickUp -or $null -eq $probeStart -or $null -eq $phaseTotal -or $null -eq $pixelChange) { return $null }
    if ($clickUp -le 0 -or $probeStart -le 0 -or $clickUp -gt $probeStart) { return $null }
    if ($pixelChange -lt 0) { return $null }
    [decimal]$firstPixelUs = [decimal]$clickUp + ([decimal]$pixelChange * 1000.0)
    if ([decimal]$probeStart -gt $firstPixelUs + 1000.0) { return $null }
    [decimal]$clickToInitUs = [decimal]$probeStart - [decimal]$clickUp - [decimal]$phaseTotal
    if ($clickToInitUs -lt 0) { return $null }
    [math]::Round([double]($clickToInitUs / 1000.0), 3)
}

function Percentile([double[]] $Sorted, [int] $P) {
    if ($Sorted.Count -eq 0) { return $null }
    $idx = [int][math]::Ceiling($Sorted.Count * $P / 100.0) - 1
    $idx = [math]::Max(0, [math]::Min($Sorted.Count - 1, $idx))
    [math]::Round($Sorted[$idx], 2)
}

function Inspect-Zip([string] $Folder) {
    if (-not $Folder -or -not (Test-Path -LiteralPath $Folder)) { return $null }
    $zipFile = Get-ChildItem -LiteralPath $Folder -Filter 'Arem-*-windows-x64.zip' | Select-Object -First 1
    if (-not $zipFile) { return $null }
    $zip = [IO.Compression.ZipFile]::OpenRead($zipFile.FullName)
    try {
        $entries = @($zip.Entries | Sort-Object FullName | ForEach-Object {
            [ordered]@{ name = $_.FullName; raw_bytes = $_.Length; compressed_bytes = $_.CompressedLength }
        })
    } finally { $zip.Dispose() }
    $rt = $entries | Where-Object { $_.name -eq 'arem-runtime.exe' } | Select-Object -First 1
    $hk = $entries | Where-Object { $_.name -eq 'arem_hook.dll' } | Select-Object -First 1
    $ap = $entries | Where-Object { $_.name -eq 'arem-app.exe' } | Select-Object -First 1
    [ordered]@{
        path = $zipFile.FullName
        sha256 = (Get-FileHash -LiteralPath $zipFile.FullName -Algorithm SHA256).Hash
        zip_bytes = $zipFile.Length
        zip_mib = [math]::Round($zipFile.Length / 1MB, 3)
        common_raw_mib = if ($rt -and $hk) { [math]::Round(([int64]$rt.raw_bytes + [int64]$hk.raw_bytes) / 1MB, 3) } else { $null }
        common_compressed_mib = if ($rt -and $hk) { [math]::Round(([int64]$rt.compressed_bytes + [int64]$hk.compressed_bytes) / 1MB, 3) } else { $null }
        app_raw_mib = if ($ap) { [math]::Round($ap.raw_bytes / 1MB, 3) } else { $null }
        app_compressed_mib = if ($ap) { [math]::Round($ap.compressed_bytes / 1MB, 3) } else { $null }
    }
}

$samples = [System.Collections.Generic.List[object]]::new()
$moduleAudits = [ordered]@{}
$memoryAudit = [ordered]@{}
$warmIdleSnapshots = [ordered]@{}
$activeExp = $null

function Get-ObservationCpuMs($Obs, [string] $Name, [bool] $Valid) {
    if (-not $Valid -or $null -eq $Obs) { return $null }
    $raw = $Obs.$Name
    if ($null -eq $raw) { return $null }
    try { $ms = [double]$raw } catch { return $null }
    if ([double]::IsNaN($ms) -or [double]::IsInfinity($ms) -or $ms -lt 0) { return $null }
    return $ms
}

function Record-Sample(
    [string] $Group,
    [string] $State,
    [string] $Product,
    [int] $Iter,
    $Obs,
    $Timings,
    $TraySnap,
    $ThirdPartyBefore = $null,
    $ThirdPartyAfter = $null
) {
    $valid = [bool]$Obs.Valid
    $reason = [string]$Obs.InvalidReason
    if ($Product -eq 'arem_runtime' -and $valid -and $Obs.PopupClass -ne 'AremNativePopupWindow') {
        $valid = $false
        $reason = "unexpected_class_$($Obs.PopupClass)"
    }
    $ownerThreadCpuMs = Get-ObservationCpuMs $Obs 'OwnerThreadCpuMs' $valid
    $explorerCpuMs = Get-ObservationCpuMs $Obs 'ExplorerCpuMs' $valid
    $samples.Add([pscustomobject]@{
        group             = $Group
        state             = $State
        product           = $Product
        scene             = $script:scene
        file_mode         = $script:fileMode
        third_party_before = $ThirdPartyBefore
        third_party_after  = $ThirdPartyAfter
        iteration         = $Iter
        build_label       = if ($script:compareMode) { $script:activeBuildLabel } else { $null }
        valid             = $valid
        invalid_reason    = $reason
        popup_class       = [string]$Obs.PopupClass
        popup_height_px   = $Obs.PopupHeight
        window_hit_ms     = if ($Obs.WindowHitMs -ge 0) { [math]::Round($Obs.WindowHitMs, 2) } else { $null }
        pixel_change_ms   = if ($Obs.PixelChangeMs -ge 0) { [math]::Round($Obs.PixelChangeMs, 2) } else { $null }
        owner_thread_cpu_ms = $ownerThreadCpuMs
        explorer_cpu_ms   = $explorerCpuMs
        click_up_unix_us  = if ($Obs.ClickUpUnixUs -gt 0) { [long]$Obs.ClickUpUnixUs } else { $null }
        probe_start_unix_us = if ($Timings) { $Timings.probe_start_unix_us } else { $null }
        shell_selection_ms = if ($Timings) { $Timings.shell_selection_ms } else { $null }
        shell_setup_ms    = if ($Timings) { $Timings.shell_setup_ms } else { $null }
        shell_wait_query_ms = if ($Timings) { $Timings.shell_wait_query_ms } else { $null }
        shell_query_to_probe_ms = if ($Timings) { $Timings.shell_query_to_probe_ms } else { $null }
        click_to_shell_init_ms = Get-ClickToShellInitMs $Obs $Timings
        probe_ms          = if ($Timings) { $Timings.probe_ms } else { $null }
        capture_ms        = if ($Timings) { $Timings.capture_ms } else { $null }
        icons_ms          = if ($Timings) { $Timings.icons_ms } else { $null }
        delivery_ms       = if ($Timings) { $Timings.delivery_ms } else { $null }
        receipt_to_visible_ms = if ($Timings) { $Timings.receipt_to_visible_ms } else { $null }
        initialization_ms = if ($Timings) { $Timings.initialization_ms } else { $null }
        queue_ms          = if ($Timings) { $Timings.queue_ms } else { $null }
        model_ms          = if ($Timings) { $Timings.model_ms } else { $null }
        display_ms        = if ($Timings) { $Timings.display_ms } else { $null }
        internal_total_ms = if ($Timings) { $Timings.internal_total_ms } else { $null }
        native_displays   = if ($Timings) { $Timings.native_displays } else { $null }
        gpui_displays     = if ($Timings) { $Timings.gpui_displays } else { $null }
        native_fallbacks  = if ($Timings) { $Timings.native_fallbacks } else { $null }
        tray_private_kib  = if ($TraySnap) { $TraySnap.private_kib } else { $null }
        tray_handles      = if ($TraySnap) { $TraySnap.handles } else { $null }
        tray_gfx_modules  = if ($TraySnap) { $TraySnap.graphics_modules.Count } else { $null }
    }) | Out-Null
}

function Run-OneCold([string] $Group, [string] $Product, [int] $Iter, [ref] $AuditCaptured) {
    Set-HandlerMode $Product
    $rtProc = $null
    if ($Product -eq 'arem_runtime') {
        $rtProc = Start-FreshRuntime
    } else {
        Stop-AremForMode
    }
    if ($rtProc -and $script:standardOnly) {
        $memoryAudit["idle_$Product$($script:activeBuildLabel)_$Iter"] = Get-RuntimeSnapshot $rtProc.Id
    }
    $script:activeExp = Open-IsolatedExplorer
    $thirdPartyBefore = $null
    $thirdPartyAfter = $null
    try {
        if ($script:profileModules) { $thirdPartyBefore = Get-ThirdPartyModuleNames $script:activeExp.Pid }
        $expectedArg = if ($Product -eq 'arem_runtime') { 'arem' } elseif ($Product -eq 'nilesoft') { 'nilesoft' } else { 'native' }
        $obs = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY $expectedArg 3500
        if ($script:profileModules) { $thirdPartyAfter = Get-ThirdPartyModuleNames $script:activeExp.Pid }
        Start-Sleep -Milliseconds 60
        if ($script:compareMode) {
            $hookMatch = Test-ExplorerHookMatch $script:activeExp.Pid $script:activeBuild.hook_dll $script:activeHookSha256
            if (-not $hookMatch.Ok) {
                $obs.Valid = $false
                $obs.InvalidReason = $hookMatch.Reason
            }
        }
        if ((-not $AuditCaptured.Value) -and ($obs.Valid -or $script:standardOnly)) {
            $key = if ($script:compareMode) { "${Group}:${Product}:$($script:activeBuildLabel)" } else { "${Group}:${Product}" }
            $moduleAudits[$key] = Get-ExplorerExtensionAudit $script:activeExp.Pid
            $AuditCaptured.Value = $true
        }
        $timings = $null; $traySnap = $null
        if ($Product -eq 'arem_runtime') {
            $cli = Invoke-RuntimeCli '--menu-timings'
            $timings = Parse-Timings $cli.Lines
            $traySnap = Get-RuntimeSnapshot $rtProc.Id
        }
        Record-Sample $Group 'cold_explorer_cold_tray' $Product $Iter $obs $timings $traySnap -ThirdPartyBefore $thirdPartyBefore -ThirdPartyAfter $thirdPartyAfter
    } finally {
        Close-IsolatedExplorer $script:activeExp
        $script:activeExp = $null
        if ($Product -eq 'arem_runtime') { Stop-AremForMode }
    }
}

$stdBackupDir = $null
$stdBackupManifest = @()
$runCompleted = $false
if ($script:standardOnly) {
    $stdBackupDir = Join-Path $backupDir 'registry-standard-only'
    New-Item -ItemType Directory -Path $stdBackupDir -Force | Out-Null
    $stdBackupManifest = Backup-StandardOnlyRegistry $stdBackupDir
    Write-Host "=== StandardOnly: strict HKCU backup verified -> $stdBackupDir ==="
}

try {
    if (-not $script:standardOnly) {
        & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') -BuildDir $distPath -BackupRegistryDir $backupDir | Out-Null
    }

    [string[]] $products = if ($script:aremOnly) { @('arem_runtime') } elseif ($script:compareMode) { @('baseline', 'candidate') } elseif ($hasNilesoft) { @('arem_runtime', 'windows_native', 'nilesoft') } else { @('arem_runtime', 'windows_native') }

    if (-not $script:standardOnly) {
        Write-Host '=== [1/5] Cold arem-runtime.exe baseline memory (5 fresh starts) ==='
        $coldMem = @()
        $coldGfx = @()
        for ($i = 1; $i -le 5; $i++) {
            $p = Start-FreshRuntime
            $snap = Get-RuntimeSnapshot $p.Id
            $coldMem += [double]$snap.private_kib
            $coldGfx += $snap.graphics_modules
            Stop-AllArem
        }
        $memoryAudit['cold_tray_samples_kib'] = $coldMem
        $memoryAudit['cold_tray_p50_kib'] = Percentile @($coldMem | Sort-Object) 50
        $memoryAudit['cold_tray_p50_mib'] = [math]::Round(($memoryAudit['cold_tray_p50_kib'] / 1024.0), 3)
        $memoryAudit['cold_tray_gfx_modules'] = @($coldGfx | Sort-Object -Unique)
    }

    Write-Host "=== [2/5] Standard Scenario: cold_explorer_cold_tray (n=$ColdCount x $($products.Count), alternating) ==="
    $stdAudited = @{}
    if ($script:compareMode) {
        foreach ($label in $products) { $stdAudited[$label] = $false }
        for ($i = 1; $i -le $ColdCount; $i++) {
            $order = if (($i % 2) -eq 1) { @('baseline', 'candidate') } else { @('candidate', 'baseline') }
            foreach ($label in $order) {
                Set-ActiveBuild ($builds[$label])
                $flag = [ref]$stdAudited[$label]
                Run-OneCold 'standard' 'arem_runtime' $i $flag
                $stdAudited[$label] = $flag.Value
            }
            Write-Host ("  Standard comparison cold round {0}/{1} complete ({2})" -f $i, $ColdCount, ($order -join ' -> '))
        }
    } else {
        foreach ($pr in $products) { $stdAudited[$pr] = $false }
        for ($i = 1; $i -le $ColdCount; $i++) {
            $offset = ($i - 1) % $products.Count
            for ($k = 0; $k -lt $products.Count; $k++) {
                $prod = $products[($offset + $k) % $products.Count]
                $flag = [ref]$stdAudited[$prod]
                Run-OneCold 'standard' $prod $i $flag
                $stdAudited[$prod] = $flag.Value
            }
            Write-Host ("  Standard cold round {0}/{1} complete" -f $i, $ColdCount)
        }
    }

    if (-not $script:standardOnly) {
        Write-Host "=== [3/5] Standard Scenario: warm_explorer_recycled_tray (arem_runtime, n=$RecycledCount) ==="
        Set-HandlerMode 'arem_runtime'
        $script:activeExp = Open-IsolatedExplorer
        try {
            # Prime Explorer once so Explorer shell handlers are warm before recycled-tray loop
            $primeRt = Start-FreshRuntime
            $null = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY 'arem' 3000
            Start-Sleep -Milliseconds 120
            Stop-AllArem
            for ($i = 1; $i -le $RecycledCount; $i++) {
                $rt = Start-FreshRuntime
                $obs = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY 'arem' 3000
                Start-Sleep -Milliseconds 60
                $timings = Parse-Timings (Invoke-RuntimeCli '--menu-timings').Lines
                $snap = Get-RuntimeSnapshot $rt.Id
                Record-Sample 'standard' 'warm_explorer_recycled_tray' 'arem_runtime' $i $obs $timings $snap
                Stop-AllArem
            }
        } finally {
            Close-IsolatedExplorer $script:activeExp
            $script:activeExp = $null
        }
    }

    Write-Host "=== [4/5] Standard Scenario: warm_reuse (n=$WarmCount x $($products.Count)) ==="
    if ($script:compareMode) {
        foreach ($label in $products) {
            Set-ActiveBuild ($builds[$label])
            Set-HandlerMode 'arem_runtime'
            $rt = Start-FreshRuntime
            $script:activeExp = Open-IsolatedExplorer
            try {
                $null = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY 'arem' 3000
                Start-Sleep -Milliseconds 100
                for ($i = 1; $i -le $WarmCount; $i++) {
                    [A02Native]::SetCursorPos($script:activeExp.ClickX + 380, $script:activeExp.ClickY + 260) | Out-Null
                    Start-Sleep -Milliseconds 35
                    $obs = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY 'arem' 2500
                    Start-Sleep -Milliseconds 55
                    $timings = Parse-Timings (Invoke-RuntimeCli '--menu-timings').Lines
                    $snap = Get-RuntimeSnapshot $rt.Id
                    Record-Sample 'standard' 'warm_reuse' 'arem_runtime' $i $obs $timings $snap
                }
                $beforeIdle = Get-RuntimeSnapshot $rt.Id
                Start-Sleep -Milliseconds 2500
                $afterIdle = Get-RuntimeSnapshot $rt.Id
                $warmIdleSnapshots[$label] = [ordered]@{
                    build_label = $label
                    pid = $rt.Id
                    before_idle = $beforeIdle
                    after_idle = $afterIdle
                }
                Write-Host "  Standard comparison warm_reuse $label complete ($WarmCount samples)"
            } finally {
                Close-IsolatedExplorer $script:activeExp
                $script:activeExp = $null
                Stop-AremForMode
            }
        }
    } else {
        foreach ($prod in $products) {
            Set-HandlerMode $prod
            $rt = $null
            if ($prod -eq 'arem_runtime') { $rt = Start-FreshRuntime } else { Stop-AremForMode }
            $script:activeExp = Open-IsolatedExplorer
            try {
                $expectedArg = if ($prod -eq 'arem_runtime') { 'arem' } elseif ($prod -eq 'nilesoft') { 'nilesoft' } else { 'native' }
                # 1 warm-up open (excluded from warm_reuse steady-state window)
                $null = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY $expectedArg 3000
                Start-Sleep -Milliseconds 100
                if ($prod -eq 'arem_runtime') {
                    $memoryAudit['after_1st_open'] = Get-RuntimeSnapshot $rt.Id
                }
                for ($i = 1; $i -le $WarmCount; $i++) {
                    # Park cursor briefly off-item so Explorer does not leave a hover tooltip over sampleX/sampleY
                    [A02Native]::SetCursorPos($script:activeExp.ClickX + 380, $script:activeExp.ClickY + 260) | Out-Null
                    Start-Sleep -Milliseconds 35
                    $obs = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY $expectedArg 2500
                    Start-Sleep -Milliseconds 55
                    $timings = $null; $snap = $null
                    if ($prod -eq 'arem_runtime') {
                        $timings = Parse-Timings (Invoke-RuntimeCli '--menu-timings').Lines
                        $snap = Get-RuntimeSnapshot $rt.Id
                    }
                    Record-Sample 'standard' 'warm_reuse' $prod $i $obs $timings $snap
                }
                if ($prod -eq 'arem_runtime') {
                    $memoryAudit['after_warm_30'] = Get-RuntimeSnapshot $rt.Id
                }
                Write-Host "  Standard warm_reuse $prod complete ($WarmCount samples)"
            } finally {
                Close-IsolatedExplorer $script:activeExp
                $script:activeExp = $null
                if ($prod -eq 'arem_runtime') { Stop-AremForMode }
            }
        }
    }

    if ($script:standardOnly) {
        $buildReport = [ordered]@{}
        if ($script:compareMode) {
            foreach ($label in @('baseline', 'candidate')) {
                $b = $builds[$label]
                $buildReport[$label] = [ordered]@{
                    label = $b.label
                    dist_dir = $b.dist_dir
                    runtime_exe = $b.runtime_exe
                    runtime_exe_sha256 = $b.runtime_sha256
                    app_exe = $b.app_exe
                    app_exe_sha256 = $b.app_sha256
                    hook_dll = $b.hook_dll
                    hook_dll_sha256 = $b.hook_sha256
                }
            }
        }
        $jsonPath = Join-Path $outAbs 'd01-standard-only.json'
        $stdReport = [ordered]@{
            run_id = $RunId
            captured_utc = [DateTime]::UtcNow.ToString('o')
            mode = 'standard_only'
            hover_ms = $script:hoverMs
            memory_audit = $memoryAudit
            scene = $script:scene
            file_mode = $script:fileMode
            native_renderer = 'enabled'
            third_party_com_blocked = $false
            config_base = 'docs/baselines/wave1-cedb8a7/minimal-equivalent.toml'
            products = @($products)
            cold_count = $ColdCount
            warm_count = $WarmCount
            sample_count = $samples.Count
            samples = @($samples)
            module_audits = $moduleAudits
        }
        if ($script:compareMode) {
            $stdReport['comparison'] = $true
            $stdReport['builds'] = $buildReport
            $stdReport['warm_idle_snapshots'] = $warmIdleSnapshots
        }
        $stdJson = $stdReport | ConvertTo-Json -Depth 10
        [IO.File]::WriteAllText($jsonPath, $stdJson + "`n", [Text.UTF8Encoding]::new($false))
        Write-Host "D-01 StandardOnly complete! JSON: $jsonPath (samples=$($samples.Count))"
        $runCompleted = $true
        return
    }

    Write-Host "=== [5/5] No-3rd-Party-COM Control (HKCU Shell Extensions\Blocked: cold n=$ControlColdCount, warm n=$ControlWarmCount) ==="
    Set-ThirdPartyComBlocked $true
    $ctrlAudited = @{}
    foreach ($pr in $products) { $ctrlAudited[$pr] = $false }
    for ($i = 1; $i -le $ControlColdCount; $i++) {
        $offset = ($i - 1) % $products.Count
        for ($k = 0; $k -lt $products.Count; $k++) {
            $prod = $products[($offset + $k) % $products.Count]
            $flag = [ref]$ctrlAudited[$prod]
            Run-OneCold 'no_third_party_com' $prod $i $flag
            $ctrlAudited[$prod] = $flag.Value
        }
        Write-Host ("  Control cold round {0}/{1} complete" -f $i, $ControlColdCount)
    }
    foreach ($prod in $products) {
        Set-HandlerMode $prod
        $rt = $null
        if ($prod -eq 'arem_runtime') { $rt = Start-FreshRuntime } else { Stop-AllArem }
        $script:activeExp = Open-IsolatedExplorer
        try {
            $expectedArg = if ($prod -eq 'arem_runtime') { 'arem' } elseif ($prod -eq 'nilesoft') { 'nilesoft' } else { 'native' }
            $null = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY $expectedArg 3000
            Start-Sleep -Milliseconds 100
            for ($i = 1; $i -le $ControlWarmCount; $i++) {
                [A02Native]::SetCursorPos($script:activeExp.ClickX + 380, $script:activeExp.ClickY + 260) | Out-Null
                Start-Sleep -Milliseconds 35
                $obs = Invoke-MeasureRightClick $script:activeExp.Hwnd $script:activeExp.ClickX $script:activeExp.ClickY $expectedArg 2500
                Start-Sleep -Milliseconds 55
                $timings = $null; $snap = $null
                if ($prod -eq 'arem_runtime') {
                    $timings = Parse-Timings (Invoke-RuntimeCli '--menu-timings').Lines
                    $snap = Get-RuntimeSnapshot $rt.Id
                }
                Record-Sample 'no_third_party_com' 'warm_reuse' $prod $i $obs $timings $snap
            }
            Write-Host "  Control warm_reuse $prod complete ($ControlWarmCount samples)"
        } finally {
            Close-IsolatedExplorer $script:activeExp
            $script:activeExp = $null
            if ($prod -eq 'arem_runtime') { Stop-AllArem }
        }
    }

    # Summarize every (group, state, product) cell without dropping slow samples
    function Summarize-Cell([string] $Group, [string] $State, [string] $Product) {
        $rows = @($samples | Where-Object { $_.group -eq $Group -and $_.state -eq $State -and $_.product -eq $Product })
        $validRows = @($rows | Where-Object { $_.valid })
        $invalidReasons = [ordered]@{}
        foreach ($r in ($rows | Where-Object { -not $_.valid })) {
            $k = if ($r.invalid_reason) { $r.invalid_reason } else { 'unknown' }
            if (-not $invalidReasons.Contains($k)) { $invalidReasons[$k] = 0 }
            $invalidReasons[$k]++
        }
        $pick = {
            param([string] $Field)
            $vals = @($validRows | Where-Object { $null -ne $_.$Field } | ForEach-Object { [double]$_.$Field } | Sort-Object)
            [ordered]@{
                n   = $vals.Count
                p50 = Percentile $vals 50
                p95 = Percentile $vals 95
                min = if ($vals.Count -gt 0) { [math]::Round($vals[0], 2) } else { $null }
                max = if ($vals.Count -gt 0) { [math]::Round($vals[-1], 2) } else { $null }
            }
        }
        [ordered]@{
            group = $Group
            state = $State
            product = $Product
            total = $rows.Count
            valid = $validRows.Count
            failed = $rows.Count - $validRows.Count
            invalid_reasons = $invalidReasons
            window_hit_ms = (& $pick 'window_hit_ms')
            pixel_change_ms = (& $pick 'pixel_change_ms')
            capture_ms = (& $pick 'capture_ms')
            queue_ms = (& $pick 'queue_ms')
            model_ms = (& $pick 'model_ms')
            display_ms = (& $pick 'display_ms')
            internal_total_ms = (& $pick 'internal_total_ms')
        }
    }

    $summaryCells = [ordered]@{}
    foreach ($g in @('standard', 'no_third_party_com')) {
        foreach ($st in @('cold_explorer_cold_tray', 'warm_explorer_recycled_tray', 'warm_reuse')) {
            foreach ($pr in $products) {
                if ($st -eq 'warm_explorer_recycled_tray' -and ($g -ne 'standard' -or $pr -ne 'arem_runtime')) { continue }
                $summaryCells["${g}|${st}|${pr}"] = Summarize-Cell $g $st $pr
            }
        }
    }

    $stdPkg = Inspect-Zip $distPath
    $leanPkg = Inspect-Zip $leanPath

    $cStdCold = $summaryCells['standard|cold_explorer_cold_tray|arem_runtime']
    $cStdRec  = $summaryCells['standard|warm_explorer_recycled_tray|arem_runtime']
    $cStdWarm = $summaryCells['standard|warm_reuse|arem_runtime']
    $cCtrlCold = $summaryCells['no_third_party_com|cold_explorer_cold_tray|arem_runtime']

    $layer1ColdPass = ($null -ne $cStdCold.internal_total_ms.p50) -and ($cStdCold.internal_total_ms.p50 -lt 150.0) -and ($cStdCold.internal_total_ms.p95 -le 220.0)
    $layer1RecPass  = ($null -ne $cStdRec.internal_total_ms.p50) -and ($cStdRec.internal_total_ms.p50 -lt 150.0) -and ($cStdRec.internal_total_ms.p95 -le 220.0)
    $layer1WarmPass = ($null -ne $cStdWarm.internal_total_ms.p50) -and ($cStdWarm.internal_total_ms.p50 -le 20.0) -and ($cStdWarm.internal_total_ms.p95 -le 35.0)
    $layer2StdColdPass = ($null -ne $cStdCold.pixel_change_ms.p50) -and ($cStdCold.pixel_change_ms.p50 -lt 150.0)
    $layer2CtrlColdPass = ($null -ne $cCtrlCold.pixel_change_ms.p50) -and ($cCtrlCold.pixel_change_ms.p50 -lt 150.0)
    $trayMemPass = ($memoryAudit['cold_tray_p50_kib'] -le 5120.0) -and ($memoryAudit['after_warm_30'].private_kib -le 5120.0)
    $zeroGfxPass = ($memoryAudit['cold_tray_gfx_modules'].Count -eq 0) -and ($memoryAudit['after_warm_30'].graphics_modules.Count -eq 0)

    $report = [ordered]@{
        run_id = $RunId
        git_commit = $gitSha
        captured_utc = [DateTime]::UtcNow.ToString('o')
        scene = $script:scene
        file_mode = $script:fileMode
        architecture_decision = 'Option A (3-binary split accepted by user: arem-runtime.exe + arem-app.exe + arem_hook.dll)'
        blocked_third_party_com_clsids = $thirdPartyComClsids
        module_audits = $moduleAudits
        memory_audit = $memoryAudit
        packages = [ordered]@{ standard = $stdPkg; lean = $leanPkg }
        summary = $summaryCells
        gates = [ordered]@{
            layer1_cold_explorer_pass = $layer1ColdPass
            layer1_recycled_tray_pass = $layer1RecPass
            layer1_warm_reuse_pass = $layer1WarmPass
            layer2_standard_cold_under_150ms = $layer2StdColdPass
            layer2_control_cold_under_150ms = $layer2CtrlColdPass
            tray_memory_le_5mib = $trayMemPass
            zero_graphics_dlls = $zeroGfxPass
            can_claim_external_150ms_cold = $layer2StdColdPass
        }
    }

    $csvPath = Join-Path $outAbs 'd01-retest-samples.csv'
    $jsonPath = Join-Path $outAbs 'd01-retest-report.json'
    $mdPath = Join-Path $outAbs 'd01-retest-report.md'
    $samples | Export-Csv -LiteralPath $csvPath -NoTypeInformation -Encoding UTF8
    $report | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $jsonPath -Encoding UTF8

    function Fmt($v) { if ($null -eq $v) { '—' } else { '{0:N2}' -f [double]$v } }
    function RowMd($cell) {
        "| $($cell.product) | $($cell.valid)/$($cell.total) | $(Fmt $cell.internal_total_ms.p50) | $(Fmt $cell.internal_total_ms.p95) | $(Fmt $cell.capture_ms.p50) | $(Fmt $cell.display_ms.p50) | $(Fmt $cell.window_hit_ms.p50) | $(Fmt $cell.pixel_change_ms.p50) | $(Fmt $cell.pixel_change_ms.p95) |"
    }

    $md = New-Object System.Collections.Generic.List[string]
    $md.Add('# Arem Wave 5 · D-01 双层 150 ms 性能复测报告')
    $md.Add('')
    $md.Add("- Run ID: ``$RunId`` · Commit: ``$gitSha`` · UTC: ``$($report.captured_utc)``")
    $md.Add('- 交付架构（方案 A，用户确认）：三二进制拆分（`arem-runtime.exe` + `arem-app.exe` + `arem_hook.dll`），常驻 `arem-runtime.exe` 零图形栈运行，Studio 关闭。')
    $md.Add('- 测试样本：隔离目录本地 `sample.txt`，独立 `explorer.exe /separate`（严禁关闭桌面 Shell），三款产品交替轮转采样，**保留全部样本（绝不剔除慢样本）**。')
    $md.Add('')
    $md.Add('## 1. D-01 双层门槛验收总表')
    $md.Add('')
    $md.Add('| 验收维度 | 路线图门槛 | 实测值（`arem-runtime` Win32） | 判定 |')
    $md.Add('| :--- | :--- | :--- | :---: |')
    $md.Add("| **层 1 · 冷态（新 Explorer + 新托盘）探测→可见** | P50 < 150 ms，P95 <= 220 ms | P50 **$(Fmt $cStdCold.internal_total_ms.p50) ms** / P95 **$(Fmt $cStdCold.internal_total_ms.p95) ms** | $(if($layer1ColdPass){'PASS'}else{'FAIL'}) |")
    $md.Add("| **层 1 · 冷态（热 Explorer + 回收托盘）探测→可见** | P50 < 150 ms，P95 <= 220 ms | P50 **$(Fmt $cStdRec.internal_total_ms.p50) ms** / P95 **$(Fmt $cStdRec.internal_total_ms.p95) ms** | $(if($layer1RecPass){'PASS'}else{'FAIL'}) |")
    $md.Add("| **层 1 · 已有窗口/进程热复用（内部）** | P50 <= 20 ms，P95 <= 35 ms | P50 **$(Fmt $cStdWarm.internal_total_ms.p50) ms** / P95 **$(Fmt $cStdWarm.internal_total_ms.p95) ms** (display P50 $(Fmt $cStdWarm.display_ms.p50) ms) | $(if($layer1WarmPass){'PASS'}else{'FAIL'}) |")
    $md.Add("| **层 2 · 标准场景冷态松键→像素变化（用户体感）** | P50 < 150 ms 方可对外宣称 | P50 **$(Fmt $cStdCold.pixel_change_ms.p50) ms** / P95 **$(Fmt $cStdCold.pixel_change_ms.p95) ms**（原生 **$(Fmt $summaryCells['standard|cold_explorer_cold_tray|windows_native'].pixel_change_ms.p50) ms**） | $(if($layer2StdColdPass){'PASS (可宣称)'}else{'未达外宣线（如实披露）'}) |")
    $md.Add("| **层 2 · 无第三方 COM 扩展对照冷态松键→像素** | 隔离第三方 COM 扩展观察系统等待 | P50 **$(Fmt $cCtrlCold.pixel_change_ms.p50) ms** / P95 **$(Fmt $cCtrlCold.pixel_change_ms.p95) ms**（原生 **$(Fmt $summaryCells['no_third_party_com|cold_explorer_cold_tray|windows_native'].pixel_change_ms.p50) ms**） | 观察对照 |")
    $md.Add("| **常驻托盘内存 & 零图形栈** | 冷态私有内存 P50 <= 5 MiB，0 图形 DLL | 冷态 P50 **$($memoryAudit['cold_tray_p50_mib']) MiB**，30 次连开后 **$($memoryAudit['after_warm_30'].private_mib) MiB**，图形 DLL **$($memoryAudit['after_warm_30'].graphics_modules.Count)** | $(if($trayMemPass -and $zeroGfxPass){'PASS'}else{'FAIL'}) |")
    if ($leanPkg) {
        $md.Add("| **便携包体积（方案 A）** | 原目标 <= 7 MiB（用户确认接受方案 A） | 标准 **$($stdPkg.zip_mib) MiB** / 精简 **$($leanPkg.zip_mib) MiB**（常用路径压缩 **$($leanPkg.common_compressed_mib) MiB**） | 方案 A 接受 |")
    } else {
        $md.Add("| **便携包体积（方案 A）** | 原目标 <= 7 MiB（用户确认接受方案 A） | 标准 **$($stdPkg.zip_mib) MiB**（常用路径压缩 **$($stdPkg.common_compressed_mib) MiB**） | 方案 A 接受 |")
    }
    $md.Add('')
    $md.Add('## 2. 标准场景（含本机第三方扩展）三产品同机对照')
    $md.Add('')
    $md.Add('### 2.1 冷态：新 Explorer + 新托盘（交替采样）')
    $md.Add('| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |')
    $md.Add('| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
    foreach ($pr in $products) { $md.Add((RowMd $summaryCells["standard|cold_explorer_cold_tray|$pr"])) }
    $md.Add('')
    $md.Add('### 2.2 已启动 Explorer + 托盘刚回收（Arem Runtime）')
    $md.Add('| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |')
    $md.Add('| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
    $md.Add((RowMd $cStdRec))
    $md.Add('')
    $md.Add('### 2.3 已有进程热复用（连续 30 次）')
    $md.Add('| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |')
    $md.Add('| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
    foreach ($pr in $products) { $md.Add((RowMd $summaryCells["standard|warm_reuse|$pr"])) }
    $md.Add('')
    $md.Add('## 3. 无第三方 COM 扩展对照（仅 HKCU `Shell Extensions\Blocked` 临时屏蔽）')
    $md.Add('')
    $md.Add('> 仅屏蔽本机第三方 COM `ContextMenuHandlers`（Bandizip / WPS / Qing / OneDrive / CloudMusic / 火绒 / 百度网盘 / 夸克），不修改 HKLM；静态 `*\shell` 动词（如 Notepad++、VS Code）保持原样。')
    $md.Add('')
    $md.Add('### 3.1 对照冷态（新 Explorer + 新托盘，交替采样）')
    $md.Add('| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |')
    $md.Add('| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
    foreach ($pr in $products) { $md.Add((RowMd $summaryCells["no_third_party_com|cold_explorer_cold_tray|$pr"])) }
    $md.Add('')
    $md.Add('### 3.2 对照热复用（连续 15 次）')
    $md.Add('| 产品 | 有效/总数 | 层1内部 P50 (ms) | 层1内部 P95 (ms) | 采集 P50 | 显示 P50 | 层2命中 P50 | 层2像素 P50 (ms) | 层2像素 P95 (ms) |')
    $md.Add('| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
    foreach ($pr in $products) { $md.Add((RowMd $summaryCells["no_third_party_com|warm_reuse|$pr"])) }
    $md.Add('')
    $md.Add('## 4. 模块隔离与资源占用审计')
    $md.Add('')
    foreach ($k in $moduleAudits.Keys) {
        $a = $moduleAudits[$k]
        $hkStr = if ($a.hook_modules.Count -gt 0) { ($a.hook_modules | ForEach-Object { "$($_.name) ($($_.path))" }) -join '; ' } else { 'none' }
        $tpStr = if ($a.third_party_loaded.Count -gt 0) { $a.third_party_loaded -join ', ' } else { 'none' }
        $md.Add("- ``$k`` · Hooks: $hkStr · 3rd-party COM DLLs loaded: $tpStr")
    }
    $md.Add('')
    $md.Add('## 5. 原始数据文件')
    $md.Add('')
    $md.Add('- 原始逐次样本：`d01-retest-samples.csv`')
    $md.Add('- 结构化汇总：`d01-retest-report.json`')

    [IO.File]::WriteAllLines($mdPath, $md, [Text.UTF8Encoding]::new($false))
    Write-Host "D-01 retest complete! Report: $mdPath"
    Write-Host ("  Std Cold  arem_runtime: Layer1={0}/{1} ms, Layer2={2}/{3} ms | Native Layer2={4} ms | Nilesoft Layer2={5} ms" -f
        (Fmt $cStdCold.internal_total_ms.p50), (Fmt $cStdCold.internal_total_ms.p95),
        (Fmt $cStdCold.pixel_change_ms.p50), (Fmt $cStdCold.pixel_change_ms.p95),
        (Fmt $summaryCells['standard|cold_explorer_cold_tray|windows_native'].pixel_change_ms.p50),
        (Fmt $summaryCells['standard|cold_explorer_cold_tray|nilesoft'].pixel_change_ms.p50))
    Write-Host ("  Std Warm  arem_runtime: Layer1={0}/{1} ms (display={2} ms), Layer2={3}/{4} ms" -f
        (Fmt $cStdWarm.internal_total_ms.p50), (Fmt $cStdWarm.internal_total_ms.p95),
        (Fmt $cStdWarm.display_ms.p50),
        (Fmt $cStdWarm.pixel_change_ms.p50), (Fmt $cStdWarm.pixel_change_ms.p95))
    Write-Host ("  Ctrl Cold arem_runtime: Layer1={0} ms, Layer2={1} ms | Native Layer2={2} ms | Nilesoft Layer2={3} ms" -f
        (Fmt $cCtrlCold.internal_total_ms.p50), (Fmt $cCtrlCold.pixel_change_ms.p50),
        (Fmt $summaryCells['no_third_party_com|cold_explorer_cold_tray|windows_native'].pixel_change_ms.p50),
        (Fmt $summaryCells['no_third_party_com|cold_explorer_cold_tray|nilesoft'].pixel_change_ms.p50))
    $runCompleted = $true
} finally {
    # Preserve interrupted runs separately so partial data cannot be mistaken for
    # a complete three-way comparison. Never let reporting prevent restoration.
    if ($script:standardOnly -and -not $runCompleted -and $samples.Count -gt 0) {
        try {
            $partial = [ordered]@{ complete = $false; run_id = $RunId; samples = @($samples); module_audits = $moduleAudits }
            $partialPath = Join-Path $outAbs "d01-incomplete-$runTempSuffix.json"
            [IO.File]::WriteAllText($partialPath, ($partial | ConvertTo-Json -Depth 10), [Text.UTF8Encoding]::new($false))
        } catch { Write-Warning "Could not save interrupted samples: $_" }
    }
    $cleanupErrors = [System.Collections.Generic.List[string]]::new()
    if ($null -ne $script:activeExp) {
        if ($script:standardOnly) {
            try { Close-IsolatedExplorer $script:activeExp } catch { $cleanupErrors.Add("close isolated Explorer: $($_.Exception.Message)") }
        } else {
            Close-IsolatedExplorer $script:activeExp
        }
    }
    if ($script:standardOnly) {
        try { Stop-AremForMode } catch { $cleanupErrors.Add("stop tracked runtime: $($_.Exception.Message)") }
        try {
            if ($hadConfig) {
                if (-not (Test-Path -LiteralPath $configBackup -PathType Leaf)) {
                    throw "config backup missing: $configBackup"
                }
                Copy-Item -LiteralPath $configBackup -Destination $configPath -Force
            } else {
                if (Test-Path -LiteralPath $configPath -PathType Leaf) { Remove-Item -LiteralPath $configPath -Force }
                if (-not $hadConfigDir -and (Test-Path -LiteralPath $configDir -PathType Container)) {
                    if (@(Get-ChildItem -LiteralPath $configDir -Force -ErrorAction SilentlyContinue).Count -eq 0) {
                        Remove-Item -LiteralPath $configDir -Force
                    }
                }
            }
        } catch { $cleanupErrors.Add("restore config.toml: $($_.Exception.Message)") }
        try { Restore-StandardOnlyRegistry $stdBackupDir $stdBackupManifest } catch { $cleanupErrors.Add("restore HKCU registry: $($_.Exception.Message)") }
        if ($cleanupErrors.Count -gt 0) { throw ("StandardOnly cleanup incomplete: " + ($cleanupErrors -join '; ')) }
        if ($runCompleted) {
            try { Clear-SelfCreatedRunArtifacts } catch { $cleanupErrors.Add("remove self-created temp files: $($_.Exception.Message)") }
            if ($cleanupErrors.Count -gt 0) { throw ("StandardOnly cleanup incomplete: " + ($cleanupErrors -join '; ')) }
            Write-Host 'StandardOnly cleanup: tracked runtime stopped, test window closed, config.toml and HKCU registry restored, self-created temp artifacts removed.'
        } else {
            Write-Host 'StandardOnly cleanup: tracked runtime stopped, test window closed, config.toml and HKCU registry restored; temp backups retained because the run failed.'
        }
    } else {
        Stop-AllArem
        Set-ThirdPartyComBlocked $false
        Restore-RegistryFromBackup $backupDir
        if ($hadConfig -and (Test-Path -LiteralPath $configBackup)) {
            Copy-Item -LiteralPath $configBackup -Destination $configPath -Force
        }
        foreach ($orig in $origAremProcs) {
            if ($orig.Path -and (Test-Path -LiteralPath $orig.Path)) {
                $arg = if ($orig.Name -eq 'arem-runtime') { '--runtime' } else { '--daemon' }
                Start-Process -FilePath $orig.Path -ArgumentList $arg | Out-Null
                break
            }
        }
        if ($runCompleted) {
            try { Clear-SelfCreatedRunArtifacts } catch { $cleanupErrors.Add("remove self-created temp files: $($_.Exception.Message)") }
            if ($cleanupErrors.Count -gt 0) { throw ("Cleanup incomplete: " + ($cleanupErrors -join '; ')) }
        }
        Write-Host 'Restored HKCU registry, Shell Extensions\Blocked, config.toml, and original tray.'
    }
}
