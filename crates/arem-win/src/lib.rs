//! Arem Windows integration for IPC, Explorer settings, popup windows, and the tray.

#![cfg(windows)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use thiserror::Error;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

mod create;
pub mod dialog;
pub mod file_lock;
mod file_tools;
pub mod icon;
mod integrity;
pub mod native_menu;
pub mod pipe;
pub mod registry;
pub mod taskbar;
pub mod tray;
pub mod window;

pub use dialog::{pick_executable_file, pick_folder};
pub use file_lock::find_locking_processes;
pub use icon::{extract_icon_spec_rgba, extract_path_icon_rgba, hbitmap_to_rgba};
pub use integrity::is_low_integrity_process;
pub use pipe::{PipeClient, PipeServer};
pub use registry::{
    AREM_COM_CLSID, ClassicMenuState, HookRegistrationStatus, StartupStatus,
    WIN11_CLASSIC_MENU_CLSID, is_win11_classic_menu_enabled, query_hook_status,
    query_startup_status, register_hook_dll, remove_arem_startup, restart_explorer,
    same_windows_path, set_startup_enabled, set_win11_classic_menu, toggle_file_extensions,
    toggle_hidden_files, unregister_hook_dll,
};
pub use tray::{TrayEvent, TrayHandle};
pub use window::{
    ModifierState, PopupPlacement, PopupWindowAppearance, apply_popup_window_appearance,
    apply_popup_window_style, clamp_popup_rect, cursor_pos, execute_action_windows,
    get_clipboard_text, hide_window, modifier_key_state, move_and_show_popup, set_clipboard_text,
    shell_execute,
};

#[derive(Debug, Error)]
pub enum WinError {
    #[error(transparent)]
    Windows(#[from] windows_core::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Execution(#[from] arem_core::ExecutionError),
    #[error("{0}")]
    InvalidInput(&'static str),
    #[error("ShellExecuteW failed with code {0}")]
    ShellExecute(isize),
    #[error("{0}")]
    Unavailable(&'static str),
}

fn wide(value: impl AsRef<OsStr>) -> Result<Vec<u16>, WinError> {
    let mut utf16: Vec<_> = value.as_ref().encode_wide().collect();
    if utf16.contains(&0) {
        return Err(WinError::InvalidInput("text contains a NUL character"));
    }
    utf16.push(0);
    Ok(utf16)
}

fn raw_handle(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

// The incoming handle must be valid, uniquely owned, and closed with CloseHandle.
unsafe fn take_handle(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

struct OwnedWindow(HWND);

impl Drop for OwnedWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
