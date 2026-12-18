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
use windows::Win32::System::Variant::{VARIANT, VT_DISPATCH, VT_I4};
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromPoint, IAccessible, ROLE_SYSTEM_LIST, ROLE_SYSTEM_LISTITEM,
    ROLE_SYSTEM_WINDOW,
};
use windows::Win32::UI::Shell::{
    IFolderView2, IShellBrowser, IShellItemArray, IShellWindows, IWebBrowser2, IWebBrowserApp,
    SID_STopLevelBrowser, SIGDN_FILESYSPATH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EnumChildWindows, GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow,
    GetParent, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, STATE_SYSTEM_SELECTED,
    WindowFromPoint,
};
use windows_core::{BOOL, BSTR, Interface, PCWSTR, PWSTR};

use crate::{raw_handle, take_handle};

const DRIVE_FIXED: u32 = 3;
const MAX_ACCESSIBLE_PARENTS: usize = 16;
const MAX_PROCESS_PATH: usize = 1024;

fn ascii_eq(value: &[u16], expected: &str, ignore_case: bool) -> bool {
    !expected.is_empty()
        && value.len() == expected.len()
        && value.iter().zip(expected.bytes()).all(|(&unit, byte)| {
            unit < 0x80
                && if ignore_case {
                    (unit as u8).eq_ignore_ascii_case(&byte)
                } else {
                    unit as u8 == byte
                }
        })
}

fn file_name_component(path: &[u16]) -> &[u16] {
    let start = path
        .iter()
        .rposition(|&unit| unit == b'\\' as u16 || unit == b'/' as u16)
        .map_or(0, |index| index + 1);
    &path[start..]
}

fn class_is(hwnd: HWND, expected: &str) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return false;
    }
    let len = len as usize;
    len <= buf.len() && ascii_eq(&buf[..len], expected, false)
}

fn explorer_process(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    // SAFETY: `OpenProcess` succeeded, so `handle` is a valid owned handle and
    // this is the only owner; `take_handle` takes sole ownership of it.
    let process = unsafe { take_handle(handle) };
    let mut path = [0u16; MAX_PROCESS_PATH];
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
    let len = len as usize;
    len <= path.len() && ascii_eq(file_name_component(&path[..len]), "explorer.exe", true)
}

fn foreground_view(point: POINT) -> Option<(HWND, u32)> {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_invalid() || !class_is(foreground, "CabinetWClass") {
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
    let mut hit_pid = 0u32;
    if unsafe { GetWindowThreadProcessId(hit, Some(&mut hit_pid)) } == 0 || hit_pid != pid {
        return None;
    }
    let mut current = hit;
    let mut view = None;
    for _ in 0..64 {
        if class_is(current, "SHELLDLL_DefView") {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildTarget {
    SelfObject,
    Child(i32),
    Dispatch,
}

fn variant_i32(variant: &VARIANT) -> Option<i32> {
    if variant.vt() != VT_I4 {
        return None;
    }
    // SAFETY: `vt` was checked above, so the payload is the `VT_I4` value.
    Some(unsafe { variant.Anonymous.Anonymous.Anonymous.lVal })
}

fn child_target(variant: &VARIANT) -> Option<ChildTarget> {
    match variant.vt() {
        VT_I4 => {
            let id = variant_i32(variant)?;
            if id == CHILDID_SELF as i32 {
                Some(ChildTarget::SelfObject)
            } else if id > 0 {
                Some(ChildTarget::Child(id))
            } else {
                None
            }
        }
        VT_DISPATCH => Some(ChildTarget::Dispatch),
        _ => None,
    }
}

fn is_list_item_role(role: i32) -> bool {
    role == ROLE_SYSTEM_LISTITEM as i32
}

fn is_selected_state(state: i32) -> bool {
    state >= 0 && (state as u32 & STATE_SYSTEM_SELECTED) != 0
}

fn parent_walk_stops(role: i32) -> bool {
    role == ROLE_SYSTEM_LIST as i32 || role == ROLE_SYSTEM_WINDOW as i32
}

fn accessible_role(acc: &IAccessible, child: &VARIANT) -> Option<i32> {
    let role = unsafe { acc.get_accRole(child) }.ok()?;
    variant_i32(&role)
}

fn selected_list_item_name(acc: &IAccessible, child: &VARIANT) -> Option<BSTR> {
    let state = unsafe { acc.get_accState(child) }.ok()?;
    if !is_selected_state(variant_i32(&state)?) {
        return None;
    }
    let name = unsafe { acc.get_accName(child) }.ok()?;
    if name.is_empty() || name.contains(&0) {
        return None;
    }
    Some(name)
}

fn walk_parent_chain(mut acc: IAccessible) -> Option<BSTR> {
    let self_child = VARIANT::from(CHILDID_SELF as i32);
    let mut seen = [0usize; MAX_ACCESSIBLE_PARENTS];
    for depth in 0..MAX_ACCESSIBLE_PARENTS {
        let raw = acc.as_raw() as usize;
        if seen[..depth].contains(&raw) {
            return None;
        }
        seen[depth] = raw;
        let role = accessible_role(&acc, &self_child)?;
        if is_list_item_role(role) {
            return selected_list_item_name(&acc, &self_child);
        }
        if parent_walk_stops(role) {
            return None;
        }
        let parent = unsafe { acc.accParent() }.ok()?;
        let next: IAccessible = parent.cast().ok()?;
        acc = next;
    }
    None
}

/// Finds the ListItem containing the pointer (including a hit on one of its
/// child elements) and verifies that it is currently selected.
fn selected_list_item(point: POINT) -> Option<BSTR> {
    let mut accessible: Option<IAccessible> = None;
    let mut child = VARIANT::default();
    unsafe { AccessibleObjectFromPoint(point, &mut accessible, &mut child) }.ok()?;
    let acc = accessible?;
    match child_target(&child)? {
        ChildTarget::SelfObject => walk_parent_chain(acc),
        ChildTarget::Child(id) => {
            let varchild = VARIANT::from(id);
            let role = accessible_role(&acc, &varchild)?;
            if is_list_item_role(role) {
                selected_list_item_name(&acc, &varchild)
            } else {
                drop(varchild);
                walk_parent_chain(acc)
            }
        }
        ChildTarget::Dispatch => {
            let dispatch = IDispatch::try_from(&child).ok()?;
            let child_acc: IAccessible = dispatch.cast().ok()?;
            walk_parent_chain(child_acc)
        }
    }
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
    if class_is(hwnd, "SHELLDLL_DefView") && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        scan.visible += 1;
        scan.last = Some(hwnd);
    }
    BOOL(1)
}

fn unique_visible_defview(root: HWND, view_window: HWND) -> bool {
    if !class_is(view_window, "SHELLDLL_DefView")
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
        || !class_is(root, "CabinetWClass")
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

fn name_matches_candidate(name: &[u16], candidate: &str) -> bool {
    if name.is_empty() || candidate.is_empty() {
        return false;
    }
    if name.iter().copied().eq(candidate.encode_utf16()) {
        return true;
    }
    if name.iter().all(|&unit| unit < 0x80) && candidate.is_ascii() {
        return name.len() == candidate.len()
            && name
                .iter()
                .zip(candidate.bytes())
                .all(|(&unit, byte)| (unit as u8).eq_ignore_ascii_case(&byte));
    }
    String::from_utf16_lossy(name).to_lowercase() == candidate.to_lowercase()
}

fn matches_name(name: &[u16], path: &str) -> bool {
    let path = Path::new(path);
    let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    [file_name, stem]
        .into_iter()
        .any(|candidate| name_matches_candidate(name, candidate))
}

/// Returns a single selected local file only when the native custom-first
/// menu should handle the gesture. Never synthesizes input or writes state.
pub(super) fn probe(point: POINT, behavior: &BehaviorConfig) -> Option<MenuContext> {
    let (view, _) = foreground_view(point)?;
    let item_name = selected_list_item(point)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn child_target_requires_i4_self_or_positive_child() {
        let self_child = VARIANT::from(CHILDID_SELF as i32);
        assert_eq!(variant_i32(&self_child), Some(0));
        assert_eq!(child_target(&self_child), Some(ChildTarget::SelfObject));

        let child = VARIANT::from(9i32);
        assert_eq!(variant_i32(&child), Some(9));
        assert_eq!(child_target(&child), Some(ChildTarget::Child(9)));

        assert_eq!(child_target(&VARIANT::from(-1i32)), None);
        assert_eq!(child_target(&VARIANT::default()), None);
        assert_eq!(variant_i32(&VARIANT::from(9i16)), None);
        assert_eq!(child_target(&VARIANT::from(9i16)), None);
    }

    #[test]
    fn role_state_and_parent_stop_are_strict() {
        assert!(is_list_item_role(ROLE_SYSTEM_LISTITEM as i32));
        assert!(!is_list_item_role(ROLE_SYSTEM_LIST as i32));
        assert!(is_selected_state(STATE_SYSTEM_SELECTED as i32));
        assert!(is_selected_state((STATE_SYSTEM_SELECTED | 0x20) as i32));
        assert!(!is_selected_state(0));
        assert!(!is_selected_state(-1));
        assert!(parent_walk_stops(ROLE_SYSTEM_LIST as i32));
        assert!(parent_walk_stops(ROLE_SYSTEM_WINDOW as i32));
        assert!(!parent_walk_stops(ROLE_SYSTEM_LISTITEM as i32));
    }

    #[test]
    fn names_match_shell_file_names_and_stems() {
        assert!(matches_name(&wide("report.txt"), r"C:\demo\report.txt"));
        assert!(matches_name(&wide("REPORT"), r"C:\demo\report.txt"));
        assert!(matches_name(&wide("report.txt"), r"C:\demo\Report.TXT"));
        assert!(matches_name(&wide("ångström"), r"C:\demo\ÅNGSTRÖM.txt"));
        assert!(matches_name(&wide("Ångström"), r"C:\demo\ångström.txt"));
        assert!(!matches_name(&[], r"C:\demo\report.txt"));
        assert!(!matches_name(&wide("other.txt"), r"C:\demo\report.txt"));
        assert!(!matches_name(&wide("report"), r"C:\demo"));
    }

    #[test]
    fn local_file_drive_requires_absolute_clean_leaf_path() {
        assert_eq!(local_file_drive(r"C:\demo\report.txt"), Some('C'));
        assert_eq!(local_file_drive(r"D:/demo/file.md"), Some('D'));
        assert_eq!(local_file_drive(r"C:\demo\..\report.txt"), None);
        assert_eq!(local_file_drive(r"C:\demo\.\report.txt"), None);
        assert_eq!(local_file_drive(r"C:\demo\"), None);
        assert_eq!(local_file_drive(r"C:demo\report.txt"), None);
        assert_eq!(local_file_drive(r"\\server\share\report.txt"), None);
        assert_eq!(local_file_drive(r"C:\demo\bad:name.txt"), None);
        assert_eq!(local_file_drive("C:"), None);
    }

    #[test]
    fn process_path_helpers_compare_only_file_name() {
        let path = wide(r"C:\Windows\explorer.exe");
        let expected = wide("explorer.exe");
        assert_eq!(file_name_component(&path), expected.as_slice());
        assert!(ascii_eq(file_name_component(&path), "explorer.exe", true));
        assert!(ascii_eq(
            file_name_component(&wide(r"C:\Windows\EXPLORER.EXE")),
            "explorer.exe",
            true
        ));
        assert!(!ascii_eq(
            file_name_component(&wide(r"C:\Windows\notexplorer.exe")),
            "explorer.exe",
            true
        ));
        assert!(!ascii_eq(
            file_name_component(&wide(r"C:\Windows\explorer.exe.bak")),
            "explorer.exe",
            true
        ));
        assert!(!ascii_eq(file_name_component(&[]), "explorer.exe", true));
        assert!(ascii_eq(&wide("CabinetWClass"), "CabinetWClass", false));
        assert!(!ascii_eq(&wide("cabinetwclass"), "CabinetWClass", false));
    }
}
