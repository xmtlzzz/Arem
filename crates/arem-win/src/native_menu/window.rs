//! Lightweight custom Win32 popup window, IME/DPI/input event loop, accessibility fallback
//! eligibility check, and strictly offscreen smoke verification.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};

use arem_core::{BackdropStyle, MenuActionBinding, MenuView, ThemeConfig, ThemePreset};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LBUTTON, VK_LEFT, VK_MBUTTON,
    VK_NEXT, VK_PRIOR, VK_RBUTTON, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW,
    GetWindowRect, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MSG, PM_REMOVE, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SPI_GETSCREENREADER, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_QUIT, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows_core::{BOOL, w};

use crate::WinError;
use crate::window::{
    PopupPlacement, apply_popup_window_appearance, clamp_popup_rect, monitor_work_area,
};

use super::layout::{dpi_scale, scale_px};
use super::render::NativeMenuRenderer;
use super::session::{
    ExpandDispatch, FocusRestorer, NativeBranchSession, NativeDispatchGuard, NativePopupOutcome,
    Win32FocusRestorer, finalize_popup_outcome,
};
use super::state::{MenuKey, NativeMenuState, StateOutcome};
use super::theme::{Color, NativeMenuPalette, is_system_high_contrast};

/// Custom Win32 message posted to the popup `HWND` when an async deferred submenu resolves.
pub const WM_APP_BRANCH_READY: u32 = WM_APP + 1;

const EDGE_SCROLL_TIMER_ID: usize = 1;
const EDGE_SCROLL_INTERVAL_MS: u32 = 30;
const HOVER_EXPAND_TIMER_ID: usize = 2;
const HOVER_EXPAND_DELAY_MS: u32 = 150;
const WATCH_TIMER_ID: usize = 3;
const WATCH_INTERVAL_MS: u32 = 16;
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
    /// The configured backdrop/background needs real transparency that this GDI surface cannot draw.
    UnsupportedTheme,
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
    theme: &ThemeConfig,
    screen_reader_active: bool,
    high_contrast_active: bool,
) -> NativeRendererSupport {
    if screen_reader_active {
        return NativeRendererSupport::FallbackToGpui(
            NativeRendererFallbackReason::ScreenReaderActive,
        );
    }
    if !high_contrast_active {
        let transparent_backdrop = theme.backdrop == BackdropStyle::Transparent;
        let transparent_background =
            Color::from_hex(&theme.background).is_some_and(|color| color.a < 255);
        if transparent_backdrop || transparent_background {
            return NativeRendererSupport::FallbackToGpui(
                NativeRendererFallbackReason::UnsupportedTheme,
            );
        }
    }
    NativeRendererSupport::Supported {
        high_contrast: high_contrast_active,
    }
}

/// Enables Per-Monitor-V2 DPI awareness for standalone executables (ignores if already set).
pub fn enable_per_monitor_dpi_v2() {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// One-time-per-process registration of the popup window class.
///
/// A registered class atom is a process resource, not a per-window GDI/USER handle, so keeping
/// it alive removes `RegisterClassExW`/`UnregisterClassW` churn from every open/close cycle
/// without affecting the handle-leak guarantees: each `WindowGuard` still destroys its `HWND`,
/// timers, fonts, and DIB surface on close.
static POPUP_WINDOW_CLASS: OnceLock<()> = OnceLock::new();

fn ensure_popup_window_class(instance: HMODULE) -> Result<(), WinError> {
    if POPUP_WINDOW_CLASS.get().is_some() {
        return Ok(());
    }
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(popup_wnd_proc),
        hInstance: instance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: w!("AremNativePopupWindow"),
        ..Default::default()
    };
    let atom = unsafe { RegisterClassExW(&window_class) };
    if atom == 0 {
        let error = windows_core::Error::from_thread();
        // Another thread won the one-time registration race; the class is already usable.
        if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
            return Err(error.into());
        }
    }
    let _ = POPUP_WINDOW_CLASS.set(());
    Ok(())
}

/// Thread-safe cancellation handle usable from the Explorer pipe worker.
///
/// Setting the flag and posting `WM_CLOSE` to the live popup lets the pipe worker
/// retire a native window when its request expires, Explorer cancels the menu, or
/// the process is shutting down.
#[derive(Clone, Default)]
pub struct NativePopupCancelHandle {
    cancelled: Arc<AtomicBool>,
    hwnd: Arc<AtomicIsize>,
}

impl NativePopupCancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation. Safe to call before or after the window is created.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(raw as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn bind_window(&self, hwnd: HWND) {
        self.hwnd.store(hwnd.0 as isize, Ordering::Release);
    }

    fn clear_window(&self) {
        self.hwnd.store(0, Ordering::Release);
    }
}

/// Optional native-menu layout overrides sourced from Studio appearance settings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativePaletteOverrides {
    pub item_height: Option<f32>,
    pub max_width: Option<f32>,
    pub icon_size: Option<f32>,
}

impl NativePaletteOverrides {
    fn apply(self, palette: &mut NativeMenuPalette) {
        if let Some(value) = self.item_height.filter(|v| v.is_finite() && *v > 0.0) {
            palette.item_height = value;
        }
        if let Some(value) = self.max_width.filter(|v| v.is_finite() && *v > 0.0) {
            palette.max_width = value.max(palette.min_width);
        }
        if let Some(value) = self.icon_size.filter(|v| v.is_finite() && *v > 0.0) {
            palette.icon_size = value;
        }
    }
}

/// Optional hooks and lifecycle controls for one native popup.
pub struct NativePopupOptions {
    /// Lazy submenu session shared with the Explorer pipe worker.
    pub session: Option<NativeBranchSession>,
    /// Focus restoration strategy. Defaults to [`Win32FocusRestorer`].
    pub restorer: Box<dyn FocusRestorer>,
    /// Cancellation handle usable from the pipe worker thread.
    pub cancel_handle: Option<NativePopupCancelHandle>,
    /// Optional Studio appearance overrides.
    pub palette_overrides: NativePaletteOverrides,
    /// Last-moment display gate, evaluated before `ShowWindow`.
    pub can_show: Option<Box<dyn FnOnce() -> bool + Send>>,
    /// Confirmation hook called immediately after the first frame is presented.
    ///
    /// Returning `false` hides the window before any input is accepted.
    pub on_shown: Option<Box<dyn FnOnce() -> bool + Send>>,
    /// Strictly offscreen automation: place outside every monitor, show without
    /// activation, and never change foreground focus. Used by handle-leak tests.
    #[doc(hidden)]
    pub offscreen: bool,
}

impl Default for NativePopupOptions {
    fn default() -> Self {
        Self {
            session: None,
            restorer: Box::new(Win32FocusRestorer::new()),
            cancel_handle: None,
            palette_overrides: NativePaletteOverrides::default(),
            can_show: None,
            on_shown: None,
            offscreen: false,
        }
    }
}

/// Focus restorer that deliberately does nothing, for strict offscreen tests.
#[derive(Default)]
pub struct NoopFocusRestorer;

impl FocusRestorer for NoopFocusRestorer {
    fn capture_origin(&self) -> isize {
        0
    }

    fn hide_popup(&self, _popup_hwnd: isize) {}

    fn restore_origin_focus(&self, _origin_hwnd: isize) {}
}

/// Lightweight custom Win32 popup window owning state, offscreen GDI renderer, and modal loop.
pub struct NativePopupWindow {
    state: NativeMenuState,
    renderer: NativeMenuRenderer,
    dpi: u32,
    anchor: POINT,
    tracking_mouse: bool,
    edge_timer_active: bool,
    hover_timer_active: bool,
    watch_timer_active: bool,
    was_foreground: bool,
    watch_buttons: [i16; 4],
    hover_target: Option<(usize, usize)>,
    high_surrogate: Option<u16>,
    session: Option<NativeBranchSession>,
    last_dispatched_gen: u64,
    notify_hwnd: Arc<AtomicIsize>,
    origin_hwnd: isize,
    restorer: Box<dyn FocusRestorer>,
    guard: NativeDispatchGuard,
    cancel_handle: Option<NativePopupCancelHandle>,
    can_show: Option<Box<dyn FnOnce() -> bool + Send>>,
    on_shown: Option<Box<dyn FnOnce() -> bool + Send>>,
    offscreen: bool,
}

impl Drop for NativePopupWindow {
    fn drop(&mut self) {
        self.notify_hwnd.store(0, Ordering::Release);
        if let Some(session) = &self.session {
            session.cancel();
        }
    }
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
        Ok(
            Self::show_with_options(view, theme, cursor, NativePopupOptions::default())?
                .into_binding(),
        )
    }

    /// Displays the interactive popup window at `cursor` wired to an asynchronous
    /// [`NativeBranchSession`] for non-blocking lazy submenu expansion, single-shot dispatch,
    /// and origin foreground restoration (preserving Explorer inline Rename edit mode).
    ///
    /// Note: Never call this from automated tests or `--smoke` checks.
    pub fn show_with_session(
        view: MenuView,
        theme: &ThemeConfig,
        cursor: (i32, i32),
        session: Option<NativeBranchSession>,
    ) -> Result<NativePopupOutcome, WinError> {
        Self::show_with_options(
            view,
            theme,
            cursor,
            NativePopupOptions {
                session,
                ..NativePopupOptions::default()
            },
        )
    }

    /// Variant of [`Self::show_with_session`] accepting a custom [`FocusRestorer`].
    pub fn show_with_session_and_restorer(
        view: MenuView,
        theme: &ThemeConfig,
        cursor: (i32, i32),
        session: Option<NativeBranchSession>,
        restorer: Box<dyn FocusRestorer>,
    ) -> Result<NativePopupOutcome, WinError> {
        Self::show_with_options(
            view,
            theme,
            cursor,
            NativePopupOptions {
                session,
                restorer,
                ..NativePopupOptions::default()
            },
        )
    }

    /// Full-featured variant used by the B-04 native trial.
    ///
    /// Every fallible preparation step (offscreen render, class registration, window
    /// creation, DPI query, DWM appearance) completes before `ShowWindow`. A failure
    /// therefore returns `Err` without ever invoking `on_shown`.
    pub fn show_with_options(
        view: MenuView,
        theme: &ThemeConfig,
        cursor: (i32, i32),
        options: NativePopupOptions,
    ) -> Result<NativePopupOutcome, WinError> {
        let NativePopupOptions {
            session,
            restorer,
            cancel_handle,
            palette_overrides,
            can_show,
            on_shown,
            offscreen,
        } = options;
        // Offscreen automation must never restore or capture foreground focus,
        // regardless of which restorer the caller supplied.
        let restorer: Box<dyn FocusRestorer> = if offscreen {
            Box::new(NoopFocusRestorer)
        } else {
            restorer
        };
        enable_per_monitor_dpi_v2();
        let origin_hwnd = restorer.capture_origin();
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
        let mut palette = NativeMenuPalette::resolve(theme, None);
        palette_overrides.apply(&mut palette);
        let state = NativeMenuState::new(view, palette, Some(work_logical));
        let mut renderer = NativeMenuRenderer::with_shared_icons();
        renderer.render(&state, dpi)?;

        let mut popup = Self {
            state,
            renderer,
            dpi,
            anchor,
            tracking_mouse: false,
            edge_timer_active: false,
            hover_timer_active: false,
            watch_timer_active: false,
            was_foreground: false,
            watch_buttons: [0; 4],
            hover_target: None,
            high_surrogate: None,
            session,
            last_dispatched_gen: 0,
            notify_hwnd: Arc::new(AtomicIsize::new(0)),
            origin_hwnd,
            restorer,
            guard: NativeDispatchGuard::new(),
            cancel_handle,
            can_show,
            on_shown,
            offscreen,
        };
        popup.run_modal()?;
        Ok(popup.guard.outcome())
    }

    fn run_modal(&mut self) -> Result<(), WinError> {
        struct WindowGuard {
            hwnd: HWND,
            notify_hwnd: Arc<AtomicIsize>,
            session: Option<NativeBranchSession>,
            cancel_handle: Option<NativePopupCancelHandle>,
        }
        impl Drop for WindowGuard {
            fn drop(&mut self) {
                self.notify_hwnd.store(0, Ordering::Release);
                if let Some(session) = &self.session {
                    session.cancel();
                }
                if let Some(cancel_handle) = &self.cancel_handle {
                    cancel_handle.clear_window();
                }
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), EDGE_SCROLL_TIMER_ID);
                    let _ = KillTimer(Some(self.hwnd), HOVER_EXPAND_TIMER_ID);
                    let _ = KillTimer(Some(self.hwnd), WATCH_TIMER_ID);
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }

        let instance = unsafe { GetModuleHandleW(None)? };
        let class_name = w!("AremNativePopupWindow");
        ensure_popup_window_class(instance)?;

        let (logical_w, logical_h) = self.state.layout().size;
        let placement = if self.offscreen {
            let width = logical_w.round().max(1.0) as i32;
            let height = logical_h.round().max(1.0) as i32;
            PopupPlacement {
                x: -32000,
                y: -32000,
                width,
                height,
                scale_factor: 1.0,
            }
        } else {
            clamp_popup_rect(self.anchor.x, self.anchor.y, logical_w, logical_h)
        };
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
            let _guard = WindowGuard {
                hwnd,
                notify_hwnd: Arc::clone(&self.notify_hwnd),
                session: self.session.clone(),
                cancel_handle: self.cancel_handle.clone(),
            };
            if let Some(cancel_handle) = &self.cancel_handle {
                cancel_handle.bind_window(hwnd);
            }
            if let Some(session) = &self.session {
                self.notify_hwnd.store(hwnd.0 as isize, Ordering::Release);
                let notify_hwnd = Arc::clone(&self.notify_hwnd);
                session.set_notifier(Some(Arc::new(move || {
                    let raw = notify_hwnd.load(Ordering::Acquire);
                    if raw != 0 {
                        let _ = unsafe {
                            PostMessageW(
                                Some(HWND(raw as _)),
                                WM_APP_BRANCH_READY,
                                WPARAM(0),
                                LPARAM(0),
                            )
                        };
                    }
                })));
            }
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (self as *mut Self) as isize);
            }
            let win_dpi = unsafe { GetDpiForWindow(hwnd) };
            if win_dpi == 0 {
                return Err(WinError::Unavailable("failed to query window DPI"));
            }
            if win_dpi >= 96 && win_dpi != self.dpi {
                self.dpi = win_dpi;
                self.renderer.render(&self.state, self.dpi)?;
            }
            apply_popup_window_appearance(
                hwnd.0 as isize,
                self.state.palette().popup_appearance(),
            )?;

            // The display gate runs after every fallible preparation step and immediately
            // before the first frame becomes visible.
            if let Some(can_show) = self.can_show.take()
                && !can_show()
            {
                self.finish(hwnd, StateOutcome::Dismissed);
                return Ok(());
            }
            if self
                .cancel_handle
                .as_ref()
                .is_some_and(NativePopupCancelHandle::is_cancelled)
            {
                self.finish(hwnd, StateOutcome::Dismissed);
                return Ok(());
            }
            if self.offscreen {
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
            if !self.offscreen {
                // Capture button states before showing so the right-click release that
                // opened this popup is never mistaken for a new outside click.
                self.watch_buttons = popup_buttons();
            }
            unsafe {
                let command = if self.offscreen {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_SHOW
                };
                let _ = ShowWindow(hwnd, command);
                let _ = InvalidateRect(Some(hwnd), None, false);
                // Paint the first frame synchronously so no white/black frame flashes.
                let _ = UpdateWindow(hwnd);
                if !self.offscreen {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(Some(hwnd));
                }
            }
            if let Some(on_shown) = self.on_shown.take()
                && !on_shown()
            {
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                self.finish(hwnd, StateOutcome::Dismissed);
                return Ok(());
            }
            if !self.offscreen {
                // Explorer owns the Windows foreground lock when invoking our popup from
                // the background service, so SetForegroundWindow may not activate us.
                // Poll outside clicks, unfocused Escape, and foreground switches just like
                // GPUI's `popup::watch_popup`.
                self.was_foreground = unsafe { GetForegroundWindow() } == hwnd;
                let _ = unsafe { SetTimer(Some(hwnd), WATCH_TIMER_ID, WATCH_INTERVAL_MS, None) };
                self.watch_timer_active = true;
            }

            let mut msg = MSG::default();
            while !self.guard.is_completed()
                && unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool()
            {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if !self.guard.is_completed() {
                self.finish(hwnd, StateOutcome::Dismissed);
            }
            self.stop_timers(hwnd);
            Ok(())
        });

        // Drain any WM_QUIT posted by early finish paths so a subsequent modal loop on
        // the same thread (such as multi-cycle tests) never exits prematurely.
        let mut quit = MSG::default();
        while unsafe { PeekMessageW(&mut quit, None, WM_QUIT, WM_QUIT, PM_REMOVE) }.as_bool() {}
        run_result
    }

    fn stop_timers(&mut self, hwnd: HWND) {
        if self.edge_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
            self.edge_timer_active = false;
        }
        if self.hover_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
            self.hover_timer_active = false;
        }
        if self.watch_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), WATCH_TIMER_ID) };
            self.watch_timer_active = false;
        }
        self.hover_target = None;
    }

    fn finish(&mut self, hwnd: HWND, outcome: StateOutcome) {
        self.stop_timers(hwnd);
        self.state.cancel_pending_expand();
        let notify_hwnd = Arc::clone(&self.notify_hwnd);
        let _ = finalize_popup_outcome(
            &self.guard,
            self.session.as_ref(),
            self.restorer.as_ref(),
            hwnd.0 as isize,
            self.origin_hwnd,
            outcome,
            |_| {
                notify_hwnd.store(0, Ordering::Release);
                unsafe { PostQuitMessage(0) };
            },
        );
    }

    fn sync_session_cancellation(&mut self) {
        let current_gen = self.state.expand_generation();
        if self.state.pending_expand().is_none() && current_gen != self.last_dispatched_gen {
            self.last_dispatched_gen = current_gen;
            if let Some(session) = &self.session {
                session.cancel_active_expand();
            }
        }
    }

    fn sync_window_and_repaint(&mut self, hwnd: HWND) {
        self.sync_session_cancellation();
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
            StateOutcome::Changed => {
                self.sync_window_and_repaint(hwnd);
            }
            StateOutcome::RequestExpand(req) => {
                self.last_dispatched_gen = req.generation;
                if let Some(session) = &self.session
                    && let ExpandDispatch::Cached(update) = session.submit_request(&req)
                {
                    let _ = self.state.apply_deferred_branch(
                        update.generation,
                        update.deferred_index,
                        &update.entries,
                    );
                }
                self.sync_window_and_repaint(hwnd);
            }
            StateOutcome::Activated(binding) => {
                self.finish(hwnd, StateOutcome::Activated(binding));
            }
            StateOutcome::Dismissed => self.finish(hwnd, StateOutcome::Dismissed),
        }
    }

    fn drain_branch_updates(&mut self, hwnd: HWND) {
        let Some(session) = &self.session else {
            return;
        };
        let mut applied_any = false;
        for update in session.take_ready_updates() {
            if self.state.apply_deferred_branch(
                update.generation,
                update.deferred_index,
                &update.entries,
            ) {
                applied_any = true;
            }
        }
        if applied_any {
            self.sync_window_and_repaint(hwnd);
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
                let hover = self.state.on_mouse_move_with_hover(lx, ly);
                if hover.cancelled_expand {
                    self.last_dispatched_gen = self.state.expand_generation();
                    if let Some(session) = &self.session {
                        session.cancel_active_expand();
                    }
                }
                if hover.hovered_deferred != self.hover_target {
                    if self.hover_timer_active {
                        let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
                        self.hover_timer_active = false;
                    }
                    self.hover_target = hover.hovered_deferred;
                    if self.hover_target.is_some() && self.session.is_some() {
                        let _ = unsafe {
                            SetTimer(
                                Some(hwnd),
                                HOVER_EXPAND_TIMER_ID,
                                HOVER_EXPAND_DELAY_MS,
                                None,
                            )
                        };
                        self.hover_timer_active = true;
                    }
                }
                if hover.repainted {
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
                self.stop_timers(hwnd);
                let leave = self.state.on_mouse_leave_with_hover();
                if leave.cancelled_expand {
                    self.last_dispatched_gen = self.state.expand_generation();
                    if let Some(session) = &self.session {
                        session.cancel_active_expand();
                    }
                }
                if leave.repainted {
                    let _ = self.renderer.render(&self.state, self.dpi);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == HOVER_EXPAND_TIMER_ID => {
                let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
                self.hover_timer_active = false;
                if let Some((item_idx, _)) = self.hover_target {
                    let outcome = self.state.request_hover_expand(item_idx);
                    self.apply_outcome(hwnd, outcome);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == WATCH_TIMER_ID => {
                let foreground = unsafe { GetForegroundWindow() };
                let active = foreground == hwnd;
                self.was_foreground |= active;
                let next = popup_buttons();
                let [left, right, middle, escape] = popup_button_presses(self.watch_buttons, next);
                self.watch_buttons = next;
                let clicked_outside = (left || right || middle) && !cursor_inside_window(hwnd);
                let lost_foreground = !active
                    && !foreground.is_invalid()
                    && (self.was_foreground
                        || (self.origin_hwnd != 0 && foreground.0 as isize != self.origin_hwnd));
                if should_dismiss_popup_watch(clicked_outside, lost_foreground, escape, active) {
                    self.finish(hwnd, StateOutcome::Dismissed);
                }
                Some(LRESULT(0))
            }
            WM_APP_BRANCH_READY => {
                self.drain_branch_updates(hwnd);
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
                self.finish(hwnd, StateOutcome::Dismissed);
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
            WM_CLOSE => {
                self.finish(hwnd, StateOutcome::Dismissed);
                Some(LRESULT(0))
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                self.finish(hwnd, StateOutcome::Dismissed);
                Some(LRESULT(0))
            }
            WM_KILLFOCUS => {
                self.finish(hwnd, StateOutcome::Dismissed);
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

fn popup_buttons() -> [i16; 4] {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_ESCAPE]
        .map(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) })
}

pub(super) fn popup_button_presses(previous: [i16; 4], next: [i16; 4]) -> [bool; 4] {
    std::array::from_fn(|i| previous[i] >= 0 && (next[i] < 0 || next[i] & 1 != 0))
}

pub(super) fn should_dismiss_popup_watch(
    clicked_outside: bool,
    lost_foreground: bool,
    escape_pressed: bool,
    active: bool,
) -> bool {
    clicked_outside || lost_foreground || (escape_pressed && !active)
}

fn cursor_inside_window(hwnd: HWND) -> bool {
    let mut pt = POINT::default();
    let mut rect = RECT::default();
    unsafe { GetCursorPos(&mut pt) }.is_ok()
        && unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && (rect.left..rect.right).contains(&pt.x)
        && (rect.top..rect.bottom).contains(&pt.y)
}
