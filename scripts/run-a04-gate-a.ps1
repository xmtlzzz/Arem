#Requires -Version 5.1
<#
.SYNOPSIS
    Roadmap A-04 / Gate A live comparison experiment: `off` vs `observe_only` vs `enabled`
    built-in icon skip modes on an isolated Explorer window and local TXT target.
#>
[CmdletBinding()]
param(
    [string] $DistDir = 'D:\cargo-target\Arem-wave1\dist',
    [string] $OutDir = 'docs\baselines\wave1-cedb8a7',
    [int] $Rounds = 3,
    [int] $SamplesPerRound = 10,
    [string] $RunId = ''
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$distPath = (Resolve-Path -LiteralPath $DistDir).Path
$aremExe = Join-Path $distPath 'arem-app.exe'
$aremDll = Join-Path $distPath 'arem_hook.dll'
$minimalBase = Join-Path $repoRoot 'docs\baselines\wave1-cedb8a7\minimal-equivalent.toml'
if (-not $RunId) { $RunId = 'a04-gate-a-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') }
$outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

# Reuse the exact native observer/driver from run-a02-baseline.ps1
$a02Source = Get-Content -LiteralPath (Join-Path $repoRoot 'scripts\run-a02-baseline.ps1') -Raw
if ($a02Source -match '(?s)\$nativeCs = @"\r?\n(.*?)\r?\n"@') {
    try { Add-Type -TypeDefinition $Matches[1] -ErrorAction SilentlyContinue } catch {}
} else {
    throw "Could not extract A02Native helper from run-a02-baseline.ps1"
}
[A02Native]::InitDpi()

$desktopShellPid = [A02Native]::GetDesktopShellPid()
$benchDir = Join-Path ([IO.Path]::GetTempPath()) 'arem-a02-bench'
$benchTitle = 'arem-a02-bench'
New-Item -ItemType Directory -Path $benchDir -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $benchDir 'sample.txt'), "Arem A-04 Gate A sample file.`r`n", [Text.UTF8Encoding]::new($false))

$backupDir = Join-Path ([IO.Path]::GetTempPath()) ("arem-a04-backup-$RunId")
New-Item -ItemType Directory -Path $backupDir -Force | Out-Null
$configPath = Join-Path $env:APPDATA 'Arem\config.toml'
$configBackup = Join-Path $backupDir 'config.toml.bak'
$hadConfig = Test-Path -LiteralPath $configPath -PathType Leaf
if ($hadConfig) { Copy-Item -LiteralPath $configPath -Destination $configBackup -Force }
$origAremProcs = @(Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue | ForEach-Object {
    $p = ''; try { $p = $_.MainModule.FileName } catch {}
    [pscustomobject]@{ Pid = $_.Id; Path = $p }
})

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

function Write-ModeConfig([string] $Mode) {
    $baseToml = Get-Content -LiteralPath $minimalBase -Raw -Encoding UTF8
    $patched = $baseToml -replace '(?m)^show_native_items = true$', "show_native_items = true`nicon_skip_mode = `"$Mode`""
    [IO.File]::WriteAllText($configPath, $patched, [Text.UTF8Encoding]::new($false))
}

function Start-AremForMode([string] $Mode) {
    Stop-AllArem
    Write-ModeConfig $Mode
    $proc = Start-Process -FilePath $aremExe -ArgumentList '--daemon' -PassThru
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 5000) {
        $cli = Invoke-AremCli '--menu-timings'
        if ($cli.ExitCode -eq 0 -and $cli.Lines.Count -gt 0) {
            Start-Sleep -Milliseconds 120
            return $proc
        }
        Start-Sleep -Milliseconds 50
    }
    throw "arem-app --daemon did not become ready for mode $Mode"
}

function Open-IsolatedExplorer {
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

    $clickPt = $null
    $uiaSw = [Diagnostics.Stopwatch]::StartNew()
    while ($uiaSw.ElapsedMilliseconds -lt 6000) {
        try {
            $rootEl = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
            $cond = New-Object System.Windows.Automation.PropertyCondition(
                [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                [System.Windows.Automation.ControlType]::ListItem
            )
            $items = $rootEl.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
            for ($i = 0; $i -lt $items.Count; $i++) {
                $el = $items.Item($i)
                if ($el.Current.Name -eq 'sample.txt' -or $el.Current.Name -eq 'sample') {
                    $r = $el.Current.BoundingRectangle
                    if (-not $r.IsEmpty -and $r.Width -gt 10) {
                        $clickPt = [pscustomobject]@{
                            X = [int][math]::Round($r.Left + [math]::Min(110.0, $r.Width / 2.0))
                            Y = [int][math]::Round($r.Top + ($r.Height / 2.0))
                        }
                        break
                    }
                }
            }
        } catch {}
        if ($null -ne $clickPt) { break }
        Start-Sleep -Milliseconds 100
    }
    if ($null -eq $clickPt) { throw "Could not locate sample.txt" }
    [A02Native]::SendLeftClick($clickPt.X, $clickPt.Y)
    Start-Sleep -Milliseconds 250
    [pscustomobject]@{ Hwnd = $hwnd; Pid = $expPid; ClickX = $clickPt.X; ClickY = $clickPt.Y }
}

function Parse-A04Timings([string[]] $Lines) {
    $r = [ordered]@{
        capture_ms = $null; icons_ms = $null; internal_total_ms = $null
        candidates = $null; converted = $null; failed = $null; capped = $null
        skipped = 0; would_skip = 0; image_kib = $null
    }
    foreach ($line in $Lines) {
        if ($line -match '上次显示（毫秒）· 采集\s+([0-9.]+).*总计约\s+([0-9.]+)') {
            $r.capture_ms = [double]$Matches[1]
            $r.internal_total_ms = [double]$Matches[2]
        }
        if ($line -match '上次图标采集 · 候选\s+(\d+)\s+·\s+转换\s+(\d+)\s+·\s+失败\s+(\d+)\s+·\s+超预算\s+(\d+)(.*?)·\s+([0-9.]+)\s+KiB\s+·\s+耗时\s+([0-9.]+)\s+ms') {
            $r.candidates = [int]$Matches[1]
            $r.converted = [int]$Matches[2]
            $r.failed = [int]$Matches[3]
            $r.capped = [int]$Matches[4]
            $mid = $Matches[5]
            $r.image_kib = [double]$Matches[6]
            $r.icons_ms = [double]$Matches[7]
            if ($mid -match '(?<!可)跳过内置\s+(\d+)') { $r.skipped = [int]$Matches[1] }
            if ($mid -match '可跳过内置\s+(\d+)') { $r.would_skip = [int]$Matches[1] }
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

$rows = [System.Collections.Generic.List[object]]::new()
$exp = $null
try {
    & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') -BuildDir $distPath -BackupRegistryDir $backupDir | Out-Null
    Register-DistArem
    $exp = Open-IsolatedExplorer
    $modes = @('off', 'observe_only', 'enabled')

    for ($round = 1; $round -le $Rounds; $round++) {
        for ($s = 0; $s -lt $modes.Count; $s++) {
            $mode = $modes[($round - 1 + $s) % $modes.Count]
            $null = Start-AremForMode $mode
            # 1 warm-up click to enter warm_reuse state cleanly
            $null = [A02Native]::MeasureRightClick($exp.Hwnd, $exp.ClickX, $exp.ClickY, 'arem', 2500)
            Start-Sleep -Milliseconds 120
            for ($i = 1; $i -le $SamplesPerRound; $i++) {
                $obs = [A02Native]::MeasureRightClick($exp.Hwnd, $exp.ClickX, $exp.ClickY, 'arem', 2500)
                Start-Sleep -Milliseconds 70
                $cli = Invoke-AremCli '--menu-timings'
                $t = Parse-A04Timings $cli.Lines
                $rows.Add([ordered]@{
                    round = $round; sample = $i; mode = $mode
                    valid = $obs.Valid; invalid_reason = $obs.InvalidReason
                    pixel_ms = if ($obs.PixelChangeMs -ge 0) { [math]::Round($obs.PixelChangeMs, 2) } else { $null }
                    capture_ms = $t.capture_ms; icons_ms = $t.icons_ms; internal_total_ms = $t.internal_total_ms
                    candidates = $t.candidates; converted = $t.converted; failed = $t.failed
                    skipped = $t.skipped; would_skip = $t.would_skip; image_kib = $t.image_kib
                }) | Out-Null
            }
            Write-Host "[round $round/$Rounds] mode=$mode completed $SamplesPerRound warm samples"
            Stop-AllArem
        }
    }

    # Summarize per mode
    $summary = [ordered]@{}
    foreach ($mode in $modes) {
        $g = @($rows | Where-Object { $_.mode -eq $mode -and $_.valid })
        $px = @($g | Where-Object { $null -ne $_.pixel_ms } | ForEach-Object { [double]$_.pixel_ms } | Sort-Object)
        $ico = @($g | Where-Object { $null -ne $_.icons_ms } | ForEach-Object { [double]$_.icons_ms } | Sort-Object)
        $cap = @($g | Where-Object { $null -ne $_.capture_ms } | ForEach-Object { [double]$_.capture_ms } | Sort-Object)
        $tot = @($g | Where-Object { $null -ne $_.internal_total_ms } | ForEach-Object { [double]$_.internal_total_ms } | Sort-Object)
        $last = if ($g.Count -gt 0) { $g[-1] } else { $null }
        $summary[$mode] = [ordered]@{
            valid = $g.Count
            total = @($rows | Where-Object { $_.mode -eq $mode }).Count
            icons_p50 = Percentile $ico 50
            icons_p95 = Percentile $ico 95
            capture_p50 = Percentile $cap 50
            internal_p50 = Percentile $tot 50
            internal_p95 = Percentile $tot 95
            pixel_p50 = Percentile $px 50
            pixel_p95 = Percentile $px 95
            candidates = if ($last) { $last.candidates } else { $null }
            converted = if ($last) { $last.converted } else { $null }
            skipped = if ($last) { $last.skipped } else { $null }
            would_skip = if ($last) { $last.would_skip } else { $null }
            image_kib = if ($last) { $last.image_kib } else { $null }
        }
    }

    $offIco = [double]$summary['off'].icons_p50
    $enIco = [double]$summary['enabled'].icons_p50
    $iconDropPct = if ($offIco -gt 0) { [math]::Round((($offIco - $enIco) / $offIco) * 100.0, 2) } else { 0.0 }
    $offPx95 = [double]$summary['off'].pixel_p95
    $enPx95 = [double]$summary['enabled'].pixel_p95
    $px95RegPct = if ($offPx95 -gt 0) { [math]::Round((($enPx95 - $offPx95) / $offPx95) * 100.0, 2) } else { 0.0 }
    $gateAPass = ($iconDropPct -ge 20.0) -and ($px95RegPct -le 5.0)

    $outJson = [ordered]@{
        run_id = $RunId
        captured_utc = [DateTime]::UtcNow.ToString('o')
        summary = $summary
        icons_p50_drop_pct = $iconDropPct
        pixel_p95_regression_pct = $px95RegPct
        gate_a_pass = $gateAPass
        samples = $rows
    }
    [IO.File]::WriteAllText((Join-Path $outAbs 'a04-gate-a-report.json'), ($outJson | ConvertTo-Json -Depth 6) + "`n", [Text.UTF8Encoding]::new($false))

    $md = @(
        '# A-04 Gate A 内置图标跳过对比实验报告'
        ''
        "- Run ID: ``$RunId``"
        "- Captured (UTC): ``$($outJson.captured_utc)``"
        "- Target: 隔离目录本地 TXT (``minimal-equivalent.toml`` + ``compact_quick_actions = true``)，每档 ``$($Rounds * $SamplesPerRound)`` 次热态交替样本"
        "- **图标耗时 P50 降幅**: ``$iconDropPct%``（门槛 ≥ 20%）"
        "- **整体像素变化 P95 回退**: ``$px95RegPct%``（门槛 ≤ 5%）"
        "- **Gate A 结论**: **$(if ($gateAPass) { 'PASS (可开放默认开关)' } else { 'NO-GO (保持默认关闭 icon_skip_mode = off，仅留实验开关)' })**"
        ''
        '| Mode | Valid/Total | Icons P50 / P95 (ms) | Capture P50 (ms) | Internal P50 / P95 (ms) | Pixel P50 / P95 (ms) | Converted / Cand | Skipped / WouldSkip | Image KiB |'
        '| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |'
    )
    foreach ($mode in $modes) {
        $m = $summary[$mode]
        $md += "| ``$mode`` | $($m.valid)/$($m.total) | $($m.icons_p50) / $($m.icons_p95) | $($m.capture_p50) | $($m.internal_p50) / $($m.internal_p95) | $($m.pixel_p50) / $($m.pixel_p95) | $($m.converted)/$($m.candidates) | $($m.skipped)/$($m.would_skip) | $($m.image_kib) |"
    }
    [IO.File]::WriteAllText((Join-Path $outAbs 'a04-gate-a-report.md'), ($md -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
    Write-Host "=== A-04 Gate A report written: iconDropPct=$iconDropPct% px95RegPct=$px95RegPct% gateAPass=$gateAPass ==="
} finally {
    $ErrorActionPreference = 'Continue'
    Stop-AllArem
    if ($exp) {
        [A02Native]::CloseWindowAsync($exp.Hwnd)
        if ($exp.Pid -ne 0 -and $exp.Pid -ne $desktopShellPid) {
            try { Stop-Process -Id $exp.Pid -Force -ErrorAction SilentlyContinue } catch {}
        }
    }
    Restore-RegistryFromBackup $backupDir
    if ($hadConfig -and (Test-Path -LiteralPath $configBackup)) {
        Copy-Item -LiteralPath $configBackup -Destination $configPath -Force
    }
    if ($origAremProcs.Count -gt 0 -and $origAremProcs[0].Path -and (Test-Path -LiteralPath $origAremProcs[0].Path)) {
        Start-Sleep -Milliseconds 350
        Start-Process -FilePath $origAremProcs[0].Path -ArgumentList '--daemon' | Out-Null
    }
}
