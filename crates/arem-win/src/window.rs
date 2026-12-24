//! Native popup styling, monitor placement, clipboard access, and action dispatch.

use std::thread;
use std::time::Duration;

use arem_core::{
    BackdropStyle, BuiltinCommand, ExecutionOutcome, ItemAction, MenuContext, default_config_path,
    execute_custom_action_with, launch_command,
};
use windows::Win32::Foundation::{
    COLORREF, ERROR_ACCESS_DENIED, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, POINT, RECT,
    RPC_E_CHANGED_MODE, SetLastError, WIN32_ERROR,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWINDOWATTRIBUTE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromRect,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, FLASHW_STOP, FLASHWINFO, FlashWindowEx, GWL_EXSTYLE, GetCursorPos,
    GetSystemMetrics, GetWindowLongPtrW, HWND_MESSAGE, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN,
    SW_HIDE, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows_core::{BOOL, Error, HRESULT, PCWSTR, s, w};

use crate::{
    OwnedWindow, WinError, restart_explorer, toggle_file_extensions, toggle_hidden_files, wide,
};

// MARGINS and the generated DwmExtendFrameIntoClientArea binding require Win32_UI_Controls.
#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

windows_core::link!("dwmapi.dll" "system" fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const Margins) -> HRESULT);

const WCA_ACCENT_POLICY: i32 = 19;
const ACCENT_DISABLED: i32 = 0;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: i32 = 4;

#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: i32,
    data: *const AccentPolicy,
    size: usize,
}

fn set_accent_policy(hwnd: HWND, state: i32, gradient_color: u32) -> bool {
    type SetWindowCompositionAttribute =
        unsafe extern "system" fn(HWND, *const WindowCompositionAttributeData) -> BOOL;
    let Ok(user32) = (unsafe { GetModuleHandleW(w!("user32.dll")) }) else {
        return false;
    };
    let Some(address) = (unsafe { GetProcAddress(user32, s!("SetWindowCompositionAttribute")) })
    else {
        return false;
    };
    let set_attribute: SetWindowCompositionAttribute = unsafe { std::mem::transmute(address) };
    let policy = AccentPolicy {
        state,
        flags: 0,
        gradient_color,
        animation_id: 0,
    };
    let data = WindowCompositionAttributeData {
        attribute: WCA_ACCENT_POLICY,
        data: &policy,
        size: size_of_val(&policy),
    };
    unsafe { set_attribute(hwnd, &data) }.as_bool()
}

fn set_dwm_attribute<T>(
    hwnd: HWND,
    attribute: DWMWINDOWATTRIBUTE,
    value: &T,
) -> windows_core::Result<()> {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (value as *const T).cast(),
            size_of_val(value) as u32,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopupWindowAppearance {
    pub backdrop: BackdropStyle,
    pub corner_radius: u8,
    pub shadow: bool,
    pub dark_mode: bool,
    /// Optional `0x00RRGGBB` border color painted natively by DWM (`DWMWA_BORDER_COLOR`).
    pub border_rgb: Option<u32>,
}

impl PopupWindowAppearance {
    /// Windows provides square, small and standard corners. Normalize legacy slider values.
    pub fn radius(value: f32) -> u8 {
        if value <= 0.0 {
            0
        } else if value < 6.0 {
            4
        } else {
            8
        }
    }

    /// With DWM rounding disabled the OS no longer draws the exterior halo.
    /// Apply an explicit clip at the final size, including reused and DPI-resized windows.
    pub fn clip_shadowless(self, hwnd_raw: isize) {
        if self.shadow || self.corner_radius == 0 {
            return;
        }
        use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
        use windows::Win32::UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::GetWindowRect};
        let hwnd = HWND(hwnd_raw as _);
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return;
        }
        let diameter =
            i32::from(self.corner_radius) * 2 * unsafe { GetDpiForWindow(hwnd) } as i32 / 96;
        let region = unsafe {
            CreateRoundRectRgn(
                0,
                0,
                rect.right - rect.left + 1,
                rect.bottom - rect.top + 1,
                diameter,
                diameter,
            )
        };
        // SetWindowRgn transfers ownership only on success.
        if !region.is_invalid() && unsafe { SetWindowRgn(hwnd, Some(region), true) } == 0 {
            let _ = unsafe { DeleteObject(region.into()) };
        }
    }

    fn border_colorref(self) -> COLORREF {
        rgb_to_colorref(self.border_rgb.unwrap_or(if self.dark_mode {
            0x0046_4646
        } else {
            0x00CF_CFCF
        }))
    }
}

pub fn apply_popup_window_appearance(
    hwnd_raw: isize,
    appearance: PopupWindowAppearance,
) -> Result<(), WinError> {
    let hwnd = HWND(hwnd_raw as _);
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let styles = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as isize;
    if styles == 0 {
        unsafe { GetLastError() }.ok()?;
    }
    let updated = styles | (WS_EX_TOOLWINDOW | WS_EX_TOPMOST).0 as isize;
    if updated != styles {
        unsafe { SetLastError(WIN32_ERROR(0)) };
        if unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated as _) } == 0 {
            unsafe { GetLastError() }.ok()?;
        }
    }
    // Reused flyouts can move from one side of the root to the other. Avoid
    // a compositor animation showing their old surface at the new position.
    let _ = set_dwm_attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &BOOL(1));
    use windows::Win32::Graphics::Dwm::{
        DWMNCRP_DISABLED, DWMNCRP_USEWINDOWSTYLE, DWMWA_NCRENDERING_POLICY, DWMWCP_ROUNDSMALL,
    };
    let policy = if appearance.shadow {
        DWMNCRP_USEWINDOWSTYLE
    } else {
        DWMNCRP_DISABLED
    };
    let _ = set_dwm_attribute(hwnd, DWMWA_NCRENDERING_POLICY, &policy);
    let corners = match (appearance.shadow, appearance.corner_radius) {
        (false, _) | (_, 0) => DWMWCP_DONOTROUND,
        (_, 1..=5) => DWMWCP_ROUNDSMALL,
        _ => DWMWCP_ROUND,
    };
    if appearance.shadow || appearance.corner_radius == 0 {
        let _ = unsafe { windows::Win32::Graphics::Gdi::SetWindowRgn(hwnd, None, false) };
    }
    let corners_result = set_dwm_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners);
    let border_result = set_dwm_attribute(hwnd, DWMWA_BORDER_COLOR, &appearance.border_colorref());
    let dark_mode_result = set_dwm_attribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &BOOL::from(appearance.dark_mode),
    );
    let backdrop_result = apply_popup_backdrop(hwnd, appearance.backdrop);
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    }?;
    corners_result?;
    border_result?;
    dark_mode_result?;
    backdrop_result?;
    Ok(())
}

pub fn apply_popup_window_style(
    hwnd_raw: isize,
    backdrop: BackdropStyle,
    rounded: bool,
) -> Result<(), WinError> {
    apply_popup_window_appearance(
        hwnd_raw,
        PopupWindowAppearance {
            backdrop,
            corner_radius: if rounded { 8 } else { 0 },
            shadow: true,
            dark_mode: true,
            border_rgb: None,
        },
    )
}

fn rgb_to_colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0x00FF_0000) >> 16) | (rgb & 0x0000_FF00) | ((rgb & 0xFF) << 16))
}

fn apply_popup_backdrop(hwnd: HWND, backdrop: BackdropStyle) -> windows_core::Result<()> {
    let (inset, material) = match backdrop {
        BackdropStyle::Acrylic => {
            let backdrop_result = set_dwm_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_NONE);
            let frame_result = extend_popup_frame(hwnd, 0);
            // The accent keeps blur active on inactive submenus. GPUI supplies the surface tint.
            if set_accent_policy(hwnd, ACCENT_ENABLE_ACRYLICBLURBEHIND, 0x0100_0000) {
                return frame_result.and(backdrop_result);
            }
            (-1, DWMSBT_TRANSIENTWINDOW)
        }
        BackdropStyle::Mica => (-1, DWMSBT_MAINWINDOW),
        BackdropStyle::Transparent => (-1, DWMSBT_NONE),
        BackdropStyle::Solid => (0, DWMSBT_NONE),
    };
    if backdrop != BackdropStyle::Acrylic {
        set_accent_policy(hwnd, ACCENT_DISABLED, 0);
    }
    let frame_result = extend_popup_frame(hwnd, inset);
    let backdrop_result = set_dwm_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &material);
    frame_result.and(backdrop_result)
}

fn extend_popup_frame(hwnd: HWND, inset: i32) -> windows_core::Result<()> {
    let margins = Margins {
        left: inset,
        right: inset,
        top: inset,
        bottom: inset,
    };
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) }.ok()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale_factor: f32,
}

/// Converts logical dimensions to physical pixels and places the popup inside the work area.
pub fn clamp_popup_rect(
    cursor_x: i32,
    cursor_y: i32,
    width_logical: f32,
    height_logical: f32,
) -> PopupPlacement {
    let point = POINT {
        x: cursor_x,
        y: cursor_y,
    };
    let (work_area, scale_factor) = monitor_work_area(point);
    place_in_work_area(
        point,
        width_logical,
        height_logical,
        work_area,
        scale_factor,
    )
}

pub(crate) fn monitor_work_area(point: POINT) -> (RECT, f32) {
    work_area_for_monitor(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
}

/// The suggested DPI rectangle can straddle a seam. Pick the monitor with
/// the largest intersection instead of the one under its upper-left pixel.
pub(crate) fn suggested_work_area(rect: RECT) -> RECT {
    work_area_for_monitor(unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) }).0
}

fn work_area_for_monitor(monitor: HMONITOR) -> (RECT, f32) {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool()
        || info.rcWork.right <= info.rcWork.left
        || info.rcWork.bottom <= info.rcWork.top
    {
        let width = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
        let height = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
        return (
            RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            },
            1.0,
        );
    }
    let (mut dpi_x, mut dpi_y) = (96, 96);
    let scale = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x > 0
    {
        dpi_x as f32 / 96.0
    } else {
        1.0
    };
    (info.rcWork, scale)
}

pub(crate) fn place_in_work_area(
    point: POINT,
    width: f32,
    height: f32,
    work: RECT,
    scale: f32,
) -> PopupPlacement {
    let max_width = work.right.saturating_sub(work.left).max(1);
    let max_height = work.bottom.saturating_sub(work.top).max(1);
    let width = ((width * scale).round() as i32).clamp(1, max_width);
    let height = ((height * scale).round() as i32).clamp(1, max_height);
    PopupPlacement {
        x: point
            .x
            .clamp(work.left, work.left.saturating_add(max_width - width)),
        y: point
            .y
            .clamp(work.top, work.top.saturating_add(max_height - height)),
        width,
        height,
        scale_factor: scale,
    }
}

/// Request keyboard activation for a menu without flashing its frame if Explorer
/// retains the foreground lock. On a borderless popup the attention flash shows
/// up as a pulsing DWM shadow even while only the hovered row is changing.
pub fn request_popup_foreground(hwnd: HWND) {
    if !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
        let stop = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_STOP,
            ..Default::default()
        };
        let _ = unsafe { FlashWindowEx(&stop) };
    }
}

/// Position an adjacent panel in physical pixels, continuing leftward when space permits.
pub fn cascade_position(
    root: RECT,
    work: RECT,
    row_y: i32,
    width: i32,
    height: i32,
    gap: i32,
    prefer_left: bool,
) -> (i32, i32) {
    let right = root.right + gap;
    let left = root.left - gap - width;
    let x = if prefer_left && left >= work.left {
        left
    } else if right + width <= work.right || work.right - root.right > root.left - work.left {
        right
    } else {
        left
    };
    (
        x.clamp(work.left, (work.right - width).max(work.left)),
        (root.top + row_y).clamp(work.top, (work.bottom - height).max(work.top)),
    )
}

pub fn move_and_show_popup(
    hwnd_raw: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<(), WinError> {
    if width <= 0 || height <= 0 {
        return Err(WinError::InvalidInput("popup dimensions must be positive"));
    }
    unsafe {
        SetWindowPos(
            HWND(hwnd_raw as _),
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_SHOWWINDOW,
        )
    }?;
    Ok(())
}

pub fn hide_window(hwnd_raw: isize) {
    let _ = unsafe { ShowWindow(HWND(hwnd_raw as _), SW_HIDE) };
}

struct Clipboard;

impl Clipboard {
    fn open(owner: Option<HWND>) -> Result<Self, WinError> {
        for attempt in 0..5 {
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Self),
                Err(err) if attempt < 4 && err.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => return Err(err.into()),
            }
        }
        Err(WinError::Unavailable("clipboard is busy"))
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct ClipboardMemory(HGLOBAL);

impl Drop for ClipboardMemory {
    fn drop(&mut self) {
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

pub fn set_clipboard_text(text: &str) -> Result<(), WinError> {
    let utf16 = wide(text)?;
    let memory =
        ClipboardMemory(unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(utf16.as_slice())) }?);
    let data = unsafe { GlobalLock(memory.0) }.cast::<u16>();
    if data.is_null() {
        return Err(Error::from_thread().into());
    }
    // GlobalAlloc returned enough storage for the complete, NUL-terminated buffer.
    unsafe { std::ptr::copy_nonoverlapping(utf16.as_ptr(), data, utf16.len()) };
    let _ = unsafe { GlobalUnlock(memory.0) };

    let owner = OwnedWindow(unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }?);
    let _clipboard = Clipboard::open(Some(owner.0))?;
    unsafe { EmptyClipboard() }?;
    unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0.0))) }?;
    std::mem::forget(memory); // Ownership transferred to the clipboard.
    Ok(())
}

pub fn get_clipboard_text() -> Option<String> {
    let _clipboard = Clipboard::open(None).ok()?;
    let memory = HGLOBAL(
        unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }
            .ok()?
            .0,
    );
    let units = unsafe { GlobalSize(memory) } / size_of::<u16>();
    if units == 0 || units > isize::MAX as usize / size_of::<u16>() {
        return None;
    }
    let data = unsafe { GlobalLock(memory) }.cast::<u16>();
    if data.is_null() {
        return None;
    }
    let value = {
        // The clipboard stays open and this movable buffer stays locked while reading it.
        let utf16 = unsafe { std::slice::from_raw_parts(data, units) };
        utf16
            .iter()
            .position(|unit| *unit == 0)
            .map(|end| String::from_utf16_lossy(&utf16[..end]))
    };
    let _ = unsafe { GlobalUnlock(memory) };
    value
}

struct Sta;

impl Sta {
    fn enter() -> windows_core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Sta {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn shell_execute(
    target: &str,
    args: &str,
    working_dir: Option<&str>,
    admin: bool,
    hidden: bool,
) -> Result<(), WinError> {
    if target.trim().is_empty() {
        return Err(WinError::InvalidInput("the shell target is empty"));
    }
    let target = wide(target)?;
    let args = (!args.is_empty()).then(|| wide(args)).transpose()?;
    let working_dir = working_dir.map(wide).transpose()?;
    let execute = || -> Result<(), WinError> {
        let _sta = Sta::enter()?;
        let verb = if admin { w!("runas") } else { w!("open") };
        let result = unsafe {
            ShellExecuteW(
                None,
                verb,
                PCWSTR(target.as_ptr()),
                optional_pcwstr(args.as_deref()),
                optional_pcwstr(working_dir.as_deref()),
                if hidden { SW_HIDE } else { SW_SHOWNORMAL },
            )
        }
        .0 as isize;
        if result <= 32 {
            Err(WinError::ShellExecute(result))
        } else {
            Ok(())
        }
    };
    match execute() {
        Err(WinError::Windows(error)) if error.code() == RPC_E_CHANGED_MODE => {
            thread::scope(|scope| {
                thread::Builder::new()
                    .name("arem-shell-execute".into())
                    .spawn_scoped(scope, execute)?
                    .join()
                    .map_err(|_| WinError::Unavailable("the shell execution thread stopped"))?
            })
        }
        result => result,
    }
}

fn optional_pcwstr(value: Option<&[u16]>) -> PCWSTR {
    value.map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierState {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
}

pub fn modifier_key_state() -> ModifierState {
    fn down(key: VIRTUAL_KEY) -> bool {
        (unsafe { GetAsyncKeyState(i32::from(key.0)) }) < 0
    }
    ModifierState {
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
}

/// Dispatches desktop actions and returns their outcome. Studio and config reload requests
/// are returned to the host, which owns the studio window and the live configuration.
pub fn execute_action_windows(
    action: &ItemAction,
    ctx: &MenuContext,
) -> Result<ExecutionOutcome, WinError> {
    let uses_clipboard = match action {
        ItemAction::Launch {
            program,
            args,
            working_dir,
            ..
        } => {
            program.contains("@clipboard")
                || args.iter().any(|arg| arg.contains("@clipboard"))
                || working_dir
                    .as_deref()
                    .is_some_and(|dir| dir.contains("@clipboard"))
        }
        ItemAction::CopyText { template } => template.contains("@clipboard"),
        ItemAction::OpenUrl { url } => url.contains("@clipboard"),
        ItemAction::ShellCommand { script, .. } => script.contains("@clipboard"),
        ItemAction::Builtin { .. }
        | ItemAction::BrowseFolder { .. }
        | ItemAction::CreateFile { .. }
        | ItemAction::CreateFolder { .. } => false,
    };
    let clipboard = uses_clipboard.then(get_clipboard_text).flatten();
    let outcome = execute_custom_action_with(
        action,
        ctx,
        clipboard.as_deref(),
        |plan| -> Result<(), WinError> {
            if plan.admin {
                shell_execute(
                    &plan.program,
                    &plan.windows_parameters(),
                    plan.working_dir.as_deref(),
                    true,
                    plan.hidden,
                )?;
            } else {
                launch_command(plan)?;
            }
            Ok(())
        },
    )?;

    match &outcome {
        ExecutionOutcome::FolderRequested(path) => {
            let dir = std::path::Path::new(path);
            if !dir.is_absolute() || !dir.is_dir() {
                return Err(WinError::InvalidInput("Folder is unavailable"));
            }
            shell_execute(path, "", None, false, false)?;
        }
        ExecutionOutcome::CreateRequested(request) => {
            crate::create::create(request)?;
        }
        ExecutionOutcome::CopyRequested(text) => set_clipboard_text(text)?,
        ExecutionOutcome::OpenUrlRequested(url) => {
            let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
            if scheme.len() < 2
                || !scheme.as_bytes()[0].is_ascii_alphabetic()
                || !scheme
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
            {
                return Err(WinError::InvalidInput("a URL with a scheme is required"));
            }
            shell_execute(url, "", None, false, false)?;
        }
        ExecutionOutcome::BuiltinRequested(BuiltinCommand::ToggleHiddenFiles) => {
            toggle_hidden_files()?;
        }
        ExecutionOutcome::BuiltinRequested(BuiltinCommand::ToggleFileExtensions) => {
            toggle_file_extensions()?;
        }
        ExecutionOutcome::BuiltinRequested(BuiltinCommand::RestartExplorer) => restart_explorer()?,
        ExecutionOutcome::BuiltinRequested(BuiltinCommand::OpenConfigDir) => {
            let config = default_config_path();
            let dir = config.parent().ok_or(WinError::Unavailable(
                "configuration directory is unavailable",
            ))?;
            std::fs::create_dir_all(dir)?;
            let dir = dir.to_str().ok_or(WinError::Unavailable(
                "configuration directory is not valid Unicode",
            ))?;
            shell_execute(dir, "", None, false, false)?;
        }
        ExecutionOutcome::BuiltinRequested(command) => {
            if let Some(window) = crate::taskbar::WindowCommand::from_builtin(*command) {
                window.run()?;
            } else {
                crate::file_tools::execute(ctx, *command)?;
            }
        }
        _ => {}
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DwmGetWindowAttribute,
    };
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_NOREDIRECTIONBITMAP, WS_POPUP};

    fn get_dwm_attribute<T: Default>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE) -> T {
        let mut applied = T::default();
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                attribute,
                (&raw mut applied).cast(),
                size_of_val(&applied) as u32,
            )
            .unwrap_or_else(|error| panic!("DwmGetWindowAttribute({attribute:?}): {error}"));
        }
        applied
    }

    #[test]
    fn converts_rgb_to_colorref() {
        assert_eq!(rgb_to_colorref(0x0012_3456), COLORREF(0x0056_3412));
        assert_eq!(rgb_to_colorref(0xFFFF_FFFE), COLORREF(0x00FE_FFFF));
    }

    #[test]
    fn applies_backdrops_to_a_native_popup_and_keeps_its_composition_style() {
        let window = OwnedWindow(unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                32,
                32,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        });
        let hwnd = window.0;
        if let Err(error) = set_dwm_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_NONE) {
            eprintln!("The system backdrop attribute is unavailable for this window ({error}).");
            return;
        }

        let acrylic_material =
            if set_accent_policy(hwnd, ACCENT_ENABLE_ACRYLICBLURBEHIND, 0x0100_0000) {
                DWMSBT_NONE
            } else {
                DWMSBT_TRANSIENTWINDOW
            };
        for (backdrop, material, rounded, dark_mode, border_rgb, border) in [
            (
                BackdropStyle::Mica,
                DWMSBT_MAINWINDOW,
                false,
                true,
                None,
                0x0046_4646,
            ),
            (
                BackdropStyle::Acrylic,
                acrylic_material,
                true,
                true,
                None,
                0x0046_4646,
            ),
            (
                BackdropStyle::Transparent,
                DWMSBT_NONE,
                false,
                false,
                Some(0x0012_3456),
                0x0056_3412,
            ),
            (
                BackdropStyle::Solid,
                DWMSBT_NONE,
                true,
                false,
                None,
                0x00CF_CFCF,
            ),
        ] {
            let appearance = PopupWindowAppearance {
                backdrop,
                corner_radius: if rounded { 8 } else { 0 },
                shadow: true,
                dark_mode,
                border_rgb,
            };
            // DwmGetWindowAttribute does not expose the border color. Check the input and the set result.
            assert_eq!(
                appearance.border_colorref(),
                COLORREF(border),
                "{backdrop:?}"
            );
            apply_popup_window_appearance(hwnd.0 as isize, appearance).unwrap();
            assert_eq!(
                get_dwm_attribute::<DWM_SYSTEMBACKDROP_TYPE>(hwnd, DWMWA_SYSTEMBACKDROP_TYPE),
                material,
                "{backdrop:?}"
            );
            assert_eq!(
                get_dwm_attribute::<DWM_WINDOW_CORNER_PREFERENCE>(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE
                ),
                if rounded {
                    DWMWCP_ROUND
                } else {
                    DWMWCP_DONOTROUND
                },
                "{backdrop:?}"
            );
            assert_eq!(
                get_dwm_attribute::<BOOL>(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE),
                BOOL::from(dark_mode),
                "{backdrop:?}"
            );
            let expected = (WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST).0;
            let styles = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            assert_eq!(styles & expected, expected);
        }
        use windows::Win32::Graphics::Dwm::DWMWCP_ROUNDSMALL;
        use windows::Win32::Graphics::Gdi::PtInRegion;
        use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, GetWindowRgn};
        let mut style = PopupWindowAppearance {
            backdrop: BackdropStyle::Solid,
            corner_radius: 4,
            shadow: false,
            dark_mode: true,
            border_rgb: None,
        };
        apply_popup_window_appearance(hwnd.0 as isize, style).unwrap();
        style.clip_shadowless(hwnd.0 as isize);
        let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        assert_ne!(unsafe { GetWindowRgn(hwnd, region) }.0, 0);
        assert!(!unsafe { PtInRegion(region, 0, 0) }.as_bool());
        assert!(unsafe { PtInRegion(region, 16, 16) }.as_bool());
        style.shadow = true;
        apply_popup_window_appearance(hwnd.0 as isize, style).unwrap();
        assert_eq!(unsafe { GetWindowRgn(hwnd, region) }.0, 0);
        let _ = unsafe { DeleteObject(region.into()) };
        assert_eq!(
            get_dwm_attribute::<DWM_WINDOW_CORNER_PREFERENCE>(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE),
            DWMWCP_ROUNDSMALL
        );
    }

    #[test]
    fn places_popup_on_the_live_monitor_at_the_cursor() {
        let (x, y) = cursor_pos();
        let _modifiers: ModifierState = modifier_key_state();
        let (work, scale) = monitor_work_area(POINT { x, y });
        let popup = clamp_popup_rect(x, y, 420.0, 520.0);
        assert_eq!(popup.scale_factor, scale);
        assert!(popup.scale_factor > 0.0);
        assert!(popup.width > 0 && popup.height > 0);
        assert!(popup.x >= work.left && popup.y >= work.top);
        assert!(popup.x + popup.width <= work.right);
        assert!(popup.y + popup.height <= work.bottom);
    }

    #[test]
    fn clamps_scaled_dimensions_on_a_monitor_with_negative_coordinates() {
        let work = RECT {
            left: -1600,
            top: -300,
            right: 0,
            bottom: 560,
        };
        let popup = place_in_work_area(POINT { x: -30, y: 550 }, 320.0, 200.0, work, 1.25);
        assert_eq!(
            (popup.x, popup.y, popup.width, popup.height),
            (-400, 310, 400, 250)
        );
        let popup = place_in_work_area(POINT::default(), f32::INFINITY, f32::NAN, work, 1.5);
        assert_eq!((popup.x, popup.width, popup.height), (-1600, 1600, 1));
    }
}
