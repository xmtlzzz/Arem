//! Lightweight custom Win32 popup window, IME/DPI/input event loop, accessibility fallback
//! eligibility check, and strictly offscreen smoke verification.

use arem_core::{MenuActionBinding, MenuView, ThemeConfig, ThemePreset};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK,
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW,
    KillTimer, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SPI_GETSCREENREADER, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    UnregisterClassW, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_DPICHANGED, WM_ERASEBKGND,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{BOOL, w};

use crate::WinError;
use crate::window::{apply_popup_window_appearance, clamp_popup_rect, monitor_work_area};

use super::layout::{dpi_scale, scale_px};
use super::render::NativeMenuRenderer;
use super::state::{MenuKey, NativeMenuState, StateOutcome};
use super::theme::{NativeMenuPalette, is_system_high_contrast};

const EDGE_SCROLL_TIMER_ID: usize = 1;
const EDGE_SCROLL_INTERVAL_MS: u32 = 30;
const WM_MOUSELEAVE: u32 = 0x02A3;
const GCS_COMPSTR: u32 = 0x0008;
const GCS_RESULTSTR: u32 = 0x0800;

type Himc = isize;

windows_core::link!("imm32.dll" "system" fn ImmGetContext(hwnd: HWND) -> Himc);
windows_core::link!("imm32.dll" "system" fn ImmReleaseContext(hwnd: HWND, himc: Himc) -> BOOL);
windows_core::link!("imm32.dll" "system" fn ImmGetCompositionStringW(
    himc: Himc,
    index: u32,
    buf: *mut core::ffi::c_void,
    buf_len: u32,
) -> i32);

/// Reason the native Win32 menu should defer to GPUI prior to showing a popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeRendererFallbackReason {
    /// A screen reader is active (`SPI_GETSCREENREADER`); GPUI + AccessKit provides full UIA.
    ScreenReaderActive,
}

/// Pre-display eligibility result consulted by B-04 before presenting the Win32 native surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeRendererSupport {
    Supported { high_contrast: bool },
    FallbackToGpui(NativeRendererFallbackReason),
}

/// Queries Windows `SPI_GETSCREENREADER` to detect active screen readers.
pub fn is_screen_reader_active() -> bool {
    let mut active = BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENREADER,
            0,
            Some((&raw mut active).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && active.as_bool()
}

/// Pre-display eligibility check for the Win32 native menu renderer.
pub fn native_renderer_support(theme: &ThemeConfig) -> NativeRendererSupport {
    native_renderer_support_with(theme, is_screen_reader_active(), is_system_high_contrast())
}

/// Deterministic variant of [`native_renderer_support`] for unit tests.
pub fn native_renderer_support_with(
    _theme: &ThemeConfig,
    screen_reader_active: bool,
    high_contrast_active: bool,
) -> NativeRendererSupport {
    if screen_reader_active {
        return NativeRendererSupport::FallbackToGpui(
            NativeRendererFallbackReason::ScreenReaderActive,
        );
    }
    NativeRendererSupport::Supported {
        high_contrast: high_contrast_active,
    }
}

/// Enables Per-Monitor-V2 DPI awareness for standalone executables (ignores if already set).
pub fn enable_per_monitor_dpi_v2() {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Lightweight custom Win32 popup window owning state, offscreen GDI renderer, and modal loop.
pub struct NativePopupWindow {
    state: NativeMenuState,
    renderer: NativeMenuRenderer,
    dpi: u32,
    anchor: POINT,
    tracking_mouse: bool,
    edge_timer_active: bool,
    high_surrogate: Option<u16>,
    result: Option<MenuActionBinding>,
    finished: bool,
}

impl NativePopupWindow {
    /// Displays the interactive popup window at `cursor` and returns the selected action binding
    /// (or `None` on cancel/outside click/disabled item).
    ///
    /// Note: Never call this from automated tests or `--smoke` checks.
    pub fn show(
        view: MenuView,
        theme: &ThemeConfig,
        cursor: (i32, i32),
    ) -> Result<Option<MenuActionBinding>, WinError> {
        enable_per_monitor_dpi_v2();
        let anchor = POINT {
            x: cursor.0,
            y: cursor.1,
        };
        let (work_px, scale) = monitor_work_area(anchor);
        let dpi = (scale * 96.0).round().max(96.0) as u32;
        let work_logical = (
            (work_px.right - work_px.left).max(1) as f32 / scale,
            (work_px.bottom - work_px.top).max(1) as f32 / scale,
        );
        let palette = NativeMenuPalette::resolve(theme, None);
        let state = NativeMenuState::new(view, palette, Some(work_logical));
        let mut renderer = NativeMenuRenderer::new();
        renderer.render(&state, dpi)?;

        let mut popup = Self {
            state,
            renderer,
            dpi,
            anchor,
            tracking_mouse: false,
            edge_timer_active: false,
            high_surrogate: None,
            result: None,
            finished: false,
        };
        popup.run_modal()?;
        Ok(popup.result)
    }

    fn run_modal(&mut self) -> Result<(), WinError> {
        struct WindowGuard {
            hwnd: HWND,
        }
        impl Drop for WindowGuard {
            fn drop(&mut self) {
                unsafe {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }

        let instance = unsafe { GetModuleHandleW(None)? };
        let class_name = w!("AremNativePopupWindow");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: instance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: class_name,
            ..Default::default()
        };
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            return Err(windows_core::Error::from_thread().into());
        }

        let (logical_w, logical_h) = self.state.layout().size;
        let placement = clamp_popup_rect(self.anchor.x, self.anchor.y, logical_w, logical_h);
        let hwnd_result = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class_name,
                w!("Arem Menu"),
                WS_POPUP,
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                None,
                None,
                Some(instance.into()),
                None,
            )
        };

        let run_result = hwnd_result.map_err(WinError::from).and_then(|hwnd| {
            let _guard = WindowGuard { hwnd };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (self as *mut Self) as isize);
            }
            let win_dpi = unsafe { GetDpiForWindow(hwnd) };
            if win_dpi >= 96 && win_dpi != self.dpi {
                self.dpi = win_dpi;
                self.renderer.render(&self.state, self.dpi)?;
            }
            let _ = apply_popup_window_appearance(
                hwnd.0 as isize,
                self.state.palette().popup_appearance(),
            );
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(Some(hwnd));
                let _ = InvalidateRect(Some(hwnd), None, false);
            }

            let mut msg = MSG::default();
            while !self.finished && unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if self.edge_timer_active {
                let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
                self.edge_timer_active = false;
            }
            Ok(())
        });

        let _ = unsafe { UnregisterClassW(class_name, Some(instance.into())) };
        run_result
    }

    fn finish(&mut self, hwnd: HWND, binding: Option<MenuActionBinding>) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.result = binding;
        if self.edge_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
            self.edge_timer_active = false;
        }
        unsafe { PostQuitMessage(0) };
    }

    fn sync_window_and_repaint(&mut self, hwnd: HWND) {
        let (lw, lh) = self.state.layout().size;
        let placement = clamp_popup_rect(self.anchor.x, self.anchor.y, lw, lh);
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        let _ = self.renderer.render(&self.state, self.dpi);
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }

    fn apply_outcome(&mut self, hwnd: HWND, outcome: StateOutcome) {
        match outcome {
            StateOutcome::None => {}
            StateOutcome::Changed | StateOutcome::RequestExpand(_) => {
                self.sync_window_and_repaint(hwnd);
            }
            StateOutcome::Activated(binding) => self.finish(hwnd, Some(binding)),
            StateOutcome::Dismissed => self.finish(hwnd, None),
        }
    }

    fn handle_message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = unsafe { BeginPaint(hwnd, &mut ps) };
                if !dc.is_invalid() {
                    if self.renderer.surface().is_none() {
                        let _ = self.renderer.render(&self.state, self.dpi);
                    }
                    if let Some(surface) = self.renderer.surface() {
                        let _ = surface.blit_to(dc);
                    }
                }
                let _ = unsafe { EndPaint(hwnd, &ps) };
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if !self.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                        self.tracking_mouse = true;
                    }
                }
                let (lx, ly) = unpack_logical_pos(lp, self.dpi);
                if self.state.on_mouse_move(lx, ly) {
                    let _ = self.renderer.render(&self.state, self.dpi);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                if self.state.edge_scroll_target(ly).is_some() {
                    if !self.edge_timer_active {
                        let _ = unsafe {
                            SetTimer(
                                Some(hwnd),
                                EDGE_SCROLL_TIMER_ID,
                                EDGE_SCROLL_INTERVAL_MS,
                                None,
                            )
                        };
                        self.edge_timer_active = true;
                    }
                } else if self.edge_timer_active {
                    let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
                    self.edge_timer_active = false;
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_mouse = false;
                if self.edge_timer_active {
                    let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
                    self.edge_timer_active = false;
                }
                if self.state.on_mouse_leave() {
                    let _ = self.renderer.render(&self.state, self.dpi);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == EDGE_SCROLL_TIMER_ID => {
                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&mut pt) }.is_ok()
                    && unsafe { ScreenToClient(hwnd, &mut pt) }.as_bool()
                {
                    let scale = dpi_scale(self.dpi);
                    let ly = pt.y as f32 / scale;
                    if self.state.step_edge_scroll(ly) {
                        let _ = self.renderer.render(&self.state, self.dpi);
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                        return Some(LRESULT(0));
                    }
                }
                let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
                self.edge_timer_active = false;
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (lx, ly) = unpack_logical_pos(lp, self.dpi);
                let outcome = self.state.on_click(lx, ly);
                self.apply_outcome(hwnd, outcome);
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                self.finish(hwnd, None);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as u16) as i16;
                let notches = f32::from(delta) / 120.0;
                if self.state.on_wheel(notches) {
                    let _ = self.renderer.render(&self.state, self.dpi);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if let Some(key) = translate_vk(VIRTUAL_KEY(wp.0 as u16)) {
                    let outcome = self.state.on_key(key);
                    self.apply_outcome(hwnd, outcome);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CHAR => {
                let unit = (wp.0 & 0xFFFF) as u16;
                if (0xD800..=0xDBFF).contains(&unit) {
                    self.high_surrogate = Some(unit);
                    return Some(LRESULT(0));
                }
                let ch = if (0xDC00..=0xDFFF).contains(&unit) {
                    self.high_surrogate.take().and_then(|high| {
                        let code = 0x10000
                            + (((u32::from(high) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                        char::from_u32(code)
                    })
                } else {
                    self.high_surrogate = None;
                    char::from_u32(u32::from(unit))
                };
                if let Some(ch) = ch
                    && self.state.push_char(ch)
                {
                    self.sync_window_and_repaint(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_IME_STARTCOMPOSITION => {
                if self.state.start_search() {
                    self.sync_window_and_repaint(hwnd);
                }
                None
            }
            WM_IME_COMPOSITION => {
                let flags = lp.0 as u32;
                if flags & GCS_COMPSTR != 0 {
                    let comp = read_ime_string(hwnd, GCS_COMPSTR);
                    if self.state.set_ime_composition(comp) {
                        self.sync_window_and_repaint(hwnd);
                    }
                }
                if flags & GCS_RESULTSTR != 0 && self.state.clear_ime_composition() {
                    self.sync_window_and_repaint(hwnd);
                }
                // Let DefWindowProcW forward committed GCS_RESULTSTR characters via WM_CHAR.
                None
            }
            WM_IME_ENDCOMPOSITION => {
                if self.state.clear_ime_composition() {
                    self.sync_window_and_repaint(hwnd);
                }
                None
            }
            WM_DPICHANGED => {
                let new_dpi = (wp.0 & 0xFFFF) as u32;
                if new_dpi >= 96 {
                    self.dpi = new_dpi;
                    let suggested = unsafe { (lp.0 as *const RECT).as_ref() }.copied();
                    let anchor = suggested
                        .map(|r| POINT {
                            x: r.left,
                            y: r.top,
                        })
                        .unwrap_or(self.anchor);
                    self.anchor = anchor;
                    let (work_px, _) = monitor_work_area(anchor);
                    let scale = dpi_scale(self.dpi);
                    let work_logical = (
                        (work_px.right - work_px.left).max(1) as f32 / scale,
                        (work_px.bottom - work_px.top).max(1) as f32 / scale,
                    );
                    self.state.set_work_area(Some(work_logical));
                    let (lw, lh) = self.state.layout().size;
                    let pw = scale_px(lw, self.dpi).max(1);
                    let ph = scale_px(lh, self.dpi).max(1);
                    let _ = unsafe {
                        SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            anchor.x,
                            anchor.y,
                            pw,
                            ph,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        )
                    };
                    let _ = self.renderer.render(&self.state, self.dpi);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                self.finish(hwnd, None);
                Some(LRESULT(0))
            }
            WM_KILLFOCUS => {
                self.finish(hwnd, None);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

unsafe extern "system" fn popup_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut NativePopupWindow;
        if let Some(popup) = ptr.as_mut()
            && let Some(result) = popup.handle_message(hwnd, msg, wp, lp)
        {
            return result;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn unpack_logical_pos(lp: LPARAM, dpi: u32) -> (f32, f32) {
    let raw = lp.0 as usize;
    let x_px = (raw & 0xFFFF) as u16 as i16 as f32;
    let y_px = ((raw >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = dpi_scale(dpi);
    (x_px / scale, y_px / scale)
}

fn translate_vk(vk: VIRTUAL_KEY) -> Option<MenuKey> {
    match vk {
        VK_UP => Some(MenuKey::Up),
        VK_DOWN => Some(MenuKey::Down),
        VK_LEFT => Some(MenuKey::Left),
        VK_RIGHT => Some(MenuKey::Right),
        VK_HOME => Some(MenuKey::Home),
        VK_END => Some(MenuKey::End),
        VK_PRIOR => Some(MenuKey::PageUp),
        VK_NEXT => Some(MenuKey::PageDown),
        VK_RETURN => Some(MenuKey::Enter),
        VK_ESCAPE => Some(MenuKey::Escape),
        VK_BACK => Some(MenuKey::Backspace),
        VK_TAB => {
            let shift_down = (unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } & (1 << 15)) != 0;
            Some(if shift_down {
                MenuKey::ShiftTab
            } else {
                MenuKey::Tab
            })
        }
        _ => None,
    }
}

fn read_ime_string(hwnd: HWND, index: u32) -> String {
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc == 0 {
        return String::new();
    }
    let bytes = unsafe { ImmGetCompositionStringW(himc, index, std::ptr::null_mut(), 0) };
    let text = if bytes > 0 {
        let units = (bytes as usize) / 2;
        let mut buf = vec![0u16; units];
        let copied = unsafe {
            ImmGetCompositionStringW(himc, index, buf.as_mut_ptr().cast(), (units * 2) as u32)
        };
        if copied > 0 {
            String::from_utf16_lossy(&buf[..(copied as usize) / 2])
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let _ = unsafe { ImmReleaseContext(hwnd, himc) };
    text
}

/// Summary returned by [`run_offscreen_smoke`] for CI and example verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OffscreenSmokeReport {
    pub quick_actions: usize,
    pub root_items: usize,
    pub total_actions: usize,
    pub themes_verified: usize,
    pub dpis_verified: Vec<u32>,
    pub surface_sizes: Vec<(u32, i32, i32)>,
}

/// Strictly offscreen smoke verification across Dark, Light, and High-Contrast themes and
/// multiple DPI scales (`96`, `120`, `144`, `192`). Never creates a visible window or steals focus.
pub fn run_offscreen_smoke(
    view: &MenuView,
    dpis: &[u32],
) -> Result<OffscreenSmokeReport, WinError> {
    let themes = [
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent)),
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::LightFluent)),
        NativeMenuPalette::high_contrast(),
    ];
    let mut renderer = NativeMenuRenderer::new();
    let mut surface_sizes = Vec::new();

    for (theme_idx, palette) in themes.iter().copied().enumerate() {
        for &dpi in dpis {
            let scale = dpi_scale(dpi);
            let work = (1920.0 / scale, 1040.0 / scale);
            let mut state = NativeMenuState::new(view.clone(), palette, Some(work));
            let _ = state.on_key(MenuKey::Down);
            let surface = renderer.render(&state, dpi)?;
            if surface.width() <= 0 || surface.height() <= 0 {
                return Err(WinError::Unavailable("offscreen surface is empty"));
            }
            let border_px = if palette.high_contrast {
                scale_px(2.0, dpi).max(2)
            } else {
                1
            };
            let border_sample = surface
                .pixel_rgb(0, 0)
                .ok_or(WinError::Unavailable("failed to sample rendered border"))?;
            if border_sample != palette.border {
                return Err(WinError::Unavailable(
                    "rendered border does not match theme palette",
                ));
            }
            let bg_inset = border_px + 1;
            let corner_bg = surface
                .pixel_rgb(surface.width() - 1 - bg_inset, bg_inset)
                .ok_or(WinError::Unavailable("failed to sample rendered surface"))?;
            if corner_bg != palette.background {
                return Err(WinError::Unavailable(
                    "rendered background does not match theme palette",
                ));
            }
            if theme_idx == 0 {
                surface_sizes.push((dpi, surface.width(), surface.height()));
            }
        }
    }

    Ok(OffscreenSmokeReport {
        quick_actions: view.quick_actions.len(),
        root_items: view.items.len(),
        total_actions: view.actions.len(),
        themes_verified: themes.len(),
        dpis_verified: dpis.to_vec(),
        surface_sizes,
    })
}
