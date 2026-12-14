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
    [string] $RunId = ''
)

$ErrorActionPreference = 'Stop'
if (Get-Process -Name 'LogonUI' -ErrorAction SilentlyContinue) {
    throw "Windows lock screen (LogonUI) is active. Unlock the desktop before running live D-01 benchmarks."
}
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$distPath = (Resolve-Path -LiteralPath $DistDir).Path
$leanPath = if (Test-Path -LiteralPath $LeanDir) { (Resolve-Path -LiteralPath $LeanDir).Path } else { $null }
$runtimeExe = Join-Path $distPath 'arem-runtime.exe'
$appExe = Join-Path $distPath 'arem-app.exe'
$hookDll = Join-Path $distPath 'arem_hook.dll'
$minimalBase = Join-Path $repoRoot 'docs\baselines\wave1-cedb8a7\minimal-equivalent.toml'
$nilesoftDll = Join-Path $env:ProgramFiles 'Nilesoft Shell\shell.dll'

foreach ($req in @($runtimeExe, $appExe, $hookDll, $minimalBase)) {
    if (-not (Test-Path -LiteralPath $req -PathType Leaf)) { throw "Missing required file: $req" }
}
$hasNilesoft = Test-Path -LiteralPath $nilesoftDll -PathType Leaf

if (-not $RunId) { $RunId = 'd01-retest-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') }
$outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$a02Source = Get-Content -LiteralPath (Join-Path $repoRoot 'scripts\run-a02-baseline.ps1') -Raw
if ($a02Source -match '(?s)\$nativeCs = @"\r?\n(.*?)\r?\n"@') {
    try { Add-Type -TypeDefinition $Matches[1] -ErrorAction SilentlyContinue } catch {}
} else {
    throw "Could not extract A02Native helper from run-a02-baseline.ps1"
}
[A02Native]::InitDpi()

$desktopShellPid = [A02Native]::GetDesktopShellPid()
if ($desktopShellPid -eq 0) { throw "Could not identify desktop shell Explorer PID." }

$benchDir = Join-Path ([IO.Path]::GetTempPath()) 'arem-d01-bench'
$benchTitle = 'arem-d01-bench'
New-Item -ItemType Directory -Path $benchDir -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $benchDir 'sample.txt'), "Arem Wave 5 D-01 deterministic local TXT sample.`r`n", [Text.UTF8Encoding]::new($false))

$backupDir = Join-Path ([IO.Path]::GetTempPath()) ("arem-d01-backup-$RunId")
New-Item -ItemType Directory -Path $backupDir -Force | Out-Null

$configPath = Join-Path $env:APPDATA 'Arem\config.toml'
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

function Stop-AllArem {
    foreach ($p in (Get-Process -Name 'arem-app','arem-runtime' -ErrorAction SilentlyContinue)) {
        try { $p.Kill(); $p.WaitForExit(3000) | Out-Null } catch {}
    }
    Start-Sleep -Milliseconds 140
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

function Write-TrialConfig {
    $raw = Get-Content -LiteralPath $minimalBase -Raw -Encoding UTF8
    $cleaned = [regex]::Replace($raw, '(?m)^\s*native_renderer\s*=.*\r?\n?', '')
    $patched = [regex]::Replace($cleaned, '(?m)^\[behavior\][ \t]*\r?$', "[behavior]`nnative_renderer = `"trial_local_files`"", 1)
    [IO.File]::WriteAllText($configPath, $patched, [Text.UTF8Encoding]::new($false))
}

function Start-FreshRuntime {
    Stop-AllArem
    Write-TrialConfig
    $proc = Start-Process -FilePath $runtimeExe -ArgumentList '--runtime' -PassThru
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
            if ($mn -match 'bdz|kwps|qing|filesync|cloudmusic|hrshell|hrshred|yunshell|quark') {
                $thirdParty += $m.ModuleName
            }
        }
    } catch {}
    [ordered]@{
        hook_modules = $hooks
        third_party_loaded = @($thirdParty | Sort-Object -Unique)
    }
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
                        }
                    }
                }
            }
        } catch {}
        Start-Sleep -Milliseconds 100
    }
    throw "Could not locate Explorer item ($($Names -join ', '))"
}

function Open-IsolatedExplorer {
    foreach ($stale in [A02Native]::FindExplorerWindows($benchTitle, $desktopShellPid)) {
        $spid = [A02Native]::GetPid($stale)
        [A02Native]::CloseWindowAsync($stale)
        if ($spid -ne 0 -and $spid -ne $desktopShellPid) {
            try { (Get-Process -Id $spid -ErrorAction SilentlyContinue).WaitForExit(1500) | Out-Null } catch {}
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
    if ($hwnd -eq [IntPtr]::Zero -or -not $navigated) { throw "Failed to open isolated Explorer" }
    [A02Native]::ShowWindow($hwnd, 9) | Out-Null
    [A02Native]::MoveWindow($hwnd, 60, 60, 1400, 960, $true) | Out-Null
    [A02Native]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 250
    $pt = Locate-Item $hwnd @('sample.txt', 'sample')
    [A02Native]::SetForegroundWindow($hwnd) | Out-Null
    [A02Native]::SendLeftClick($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 300
    [pscustomobject]@{ Hwnd = $hwnd; Pid = $expPid; ClickX = $pt.X; ClickY = $pt.Y }
}

function Close-IsolatedExplorer($Exp) {
    if ($null -eq $Exp) { return }
    [A02Native]::CloseWindowAsync($Exp.Hwnd)
    Start-Sleep -Milliseconds 150
    if ($Exp.Pid -ne 0 -and $Exp.Pid -ne $desktopShellPid) {
        try {
            $p = Get-Process -Id $Exp.Pid -ErrorAction SilentlyContinue
            if ($p -and -not $p.HasExited) { $p.Kill(); $p.WaitForExit(3000) | Out-Null }
        } catch {}
    }
    Start-Sleep -Milliseconds 90
}

function Parse-Timings([string[]] $Lines) {
    $r = [ordered]@{
        capture_ms = $null; queue_ms = $null; model_ms = $null; display_ms = $null; internal_total_ms = $null
        native_displays = 0; gpui_displays = 0; native_fallbacks = 0
    }
    foreach ($line in $Lines) {
        if ($line -match '上次显示（毫秒）· 采集\s+([0-9.]+)\s+· 排队\s+([0-9.—]+)\s+· 构建\s+([0-9.—]+)\s+· 显示\s+([0-9.—]+)\s+· 总计约\s+([0-9.]+)') {
            $r.capture_ms = [double]$Matches[1]
            if ($Matches[2] -ne '—') { $r.queue_ms = [double]$Matches[2] }
            if ($Matches[3] -ne '—') { $r.model_ms = [double]$Matches[3] }
            if ($Matches[4] -ne '—') { $r.display_ms = [double]$Matches[4] }
            $r.internal_total_ms = [double]$Matches[5]
        }
        if ($line -match '渲染器统计 · Win32 原生\s+(\d+)\s+次 · GPUI\s+(\d+)\s+次 · 展示前回退\s+(\d+)\s+次') {
            $r.native_displays = [int]$Matches[1]
            $r.gpui_displays = [int]$Matches[2]
            $r.native_fallbacks = [int]$Matches[3]
        }
    }
    return $r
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
$activeExp = $null

function Record-Sample(
    [string] $Group,
    [string] $State,
    [string] $Product,
    [int] $Iter,
    $Obs,
    $Timings,
    $TraySnap
) {
    $valid = [bool]$Obs.Valid
    $reason = [string]$Obs.InvalidReason
    if ($Product -eq 'arem_runtime' -and $valid -and $Obs.PopupClass -ne 'AremNativePopupWindow') {
        $valid = $false
        $reason = "unexpected_class_$($Obs.PopupClass)"
    }
    $samples.Add([pscustomobject]@{
        group             = $Group
        state             = $State
        product           = $Product
        iteration         = $Iter
        valid             = $valid
        invalid_reason    = $reason
        popup_class       = [string]$Obs.PopupClass
        window_hit_ms     = if ($Obs.WindowHitMs -ge 0) { [math]::Round($Obs.WindowHitMs, 2) } else { $null }
        pixel_change_ms   = if ($Obs.PixelChangeMs -ge 0) { [math]::Round($Obs.PixelChangeMs, 2) } else { $null }
        capture_ms        = if ($Timings) { $Timings.capture_ms } else { $null }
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
        Stop-AllArem
    }
    $script:activeExp = Open-IsolatedExplorer
    try {
        $expectedArg = if ($Product -eq 'arem_runtime') { 'arem' } elseif ($Product -eq 'nilesoft') { 'nilesoft' } else { 'native' }
        $obs = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, $expectedArg, 3500)
        Start-Sleep -Milliseconds 60
        if ($obs.Valid -and (-not $AuditCaptured.Value)) {
            $key = "${Group}:${Product}"
            $moduleAudits[$key] = Get-ExplorerExtensionAudit $script:activeExp.Pid
            $AuditCaptured.Value = $true
        }
        $timings = $null; $traySnap = $null
        if ($Product -eq 'arem_runtime') {
            $cli = Invoke-RuntimeCli '--menu-timings'
            $timings = Parse-Timings $cli.Lines
            $traySnap = Get-RuntimeSnapshot $rtProc.Id
        }
        Record-Sample $Group 'cold_explorer_cold_tray' $Product $Iter $obs $timings $traySnap
    } finally {
        Close-IsolatedExplorer $script:activeExp
        $script:activeExp = $null
        if ($Product -eq 'arem_runtime') { Stop-AllArem }
    }
}

try {
    & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') -BuildDir $distPath -BackupRegistryDir $backupDir | Out-Null

    $products = if ($hasNilesoft) { @('arem_runtime', 'windows_native', 'nilesoft') } else { @('arem_runtime', 'windows_native') }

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

    Write-Host "=== [2/5] Standard Scenario: cold_explorer_cold_tray (n=$ColdCount x $($products.Count), alternating) ==="
    $stdAudited = @{}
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

    Write-Host "=== [3/5] Standard Scenario: warm_explorer_recycled_tray (arem_runtime, n=$RecycledCount) ==="
    Set-HandlerMode 'arem_runtime'
    $script:activeExp = Open-IsolatedExplorer
    try {
        # Prime Explorer once so Explorer shell handlers are warm before recycled-tray loop
        $primeRt = Start-FreshRuntime
        $null = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, 'arem', 3000)
        Start-Sleep -Milliseconds 120
        Stop-AllArem
        for ($i = 1; $i -le $RecycledCount; $i++) {
            $rt = Start-FreshRuntime
            $obs = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, 'arem', 3000)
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

    Write-Host "=== [4/5] Standard Scenario: warm_reuse (n=$WarmCount x $($products.Count)) ==="
    foreach ($prod in $products) {
        Set-HandlerMode $prod
        $rt = $null
        if ($prod -eq 'arem_runtime') { $rt = Start-FreshRuntime } else { Stop-AllArem }
        $script:activeExp = Open-IsolatedExplorer
        try {
            $expectedArg = if ($prod -eq 'arem_runtime') { 'arem' } elseif ($prod -eq 'nilesoft') { 'nilesoft' } else { 'native' }
            # 1 warm-up open (excluded from warm_reuse steady-state window)
            $null = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, $expectedArg, 3000)
            Start-Sleep -Milliseconds 100
            if ($prod -eq 'arem_runtime') {
                $memoryAudit['after_1st_open'] = Get-RuntimeSnapshot $rt.Id
            }
            for ($i = 1; $i -le $WarmCount; $i++) {
                # Park cursor briefly off-item so Explorer does not leave a hover tooltip over sampleX/sampleY
                [A02Native]::SetCursorPos($script:activeExp.ClickX + 380, $script:activeExp.ClickY + 260) | Out-Null
                Start-Sleep -Milliseconds 35
                $obs = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, $expectedArg, 2500)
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
            if ($prod -eq 'arem_runtime') { Stop-AllArem }
        }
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
            $null = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, $expectedArg, 3000)
            Start-Sleep -Milliseconds 100
            for ($i = 1; $i -le $ControlWarmCount; $i++) {
                [A02Native]::SetCursorPos($script:activeExp.ClickX + 380, $script:activeExp.ClickY + 260) | Out-Null
                Start-Sleep -Milliseconds 35
                $obs = [A02Native]::MeasureRightClick($script:activeExp.Hwnd, $script:activeExp.ClickX, $script:activeExp.ClickY, $expectedArg, 2500)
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
} finally {
    if ($null -ne $script:activeExp) { Close-IsolatedExplorer $script:activeExp }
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
    Write-Host 'Restored HKCU registry, Shell Extensions\Blocked, config.toml, and original tray.'
}
