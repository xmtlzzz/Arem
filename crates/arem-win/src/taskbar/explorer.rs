//! Read-only detection of one selected local file in the foreground Explorer
//! view. Used by the taskbar worker for the custom-first gesture.

use std::path::Path;

use arem_core::{BehaviorConfig, MenuCaptureStats, MenuContext, TargetKind};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IDispatch, IServiceProvider,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_LINK};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IUIAutomationSelectionItemPattern, UIA_ListItemControlTypeId, UIA_SelectionItemPatternId,
};
use windows::Win32::UI::Shell::{
    IFolderView2, IShellBrowser, IShellItemArray, IShellWindows, IWebBrowser2, IWebBrowserApp,
    SID_STopLevelBrowser, SIGDN_FILESYSPATH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, GetParent,
    GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint,
};
use windows_core::{BOOL, Interface, PCWSTR, PWSTR};

use crate::{raw_handle, take_handle};

const DRIVE_FIXED: u32 = 3;

fn class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..len])
}

fn explorer_process(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    // SAFETY: `OpenProcess` succeeded, so `handle` is a valid owned handle and
    // this is the only owner; `take_handle` takes sole ownership of it.
    let process = unsafe { take_handle(handle) };
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(
            raw_handle(&process),
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
    }
    .is_err()
    {
        return false;
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    Path::new(&path)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
}

fn foreground_view(point: POINT) -> Option<(HWND, u32)> {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_invalid() || class(foreground) != "CabinetWClass" {
        return None;
    }
    let mut pid = 0u32;
    if unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) } == 0
        || pid == 0
        || !explorer_process(pid)
    {
        return None;
    }
    let hit = unsafe { WindowFromPoint(point) };
    if hit.is_invalid() || unsafe { GetAncestor(hit, GA_ROOT) } != foreground {
        return None;
    }
    let mut current = hit;
    let mut view = None;
    for _ in 0..64 {
        if class(current) == "SHELLDLL_DefView" {
            view = Some(current);
            break;
        }
        let Ok(parent) = (unsafe { GetParent(current) }) else {
            break;
        };
        if parent.is_invalid() || parent == current {
            break;
        }
        current = parent;
    }
    let view = view?;
    let mut view_pid = 0u32;
    if !unsafe { IsWindowVisible(view) }.as_bool()
        || unsafe { GetWindowThreadProcessId(view, Some(&mut view_pid)) } == 0
        || view_pid != pid
    {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(view, &mut rect) }.is_err()
        || point.x < rect.left
        || point.x >= rect.right
        || point.y < rect.top
        || point.y >= rect.bottom
    {
        return None;
    }
    Some((view, pid))
}

/// Finds the ListItem containing the pointer (including a hit on one of its
/// child elements) and verifies that it is currently selected.
fn selected_list_item(client: &super::Client, point: POINT, pid: u32) -> Option<String> {
    let walker = unsafe { client.automation.ControlViewWalker() }.ok()?;
    let mut element = unsafe { client.automation.ElementFromPoint(point) }.ok()?;
    for _ in 0..32 {
        if unsafe { element.CurrentControlType() }.ok()? == UIA_ListItemControlTypeId {
            if unsafe { element.CurrentProcessId() }.ok()? as u32 != pid {
                return None;
            }
            let pattern: IUIAutomationSelectionItemPattern =
                unsafe { element.GetCurrentPatternAs(UIA_SelectionItemPatternId) }.ok()?;
            if !unsafe { pattern.CurrentIsSelected() }.ok()?.as_bool() {
                return None;
            }
            let name = unsafe { element.CurrentName() }.ok()?.to_string();
            return (!name.is_empty()).then_some(name);
        }
        element = unsafe { walker.GetParentElement(&element) }.ok()?;
    }
    None
}

struct ShellPath(PWSTR);

impl Drop for ShellPath {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) };
        }
    }
}

fn local_file_drive(path: &str) -> Option<char> {
    let bytes = path.as_bytes();
    if bytes.len() < 4
        || bytes.len() > 4096
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
        || path.ends_with(['\\', '/'])
        || path[3..].contains(':')
    {
        return None;
    }
    for part in path[3..].split(['\\', '/']) {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        arem_core::create::validate_leaf(part).ok()?;
    }
    Some(bytes[0] as char)
}

fn fixed_drive(drive: char) -> bool {
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

fn shortcut(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["lnk", "url", "pif"]
                .iter()
                .any(|kind| extension.eq_ignore_ascii_case(kind))
        })
}

fn selected_path(items: &IShellItemArray) -> Option<String> {
    if unsafe { items.GetCount() }.ok()? != 1 {
        return None;
    }
    let item = unsafe { items.GetItemAt(0) }.ok()?;
    let raw = ShellPath(unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?);
    if raw.0.is_null() {
        return None;
    }
    let path = unsafe { raw.0.to_string() }.ok()?;
    let drive = local_file_drive(&path)?;
    if !fixed_drive(drive) || shortcut(&path) {
        return None;
    }
    // Only attributes of a verified local fixed-drive path are queried.
    let attributes =
        unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_LINK) }.ok()?;
    if attributes.0 & SFGAO_FILESYSTEM.0 == 0 || attributes.0 & (SFGAO_FOLDER.0 | SFGAO_LINK.0) != 0
    {
        return None;
    }
    Some(path)
}

struct DefViewScan {
    visible: usize,
    last: Option<HWND>,
}

unsafe extern "system" fn scan_visible_defview(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(lparam.0 as *mut DefViewScan) };
    if class(hwnd) == "SHELLDLL_DefView" && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        scan.visible += 1;
        scan.last = Some(hwnd);
    }
    BOOL(1)
}

fn unique_visible_defview(root: HWND, view_window: HWND) -> bool {
    if class(view_window) != "SHELLDLL_DefView"
        || !unsafe { IsWindowVisible(view_window) }.as_bool()
    {
        return false;
    }
    let mut scan = DefViewScan {
        visible: 0,
        last: None,
    };
    let scan_ptr = &mut scan as *mut DefViewScan;
    let enumerated = unsafe {
        EnumChildWindows(
            Some(root),
            Some(scan_visible_defview),
            LPARAM(scan_ptr as isize),
        )
    };
    enumerated.as_bool() && scan.visible == 1 && scan.last == Some(view_window)
}

fn browser_hwnd(dispatch: &IDispatch) -> Option<HWND> {
    let raw = dispatch
        .cast::<IWebBrowserApp>()
        .ok()
        .and_then(|browser| unsafe { browser.HWND().ok() })
        .or_else(|| {
            dispatch
                .cast::<IWebBrowser2>()
                .ok()
                .and_then(|browser| unsafe { browser.HWND().ok() })
        })?;
    let hwnd = HWND(raw.0 as *mut core::ffi::c_void);
    (!hwnd.is_invalid()).then_some(hwnd)
}

fn shell_selection(view_window: HWND) -> Option<String> {
    let root = unsafe { GetAncestor(view_window, GA_ROOT) };
    if root.is_invalid()
        || class(root) != "CabinetWClass"
        || !unique_visible_defview(root, view_window)
    {
        return None;
    }
    let shell_windows: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
    let enumerator: IEnumVARIANT = unsafe { shell_windows._NewEnum() }.ok()?.cast().ok()?;
    let mut matched = false;
    let mut selected = None;
    for _ in 0..256 {
        let mut value = [VARIANT::default()];
        let mut fetched = 0u32;
        let _ = unsafe { enumerator.Next(&mut value, &mut fetched) };
        if fetched == 0 {
            break;
        }
        let Ok(dispatch) = IDispatch::try_from(&value[0]) else {
            continue;
        };
        let Some(window) = browser_hwnd(&dispatch) else {
            continue;
        };
        if unsafe { GetAncestor(window, GA_ROOT) } != root {
            continue;
        }
        if matched {
            return None;
        }
        matched = true;
        let browser = dispatch
            .cast::<IServiceProvider>()
            .and_then(|provider| unsafe {
                provider.QueryService::<IShellBrowser>(&SID_STopLevelBrowser)
            })
            .or_else(|_| dispatch.cast::<IShellBrowser>());
        let Ok(browser) = browser else {
            continue;
        };
        let Ok(view) = (unsafe { browser.QueryActiveShellView() }) else {
            continue;
        };
        let folder: IFolderView2 = view.cast().ok()?;
        let items = unsafe { folder.GetSelection(false) }.ok()?;
        selected = Some(selected_path(&items)?);
    }
    selected
}

fn matches_name(name: &str, path: &str) -> bool {
    let path = Path::new(path);
    let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let lower = name.to_lowercase();
    [file_name, stem].into_iter().any(|candidate| {
        !candidate.is_empty()
            && (name == candidate
                || name.eq_ignore_ascii_case(candidate)
                || lower == candidate.to_lowercase())
    })
}

/// Returns a single selected local file only when the native custom-first
/// menu should handle the gesture. Never synthesizes input or writes state.
pub(super) fn probe(
    client: &super::Client,
    point: POINT,
    behavior: &BehaviorConfig,
) -> Option<MenuContext> {
    let (view, pid) = foreground_view(point)?;
    let item_name = selected_list_item(client, point, pid)?;
    let path = shell_selection(view)?;
    if !matches_name(&item_name, &path) {
        return None;
    }
    let path_ref = Path::new(&path);
    if !behavior.custom_first_matches(path_ref) {
        return None;
    }
    let directory = path_ref.parent()?.to_str()?.to_owned();
    let keys = crate::modifier_key_state();
    let context = MenuContext {
        targets: vec![TargetKind::File],
        paths: vec![path],
        directory: Some(directory),
        cursor_x: point.x,
        cursor_y: point.y,
        shift_down: keys.shift,
        ctrl_down: keys.ctrl,
        alt_down: keys.alt,
        win_down: keys.win,
        source_process: "explorer.exe".into(),
        window_class: "CabinetWClass".into(),
        capture: Some(Box::new(MenuCaptureStats {
            explorer_view: view.0 as usize as u64,
            ..Default::default()
        })),
        ..Default::default()
    };
    if behavior.excludes(&context) {
        return None;
    }
    Some(context)
}
