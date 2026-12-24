//! Lightweight custom Win32 popup window, IME/DPI/input event loop, accessibility fallback
//! eligibility check, and strictly offscreen smoke verification.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use arem_core::{MenuActionBinding, MenuView, ThemeConfig, ThemePreset, UiLocale};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HMODULE, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SetFocus, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetForegroundWindow, GetMessageW, GetWindowRect, HWND_TOPMOST, IDC_ARROW, IsWindow,
    IsWindowVisible, KillTimer, LoadCursorW, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
    RegisterClassExW, SPI_GETSCREENREADER, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, SystemParametersInfoW, TranslateMessage, WM_APP, WM_CLOSE, WM_NULL, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{BOOL, w};

use crate::WinError;
use crate::window::{
    PopupPlacement, PopupWindowAppearance, apply_popup_window_appearance, clamp_popup_rect,
    monitor_work_area, place_in_work_area, request_popup_foreground,
};

use super::icon_pack::NativeIconPack;
use super::layout::{dpi_scale, scale_px};
use super::render::{NativeMenuRenderer, OffscreenSurface};
use super::session::{
    ExpandDispatch, FocusRestorer, NativeBranchSession, NativeDispatchGuard, NativePopupOutcome,
    Win32FocusRestorer, finalize_popup_outcome,
};
use super::state::{ActiveSelection, MenuKey, NativeMenuState, StateOutcome};
use super::theme::{NativeMenuPalette, NativePaletteOverrides, is_system_high_contrast};

mod flyout;
mod warm_host;
mod wndproc;

#[cfg(test)]
mod tests;

pub(super) use warm_host::WarmOpenRequest;
#[cfg(test)]
pub(super) use warm_host::WarmPopupHost;
use warm_host::{WarmCommand, WarmEnqueueResult, warm_popup_host_sender};
pub use warm_host::{
    prewarm_popup_host, prewarm_popup_host_for_locale, prewarm_popup_host_with_theme,
    shutdown_warm_popup_host,
};
use wndproc::popup_wnd_proc;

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
/// Default mouse-hover delay before a submenu expands (`150 ms`).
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
const IACE_DEFAULT: u32 = 0x0010;

type Himc = isize;

windows_core::link!("imm32.dll" "system" fn ImmAssociateContextEx(
    hwnd: HWND,
    himc: Himc,
    flags: u32,
) -> BOOL);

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
    register_popup_class(instance, w!("AremNativePopupWindow"), Some(popup_wnd_proc))?;
    register_popup_class(instance, flyout::CLASS, Some(flyout::wnd_proc))?;
    let _ = POPUP_WINDOW_CLASS.set(());
    Ok(())
}

fn register_popup_class(
    instance: HMODULE,
    name: windows_core::PCWSTR,
    proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC,
) -> Result<(), WinError> {
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: proc,
        hInstance: instance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: name,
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
    /// Locale for fixed Win32 native menu labels.
    pub locale: UiLocale,
    /// Mouse-hover delay before a submenu expands (`0..=600 ms`).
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
            locale: UiLocale::ZhCn,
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
    pub target_after_hover: Option<usize>,
    pub timer_active_after_hover: bool,
    pub pending_after_hover: bool,
    pub cancelled_on_move_away: bool,
    pub target_after_move_away: Option<usize>,
    pub timer_active_after_move_away: bool,
    pub pending_after_move_away: bool,
    pub cancelled_on_leave: bool,
    pub timer_active_after_leave: bool,
    pub target_after_leave: Option<usize>,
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
    hover_target: Option<usize>,
    flyouts: Vec<flyout::Flyout>,
    spare_flyouts: Vec<flyout::Flyout>,
    hover_depth: usize,
    keyboard_depth: usize,
    focus_on_open: bool,
    icon_pack: NativeIconPack,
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
            locale,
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
        let mut state = NativeMenuState::new(view, palette, Some(work_logical));
        state.set_locale(locale);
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
            flyouts: Vec::new(),
            spare_flyouts: Vec::new(),
            hover_depth: 0,
            keyboard_depth: 0,
            focus_on_open: false,
            icon_pack,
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
        let work = monitor_work_area(self.anchor).0;
        self.layout_on_monitor(win_dpi, self.anchor, work)
    }

    fn layout_on_monitor(&mut self, dpi: u32, point: POINT, work: RECT) -> (i32, i32, i32, i32) {
        let scale = dpi_scale(dpi);
        let old_size = self.state.layout().size;
        let old_scroll = self.state.scroll_offset();
        self.state.set_work_area(Some((
            work.right.saturating_sub(work.left).max(1) as f32 / scale,
            work.bottom.saturating_sub(work.top).max(1) as f32 / scale,
        )));
        let (width, height) = self.state.layout().size;
        if self.dpi != dpi
            || old_size != (width, height)
            || (self.state.scroll_offset() - old_scroll).abs() > 0.01
        {
            self.rendered_dpi = None;
        }
        self.dpi = dpi;
        let p = place_in_work_area(point, width, height, work, scale);
        (p.x, p.y, p.width, p.height)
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
        appearance.clip_shadowless(hwnd.0 as isize);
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
                request_popup_foreground(hwnd);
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
            if self.handle_flyout_input(hwnd, &msg) {
                continue;
            }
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
        self.focus_on_open = false;
    }

    /// Applies a new hovered submenu row: cancels any pending timer first, then either expands
    /// immediately (`hover_expand_delay_ms == 0`, avoiding `USER_TIMER_MINIMUM`) or arms exactly
    /// one `HOVER_EXPAND_TIMER_ID` timer for the configured delay.
    ///
    /// Returns the delay handed to `SetTimer` when a timer is armed (`None` for immediate
    /// expansion or no armed timer) so tests can verify the configured clamp end to end.
    fn update_hover_target(&mut self, hwnd: HWND, target: Option<usize>) -> Option<u32> {
        if target == self.hover_target {
            return None;
        }
        if self.hover_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
            self.hover_timer_active = false;
        }
        self.cancel_hover_request();
        self.focus_on_open = false;
        self.hover_target = target;
        let item_index = target?;
        if self
            .flyouts
            .get(self.hover_depth)
            .is_some_and(|f| f.index == item_index)
        {
            return None;
        }
        if self.session.is_none()
            && self
                .panel(self.hover_depth)
                .hovered_deferred_item()
                .is_some()
        {
            return None;
        }
        if self.hover_expand_delay_ms == 0 {
            // Immediate hover expansion: Win32 timers have a 10ms `USER_TIMER_MINIMUM`, so a
            // zero delay is served synchronously instead of arming a timer that can never be
            // more precise than the OS floor.
            self.expand_hover(hwnd);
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

    fn finish(&mut self, hwnd: HWND, outcome: StateOutcome) {
        self.finalize(hwnd, hwnd.0 as isize, outcome);
    }

    /// Shared terminal path. `popup_hwnd` is `0` when the HWND is already being destroyed,
    /// which tells the focus restorer to skip its `ShowWindow(SW_HIDE)` step.
    fn finalize(&mut self, hwnd: HWND, popup_hwnd: isize, outcome: StateOutcome) {
        self.flyouts.clear();
        self.spare_flyouts.clear();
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
        self.state
            .palette()
            .popup_appearance()
            .clip_shadowless(hwnd.0 as isize);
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
                self.refresh_branch(hwnd);
            }
            StateOutcome::Activated(binding) => {
                self.finish(hwnd, StateOutcome::Activated(binding));
            }
            StateOutcome::Dismissed => self.finish(hwnd, StateOutcome::Dismissed),
        }
    }

    fn refresh_branch(&mut self, hwnd: HWND) {
        for f in &mut self.flyouts {
            f.state.sync_view(&self.state);
        }
        // Hover only populates a child. Never reposition the root under the pointer.
        if self.hover_target.is_some() {
            self.open_ready_flyout(hwnd);
        } else {
            self.sync_window_and_repaint(hwnd);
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
            self.refresh_branch(hwnd);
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
            let [bg_b, bg_g, bg_r, _] = palette.fill_color().to_premultiplied_bgra();
            if corner_bg.r != bg_r || corner_bg.g != bg_g || corner_bg.b != bg_b {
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

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WatchAction {
    None,
    Escape,
    Dismiss,
}

pub(super) fn popup_watch_action(
    presses: [bool; 4],
    lost_foreground: bool,
    active: bool,
    pointer_inside: impl FnOnce() -> bool,
) -> WatchAction {
    let [left, right, middle, escape] = presses;
    // The 16 ms watch also runs while idle. Only hit-test on a new press.
    if lost_foreground || ((left || right || middle) && !pointer_inside()) {
        WatchAction::Dismiss
    } else if escape && !active {
        // When Explorer keeps focus we don't receive WM_KEYDOWN.
        WatchAction::Escape
    } else {
        WatchAction::None
    }
}
