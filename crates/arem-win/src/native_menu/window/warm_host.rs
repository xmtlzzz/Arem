//! Warm popup host thread and its reusable hidden popup window lifecycle.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use arem_core::{MenuView, ThemeConfig, UiLocale};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GWLP_USERDATA, GetCursorPos, IsWindow, SetWindowLongPtrW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::w;

use crate::WinError;
use crate::window::{PopupWindowAppearance, apply_popup_window_appearance, monitor_work_area};

use super::super::render::{LARGE_SURFACE_BYTES, NativeMenuRenderer};
use super::super::session::NativePopupOutcome;
use super::super::theme::NativeMenuPalette;
use super::{
    LARGE_SURFACE_IDLE_TIMEOUT, NativePopupOptions, NativePopupWindow, WindowRetention,
    enable_per_monitor_dpi_v2, ensure_popup_window_class,
};

/// One interactive popup request forwarded to the warm host worker thread.
pub(in crate::native_menu) struct WarmOpenRequest {
    pub(in crate::native_menu) view: MenuView,
    pub(in crate::native_menu) theme: ThemeConfig,
    pub(in crate::native_menu) cursor: (i32, i32),
    pub(in crate::native_menu) options: NativePopupOptions,
    pub(in crate::native_menu) origin_hwnd: isize,
}

pub(super) type WarmEnqueueResult = Result<
    mpsc::Receiver<Result<NativePopupOutcome, WinError>>,
    Box<(MenuView, ThemeConfig, NativePopupOptions)>,
>;

pub(super) enum WarmCommand {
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
pub(in crate::native_menu) struct WarmPopupHost {
    hwnd: Option<HWND>,
    pub(super) renderer: NativeMenuRenderer,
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
    pub(in crate::native_menu) fn new() -> Self {
        Self {
            hwnd: None,
            renderer: NativeMenuRenderer::with_shared_icons(),
            last_appearance: None,
            appearance_applications: 0,
        }
    }

    #[cfg(test)]
    pub(in crate::native_menu) fn hwnd(&self) -> Option<HWND> {
        self.hwnd
    }

    #[cfg(test)]
    pub(in crate::native_menu) fn last_appearance(&self) -> Option<PopupWindowAppearance> {
        self.last_appearance
    }

    #[cfg(test)]
    pub(in crate::native_menu) fn appearance_applications(&self) -> usize {
        self.appearance_applications
    }

    #[cfg(test)]
    pub(in crate::native_menu) fn renderer(&self) -> &NativeMenuRenderer {
        &self.renderer
    }

    pub(super) fn prewarm_fonts(&mut self, dpi: u32, font_size: f32) -> Result<(), WinError> {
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

    pub(super) fn retains_large_surface(&self) -> bool {
        self.renderer
            .surface()
            .is_some_and(|surface| surface.byte_len() > LARGE_SURFACE_BYTES)
    }

    pub(super) fn wait_for_command(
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

    pub(in crate::native_menu) fn open(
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
    prewarm_popup_host_for_locale(theme, UiLocale::default());
}

/// Include the configured language when preparing the first frame.
pub fn prewarm_popup_host_for_locale(theme: &ThemeConfig, locale: UiLocale) {
    let _ = warm_popup_host_sender_with(Some((theme, locale)));
}

/// Returns the warm host sender, spawning `"arem-native-popup-host"` on first use.
pub(super) fn warm_popup_host_sender() -> Option<mpsc::Sender<WarmCommand>> {
    warm_popup_host_sender_with(None)
}

fn warm_popup_host_sender_with(
    prewarm_theme: Option<(&ThemeConfig, UiLocale)>,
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
    let prewarm_theme = prewarm_theme.map(|(theme, locale)| (theme.clone(), locale));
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

fn run_warm_popup_host(
    receiver: mpsc::Receiver<WarmCommand>,
    prewarm_theme: Option<(ThemeConfig, UiLocale)>,
) {
    enable_per_monitor_dpi_v2();
    let mut host = WarmPopupHost::new();
    let mut queued = None;
    if let Some((theme, locale)) = prewarm_theme {
        if let Err(error) = host.prewarm_with_theme(&theme) {
            tracing::debug!(%error, "Could not prewarm the warm native popup host");
        } else if locale == UiLocale::ZhCn {
            // Never put optional font work ahead of an already queued popup.
            queued = receiver.try_recv().ok();
            if queued.is_none() {
                host.renderer.prewarm_chinese_text();
            }
        }
    }
    loop {
        let command = match queued.take().map_or_else(
            || host.wait_for_command(&receiver, LARGE_SURFACE_IDLE_TIMEOUT),
            Ok,
        ) {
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
