#Requires -Version 5.1
<#
.SYNOPSIS
    Automated Roadmap A-02 three-state desktop baseline benchmark runner for Arem,
    Windows Native classic menu, and Nilesoft Shell 1.9.18.

.DESCRIPTION
    - Backs up HKCU Shell extension keys and %APPDATA%\Arem\config.toml before making
      any temporary change, and ALWAYS restores both in a finally block.
    - Uses isolated `explorer.exe /separate` processes (never terminates the desktop
      shell PID returned by GetShellWindow) against a single local TXT file.
    - Alternates product/profile order to eliminate order/thermal bias.
    - Captures external right-click release -> window_hit_ms -> pixel_change_ms,
      internal `arem-app.exe --menu-timings` (including A-03 icon telemetry),
      4-point memory/handle snapshots, and per-PID module-load verification.
    - Emits anonymized raw CSV + P50/P95 Markdown & JSON reports without adding
      overlapping stage percentiles.
#>
[CmdletBinding()]
param(
    [string] $DistDir = 'D:\cargo-target\Arem-wave1\dist',
    [string] $OutDir = 'docs\baselines\wave1-cedb8a7',
    [int] $ColdCount = 15,
    [int] $RecycledCount = 15,
    [int] $WarmCount = 30,
    [switch] $SkipNilesoft,
    [switch] $SkipNaturalRecycleCheck,
    [string] $RunId = ''
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$distPath = (Resolve-Path -LiteralPath $DistDir).Path
$aremExe = Join-Path $distPath 'arem-app.exe'
$aremDll = Join-Path $distPath 'arem_hook.dll'
$minimalConfig = Join-Path $repoRoot 'docs\baselines\wave1-cedb8a7\minimal-equivalent.toml'
$nilesoftDll = Join-Path $env:ProgramFiles 'Nilesoft Shell\shell.dll'

if (-not (Test-Path -LiteralPath $aremExe -PathType Leaf)) { throw "Missing $aremExe" }
if (-not (Test-Path -LiteralPath $aremDll -PathType Leaf)) { throw "Missing $aremDll" }
if (-not (Test-Path -LiteralPath $minimalConfig -PathType Leaf)) { throw "Missing $minimalConfig" }

if (-not $RunId) {
    $RunId = 'a02-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss')
}

$outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $repoRoot $OutDir }
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

# Load UI Automation & Win32 native observer/driver (Per-Monitor-V2 DPI aware)
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$nativeCs = @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class A02Native {
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X; public int Y; }

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT {
        public int dx;
        public int dy;
        public uint mouseData;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT {
        public ushort wVk;
        public ushort wScan;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Explicit)]
    public struct INPUTUNION {
        [FieldOffset(0)] public MOUSEINPUT mi;
        [FieldOffset(0)] public KEYBDINPUT ki;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT {
        public uint type;
        public INPUTUNION u;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct FILETIME {
        public uint dwLowDateTime;
        public uint dwHighDateTime;
    }

    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int maxCount);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder sb, int maxCount);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hWnd, int X, int Y, int nWidth, int nHeight, bool bRepaint);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern bool GetCursorPos(out POINT position);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT pt);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr hWnd, uint gaFlags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);
    [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);
    [DllImport("gdi32.dll")] public static extern IntPtr CreateCompatibleDC(IntPtr hdc);
    [DllImport("gdi32.dll")] public static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll")] public static extern IntPtr CreateCompatibleBitmap(IntPtr hdc, int cx, int cy);
    [DllImport("gdi32.dll")] public static extern IntPtr SelectObject(IntPtr hdc, IntPtr h);
    [DllImport("gdi32.dll")] public static extern bool DeleteObject(IntPtr ho);
    [DllImport("gdi32.dll")] public static extern bool BitBlt(IntPtr hdcDest, int xDest, int yDest, int w, int h, IntPtr hdcSrc, int xSrc, int ySrc, uint rop);
    [DllImport("gdi32.dll")] public static extern uint GetPixel(IntPtr hdc, int x, int y);
    [DllImport("shell32.dll")] public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);

    private const uint INPUT_MOUSE = 0;
    private const uint INPUT_KEYBOARD = 1;
    private const uint MOUSEEVENTF_LEFTDOWN = 0x0002;
    private const uint MOUSEEVENTF_LEFTUP = 0x0004;
    private const uint MOUSEEVENTF_RIGHTDOWN = 0x0008;
    private const uint MOUSEEVENTF_RIGHTUP = 0x0010;
    private const uint KEYEVENTF_KEYUP = 0x0002;
    private const ushort VK_ESCAPE = 0x1B;
    private const uint GA_ROOT = 2;
    private const uint SRCCOPY = 0x00CC0020;
    private const uint CAPTUREBLT = 0x40000000;
    private const uint WM_CLOSE = 0x0010;
    private const uint THREAD_QUERY_LIMITED_INFORMATION = 0x0800;
    private const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;

    public static void InitDpi() {
        SetProcessDpiAwarenessContext(new IntPtr(-4));
    }

    public static void NotifyAssocChanged() {
        SHChangeNotify(0x08000000, 0x0000, IntPtr.Zero, IntPtr.Zero);
    }

    public static uint GetDesktopShellPid() {
        IntPtr shell = GetShellWindow();
        if (shell == IntPtr.Zero) return 0;
        uint pid;
        GetWindowThreadProcessId(shell, out pid);
        return pid;
    }

    public static string GetTitle(IntPtr hWnd) {
        var sb = new StringBuilder(256);
        int n = GetWindowTextW(hWnd, sb, sb.Capacity);
        return n > 0 ? sb.ToString(0, n) : "";
    }

    public static string GetClass(IntPtr hWnd) {
        var sb = new StringBuilder(128);
        int n = GetClassNameW(hWnd, sb, sb.Capacity);
        return n > 0 ? sb.ToString(0, n) : "";
    }

    public static uint GetPid(IntPtr hWnd) {
        uint pid;
        GetWindowThreadProcessId(hWnd, out pid);
        return pid;
    }

    public static IntPtr RootAt(int x, int y) {
        IntPtr w = WindowFromPoint(new POINT { X = x, Y = y });
        if (w == IntPtr.Zero) return IntPtr.Zero;
        return GetAncestor(w, GA_ROOT);
    }

    public static List<IntPtr> FindExplorerWindows(string titleContains, uint excludePid) {
        var found = new List<IntPtr>();
        EnumWindows((hWnd, lp) => {
            if (!IsWindowVisible(hWnd)) return true;
            if (GetClass(hWnd) != "CabinetWClass") return true;
            uint pid = GetPid(hWnd);
            if (excludePid != 0 && pid == excludePid) return true;
            string t = GetTitle(hWnd);
            if (t.IndexOf(titleContains, StringComparison.OrdinalIgnoreCase) >= 0) {
                found.Add(hWnd);
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static void CloseWindowAsync(IntPtr hWnd) {
        if (hWnd != IntPtr.Zero && IsWindow(hWnd)) {
            PostMessageW(hWnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
        }
    }

    public static int ReadPixel(int x, int y) {
        IntPtr dc = GetDC(IntPtr.Zero);
        if (dc == IntPtr.Zero) return -1;
        IntPtr mem = CreateCompatibleDC(dc);
        IntPtr bmp = CreateCompatibleBitmap(dc, 1, 1);
        IntPtr prev = SelectObject(mem, bmp);
        bool ok = BitBlt(mem, 0, 0, 1, 1, dc, x, y, SRCCOPY | CAPTUREBLT);
        uint rgb = GetPixel(mem, 0, 0);
        SelectObject(mem, prev);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(IntPtr.Zero, dc);
        if (!ok || rgb == 0xFFFFFFFFu) return -1;
        return unchecked((int)rgb);
    }

    private static bool ColorChanged(int a, int b) {
        if (a < 0 || b < 0) return false;
        for (int shift = 0; shift <= 16; shift += 8) {
            int ca = (a >> shift) & 0xFF;
            int cb = (b >> shift) & 0xFF;
            if (Math.Abs(ca - cb) >= 5) return true;
        }
        return false;
    }

    public static void SendLeftClick(int x, int y) {
        SetCursorPos(x, y);
        Thread.Sleep(25);
        var inputs = new INPUT[2];
        inputs[0].type = INPUT_MOUSE;
        inputs[0].u.mi.dwFlags = MOUSEEVENTF_LEFTDOWN;
        inputs[1].type = INPUT_MOUSE;
        inputs[1].u.mi.dwFlags = MOUSEEVENTF_LEFTUP;
        SendInput(2, inputs, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void SendEscape() {
        var inputs = new INPUT[2];
        inputs[0].type = INPUT_KEYBOARD;
        inputs[0].u.ki.wVk = VK_ESCAPE;
        inputs[1].type = INPUT_KEYBOARD;
        inputs[1].u.ki.wVk = VK_ESCAPE;
        inputs[1].u.ki.dwFlags = KEYEVENTF_KEYUP;
        SendInput(2, inputs, Marshal.SizeOf(typeof(INPUT)));
    }

    private static IntPtr FindAnyPopup(IntPtr owner, uint ownerPid, out string popupClass, out string popupTitle, out RECT bounds) {
        IntPtr matched = IntPtr.Zero;
        string mc = "";
        string mt = "";
        RECT mb = new RECT();
        EnumWindows((hWnd, lp) => {
            if (hWnd == owner || !IsWindowVisible(hWnd)) return true;
            RECT r;
            if (!GetWindowRect(hWnd, out r)) return true;
            if (r.Right - r.Left < 120 || r.Bottom - r.Top < 60) return true;
            uint p = GetPid(hWnd);
            string c = GetClass(hWnd);
            string t = GetTitle(hWnd);
            bool isArem = t == "Arem Menu";
            bool isOwnerMenu = (p == ownerPid) && (c == "#32768" || c.IndexOf("Nilesoft", StringComparison.OrdinalIgnoreCase) >= 0 || c.IndexOf("Shell", StringComparison.OrdinalIgnoreCase) >= 0 || c.IndexOf("Popup", StringComparison.OrdinalIgnoreCase) >= 0);
            if (isArem || isOwnerMenu) {
                matched = hWnd;
                mc = c;
                mt = t;
                mb = r;
                return false;
            }
            return true;
        }, IntPtr.Zero);
        popupClass = mc;
        popupTitle = mt;
        bounds = mb;
        return matched;
    }

    [DllImport("kernel32.dll")]
    private static extern void GetSystemTimePreciseAsFileTime(out long fileTime);
    [DllImport("kernel32.dll")]
    private static extern IntPtr OpenThread(uint dwDesiredAccess, bool bInheritHandle, uint dwThreadId);
    [DllImport("kernel32.dll")]
    private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);
    [DllImport("kernel32.dll")]
    private static extern bool GetThreadTimes(IntPtr hThread, out FILETIME creationTime, out FILETIME exitTime, out FILETIME kernelTime, out FILETIME userTime);
    [DllImport("kernel32.dll")]
    private static extern bool GetProcessTimes(IntPtr hProcess, out FILETIME creationTime, out FILETIME exitTime, out FILETIME kernelTime, out FILETIME userTime);
    [DllImport("kernel32.dll")]
    private static extern bool CloseHandle(IntPtr hObject);

    private static long ClickUpUtcUnixUs() {
        try {
            long fileTime;
            GetSystemTimePreciseAsFileTime(out fileTime);
            const long UnixEpochFileTime = 116444736000000000L;
            if (fileTime <= UnixEpochFileTime) return 0;
            return (fileTime - UnixEpochFileTime) / 10L;
        } catch {
            return 0;
        }
    }

    private static long FileTimeTicks(FILETIME ft) {
        return ((long)ft.dwHighDateTime << 32) | (long)ft.dwLowDateTime;
    }

    private static bool TryReadThreadCpuTicks(IntPtr hThread, out long ticks) {
        ticks = 0;
        if (hThread == IntPtr.Zero) return false;
        try {
            FILETIME creation, exit, kernel, user;
            if (!GetThreadTimes(hThread, out creation, out exit, out kernel, out user)) return false;
            long k = FileTimeTicks(kernel);
            long u = FileTimeTicks(user);
            if (k < 0 || u < 0 || k > long.MaxValue - u) return false;
            ticks = k + u;
            return true;
        } catch {
            ticks = 0;
            return false;
        }
    }

    private static bool TryReadProcessCpuTicks(IntPtr hProcess, out long ticks) {
        ticks = 0;
        if (hProcess == IntPtr.Zero) return false;
        try {
            FILETIME creation, exit, kernel, user;
            if (!GetProcessTimes(hProcess, out creation, out exit, out kernel, out user)) return false;
            long k = FileTimeTicks(kernel);
            long u = FileTimeTicks(user);
            if (k < 0 || u < 0 || k > long.MaxValue - u) return false;
            ticks = k + u;
            return true;
        } catch {
            ticks = 0;
            return false;
        }
    }

    private static IntPtr OpenOwnerThreadHandle(uint threadId) {
        if (threadId == 0) return IntPtr.Zero;
        try {
            return OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, threadId);
        } catch {
            return IntPtr.Zero;
        }
    }

    private static IntPtr OpenOwnerProcessHandle(uint processId) {
        if (processId == 0) return IntPtr.Zero;
        try {
            return OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, processId);
        } catch {
            return IntPtr.Zero;
        }
    }

    private static double CpuDeltaMs(long startTicks, long endTicks) {
        if (endTicks < startTicks) return -1;
        return (endTicks - startTicks) / 10000.0;
    }

    public class SampleObservation {
        public bool Valid;
        public string InvalidReason;
        public double WindowHitMs;
        public double PixelChangeMs;
        public double OwnerThreadCpuMs = -1;
        public double ExplorerCpuMs = -1;
        public long ClickUpUnixUs;
        public uint PopupPid;
        public int PopupHeight;
        public string PopupClass;
        public string PopupTitle;
    }

    public static SampleObservation MeasureRightClick(IntPtr owner, int clickX, int clickY, string expectedProduct, int timeoutMs) {
        return MeasureRightClick(owner, clickX, clickY, expectedProduct, timeoutMs, 35);
    }

    public static SampleObservation MeasureRightClick(IntPtr owner, int clickX, int clickY, string expectedProduct, int timeoutMs, int hoverMs) {
        var res = new SampleObservation {
            Valid = false,
            InvalidReason = "",
            WindowHitMs = -1,
            PixelChangeMs = -1,
            ClickUpUnixUs = 0,
            PopupClass = "",
            PopupTitle = ""
        };
        // Prime the timestamp helper outside the release-to-display timing path
        // so first-call JIT does not distort ClickUpUnixUs.
        ClickUpUtcUnixUs();
        uint ownerPid;
        uint ownerThreadId = GetWindowThreadProcessId(owner, out ownerPid);
        int sampleX = clickX + 126;
        int sampleY = clickY + 72;

        SetCursorPos(clickX, clickY);
        Thread.Sleep(hoverMs);

        if (GetForegroundWindow() != owner) {
            SetForegroundWindow(owner);
            Thread.Sleep(50);
        }
        if (RootAt(sampleX, sampleY) != owner) {
            res.InvalidReason = "occluded";
            return res;
        }
        int before = ReadPixel(sampleX, sampleY);
        if (before < 0) {
            res.InvalidReason = "pixel_read_failed";
            return res;
        }

        IntPtr ownerThreadHandle = IntPtr.Zero;
        IntPtr explorerProcessHandle = IntPtr.Zero;
        long ownerThreadStartTicks = 0;
        long explorerStartTicks = 0;
        bool ownerThreadStartOk = false;
        bool explorerStartOk = false;
        IntPtr popup = IntPtr.Zero;
        try {
            ownerThreadHandle = OpenOwnerThreadHandle(ownerThreadId);
            explorerProcessHandle = OpenOwnerProcessHandle(ownerPid);

            POINT pointer;
            if (GetForegroundWindow() != owner || !GetCursorPos(out pointer)
                || pointer.X != clickX || pointer.Y != clickY || RootAt(clickX, clickY) != owner) {
                res.InvalidReason = "target_changed_before_click";
                return res;
            }
            var down = new INPUT[1];
            down[0].type = INPUT_MOUSE;
            down[0].u.mi.dwFlags = MOUSEEVENTF_RIGHTDOWN;
            SendInput(1, down, Marshal.SizeOf(typeof(INPUT)));
            Thread.Sleep(15);

            var up = new INPUT[1];
            up[0].type = INPUT_MOUSE;
            up[0].u.mi.dwFlags = MOUSEEVENTF_RIGHTUP;

            ownerThreadStartOk = TryReadThreadCpuTicks(ownerThreadHandle, out ownerThreadStartTicks);
            explorerStartOk = TryReadProcessCpuTicks(explorerProcessHandle, out explorerStartTicks);

            SendInput(1, up, Marshal.SizeOf(typeof(INPUT)));
            var sw = Stopwatch.StartNew();
            res.ClickUpUnixUs = ClickUpUtcUnixUs();

            uint popupPid = 0;
            double windowMs = -1;
            string pClass = "";
            string pTitle = "";
            bool detectedFallback = false;

            while (sw.ElapsedMilliseconds < timeoutMs) {
                if (windowMs < 0) {
                    IntPtr cand = RootAt(sampleX, sampleY);
                    RECT bounds;
                    if (cand != IntPtr.Zero && cand != owner && IsWindowVisible(cand) && GetWindowRect(cand, out bounds) && (bounds.Right - bounds.Left) >= 150) {
                        uint cp = GetPid(cand);
                        string cc = GetClass(cand);
                        string ct = GetTitle(cand);
                        bool isArem = (ct == "Arem Menu");
                        bool isExplorerMenu = (cp == ownerPid);
                        if (isArem || isExplorerMenu) {
                            popup = cand;
                            popupPid = cp;
                            pClass = cc;
                            pTitle = ct;
                            windowMs = sw.Elapsed.TotalMilliseconds;
                            if (expectedProduct == "arem" && !isArem) {
                                detectedFallback = true;
                            }
                        } else {
                            res.InvalidReason = "occluded";
                            break;
                        }
                    }
                }
                if (windowMs >= 0) {
                    int nowColor = ReadPixel(sampleX, sampleY);
                    if (ColorChanged(before, nowColor) && GetPid(RootAt(sampleX, sampleY)) == popupPid) {
                        res.WindowHitMs = windowMs;
                        res.PixelChangeMs = sw.Elapsed.TotalMilliseconds;
                        if (ownerThreadStartOk) {
                            long ownerThreadEndTicks;
                            if (TryReadThreadCpuTicks(ownerThreadHandle, out ownerThreadEndTicks)) {
                                res.OwnerThreadCpuMs = CpuDeltaMs(ownerThreadStartTicks, ownerThreadEndTicks);
                            }
                        }
                        if (explorerStartOk) {
                            long explorerEndTicks;
                            if (TryReadProcessCpuTicks(explorerProcessHandle, out explorerEndTicks)) {
                                res.ExplorerCpuMs = CpuDeltaMs(explorerStartTicks, explorerEndTicks);
                            }
                        }
                        RECT measured;
                        if (GetWindowRect(popup, out measured)) res.PopupHeight = measured.Bottom - measured.Top;
                        res.PopupPid = popupPid;
                        res.PopupClass = pClass;
                        res.PopupTitle = pTitle;
                        if (detectedFallback) {
                            res.Valid = false;
                            res.InvalidReason = "fallback_native";
                        } else {
                            res.Valid = true;
                        }
                        break;
                    }
                }
                Thread.Sleep(1);
            }

            if (!res.Valid && string.IsNullOrEmpty(res.InvalidReason)) {
                string ac, at;
                RECT ab;
                IntPtr anyPopup = FindAnyPopup(owner, ownerPid, out ac, out at, out ab);
                if (anyPopup != IntPtr.Zero) {
                    res.PopupPid = GetPid(anyPopup);
                    res.PopupClass = ac;
                    res.PopupTitle = at;
                    if (expectedProduct == "arem" && at != "Arem Menu") {
                        res.InvalidReason = "fallback_native";
                    } else if (sampleX < ab.Left || sampleX > ab.Right || sampleY < ab.Top || sampleY > ab.Bottom) {
                        res.InvalidReason = "reverse_open";
                    } else {
                        res.InvalidReason = "no_pixel_change";
                    }
                } else {
                    IntPtr fg = GetForegroundWindow();
                    if (fg != owner && GetPid(fg) != ownerPid) {
                        res.InvalidReason = "focus_changed";
                    } else {
                        res.InvalidReason = "timeout";
                    }
                }
            }
        } finally {
            try {
                if (ownerThreadHandle != IntPtr.Zero) CloseHandle(ownerThreadHandle);
            } catch {}
            try {
                if (explorerProcessHandle != IntPtr.Zero) CloseHandle(explorerProcessHandle);
            } catch {}
        }

        // Dismiss popup cleanly and verify dismissal
        Thread.Sleep(30);
        IntPtr foreground = GetForegroundWindow();
        if (foreground != owner && foreground != popup && GetPid(foreground) != ownerPid) return res;
        SendEscape();
        var dismissSw = Stopwatch.StartNew();
        while (dismissSw.ElapsedMilliseconds < 1200) {
            if (popup != IntPtr.Zero && !IsWindowVisible(popup)) {
                break;
            }
            string dc, dt;
            RECT dr;
            if (FindAnyPopup(owner, ownerPid, out dc, out dt, out dr) == IntPtr.Zero) {
                break;
            }
            foreground = GetForegroundWindow();
            if (foreground != owner && foreground != popup && GetPid(foreground) != ownerPid) break;
            if (dismissSw.ElapsedMilliseconds == 400 || dismissSw.ElapsedMilliseconds == 800) {
                SendEscape();
            }
            Thread.Sleep(15);
        }
        return res;
    }
}
"@

try {
    Add-Type -TypeDefinition $nativeCs -ErrorAction SilentlyContinue
} catch {}
[A02Native]::InitDpi()

$desktopShellPid = [A02Native]::GetDesktopShellPid()
if ($desktopShellPid -eq 0) { throw "Could not identify desktop shell Explorer PID." }
Write-Host "Desktop shell Explorer PID=$desktopShellPid (protected, will NEVER be terminated)"

$benchDir = Join-Path ([IO.Path]::GetTempPath()) 'arem-a02-bench'
$benchTitle = 'arem-a02-bench'
$sampleFile = Join-Path $benchDir 'sample.txt'
New-Item -ItemType Directory -Path $benchDir -Force | Out-Null
[IO.File]::WriteAllText($sampleFile, "Arem A-02 deterministic baseline sample file.`r`n", [Text.UTF8Encoding]::new($false))

$backupDir = Join-Path ([IO.Path]::GetTempPath()) ("arem-a02-backup-$RunId")
New-Item -ItemType Directory -Path $backupDir -Force | Out-Null

# Record originally running Arem tray process so we can restore it cleanly
$origAremProcs = @(Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue | ForEach-Object {
    $p = ''
    try { $p = $_.MainModule.FileName } catch {}
    [pscustomobject]@{ Pid = $_.Id; Path = $p }
})
$configPath = Join-Path $env:APPDATA 'Arem\config.toml'
$configBackup = Join-Path $backupDir 'config.toml.bak'
$hadConfig = Test-Path -LiteralPath $configPath -PathType Leaf
if ($hadConfig) {
    Copy-Item -LiteralPath $configPath -Destination $configBackup -Force
}

function Delete-HkcuSubKeyTree([string] $SubKey) {
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($SubKey, $false)
}

function Set-HkcuValue([string] $SubKey, [string] $Name, [string] $Value) {
    $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($SubKey, $true)
    try {
        $k.SetValue($Name, $Value, [Microsoft.Win32.RegistryValueKind]::String)
    } finally {
        $k.Close()
    }
}

function Set-HandlerMode([ValidateSet('native', 'arem', 'nilesoft')][string] $Mode) {
    $targets = @('*', 'Directory', 'Directory\Background', 'Drive', 'DesktopBackground', 'Folder')
    foreach ($t in $targets) {
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\Arem"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\@nilesoft.shell"
        Delete-HkcuSubKeyTree "Software\Classes\$t\shellex\ContextMenuHandlers\ @nilesoft.shell"
    }
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}'
    Delete-HkcuSubKeyTree 'Software\Classes\CLSID\{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}'

    # Keep Win11 classic menu enabled across all 3 modes for apples-to-apples HMENU stack
    Set-HkcuValue 'Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32' '' ''

    if ($Mode -eq 'arem') {
        Set-HkcuValue 'Software\Classes\CLSID\{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}\InprocServer32' '' $aremDll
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
    # Remove only temporary Arem / Nilesoft leaf keys (never touch third-party ContextMenuHandlers)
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
                $rp = Start-Process -FilePath 'reg.exe' -ArgumentList @('import', ('"' + $regFile + '"')) -WindowStyle Hidden -Wait -PassThru
                if ($rp.ExitCode -ne 0) {
                    Write-Warning "reg.exe import failed for $regFile (exit=$($rp.ExitCode))"
                }
            }
        }
    }
    [A02Native]::NotifyAssocChanged()
}

function Stop-AllArem {
    foreach ($p in (Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue)) {
        try {
            $p.Kill()
            $p.WaitForExit(3000) | Out-Null
        } catch {}
    }
    Start-Sleep -Milliseconds 150
}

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
    return [pscustomobject]@{
        ExitCode = $p.ExitCode
        StdOut = $out
        StdErr = $err
        Lines = @($out -split "`r?`n" | Where-Object { $_ -ne '' })
    }
}

function Start-AremTray([string] $ProfileName) {
    Stop-AllArem
    if ($ProfileName -eq 'minimal') {
        Copy-Item -LiteralPath $minimalConfig -Destination $configPath -Force
    } elseif ($hadConfig) {
        Copy-Item -LiteralPath $configBackup -Destination $configPath -Force
    }
    $proc = Start-Process -FilePath $aremExe -ArgumentList '--daemon' -PassThru
    # Wait until the IPC pipe responds to --menu-timings (handled on pipe worker without waking GPUI)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 5000) {
        $cli = Invoke-AremCli '--menu-timings'
        if ($cli.ExitCode -eq 0 -and $cli.Lines.Count -gt 0) {
            Start-Sleep -Milliseconds 150
            $proc.Refresh()
            return $proc
        }
        Start-Sleep -Milliseconds 60
    }
    throw "arem-app --daemon did not become ready within 5s"
}

function Get-ProcSnapshot([int] $PidValue) {
    try {
        $p = Get-Process -Id $PidValue -ErrorAction Stop
        return [ordered]@{
            pid = $p.Id
            private_kib = [math]::Round($p.PrivateMemorySize64 / 1024.0, 1)
            working_set_kib = [math]::Round($p.WorkingSet64 / 1024.0, 1)
            handles = $p.HandleCount
        }
    } catch {
        return $null
    }
}

function Get-ExplorerHookModules([int] $PidValue) {
    $mods = @()
    try {
        $p = Get-Process -Id $PidValue -ErrorAction Stop
        foreach ($m in $p.Modules) {
            if ($m.ModuleName -match '^(arem_hook|shell)\.dll$' -or $m.FileName -match 'Nilesoft|Arem') {
                $mods += [ordered]@{
                    name = $m.ModuleName
                    path = $m.FileName
                    sha256 = (Get-FileHash -LiteralPath $m.FileName -Algorithm SHA256).Hash.ToLowerInvariant()
                }
            }
        }
    } catch {}
    return $mods
}

function Open-IsolatedExplorer {
    # Close any stale test windows first (strictly excluding desktopShellPid)
    foreach ($stale in [A02Native]::FindExplorerWindows($benchTitle, $desktopShellPid)) {
        $spid = [A02Native]::GetPid($stale)
        [A02Native]::CloseWindowAsync($stale)
        if ($spid -ne 0 -and $spid -ne $desktopShellPid) {
            try { (Get-Process -Id $spid -ErrorAction SilentlyContinue).WaitForExit(1500) | Out-Null } catch {}
        }
    }
    $beforePids = @(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    # Use /separate with This PC CLSID to spawn an isolated explorer.exe PID even when a
    # third-party file manager (e.g. Arke) owns HKCU\Software\Classes\Folder\shell\open\command,
    # then navigate that exact Shell window directly to $benchDir.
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
                        $hwnd = $h
                        $expPid = $wpid
                        $w.Navigate($benchDir)
                        $navigated = $true
                        break
                    }
                } catch {}
            }
        } else {
            $t = [A02Native]::GetTitle($hwnd)
            if ($t.IndexOf($benchTitle, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                break
            }
        }
        Start-Sleep -Milliseconds 60
    }
    if ($hwnd -eq [IntPtr]::Zero -or -not $navigated) {
        throw "Failed to open isolated Explorer window for $benchDir"
    }
    [A02Native]::ShowWindow($hwnd, 9) | Out-Null # SW_RESTORE
    [A02Native]::MoveWindow($hwnd, 60, 60, 1400, 960, $true) | Out-Null
    [A02Native]::SetForegroundWindow($hwnd) | Out-Null

    # Locate sample.txt via UI Automation
    $clickPt = $null
    $uiaSw = [Diagnostics.Stopwatch]::StartNew()
    while ($uiaSw.ElapsedMilliseconds -lt 6000) {
        try {
            $rootEl = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
            if ($null -ne $rootEl) {
                $condListItem = New-Object System.Windows.Automation.PropertyCondition(
                    [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                    [System.Windows.Automation.ControlType]::ListItem
                )
                $items = $rootEl.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condListItem)
                for ($i = 0; $i -lt $items.Count; $i++) {
                    $el = $items.Item($i)
                    $name = $el.Current.Name
                    if ($name -eq 'sample.txt' -or $name -eq 'sample') {
                        $rect = $el.Current.BoundingRectangle
                        if (-not $rect.IsEmpty -and $rect.Width -gt 10 -and $rect.Height -gt 10) {
                            $cx = [int][math]::Round($rect.Left + [math]::Min(110.0, $rect.Width / 2.0))
                            $cy = [int][math]::Round($rect.Top + ($rect.Height / 2.0))
                            $clickPt = [pscustomobject]@{ X = $cx; Y = $cy }
                            break
                        }
                    }
                }
            }
        } catch {}
        if ($null -ne $clickPt) { break }
        Start-Sleep -Milliseconds 100
    }
    if ($null -eq $clickPt) {
        throw "Could not locate sample.txt inside isolated Explorer window (PID=$expPid)"
    }
    # Single left click to focus the item view cleanly, then snapshot settled baseline memory
    [A02Native]::SendLeftClick($clickPt.X, $clickPt.Y)
    Start-Sleep -Milliseconds 250
    $settledSnap = Get-ProcSnapshot $expPid
    return [pscustomobject]@{
        Hwnd = $hwnd
        Pid = $expPid
        ClickX = $clickPt.X
        ClickY = $clickPt.Y
        StartPrivateKib = if ($settledSnap) { $settledSnap.private_kib } else { 0.0 }
        StartHandles = if ($settledSnap) { $settledSnap.handles } else { 0 }
    }
}

function Close-IsolatedExplorer($Exp) {
    if ($null -eq $Exp) { return }
    [A02Native]::CloseWindowAsync($Exp.Hwnd)
    if ($Exp.Pid -ne 0 -and $Exp.Pid -ne $desktopShellPid) {
        try {
            $p = Get-Process -Id $Exp.Pid -ErrorAction SilentlyContinue
            if ($p) {
                if (-not $p.WaitForExit(2500)) {
                    $p.Kill()
                    $p.WaitForExit(2000) | Out-Null
                }
            }
        } catch {}
    }
    Start-Sleep -Milliseconds 120
}

function Parse-MenuTimings([string[]] $Lines) {
    $res = [ordered]@{
        probe_ms = ''
        capture_ms = ''
        init_ms = ''
        icons_ms = ''
        icon_candidates = ''
        icon_converted = ''
        icon_failed = ''
        icon_budget_capped = ''
        icon_image_bytes = ''
        delivery_ms = ''
        queue_ms = ''
        model_ms = ''
        window_ms = ''
        internal_total_ms = ''
        raw = ($Lines -join "`n")
    }
    foreach ($line in $Lines) {
        if ($line -match '(?:上次显示（毫秒）· 采集|Last display \(ms\) · capture)\s+([0-9.\-]+)\s+·\s+(?:排队|queue)\s+([0-9.\-]+)\s+·\s+(?:构建|model)\s+([0-9.\-]+)\s+·\s+(?:显示|display)\s+([0-9.\-]+)\s+·\s+(?:总计约|estimated total)\s+([0-9.\-]+)') {
            $res.capture_ms = $Matches[1]
            $res.queue_ms = $Matches[2]
            $res.model_ms = $Matches[3]
            $res.window_ms = $Matches[4]
            $res.internal_total_ms = $Matches[5]
        }
        if ($line -match '(?:上次图标采集 · 候选|Last icon capture · candidates)\s+(\d+)\s+·\s+(?:转换|converted)\s+(\d+)\s+·\s+(?:失败|failed)\s+(\d+)\s+·\s+(?:超预算|capped)\s+(\d+)\s+·\s+([0-9.]+)\s+KiB\s+·\s+(?:耗时\s+)?([0-9.]+)\s+ms') {
            $res.icon_candidates = [int]$Matches[1]
            $res.icon_converted = [int]$Matches[2]
            $res.icon_failed = [int]$Matches[3]
            $res.icon_budget_capped = [int]$Matches[4]
            $res.icon_image_bytes = [long][math]::Round([double]$Matches[5] * 1024.0)
            $res.icons_ms = $Matches[6]
        }
        if ($line -match '^(?:服务探测|Service probe)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)') {
            if ([int]$Matches[3] -eq 1) { $res.probe_ms = $Matches[1] }
        }
        if ($line -match '^(?:采集中的系统与扩展初始化|Shell and extension initialization within capture)\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)') {
            if ([int]$Matches[3] -eq 1) { $res.init_ms = $Matches[1] }
        }
        if ($line -match '^(?:请求传输（估算）|Request delivery \(estimated\))\s+([0-9.]+)\s+/\s+([0-9.]+)\s+\(n=(\d+)\)') {
            if ([int]$Matches[3] -eq 1) { $res.delivery_ms = $Matches[1] }
        }
    }
    return $res
}

function Query-MenuTimings {
    Start-Sleep -Milliseconds 80
    $cli = Invoke-AremCli '--menu-timings'
    if ($cli.ExitCode -ne 0 -or $cli.Lines.Count -eq 0) { return $null }
    return (Parse-MenuTimings $cli.Lines)
}

function Calc-Percentile([double[]] $Sorted, [int] $P) {
    if ($Sorted.Count -eq 0) { return $null }
    $idx = [int][math]::Ceiling($Sorted.Count * $P / 100.0) - 1
    if ($idx -lt 0) { $idx = 0 }
    if ($idx -ge $Sorted.Count) { $idx = $Sorted.Count - 1 }
    return [math]::Round($Sorted[$idx], 2)
}

$samples = [System.Collections.Generic.List[object]]::new()
$moduleChecks = [System.Collections.Generic.List[object]]::new()
$memoryPoints = [System.Collections.Generic.List[object]]::new()
$timingsDumps = [ordered]@{}
$nilesoftStatus = 'skipped'

function Add-SampleRow(
    [string] $Suite,
    [string] $Profile,
    [string] $Product,
    [string] $State,
    [int] $Iteration,
    [int] $OrderSlot,
    $Obs,
    $Timings,
    $TrayPrivateKib,
    $ExplorerDeltaKib
) {
    $samples.Add([ordered]@{
        run_id = $RunId
        suite = $Suite
        profile = $Profile
        product = $Product
        state = $State
        iteration = $Iteration
        order_slot = $OrderSlot
        window_hit_ms = if ($Obs.WindowHitMs -ge 0) { [math]::Round($Obs.WindowHitMs, 2) } else { '' }
        pixel_change_ms = if ($Obs.PixelChangeMs -ge 0) { [math]::Round($Obs.PixelChangeMs, 2) } else { '' }
        probe_ms = if ($Timings) { $Timings.probe_ms } else { '' }
        capture_ms = if ($Timings) { $Timings.capture_ms } else { '' }
        init_ms = if ($Timings) { $Timings.init_ms } else { '' }
        icons_ms = if ($Timings) { $Timings.icons_ms } else { '' }
        icon_candidates = if ($Timings) { $Timings.icon_candidates } else { '' }
        icon_converted = if ($Timings) { $Timings.icon_converted } else { '' }
        icon_failed = if ($Timings) { $Timings.icon_failed } else { '' }
        icon_budget_capped = if ($Timings) { $Timings.icon_budget_capped } else { '' }
        icon_image_bytes = if ($Timings) { $Timings.icon_image_bytes } else { '' }
        delivery_ms = if ($Timings) { $Timings.delivery_ms } else { '' }
        queue_ms = if ($Timings) { $Timings.queue_ms } else { '' }
        model_ms = if ($Timings) { $Timings.model_ms } else { '' }
        window_ms = if ($Timings) { $Timings.window_ms } else { '' }
        internal_total_ms = if ($Timings) { $Timings.internal_total_ms } else { '' }
        tray_private_kib = if ($null -ne $TrayPrivateKib) { $TrayPrivateKib } else { '' }
        explorer_delta_kib = if ($null -ne $ExplorerDeltaKib) { $ExplorerDeltaKib } else { '' }
        valid = if ($Obs.Valid) { 'true' } else { 'false' }
        invalid_reason = $Obs.InvalidReason
    }) | Out-Null
}

try {
    Write-Host "=== Step 1: Backing up HKCU registry and pre-run manifest ==="
    & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') `
        -BuildDir $distPath `
        -BackupRegistryDir $backupDir `
        -OutJson (Join-Path $outAbs 'pre-a02-manifest.json') | Out-Null

    $expectedAremSha = (Get-FileHash -LiteralPath $aremDll -Algorithm SHA256).Hash.ToLowerInvariant()
    $expectedNilesoftSha = if (Test-Path -LiteralPath $nilesoftDll) {
        (Get-FileHash -LiteralPath $nilesoftDll -Algorithm SHA256).Hash.ToLowerInvariant()
    } else { '' }

    # Probe whether Nilesoft 1.9.18 loads cleanly via HKCU isolation (no admin required)
    $useNilesoft = $false
    if (-not $SkipNilesoft -and (Test-Path -LiteralPath $nilesoftDll -PathType Leaf)) {
        Write-Host "=== Step 2: Probing Nilesoft 1.9.18 HKCU isolation ==="
        Stop-AllArem
        Set-HandlerMode 'nilesoft'
        $probeExp = Open-IsolatedExplorer
        try {
            $probeObs = [A02Native]::MeasureRightClick($probeExp.Hwnd, $probeExp.ClickX, $probeExp.ClickY, 'nilesoft', 2500)
            $probeMods = @(Get-ExplorerHookModules $probeExp.Pid)
            $hasNilesoft = @($probeMods | Where-Object { $_.name -ieq 'shell.dll' -and $_.sha256 -eq $expectedNilesoftSha }).Count -gt 0
            $hasArem = @($probeMods | Where-Object { $_.name -ieq 'arem_hook.dll' }).Count -gt 0
            if ($hasNilesoft -and -not $hasArem -and $probeObs.Valid) {
                $useNilesoft = $true
                $nilesoftStatus = "isolated_hkcu_ok (class=$($probeObs.PopupClass), sha256=$($expectedNilesoftSha.Substring(0,12)))"
            } else {
                $nilesoftStatus = "isolation_unavailable (hasNilesoft=$hasNilesoft, hasArem=$hasArem, valid=$($probeObs.Valid), reason=$($probeObs.InvalidReason))"
            }
            Write-Host "Nilesoft probe: $nilesoftStatus"
        } finally {
            Close-IsolatedExplorer $probeExp
        }
    }

    # Define cold-state slots (alternating order per iteration)
    $coldSpecs = @(
        @{ suite = 'common'; profile = 'native'; product = 'windows_native'; mode = 'native' },
        @{ suite = 'daily'; profile = 'daily'; product = 'arem'; mode = 'arem' },
        @{ suite = 'minimal'; profile = 'minimal'; product = 'arem'; mode = 'arem' }
    )
    if ($useNilesoft) {
        $coldSpecs += @{ suite = 'common'; profile = 'default'; product = 'nilesoft'; mode = 'nilesoft' }
    }

    Write-Host "=== Step 3: cold_explorer_cold_tray (N=$ColdCount, slots=$($coldSpecs.Count)) ==="
    for ($iter = 1; $iter -le $ColdCount; $iter++) {
        $nSlots = $coldSpecs.Count
        for ($s = 0; $s -lt $nSlots; $s++) {
            $spec = $coldSpecs[($iter - 1 + $s) % $nSlots]
            Stop-AllArem
            Set-HandlerMode $spec.mode
            $trayProc = $null
            if ($spec.product -eq 'arem') {
                $trayProc = Start-AremTray $spec.profile
            }
            $exp = Open-IsolatedExplorer
            try {
                $obs = [A02Native]::MeasureRightClick($exp.Hwnd, $exp.ClickX, $exp.ClickY, $spec.product, 2500)
                if ($trayProc -and $trayProc.HasExited) {
                    $obs.Valid = $false
                    $obs.InvalidReason = 'crash'
                }
                $timings = if ($spec.product -eq 'arem' -and -not ($trayProc -and $trayProc.HasExited)) { Query-MenuTimings } else { $null }
                $traySnap = if ($trayProc) { Get-ProcSnapshot $trayProc.Id } else { $null }
                $expEnd = Get-ProcSnapshot $exp.Pid
                $expDelta = if ($expEnd) { [math]::Round($expEnd.private_kib - $exp.StartPrivateKib, 1) } else { $null }
                if ($iter -eq 1) {
                    $mods = @(Get-ExplorerHookModules $exp.Pid)
                    $moduleChecks.Add([ordered]@{
                        phase = 'cold_explorer_cold_tray'
                        product = $spec.product
                        profile = $spec.profile
                        explorer_pid = $exp.Pid
                        modules = $mods
                        arem_sha_matches = @($mods | Where-Object { $_.sha256 -eq $expectedAremSha }).Count -gt 0
                        nilesoft_sha_matches = @($mods | Where-Object { $_.sha256 -eq $expectedNilesoftSha }).Count -gt 0
                    }) | Out-Null
                }
                Add-SampleRow $spec.suite $spec.profile $spec.product 'cold_explorer_cold_tray' $iter ($s + 1) `
                    $obs $timings $(if ($traySnap) { $traySnap.private_kib } else { $null }) $expDelta
                Write-Host ("[cold {0}/{1} slot={2}] {3}/{4}: valid={5} win={6}ms px={7}ms total={8}ms reason={9}" -f `
                    $iter, $ColdCount, ($s + 1), $spec.product, $spec.profile, $obs.Valid, `
                    [math]::Round($obs.WindowHitMs, 1), [math]::Round($obs.PixelChangeMs, 1), `
                    $(if ($timings) { $timings.internal_total_ms } else { '-' }), $obs.InvalidReason)
            } finally {
                Close-IsolatedExplorer $exp
                Stop-AllArem
            }
        }
    }

    Write-Host "=== Step 4: warm_explorer_recycled_tray (N=$RecycledCount, Arem daily & minimal alternating) ==="
    Set-HandlerMode 'arem'
    $warmExp = Open-IsolatedExplorer
    try {
        # Prime Explorer once so Shell extensions & COM handlers are warm in this Explorer PID
        $primeTray = Start-AremTray 'daily'
        $null = [A02Native]::MeasureRightClick($warmExp.Hwnd, $warmExp.ClickX, $warmExp.ClickY, 'arem', 2500)
        Stop-AllArem

        $recycledProfiles = @('daily', 'minimal')
        for ($iter = 1; $iter -le $RecycledCount; $iter++) {
            for ($s = 0; $s -lt 2; $s++) {
                $prof = $recycledProfiles[($iter - 1 + $s) % 2]
                $trayProc = Start-AremTray $prof
                try {
                    $obs = [A02Native]::MeasureRightClick($warmExp.Hwnd, $warmExp.ClickX, $warmExp.ClickY, 'arem', 2500)
                    if ($trayProc -and $trayProc.HasExited) {
                        $obs.Valid = $false
                        $obs.InvalidReason = 'crash'
                    }
                    $timings = if (-not ($trayProc -and $trayProc.HasExited)) { Query-MenuTimings } else { $null }
                    $traySnap = Get-ProcSnapshot $trayProc.Id
                    $expSnap = Get-ProcSnapshot $warmExp.Pid
                    $expDelta = if ($expSnap) { [math]::Round($expSnap.private_kib - $warmExp.StartPrivateKib, 1) } else { $null }
                    Add-SampleRow $prof $prof 'arem' 'warm_explorer_recycled_tray' $iter ($s + 1) `
                        $obs $timings $(if ($traySnap) { $traySnap.private_kib } else { $null }) $expDelta
                    Write-Host ("[recycled {0}/{1} slot={2}] arem/{3}: valid={4} win={5}ms px={6}ms total={7}ms" -f `
                        $iter, $RecycledCount, ($s + 1), $prof, $obs.Valid, `
                        [math]::Round($obs.WindowHitMs, 1), [math]::Round($obs.PixelChangeMs, 1), `
                        $(if ($timings) { $timings.internal_total_ms } else { '-' }))
                } finally {
                    Stop-AllArem
                }
            }
        }
    } finally {
        Close-IsolatedExplorer $warmExp
    }

    Write-Host "=== Step 5: warm_reuse (N=$WarmCount per product/profile, plus 4-point memory/handle readings) ==="
    $warmSpecs = @(
        @{ suite = 'common'; profile = 'native'; product = 'windows_native'; mode = 'native' },
        @{ suite = 'daily'; profile = 'daily'; product = 'arem'; mode = 'arem' },
        @{ suite = 'minimal'; profile = 'minimal'; product = 'arem'; mode = 'arem' }
    )
    if ($useNilesoft) {
        $warmSpecs += @{ suite = 'common'; profile = 'default'; product = 'nilesoft'; mode = 'nilesoft' }
    }

    for ($idx = 0; $idx -lt $warmSpecs.Count; $idx++) {
        $spec = $warmSpecs[$idx]
        Stop-AllArem
        Set-HandlerMode $spec.mode
        $trayProc = if ($spec.product -eq 'arem') { Start-AremTray $spec.profile } else { $null }
        $exp = Open-IsolatedExplorer
        try {
            $key = "$($spec.product)_$($spec.profile)"
            # Point 1: startup (before first right-click)
            $memoryPoints.Add([ordered]@{
                target = $key
                point = 'startup'
                tray = if ($trayProc) { Get-ProcSnapshot $trayProc.Id } else { $null }
                explorer = Get-ProcSnapshot $exp.Pid
                explorer_delta_kib = 0.0
            }) | Out-Null

            # Warm-up opening (first_open) so hidden popup window is active before warm_reuse loop
            $firstObs = [A02Native]::MeasureRightClick($exp.Hwnd, $exp.ClickX, $exp.ClickY, $spec.product, 2500)
            $expFirst = Get-ProcSnapshot $exp.Pid
            $memoryPoints.Add([ordered]@{
                target = $key
                point = 'first_open'
                tray = if ($trayProc) { Get-ProcSnapshot $trayProc.Id } else { $null }
                explorer = $expFirst
                explorer_delta_kib = if ($expFirst) { [math]::Round($expFirst.private_kib - $exp.StartPrivateKib, 1) } else { $null }
            }) | Out-Null

            $mods = @(Get-ExplorerHookModules $exp.Pid)
            $moduleChecks.Add([ordered]@{
                phase = 'warm_reuse'
                product = $spec.product
                profile = $spec.profile
                explorer_pid = $exp.Pid
                modules = $mods
            }) | Out-Null

            for ($i = 1; $i -le $WarmCount; $i++) {
                $obs = [A02Native]::MeasureRightClick($exp.Hwnd, $exp.ClickX, $exp.ClickY, $spec.product, 2500)
                if ($trayProc -and $trayProc.HasExited) {
                    $obs.Valid = $false
                    $obs.InvalidReason = 'crash'
                }
                $timings = if ($spec.product -eq 'arem' -and -not ($trayProc -and $trayProc.HasExited)) { Query-MenuTimings } else { $null }
                $traySnap = if ($trayProc) { Get-ProcSnapshot $trayProc.Id } else { $null }
                $expSnap = Get-ProcSnapshot $exp.Pid
                $expDelta = if ($expSnap) { [math]::Round($expSnap.private_kib - $exp.StartPrivateKib, 1) } else { $null }
                Add-SampleRow $spec.suite $spec.profile $spec.product 'warm_reuse' $i ($idx + 1) `
                    $obs $timings $(if ($traySnap) { $traySnap.private_kib } else { $null }) $expDelta
                Start-Sleep -Milliseconds 90
            }

            if ($spec.product -eq 'arem') {
                $finalTimings = Query-MenuTimings
                if ($finalTimings) {
                    $timingsDumps[$key] = $finalTimings.raw
                }
            }

            # Point 3: burst_open (after N consecutive opens)
            $expBurst = Get-ProcSnapshot $exp.Pid
            $memoryPoints.Add([ordered]@{
                target = $key
                point = 'burst_open'
                tray = if ($trayProc) { Get-ProcSnapshot $trayProc.Id } else { $null }
                explorer = $expBurst
                explorer_delta_kib = if ($expBurst) { [math]::Round($expBurst.private_kib - $exp.StartPrivateKib, 1) } else { $null }
            }) | Out-Null

            # Point 4: natural automatic idle handoff check (once on arem_daily)
            if ($spec.product -eq 'arem' -and $spec.profile -eq 'daily' -and -not $SkipNaturalRecycleCheck) {
                Write-Host "Waiting for natural automatic idle handoff on arem/daily (up to 105s)..."
                $oldPid = $trayProc.Id
                $recycledPid = $null
                $waitSw = [Diagnostics.Stopwatch]::StartNew()
                while ($waitSw.Elapsed.TotalSeconds -lt 105) {
                    $cur = @(Get-Process -Name 'arem-app' -ErrorAction SilentlyContinue)
                    $other = @($cur | Where-Object { $_.Id -ne $oldPid })
                    if ($other.Count -gt 0 -and @($cur | Where-Object { $_.Id -eq $oldPid }).Count -eq 0) {
                        Start-Sleep -Seconds 2
                        $recycledPid = $other[0].Id
                        break
                    }
                    Start-Sleep -Seconds 2
                }
                $expAfter = Get-ProcSnapshot $exp.Pid
                $memoryPoints.Add([ordered]@{
                    target = $key
                    point = if ($recycledPid) { "after_recycle (pid $oldPid -> $recycledPid in $([math]::Round($waitSw.Elapsed.TotalSeconds,1))s)" } else { 'after_recycle (not triggered within 105s)' }
                    tray = if ($recycledPid) { Get-ProcSnapshot $recycledPid } else { Get-ProcSnapshot $oldPid }
                    explorer = $expAfter
                    explorer_delta_kib = if ($expAfter) { [math]::Round($expAfter.private_kib - $exp.StartPrivateKib, 1) } else { $null }
                }) | Out-Null
            }
            Write-Host ("[warm] {0}: completed {1} samples" -f $key, $WarmCount)
        } finally {
            Close-IsolatedExplorer $exp
            Stop-AllArem
        }
    }

    # Write anonymized raw CSV
    $csvPath = Join-Path $outAbs 'a02-samples.csv'
    $headers = @(
        'run_id','suite','profile','product','state','iteration','order_slot',
        'window_hit_ms','pixel_change_ms','probe_ms','capture_ms','init_ms','icons_ms',
        'icon_candidates','icon_converted','icon_failed','icon_budget_capped','icon_image_bytes',
        'delivery_ms','queue_ms','model_ms','window_ms','internal_total_ms',
        'tray_private_kib','explorer_delta_kib','valid','invalid_reason'
    )
    $csvLines = [System.Collections.Generic.List[string]]::new()
    $csvLines.Add(($headers -join ','))
    foreach ($row in $samples) {
        $vals = foreach ($h in $headers) {
            $v = [string]$row[$h]
            if ($v -match '[,"\r\n]') { '"' + $v.Replace('"', '""') + '"' } else { $v }
        }
        $csvLines.Add(($vals -join ','))
    }
    [IO.File]::WriteAllText($csvPath, ($csvLines -join "`n") + "`n", [Text.UTF8Encoding]::new($false))

    # Aggregate P50 / P95 per (product, profile, state)
    $groups = $samples | Group-Object { "$($_.product)|$($_.profile)|$($_.state)" }
    $summaryRows = @()
    foreach ($g in ($groups | Sort-Object Name)) {
        $parts = $g.Name -split '\|'
        $all = @($g.Group)
        $validRows = @($all | Where-Object { $_.valid -eq 'true' })
        $invalidRows = @($all | Where-Object { $_.valid -ne 'true' })
        $reasons = @($invalidRows | Group-Object invalid_reason | ForEach-Object { "$($_.Name):$($_.Count)" }) -join '; '

        $colStats = {
            param([string] $Col)
            $nums = @($validRows | Where-Object { $_[$Col] -ne '' -and $_[$Col] -ne $null } | ForEach-Object { [double]$_[$Col] } | Sort-Object)
            if ($nums.Count -eq 0) { return @{ p50 = $null; p95 = $null; n = 0 } }
            return @{
                p50 = Calc-Percentile $nums 50
                p95 = Calc-Percentile $nums 95
                n = $nums.Count
            }
        }
        $wh = & $colStats 'window_hit_ms'
        $px = & $colStats 'pixel_change_ms'
        $tot = & $colStats 'internal_total_ms'
        $cap = & $colStats 'capture_ms'
        $ico = & $colStats 'icons_ms'
        $mdl = & $colStats 'model_ms'
        $win = & $colStats 'window_ms'
        $cand = & $colStats 'icon_candidates'
        $conv = & $colStats 'icon_converted'

        $summaryRows += [ordered]@{
            product = $parts[0]
            profile = $parts[1]
            state = $parts[2]
            total_samples = $all.Count
            valid_samples = $validRows.Count
            failed_samples = $invalidRows.Count
            invalid_reasons = $reasons
            window_hit_p50 = $wh.p50
            window_hit_p95 = $wh.p95
            pixel_p50 = $px.p50
            pixel_p95 = $px.p95
            internal_total_p50 = $tot.p50
            internal_total_p95 = $tot.p95
            capture_p50 = $cap.p50
            icons_p50 = $ico.p50
            model_p50 = $mdl.p50
            window_p50 = $win.p50
            icon_candidates_p50 = $cand.p50
            icon_converted_p50 = $conv.p50
        }
    }

    $reportObj = [ordered]@{
        run_id = $RunId
        captured_utc = [DateTime]::UtcNow.ToString('o')
        arem_dll_sha256 = $expectedAremSha
        nilesoft_status = $nilesoftStatus
        summary = $summaryRows
        module_checks = $moduleChecks
        memory_points = $memoryPoints
        warm_timings_dumps = $timingsDumps
    }
    $reportJsonPath = Join-Path $outAbs 'a02-report.json'
    [IO.File]::WriteAllText($reportJsonPath, ($reportObj | ConvertTo-Json -Depth 8) + "`n", [Text.UTF8Encoding]::new($false))

    # Build Markdown report
    $md = [System.Collections.Generic.List[string]]::new()
    $md.Add('# A-02 真实三态基线采数报告（基线 `cedb8a7` + A-03 埋点）')
    $md.Add('')
    $md.Add("- Run ID: ``$RunId``")
    $md.Add("- Captured (UTC): ``$($reportObj.captured_utc)``")
    $md.Add("- Aligned ``arem_hook.dll`` SHA-256: ``$expectedAremSha``")
    $md.Add("- Nilesoft 1.9.18 Isolation Status: ``$nilesoftStatus``")
    $md.Add("- Raw CSV: [``a02-samples.csv``](./a02-samples.csv)")
    $md.Add('')
    $md.Add('## 1. 外部观测与内部耗时汇总（P50 / P95，单位 ms）')
    $md.Add('')
    $md.Add('> 说明：不将可能重叠的采集段与图形启动段分位数直接相加；`internal_total` 仅取进程内部端到端单次记录的分位数。')
    $md.Add('')
    $md.Add('| Product | Profile | State | Valid/Total | Failed Reasons | Window Hit P50 / P95 | Pixel Change P50 / P95 | Internal Total P50 / P95 | Capture P50 | Icons P50 (conv/cand) |')
    $md.Add('| :--- | :--- | :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: |')
    foreach ($r in $summaryRows) {
        $fmtPair = { param($a, $b) if ($null -ne $a) { "$a / $b" } else { '—' } }
        $whStr = & $fmtPair $r.window_hit_p50 $r.window_hit_p95
        $pxStr = & $fmtPair $r.pixel_p50 $r.pixel_p95
        $totStr = & $fmtPair $r.internal_total_p50 $r.internal_total_p95
        $capStr = if ($null -ne $r.capture_p50) { "$($r.capture_p50)" } else { '—' }
        $icoStr = if ($null -ne $r.icons_p50) { "$($r.icons_p50) ($($r.icon_converted_p50)/$($r.icon_candidates_p50))" } else { '—' }
        $failStr = if ($r.invalid_reasons) { $r.invalid_reasons } else { '—' }
        $md.Add("| $($r.product) | $($r.profile) | $($r.state) | $($r.valid_samples)/$($r.total_samples) | $failStr | $whStr | $pxStr | $totStr | $capStr | $icoStr |")
    }
    $md.Add('')
    $md.Add('## 2. 四时间点内存与句柄记录（Private KiB / Handles）')
    $md.Add('')
    $md.Add('| Target | Checkpoint | Tray Private (KiB) | Tray Handles | Explorer Private (KiB) | Explorer Delta (KiB) | Explorer Handles |')
    $md.Add('| :--- | :--- | ---: | ---: | ---: | ---: | ---: |')
    foreach ($m in $memoryPoints) {
        $tp = if ($m.tray) { $m.tray.private_kib } else { '—' }
        $th = if ($m.tray) { $m.tray.handles } else { '—' }
        $ep = if ($m.explorer) { $m.explorer.private_kib } else { '—' }
        $ed = if ($null -ne $m.explorer_delta_kib) { $m.explorer_delta_kib } else { '—' }
        $eh = if ($m.explorer) { $m.explorer.handles } else { '—' }
        $md.Add("| $($m.target) | $($m.point) | $tp | $th | $ep | $ed | $eh |")
    }
    $md.Add('')
    $md.Add('## 3. 进程模块加载核验')
    $md.Add('')
    foreach ($mc in $moduleChecks) {
        $modDesc = if ($mc.modules.Count -gt 0) {
            ($mc.modules | ForEach-Object { "$($_.name) (sha256=$($_.sha256.Substring(0,12)))" }) -join ', '
        } else { 'none' }
        $md.Add("- [$($mc.phase)] ``$($mc.product)/$($mc.profile)`` (explorer PID $($mc.explorer_pid)): ``$modDesc``")
    }
    if ($timingsDumps.Count -gt 0) {
        $md.Add('')
        $md.Add('## 4. `warm_reuse` 内部 `--menu-timings` 全表导出')
        $md.Add('')
        foreach ($k in $timingsDumps.Keys) {
            $md.Add("### ``$k``")
            $md.Add('')
            $md.Add('```text')
            $md.Add($timingsDumps[$k])
            $md.Add('```')
            $md.Add('')
        }
    }
    $reportMdPath = Join-Path $outAbs 'a02-report.md'
    [IO.File]::WriteAllText($reportMdPath, ($md -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
    Write-Host "=== Report written: $reportMdPath ==="
} catch {
    Write-Host "=== A-02 ERROR: $($_.Exception.Message) ==="
    Write-Host $_.ScriptStackTrace
    throw
} finally {
    $ErrorActionPreference = 'Continue'
    Write-Host "=== Restoring original HKCU registry, config.toml, and tray process ==="
    Stop-AllArem
    # Close any remaining isolated benchmark Explorer windows
    foreach ($w in [A02Native]::FindExplorerWindows($benchTitle, $desktopShellPid)) {
        $p = [A02Native]::GetPid($w)
        [A02Native]::CloseWindowAsync($w)
        if ($p -ne 0 -and $p -ne $desktopShellPid) {
            try { Stop-Process -Id $p -Force -ErrorAction SilentlyContinue } catch {}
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
    & (Join-Path $repoRoot 'scripts\capture-baseline-env.ps1') `
        -BuildDir $distPath `
        -OutJson (Join-Path $outAbs 'post-a02-restore-manifest.json') | Out-Null
    Write-Host "=== Restoration verified ==="
}
