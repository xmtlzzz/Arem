//! Opt-in desktop benchmark. Run with the exact title of an Explorer test
//! folder. The observer sends no input, saves no pixels, and exits on timeout.
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
    GetPixel, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint,
};

fn title(hwnd: HWND) -> String {
    let mut buf = [0; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn class(hwnd: HWND) -> String {
    let mut buf = [0; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut id)) };
    id
}

fn root(point: POINT) -> HWND {
    unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) }
}

// One point inside the expected menu, clear of the selection highlight.
// Include layered windows. Reading the desktop DC directly can return the
// unchanged Explorer background underneath a layered popup.
fn color(point: POINT) -> Option<u32> {
    unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let memory = CreateCompatibleDC(Some(dc));
        let pixel = CreateCompatibleBitmap(dc, 1, 1);
        let previous = SelectObject(memory, pixel.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            1,
            1,
            Some(dc),
            point.x,
            point.y,
            SRCCOPY | CAPTUREBLT,
        );
        let rgb = GetPixel(memory, 0, 0).0;
        SelectObject(memory, previous);
        let _ = DeleteObject(pixel.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, dc);
        (copied.is_ok() && rgb != u32::MAX).then_some(rgb)
    }
}

fn changed(a: u32, b: u32) -> bool {
    [0, 8, 16]
        .into_iter()
        .any(|shift| ((a >> shift) & 255u32).abs_diff((b >> shift) & 255u32) >= 5)
}

fn observe(owner: HWND, point: POINT, start: Instant) {
    let sample = POINT {
        x: point.x + 126,
        y: point.y + 72,
    };
    if root(sample) != owner {
        println!("skip: choose a file farther from the window edges");
        return;
    }
    let Some(before) = color(sample) else { return };
    let mut shown = None;
    let mut popup = HWND::default();
    while start.elapsed() < Duration::from_secs(2) {
        if shown.is_none() {
            popup = root(sample);
            let mut bounds = RECT::default();
            if !popup.is_invalid()
                && popup != owner
                && unsafe { IsWindowVisible(popup) }.as_bool()
                && unsafe { GetWindowRect(popup, &mut bounds) }.is_ok()
                && bounds.right - bounds.left >= 150
                && (pid(popup) == pid(owner) || title(popup) == "Arem Menu")
            {
                shown = Some(start.elapsed());
            }
        }
        if let Some(visible) = shown
            && color(sample).is_some_and(|rgb| changed(before, rgb))
            && pid(root(sample)) == pid(popup)
        {
            let delta = start.elapsed();
            println!(
                "pid={} class={} window_ms={:.2} pixel_ms={:.2}",
                pid(popup),
                class(popup),
                visible.as_secs_f64() * 1000.,
                delta.as_secs_f64() * 1000.
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    println!("skip: no confirmed menu pixel, window={shown:?}");
}

fn main() {
    let expected = std::env::args()
        .nth(1)
        .expect("pass an Explorer test folder title");
    assert!(!expected.is_empty());
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut down = false;
    println!("Waiting for right clicks in the test folder (180 s)");
    while Instant::now() < deadline {
        let button = unsafe { GetAsyncKeyState(VK_RBUTTON.0.into()) };
        // A short click can start and finish inside one polling interval.
        if button >= 0 && (down || button & 1 != 0) {
            let start = Instant::now();
            let owner = unsafe { GetForegroundWindow() };
            let mut point = POINT::default();
            if class(owner) == "CabinetWClass"
                && title(owner) == expected
                && unsafe { GetCursorPos(&mut point) }.is_ok()
                && root(point) == owner
            {
                observe(owner, point, start);
            }
        }
        down = button < 0;
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn color_threshold_is_channel_local() {
    assert!(!changed(0x112233, 0x152637));
    assert!(changed(0x112233, 0x162233));
    assert!(changed(0x002233, 0x002210));
}
