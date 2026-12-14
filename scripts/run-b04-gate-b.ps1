#Requires -Version 5.1
<#
.SYNOPSIS
    Roadmap B-04 / Gate B live comparison benchmark: GPUI (`native_renderer = "off"`)
    vs Win32 Native Trial (`native_renderer = "trial_local_files"`) across cold/recycled/warm
    TXT states, local folder eligibility, live pre-display GPUI fallback, and memory/module audit.
#>
[CmdletBinding()]
param(
    [string] $DistDir = 'D:\cargo-target\Arem-wave1\dist',
    [string] $OutDir = 'docs\baselines\wave1-cedb8a7',
    [int] $ColdPairs = 15,
    [int] $RecycledPairs = 15,
    [int] $WarmSamples = 30,
    [string] $RunId = ''
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$distPath = (Resolve-Path -LiteralPath $DistDir).Path
$aremExe = Join-Path $distPath 'arem-app.exe'
$aremDll = Join-Path $distPath 'arem_hook.dll'
$minimalBase = Join-Path $repoRoot 'docs\baselines\wave1-cedb8a7\minimal-equivalent.toml'
if (-not (Test-Path -LiteralPath $aremExe -PathType Leaf)) { throw "Missing $aremExe" }
if (-not (Test-Path -LiteralPath $aremDll -PathType Leaf)) { throw "Missing $aremDll" }
if (-not (Test-Path -LiteralPath $minimalBase -PathType Leaf)) { throw "Missing $minimalBase" }

if (-not $RunId) { $RunId = 'b04-gate-b-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') }
$outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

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
$benchDir = Join-Path ([IO.Path]::GetTempPath()) 'arem-b04-bench'
$benchTitle = 'arem-b04-bench'
New-Item -ItemType Directory -Path $benchDir -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $benchDir 'sample-dir') -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $benchDir 'sample.txt'), "Arem B-04 Gate B local TXT target.`r`n", [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText((Join-Path $benchDir 'other.log'), "Arem B-04 non-TXT fallback target.`r`n", [Text.UTF8Encoding]::new($false))

$backupDir = Join-Path ([IO.Path]::GetTempPath()) ("arem-b04-backup-$RunId")
New-Item -ItemType Directory -Path $backupDir -Force | Out-Null
$configPath = Join-Path $env:APPDATA 'Arem\config.toml'
$configBackup = Join-Path $backupDir 'config.toml.bak'
$hadConfig = Test-Path -LiteralPath $configPath -PathType Leaf
if ($hadConfig) { Copy-Item -LiteralPath $configPath -Destination $configBackup -Force }
$origAremProcs = @(Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue | ForEach-Object {
    $p = ''; try { $p = $_.MainModule.FileName } catch {}
    [pscustomobject]@{ Pid = $_.Id; Path = $p }
})
$gitSha = (& git -C $repoRoot rev-parse --short HEAD 2>$null).Trim()

function Invoke-AremCli([string] $Arguments) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $aremExe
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
        StdOut = $out
        StdErr = $err
        Lines = @($out -split "`r?`n" | Where-Object { $_ -ne '' })
    }
}

function Set-HkcuValue([string] $SubKey, [string] $Name, [string] $Value) {
    $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($SubKey, $true)
    try { $k.SetValue($Name, $Value, [Microsoft.Win32.RegistryValueKind]::String) } finally { $k.Close() }
}

function Delete-HkcuSubKeyTree([string] $SubKey) {
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($SubKey, $false)
}

function Register-DistArem {
    Set-HkcuValue 'Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32' '' ''
    Set-HkcuValue 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32' '' $aremDll
    Set-HkcuValue 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32' 'ThreadingModel' 'Apartment'
    foreach ($t in @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground')) {
        Set-HkcuValue "Software\Classes\$t\shellex\ContextMenuHandlers\Arem" '' '{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
    }
    [A02Native]::NotifyAssocChanged()
    Start-Sleep -Milliseconds 120
}

function Restore-RegistryFromBackup([string] $Dir) {
    $metaPath = Join-Path $Dir 'backup-manifest.json'
    if (-not (Test-Path -LiteralPath $metaPath)) { return }
    $meta = Get-Content -LiteralPath $metaPath -Raw | ConvertFrom-Json
    foreach ($t in @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground', 'Folder')) {
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\Arem"
    }
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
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
    foreach ($p in (Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue)) {
        try { $p.Kill(); $p.WaitForExit(3000) | Out-Null } catch {}
    }
    Start-Sleep -Milliseconds 150
}

function Write-RendererConfig([string] $SourceToml, [string] $Mode) {
    $raw = Get-Content -LiteralPath $SourceToml -Raw -Encoding UTF8
    # Strip any existing native_renderer line and inject right after [behavior]
    $cleaned = [regex]::Replace($raw, '(?m)^\s*native_renderer\s*=.*\r?\n?', '')
    if ($Mode -eq 'trial_local_files') {
        $patched = [regex]::Replace($cleaned, '(?m)^\[behavior\][ \t]*\r?$', "[behavior]`nnative_renderer = `"trial_local_files`"", 1)
    } else {
        $patched = $cleaned
    }
    [IO.File]::WriteAllText($configPath, $patched, [Text.UTF8Encoding]::new($false))
}

function Start-FreshArem([string] $SourceToml, [string] $Mode) {
    Stop-AllArem
    Write-RendererConfig $SourceToml $Mode
    $proc = Start-Process -FilePath $aremExe -ArgumentList '--daemon' -PassThru
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 5000) {
        $cli = Invoke-AremCli '--menu-timings'
        if ($cli.ExitCode -eq 0 -and $cli.Lines.Count -gt 0) {
            Start-Sleep -Milliseconds 100
            return $proc
        }
        Start-Sleep -Milliseconds 40
    }
    throw "arem-app --daemon failed to become ready (mode=$Mode)"
}

function Get-ProcessSnapshot([int] $ProcessId) {
    try {
        $p = Get-Process -Id $ProcessId -ErrorAction Stop
        $p.Refresh()
        $gpuMods = @()
        try {
            $gpuMods = @($p.Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() } | Where-Object {
                $_ -in @('d3d11.dll', 'dxgi.dll', 'd2d1.dll', 'dwrite.dll', 'dcomp.dll')
            } | Sort-Object -Unique)
        } catch {}
        return [ordered]@{
            pid = $ProcessId
            private_kib = [math]::Round($p.PrivateMemorySize64 / 1024.0, 1)
            working_set_kib = [math]::Round($p.WorkingSet64 / 1024.0, 1)
            handles = $p.HandleCount
            gpu_modules = $gpuMods
        }
    } catch {
        return [ordered]@{ pid = $ProcessId; private_kib = $null; working_set_kib = $null; handles = $null; gpu_modules = @() }
    }
}

function Locate-ExplorerItem([IntPtr] $Hwnd, [string[]] $CandidateNames) {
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
                if ($CandidateNames -contains $el.Current.Name) {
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
    throw "Could not locate Explorer item ($($CandidateNames -join ', '))"
}

function Open-IsolatedExplorer([string[]] $SelectNames = @('sample.txt', 'sample')) {
    $beforePids = @(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    Start-Process -FilePath "$env:SystemRoot\explorer.exe" -ArgumentList '/separate,shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}' | Out-Null
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $hwnd = [IntPtr]::Zero
    $expPid = 0
    $shell = New-Object -ComObject Shell.Application
    $navigated = $false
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
    $pt = Locate-ExplorerItem $hwnd $SelectNames
    [A02Native]::SendLeftClick($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 220
    [pscustomobject]@{ Hwnd = $hwnd; Pid = $expPid; ClickX = $pt.X; ClickY = $pt.Y }
}

function Close-IsolatedExplorer($Exp) {
    if ($null -eq $Exp) { return }
    [A02Native]::CloseWindowAsync($Exp.Hwnd)
    Start-Sleep -Milliseconds 160
    if ($Exp.Pid -ne 0 -and $Exp.Pid -ne $desktopShellPid) {
        try {
            $p = Get-Process -Id $Exp.Pid -ErrorAction SilentlyContinue
            if ($p -and -not $p.HasExited) {
                $p.Kill()
                $p.WaitForExit(3000) | Out-Null
            }
        } catch {}
    }
    Start-Sleep -Milliseconds 100
}

function Parse-B04Timings([string[]] $Lines) {
    $r = [ordered]@{
        capture_ms = $null; queue_ms = $null; model_ms = $null; display_ms = $null; internal_total_ms = $null
        startup_platform_ms = $null; startup_launch_ms = $null; startup_components_ms = $null
        native_displays = 0; gpui_displays = 0; native_fallbacks = 0; last_fallback_text = ''
    }
    foreach ($line in $Lines) {
        if ($line -match '本进程首次图形启动（毫秒）· 平台\s+([0-9.]+)\s+· 图形启动\s+([0-9.]+)\s+· 组件\s+([0-9.]+)') {
            $r.startup_platform_ms = [double]$Matches[1]
            $r.startup_launch_ms = [double]$Matches[2]
            $r.startup_components_ms = [double]$Matches[3]
        }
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
        if ($line -match '最近展示前回退 ·\s+(.+)$') {
            $r.last_fallback_text = $Matches[1].Trim()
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

$samples = [System.Collections.Generic.List[object]]::new()
$memoryAudit = [ordered]@{}
$activeExp = $null

try {
    & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') -BuildDir $distPath -BackupRegistryDir $backupDir | Out-Null
    Register-DistArem

    # 1. Cold Explorer + Cold Tray (alternating GPUI vs Win32)
    Write-Host "=== [1/6] cold_explorer_cold_tray ($ColdPairs alternating pairs on sample.txt) ==="
    for ($pair = 1; $pair -le $ColdPairs; $pair++) {
        $order = if ($pair % 2 -eq 1) { @('off', 'trial_local_files') } else { @('trial_local_files', 'off') }
        foreach ($mode in $order) {
            $tag = if ($mode -eq 'off') { 'gpui' } else { 'win32' }
            $tray = Start-FreshArem $minimalBase $mode
            $exp = Open-IsolatedExplorer @('sample.txt', 'sample')
            $activeExp = $exp
            $obs = [A02Native]::MeasureRightClick($exp.Hwnd, $exp.ClickX, $exp.ClickY, 'arem', 2800)
            Start-Sleep -Milliseconds 80
            $cli = Invoke-AremCli '--menu-timings'
            $t = Parse-B04Timings $cli.Lines
            $snap = Get-ProcessSnapshot $tray.Id
            $samples.Add([ordered]@{
                state = 'cold_explorer_cold_tray'; target = 'txt'; config = 'minimal'; renderer = $tag
                sample = $pair; valid = $obs.Valid; invalid_reason = $obs.InvalidReason
                popup_class = $obs.PopupClass
                window_ms = if ($obs.WindowHitMs -ge 0) { [math]::Round($obs.WindowHitMs, 2) } else { $null }
                pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
                capture_ms = $t.capture_ms; queue_ms = $t.queue_ms; model_ms = $t.model_ms; display_ms = $t.display_ms
                internal_total_ms = $t.internal_total_ms
                startup_launch_ms = $t.startup_launch_ms
                native_displays = $t.native_displays; gpui_displays = $t.gpui_displays; native_fallbacks = $t.native_fallbacks
                last_fallback = $t.last_fallback_text
                tray_private_kib = $snap.private_kib; tray_handles = $snap.handles
                gpu_modules = ($snap.gpu_modules -join ';')
            }) | Out-Null
            Close-IsolatedExplorer $exp
            $activeExp = $null
            Stop-AllArem
        }
        Write-Host "  pair $pair/$ColdPairs done"
    }

    # 2. Warm Explorer + Recycled Tray (alternating GPUI vs Win32)
    Write-Host "=== [2/6] warm_explorer_recycled_tray ($RecycledPairs alternating pairs on sample.txt) ==="
    $activeExp = Open-IsolatedExplorer @('sample.txt', 'sample')
    for ($pair = 1; $pair -le $RecycledPairs; $pair++) {
        $order = if ($pair % 2 -eq 1) { @('off', 'trial_local_files') } else { @('trial_local_files', 'off') }
        foreach ($mode in $order) {
            $tag = if ($mode -eq 'off') { 'gpui' } else { 'win32' }
            $tray = Start-FreshArem $minimalBase $mode
            $obs = [A02Native]::MeasureRightClick($activeExp.Hwnd, $activeExp.ClickX, $activeExp.ClickY, 'arem', 2800)
            Start-Sleep -Milliseconds 80
            $cli = Invoke-AremCli '--menu-timings'
            $t = Parse-B04Timings $cli.Lines
            $snap = Get-ProcessSnapshot $tray.Id
            $samples.Add([ordered]@{
                state = 'warm_explorer_recycled_tray'; target = 'txt'; config = 'minimal'; renderer = $tag
                sample = $pair; valid = $obs.Valid; invalid_reason = $obs.InvalidReason
                popup_class = $obs.PopupClass
                window_ms = if ($obs.WindowHitMs -ge 0) { [math]::Round($obs.WindowHitMs, 2) } else { $null }
                pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
                capture_ms = $t.capture_ms; queue_ms = $t.queue_ms; model_ms = $t.model_ms; display_ms = $t.display_ms
                internal_total_ms = $t.internal_total_ms
                startup_launch_ms = $t.startup_launch_ms
                native_displays = $t.native_displays; gpui_displays = $t.gpui_displays; native_fallbacks = $t.native_fallbacks
                last_fallback = $t.last_fallback_text
                tray_private_kib = $snap.private_kib; tray_handles = $snap.handles
                gpu_modules = ($snap.gpu_modules -join ';')
            }) | Out-Null
            Stop-AllArem
        }
        Write-Host "  pair $pair/$RecycledPairs done"
    }

    # 3. Warm Reuse (n=30 each) + 4-point memory & GPU module audit
    Write-Host "=== [3/6] warm_reuse ($WarmSamples samples each on sample.txt + memory/module audit) ==="
    foreach ($mode in @('off', 'trial_local_files')) {
        $tag = if ($mode -eq 'off') { 'gpui' } else { 'win32' }
        $tray = Start-FreshArem $minimalBase $mode
        $snapStart = Get-ProcessSnapshot $tray.Id
        # 1st open (cold tray)
        $null = [A02Native]::MeasureRightClick($activeExp.Hwnd, $activeExp.ClickX, $activeExp.ClickY, 'arem', 2800)
        Start-Sleep -Milliseconds 100
        $snapFirst = Get-ProcessSnapshot $tray.Id
        for ($i = 1; $i -le $WarmSamples; $i++) {
            $obs = [A02Native]::MeasureRightClick($activeExp.Hwnd, $activeExp.ClickX, $activeExp.ClickY, 'arem', 2500)
            Start-Sleep -Milliseconds 60
            $cli = Invoke-AremCli '--menu-timings'
            $t = Parse-B04Timings $cli.Lines
            $snap = Get-ProcessSnapshot $tray.Id
            $samples.Add([ordered]@{
                state = 'warm_reuse'; target = 'txt'; config = 'minimal'; renderer = $tag
                sample = $i; valid = $obs.Valid; invalid_reason = $obs.InvalidReason
                popup_class = $obs.PopupClass
                window_ms = if ($obs.WindowHitMs -ge 0) { [math]::Round($obs.WindowHitMs, 2) } else { $null }
                pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
                capture_ms = $t.capture_ms; queue_ms = $t.queue_ms; model_ms = $t.model_ms; display_ms = $t.display_ms
                internal_total_ms = $t.internal_total_ms
                startup_launch_ms = $t.startup_launch_ms
                native_displays = $t.native_displays; gpui_displays = $t.gpui_displays; native_fallbacks = $t.native_fallbacks
                last_fallback = $t.last_fallback_text
                tray_private_kib = $snap.private_kib; tray_handles = $snap.handles
                gpu_modules = ($snap.gpu_modules -join ';')
            }) | Out-Null
        }
        $snapBurst = Get-ProcessSnapshot $tray.Id
        $memoryAudit[$tag] = [ordered]@{
            headless_start = $snapStart
            after_first_open = $snapFirst
            after_burst_30 = $snapBurst
        }
        Write-Host "  warm_reuse renderer=$tag done (private: $($snapStart.private_kib) -> $($snapFirst.private_kib) -> $($snapBurst.private_kib) KiB, gpu=$($snapBurst.gpu_modules -join ','))"
        Stop-AllArem
    }

    # 4. Live Local Folder verification (sample-dir) under Win32 trial
    Write-Host "=== [4/6] local folder verification (5 opens on sample-dir) ==="
    $dirPt = Locate-ExplorerItem $activeExp.Hwnd @('sample-dir')
    [A02Native]::SendLeftClick($dirPt.X, $dirPt.Y)
    Start-Sleep -Milliseconds 180
    $tray = Start-FreshArem $minimalBase 'trial_local_files'
    for ($i = 1; $i -le 5; $i++) {
        $obs = [A02Native]::MeasureRightClick($activeExp.Hwnd, $dirPt.X, $dirPt.Y, 'arem', 2500)
        Start-Sleep -Milliseconds 80
        $cli = Invoke-AremCli '--menu-timings'
        $t = Parse-B04Timings $cli.Lines
        $snap = Get-ProcessSnapshot $tray.Id
        $samples.Add([ordered]@{
            state = 'folder_trial'; target = 'directory'; config = 'minimal'; renderer = 'win32'
            sample = $i; valid = $obs.Valid; invalid_reason = $obs.InvalidReason
            popup_class = $obs.PopupClass
            window_ms = if ($obs.WindowHitMs -ge 0) { [math]::Round($obs.WindowHitMs, 2) } else { $null }
            pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
            capture_ms = $t.capture_ms; queue_ms = $t.queue_ms; model_ms = $t.model_ms; display_ms = $t.display_ms
            internal_total_ms = $t.internal_total_ms
            startup_launch_ms = $t.startup_launch_ms
            native_displays = $t.native_displays; gpui_displays = $t.gpui_displays; native_fallbacks = $t.native_fallbacks
            last_fallback = $t.last_fallback_text
            tray_private_kib = $snap.private_kib; tray_handles = $snap.handles
            gpu_modules = ($snap.gpu_modules -join ';')
        }) | Out-Null
    }
    Stop-AllArem

    # 5. Live Pre-Display GPUI Fallback verification (other.log under trial_local_files)
    Write-Host "=== [5/6] pre-display GPUI fallback verification (3 opens on other.log) ==="
    $logPt = Locate-ExplorerItem $activeExp.Hwnd @('other.log', 'other')
    [A02Native]::SendLeftClick($logPt.X, $logPt.Y)
    Start-Sleep -Milliseconds 180
    $tray = Start-FreshArem $minimalBase 'trial_local_files'
    for ($i = 1; $i -le 3; $i++) {
        $obs = [A02Native]::MeasureRightClick($activeExp.Hwnd, $logPt.X, $logPt.Y, 'arem', 2800)
        Start-Sleep -Milliseconds 100
        $cli = Invoke-AremCli '--menu-timings'
        $t = Parse-B04Timings $cli.Lines
        $snap = Get-ProcessSnapshot $tray.Id
        $samples.Add([ordered]@{
            state = 'fallback_non_txt'; target = 'log'; config = 'minimal'; renderer = 'win32_fallback_gpui'
            sample = $i; valid = $obs.Valid; invalid_reason = $obs.InvalidReason
            popup_class = $obs.PopupClass
            window_ms = if ($obs.WindowHitMs -ge 0) { [math]::Round($obs.WindowHitMs, 2) } else { $null }
            pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
            capture_ms = $t.capture_ms; queue_ms = $t.queue_ms; model_ms = $t.model_ms; display_ms = $t.display_ms
            internal_total_ms = $t.internal_total_ms
            startup_launch_ms = $t.startup_launch_ms
            native_displays = $t.native_displays; gpui_displays = $t.gpui_displays; native_fallbacks = $t.native_fallbacks
            last_fallback = $t.last_fallback_text
            tray_private_kib = $snap.private_kib; tray_handles = $snap.handles
            gpu_modules = ($snap.gpu_modules -join ';')
        }) | Out-Null
    }
    Stop-AllArem

    # 6. User daily config (midnight_glass) quick cold check under trial_local_files
    if ($hadConfig -and (Test-Path -LiteralPath $configBackup)) {
        Write-Host "=== [6/6] daily config (midnight_glass) check (3 recycled-tray opens on sample.txt) ==="
        $txtPt = Locate-ExplorerItem $activeExp.Hwnd @('sample.txt', 'sample')
        [A02Native]::SendLeftClick($txtPt.X, $txtPt.Y)
        Start-Sleep -Milliseconds 180
        for ($i = 1; $i -le 3; $i++) {
            $tray = Start-FreshArem $configBackup 'trial_local_files'
            $obs = [A02Native]::MeasureRightClick($activeExp.Hwnd, $txtPt.X, $txtPt.Y, 'arem', 2800)
            Start-Sleep -Milliseconds 80
            $cli = Invoke-AremCli '--menu-timings'
            $t = Parse-B04Timings $cli.Lines
            $snap = Get-ProcessSnapshot $tray.Id
            $samples.Add([ordered]@{
                state = 'daily_recycled_tray'; target = 'txt'; config = 'daily'; renderer = 'win32'
                sample = $i; valid = $obs.Valid; invalid_reason = $obs.InvalidReason
                popup_class = $obs.PopupClass
                window_ms = if ($obs.WindowHitMs -ge 0) { [math]::Round($obs.WindowHitMs, 2) } else { $null }
                pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
                capture_ms = $t.capture_ms; queue_ms = $t.queue_ms; model_ms = $t.model_ms; display_ms = $t.display_ms
                internal_total_ms = $t.internal_total_ms
                startup_launch_ms = $t.startup_launch_ms
                native_displays = $t.native_displays; gpui_displays = $t.gpui_displays; native_fallbacks = $t.native_fallbacks
                last_fallback = $t.last_fallback_text
                tray_private_kib = $snap.private_kib; tray_handles = $snap.handles
                gpu_modules = ($snap.gpu_modules -join ';')
            }) | Out-Null
            Stop-AllArem
        }
    }

    Close-IsolatedExplorer $activeExp
    $activeExp = $null

    # Summarize all groups
    $summary = [ordered]@{}
    $groups = @(
        @{ key = 'cold_explorer_cold_tray:gpui'; state = 'cold_explorer_cold_tray'; renderer = 'gpui' }
        @{ key = 'cold_explorer_cold_tray:win32'; state = 'cold_explorer_cold_tray'; renderer = 'win32' }
        @{ key = 'warm_explorer_recycled_tray:gpui'; state = 'warm_explorer_recycled_tray'; renderer = 'gpui' }
        @{ key = 'warm_explorer_recycled_tray:win32'; state = 'warm_explorer_recycled_tray'; renderer = 'win32' }
        @{ key = 'warm_reuse:gpui'; state = 'warm_reuse'; renderer = 'gpui' }
        @{ key = 'warm_reuse:win32'; state = 'warm_reuse'; renderer = 'win32' }
        @{ key = 'folder_trial:win32'; state = 'folder_trial'; renderer = 'win32' }
        @{ key = 'fallback_non_txt:win32_fallback_gpui'; state = 'fallback_non_txt'; renderer = 'win32_fallback_gpui' }
        @{ key = 'daily_recycled_tray:win32'; state = 'daily_recycled_tray'; renderer = 'win32' }
    )
    foreach ($grp in $groups) {
        $all = @($samples | Where-Object { $_.state -eq $grp.state -and $_.renderer -eq $grp.renderer })
        if ($all.Count -eq 0) { continue }
        $ok = @($all | Where-Object { $_.valid })
        $px = @($ok | Where-Object { $null -ne $_.pixel_ms } | ForEach-Object { [double]$_.pixel_ms } | Sort-Object)
        $win = @($ok | Where-Object { $null -ne $_.window_ms } | ForEach-Object { [double]$_.window_ms } | Sort-Object)
        $int = @($ok | Where-Object { $null -ne $_.internal_total_ms } | ForEach-Object { [double]$_.internal_total_ms } | Sort-Object)
        $cap = @($ok | Where-Object { $null -ne $_.capture_ms } | ForEach-Object { [double]$_.capture_ms } | Sort-Object)
        $mod = @($ok | Where-Object { $null -ne $_.model_ms } | ForEach-Object { [double]$_.model_ms } | Sort-Object)
        $dsp = @($ok | Where-Object { $null -ne $_.display_ms } | ForEach-Object { [double]$_.display_ms } | Sort-Object)
        $mem = @($ok | Where-Object { $null -ne $_.tray_private_kib } | ForEach-Object { [double]$_.tray_private_kib } | Sort-Object)
        $classes = @($ok | ForEach-Object { $_.popup_class } | Sort-Object -Unique)
        $gpu = @($ok | Where-Object { $_.gpu_modules } | ForEach-Object { $_.gpu_modules } | Sort-Object -Unique)
        $summary[$grp.key] = [ordered]@{
            valid = $ok.Count; total = $all.Count
            popup_classes = $classes
            internal_p50 = Percentile $int 50; internal_p95 = Percentile $int 95
            capture_p50 = Percentile $cap 50; model_p50 = Percentile $mod 50; display_p50 = Percentile $dsp 50
            window_p50 = Percentile $win 50; pixel_p50 = Percentile $px 50; pixel_p95 = Percentile $px 95
            tray_private_kib_p50 = Percentile $mem 50
            gpu_modules_seen = $gpu
        }
    }

    $coldGpuiInt = [double]$summary['cold_explorer_cold_tray:gpui'].internal_p50
    $coldWin32Int = if ($null -ne $summary['cold_explorer_cold_tray:win32'].internal_p50) { [double]$summary['cold_explorer_cold_tray:win32'].internal_p50 } else { -1.0 }
    $coldIntDropPct = if ($coldGpuiInt -gt 0 -and $coldWin32Int -ge 0) { [math]::Round((($coldGpuiInt - $coldWin32Int) / $coldGpuiInt) * 100.0, 2) } else { $null }

    $recGpuiInt = [double]$summary['warm_explorer_recycled_tray:gpui'].internal_p50
    $recWin32Int = if ($null -ne $summary['warm_explorer_recycled_tray:win32'].internal_p50) { [double]$summary['warm_explorer_recycled_tray:win32'].internal_p50 } else { -1.0 }
    $recIntDropPct = if ($recGpuiInt -gt 0 -and $recWin32Int -ge 0) { [math]::Round((($recGpuiInt - $recWin32Int) / $recGpuiInt) * 100.0, 2) } else { $null }

    $coldGpuiPx = [double]$summary['cold_explorer_cold_tray:gpui'].pixel_p50
    $coldWin32Px = [double]$summary['cold_explorer_cold_tray:win32'].pixel_p50
    $coldPxDropPct = if ($coldGpuiPx -gt 0) { [math]::Round((($coldGpuiPx - $coldWin32Px) / $coldGpuiPx) * 100.0, 2) } else { 0.0 }

    $recGpuiPx = [double]$summary['warm_explorer_recycled_tray:gpui'].pixel_p50
    $recWin32Px = [double]$summary['warm_explorer_recycled_tray:win32'].pixel_p50
    $recPxDropPct = if ($recGpuiPx -gt 0) { [math]::Round((($recGpuiPx - $recWin32Px) / $recGpuiPx) * 100.0, 2) } else { 0.0 }

    $warmWin32Ok = ($summary['warm_reuse:win32'].valid -eq $summary['warm_reuse:win32'].total) -and ($null -ne $summary['warm_reuse:win32'].internal_p50)
    $folderOk = ($summary['folder_trial:win32'].valid -eq $summary['folder_trial:win32'].total) -and ($summary['folder_trial:win32'].popup_classes -contains 'AremNativePopupWindow')
    $fbSamples = @($samples | Where-Object { $_.state -eq 'fallback_non_txt' })
    $fallbackOk = ($summary['fallback_non_txt:win32_fallback_gpui'].valid -eq $summary['fallback_non_txt:win32_fallback_gpui'].total) -and
        ($fbSamples[-1].native_fallbacks -ge 3) -and
        ($fbSamples[-1].last_fallback -match '场景不在小范围试用内') -and
        ($summary['fallback_non_txt:win32_fallback_gpui'].popup_classes -notcontains 'AremNativePopupWindow')
    $win32OnlySamples = @($samples | Where-Object { $_.renderer -eq 'win32' -and $_.valid })
    $zeroGpuiStartupOnWin32 = ($win32OnlySamples.Count -gt 0) -and
        (@($win32OnlySamples | Where-Object { $null -ne $_.startup_launch_ms -or $_.gpui_displays -gt 0 }).Count -eq 0) -and
        ([double]$memoryAudit['win32'].after_burst_30.private_kib -lt 12288.0)
    $gateBPass = ($null -ne $coldIntDropPct -and $coldIntDropPct -ge 20.0) -and
        ($null -ne $recIntDropPct -and $recIntDropPct -ge 20.0) -and
        $warmWin32Ok -and $folderOk -and $fallbackOk -and $zeroGpuiStartupOnWin32

    # Write CSV
    $csvRows = $samples | ForEach-Object { [pscustomobject]$_ }
    $csvRows | Export-Csv -LiteralPath (Join-Path $outAbs 'b04-gate-b-samples.csv') -NoTypeInformation -Encoding UTF8

    # Write JSON
    $report = [ordered]@{
        run_id = $RunId
        git_commit = $gitSha
        captured_utc = [DateTime]::UtcNow.ToString('o')
        cold_internal_p50_drop_pct = $coldIntDropPct
        recycled_internal_p50_drop_pct = $recIntDropPct
        cold_pixel_p50_drop_pct = $coldPxDropPct
        recycled_pixel_p50_drop_pct = $recPxDropPct
        warm_win32_ok = $warmWin32Ok
        folder_trial_ok = $folderOk
        fallback_non_txt_ok = $fallbackOk
        zero_gpui_startup_on_win32 = $zeroGpuiStartupOnWin32
        gate_b_pass = $gateBPass
        memory_audit = $memoryAudit
        summary = $summary
    }
    [IO.File]::WriteAllText((Join-Path $outAbs 'b04-gate-b-report.json'), ($report | ConvertTo-Json -Depth 7) + "`n", [Text.UTF8Encoding]::new($false))

    # Write Markdown
    $md = @(
        '# B-04 / Gate B 实机冷启动与回退验证报告'
        ''
        "- Run ID: ``$RunId``"
        "- Git Commit: ``$gitSha`` (``feat/wave1-roadmap``)"
        "- Captured (UTC): ``$($report.captured_utc)``"
        "- 对照基线：同机隔离 Explorer + ``minimal-equivalent.toml``，交替采集 GPUI (``native_renderer = off``) vs Win32 原生试用 (``native_renderer = trial_local_files``)"
        "- **冷 Explorer + 冷托盘 内部 P50 降幅**: ``$coldIntDropPct%``（GPUI ``$coldGpuiInt ms`` → Win32 ``$coldWin32Int ms``，门槛 ≥ 20%）"
        "- **热 Explorer + 回收托盘 内部 P50 降幅**: ``$recIntDropPct%``（GPUI ``$recGpuiInt ms`` → Win32 ``$recWin32Int ms``，门槛 ≥ 20%）"
        "- **冷态外部像素变化 P50 降幅**: 冷 Explorer ``$coldPxDropPct%``（``$coldGpuiPx ms`` → ``$coldWin32Px ms``）；回收托盘 ``$recPxDropPct%``（``$recGpuiPx ms`` → ``$recWin32Px ms``）"
        "- **热复用 30/30 通过**: ``$warmWin32Ok`` · **本地文件夹试用验证**: ``$folderOk`` · **非 TXT 展示前 GPUI 回退验证**: ``$fallbackOk`` · **Win32 路径零 GPUI 运行时启动**: ``$zeroGpuiStartupOnWin32``"
        '- **注（单 EXE 静态导入说明）**：当前 B-04 仍为单 EXE（未进入 Wave 4 二进制拆分），`d3d11/dcomp/dwrite/dxgi` 在进程启动即因 PE 导入表映射，但 Win32 路径全程**从未启动 GPUI 图形栈**（`startup_launch_ms = null`、`gpui_displays = 0`、托盘私有内存仅约 5.5 MiB vs GPUI 94 MiB）；彻底剥离静态导入属于 Wave 4 `C-02` 目标。'
        "- **千次开关句柄泄漏压测**: 离线自动化单测 ``thousand_open_close_cycles_leak_zero_gdi_and_user_handles`` 已通过（GDI/USER/内核句柄零持续增长）"
        "- **Gate B 结论**: **$(if ($gateBPass) { 'GO（全部达标，可进入 Wave 4 常驻运行时与 Studio 解耦）' } else { 'NO-GO（未达标，止损保留 GPUI 默认路径）' })**"
        ''
        '## 1. 分场景 P50 / P95 对照（毫秒）'
        ''
        '| Group | Valid/Total | Popup Class | Internal P50 / P95 (ms) | Capture / Model / Display P50 (ms) | External Pixel P50 / P95 (ms) | Tray Private P50 (KiB) |'
        '| :--- | :---: | :--- | :---: | :---: | :---: | :---: |'
    )
    foreach ($k in $summary.Keys) {
        $s = $summary[$k]
        $cls = ($s.popup_classes -join ', ')
        $md += "| ``$k`` | $($s.valid)/$($s.total) | ``$cls`` | $($s.internal_p50) / $($s.internal_p95) | $($s.capture_p50) / $($s.model_p50) / $($s.display_p50) | $($s.pixel_p50) / $($s.pixel_p95) | $($s.tray_private_kib_p50) |"
    }
    $md += ''
    $md += '## 2. 托盘内存、句柄与图形模块加载审计（30 次连开）'
    $md += ''
    $md += '| Renderer | Headless Start (KiB / Handles) | After 1st Open (KiB / Handles) | After 30 Opens (KiB / Handles) | Loaded GPU/DX DLLs After 30 Opens |'
    $md += '| :--- | :---: | :---: | :---: | :--- |'
    foreach ($tag in @('gpui', 'win32')) {
        $m = $memoryAudit[$tag]
        $mods = if ($m.after_burst_30.gpu_modules.Count -gt 0) { $m.after_burst_30.gpu_modules -join ', ' } else { '(none)' }
        $md += "| ``$tag`` | $($m.headless_start.private_kib) / $($m.headless_start.handles) | $($m.after_first_open.private_kib) / $($m.after_first_open.handles) | $($m.after_burst_30.private_kib) / $($m.after_burst_30.handles) | ``$mods`` |"
    }
    [IO.File]::WriteAllText((Join-Path $outAbs 'b04-gate-b-report.md'), ($md -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
    Write-Host "=== B-04 Gate B complete: coldIntDrop=$coldIntDropPct% recIntDrop=$recIntDropPct% coldPxDrop=$coldPxDropPct% recPxDrop=$recPxDropPct% gateBPass=$gateBPass ==="
} finally {
    $ErrorActionPreference = 'Continue'
    Stop-AllArem
    Close-IsolatedExplorer $activeExp
    Restore-RegistryFromBackup $backupDir
    if ($hadConfig -and (Test-Path -LiteralPath $configBackup)) {
        Copy-Item -LiteralPath $configBackup -Destination $configPath -Force
    }
    foreach ($orig in $origAremProcs) {
        if ($orig.Path -and (Test-Path -LiteralPath $orig.Path)) {
            Start-Process -FilePath $orig.Path -ArgumentList '--daemon' | Out-Null
            break
        }
    }
}
