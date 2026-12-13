use std::path::Path;

use arem_core::{BuiltinCommand, MenuContext};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
    SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_COMMAND,
};
use windows_core::PWSTR;

use crate::{WinError, raw_handle, take_handle};

fn class(hwnd: HWND) -> String {
    let mut buf = [0; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub(super) fn select(ctx: &MenuContext, command: BuiltinCommand) -> Result<(), WinError> {
    const ALL: usize = 0x7021;
    const INVERT: usize = 0x7022;
    match command {
        BuiltinCommand::InvertSelection => send(ctx, INVERT),
        BuiltinCommand::SelectAll => send(ctx, ALL),
        // Revalidate the original view before each command.
        BuiltinCommand::SelectNone => send(ctx, ALL).and_then(|_| send(ctx, INVERT)),
        _ => Err(WinError::InvalidInput("Invalid selection command")),
    }
}

fn send(ctx: &MenuContext, id: usize) -> Result<(), WinError> {
    let missing = || WinError::Unavailable("The original Explorer view is unavailable");
    let raw = ctx
        .capture
        .as_deref()
        .map(|s| s.explorer_view)
        .unwrap_or_default();
    if raw == 0 || !ctx.source_process.eq_ignore_ascii_case("explorer.exe") {
        return Err(missing());
    }
    let view = HWND(usize::try_from(raw).map_err(|_| missing())? as _);
    let root = unsafe { GetAncestor(view, GA_ROOT) };
    let mut pid = 0;
    if root.is_invalid()
        || class(root) != ctx.window_class
        || unsafe { GetWindowThreadProcessId(view, Some(&mut pid)) } == 0
    {
        return Err(missing());
    }
    let process =
        unsafe { take_handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?) };
    let mut path = vec![0; 32768];
    let mut n = path.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            raw_handle(&process),
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut n,
        )?;
    }
    let path = String::from_utf16_lossy(&path[..n as usize]);
    if !Path::new(&path)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
        || class(view) != "SHELLDLL_DefView"
        || !unsafe { IsWindowVisible(view) }.as_bool()
    {
        return Err(missing());
    }
    // Undocumented DefView command (Wine shlobj.h). No global shortcuts,
    // foreground-window fallback, or retry on timeout (this is a toggle).
    let sent = unsafe {
        SendMessageTimeoutW(
            view,
            WM_COMMAND,
            WPARAM(id),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            1500,
            None,
        )
    };
    if sent.0 == 0 {
        return Err(missing());
    }
    Ok(())
}
