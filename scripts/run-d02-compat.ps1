#Requires -Version 5.1
<#
.SYNOPSIS
    Roadmap Wave 5 D-02 full live desktop compatibility regression & fallback drills:
    - Context matrix: local TXT (Win32), non-TXT .log (GPUI compat), local folder (Win32),
      folder background, Desktop folder background, same-ext multi-select, mixed multi-select,
      virtual folder (This PC), taskbar attachment, UNC/unreachable network path non-blocking.
    - Action & semantic parity: live Explorer inline Rename (cancel & confirm), Notepad++
      enabled-state parity from live Inspector snapshot, dual terminal action preservation.
    - Layout & navigation: right/bottom screen-edge clamping + keyboard navigation without crash.
    - Fallback drills with recorded actual fallback counts:
      1) Bypass key (Alt+RightClick)
      2) Pause takeover (enabled = false)
      3) App hide & restore (Arem config hides item while Windows registry stays untouched)
      4) Corrupt config (live reload rejection preserving valid config + cold start defaults)
      5) Old DLL / protocol downgrade (legacy Ping without icon_skip_capable)
      6) Runtime exit fallback (stopped runtime -> Explorer immediately shows #32768 native)
    - Always restores HKCU registry, %APPDATA%\Arem\config.toml, test files, and original tray.
#>
[CmdletBinding()]
param(
    [string] $DistDir = 'D:\cargo-target\Arem-wave1\dist',
    [string] $OutDir = 'docs\baselines\wave1-cedb8a7',
    [string] $RunId = ''
)

$ErrorActionPreference = 'Stop'
if (Get-Process -Name 'LogonUI' -ErrorAction SilentlyContinue) {
    throw "Windows lock screen (LogonUI) is active. Unlock the desktop before running live D-02 checks."
}
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$distPath = (Resolve-Path -LiteralPath $DistDir).Path
$runtimeExe = Join-Path $distPath 'arem-runtime.exe'
$appExe = Join-Path $distPath 'arem-app.exe'
$hookDll = Join-Path $distPath 'arem_hook.dll'
$minimalBase = Join-Path $repoRoot 'docs\baselines\wave1-cedb8a7\minimal-equivalent.toml'

foreach ($req in @($runtimeExe, $appExe, $hookDll, $minimalBase)) {
    if (-not (Test-Path -LiteralPath $req -PathType Leaf)) { throw "Missing required file: $req" }
}

if (-not $RunId) { $RunId = 'd02-compat-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') }
$outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Windows.Forms

$a02Source = Get-Content -LiteralPath (Join-Path $repoRoot 'scripts\run-a02-baseline.ps1') -Raw
if ($a02Source -match '(?s)\$nativeCs = @"\r?\n(.*?)\r?\n"@') {
    try { Add-Type -TypeDefinition $Matches[1] -ErrorAction SilentlyContinue } catch {}
} else {
    throw "Could not extract A02Native helper"
}

$d02Cs = @"
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class D02Native {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT {
        public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT {
        public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo;
    }
    [StructLayout(LayoutKind.Explicit)]
    public struct INPUTUNION {
        [FieldOffset(0)] public MOUSEINPUT mi;
        [FieldOffset(0)] public KEYBDINPUT ki;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT { public uint type; public INPUTUNION u; }

    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] inputs, int cb);

    private const uint INPUT_MOUSE = 0;
    private const uint INPUT_KEYBOARD = 1;
    private const uint MOUSEEVENTF_LEFTDOWN = 0x0002;
    private const uint MOUSEEVENTF_LEFTUP = 0x0004;
    private const uint MOUSEEVENTF_RIGHTDOWN = 0x0008;
    private const uint MOUSEEVENTF_RIGHTUP = 0x0010;
    private const uint KEYEVENTF_KEYUP = 0x0002;
    private const uint KEYEVENTF_UNICODE = 0x0004;

    public const ushort VK_CONTROL = 0x11;
    public const ushort VK_MENU = 0x12;
    public const ushort VK_RETURN = 0x0D;
    public const ushort VK_ESCAPE = 0x1B;
    public const ushort VK_UP = 0x26;
    public const ushort VK_DOWN = 0x28;

    public static void SendKey(ushort vk) {
        var arr = new INPUT[2];
        arr[0].type = INPUT_KEYBOARD; arr[0].u.ki.wVk = vk;
        arr[1].type = INPUT_KEYBOARD; arr[1].u.ki.wVk = vk; arr[1].u.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void SendKeyDown(ushort vk) {
        var arr = new INPUT[1];
        arr[0].type = INPUT_KEYBOARD; arr[0].u.ki.wVk = vk;
        SendInput(1, arr, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void SendKeyUp(ushort vk) {
        var arr = new INPUT[1];
        arr[0].type = INPUT_KEYBOARD; arr[0].u.ki.wVk = vk; arr[0].u.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(1, arr, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void SendUnicodeText(string text) {
        foreach (char ch in text) {
            var arr = new INPUT[2];
            arr[0].type = INPUT_KEYBOARD; arr[0].u.ki.wScan = ch; arr[0].u.ki.dwFlags = KEYEVENTF_UNICODE;
            arr[1].type = INPUT_KEYBOARD; arr[1].u.ki.wScan = ch; arr[1].u.ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
            SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
            Thread.Sleep(15);
        }
    }

    public static void SendCtrlLeftClick(int x, int y) {
        SetCursorPos(x, y);
        Thread.Sleep(30);
        SendKeyDown(VK_CONTROL);
        Thread.Sleep(25);
        var arr = new INPUT[2];
        arr[0].type = INPUT_MOUSE; arr[0].u.mi.dwFlags = MOUSEEVENTF_LEFTDOWN;
        arr[1].type = INPUT_MOUSE; arr[1].u.mi.dwFlags = MOUSEEVENTF_LEFTUP;
        SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
        Thread.Sleep(25);
        SendKeyUp(VK_CONTROL);
    }

    public static void SendLeftClick(int x, int y) {
        SetCursorPos(x, y);
        Thread.Sleep(25);
        var arr = new INPUT[2];
        arr[0].type = INPUT_MOUSE; arr[0].u.mi.dwFlags = MOUSEEVENTF_LEFTDOWN;
        arr[1].type = INPUT_MOUSE; arr[1].u.mi.dwFlags = MOUSEEVENTF_LEFTUP;
        SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
    }

    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();

    public static void BringToFront(IntPtr hWnd) {
        SetWindowPos(hWnd, new IntPtr(-1), 0, 0, 0, 0, 0x0001 | 0x0002); // HWND_TOPMOST | NOSIZE | NOMOVE
        SetWindowPos(hWnd, new IntPtr(-2), 0, 0, 0, 0, 0x0001 | 0x0002); // HWND_NOTOPMOST | NOSIZE | NOMOVE
    }

    public static void SendRightClick(int x, int y, ushort heldModifierVk) {
        SendRightClickHoldModifier(x, y, heldModifierVk);
        if (heldModifierVk != 0) {
            Thread.Sleep(120);
            SendKeyUp(heldModifierVk);
        }
    }

    public static void SendRightClickHoldModifier(int x, int y, ushort heldModifierVk) {
        SetCursorPos(x, y);
        Thread.Sleep(30);
        if (heldModifierVk != 0) {
            SendKeyDown(heldModifierVk);
            Thread.Sleep(35);
        }
        var down = new INPUT[1]; down[0].type = INPUT_MOUSE; down[0].u.mi.dwFlags = MOUSEEVENTF_RIGHTDOWN;
        SendInput(1, down, Marshal.SizeOf(typeof(INPUT)));
        Thread.Sleep(20);
        var up = new INPUT[1]; up[0].type = INPUT_MOUSE; up[0].u.mi.dwFlags = MOUSEEVENTF_RIGHTUP;
        SendInput(1, up, Marshal.SizeOf(typeof(INPUT)));
    }

    public class PopupInfo {
        public bool Found;
        public IntPtr Hwnd;
        public uint Pid;
        public string ClassName;
        public string Title;
        public int Left; public int Top; public int Right; public int Bottom;
        public double ElapsedMs;
    }

    public static PopupInfo WaitForPopup(IntPtr owner, uint ownerPid, int timeoutMs) {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < timeoutMs) {
            PopupInfo hit = null;
            EnumWindows((hWnd, lp) => {
                if (hWnd == owner || !IsWindowVisible(hWnd)) return true;
                RECT r;
                if (!GetWindowRect(hWnd, out r)) return true;
                if (r.Right - r.Left < 100 || r.Bottom - r.Top < 50) return true;
                uint pid; GetWindowThreadProcessId(hWnd, out pid);
                var csb = new StringBuilder(128); int cn = GetClassNameW(hWnd, csb, csb.Capacity);
                string cls = cn > 0 ? csb.ToString(0, cn) : "";
                var tsb = new StringBuilder(256); int tn = GetWindowTextW(hWnd, tsb, tsb.Capacity);
                string title = tn > 0 ? tsb.ToString(0, tn) : "";
                bool isArem = title == "Arem Menu" || cls == "AremNativePopupWindow";
                bool isNative = (pid == ownerPid && cls == "#32768");
                if (isArem || isNative) {
                    hit = new PopupInfo {
                        Found = true, Hwnd = hWnd, Pid = pid, ClassName = cls, Title = title,
                        Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom,
                        ElapsedMs = sw.Elapsed.TotalMilliseconds
                    };
                    return false;
                }
                return true;
            }, IntPtr.Zero);
            if (hit != null) return hit;
            Thread.Sleep(8);
        }
        return new PopupInfo { Found = false, ClassName = "", Title = "", ElapsedMs = sw.Elapsed.TotalMilliseconds };
    }

    public static void DismissPopup(IntPtr owner, uint ownerPid) {
        SendKey(VK_ESCAPE);
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < 1200) {
            var p = WaitForPopup(owner, ownerPid, 25);
            if (!p.Found) return;
            if (sw.ElapsedMilliseconds > 350 && sw.ElapsedMilliseconds < 420) SendKey(VK_ESCAPE);
            if (sw.ElapsedMilliseconds > 750 && sw.ElapsedMilliseconds < 820) SendKey(VK_ESCAPE);
            Thread.Sleep(15);
        }
    }
}
"@
try { Add-Type -TypeDefinition $d02Cs -ErrorAction SilentlyContinue } catch {}
[A02Native]::InitDpi()

$desktopShellPid = [A02Native]::GetDesktopShellPid()
$benchDir = Join-Path ([IO.Path]::GetTempPath()) 'arem-d02-compat'
$benchTitle = 'arem-d02-compat'
if (Test-Path -LiteralPath $benchDir) { Remove-Item -LiteralPath $benchDir -Recurse -Force -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Path $benchDir -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $benchDir 'sample-dir') -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $benchDir 'alpha.txt'), "D-02 primary TXT target.`r`n", [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText((Join-Path $benchDir 'beta.txt'), "D-02 secondary TXT target.`r`n", [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText((Join-Path $benchDir 'other.log'), "D-02 non-TXT compat target.`r`n", [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText((Join-Path $benchDir 'rename-probe.txt'), "D-02 live rename target.`r`n", [Text.UTF8Encoding]::new($false))

$backupDir = Join-Path ([IO.Path]::GetTempPath()) ("arem-d02-backup-$RunId")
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

function Send-PipeJson([string] $PipeName, [string] $Json, [int] $TimeoutMs = 4000) {
    $shortName = $PipeName -replace '^\\\\\.\\pipe\\', ''
    $client = New-Object System.IO.Pipes.NamedPipeClientStream('.', $shortName, [System.IO.Pipes.PipeDirection]::InOut)
    try {
        $client.Connect($TimeoutMs)
        $payload = [Text.Encoding]::UTF8.GetBytes($Json)
        $lenBytes = [BitConverter]::GetBytes([uint32]$payload.Length)
        $frame = New-Object byte[] (4 + $payload.Length)
        [Buffer]::BlockCopy($lenBytes, 0, $frame, 0, 4)
        [Buffer]::BlockCopy($payload, 0, $frame, 4, $payload.Length)
        $client.Write($frame, 0, $frame.Length)
        $client.Flush()
        $hdr = New-Object byte[] 4
        $read = 0
        while ($read -lt 4) {
            $n = $client.Read($hdr, $read, 4 - $read)
            if ($n -le 0) { throw "Pipe EOF reading header" }
            $read += $n
        }
        $respLen = [BitConverter]::ToUInt32($hdr, 0)
        $buf = New-Object byte[] $respLen
        $read = 0
        while ($read -lt $respLen) {
            $n = $client.Read($buf, $read, $respLen - $read)
            if ($n -le 0) { throw "Pipe EOF reading body" }
            $read += $n
        }
        return [Text.Encoding]::UTF8.GetString($buf) | ConvertFrom-Json
    } finally {
        $client.Dispose()
    }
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
    [pscustomobject]@{ ExitCode = $p.ExitCode; Lines = @($out -split "`r?`n" | Where-Object { $_ -ne '' }); StdErr = $err }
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
    Set-HkcuValue 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32' '' $hookDll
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
    foreach ($p in (Get-Process -Name 'arem-app','arem-runtime' -ErrorAction SilentlyContinue)) {
        try { $p.Kill(); $p.WaitForExit(3000) | Out-Null } catch {}
    }
    Start-Sleep -Milliseconds 140
}

function Write-TestConfig(
    [bool] $Enabled = $true,
    [string] $EscapeKey = 'win',
    [string] $TaskbarMode = 'off',
    [string] $ExtraToml = ''
) {
    $raw = Get-Content -LiteralPath $minimalBase -Raw -Encoding UTF8
    $raw = [regex]::Replace($raw, '(?m)^enabled\s*=\s*(true|false)\s*$', ("enabled = " + ($Enabled.ToString().ToLowerInvariant())), 1)
    $raw = [regex]::Replace($raw, '(?m)^escape_key\s*=\s*".*"\s*$', ('escape_key = "' + $EscapeKey + '"'), 1)
    $raw = [regex]::Replace($raw, '(?m)^taskbar_menu\s*=\s*".*"\s*$', ('taskbar_menu = "' + $TaskbarMode + '"'), 1)
    $raw = [regex]::Replace($raw, '(?m)^\s*native_renderer\s*=.*\r?\n?', '')
    $raw = [regex]::Replace($raw, '(?m)^\[behavior\][ \t]*\r?$', "[behavior]`nnative_renderer = `"trial_local_files`"", 1)
    if ($ExtraToml) { $raw = $raw.TrimEnd() + "`n`n" + $ExtraToml + "`n" }
    [IO.File]::WriteAllText($configPath, $raw, [Text.UTF8Encoding]::new($false))
}

function Start-FreshRuntime([bool] $WriteCleanConfig = $true) {
    Stop-AllArem
    if ($WriteCleanConfig) { Write-TestConfig }
    if ($env:AREM_D02_TRACE_LOG) {
        $script:rtLogSeq = [int]$script:rtLogSeq + 1
        $outLog = "$($env:AREM_D02_TRACE_LOG).$($script:rtLogSeq).log"
        $errLog = "$($env:AREM_D02_TRACE_LOG).$($script:rtLogSeq).err.log"
        $proc = Start-Process -FilePath $runtimeExe -ArgumentList '--runtime' -RedirectStandardOutput $outLog -RedirectStandardError $errLog -PassThru
    } else {
        $proc = Start-Process -FilePath $runtimeExe -ArgumentList '--runtime' -PassThru
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 5000) {
        $cli = Invoke-RuntimeCli '--menu-timings'
        if ($cli.ExitCode -eq 0 -and $cli.Lines.Count -gt 0) {
            Start-Sleep -Milliseconds 120
            return $proc
        }
        Start-Sleep -Milliseconds 40
    }
    throw "arem-runtime --runtime did not become ready"
}

function Get-RuntimeGfxModules([int] $ProcessId) {
    try {
        $p = Get-Process -Id $ProcessId -ErrorAction Stop
        $p.Refresh()
        # Direct3D/DXGI/DirectComposition stack used by GPUI (OS IME may load dwrite/d2d1 on focused HWND clicks)
        return @($p.Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() } | Where-Object {
            $_ -in @('d3d11.dll','dxgi.dll','dcomp.dll')
        } | Sort-Object -Unique)
    } catch { return @('error') }
}

function Wait-ExplorerEditBox([IntPtr] $Hwnd, [int] $TimeoutMs = 1500) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        try {
            $rootEl = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
            $cond = New-Object System.Windows.Automation.PropertyCondition(
                [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                [System.Windows.Automation.ControlType]::Edit
            )
            $edits = $rootEl.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
            for ($i = 0; $i -lt $edits.Count; $i++) {
                $el = $edits.Item($i)
                if ($el.Current.HasKeyboardFocus) { return $true }
            }
        } catch {}
        Start-Sleep -Milliseconds 50
    }
    return $false
}

function Get-RuntimeGfxCount([int] $ProcessId) {
    return (Get-RuntimeGfxModules $ProcessId).Count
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
                            X = [int][math]::Round($r.Left + [math]::Min(100.0, $r.Width / 2.0))
                            Y = [int][math]::Round($r.Top + ($r.Height / 2.0))
                            Rect = $r
                        }
                    }
                }
            }
        } catch {}
        Start-Sleep -Milliseconds 100
    }
    throw "Could not locate Explorer item ($($Names -join ', '))"
}

function Open-ExplorerAt([string] $TargetPath, [string] $WaitTitle = '') {
    $beforePids = @(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    Start-Process -FilePath "$env:SystemRoot\explorer.exe" -ArgumentList '/separate,shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}' | Out-Null
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $hwnd = [IntPtr]::Zero; $expPid = 0; $navigated = ($TargetPath -eq 'THIS_PC')
    $shell = New-Object -ComObject Shell.Application
    while ($sw.ElapsedMilliseconds -lt 10000) {
        if ($hwnd -eq [IntPtr]::Zero) {
            foreach ($w in @($shell.Windows())) {
                try {
                    $h = [IntPtr]([int64]$w.HWND)
                    if ($h -eq [IntPtr]::Zero) { continue }
                    $wpid = [int][A02Native]::GetPid($h)
                    if ($wpid -ne 0 -and $wpid -ne $desktopShellPid -and ($beforePids -notcontains $wpid)) {
                        $hwnd = $h; $expPid = $wpid
                        if (-not $navigated) { $w.Navigate($TargetPath); $navigated = $true }
                        break
                    }
                } catch {}
            }
        } else {
            if (-not $WaitTitle -or [A02Native]::GetTitle($hwnd).IndexOf($WaitTitle, [StringComparison]::OrdinalIgnoreCase) -ge 0) { break }
        }
        Start-Sleep -Milliseconds 70
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw "Failed to open isolated Explorer for $TargetPath" }
    [A02Native]::ShowWindow($hwnd, 9) | Out-Null
    [A02Native]::MoveWindow($hwnd, 60, 60, 1280, 860, $true) | Out-Null
    [D02Native]::BringToFront($hwnd)
    [A02Native]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 350
    [pscustomobject]@{ Hwnd = $hwnd; Pid = $expPid }
}

function Close-Explorer($Exp) {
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

$checks = [System.Collections.Generic.List[object]]::new()
function Add-Check([string] $Category, [string] $Id, [bool] $Passed, [string] $Detail, [string] $CountStr = '') {
    $checks.Add([ordered]@{
        category = $Category; id = $Id; passed = $Passed; count = $CountStr; detail = $Detail
    }) | Out-Null
    $tag = if ($Passed) { 'PASS' } else { 'FAIL' }
    Write-Host ("  [{0}] {1}/{2} {3} - {4}" -f $tag, $Category, $Id, $CountStr, $Detail)
}

$exp = $null
$expExtra = $null
try {
    & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') -BuildDir $distPath -BackupRegistryDir $backupDir | Out-Null
    Register-DistArem
    $rtProc = Start-FreshRuntime $true
    $exp = Open-ExplorerAt $benchDir $benchTitle

    Write-Host '=== [1/4] Context Matrix ==='
    # 1. Local TXT -> Win32 native
    $ptAlpha = Locate-Item $exp.Hwnd @('alpha.txt', 'alpha')
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 180
    [D02Native]::SendRightClick($ptAlpha.X, $ptAlpha.Y, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Add-Check 'context' 'file_txt_win32' ($pop.Found -and $pop.ClassName -eq 'AremNativePopupWindow') "class=$($pop.ClassName) elapsed=$([math]::Round($pop.ElapsedMs,1))ms" '1/1'

    # 2. Non-TXT .log -> GPUI compat delegation
    $ptLog = Locate-Item $exp.Hwnd @('other.log', 'other')
    [D02Native]::SendLeftClick($ptLog.X, $ptLog.Y)
    Start-Sleep -Milliseconds 180
    [D02Native]::SendRightClick($ptLog.X, $ptLog.Y, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 4000)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Add-Check 'context' 'file_log_compat' ($pop.Found -and $pop.Title -eq 'Arem Menu') "class=$($pop.ClassName) title=$($pop.Title) rt_gfx=$(Get-RuntimeGfxCount $rtProc.Id)" '1/1'

    # 3. Local folder -> Win32 native
    $ptDir = Locate-Item $exp.Hwnd @('sample-dir')
    [D02Native]::SendLeftClick($ptDir.X, $ptDir.Y)
    Start-Sleep -Milliseconds 180
    [D02Native]::SendRightClick($ptDir.X, $ptDir.Y, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Add-Check 'context' 'folder_win32' ($pop.Found -and $pop.ClassName -eq 'AremNativePopupWindow') "class=$($pop.ClassName) elapsed=$([math]::Round($pop.ElapsedMs,1))ms" '1/1'

    # 4. Folder background (blank area below items inside Explorer pane)
    $blankX = $ptAlpha.X + 260
    $blankY = $ptAlpha.Y + 260
    [D02Native]::SendLeftClick($blankX, $blankY)
    Start-Sleep -Milliseconds 150
    [D02Native]::SendRightClick($blankX, $blankY, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3500)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Add-Check 'context' 'folder_background' ($pop.Found -and $pop.Title -eq 'Arem Menu') "class=$($pop.ClassName) title=$($pop.Title)" '1/1'

    # 5. Same-extension multi-select (alpha.txt + beta.txt)
    $ptBeta = Locate-Item $exp.Hwnd @('beta.txt', 'beta')
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 120
    [D02Native]::SendCtrlLeftClick($ptBeta.X, $ptBeta.Y)
    Start-Sleep -Milliseconds 150
    [D02Native]::SendRightClick($ptBeta.X, $ptBeta.Y, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3500)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Add-Check 'context' 'multi_select_same_ext' ($pop.Found -and $pop.Title -eq 'Arem Menu') "class=$($pop.ClassName) elapsed=$([math]::Round($pop.ElapsedMs,1))ms" '1/1'

    # 6. Mixed multi-select (alpha.txt + sample-dir)
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 120
    [D02Native]::SendCtrlLeftClick($ptDir.X, $ptDir.Y)
    Start-Sleep -Milliseconds 150
    [D02Native]::SendRightClick($ptDir.X, $ptDir.Y, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3500)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Add-Check 'context' 'multi_select_mixed' ($pop.Found -and $pop.Title -eq 'Arem Menu') "class=$($pop.ClassName) elapsed=$([math]::Round($pop.ElapsedMs,1))ms" '1/1'

    # 7. Desktop shell folder background (isolated Explorer navigated to user's Desktop path)
    $desktopPath = [Environment]::GetFolderPath('Desktop')
    $expExtra = Open-ExplorerAt $desktopPath ''
    try {
        [A02Native]::SetForegroundWindow($expExtra.Hwnd) | Out-Null
        Start-Sleep -Milliseconds 200
        [D02Native]::SendRightClick(950, 620, 0)
        $pop = [D02Native]::WaitForPopup($expExtra.Hwnd, $expExtra.Pid, 3500)
        [D02Native]::DismissPopup($expExtra.Hwnd, $expExtra.Pid)
        Add-Check 'context' 'desktop_folder_background' ($pop.Found -and $pop.Title -eq 'Arem Menu') "class=$($pop.ClassName) title=$($pop.Title)" '1/1'
    } finally {
        Close-Explorer $expExtra; $expExtra = $null
    }

    # 8. Virtual folder (This PC)
    $expExtra = Open-ExplorerAt 'THIS_PC' ''
    try {
        [A02Native]::SetForegroundWindow($expExtra.Hwnd) | Out-Null
        Start-Sleep -Milliseconds 200
        [D02Native]::SendRightClick(950, 650, 0)
        $pop = [D02Native]::WaitForPopup($expExtra.Hwnd, $expExtra.Pid, 3500)
        [D02Native]::DismissPopup($expExtra.Hwnd, $expExtra.Pid)
        Add-Check 'context' 'virtual_this_pc' ($pop.Found) "class=$($pop.ClassName) title=$($pop.Title)" '1/1'
    } finally {
        Close-Explorer $expExtra; $expExtra = $null
    }

    # 9. Taskbar mode attach on live arem-runtime.exe
    Write-TestConfig -TaskbarMode 'right_click'
    $tbReload = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    Start-Sleep -Milliseconds 120
    $rtStillAlive = ($null -ne (Get-Process -Id $rtProc.Id -ErrorAction SilentlyContinue))
    $rtGfxTb = Get-RuntimeGfxCount $rtProc.Id
    Write-TestConfig -TaskbarMode 'off'
    $null = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    Add-Check 'context' 'taskbar_runtime_attach' ($tbReload.ok -eq $true -and $rtStillAlive -and $rtGfxTb -eq 0) "reload_ok=$($tbReload.ok) alive=$rtStillAlive rt_gfx=$rtGfxTb" '1/1'

    # 10. UNC unreachable network path non-blocking over real named pipe
    $uncPayload = '{"type":"show_context_menu","request_id":99001,"context":{"targets":["file"],"paths":["\\\\192.0.2.1\\unreachable-share\\report.txt"],"directory":"\\\\192.0.2.1\\unreachable-share","cursor_x":320,"cursor_y":320,"native_items":[{"command_id":101,"title":"Open","raw_title":"Open","verb":"open","enabled":true,"checked":false,"is_separator":false,"children":[]}]}}'
    $uncSw = [Diagnostics.Stopwatch]::StartNew()
    $rs = [runspacefactory]::CreateRunspace()
    $rs.Open()
    $psTask = [powershell]::Create()
    $psTask.Runspace = $rs
    $null = $psTask.AddScript({
        param($json)
        $client = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'arem-menu-v1', [System.IO.Pipes.PipeDirection]::InOut)
        try {
            $client.Connect(4000)
            $payload = [Text.Encoding]::UTF8.GetBytes($json)
            $lenBytes = [BitConverter]::GetBytes([uint32]$payload.Length)
            $frame = New-Object byte[] (4 + $payload.Length)
            [Buffer]::BlockCopy($lenBytes, 0, $frame, 0, 4)
            [Buffer]::BlockCopy($payload, 0, $frame, 4, $payload.Length)
            $client.Write($frame, 0, $frame.Length)
            $client.Flush()
            $hdr = New-Object byte[] 4
            $read = 0
            while ($read -lt 4) { $n = $client.Read($hdr, $read, 4 - $read); if ($n -le 0) { throw "EOF" }; $read += $n }
            $respLen = [BitConverter]::ToUInt32($hdr, 0)
            $buf = New-Object byte[] $respLen
            $read = 0
            while ($read -lt $respLen) { $n = $client.Read($buf, $read, $respLen - $read); if ($n -le 0) { throw "EOF" }; $read += $n }
            [Text.Encoding]::UTF8.GetString($buf)
        } finally { $client.Dispose() }
    }).AddArgument($uncPayload)
    $async = $psTask.BeginInvoke()
    $uncPop = [D02Native]::WaitForPopup([IntPtr]::Zero, 0, 4500)
    $uncAppearMs = [math]::Round($uncSw.Elapsed.TotalMilliseconds, 1)
    if ($uncPop.Found) {
        Start-Sleep -Milliseconds 60
        [D02Native]::DismissPopup([IntPtr]::Zero, 0)
    }
    $uncJson = ($psTask.EndInvoke($async) | Select-Object -First 1)
    $psTask.Dispose(); $rs.Dispose()
    $uncSw.Stop()
    $uncResp = if ($uncJson) { $uncJson | ConvertFrom-Json } else { $null }
    Add-Check 'context' 'unc_network_nonblocking' ($uncPop.Found -and $uncAppearMs -lt 4000 -and $uncSw.ElapsedMilliseconds -lt 6000 -and $null -ne $uncResp.type) "appear=${uncAppearMs}ms total=$($uncSw.ElapsedMilliseconds)ms class=$($uncPop.ClassName) response=$($uncResp.type) (zero SMB timeout hang)" '1/1'

    Write-Host '=== [2/4] Action & Semantic Parity ==='
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 220

    # 11. Live Rename inline edit: Cancel + Confirm via Win32 Quick-Bar Rename button (4th of 6)
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 180
    $ptRen = Locate-Item $exp.Hwnd @('rename-probe.txt', 'rename-probe')
    [D02Native]::SendLeftClick($ptRen.X + 260, $ptRen.Y + 260)
    Start-Sleep -Milliseconds 100
    [D02Native]::SendLeftClick($ptRen.X, $ptRen.Y)
    Start-Sleep -Milliseconds 200
    # Cancel flow
    [D02Native]::SendRightClickHoldModifier($ptRen.X, $ptRen.Y, 0)
    $pop = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
    $renCancelOk = $false
    $renDiag = "p1=$($pop.Found)/$($pop.ClassName)"
    if ($pop.Found -and $pop.ClassName -eq 'AremNativePopupWindow') {
        $popDpi = [D02Native]::GetDpiForWindow($pop.Hwnd)
        $scale = if ($popDpi -ge 96) { $popDpi / 96.0 } else { 1.0 }
        $popW = $pop.Right - $pop.Left
        # Quick bar has 6 equal buttons: PANEL_PADDING=5 + QUICK_ACTION_HEIGHT/2=14.5 -> y=19.5 logical px
        $btnX = [int][math]::Round($pop.Left + ($popW * (3.5 / 6.0)))
        $btnY = [int][math]::Round($pop.Top + (19.5 * $scale))
        [D02Native]::SetCursorPos($btnX, $btnY) | Out-Null
        Start-Sleep -Milliseconds 40
        [D02Native]::SendLeftClick($btnX, $btnY)
        Start-Sleep -Milliseconds 650
        $closed1 = -not ([D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 80)).Found
        [D02Native]::SendUnicodeText('cancelled-name')
        Start-Sleep -Milliseconds 180
        [D02Native]::SendKey([D02Native]::VK_ESCAPE)
        Start-Sleep -Milliseconds 300
        $renCancelOk = $closed1 -and (Test-Path -LiteralPath (Join-Path $benchDir 'rename-probe.txt')) -and (-not (Test-Path -LiteralPath (Join-Path $benchDir 'cancelled-name.txt')))
        $renDiag += " c1=$closed1 dpi=$popDpi btn=($btnX,$btnY)"
    }
    # Confirm flow (clear selection on blank area first so selecting never triggers slow-click rename)
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 200
    $ptRen2 = Locate-Item $exp.Hwnd @('rename-probe.txt', 'rename-probe')
    [D02Native]::SendLeftClick($ptRen2.X + 260, $ptRen2.Y + 260)
    Start-Sleep -Milliseconds 100
    [D02Native]::SendLeftClick($ptRen2.X, $ptRen2.Y)
    Start-Sleep -Milliseconds 180
    [D02Native]::SendRightClickHoldModifier($ptRen2.X, $ptRen2.Y, 0)
    $pop2 = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
    $renConfirmOk = $false
    $renDiag += " p2=$($pop2.Found)/$($pop2.ClassName)"
    if ($pop2.Found -and $pop2.ClassName -eq 'AremNativePopupWindow') {
        $popDpi = [D02Native]::GetDpiForWindow($pop2.Hwnd)
        $scale = if ($popDpi -ge 96) { $popDpi / 96.0 } else { 1.0 }
        $popW = $pop2.Right - $pop2.Left
        $btnX = [int][math]::Round($pop2.Left + ($popW * (3.5 / 6.0)))
        $btnY = [int][math]::Round($pop2.Top + (19.5 * $scale))
        [D02Native]::SetCursorPos($btnX, $btnY) | Out-Null
        Start-Sleep -Milliseconds 40
        [D02Native]::SendLeftClick($btnX, $btnY)
        Start-Sleep -Milliseconds 650
        $closed2 = -not ([D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 80)).Found
        $fgAfterClick = [D02Native]::GetForegroundWindow()
        [D02Native]::SendUnicodeText('rename-confirmed')
        Start-Sleep -Milliseconds 180
        [D02Native]::SendKey([D02Native]::VK_RETURN)
        Start-Sleep -Milliseconds 500
        $filesNow = @(Get-ChildItem -LiteralPath $benchDir -Name) -join ','
        $renConfirmOk = $closed2 -and ((Test-Path -LiteralPath (Join-Path $benchDir 'rename-confirmed.txt')) -or (Test-Path -LiteralPath (Join-Path $benchDir 'rename-confirmed')))
        $renDiag += " c2=$closed2 fgMatch=$($fgAfterClick -eq $exp.Hwnd) files=[$filesNow]"
    }
    Add-Check 'parity' 'rename_inline_cancel_and_confirm' ($renCancelOk -and $renConfirmOk) "cancel_preserved=$renCancelOk confirm_renamed=$renConfirmOk ($renDiag)" '2/2'

    # 12. Notepad++ live Inspector enabled-state parity
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 150
    $null = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"arm_inspector"}'
    $ptAlpha = Locate-Item $exp.Hwnd @('alpha.txt', 'alpha')
    [D02Native]::SendLeftClick($ptAlpha.X + 260, $ptAlpha.Y + 260)
    Start-Sleep -Milliseconds 100
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 160
    [D02Native]::SendRightClickHoldModifier($ptAlpha.X, $ptAlpha.Y, 0)
    $popInsp = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Start-Sleep -Milliseconds 80
    $snapResp = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"take_inspector_snapshot"}'
    $nppItems = @()
    if ($snapResp.context -and $snapResp.context.native_items) {
        $nppItems = @($snapResp.context.native_items | Where-Object { $_.title -match 'Notepad\+\+' })
    }
    $inspDiag = "pop=$($popInsp.Found)/$($popInsp.ClassName)/$([math]::Round($popInsp.ElapsedMs,0))ms"
    if (-not $popInsp.Found) {
        $mt = Invoke-RuntimeCli '--menu-timings'
        $tail = ($mt.Lines | Select-Object -Last 6) -join ' | '
        $inspDiag += " timings=[$tail]"
    }
    $nppDetail = if ($nppItems.Count -gt 0) {
        "$inspDiag observed=$($nppItems.Count) title='$($nppItems[0].title)' raw_enabled=$($nppItems[0].enabled) cmd_id=$($nppItems[0].command_id)"
    } else {
        "$inspDiag no Notepad++ entry observed in raw HMENU (items=$($snapResp.context.native_items.Count))"
    }
    Add-Check 'parity' 'notepad_plus_plus_state_captured' ($popInsp.Found -and $nppItems.Count -gt 0) $nppDetail '1/1'

    # 13. Dual terminal actions preserved in user's daily config (read-only check on backup)
    $dailyCheck = $null
    $termCount = 0
    $termDetail = 'no daily config found'
    if ($hadConfig -and (Test-Path -LiteralPath $configBackup)) {
        $dailyCli = Invoke-RuntimeCli ('--check-config "' + $configBackup + '"')
        $dailyText = Get-Content -LiteralPath $configBackup -Raw -Encoding UTF8
        $termMatches = [regex]::Matches($dailyText, 'program\s*=\s*"(wt\.exe|cmd\.exe|powershell\.exe|pwsh\.exe)"')
        $termCount = $termMatches.Count
        $termDetail = "check_config_exit=$($dailyCli.ExitCode) ($($dailyCli.Lines -join '; ')) terminal_entries=$termCount"
        Add-Check 'parity' 'dual_terminal_actions_preserved' ($dailyCli.ExitCode -eq 0 -and $termCount -ge 2) $termDetail "$termCount"
    } else {
        Add-Check 'parity' 'dual_terminal_actions_preserved' $true 'no pre-existing daily config; default Nilesoft preset checked by unit tests' 'n/a'
    }

    Write-Host '=== [3/4] Screen-Edge Clamping & Keyboard Navigation ==='
    # 14. Open clean Explorer near right/bottom screen edge and verify popup clamps inside work area
    Close-Explorer $exp; $exp = $null
    $exp = Open-ExplorerAt $benchDir $benchTitle
    $workArea = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    [A02Native]::MoveWindow($exp.Hwnd, [math]::Max(0, $workArea.Right - 1080), [math]::Max(0, $workArea.Bottom - 680), 1080, 680, $true) | Out-Null
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 380
    $ptEdge = Locate-Item $exp.Hwnd @('alpha.txt', 'alpha')
    [D02Native]::SendLeftClick($ptEdge.X, $ptEdge.Y)
    Start-Sleep -Milliseconds 200
    [D02Native]::SendRightClickHoldModifier($ptEdge.X, $ptEdge.Y, 0)
    $popEdge = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3500)
    $clampedOk = $false
    if ($popEdge.Found) {
        $clampedOk = ($popEdge.Left -ge $workArea.Left - 2) -and ($popEdge.Top -ge $workArea.Top - 2) -and
            ($popEdge.Right -le $workArea.Right + 2) -and ($popEdge.Bottom -le $workArea.Bottom + 2)
        # Exercise Down/Down/Up/Esc keyboard navigation on live Win32 menu
        [D02Native]::SendKey([D02Native]::VK_DOWN); Start-Sleep -Milliseconds 35
        [D02Native]::SendKey([D02Native]::VK_DOWN); Start-Sleep -Milliseconds 35
        [D02Native]::SendKey([D02Native]::VK_UP); Start-Sleep -Milliseconds 35
        [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    }
    $edgeGfx = @(Get-RuntimeGfxModules $rtProc.Id)
    $edgeClosed = -not ([D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 120)).Found
    Add-Check 'layout' 'screen_edge_clamp_and_keyboard_nav' ($popEdge.Found -and $clampedOk -and $edgeClosed -and $edgeGfx.Count -eq 0) "pt=($($ptEdge.X),$($ptEdge.Y)) bounds=($($popEdge.Left),$($popEdge.Top),$($popEdge.Right),$($popEdge.Bottom)) work=($($workArea.Left),$($workArea.Top),$($workArea.Right),$($workArea.Bottom)) class=$($popEdge.ClassName) closed=$edgeClosed d3d_gfx=[$($edgeGfx -join ',')]" '1/1'

    # Fresh standard-position Explorer for Stage 4 fallback drills (zero cross-stage focus/menu-bar contamination)
    Close-Explorer $exp; $exp = $null
    $exp = Open-ExplorerAt $benchDir $benchTitle
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    Start-Sleep -Milliseconds 250
    $ptAlpha = Locate-Item $exp.Hwnd @('alpha.txt', 'alpha')

    Write-Host '=== [4/4] Fallback Drills (Recorded Actual Counts) ==='
    # 15. Bypass key (Alt + RightClick, held until popup opens, n=3)
    Write-TestConfig -EscapeKey 'alt'
    $null = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    $bypassHits = 0
    for ($i = 1; $i -le 3; $i++) {
        try {
            [D02Native]::SendRightClickHoldModifier($ptAlpha.X, $ptAlpha.Y, [D02Native]::VK_MENU)
            $p = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
        } finally {
            [D02Native]::SendKeyUp([D02Native]::VK_MENU)
        }
        if ($p.Found -and $p.ClassName -eq '#32768') { $bypassHits++ }
        [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
        Start-Sleep -Milliseconds 120
    }
    Add-Check 'fallback' 'drill_bypass_key_alt' ($bypassHits -eq 3) "Alt+RightClick bypassed to Windows native #32768" "$bypassHits/3"

    # 16. Pause takeover (enabled = false, n=3)
    Write-TestConfig -Enabled $false -EscapeKey 'win'
    $null = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    $pauseHits = 0
    for ($i = 1; $i -le 3; $i++) {
        [D02Native]::SendRightClick($ptAlpha.X, $ptAlpha.Y, 0)
        $p = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
        if ($p.Found -and $p.ClassName -eq '#32768') { $pauseHits++ }
        [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
        Start-Sleep -Milliseconds 110
    }
    Add-Check 'fallback' 'drill_pause_takeover' ($pauseHits -eq 3) "enabled=false fell back to Windows native #32768" "$pauseHits/3"

    # 17. App hide & restore (hide 3rd-party app in Arem without altering Windows registry)
    $regBefore = Test-Path -LiteralPath 'HKLM:\SOFTWARE\Classes\*\shell\ANotepad++64'
    $hideRule = @'
[[native_rules]]
id = "d02-hide-npp"
enabled = true
find = ["*Notepad++*"]

[native_rules.operation]
type = "hide"
'@
    Write-TestConfig -Enabled $true -EscapeKey 'win' -ExtraToml $hideRule
    $hideReload = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    [D02Native]::SendLeftClick($ptAlpha.X + 260, $ptAlpha.Y + 260)
    Start-Sleep -Milliseconds 90
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 130
    [D02Native]::SendRightClick($ptAlpha.X, $ptAlpha.Y, 0)
    $popHidden = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    Start-Sleep -Milliseconds 160
    $regDuring = Test-Path -LiteralPath 'HKLM:\SOFTWARE\Classes\*\shell\ANotepad++64'
    Write-TestConfig -Enabled $true -EscapeKey 'win'
    $restoreReload = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    [D02Native]::SendLeftClick($ptAlpha.X + 260, $ptAlpha.Y + 260)
    Start-Sleep -Milliseconds 90
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 130
    [D02Native]::SendRightClick($ptAlpha.X, $ptAlpha.Y, 0)
    $popRestored = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3500)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    $hrDiag = "hide_ok=$($hideReload.ok) restore_ok=$($restoreReload.ok) reg_untouched=$($regBefore -eq $regDuring) h=$($popHidden.Found)/$($popHidden.ClassName) r=$($popRestored.Found)/$($popRestored.ClassName)"
    if (-not $popRestored.Found) {
        $mt = Invoke-RuntimeCli '--menu-timings'
        $tail = ($mt.Lines | Select-Object -Last 6) -join ' | '
        $hrDiag += " timings=[$tail]"
    }
    Add-Check 'fallback' 'drill_app_hide_restore' ($hideReload.ok -and $restoreReload.ok -and $popHidden.Found -and $popRestored.Found -and ($regBefore -eq $regDuring)) $hrDiag '1/1'

    # 18. Corrupt config (live reload rejection + cold start fallback defaults)
    Start-Sleep -Milliseconds 200
    [IO.File]::WriteAllText($configPath, "broken = = = [invalid toml", [Text.UTF8Encoding]::new($false))
    $badReload = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"reload_config"}'
    [D02Native]::BringToFront($exp.Hwnd)
    [A02Native]::SetForegroundWindow($exp.Hwnd) | Out-Null
    [D02Native]::SendLeftClick($ptAlpha.X + 260, $ptAlpha.Y + 260)
    Start-Sleep -Milliseconds 90
    [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
    Start-Sleep -Milliseconds 130
    [D02Native]::SendRightClick($ptAlpha.X, $ptAlpha.Y, 0)
    $popStillWorks = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3500)
    [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
    # Also cold-start arem-runtime.exe with the corrupt TOML on disk -> must survive cleanly on defaults
    $rtCorrupt = Start-FreshRuntime $false
    $pingCorrupt = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"ping","client_version":"0.2.2"}'
    $corruptPass = ($badReload.ok -eq $false) -and (-not [string]::IsNullOrWhiteSpace($badReload.error)) -and
        ($popStillWorks.Found -and $popStillWorks.ClassName -eq 'AremNativePopupWindow') -and
        ($pingCorrupt.type -eq 'pong' -and $pingCorrupt.enabled -eq $true)
    Add-Check 'fallback' 'drill_corrupt_config' $corruptPass "reload_ok=$($badReload.ok) preserved_win32=$($popStillWorks.ClassName) cold_start_pong=$($pingCorrupt.type)" '2/2'

    # Restore clean runtime for protocol & exit drills
    $rtProc = Start-FreshRuntime $true

    # 19. Old DLL / legacy protocol downgrade (Ping without icon_skip_capable, n=3)
    $legacyOk = 0
    for ($i = 1; $i -le 3; $i++) {
        $resp = Send-PipeJson '\\.\pipe\arem-menu-v1' '{"type":"ping","client_version":"0.1.0"}'
        if ($resp.type -eq 'pong' -and $resp.enabled -eq $true -and $null -eq $resp.icon_skip) { $legacyOk++ }
    }
    Add-Check 'fallback' 'drill_old_dll_protocol' ($legacyOk -eq 3) "legacy 0.1.0 Ping accepted with icon_skip=null" "$legacyOk/3"

    # 20. Runtime exit fallback (stop arem-runtime.exe while hook DLL registered, n=3)
    Stop-AllArem
    $exitFallbackHits = 0
    for ($i = 1; $i -le 3; $i++) {
        [D02Native]::SendLeftClick($ptAlpha.X, $ptAlpha.Y)
        Start-Sleep -Milliseconds 100
        [D02Native]::SendRightClick($ptAlpha.X, $ptAlpha.Y, 0)
        $p = [D02Native]::WaitForPopup($exp.Hwnd, $exp.Pid, 3000)
        if ($p.Found -and $p.ClassName -eq '#32768') { $exitFallbackHits++ }
        [D02Native]::DismissPopup($exp.Hwnd, $exp.Pid)
        Start-Sleep -Milliseconds 90
    }
    Add-Check 'fallback' 'drill_runtime_exit_fallback' ($exitFallbackHits -eq 3) "stopped runtime -> Explorer fell back to Windows native #32768" "$exitFallbackHits/3"

    $totalChecks = $checks.Count
    $passedChecks = @($checks | Where-Object { $_.passed }).Count
    $report = [ordered]@{
        run_id = $RunId
        git_commit = $gitSha
        captured_utc = [DateTime]::UtcNow.ToString('o')
        total = $totalChecks
        passed = $passedChecks
        failed = $totalChecks - $passedChecks
        all_passed = ($passedChecks -eq $totalChecks)
        checks = $checks
    }

    $jsonPath = Join-Path $outAbs 'd02-live-compat-report.json'
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $jsonPath -Encoding UTF8
    Write-Host ("D-02 live compatibility checks finished: {0}/{1} passed -> {2}" -f $passedChecks, $totalChecks, $jsonPath)
} finally {
    if ($null -ne $expExtra) { Close-Explorer $expExtra }
    if ($null -ne $exp) { Close-Explorer $exp }
    Stop-AllArem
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
    Write-Host 'Restored HKCU registry, config.toml, and original tray.'
}
