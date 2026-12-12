//! A dedicated notification-area window and message loop.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};

use arem_core::UiLocale;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NIN_SELECT,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CREATESTRUCTW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DispatchMessageW, EndMenu, GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
    HICON, HMENU, HWND_MESSAGE, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW,
    LoadImageW, MENU_ITEM_FLAGS, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
    PostQuitMessage, PostThreadMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
    SM_CYSMICON, SetForegroundWindow, SetWindowLongPtrW, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, UnregisterClassW, WM_APP, WM_CANCELMODE,
    WM_CLOSE, WM_CONTEXTMENU, WM_LBUTTONUP, WM_NCCREATE, WM_NCDESTROY, WM_NULL, WM_QUIT,
    WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_core::{Error, Owned, PCWSTR, w};

use crate::{OwnedWindow, WinError, cursor_pos, wide};

const WM_TRAY: u32 = WM_APP + 1;
const WM_STOP: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const APP_ICON_RESOURCE: PCWSTR = PCWSTR(1 as _);
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const ZH_CN: u8 = 0;
const EN_US: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    OpenStudio,
    PreviewMenu,
    ReloadConfig,
    ToggleEnabled,
    Exit,
}

pub struct TrayHandle {
    hwnd: isize,
    thread_id: u32,
    enabled: Arc<AtomicBool>,
    locale: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl TrayHandle {
    pub fn spawn() -> Result<(Self, Receiver<TrayEvent>), WinError> {
        let (events, receiver) = mpsc::channel();
        let (ready, startup) = mpsc::sync_channel(1);
        let enabled = Arc::new(AtomicBool::new(true));
        let locale = Arc::new(AtomicU8::new(ZH_CN));
        let worker_enabled = Arc::clone(&enabled);
        let worker_locale = Arc::clone(&locale);
        let thread = thread::Builder::new()
            .name("arem-tray".into())
            .spawn(move || {
                if let Err(err) = run_tray(events, worker_enabled, worker_locale, &ready) {
                    let _ = ready.try_send(Err(err));
                }
            })?;
        match startup.recv() {
            Ok(Ok((hwnd, thread_id))) => Ok((
                Self {
                    hwnd,
                    thread_id,
                    enabled,
                    locale,
                    thread: Some(thread),
                },
                receiver,
            )),
            failure => {
                let _ = thread.join();
                match failure {
                    Ok(Err(err)) => Err(err),
                    _ => Err(WinError::Unavailable(
                        "the tray thread stopped during startup",
                    )),
                }
            }
        }
    }

    /// Updates the check mark shown when opening the tray menu.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Updates the language used when opening the tray menu.
    pub fn set_locale(&self, locale: UiLocale) {
        let value = match locale {
            UiLocale::ZhCn => ZH_CN,
            UiLocale::EnUs => EN_US,
        };
        self.locale.store(value, Ordering::Relaxed);
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            if !thread.is_finished() {
                let owner = Some(HWND(self.hwnd as _));
                let _ = unsafe { PostMessageW(owner, WM_CANCELMODE, WPARAM(0), LPARAM(0)) };
                let posted = unsafe { PostMessageW(owner, WM_STOP, WPARAM(0), LPARAM(0)) };
                if posted.is_err() {
                    let _ = unsafe {
                        PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0))
                    };
                }
            }
            let _ = thread.join();
        }
    }
}

struct TrayState {
    events: Sender<TrayEvent>,
    enabled: Arc<AtomicBool>,
    locale: Arc<AtomicU8>,
    icon: Option<Owned<HICON>>,
    taskbar_created: u32,
    message_window: Cell<HWND>,
    menu_owner: Cell<HWND>,
    menu_open: Cell<bool>,
    version_four: Cell<bool>,
}

fn load_tray_icon() -> Result<Owned<HICON>, Error> {
    // Load a private small icon so the shell gets the pixel-fitted frame even
    // when GPUI has already cached the large window icon as a shared handle.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let handle = LoadImageW(
            Some(module.into()),
            APP_ICON_RESOURCE,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )?;
        Ok(Owned::new(HICON(handle.0)))
    }
}

fn run_tray(
    events: Sender<TrayEvent>,
    enabled: Arc<AtomicBool>,
    locale: Arc<AtomicU8>,
    ready: &SyncSender<Result<(isize, u32), WinError>>,
) -> Result<(), WinError> {
    let thread_id = unsafe { GetCurrentThreadId() };
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if taskbar_created == 0 {
        return Err(Error::from_thread().into());
    }
    let state = Box::new(TrayState {
        events,
        enabled,
        locale,
        icon: load_tray_icon()
            .inspect_err(|err| tracing::warn!(%err, "Could not load the Arem tray icon"))
            .ok(),
        taskbar_created,
        message_window: Cell::new(HWND::default()),
        menu_owner: Cell::new(HWND::default()),
        menu_open: Cell::new(false),
        version_four: Cell::new(false),
    });
    let class = WindowClass::register(thread_id)?;
    let callbacks = class.create_window(Some(HWND_MESSAGE), &state)?;
    state.message_window.set(callbacks.0);
    // A hidden top-level owner receives the Explorer restart broadcast and owns the popup.
    let owner = class.create_window(None, &state)?;
    state.menu_owner.set(owner.0);
    register_icon(&state)?;
    let _icon = TrayIcon(callbacks.0);
    if ready.send(Ok((owner.0.0 as isize, thread_id))).is_err() {
        return Ok(());
    }

    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            0 => return Ok(()),
            -1 => {
                tracing::warn!(error = %Error::from_thread(), "Arem tray message loop ended");
                return Ok(());
            }
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}

struct WindowClass {
    name: Vec<u16>,
    instance: HINSTANCE,
}

impl WindowClass {
    fn register(thread_id: u32) -> Result<Self, WinError> {
        let name = wide(format!("AremTrayWindow-{thread_id}"))?;
        let instance = HINSTANCE(unsafe { GetModuleHandleW(PCWSTR::null()) }?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..WNDCLASSW::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(Error::from_thread().into());
        }
        Ok(Self { name, instance })
    }

    fn create_window(
        &self,
        parent: Option<HWND>,
        state: &TrayState,
    ) -> Result<OwnedWindow, WinError> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(self.name.as_ptr()),
                w!("Arem"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                parent,
                None,
                Some(self.instance),
                Some((state as *const TrayState).cast()),
            )
        }?;
        Ok(OwnedWindow(hwnd))
    }
}

impl Drop for WindowClass {
    fn drop(&mut self) {
        let _ = unsafe { UnregisterClassW(PCWSTR(self.name.as_ptr()), Some(self.instance)) };
    }
}

struct TrayIcon(HWND);

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(self.0)) };
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..NOTIFYICONDATAW::default()
    }
}

fn register_icon(state: &TrayState) -> Result<(), WinError> {
    let mut data = icon_data(state.message_window.get());
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    data.hIcon = match state.icon.as_deref() {
        Some(icon) => *icon,
        None => unsafe { LoadIconW(None, IDI_APPLICATION) }?,
    };
    data.uCallbackMessage = WM_TRAY;
    let mut tooltip = [0u16; 128];
    for (out, unit) in tooltip.iter_mut().zip("Arem".encode_utf16()) {
        *out = unit;
    }
    data.szTip = tooltip;
    if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
        return Err(WinError::Unavailable(
            "could not add the Arem notification icon",
        ));
    }
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    state
        .version_four
        .set(unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) }.as_bool());
    Ok(())
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        let state = unsafe { (*create).lpCreateParams };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize as _) };
    }
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayState;
    // Both HWNDs are destroyed on this thread before the shared state is dropped.
    if let Some(state) = unsafe { state.as_ref() } {
        match message {
            WM_TRAY if hwnd == state.message_window.get() => {
                handle_icon_message(state, wparam, lparam);
                return LRESULT(0);
            }
            WM_STOP | WM_CLOSE => {
                if state.menu_open.get() {
                    let _ = unsafe { EndMenu() };
                }
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            message if message == state.taskbar_created && hwnd == state.menu_owner.get() => {
                if let Err(error) = register_icon(state) {
                    tracing::warn!(%error, "Arem could not restore the tray icon");
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn handle_icon_message(state: &TrayState, wparam: WPARAM, lparam: LPARAM) {
    let version_four = state.version_four.get();
    let icon_id = if version_four {
        (lparam.0 >> 16) as u16 as u32
    } else {
        wparam.0 as u32
    };
    if icon_id != ICON_ID {
        return;
    }
    let notification = lparam.0 as u16 as u32;
    match notification {
        NIN_SELECT | NIN_KEYSELECT => {
            let _ = state.events.send(TrayEvent::OpenStudio);
        }
        WM_LBUTTONUP if !version_four => {
            let _ = state.events.send(TrayEvent::OpenStudio);
        }
        WM_CONTEXTMENU if version_four => {
            let icon = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: state.message_window.get(),
                uID: ICON_ID,
                ..NOTIFYICONIDENTIFIER::default()
            };
            let anchor = unsafe { Shell_NotifyIconGetRect(&icon) }
                .ok()
                .filter(|rect| rect.right > rect.left && rect.bottom > rect.top)
                .map_or_else(cursor_pos, |rect| (rect.left, rect.top));
            show_menu(state, anchor);
        }
        WM_RBUTTONUP if !version_four => show_menu(state, cursor_pos()),
        _ => {}
    }
}

struct PopupMenu(HMENU);

impl Drop for PopupMenu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

const MENU_ITEMS: [(TrayEvent, PCWSTR, PCWSTR); 5] = [
    (
        TrayEvent::OpenStudio,
        w!("打开 Arem Studio(&S)"),
        w!("Open Arem &Studio"),
    ),
    (
        TrayEvent::PreviewMenu,
        w!("预览右键菜单(&P)"),
        w!("&Preview menu"),
    ),
    (
        TrayEvent::ReloadConfig,
        w!("重新加载配置(&R)"),
        w!("&Reload configuration"),
    ),
    (
        TrayEvent::ToggleEnabled,
        w!("启用 Arem(&E)"),
        w!("&Enabled"),
    ),
    (TrayEvent::Exit, w!("退出(&X)"), w!("E&xit")),
];

fn build_menu(enabled: bool, locale: u8) -> windows_core::Result<PopupMenu> {
    let menu = PopupMenu(unsafe { CreatePopupMenu() }?);
    for (index, (event, zh_cn, en_us)) in MENU_ITEMS.into_iter().enumerate() {
        if event == TrayEvent::Exit {
            unsafe { AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null()) }?;
        }
        let check = if event == TrayEvent::ToggleEnabled && enabled {
            MF_CHECKED
        } else {
            MENU_ITEM_FLAGS(0)
        };
        let label = if locale == EN_US { en_us } else { zh_cn };
        unsafe { AppendMenuW(menu.0, MF_STRING | check, index + 1, label) }?;
    }
    Ok(menu)
}

fn show_menu(state: &TrayState, (x, y): (i32, i32)) {
    if state.menu_open.get() {
        return;
    }
    let enabled = state.enabled.load(Ordering::Relaxed);
    let locale = state.locale.load(Ordering::Relaxed);
    let menu = match build_menu(enabled, locale) {
        Ok(menu) => menu,
        Err(error) => {
            tracing::warn!(%error, "Arem could not open the tray menu");
            return;
        }
    };
    let owner = state.menu_owner.get();
    state.menu_open.set(true);
    let command = unsafe {
        let _ = SetForegroundWindow(owner);
        let command = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            owner,
            None,
        )
        .0;
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        command
    };
    state.menu_open.set(false);
    if command > 0
        && let Some((event, _, _)) = MENU_ITEMS.get(command as usize - 1)
    {
        let _ = state.events.send(*event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuStringW, MF_BYCOMMAND};

    #[test]
    fn tray_handle_switches_the_native_menu_labels() {
        let locale = Arc::new(AtomicU8::new(ZH_CN));
        let tray = TrayHandle {
            hwnd: 0,
            thread_id: 0,
            enabled: Arc::new(AtomicBool::new(true)),
            locale: Arc::clone(&locale),
            thread: None,
        };
        assert_eq!(locale.load(Ordering::Relaxed), 0);
        for (language, value, labels) in [
            (
                UiLocale::EnUs,
                1,
                [
                    "Open Arem &Studio",
                    "&Preview menu",
                    "&Reload configuration",
                    "&Enabled",
                    "E&xit",
                ],
            ),
            (
                UiLocale::ZhCn,
                0,
                [
                    "打开 Arem Studio(&S)",
                    "预览右键菜单(&P)",
                    "重新加载配置(&R)",
                    "启用 Arem(&E)",
                    "退出(&X)",
                ],
            ),
        ] {
            tray.set_locale(language);
            assert_eq!(locale.load(Ordering::Relaxed), value);
            let menu = build_menu(true, locale.load(Ordering::Relaxed)).unwrap();
            for (index, label) in labels.into_iter().enumerate() {
                let mut buffer = [0u16; 64];
                let units = unsafe {
                    GetMenuStringW(menu.0, index as u32 + 1, Some(&mut buffer), MF_BYCOMMAND)
                };
                assert_eq!(String::from_utf16_lossy(&buffer[..units as usize]), label);
            }
        }
    }
}
