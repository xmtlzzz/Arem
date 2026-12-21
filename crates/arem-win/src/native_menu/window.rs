//! Lightweight custom Win32 popup window, IME/DPI/input event loop, accessibility fallback
//! eligibility check, and strictly offscreen smoke verification.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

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
    GetWindowRect, HWND_TOPMOST, IDC_ARROW, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, MSG,
    PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassExW, SPI_GETSCREENREADER, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{BOOL, w};

use crate::WinError;
use crate::window::{
    PopupPlacement, PopupWindowAppearance, apply_popup_window_appearance, clamp_popup_rect,
    monitor_work_area,
};

use super::icon_pack::NativeIconPack;
use super::layout::{dpi_scale, scale_px};
use super::render::{
    LARGE_SURFACE_BYTES, NativeMenuRenderer, OffscreenSurface, invalidate_system_menu_font_cache,
    should_refresh_menu_font_on_setting_change,
};
use super::session::{
    ExpandDispatch, FocusRestorer, NativeBranchSession, NativeDispatchGuard, NativePopupOutcome,
    Win32FocusRestorer, finalize_popup_outcome,
};
use super::state::{MenuKey, NativeMenuState, StateOutcome};
use super::theme::{Color, NativeMenuPalette, NativePaletteOverrides, is_system_high_contrast};

impl PopupWindowAppearance {
    /// Resolves the DWM/Acrylic appearance for a configured menu theme.
    pub fn from_theme(theme: &ThemeConfig) -> Self {
        NativeMenuPalette::resolve(theme, None).popup_appearance()
    }
}

/// Custom Win32 message posted to the popup `HWND` when an async deferred submenu resolves.
pub const WM_APP_BRANCH_READY: u32 = WM_APP + 1;

const EDGE_SCROLL_TIMER_ID: usize = 1;
const EDGE_SCROLL_INTERVAL_MS: u32 = 30;
const HOVER_EXPAND_TIMER_ID: usize = 2;
/// Default mouse-hover delay before a deferred submenu expands (`150 ms`).
pub const HOVER_EXPAND_DELAY_MS: u32 = 150;
/// Smallest configurable hover expand delay (`0` = expand immediately on hover).
pub const MIN_HOVER_EXPAND_DELAY_MS: u32 = 0;
/// Largest configurable hover expand delay in milliseconds.
pub const MAX_HOVER_EXPAND_DELAY_MS: u32 = 600;
const WATCH_TIMER_ID: usize = 3;
const WATCH_INTERVAL_MS: u32 = 16;
/// Idle grace period before the warm host releases a retained drawing DIB larger than 1 MiB.
const LARGE_SURFACE_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
const FOCUS_DISMISS_GRACE: Duration = Duration::from_millis(80);
const WM_MOUSELEAVE: u32 = 0x02A3;
const GCS_COMPSTR: u32 = 0x0008;
const GCS_RESULTSTR: u32 = 0x0800;
const IACE_DEFAULT: u32 = 0x0010;

type Himc = isize;

windows_core::link!("imm32.dll" "system" fn ImmGetContext(hwnd: HWND) -> Himc);
windows_core::link!("imm32.dll" "system" fn ImmReleaseContext(hwnd: HWND, himc: Himc) -> BOOL);
windows_core::link!("imm32.dll" "system" fn ImmAssociateContextEx(
    hwnd: HWND,
    himc: Himc,
    flags: u32,
) -> BOOL);
windows_core::link!("imm32.dll" "system" fn ImmGetCompositionStringW(
    himc: Himc,
    index: u32,
    buf: *mut core::ffi::c_void,
    buf_len: u32,
) -> i32);

/// Only interactive menus without search detach IME from the popup HWND before display.
///
/// Offscreen automation never takes focus, and searchable menus need IME. Targeting only the
/// popup HWND preserves focus/keyboard behavior and never disables IME for the thread/process.
fn should_disassociate_ime(interactive: bool, search_enabled: bool) -> bool {
    interactive && !search_enabled
}

trait PopupImeAssociator {
    fn is_window(&self) -> bool;
    fn disassociate(&mut self) -> bool;
    fn restore_default(&mut self) -> bool;
}

struct Win32PopupImeAssociator {
    hwnd: HWND,
}

impl PopupImeAssociator for Win32PopupImeAssociator {
    fn is_window(&self) -> bool {
        unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
    }

    fn disassociate(&mut self) -> bool {
        unsafe { ImmAssociateContextEx(self.hwnd, 0, 0) }.as_bool()
    }

    fn restore_default(&mut self) -> bool {
        unsafe { ImmAssociateContextEx(self.hwnd, 0, IACE_DEFAULT) }.as_bool()
    }
}

/// RAII guard for the popup's per-HWND IME association.
///
/// `prepare_show` disassociates IME just before `ShowWindow` only for interactive non-search
/// menus. `WindowGuard::drop` restores the default association via `restore_after_hide` after
/// hiding so a retained warm-host HWND returns to a searchable menu with IME available again.
/// Restoration is skipped for destroyed HWNDs, and `Drop` is the safety net for early exits.
struct ImeAssociationGuard<A: PopupImeAssociator> {
    associator: A,
    disassociated: bool,
}

impl<A: PopupImeAssociator> ImeAssociationGuard<A> {
    fn new(associator: A) -> Self {
        Self {
            associator,
            disassociated: false,
        }
    }

    fn prepare_show(&mut self, interactive: bool, search_enabled: bool) {
        if self.disassociated || !should_disassociate_ime(interactive, search_enabled) {
            return;
        }
        if self.associator.disassociate() {
            self.disassociated = true;
        }
    }

    fn restore_after_hide(&mut self) {
        if !self.disassociated {
            return;
        }
        self.disassociated = false;
        if self.associator.is_window() {
            let _ = self.associator.restore_default();
        }
    }
}

impl<A: PopupImeAssociator> Drop for ImeAssociationGuard<A> {
    fn drop(&mut self) {
        self.restore_after_hide();
    }
}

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
    /// Active local icon pack rendered before Explorer bitmaps and semantic glyphs.
    pub icon_pack: NativeIconPack,
    /// Mouse-hover delay before a deferred submenu expands (`0..=600 ms`).
    ///
    /// `None` uses [`HOVER_EXPAND_DELAY_MS`] (`150 ms`). `Some(0)` expands immediately on hover
    /// without arming a Win32 timer, bypassing `USER_TIMER_MINIMUM`. Keyboard
    /// [`MenuKey::Right`]`/`MenuKey::Enter` expansion is always immediate and never delayed.
    pub hover_expand_delay_ms: Option<u32>,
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
            icon_pack: NativeIconPack::default(),
            hover_expand_delay_ms: None,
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

/// Resolves the configured hover expand delay, defaulting to [`HOVER_EXPAND_DELAY_MS`] and
/// clamping `Some(ms)` into `0..=`[`MAX_HOVER_EXPAND_DELAY_MS`].
pub fn clamp_hover_expand_delay(delay: Option<u32>) -> u32 {
    delay.map_or(HOVER_EXPAND_DELAY_MS, |delay| {
        delay.clamp(MIN_HOVER_EXPAND_DELAY_MS, MAX_HOVER_EXPAND_DELAY_MS)
    })
}

/// Observable hover-expand behavior produced by [`NativePopupWindow::simulate_hover_expand_deferral`].
#[cfg(test)]
pub(super) struct HoverExpandSimulation {
    pub configured_delay_ms: u32,
    pub target_after_hover: Option<(usize, usize)>,
    pub timer_active_after_hover: bool,
    pub pending_after_hover: bool,
    pub cancelled_on_move_away: bool,
    pub target_after_move_away: Option<(usize, usize)>,
    pub timer_active_after_move_away: bool,
    pub pending_after_move_away: bool,
    pub cancelled_on_leave: bool,
    pub timer_active_after_leave: bool,
    pub target_after_leave: Option<(usize, usize)>,
    pub pending_after_leave: bool,
}

/// Lightweight custom Win32 popup window owning state, offscreen GDI renderer, and modal loop.
pub struct NativePopupWindow {
    state: NativeMenuState,
    /// `None` only while the warm popup host has taken the renderer out for a
    /// different popup instance; message handling always sees `Some`.
    renderer: Option<NativeMenuRenderer>,
    dpi: u32,
    /// DPI of the frame currently stored in the renderer, or `None` before the popup's
    /// first frame is rendered for this open.
    rendered_dpi: Option<u32>,
    anchor: POINT,
    tracking_mouse: bool,
    edge_timer_active: bool,
    hover_timer_active: bool,
    watch_timer_active: bool,
    was_foreground: bool,
    shown_at: Option<Instant>,
    watch_buttons: [i16; 4],
    hover_target: Option<(usize, usize)>,
    hover_expand_delay_ms: u32,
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
    /// Whether the current `ShowWindow` pass has already painted a valid frame.
    show_paint_handled: bool,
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
    fn render_frame(&mut self) -> Result<(), WinError> {
        let dpi = self.dpi;
        self.rendered_dpi = None;
        match self.renderer.as_mut() {
            Some(renderer) => {
                renderer.render(&self.state, dpi)?;
            }
            None => return Ok(()),
        }
        self.rendered_dpi = Some(dpi);
        Ok(())
    }

    /// Renders the current frame at most once for the current DPI. Modal popups pre-render
    /// before window creation; a reused host renders here after placement and DPI correction.
    fn ensure_initial_frame(&mut self) -> Result<(), WinError> {
        if self.rendered_dpi != Some(self.dpi) {
            self.render_frame()?;
        }
        Ok(())
    }

    fn renderer_surface(&self) -> Option<&OffscreenSurface> {
        self.renderer.as_ref().and_then(NativeMenuRenderer::surface)
    }

    fn invalidate_font_cache(&mut self) {
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.invalidate_font_cache();
        }
        self.rendered_dpi = None;
    }

    fn take_renderer(&mut self) -> NativeMenuRenderer {
        self.renderer.take().expect("native renderer present")
    }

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
        mut options: NativePopupOptions,
    ) -> Result<NativePopupOutcome, WinError> {
        // Offscreen automation must never restore or capture foreground focus,
        // regardless of which restorer the caller supplied.
        if options.offscreen {
            options.restorer = Box::new(NoopFocusRestorer);
        }
        enable_per_monitor_dpi_v2();
        let origin_hwnd = options.restorer.capture_origin();

        // Interactive popups reuse one hidden `HWND` plus its renderer on a dedicated
        // worker thread. Strict offscreen automation intentionally keeps exercising the
        // full create/paint/destroy lifecycle so handle-leak tests stay meaningful.
        if !options.offscreen
            && let Some(sender) = warm_popup_host_sender()
        {
            return Self::show_on_warm_host(sender, view, theme, cursor, options, origin_hwnd);
        }

        let renderer = NativeMenuRenderer::with_shared_icons();
        let mut popup = Self::new(view, theme, cursor, options, renderer, origin_hwnd);
        popup.run_modal()?;
        Ok(popup.guard.outcome())
    }

    /// Nonblocking variant of [`Self::show_with_options`] for interactive popups.
    ///
    /// Enqueues the popup on the reusable warm host thread and returns the receiver for its
    /// outcome without waiting. Offscreen popups, an unavailable host, or a failed send return
    /// the original inputs unchanged so the caller can fall back to the legacy launcher thread.
    /// A send that was accepted by the host is never retried.
    pub fn try_enqueue_warm(
        view: MenuView,
        theme: ThemeConfig,
        cursor: (i32, i32),
        options: NativePopupOptions,
    ) -> WarmEnqueueResult {
        if options.offscreen {
            return Err(Box::new((view, theme, options)));
        }
        enable_per_monitor_dpi_v2();
        let origin_hwnd = options.restorer.capture_origin();
        let Some(sender) = warm_popup_host_sender() else {
            return Err(Box::new((view, theme, options)));
        };
        Self::enqueue_warm(sender, view, theme, cursor, options, origin_hwnd)
    }

    fn enqueue_warm(
        sender: mpsc::Sender<WarmCommand>,
        view: MenuView,
        theme: ThemeConfig,
        cursor: (i32, i32),
        options: NativePopupOptions,
        origin_hwnd: isize,
    ) -> WarmEnqueueResult {
        let (reply, reply_rx) = mpsc::channel();
        let request = Box::new(WarmOpenRequest {
            view,
            theme,
            cursor,
            options,
            origin_hwnd,
        });
        match sender.send(WarmCommand::Open { request, reply }) {
            Ok(()) => Ok(reply_rx),
            Err(mpsc::SendError(WarmCommand::Open { request, .. })) => {
                let WarmOpenRequest {
                    view,
                    theme,
                    options,
                    ..
                } = *request;
                Err(Box::new((view, theme, options)))
            }
            Err(mpsc::SendError(WarmCommand::Shutdown)) => {
                unreachable!("send returns the original Open command")
            }
        }
    }

    /// Dispatches one interactive popup to the reusable warm host thread and blocks until the
    /// modal loop finishes. Falls back to a fresh window on the calling thread if the host
    /// thread died between look-up and dispatch.
    fn show_on_warm_host(
        sender: mpsc::Sender<WarmCommand>,
        view: MenuView,
        theme: &ThemeConfig,
        cursor: (i32, i32),
        options: NativePopupOptions,
        origin_hwnd: isize,
    ) -> Result<NativePopupOutcome, WinError> {
        let reply_rx =
            match Self::enqueue_warm(sender, view, theme.clone(), cursor, options, origin_hwnd) {
                Ok(reply_rx) => reply_rx,
                Err(inputs) => {
                    let (view, theme, options) = *inputs;
                    let renderer = NativeMenuRenderer::with_shared_icons();
                    let mut popup = Self::new(view, &theme, cursor, options, renderer, origin_hwnd);
                    popup.run_modal()?;
                    return Ok(popup.guard.outcome());
                }
            };
        match reply_rx.recv() {
            Ok(result) => result,
            Err(_) => Err(WinError::Unavailable("warm native popup host stopped")),
        }
    }

    fn new(
        view: MenuView,
        theme: &ThemeConfig,
        cursor: (i32, i32),
        options: NativePopupOptions,
        mut renderer: NativeMenuRenderer,
        origin_hwnd: isize,
    ) -> Self {
        let NativePopupOptions {
            session,
            restorer,
            cancel_handle,
            palette_overrides,
            icon_pack,
            hover_expand_delay_ms,
            can_show,
            on_shown,
            offscreen,
        } = options;
        renderer.set_icon_pack(icon_pack.clone());
        let restorer: Box<dyn FocusRestorer> = if offscreen {
            Box::new(NoopFocusRestorer)
        } else {
            restorer
        };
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
        if icon_pack.is_active() {
            palette.icon_size = f32::from(icon_pack.icon_size_clamped());
        }
        let hover_expand_delay_ms = clamp_hover_expand_delay(hover_expand_delay_ms);
        let state = NativeMenuState::new(view, palette, Some(work_logical));
        Self {
            state,
            renderer: Some(renderer),
            dpi,
            rendered_dpi: None,
            anchor,
            tracking_mouse: false,
            edge_timer_active: false,
            hover_timer_active: false,
            watch_timer_active: false,
            was_foreground: false,
            shown_at: None,
            watch_buttons: [0; 4],
            hover_target: None,
            hover_expand_delay_ms,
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
            show_paint_handled: false,
        }
    }

    /// Fresh create-paint-destroy lifecycle used by strict offscreen automation (and as a
    /// fallback when the warm host is unavailable).
    fn run_modal(&mut self) -> Result<(), WinError> {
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
        // Render before creating the window so a renderer failure never flashes a blank frame.
        self.render_frame()?;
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
        hwnd_result
            .map_err(WinError::from)
            .and_then(|hwnd| self.run_window(hwnd, WindowRetention::Destroy))
    }

    /// Reuses the hidden host window: reposition, reconcile the target monitor's DPI at
    /// window creation/render time, and only re-apply DWM/Acrylic appearance when the
    /// requested appearance actually changed.
    fn run_hosted(&mut self, hwnd: HWND, retention: WindowRetention<'_>) -> Result<(), WinError> {
        let (logical_w, logical_h) = self.state.layout().size;
        let placement = if self.offscreen {
            PopupPlacement {
                x: -32000,
                y: -32000,
                width: logical_w.round().max(1.0) as i32,
                height: logical_h.round().max(1.0) as i32,
                scale_factor: 1.0,
            }
        } else {
            clamp_popup_rect(self.anchor.x, self.anchor.y, logical_w, logical_h)
        };
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                SWP_NOACTIVATE,
            )?;
        }
        self.run_window(hwnd, retention)
    }

    /// Applies an actual window DPI that differs from the monitor estimate used during
    /// construction, updating the logical work area/layout and returning the corrected
    /// physical placement on the anchor monitor.
    fn apply_window_dpi_layout(&mut self, win_dpi: u32) -> (i32, i32, i32, i32) {
        self.dpi = win_dpi;
        self.rendered_dpi = None;
        let scale = dpi_scale(win_dpi);
        let (work_px, _) = monitor_work_area(POINT {
            x: self.anchor.x,
            y: self.anchor.y,
        });
        let work_width = work_px.right.saturating_sub(work_px.left).max(1);
        let work_height = work_px.bottom.saturating_sub(work_px.top).max(1);
        self.state.set_work_area(Some((
            work_width as f32 / scale,
            work_height as f32 / scale,
        )));
        let (logical_w, logical_h) = self.state.layout().size;
        let width = scale_px(logical_w, win_dpi).max(1).min(work_width);
        let height = scale_px(logical_h, win_dpi).max(1).min(work_height);
        let x = self.anchor.x.clamp(work_px.left, work_px.right - width);
        let y = self.anchor.y.clamp(work_px.top, work_px.bottom - height);
        (x, y, width, height)
    }

    fn reconcile_window_dpi(&mut self, hwnd: HWND, win_dpi: u32) -> Result<(), WinError> {
        if self.offscreen {
            self.dpi = win_dpi;
            self.rendered_dpi = None;
            return Ok(());
        }
        let (x, y, width, height) = self.apply_window_dpi_layout(win_dpi);
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE,
            )?;
        }
        Ok(())
    }

    fn run_window(&mut self, hwnd: HWND, retention: WindowRetention<'_>) -> Result<(), WinError> {
        let (destroy_on_exit, newly_created, appearance_state) = match retention {
            WindowRetention::Destroy => (true, true, None),
            WindowRetention::Retain {
                newly_created,
                last_appearance,
                appearance_applications,
            } => (
                false,
                newly_created,
                Some((last_appearance, appearance_applications)),
            ),
        };
        struct WindowGuard {
            hwnd: HWND,
            notify_hwnd: Arc<AtomicIsize>,
            session: Option<NativeBranchSession>,
            cancel_handle: Option<NativePopupCancelHandle>,
            destroy_on_exit: bool,
            ime_association: ImeAssociationGuard<Win32PopupImeAssociator>,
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
                    if IsWindow(Some(self.hwnd)).as_bool() {
                        // Clear the popup instance before hiding: hidden host windows still
                        // receive broadcast messages (`WM_SETTINGCHANGE`, `WM_PAINT`, ...).
                        SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                        // Retained windows outlive the modal loop, so drop any messages that
                        // were queued for this session (stale `WM_CLOSE`, branch-ready, timers).
                        let mut stale = MSG::default();
                        while PeekMessageW(&mut stale, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                        }
                        if self.destroy_on_exit {
                            let _ = DestroyWindow(self.hwnd);
                        }
                    }
                }
                // Restore only while the hidden HWND is still alive: destroyed fresh windows
                // already released their IME association, while a retained warm-host HWND must
                // be restored before it is reused for a searchable menu.
                self.ime_association.restore_after_hide();
            }
        }

        let mut window_guard = WindowGuard {
            hwnd,
            notify_hwnd: Arc::clone(&self.notify_hwnd),
            session: self.session.clone(),
            cancel_handle: self.cancel_handle.clone(),
            destroy_on_exit,
            ime_association: ImeAssociationGuard::new(Win32PopupImeAssociator { hwnd }),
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
        // Always install the popup instance before any `UpdateWindow`/`WM_PAINT`.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (self as *mut Self) as isize);
        }
        let win_dpi = unsafe { GetDpiForWindow(hwnd) };
        if win_dpi == 0 {
            return Err(WinError::Unavailable("failed to query window DPI"));
        }
        if win_dpi >= 96 && win_dpi != self.dpi {
            self.reconcile_window_dpi(hwnd, win_dpi)?;
        }
        self.ensure_initial_frame()?;
        let appearance = self.state.palette().popup_appearance();
        if let Some((last_appearance, appearance_applications)) = appearance_state {
            // Warm opens skip the five synchronous DWM/Acrylic roundtrips unless the
            // requested appearance actually changed (or this HWND was just recreated).
            if newly_created || *last_appearance != Some(appearance) {
                apply_popup_window_appearance(hwnd.0 as isize, appearance)?;
                *last_appearance = Some(appearance);
                *appearance_applications += 1;
            }
        } else {
            apply_popup_window_appearance(hwnd.0 as isize, appearance)?;
        }
        if !destroy_on_exit {
            // A `NativePopupCancelHandle::cancel` racing the previous hide can post
            // `WM_CLOSE` after the guard drained the queue. Retained windows outlive that
            // session, so discard such stale close requests before showing again.
            let mut stale = MSG::default();
            while unsafe { PeekMessageW(&mut stale, Some(hwnd), WM_CLOSE, WM_CLOSE, PM_REMOVE) }
                .as_bool()
            {}
        }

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
        window_guard
            .ime_association
            .prepare_show(!self.offscreen, self.state.view().search_enabled);
        self.show_paint_handled = false;
        unsafe {
            // Show without activation first so the first frame paints before activation;
            // interactive popups still activate after the synchronous frame below.
            // ShowWindow may synchronously deliver WM_PAINT. Invalidation issued while the
            // window is hidden can be discarded, so only when ShowWindow has not painted a
            // valid frame do we invalidate the now-visible window before UpdateWindow.
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if !self.show_paint_handled {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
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
            self.shown_at = Some(Instant::now());
            self.was_foreground = unsafe { GetForegroundWindow() } == hwnd;
            let _ = unsafe { SetTimer(Some(hwnd), WATCH_TIMER_ID, WATCH_INTERVAL_MS, None) };
            self.watch_timer_active = true;
            let mut wr = RECT::default();
            let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
            tracing::debug!(
                hwnd = hwnd.0 as usize,
                visible = unsafe { IsWindowVisible(hwnd) }.as_bool(),
                was_foreground = self.was_foreground,
                origin_hwnd = self.origin_hwnd,
                rect = ?(wr.left, wr.top, wr.right, wr.bottom),
                watch_buttons = ?self.watch_buttons,
                "native popup shown"
            );
        }

        let mut msg = MSG::default();
        // `IsWindow` guards against the host window being destroyed externally while this
        // session still owns `GWLP_USERDATA`; `WM_NCDESTROY` finalizes the normal case.
        while !self.guard.is_completed()
            && unsafe { IsWindow(Some(hwnd)) }.as_bool()
            && unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool()
        {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !self.guard.is_completed() {
            tracing::debug!(
                hwnd = hwnd.0 as usize,
                is_window = unsafe { IsWindow(Some(hwnd)) }.as_bool(),
                elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                "native popup loop exited before completion"
            );
            self.finish(hwnd, StateOutcome::Dismissed);
        }
        self.stop_timers(hwnd);
        Ok(())
    }

    fn stop_hover_and_edge_timers(&mut self, hwnd: HWND) {
        if self.edge_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
            self.edge_timer_active = false;
        }
        if self.hover_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
            self.hover_timer_active = false;
        }
        self.hover_target = None;
    }

    /// Applies a new hovered deferred row: cancels any pending timer first, then either expands
    /// immediately (`hover_expand_delay_ms == 0`, avoiding `USER_TIMER_MINIMUM`) or arms exactly
    /// one `HOVER_EXPAND_TIMER_ID` timer for the configured delay.
    ///
    /// Returns the delay handed to `SetTimer` when a timer is armed (`None` for immediate
    /// expansion or no armed timer) so tests can verify the configured clamp end to end.
    fn update_hover_target(&mut self, hwnd: HWND, target: Option<(usize, usize)>) -> Option<u32> {
        if target == self.hover_target {
            return None;
        }
        if self.hover_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
            self.hover_timer_active = false;
        }
        self.hover_target = target;
        let (item_index, _) = target?;
        self.session.as_ref()?;
        if self.hover_expand_delay_ms == 0 {
            // Immediate hover expansion: Win32 timers have a 10ms `USER_TIMER_MINIMUM`, so a
            // zero delay is served synchronously instead of arming a timer that can never be
            // more precise than the OS floor.
            let outcome = self.state.request_hover_expand(item_index);
            self.apply_outcome(hwnd, outcome);
            return None;
        }
        let delay = self.hover_expand_delay_ms;
        let _ = unsafe { SetTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID, delay, None) };
        self.hover_timer_active = true;
        Some(delay)
    }

    fn stop_timers(&mut self, hwnd: HWND) {
        self.stop_hover_and_edge_timers(hwnd);
        if self.watch_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), WATCH_TIMER_ID) };
            self.watch_timer_active = false;
        }
    }

    fn focus_loss_dismissal_ready(&self) -> bool {
        self.shown_at
            .is_some_and(|shown_at| shown_at.elapsed() >= FOCUS_DISMISS_GRACE)
    }

    #[cfg(test)]
    pub(super) fn simulate_focus_loss_grace() -> (bool, bool, bool) {
        let make = |shown_at| {
            let mut popup = Self::new(
                MenuView::default(),
                &ThemeConfig::from_preset(ThemePreset::DarkFluent),
                (0, 0),
                NativePopupOptions {
                    restorer: Box::new(NoopFocusRestorer),
                    offscreen: true,
                    ..NativePopupOptions::default()
                },
                NativeMenuRenderer::new(),
                0,
            );
            popup.shown_at = shown_at;
            popup
        };
        let mut before_show = make(None);
        let _ = before_show.handle_message(HWND::default(), WM_KILLFOCUS, WPARAM(0), LPARAM(0));
        let mut within_grace = make(Some(Instant::now()));
        let _ = within_grace.handle_message(
            HWND::default(),
            WM_ACTIVATE,
            WPARAM(WA_INACTIVE as usize),
            LPARAM(0),
        );
        let mut after_grace = make(Instant::now().checked_sub(Duration::from_millis(120)));
        let _ = after_grace.handle_message(
            HWND::default(),
            WM_ACTIVATE,
            WPARAM(WA_INACTIVE as usize),
            LPARAM(0),
        );
        (
            before_show.guard.is_completed(),
            within_grace.guard.is_completed(),
            after_grace.guard.is_completed(),
        )
    }

    #[cfg(test)]
    pub(super) fn simulate_mouse_leave_preserves_watch_timer() -> (bool, bool, bool) {
        let view = MenuView::default();
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = Self::new(
            view,
            &theme,
            (0, 0),
            NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        popup.tracking_mouse = true;
        popup.edge_timer_active = true;
        popup.hover_timer_active = true;
        popup.watch_timer_active = true;
        let _ = popup.handle_message(HWND::default(), WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        (
            popup.edge_timer_active,
            popup.hover_timer_active,
            popup.watch_timer_active,
        )
    }

    /// Deterministic hover-expand deferral simulation for tests.
    ///
    /// Drives the real `WM_MOUSEMOVE` / `WM_MOUSELEAVE` paths over a caller-supplied deferred
    /// view, so timer arming, hover-target tracking, move-away cancellation, and leave
    /// cancellation are verified without an interactive window or a message pump.
    #[cfg(test)]
    pub(super) fn simulate_hover_expand_deferral(
        view: MenuView,
        delay: Option<u32>,
    ) -> HoverExpandSimulation {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = Self::new(
            view,
            &theme,
            (0, 0),
            NativePopupOptions {
                session: Some(NativeBranchSession::new(|_, _| Vec::new())),
                restorer: Box::new(NoopFocusRestorer),
                hover_expand_delay_ms: delay,
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        let (content_y, advance, dpi) = {
            let layout = popup.state.layout();
            (
                layout.content_rect.y,
                layout.row + layout.row_gap,
                popup.dpi,
            )
        };
        let row_y = |index: usize| content_y + advance * (index as f32 + 0.5);
        let hwnd = HWND::default();
        let hover = |popup: &mut Self, row: usize| {
            let _ = popup.handle_message(
                hwnd,
                WM_MOUSEMOVE,
                WPARAM(0),
                pack_logical_pos(40.0, row_y(row), dpi),
            );
        };

        hover(&mut popup, 0);
        let configured_delay_ms = popup.hover_expand_delay_ms;
        let target_after_hover = popup.hover_target;
        let timer_active_after_hover = popup.hover_timer_active;
        let pending_after_hover = popup.state.pending_expand().is_some();

        // Hovering away must cancel both the armed timer and any in-flight hover expansion.
        let pending_before_move = popup.state.pending_expand().is_some();
        let generation_before_move = popup.state.expand_generation();
        hover(&mut popup, 1);
        let pending_after_move = popup.state.pending_expand().is_some();
        let expand_replaced =
            pending_after_move && popup.state.expand_generation() == generation_before_move;
        let cancelled_on_move_away = pending_before_move && !expand_replaced;
        let target_after_move_away = popup.hover_target;
        let timer_active_after_move_away = popup.hover_timer_active;
        let pending_after_move_away = popup.state.pending_expand().is_some();

        // Re-arm (or immediately expand) on the first row, then leave the popup entirely.
        hover(&mut popup, 0);
        let generation_before_leave = popup.state.expand_generation();
        let pending_before_leave = popup.state.pending_expand().is_some();
        let _ = popup.handle_message(hwnd, WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        let cancelled_on_leave = pending_before_leave
            && popup.state.pending_expand().is_none()
            && popup.state.expand_generation() != generation_before_leave;

        HoverExpandSimulation {
            configured_delay_ms,
            target_after_hover,
            timer_active_after_hover,
            pending_after_hover,
            cancelled_on_move_away,
            target_after_move_away,
            timer_active_after_move_away,
            pending_after_move_away,
            cancelled_on_leave,
            timer_active_after_leave: popup.hover_timer_active,
            target_after_leave: popup.hover_target,
            pending_after_leave: popup.state.pending_expand().is_some(),
        }
    }

    /// Keyboard expansion is immediate even when a long hover delay is configured.
    #[cfg(test)]
    pub(super) fn simulate_keyboard_expand_with_hover_delay(
        view: MenuView,
        delay: Option<u32>,
    ) -> (u32, bool, bool) {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = Self::new(
            view,
            &theme,
            (0, 0),
            NativePopupOptions {
                session: Some(NativeBranchSession::new(|_, _| Vec::new())),
                restorer: Box::new(NoopFocusRestorer),
                hover_expand_delay_ms: delay,
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        let _ = popup.state.on_key(MenuKey::Down);
        let outcome = popup.state.on_key(MenuKey::Right);
        (
            popup.hover_expand_delay_ms,
            matches!(outcome, StateOutcome::RequestExpand(_)),
            popup.hover_timer_active,
        )
    }

    /// Configured (clamped) hover expand delay actually stored on the popup.
    #[cfg(test)]
    pub(super) fn configured_hover_expand_delay(delay: Option<u32>) -> u32 {
        Self::new(
            MenuView::default(),
            &ThemeConfig::from_preset(ThemePreset::DarkFluent),
            (0, 0),
            NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                hover_expand_delay_ms: delay,
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        )
        .hover_expand_delay_ms
    }

    fn finish(&mut self, hwnd: HWND, outcome: StateOutcome) {
        self.finalize(hwnd, hwnd.0 as isize, outcome);
    }

    /// Shared terminal path. `popup_hwnd` is `0` when the HWND is already being destroyed,
    /// which tells the focus restorer to skip its `ShowWindow(SW_HIDE)` step.
    fn finalize(&mut self, hwnd: HWND, popup_hwnd: isize, outcome: StateOutcome) {
        self.stop_timers(hwnd);
        self.state.cancel_pending_expand();
        let notify_hwnd = Arc::clone(&self.notify_hwnd);
        let _ = finalize_popup_outcome(
            &self.guard,
            self.session.as_ref(),
            self.restorer.as_ref(),
            popup_hwnd,
            self.origin_hwnd,
            outcome,
            |_| {
                notify_hwnd.store(0, Ordering::Release);
                // Wake `GetMessageW` without calling `PostQuitMessage(0)`. Calling
                // `PostQuitMessage` sets the thread-global `QS_QUIT` flag, which cannot be
                // reliably drained by `PeekMessageW(..., WM_QUIT, WM_QUIT, PM_REMOVE)` when
                // messages are still in flight on the long-lived `WarmPopupHost` thread and
                // causes subsequent warm opens to exit their modal loop at `elapsed = 0 ms`.
                // Posting `WM_NULL` wakes any synchronous cross-thread `SendMessageW` dispatch
                // immediately while keeping `self.guard.is_completed()` as the single exit flag.
                if popup_hwnd != 0 {
                    let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
                }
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
        let _ = self.render_frame();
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
                let mut painted = false;
                if !dc.is_invalid() {
                    if self.renderer_surface().is_none() {
                        let _ = self.render_frame();
                    }
                    if let Some(surface) = self.renderer_surface() {
                        painted = surface.blit_to(dc).is_ok();
                    }
                }
                let _ = unsafe { EndPaint(hwnd, &ps) };
                if painted {
                    self.show_paint_handled = true;
                    #[cfg(test)]
                    if let Some(renderer) = self.renderer.as_mut() {
                        renderer.note_paint();
                    }
                }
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
                let _ = self.update_hover_target(hwnd, hover.hovered_deferred);
                if hover.repainted {
                    let _ = self.render_frame();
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
                // Keep `WATCH_TIMER_ID` running: outside clicks and unfocused Escape
                // dismissal are specifically needed once the pointer leaves the popup.
                self.stop_hover_and_edge_timers(hwnd);
                let leave = self.state.on_mouse_leave_with_hover();
                if leave.cancelled_expand {
                    self.last_dispatched_gen = self.state.expand_generation();
                    if let Some(session) = &self.session {
                        session.cancel_active_expand();
                    }
                }
                if leave.repainted {
                    let _ = self.render_frame();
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
                let prev = self.watch_buttons;
                let next = popup_buttons();
                let [left, right, middle, escape] = popup_button_presses(prev, next);
                self.watch_buttons = next;
                let inside = cursor_inside_window(hwnd);
                let clicked_outside = (left || right || middle) && !inside;
                let lost_foreground = self.focus_loss_dismissal_ready()
                    && !active
                    && !foreground.is_invalid()
                    && (self.was_foreground
                        || (self.origin_hwnd != 0 && foreground.0 as isize != self.origin_hwnd));
                if should_dismiss_popup_watch(clicked_outside, lost_foreground, escape, active) {
                    tracing::debug!(
                        hwnd = hwnd.0 as usize,
                        elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                        clicked_outside,
                        lost_foreground,
                        escape,
                        active,
                        inside,
                        prev = ?prev,
                        next = ?next,
                        fg = foreground.0 as isize,
                        origin = self.origin_hwnd,
                        "native popup watch dismiss"
                    );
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
                        let _ = self.render_frame();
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
                tracing::debug!(
                    elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                    "native popup WM_RBUTTONUP dismiss"
                );
                self.finish(hwnd, StateOutcome::Dismissed);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as u16) as i16;
                let notches = f32::from(delta) / 120.0;
                if self.state.on_wheel(notches) {
                    let _ = self.render_frame();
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
                    let previous_dpi = self.dpi;
                    let previous_layout_size = self.state.layout().size;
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
                    let layout_changed = self.state.layout().size != previous_layout_size;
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
                    if new_dpi != previous_dpi
                        || layout_changed
                        || self.rendered_dpi != Some(new_dpi)
                    {
                        self.rendered_dpi = None;
                        let _ = self.render_frame();
                    }
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE if should_refresh_menu_font_on_setting_change(wp.0) => {
                invalidate_system_menu_font_cache();
                self.invalidate_font_cache();
                let _ = self.render_frame();
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                tracing::debug!(
                    elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                    "native popup WM_CLOSE dismiss"
                );
                // Hide-only teardown: `DefWindowProcW` is deliberately not called, so a warm
                // host window survives `WM_CLOSE` and can be reused for the next popup.
                self.finish(hwnd, StateOutcome::Dismissed);
                Some(LRESULT(0))
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                if self.focus_loss_dismissal_ready() {
                    tracing::debug!(
                        elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                        "native popup WM_ACTIVATE(WA_INACTIVE) dismiss"
                    );
                    self.finish(hwnd, StateOutcome::Dismissed);
                }
                Some(LRESULT(0))
            }
            WM_KILLFOCUS => {
                if self.focus_loss_dismissal_ready() {
                    tracing::debug!(
                        elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                        "native popup WM_KILLFOCUS dismiss"
                    );
                    self.finish(hwnd, StateOutcome::Dismissed);
                }
                Some(LRESULT(0))
            }
            WM_NCDESTROY => {
                // The HWND was destroyed outside the normal modal teardown (host shutdown or
                // an external `DestroyWindow`). Finalize, clear the instance pointer, and let
                // `DefWindowProcW` complete window destruction.
                self.finalize(hwnd, 0, StateOutcome::Dismissed);
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                None
            }
            _ => None,
        }
    }
}

/// How [`NativePopupWindow::run_window`] retires its `HWND` when the modal loop exits.
enum WindowRetention<'a> {
    /// Strict offscreen automation / fallback: destroy the window and exercise the full
    /// create-paint-destroy lifecycle.
    Destroy,
    /// Warm host: hide the window and keep it for the next interactive popup.
    Retain {
        newly_created: bool,
        last_appearance: &'a mut Option<PopupWindowAppearance>,
        appearance_applications: &'a mut usize,
    },
}

/// One interactive popup request forwarded to the warm host worker thread.
pub(super) struct WarmOpenRequest {
    pub(super) view: MenuView,
    pub(super) theme: ThemeConfig,
    pub(super) cursor: (i32, i32),
    pub(super) options: NativePopupOptions,
    pub(super) origin_hwnd: isize,
}

type WarmEnqueueResult = Result<
    mpsc::Receiver<Result<NativePopupOutcome, WinError>>,
    Box<(MenuView, ThemeConfig, NativePopupOptions)>,
>;

enum WarmCommand {
    Open {
        request: Box<WarmOpenRequest>,
        reply: mpsc::Sender<Result<NativePopupOutcome, WinError>>,
    },
    Shutdown,
}

struct WarmHostHandle {
    sender: mpsc::Sender<WarmCommand>,
    join: Option<std::thread::JoinHandle<()>>,
}

/// Lazily spawned single-thread owner of the reusable hidden popup window.
///
/// Nothing is allocated or spawned until the first interactive popup or an explicit
/// [`prewarm_popup_host`] hint: the cold idle tray process therefore keeps its original
/// handle count and footprint.
static WARM_POPUP_HOST: Mutex<Option<WarmHostHandle>> = Mutex::new(None);
/// Set under `WARM_POPUP_HOST` by [`shutdown_warm_popup_host`] so a racing
/// prewarm cannot start a new host after teardown.
static WARM_POPUP_HOST_CLOSED: AtomicBool = AtomicBool::new(false);

/// Reusable hidden popup `HWND` plus its renderer, owned by the warm host thread.
///
/// A single instance reuses its `OffscreenSurface`, `FontCache`, `SharedIconCache`, and DWM
/// appearance across interactive opens. The window is only destroyed by [`Self::destroy`]
/// (normally via `shutdown_warm_popup_host`), never by a normal hide.
pub(super) struct WarmPopupHost {
    hwnd: Option<HWND>,
    renderer: NativeMenuRenderer,
    last_appearance: Option<PopupWindowAppearance>,
    appearance_applications: usize,
}

/// Resolves the DPI the next popup is expected to use: the active cursor's monitor (matching
/// the menu anchor), falling back to the hidden window DPI and never below 96.
fn prewarm_target_dpi(hwnd: HWND) -> u32 {
    let mut cursor = POINT::default();
    if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
        let (_, scale) = monitor_work_area(cursor);
        let dpi = (scale * 96.0).round() as u32;
        if dpi >= 96 {
            return dpi;
        }
    }
    unsafe { GetDpiForWindow(hwnd) }.max(96)
}

impl WarmPopupHost {
    pub(super) fn new() -> Self {
        Self {
            hwnd: None,
            renderer: NativeMenuRenderer::with_shared_icons(),
            last_appearance: None,
            appearance_applications: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn hwnd(&self) -> Option<HWND> {
        self.hwnd
    }

    #[cfg(test)]
    pub(super) fn last_appearance(&self) -> Option<PopupWindowAppearance> {
        self.last_appearance
    }

    #[cfg(test)]
    pub(super) fn appearance_applications(&self) -> usize {
        self.appearance_applications
    }

    #[cfg(test)]
    pub(super) fn renderer(&self) -> &NativeMenuRenderer {
        &self.renderer
    }

    fn prewarm_fonts(&mut self, dpi: u32, font_size: f32) -> Result<(), WinError> {
        self.renderer.prewarm_fonts(dpi, font_size)
    }

    /// Precreates the hidden window, font cache, and DWM appearance for `theme` without
    /// allocating the offscreen DIB. A matching first open then skips all of that work.
    pub(super) fn prewarm_with_theme(&mut self, theme: &ThemeConfig) -> Result<(), WinError> {
        let (hwnd, _) = self.ensure_window()?;
        let dpi = prewarm_target_dpi(hwnd);
        let font_size = NativeMenuPalette::from_theme(theme).font_size;
        self.prewarm_fonts(dpi, font_size)?;
        let appearance = PopupWindowAppearance::from_theme(theme);
        if self.last_appearance != Some(appearance) {
            apply_popup_window_appearance(hwnd.0 as isize, appearance)?;
            self.last_appearance = Some(appearance);
            self.appearance_applications += 1;
        }
        Ok(())
    }

    fn retains_large_surface(&self) -> bool {
        self.renderer
            .surface()
            .is_some_and(|surface| surface.byte_len() > LARGE_SURFACE_BYTES)
    }

    fn wait_for_command(
        &mut self,
        receiver: &mpsc::Receiver<WarmCommand>,
        idle_timeout: Duration,
    ) -> Result<WarmCommand, mpsc::RecvTimeoutError> {
        if !self.retains_large_surface() {
            return receiver
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected);
        }
        match receiver.recv_timeout(idle_timeout) {
            Ok(command) => Ok(command),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.renderer.discard_surface();
                Err(mpsc::RecvTimeoutError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(mpsc::RecvTimeoutError::Disconnected),
        }
    }

    pub(super) fn open(
        &mut self,
        request: WarmOpenRequest,
    ) -> Result<NativePopupOutcome, WinError> {
        let WarmOpenRequest {
            view,
            theme,
            cursor,
            options,
            origin_hwnd,
        } = request;
        let (hwnd, newly_created) = self.ensure_window()?;
        #[cfg(test)]
        self.renderer.reset_frame_counters();
        // Move (not clone) the renderer into this popup, then take it back after the modal
        // loop so `OffscreenSurface`, `FontCache`, and cached icons survive the hide.
        let renderer = std::mem::take(&mut self.renderer);
        let mut popup =
            NativePopupWindow::new(view, &theme, cursor, options, renderer, origin_hwnd);
        let result = popup.run_hosted(
            hwnd,
            WindowRetention::Retain {
                newly_created,
                last_appearance: &mut self.last_appearance,
                appearance_applications: &mut self.appearance_applications,
            },
        );
        self.renderer = popup.take_renderer();
        result.map(|()| popup.guard.outcome())
    }

    fn ensure_window(&mut self) -> Result<(HWND, bool), WinError> {
        if let Some(hwnd) = self.hwnd
            && unsafe { IsWindow(Some(hwnd)) }.as_bool()
        {
            return Ok((hwnd, false));
        }
        // The cached window was destroyed externally (`WM_NCDESTROY`): forget its appearance
        // so the replacement always receives a full DWM/Acrylic configuration.
        self.hwnd = None;
        self.last_appearance = None;

        let instance = unsafe { GetModuleHandleW(None)? };
        ensure_popup_window_class(instance)?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("AremNativePopupWindow"),
                w!("Arem Menu"),
                // No `WS_VISIBLE`: the window stays hidden until `run_window` shows it.
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }?;
        self.hwnd = Some(hwnd);
        Ok((hwnd, true))
    }

    fn destroy(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    // Clear the modal-loop instance pointer first so `WM_NCDESTROY` uses
                    // `DefWindowProcW` instead of re-entering a finished popup.
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        self.last_appearance = None;
    }
}

impl Default for WarmPopupHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WarmPopupHost {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// Starts the warm host thread ahead of the first interactive popup so its
/// hidden window can be created while Explorer collects menu rows.
pub fn prewarm_popup_host() {
    prewarm_popup_host_with_theme(&ThemeConfig::default());
}

/// Starts the warm host thread ahead of the first interactive popup and preconfigures its
/// hidden window, fonts, and appearance for the active [`ThemeConfig`].
pub fn prewarm_popup_host_with_theme(theme: &ThemeConfig) {
    let _ = warm_popup_host_sender_with(Some(theme));
}

/// Returns the warm host sender, spawning `"arem-native-popup-host"` on first use.
fn warm_popup_host_sender() -> Option<mpsc::Sender<WarmCommand>> {
    warm_popup_host_sender_with(None)
}

fn warm_popup_host_sender_with(
    prewarm_theme: Option<&ThemeConfig>,
) -> Option<mpsc::Sender<WarmCommand>> {
    let mut slot = WARM_POPUP_HOST
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if prewarm_theme.is_some() && WARM_POPUP_HOST_CLOSED.load(Ordering::Acquire) {
        return None;
    }
    if let Some(handle) = slot.as_ref() {
        return Some(handle.sender.clone());
    }
    let (sender, receiver) = mpsc::channel();
    let prewarm_theme = prewarm_theme.cloned();
    let join = std::thread::Builder::new()
        .name("arem-native-popup-host".into())
        .spawn(move || run_warm_popup_host(receiver, prewarm_theme))
        .ok()?;
    *slot = Some(WarmHostHandle {
        sender: sender.clone(),
        join: Some(join),
    });
    Some(sender)
}

fn run_warm_popup_host(receiver: mpsc::Receiver<WarmCommand>, prewarm_theme: Option<ThemeConfig>) {
    enable_per_monitor_dpi_v2();
    let mut host = WarmPopupHost::new();
    if let Some(theme) = prewarm_theme
        && let Err(error) = host.prewarm_with_theme(&theme)
    {
        tracing::debug!(%error, "Could not prewarm the warm native popup host");
    }
    loop {
        let command = match host.wait_for_command(&receiver, LARGE_SURFACE_IDLE_TIMEOUT) {
            Ok(command) => command,
            // Timeout already released the oversized DIB; the next iteration blocks in `recv()`.
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match command {
            WarmCommand::Open { request, reply } => {
                let result = host.open(*request);
                let _ = reply.send(result);
            }
            WarmCommand::Shutdown => break,
        }
    }
    host.destroy();
}

/// Stops the reusable native popup host thread (if it was ever started), destroying its
/// hidden window and joining the worker so the process exits with zero leaked windows.
///
/// Safe to call multiple times and from runtimes that never opened an interactive popup.
pub fn shutdown_warm_popup_host() {
    let handle = {
        let mut slot = WARM_POPUP_HOST
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        WARM_POPUP_HOST_CLOSED.store(true, Ordering::Release);
        slot.take()
    };
    let Some(WarmHostHandle { sender, join }) = handle else {
        return;
    };
    let _ = sender.send(WarmCommand::Shutdown);
    drop(sender);
    if let Some(join) = join {
        let _ = join.join();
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
        if msg == WM_SETTINGCHANGE && should_refresh_menu_font_on_setting_change(wp.0) {
            // Idle hidden warm-host window: drop the process font face so renderers rebuild
            // their FontCache from the refreshed system metric on the next open/render.
            invalidate_system_menu_font_cache();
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

#[cfg(test)]
fn pack_logical_pos(x: f32, y: f32, dpi: u32) -> LPARAM {
    let scale = dpi_scale(dpi);
    let x = (x * scale).round().max(0.0) as u32 & 0xFFFF;
    let y = (y * scale).round().max(0.0) as u32 & 0xFFFF;
    LPARAM(((y << 16) | x) as isize)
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

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{MenuActionRow, MenuCommandRef, MenuIconRef, MenuViewItem};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn test_view(rows: usize) -> MenuView {
        let items = (0..rows)
            .map(|i| {
                MenuViewItem::Action(MenuActionRow {
                    id: format!("r{i}"),
                    title: format!("Row {i}"),
                    icon: MenuIconRef::default(),
                    enabled: true,
                    checked: false,
                    binding_index: None,
                    command: MenuCommandRef::Custom {
                        rule_id: format!("r{i}"),
                    },
                })
            })
            .collect();
        MenuView {
            quick_actions: Vec::new(),
            items,
            search_enabled: false,
            actions: Vec::new(),
        }
    }

    fn test_state(rows: usize) -> NativeMenuState {
        let palette =
            NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
        NativeMenuState::new(test_view(rows), palette, Some((960.0, 520.0)))
    }

    fn rendered_host(rows: usize, dpi: u32) -> WarmPopupHost {
        let mut host = WarmPopupHost::new();
        host.renderer
            .render(&test_state(rows), dpi)
            .expect("render test menu");
        host
    }

    fn open_request() -> WarmOpenRequest {
        WarmOpenRequest {
            view: test_view(4),
            theme: ThemeConfig::from_preset(ThemePreset::DarkFluent),
            cursor: (0, 0),
            options: NativePopupOptions::default(),
            origin_hwnd: 0,
        }
    }

    struct TrackingFocusRestorer {
        captures: Arc<AtomicIsize>,
        origin: isize,
    }

    impl FocusRestorer for TrackingFocusRestorer {
        fn capture_origin(&self) -> isize {
            self.captures.fetch_add(1, Ordering::AcqRel);
            self.origin
        }

        fn hide_popup(&self, _popup_hwnd: isize) {}

        fn restore_origin_focus(&self, _origin_hwnd: isize) {}
    }

    #[test]
    fn try_enqueue_warm_offscreen_returns_original_inputs_without_capturing_origin() {
        let view = test_view(3);
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let expected_background = theme.background.clone();
        let expected_backdrop = theme.backdrop;
        let captures = Arc::new(AtomicIsize::new(0));
        let options = NativePopupOptions {
            restorer: Box::new(TrackingFocusRestorer {
                captures: Arc::clone(&captures),
                origin: 4242,
            }),
            hover_expand_delay_ms: Some(321),
            offscreen: true,
            ..NativePopupOptions::default()
        };

        let Err(inputs) = NativePopupWindow::try_enqueue_warm(view, theme, (12, 34), options)
        else {
            panic!("offscreen popups must not use the warm host");
        };
        let (view, theme, options) = *inputs;
        assert_eq!(view.items.len(), 3);
        assert_eq!(theme.background, expected_background);
        assert_eq!(theme.backdrop, expected_backdrop);
        assert!(options.offscreen);
        assert_eq!(options.hover_expand_delay_ms, Some(321));
        assert_eq!(captures.load(Ordering::Acquire), 0);
        assert_eq!(options.restorer.capture_origin(), 4242);
        assert_eq!(captures.load(Ordering::Acquire), 1);
    }

    #[test]
    fn try_enqueue_warm_send_failure_returns_original_inputs() {
        let view = test_view(2);
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let expected_background = theme.background.clone();
        let expected_backdrop = theme.backdrop;
        let options = NativePopupOptions {
            restorer: Box::new(NoopFocusRestorer),
            hover_expand_delay_ms: Some(75),
            offscreen: false,
            ..NativePopupOptions::default()
        };
        let (sender, receiver) = mpsc::channel::<WarmCommand>();
        drop(receiver);

        let Err(inputs) =
            NativePopupWindow::enqueue_warm(sender, view, theme, (56, 78), options, 1234)
        else {
            panic!("send to a closed host channel must fail");
        };
        let (view, theme, options) = *inputs;
        assert_eq!(view.items.len(), 2);
        assert_eq!(theme.background, expected_background);
        assert_eq!(theme.backdrop, expected_backdrop);
        assert!(!options.offscreen);
        assert_eq!(options.hover_expand_delay_ms, Some(75));
        assert_eq!(options.restorer.capture_origin(), 0);
    }

    #[test]
    fn initial_frame_reconciles_dpi_layout_and_renders_once() {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = NativePopupWindow::new(
            test_view(8),
            &theme,
            (320, 240),
            NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        let initial_dpi = popup.dpi;
        let target_dpi = [96u32, 120, 144, 192]
            .into_iter()
            .find(|&dpi| dpi != initial_dpi)
            .expect("a different target DPI");
        assert_eq!(popup.renderer.as_ref().expect("renderer").render_count(), 0);
        let placement = popup.apply_window_dpi_layout(target_dpi);
        assert_eq!(popup.dpi, target_dpi);
        assert_eq!(popup.rendered_dpi, None);
        assert_eq!(
            popup.renderer.as_ref().expect("renderer").render_count(),
            0,
            "layout/DPI correction alone must not render"
        );
        popup.ensure_initial_frame().expect("render first frame");
        assert_eq!(
            popup.renderer.as_ref().expect("renderer").render_count(),
            1,
            "the reconciled first frame must render exactly once"
        );
        assert_eq!(popup.rendered_dpi, Some(target_dpi));
        popup.ensure_initial_frame().expect("already rendered");
        assert_eq!(
            popup.renderer.as_ref().expect("renderer").render_count(),
            1,
            "a frame already rendered for this DPI must not render again"
        );

        let surface = popup.renderer_surface().expect("surface");
        let (logical_w, logical_h) = popup.state.layout().size;
        assert_eq!(surface.width(), scale_px(logical_w, target_dpi).max(1));
        assert_eq!(surface.height(), scale_px(logical_h, target_dpi).max(1));
        assert_eq!(
            (placement.2, placement.3),
            (surface.width(), surface.height())
        );
        let (work_px, _) = monitor_work_area(popup.anchor);
        assert!(placement.0 >= work_px.left);
        assert!(placement.1 >= work_px.top);
        assert!(placement.0 + placement.2 <= work_px.right);
        assert!(placement.1 + placement.3 <= work_px.bottom);
        let scale = dpi_scale(target_dpi);
        let work_logical_w = (work_px.right - work_px.left).max(1) as f32 / scale;
        assert!(logical_w <= work_logical_w + 0.5);
    }

    #[test]
    fn prewarm_fonts_prepares_font_cache_without_allocating_surface() {
        let mut host = WarmPopupHost::new();
        assert!(host.renderer.surface().is_none());
        assert_eq!(host.renderer.font_cache_key(), None);
        host.prewarm_fonts(144, 14.0).expect("prewarm fonts");
        assert_eq!(host.renderer.font_cache_key(), Some((144, 140)));
        assert!(
            host.renderer.surface().is_none(),
            "font prewarm must not allocate an offscreen DIB"
        );
        let state = test_state(4);
        host.renderer
            .render(&state, 144)
            .expect("render after prewarm");
        assert_eq!(
            host.renderer.font_cache_key(),
            Some((144, 140)),
            "a matching first frame must reuse the prewarmed font cache"
        );
    }

    #[test]
    fn prewarm_with_custom_theme_prefills_fonts_and_appearance_without_surface() {
        enable_per_monitor_dpi_v2();
        let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        theme.background = "#F2F2F2".into();
        theme.backdrop = BackdropStyle::Acrylic;
        theme.rounded_corners = false;
        theme.font_size = 17.0;
        let mut host = WarmPopupHost::new();

        host.prewarm_with_theme(&theme)
            .expect("prewarm hidden host with theme");
        assert!(
            host.renderer.surface().is_none(),
            "theme prewarm must not allocate an offscreen DIB"
        );
        let (dpi, tenths) = host
            .renderer
            .font_cache_key()
            .expect("theme prewarm prepares the font cache");
        assert!(dpi >= 96);
        assert_eq!(tenths, 170, "theme font size must drive the font cache");

        let expected_appearance = PopupWindowAppearance::from_theme(&theme);
        assert_eq!(host.last_appearance(), Some(expected_appearance));
        assert_eq!(host.appearance_applications(), 1);

        let mut cursor = POINT::default();
        assert!(unsafe { GetCursorPos(&mut cursor) }.is_ok());
        let cursor = (cursor.x, cursor.y);
        let view = test_view(4);
        let open_options = || NativePopupOptions {
            restorer: Box::new(NoopFocusRestorer),
            on_shown: Some(Box::new(|| false)),
            offscreen: true,
            ..NativePopupOptions::default()
        };
        for _ in 0..2 {
            let outcome = host
                .open(WarmOpenRequest {
                    view: view.clone(),
                    theme: theme.clone(),
                    cursor,
                    options: open_options(),
                    origin_hwnd: 0,
                })
                .expect("warm open after theme prewarm");
            assert_eq!(outcome, NativePopupOutcome::Dismissed);
            assert_eq!(
                host.renderer.font_cache_key(),
                Some((dpi, tenths)),
                "a matching theme open must reuse the prewarmed font cache"
            );
            assert_eq!(host.last_appearance(), Some(expected_appearance));
            assert_eq!(
                host.appearance_applications(),
                1,
                "a matching theme open must not re-apply DWM appearance"
            );
        }
    }

    #[test]
    fn threshold_and_small_surface_are_not_timed_or_discarded() {
        assert!(matches!(
            OffscreenSurface::new(0, 1),
            Err(WinError::InvalidInput(_))
        ));
        assert!(matches!(
            OffscreenSurface::new(i32::MAX, i32::MAX),
            Err(WinError::InvalidInput(_))
        ));
        assert_eq!(
            OffscreenSurface::new(512, 512).expect("1 MiB").byte_len(),
            LARGE_SURFACE_BYTES
        );
        assert!(
            OffscreenSurface::new(512, 513)
                .expect("over 1 MiB")
                .byte_len()
                > LARGE_SURFACE_BYTES
        );
        let mut small = rendered_host(4, 96);
        assert!(!small.retains_large_surface());
        let dc = small.renderer.surface().expect("small").dc();
        let (tx, rx) = mpsc::channel();
        tx.send(WarmCommand::Shutdown).expect("queue shutdown");
        assert!(matches!(
            small.wait_for_command(&rx, Duration::ZERO),
            Ok(WarmCommand::Shutdown)
        ));
        assert_eq!(small.renderer.surface().expect("small").dc(), dc);
    }

    #[test]
    fn idle_timeout_releases_large_surface_and_rebuilds_on_next_render() {
        let mut host = rendered_host(20, 192);
        assert!(host.retains_large_surface());
        let (tx, rx) = mpsc::channel::<WarmCommand>();
        assert!(matches!(
            host.wait_for_command(&rx, Duration::ZERO),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(host.renderer.surface().is_none());
        assert!(!host.retains_large_surface());
        let rebuilt = host
            .renderer
            .render(&test_state(20), 192)
            .expect("rebuild surface");
        assert!(rebuilt.byte_len() > LARGE_SURFACE_BYTES);
        drop(tx);
    }

    #[test]
    fn queued_opens_reuse_surface_and_shutdown_or_disconnect_exit_immediately() {
        let mut host = rendered_host(20, 192);
        let surface = host.renderer.surface().expect("large surface");
        let (dc, bytes) = (surface.dc(), surface.byte_len());
        let (tx, rx) = mpsc::channel();
        for _ in 0..2 {
            let (reply, _reply_rx) = mpsc::channel();
            tx.send(WarmCommand::Open {
                request: Box::new(open_request()),
                reply,
            })
            .expect("queue open");
        }
        for _ in 0..2 {
            assert!(matches!(
                host.wait_for_command(&rx, LARGE_SURFACE_IDLE_TIMEOUT),
                Ok(WarmCommand::Open { .. })
            ));
        }
        let reused = host.renderer.surface().expect("reused surface");
        assert_eq!((reused.dc(), reused.byte_len()), (dc, bytes));
        tx.send(WarmCommand::Shutdown).expect("queue shutdown");
        assert!(matches!(
            host.wait_for_command(&rx, LARGE_SURFACE_IDLE_TIMEOUT),
            Ok(WarmCommand::Shutdown)
        ));
        drop(tx);
        assert!(matches!(
            host.wait_for_command(&rx, LARGE_SURFACE_IDLE_TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[derive(Default)]
    struct FakeImeState {
        alive: bool,
        disassociate_result: bool,
        disassociate_calls: usize,
        restore_calls: usize,
    }

    struct FakeImeAssociator {
        state: Rc<RefCell<FakeImeState>>,
    }

    impl FakeImeAssociator {
        fn create(alive: bool, disassociate_result: bool) -> (Self, Rc<RefCell<FakeImeState>>) {
            let state = Rc::new(RefCell::new(FakeImeState {
                alive,
                disassociate_result,
                ..FakeImeState::default()
            }));
            (
                Self {
                    state: Rc::clone(&state),
                },
                state,
            )
        }
    }

    impl PopupImeAssociator for FakeImeAssociator {
        fn is_window(&self) -> bool {
            self.state.borrow().alive
        }

        fn disassociate(&mut self) -> bool {
            let mut state = self.state.borrow_mut();
            state.disassociate_calls += 1;
            state.disassociate_result
        }

        fn restore_default(&mut self) -> bool {
            self.state.borrow_mut().restore_calls += 1;
            true
        }
    }

    #[test]
    fn ime_disassociation_applies_only_to_interactive_non_search_menus() {
        assert!(should_disassociate_ime(true, false));
        assert!(!should_disassociate_ime(true, true));
        assert!(!should_disassociate_ime(false, false));
        assert!(!should_disassociate_ime(false, true));

        for (interactive, search_enabled, expect) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
            (false, true, false),
        ] {
            let (fake, state) = FakeImeAssociator::create(true, true);
            {
                let mut guard = ImeAssociationGuard::new(fake);
                guard.prepare_show(interactive, search_enabled);
                let expected = usize::from(expect);
                assert_eq!(state.borrow().disassociate_calls, expected);
            }
            let expected = usize::from(expect);
            assert_eq!(state.borrow().restore_calls, expected);
        }
    }

    #[test]
    fn ime_association_guard_handles_early_exit_failure_and_destroy_safely() {
        // Early exit before ShowWindow: no IME calls at all.
        let (fake, state) = FakeImeAssociator::create(true, true);
        {
            let _guard = ImeAssociationGuard::new(fake);
            assert_eq!(state.borrow().disassociate_calls, 0);
        }
        assert_eq!(state.borrow().restore_calls, 0);

        // A failed detachment does not arm a later restore call.
        let (fake, state) = FakeImeAssociator::create(true, false);
        {
            let mut guard = ImeAssociationGuard::new(fake);
            guard.prepare_show(true, false);
            assert_eq!(state.borrow().disassociate_calls, 1);
        }
        assert_eq!(state.borrow().restore_calls, 0);

        // Detachment followed by HWND destruction: never call IMM on a dead HWND.
        let (fake, state) = FakeImeAssociator::create(true, true);
        {
            let mut guard = ImeAssociationGuard::new(fake);
            guard.prepare_show(true, false);
            state.borrow_mut().alive = false;
        }
        assert_eq!(state.borrow().disassociate_calls, 1);
        assert_eq!(state.borrow().restore_calls, 0);

        // Idempotent prepare/restore: at most one detach and one restore per popup run.
        let (fake, state) = FakeImeAssociator::create(true, true);
        {
            let mut guard = ImeAssociationGuard::new(fake);
            guard.prepare_show(true, false);
            guard.prepare_show(true, false);
            assert_eq!(state.borrow().disassociate_calls, 1);
            guard.restore_after_hide();
            assert_eq!(state.borrow().restore_calls, 1);
        }
        assert_eq!(state.borrow().restore_calls, 1);
    }

    #[test]
    fn ime_association_restores_reused_hwnd_before_next_searchable_menu() {
        let (fake, state) = FakeImeAssociator::create(true, true);
        {
            let mut guard = ImeAssociationGuard::new(fake);
            guard.prepare_show(true, false);
        }
        assert_eq!(state.borrow().disassociate_calls, 1);
        assert_eq!(state.borrow().restore_calls, 1);

        // The same retained HWND is reopened for a searchable menu: the previous popup's
        // drop already restored the default association, so no extra IMM calls are needed.
        {
            let mut guard = ImeAssociationGuard::new(FakeImeAssociator {
                state: Rc::clone(&state),
            });
            guard.prepare_show(true, true);
        }
        assert_eq!(state.borrow().disassociate_calls, 1);
        assert_eq!(state.borrow().restore_calls, 1);

        // Reopening a non-search menu detaches and restores the same HWND again.
        {
            let mut guard = ImeAssociationGuard::new(FakeImeAssociator {
                state: Rc::clone(&state),
            });
            guard.prepare_show(true, false);
            assert_eq!(state.borrow().disassociate_calls, 2);
            assert_eq!(state.borrow().restore_calls, 1);
        }
        assert_eq!(state.borrow().restore_calls, 2);
    }
}
