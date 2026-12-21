//! Read-only detection of one selected local file or opted-in regular folder
//! in the foreground Explorer view. Used by the taskbar worker for the
//! custom-first gesture.

use std::path::Path;
use std::time::{Duration, Instant};

use arem_core::eval::common_directory;
use arem_core::{BehaviorConfig, MenuCaptureStats, MenuContext, TargetKind, extension_in_group};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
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
    IFolderView2, IShellBrowser, IShellItem, IShellItemArray, IShellWindows, IWebBrowser2,
    IWebBrowserApp, SID_STopLevelBrowser, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EnumChildWindows, GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow,
    GetParent, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, STATE_SYSTEM_SELECTED,
    WindowFromPoint,
};
use windows_core::{BOOL, BSTR, Interface, PCWSTR, PWSTR};

use super::within_jitter;
use crate::{raw_handle, take_handle};

const DRIVE_FIXED: u32 = 3;
pub(super) const MIN_MULTI_SELECTION: usize = 2;
pub(super) const MAX_MULTI_SELECTION: usize = 64;
const MAX_ACCESSIBLE_PARENTS: usize = 16;
const MAX_PROCESS_PATH: usize = 1024;
const BROWSER_TTL: Duration = Duration::from_secs(1);
const LIST_ITEM_TTL: Duration = Duration::from_secs(1);
const STATE_SYSTEM_INVISIBLE: u32 = 0x0000_8000;
const STATE_SYSTEM_OFFSCREEN: u32 = 0x0001_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
struct ViewKey {
    root: HWND,
    view: HWND,
    pid: u32,
}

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

/// Lightweight foreground check for the idle probe loop. It only reads the
/// foreground window class, so a non-Explorer foreground performs no COM,
/// process-handle, or point-hit work. Further verification of the process and
/// shell view happens only when a custom-first probe actually runs.
pub(super) fn foreground_is_explorer() -> bool {
    let foreground = unsafe { GetForegroundWindow() };
    !foreground.is_invalid() && class_is(foreground, "CabinetWClass")
}

fn foreground_view(point: POINT) -> Option<ViewKey> {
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
    Some(ViewKey {
        root: foreground,
        view,
        pid,
    })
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

fn is_visible_selected_state(state: i32) -> bool {
    is_selected_state(state)
        && (state as u32 & (STATE_SYSTEM_INVISIBLE | STATE_SYSTEM_OFFSCREEN)) == 0
}

fn point_in_rect(point: POINT, left: i32, top: i32, width: i32, height: i32) -> bool {
    if width <= 0 || height <= 0 {
        return false;
    }
    let x = i64::from(point.x);
    let y = i64::from(point.y);
    let left = i64::from(left);
    let top = i64::from(top);
    x >= left && x < left + i64::from(width) && y >= top && y < top + i64::from(height)
}

fn parent_walk_stops(role: i32) -> bool {
    role == ROLE_SYSTEM_LIST as i32 || role == ROLE_SYSTEM_WINDOW as i32
}

fn accessible_role(acc: &IAccessible, child: &VARIANT) -> Option<i32> {
    let role = unsafe { acc.get_accRole(child) }.ok()?;
    variant_i32(&role)
}

fn accessible_state(acc: &IAccessible, child: &VARIANT) -> Option<i32> {
    let state = unsafe { acc.get_accState(child) }.ok()?;
    variant_i32(&state)
}

fn accessible_name(acc: &IAccessible, child: &VARIANT) -> Option<BSTR> {
    let name = unsafe { acc.get_accName(child) }.ok()?;
    if name.is_empty() || name.contains(&0) {
        return None;
    }
    Some(name)
}

fn selected_list_item_name(acc: &IAccessible, child: &VARIANT) -> Option<BSTR> {
    if !is_selected_state(accessible_state(acc, child)?) {
        return None;
    }
    accessible_name(acc, child)
}

struct SelectedListItem {
    accessible: IAccessible,
    child_id: i32,
    name: BSTR,
}

fn walk_parent_chain(mut acc: IAccessible) -> Option<(IAccessible, BSTR)> {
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
            let name = selected_list_item_name(&acc, &self_child)?;
            return Some((acc, name));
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
fn selected_list_item(point: POINT) -> Option<SelectedListItem> {
    let mut accessible: Option<IAccessible> = None;
    let mut child = VARIANT::default();
    unsafe { AccessibleObjectFromPoint(point, &mut accessible, &mut child) }.ok()?;
    let acc = accessible?;
    match child_target(&child)? {
        ChildTarget::SelfObject => {
            let (accessible, name) = walk_parent_chain(acc)?;
            Some(SelectedListItem {
                accessible,
                child_id: CHILDID_SELF as i32,
                name,
            })
        }
        ChildTarget::Child(id) => {
            let varchild = VARIANT::from(id);
            let role = accessible_role(&acc, &varchild)?;
            if is_list_item_role(role) {
                let name = selected_list_item_name(&acc, &varchild)?;
                Some(SelectedListItem {
                    accessible: acc,
                    child_id: id,
                    name,
                })
            } else {
                drop(varchild);
                let (accessible, name) = walk_parent_chain(acc)?;
                Some(SelectedListItem {
                    accessible,
                    child_id: CHILDID_SELF as i32,
                    name,
                })
            }
        }
        ChildTarget::Dispatch => {
            let dispatch = IDispatch::try_from(&child).ok()?;
            let child_acc: IAccessible = dispatch.cast().ok()?;
            let (accessible, name) = walk_parent_chain(child_acc)?;
            Some(SelectedListItem {
                accessible,
                child_id: CHILDID_SELF as i32,
                name,
            })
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

/// Validates a local fixed-drive candidate path for multi-selection. Drive
/// roots, UNC/device paths, traversal and shortcut files fail closed.
fn multi_path_drive(path: &str) -> Option<char> {
    let drive = local_file_drive(path)?;
    (!shortcut(path)).then_some(drive)
}

fn archive_extension(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension_in_group("archives", extension))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectedKind {
    File,
    Folder,
}

impl SelectedKind {
    fn target_kind(self) -> TargetKind {
        match self {
            Self::File => TargetKind::File,
            Self::Folder => TargetKind::Directory,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SelectedItem {
    path: String,
    kind: SelectedKind,
    display_name: Option<String>,
}

pub(super) fn custom_first_folders_enabled(behavior: &BehaviorConfig) -> bool {
    behavior
        .custom_first_extensions
        .iter()
        .any(|configured| configured.trim().eq_ignore_ascii_case(":folders"))
}

fn regular_file_attributes(attributes: u32) -> bool {
    let rejected = FILE_ATTRIBUTE_DIRECTORY.0
        | FILE_ATTRIBUTE_REPARSE_POINT.0
        | FILE_ATTRIBUTE_OFFLINE.0
        | FILE_ATTRIBUTE_DEVICE.0;
    attributes != INVALID_FILE_ATTRIBUTES && attributes & rejected == 0
}

fn regular_folder_attributes(attributes: u32) -> bool {
    let rejected =
        FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0 | FILE_ATTRIBUTE_DEVICE.0;
    attributes != INVALID_FILE_ATTRIBUTES
        && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
        && attributes & rejected == 0
}

/// Multi-selection classification always queries real attributes for every
/// selected item. Any shell link, non-filesystem item, invalid attribute query,
/// reparse point, offline/device item or mismatched kind fails closed.
fn multi_selected_kind(
    shell_attributes: u32,
    query_attributes: impl FnOnce() -> u32,
) -> Option<SelectedKind> {
    if shell_attributes & SFGAO_FILESYSTEM.0 == 0 || shell_attributes & SFGAO_LINK.0 != 0 {
        return None;
    }
    let actual = query_attributes();
    if regular_folder_attributes(actual) {
        Some(SelectedKind::Folder)
    } else if regular_file_attributes(actual) {
        Some(SelectedKind::File)
    } else {
        None
    }
}

fn multi_selection_targets(items: &[SelectedItem]) -> Vec<TargetKind> {
    let mut has_file = false;
    let mut has_folder = false;
    for item in items {
        match item.kind {
            SelectedKind::File => has_file = true,
            SelectedKind::Folder => has_folder = true,
        }
    }
    let mut targets = Vec::new();
    if has_file {
        targets.push(TargetKind::File);
    }
    if has_folder {
        targets.push(TargetKind::Directory);
    }
    if !targets.is_empty() {
        targets.push(TargetKind::Multiple);
    }
    targets
}

/// Classifies one selected shell item after its local path has been validated.
/// A shell `FOLDER` flag can also mark an archive file, so only that case (or
/// an explicit `:folders` opt-in) queries real file attributes. Real folders
/// and files are never accepted as the other kind.
fn selected_kind_allowed(
    path: &str,
    behavior: &BehaviorConfig,
    attributes: u32,
    query_attributes: impl FnOnce() -> u32,
) -> Option<SelectedKind> {
    if attributes & SFGAO_FILESYSTEM.0 == 0 || attributes & SFGAO_LINK.0 != 0 {
        return None;
    }
    if attributes & SFGAO_FOLDER.0 == 0 {
        return Some(SelectedKind::File);
    }
    let folders = custom_first_folders_enabled(behavior);
    let archive = archive_extension(path) && behavior.custom_first_matches(Path::new(path));
    if !folders && !archive {
        return None;
    }
    let actual = query_attributes();
    if regular_folder_attributes(actual) {
        return folders.then_some(SelectedKind::Folder);
    }
    if archive && regular_file_attributes(actual) {
        return Some(SelectedKind::File);
    }
    None
}

#[cfg(test)]
fn selected_attributes_allowed(
    path: &str,
    behavior: &BehaviorConfig,
    attributes: u32,
    query_file_attributes: impl FnOnce() -> u32,
) -> bool {
    selected_kind_allowed(path, behavior, attributes, query_file_attributes).is_some()
}

fn query_file_attributes(path: &str) -> u32 {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) }
}

fn normal_display_name(item: &IShellItem) -> Option<String> {
    let raw = ShellPath(unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?);
    if raw.0.is_null() {
        return None;
    }
    let name = unsafe { raw.0.to_string() }.ok()?;
    (!name.is_empty() && !name.contains('\0')).then_some(name)
}

fn selected_item(items: &IShellItemArray, behavior: &BehaviorConfig) -> Option<SelectedItem> {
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
    let kind = selected_kind_allowed(&path, behavior, attributes.0, || {
        query_file_attributes(&path)
    })?;
    // Only a verified regular local folder may consult its shell display name
    // (for localized desktop.ini names such as "文档"). Files never need it.
    let display_name = match kind {
        SelectedKind::Folder => normal_display_name(&item),
        SelectedKind::File => None,
    };
    Some(SelectedItem {
        path,
        kind,
        display_name,
    })
}

fn multi_selected_items(items: &IShellItemArray) -> Option<Vec<SelectedItem>> {
    let count = usize::try_from(unsafe { items.GetCount() }.ok()?).ok()?;
    if !(MIN_MULTI_SELECTION..=MAX_MULTI_SELECTION).contains(&count) {
        return None;
    }
    let mut selected = Vec::with_capacity(count);
    let mut seen: Vec<String> = Vec::with_capacity(count);
    for index in 0..count {
        let item = unsafe { items.GetItemAt(index as u32) }.ok()?;
        let raw = ShellPath(unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?);
        if raw.0.is_null() {
            return None;
        }
        let path = unsafe { raw.0.to_string() }.ok()?;
        let drive = multi_path_drive(&path)?;
        if !fixed_drive(drive) {
            return None;
        }
        let key = path.to_lowercase();
        if seen.iter().any(|existing| existing == &key) {
            return None;
        }
        let attributes =
            unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_LINK) }.ok()?;
        let kind = multi_selected_kind(attributes.0, || query_file_attributes(&path))?;
        let display_name = match kind {
            SelectedKind::Folder => normal_display_name(&item),
            SelectedKind::File => None,
        };
        seen.push(key);
        selected.push(SelectedItem {
            path,
            kind,
            display_name,
        });
    }
    let paths: Vec<String> = selected.iter().map(|item| item.path.clone()).collect();
    let _directory = common_directory(&paths)?;
    Some(selected)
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

fn dispatch_browser(dispatch: &IDispatch) -> Option<IShellBrowser> {
    dispatch
        .cast::<IServiceProvider>()
        .and_then(|provider| unsafe {
            provider.QueryService::<IShellBrowser>(&SID_STopLevelBrowser)
        })
        .or_else(|_| dispatch.cast::<IShellBrowser>())
        .ok()
}

fn active_view_window(browser: &IShellBrowser) -> Option<HWND> {
    let view = unsafe { browser.QueryActiveShellView() }.ok()?;
    let window = unsafe { view.GetWindow() }.ok()?;
    (!window.is_invalid()).then_some(window)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BrowserIdentity {
    root: HWND,
    view: HWND,
    pid: u32,
}

impl BrowserIdentity {
    fn matches(self, key: ViewKey) -> bool {
        self.root == key.root && self.view == key.view && self.pid == key.pid
    }
}

/// Selects the only candidate whose top-level root, process and active shell
/// view all match `key`. Shared top-level windows with distinct tab views are
/// allowed; the same exact view appearing twice is ambiguous and rejected.
fn unique_browser_match(candidates: &[BrowserIdentity], key: ViewKey) -> Option<usize> {
    let mut selected = None;
    for (index, candidate) in candidates.iter().enumerate() {
        if !candidate.matches(key) {
            continue;
        }
        if selected.is_some() {
            return None;
        }
        selected = Some(index);
    }
    selected
}

fn discover_browser(key: ViewKey) -> Option<IShellBrowser> {
    let shell_windows: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
    let enumerator: IEnumVARIANT = unsafe { shell_windows._NewEnum() }.ok()?.cast().ok()?;
    let mut identities = Vec::new();
    let mut browsers = Vec::new();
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
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        if root != key.root {
            continue;
        }
        let mut pid = 0u32;
        if unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) } == 0 || pid != key.pid {
            continue;
        }
        let Some(browser) = dispatch_browser(&dispatch) else {
            continue;
        };
        let Some(view) = active_view_window(&browser) else {
            continue;
        };
        identities.push(BrowserIdentity { root, view, pid });
        browsers.push(browser);
    }
    let selected = unique_browser_match(&identities, key)?;
    Some(browsers.swap_remove(selected))
}

#[derive(Debug, PartialEq)]
enum SelectionRead {
    Single(SelectedItem),
    Multiple(Vec<SelectedItem>),
    NoSelection,
    InvalidBrowser,
}

impl SelectionRead {
    fn cached(self) -> Option<Option<Vec<SelectedItem>>> {
        match self {
            Self::Single(item) => Some(Some(vec![item])),
            Self::Multiple(items) => Some(Some(items)),
            Self::NoSelection => Some(None),
            Self::InvalidBrowser => None,
        }
    }
}

fn selection_from_browser(browser: &IShellBrowser, behavior: &BehaviorConfig) -> SelectionRead {
    let Ok(view) = (unsafe { browser.QueryActiveShellView() }) else {
        return SelectionRead::InvalidBrowser;
    };
    let Ok(folder) = view.cast::<IFolderView2>() else {
        return SelectionRead::NoSelection;
    };
    let Ok(items) = (unsafe { folder.GetSelection(false) }) else {
        return SelectionRead::InvalidBrowser;
    };
    let count = usize::try_from(unsafe { items.GetCount() }.unwrap_or(0)).unwrap_or(0);
    if count == 1 {
        match selected_item(&items, behavior) {
            Some(item) => SelectionRead::Single(item),
            None => SelectionRead::NoSelection,
        }
    } else if (MIN_MULTI_SELECTION..=MAX_MULTI_SELECTION).contains(&count)
        && behavior.custom_first_multi_enabled()
    {
        match multi_selected_items(&items) {
            Some(items) => SelectionRead::Multiple(items),
            None => SelectionRead::NoSelection,
        }
    } else {
        SelectionRead::NoSelection
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct BrowserLease {
    key: ViewKey,
    expires_at: Instant,
}

impl BrowserLease {
    fn start(key: ViewKey, now: Instant) -> Self {
        Self {
            key,
            expires_at: now + BROWSER_TTL,
        }
    }

    fn usable(self, key: ViewKey, now: Instant) -> bool {
        self.key == key && now < self.expires_at
    }

    fn expired(self, now: Instant) -> bool {
        now >= self.expires_at
    }
}

struct CachedBrowser {
    lease: BrowserLease,
    browser: IShellBrowser,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ListItemLease {
    key: ViewKey,
    point: POINT,
    expires_at: Instant,
}

impl ListItemLease {
    fn start(key: ViewKey, point: POINT, now: Instant) -> Self {
        Self {
            key,
            point,
            expires_at: now + LIST_ITEM_TTL,
        }
    }

    fn usable(self, key: ViewKey, point: POINT, now: Instant) -> bool {
        self.key == key && within_jitter(self.point, point) && now < self.expires_at
    }

    fn expired(self, now: Instant) -> bool {
        now >= self.expires_at
    }
}

struct CachedListItem {
    lease: ListItemLease,
    child_id: i32,
    accessible: IAccessible,
}

fn cached_list_item_name(item: &CachedListItem, point: POINT) -> Option<BSTR> {
    if item.child_id < 0 {
        return None;
    }
    let child = VARIANT::from(item.child_id);
    let mut left = 0i32;
    let mut top = 0i32;
    let mut width = 0i32;
    let mut height = 0i32;
    unsafe {
        item.accessible
            .accLocation(&mut left, &mut top, &mut width, &mut height, &child)
    }
    .ok()?;
    if !point_in_rect(point, left, top, width, height) {
        return None;
    }
    if !is_list_item_role(accessible_role(&item.accessible, &child)?) {
        return None;
    }
    let state = accessible_state(&item.accessible, &child)?;
    if !is_visible_selected_state(state) {
        return None;
    }
    accessible_name(&item.accessible, &child)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheDecision {
    Reuse,
    Rediscover,
}

fn cache_decision(lease: Option<BrowserLease>, key: ViewKey, now: Instant) -> CacheDecision {
    match lease {
        Some(lease) if lease.usable(key, now) => CacheDecision::Reuse,
        _ => CacheDecision::Rediscover,
    }
}

fn foreground_key(view: HWND) -> Option<ViewKey> {
    if view.is_invalid()
        || !class_is(view, "SHELLDLL_DefView")
        || !unsafe { IsWindowVisible(view) }.as_bool()
    {
        return None;
    }
    let root = unsafe { GetAncestor(view, GA_ROOT) };
    if root.is_invalid()
        || unsafe { GetForegroundWindow() } != root
        || !class_is(root, "CabinetWClass")
    {
        return None;
    }
    let mut pid = 0u32;
    if unsafe { GetWindowThreadProcessId(root, Some(&mut pid)) } == 0
        || pid == 0
        || !explorer_process(pid)
    {
        return None;
    }
    let mut view_pid = 0u32;
    if unsafe { GetWindowThreadProcessId(view, Some(&mut view_pid)) } == 0 || view_pid != pid {
        return None;
    }
    Some(ViewKey { root, view, pid })
}

fn same_foreground_view(key: ViewKey) -> bool {
    if key.view.is_invalid()
        || unsafe { GetForegroundWindow() } != key.root
        || unsafe { GetAncestor(key.view, GA_ROOT) } != key.root
    {
        return false;
    }
    let mut pid = 0u32;
    (unsafe { GetWindowThreadProcessId(key.root, Some(&mut pid)) }) != 0 && pid == key.pid
}

/// Short-lived COM probe owned by the taskbar COM worker. Only the exact
/// foreground browser is reused; selection is always read afresh.
#[derive(Default)]
pub(super) struct ExplorerProbe {
    viewed: Option<ViewKey>,
    cached: Option<CachedBrowser>,
    list_item: Option<CachedListItem>,
}

impl ExplorerProbe {
    /// Releases every cached Explorer COM interface and view lease so an idle
    /// worker holds no shell browser or accessibility objects. The probe keeps
    /// no connection state; `maintain`/`probe` rebuild everything on demand.
    pub(super) fn release_idle_resources(&mut self) {
        self.viewed = None;
        drop(self.cached.take());
        drop(self.list_item.take());
    }

    fn drop_expired(&mut self, now: Instant) {
        if self
            .cached
            .as_ref()
            .is_some_and(|cached| cached.lease.expired(now))
        {
            self.cached = None;
        }
        if self
            .list_item
            .as_ref()
            .is_some_and(|item| item.lease.expired(now))
        {
            self.list_item = None;
        }
    }

    fn retain_usable(&mut self, key: ViewKey, now: Instant) {
        if cache_decision(self.cached.as_ref().map(|cached| cached.lease), key, now)
            == CacheDecision::Rediscover
        {
            self.cached = None;
        }
    }

    fn retain_list_item(&mut self, key: ViewKey, point: POINT, now: Instant) {
        if self
            .list_item
            .as_ref()
            .is_some_and(|item| !item.lease.usable(key, point, now))
        {
            self.list_item = None;
        }
    }

    fn remember(&mut self, key: ViewKey, browser: IShellBrowser, now: Instant) {
        self.cached = Some(CachedBrowser {
            lease: BrowserLease::start(key, now),
            browser,
        });
    }

    fn remember_list_item(
        &mut self,
        key: ViewKey,
        point: POINT,
        item: SelectedListItem,
        now: Instant,
    ) {
        let SelectedListItem {
            accessible,
            child_id,
            name: _,
        } = item;
        self.list_item = Some(CachedListItem {
            lease: ListItemLease::start(key, point, now),
            child_id,
            accessible,
        });
    }

    /// Prefetches once when the foreground Explorer file view changes without
    /// reading the selection. Repeated calls for the same view neither refresh
    /// the lease nor re-prefetch after expiry.
    pub(super) fn maintain(&mut self, view: Option<HWND>) {
        let now = Instant::now();
        self.drop_expired(now);
        if let (Some(view), Some(viewed)) = (view, self.viewed)
            && view == viewed.view
            && same_foreground_view(viewed)
        {
            return;
        }
        let Some(key) = view.and_then(foreground_key) else {
            self.viewed = None;
            self.cached = None;
            self.list_item = None;
            return;
        };
        if self
            .list_item
            .as_ref()
            .is_some_and(|item| item.lease.key != key)
        {
            self.list_item = None;
        }
        if self.viewed == Some(key) {
            if self
                .cached
                .as_ref()
                .is_some_and(|cached| cached.lease.key != key)
            {
                self.cached = None;
            }
            return;
        }
        self.viewed = Some(key);
        if self
            .cached
            .as_ref()
            .is_some_and(|cached| cached.lease.usable(key, now))
        {
            return;
        }
        self.cached = None;
        if !unique_visible_defview(key.root, key.view) {
            self.list_item = None;
            return;
        }
        if let Some(browser) = discover_browser(key) {
            self.remember(key, browser, now);
        }
    }

    fn discover_selection(
        &mut self,
        key: ViewKey,
        now: Instant,
        behavior: &BehaviorConfig,
    ) -> Option<Vec<SelectedItem>> {
        let browser = discover_browser(key)?;
        match selection_from_browser(&browser, behavior).cached() {
            Some(selection) => {
                self.remember(key, browser, now);
                selection
            }
            None => None,
        }
    }

    fn shell_selection(
        &mut self,
        key: ViewKey,
        now: Instant,
        behavior: &BehaviorConfig,
    ) -> Option<Vec<SelectedItem>> {
        if key.root.is_invalid()
            || key.view.is_invalid()
            || !class_is(key.root, "CabinetWClass")
            || !unique_visible_defview(key.root, key.view)
        {
            self.cached = None;
            return None;
        }
        self.retain_usable(key, now);
        let Some(cached) = self.cached.take() else {
            return self.discover_selection(key, now, behavior);
        };
        match selection_from_browser(&cached.browser, behavior).cached() {
            Some(selection) => {
                self.cached = Some(cached);
                selection
            }
            None => self.discover_selection(key, now, behavior),
        }
    }

    fn verified_context(
        &mut self,
        key: ViewKey,
        point: POINT,
        now: Instant,
        item_name: &BSTR,
        behavior: &BehaviorConfig,
    ) -> Option<MenuContext> {
        let selection = self.shell_selection(key, now, behavior)?;
        let (paths, targets, directory) = if selection.len() == 1 {
            let SelectedItem {
                path,
                kind,
                display_name,
            } = &selection[0];
            if !matches_selected_name(item_name, path, *kind, display_name.as_deref()) {
                return None;
            }
            let configured = match kind {
                SelectedKind::File => behavior.custom_first_matches(Path::new(path)),
                SelectedKind::Folder => custom_first_folders_enabled(behavior),
            };
            if !configured {
                return None;
            }
            let directory = selection_directory(path)?;
            (vec![path.clone()], vec![(*kind).target_kind()], directory)
        } else {
            if !behavior.custom_first_multi_enabled() {
                return None;
            }
            if !(MIN_MULTI_SELECTION..=MAX_MULTI_SELECTION).contains(&selection.len()) {
                return None;
            }
            if !matches_any_selected_name(item_name, &selection) {
                return None;
            }
            let paths: Vec<String> = selection.iter().map(|item| item.path.clone()).collect();
            let directory = common_directory(&paths)?.to_owned();
            let targets = multi_selection_targets(&selection);
            if targets.is_empty() {
                return None;
            }
            (paths, targets, directory)
        };
        let keys = crate::modifier_key_state();
        let context = MenuContext {
            targets,
            paths,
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
                explorer_view: key.view.0 as usize as u64,
                ..Default::default()
            })),
            ..Default::default()
        };
        if behavior.excludes(&context) {
            return None;
        }
        Some(context)
    }

    /// Returns a selected local file, opted-in regular folder, or verified
    /// multi-selection when the native custom-first menu should handle the
    /// gesture. Never synthesizes input, writes state or intercepts blank
    /// background areas.
    pub(super) fn probe(&mut self, point: POINT, behavior: &BehaviorConfig) -> Option<MenuContext> {
        let Some(key) = foreground_view(point) else {
            self.list_item = None;
            return None;
        };
        let now = Instant::now();
        self.retain_usable(key, now);
        self.retain_list_item(key, point, now);
        let item = match selected_list_item(point) {
            Some(item) => item,
            None => {
                self.list_item = None;
                return None;
            }
        };
        let context = self.verified_context(key, point, now, &item.name, behavior);
        if context.is_none() {
            self.list_item = None;
            return None;
        }
        self.remember_list_item(key, point, item, now);
        context
    }

    /// On release, reuses at most one still-valid hover ListItem for the exact
    /// view and point after live MSAA checks; any failure falls back to the
    /// full hit test. Selection, path, policy and same_selection are still
    /// verified afresh every time.
    pub(super) fn probe_release(
        &mut self,
        point: POINT,
        behavior: &BehaviorConfig,
    ) -> Option<MenuContext> {
        let Some(key) = foreground_view(point) else {
            self.list_item = None;
            return None;
        };
        let now = Instant::now();
        self.retain_usable(key, now);
        self.retain_list_item(key, point, now);
        let item_name = match self.list_item.take() {
            Some(item) => match cached_list_item_name(&item, point) {
                Some(name) => {
                    self.list_item = Some(item);
                    Some(name)
                }
                None => {
                    drop(item);
                    selected_list_item(point).map(|hit| hit.name)
                }
            },
            None => selected_list_item(point).map(|hit| hit.name),
        };
        let Some(item_name) = item_name else {
            self.list_item = None;
            return None;
        };
        let context = self.verified_context(key, point, now, &item_name, behavior);
        if context.is_none() {
            self.list_item = None;
        }
        context
    }
}

fn name_matches_candidate(name: &[u16], candidate: &str) -> bool {
    if name.is_empty() || candidate.is_empty() || name.contains(&0) || candidate.contains('\0') {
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

fn matches_file_name(name: &[u16], path: &str) -> bool {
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

fn matches_folder_name(name: &[u16], path: &str, display_name: Option<&str>) -> bool {
    let disk_match = Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|folder_name| name_matches_candidate(name, folder_name));
    disk_match
        || display_name.is_some_and(|display_name| name_matches_candidate(name, display_name))
}

fn selection_directory(path: &str) -> Option<String> {
    Path::new(path).parent()?.to_str().map(str::to_owned)
}

fn matches_selected_name(
    name: &[u16],
    path: &str,
    kind: SelectedKind,
    display_name: Option<&str>,
) -> bool {
    match kind {
        SelectedKind::File => matches_file_name(name, path),
        SelectedKind::Folder => matches_folder_name(name, path, display_name),
    }
}

/// The cursor hit must be one of the currently selected items, never an
/// unselected row or blank view space.
fn matches_any_selected_name(name: &[u16], items: &[SelectedItem]) -> bool {
    items.iter().any(|item| {
        matches_selected_name(name, &item.path, item.kind, item.display_name.as_deref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    fn hwnd(raw: usize) -> HWND {
        HWND(raw as _)
    }

    fn view_key(root: usize, view: usize, pid: u32) -> ViewKey {
        ViewKey {
            root: hwnd(root),
            view: hwnd(view),
            pid,
        }
    }

    #[test]
    fn browser_lease_expires_without_renewal() {
        assert!(!BROWSER_TTL.is_zero());
        assert!(BROWSER_TTL <= Duration::from_secs(1));
        let start = Instant::now();
        let key = view_key(1, 2, 3);
        let lease = BrowserLease::start(key, start);
        assert_eq!(
            cache_decision(Some(lease), key, start),
            CacheDecision::Reuse
        );
        assert_eq!(
            cache_decision(
                Some(lease),
                key,
                start + BROWSER_TTL - Duration::from_millis(1)
            ),
            CacheDecision::Reuse
        );
        assert!(!lease.expired(start + BROWSER_TTL - Duration::from_millis(1)));
        assert!(lease.expired(start + BROWSER_TTL));
        assert_eq!(
            cache_decision(Some(lease), key, start + BROWSER_TTL),
            CacheDecision::Rediscover
        );
        // Reusing the lease never pushes its fixed deadline back.
        assert_eq!(
            cache_decision(Some(lease), key, start + BROWSER_TTL + BROWSER_TTL),
            CacheDecision::Rediscover
        );
    }

    #[test]
    fn browser_lease_rejects_root_view_or_pid_switch() {
        let now = Instant::now();
        let key = view_key(1, 2, 3);
        let lease = BrowserLease::start(key, now);
        assert_eq!(cache_decision(Some(lease), key, now), CacheDecision::Reuse);
        for switched in [view_key(9, 2, 3), view_key(1, 9, 3), view_key(1, 2, 9)] {
            assert_eq!(
                cache_decision(Some(lease), switched, now),
                CacheDecision::Rediscover
            );
        }
    }

    #[test]
    fn invalid_browser_read_requests_full_rediscovery() {
        assert_eq!(SelectionRead::NoSelection.cached(), Some(None));
        assert_eq!(
            SelectionRead::Single(SelectedItem {
                path: r"C:\demo\a.txt".into(),
                kind: SelectedKind::File,
                display_name: None,
            })
            .cached(),
            Some(Some(vec![SelectedItem {
                path: r"C:\demo\a.txt".into(),
                kind: SelectedKind::File,
                display_name: None,
            }]))
        );
        assert_eq!(
            SelectionRead::Multiple(vec![
                SelectedItem {
                    path: r"C:\demo\a.txt".into(),
                    kind: SelectedKind::File,
                    display_name: None,
                },
                SelectedItem {
                    path: r"C:\demo\b.txt".into(),
                    kind: SelectedKind::File,
                    display_name: None,
                },
            ])
            .cached()
            .map(|value| value.map(|items| items.len())),
            Some(Some(2))
        );
        assert_eq!(SelectionRead::InvalidBrowser.cached(), None);
        assert_eq!(
            cache_decision(None, view_key(1, 2, 3), Instant::now()),
            CacheDecision::Rediscover
        );
    }

    #[test]
    fn release_idle_resources_clears_probe_state_and_is_idempotent() {
        let mut probe = ExplorerProbe {
            viewed: Some(view_key(1, 2, 3)),
            ..ExplorerProbe::default()
        };
        probe.release_idle_resources();
        assert!(probe.viewed.is_none());
        assert!(probe.cached.is_none());
        assert!(probe.list_item.is_none());

        // Releasing an already clean probe is harmless, and later maintenance
        // without a view keeps it clean.
        probe.release_idle_resources();
        probe.maintain(None);
        assert!(probe.viewed.is_none());
        assert!(probe.cached.is_none());
        assert!(probe.list_item.is_none());
    }

    fn browser_identity(root: usize, view: usize, pid: u32) -> BrowserIdentity {
        BrowserIdentity {
            root: hwnd(root),
            view: hwnd(view),
            pid,
        }
    }

    #[test]
    fn browser_identity_requires_exact_root_pid_and_view() {
        let key = view_key(1, 2, 3);
        assert!(browser_identity(1, 2, 3).matches(key));
        for candidate in [
            browser_identity(9, 2, 3),
            browser_identity(1, 9, 3),
            browser_identity(1, 2, 9),
        ] {
            assert!(!candidate.matches(key), "{candidate:?}");
        }
    }

    #[test]
    fn browser_match_accepts_single_tab_and_unique_view_among_shared_root_tabs() {
        let key = view_key(10, 20, 7);
        let single = [browser_identity(10, 20, 7)];
        assert_eq!(unique_browser_match(&single, key), Some(0));
        assert_eq!(unique_browser_match(&[], key), None);

        // Windows 11 tabs share one CabinetWClass root and process, but each
        // tab's active shell view is a distinct SHELLDLL_DefView window.
        let tabs = [
            browser_identity(10, 21, 7),
            browser_identity(10, 20, 7),
            browser_identity(10, 22, 7),
        ];
        assert_eq!(unique_browser_match(&tabs, key), Some(1));
        assert_eq!(unique_browser_match(&tabs, view_key(10, 22, 7)), Some(2));
        assert_eq!(unique_browser_match(&tabs, view_key(10, 99, 7)), None);
        let non_matching = [
            browser_identity(11, 20, 7),
            browser_identity(10, 20, 8),
            browser_identity(10, 21, 7),
        ];
        assert_eq!(unique_browser_match(&non_matching, key), None);
    }

    #[test]
    fn browser_match_rejects_duplicate_exact_view_ambiguity() {
        let key = view_key(10, 20, 7);
        let duplicated = [
            browser_identity(10, 20, 7),
            browser_identity(10, 21, 7),
            browser_identity(10, 20, 7),
        ];
        assert_eq!(unique_browser_match(&duplicated, key), None);
        // Duplicates of a different view never affect a unique exact hit.
        assert_eq!(
            unique_browser_match(&duplicated, view_key(10, 21, 7)),
            Some(1)
        );
        // A matching view under a different root or process is not a match,
        // and so cannot create ambiguity for the real candidate.
        let cross_root = [
            browser_identity(10, 20, 7),
            browser_identity(11, 20, 7),
            browser_identity(10, 20, 8),
        ];
        assert_eq!(unique_browser_match(&cross_root, key), Some(0));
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
        assert!(matches_file_name(
            &wide("report.txt"),
            r"C:\demo\report.txt"
        ));
        assert!(matches_file_name(&wide("REPORT"), r"C:\demo\report.txt"));
        assert!(matches_file_name(
            &wide("report.txt"),
            r"C:\demo\Report.TXT"
        ));
        assert!(matches_file_name(
            &wide("ångström"),
            r"C:\demo\ÅNGSTRÖM.txt"
        ));
        assert!(matches_file_name(
            &wide("Ångström"),
            r"C:\demo\ångström.txt"
        ));
        assert!(!matches_file_name(&[], r"C:\demo\report.txt"));
        assert!(!matches_file_name(
            &wide("other.txt"),
            r"C:\demo\report.txt"
        ));
        assert!(!matches_file_name(&wide("report"), r"C:\demo"));
    }

    #[test]
    fn custom_first_folders_requires_explicit_token_and_never_matches_files() {
        let mut behavior = BehaviorConfig::default();
        assert!(!custom_first_folders_enabled(&behavior));
        for (value, expected) in [
            (":folders", true),
            (" \t:FoLdErS ", true),
            (":images", false),
            (":archives", false),
            ("folders", false),
            (":folder", false),
            (":folders.zip", false),
            (".folders", false),
            ("", false),
        ] {
            behavior.custom_first_extensions = vec![value.into()];
            assert_eq!(
                custom_first_folders_enabled(&behavior),
                expected,
                "{value:?}"
            );
        }
        behavior.custom_first_extensions = vec![":folders".into()];
        assert!(!behavior.custom_first_matches(Path::new(r"C:\demo\report.txt")));
        behavior.custom_first_extensions = vec!["txt".into(), ":FOLDERS".into()];
        assert!(custom_first_folders_enabled(&behavior));
        assert!(behavior.custom_first_matches(Path::new(r"C:\demo\report.txt")));
        assert!(matches!(
            selected_kind_allowed(
                r"C:\demo\report.txt",
                &behavior,
                SFGAO_FILESYSTEM.0,
                || panic!("ordinary files must not query extra attributes")
            ),
            Some(SelectedKind::File)
        ));
    }

    #[test]
    fn selected_kind_maps_to_matching_target_kind() {
        assert_eq!(SelectedKind::File.target_kind(), TargetKind::File);
        assert_eq!(SelectedKind::Folder.target_kind(), TargetKind::Directory);
        assert_eq!(
            selection_directory(r"C:\Users\Alex\Projects\Arem Studio").as_deref(),
            Some(r"C:\Users\Alex\Projects")
        );
        assert_eq!(
            selection_directory(r"C:\Users\Alex\Projects\notes.txt").as_deref(),
            Some(r"C:\Users\Alex\Projects")
        );
    }

    #[test]
    fn folder_name_matching_does_not_share_file_stem_fallback() {
        assert!(matches_selected_name(
            &wide("Arem Studio"),
            r"C:\Projects\Arem Studio",
            SelectedKind::Folder,
            None
        ));
        assert!(matches_selected_name(
            &wide("arem studio"),
            r"C:\Projects\Arem Studio",
            SelectedKind::Folder,
            None
        ));
        assert!(!matches_selected_name(
            &wide("bundle"),
            r"C:\Projects\bundle.zip",
            SelectedKind::Folder,
            None
        ));
        assert!(matches_selected_name(
            &wide("bundle.zip"),
            r"C:\Projects\bundle.zip",
            SelectedKind::Folder,
            None
        ));
        assert!(matches_selected_name(
            &wide("bundle"),
            r"C:\Projects\bundle.zip",
            SelectedKind::File,
            None
        ));
    }

    #[test]
    fn localized_folder_display_name_matches_without_weakening_file_rules() {
        // A localized desktop.ini name (e.g. "文档") matches even though the
        // on-disk directory name is still "Documents".
        assert!(matches_selected_name(
            &wide("文档"),
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("文档")
        ));
        assert!(matches_selected_name(
            &wide("Documents"),
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("文档")
        ));
        assert!(matches_selected_name(
            &wide("my downloads"),
            r"C:\Users\Alex\Downloads",
            SelectedKind::Folder,
            Some("My Downloads")
        ));
        assert!(matches_selected_name(
            &wide("MY DOWNLOADS"),
            r"C:\Users\Alex\Downloads",
            SelectedKind::Folder,
            Some("My Downloads")
        ));
        assert!(!matches_selected_name(
            &wide("下载"),
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("文档")
        ));
        // Empty and NUL-bearing names never match.
        assert!(!matches_selected_name(
            &wide("文档"),
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("")
        ));
        assert!(!matches_selected_name(
            &[],
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("文档")
        ));
        assert!(!matches_selected_name(
            &wide("文档\0"),
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("文档")
        ));
        assert!(!matches_selected_name(
            &wide("文档"),
            r"C:\Users\Alex\Documents",
            SelectedKind::Folder,
            Some("文档\0")
        ));
        // File matching is unchanged and never falls back to a display name.
        assert!(matches_selected_name(
            &wide("report"),
            r"C:\demo\report.txt",
            SelectedKind::File,
            Some("报告")
        ));
        assert!(matches_selected_name(
            &wide("report.txt"),
            r"C:\demo\report.txt",
            SelectedKind::File,
            None
        ));
        assert!(!matches_selected_name(
            &wide("报告"),
            r"C:\demo\report.txt",
            SelectedKind::File,
            Some("报告")
        ));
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

    #[test]
    fn accessible_point_requires_inside_non_empty_rect() {
        let point = POINT { x: 10, y: 20 };
        assert!(point_in_rect(point, 10, 20, 1, 1));
        assert!(point_in_rect(POINT { x: 19, y: 29 }, 10, 20, 10, 10));
        assert!(!point_in_rect(POINT { x: 9, y: 20 }, 10, 20, 10, 10));
        assert!(!point_in_rect(POINT { x: 10, y: 19 }, 10, 20, 10, 10));
        assert!(!point_in_rect(POINT { x: 20, y: 20 }, 10, 20, 10, 10));
        assert!(!point_in_rect(POINT { x: 10, y: 30 }, 10, 20, 10, 10));
        assert!(!point_in_rect(point, 10, 20, 0, 10));
        assert!(!point_in_rect(point, 10, 20, 10, 0));
        assert!(!point_in_rect(point, 10, 20, -1, 10));
        assert!(!point_in_rect(point, 10, 20, 10, -1));
        assert!(point_in_rect(
            POINT { x: -50, y: -25 },
            i32::MIN,
            i32::MIN,
            i32::MAX,
            i32::MAX
        ));
        assert!(!point_in_rect(
            POINT { x: -1, y: -1 },
            i32::MIN,
            i32::MIN,
            i32::MAX,
            i32::MAX
        ));
        assert!(point_in_rect(
            POINT {
                x: i32::MAX,
                y: i32::MAX
            },
            i32::MAX,
            i32::MAX,
            i32::MAX,
            i32::MAX
        ));
        // Jitter tolerance on the lease never bypasses the live item
        // rectangle: a point four pixels past the edge is still outside.
        assert!(!point_in_rect(POINT { x: 104, y: 20 }, 10, 20, 90, 10));
    }

    #[test]
    fn list_item_lease_tolerates_micro_jitter_and_expires_without_renewal() {
        assert!(!LIST_ITEM_TTL.is_zero());
        assert!(LIST_ITEM_TTL <= Duration::from_secs(1));
        let start = Instant::now();
        let key = view_key(1, 2, 3);
        let point = POINT { x: 100, y: 200 };
        let lease = ListItemLease::start(key, point, start);
        assert!(lease.usable(key, point, start));
        assert!(!lease.expired(start + LIST_ITEM_TTL - Duration::from_millis(1)));
        assert!(lease.usable(key, point, start + LIST_ITEM_TTL - Duration::from_millis(1)));
        assert!(lease.expired(start + LIST_ITEM_TTL));
        assert!(!lease.usable(key, point, start + LIST_ITEM_TTL));
        // Checking a live hit never extends the fixed one-second deadline.
        assert!(!lease.usable(key, point, start + LIST_ITEM_TTL + Duration::from_secs(1)));
        for switched in [view_key(9, 2, 3), view_key(1, 9, 3), view_key(1, 2, 9)] {
            assert!(!lease.usable(switched, point, start));
        }
        // High-DPI press jitter of up to four pixels keeps the cached hover
        // item; the release point is still checked against live MSAA bounds.
        for jittered in [
            POINT { x: 104, y: 200 },
            POINT { x: 96, y: 200 },
            POINT { x: 100, y: 204 },
            POINT { x: 100, y: 196 },
            POINT { x: 104, y: 196 },
            POINT { x: 96, y: 204 },
        ] {
            assert!(lease.usable(key, jittered, start), "{jittered:?}");
        }
        for jittered in [
            POINT { x: 105, y: 200 },
            POINT { x: 95, y: 200 },
            POINT { x: 100, y: 205 },
            POINT { x: 100, y: 195 },
            POINT { x: 104, y: 205 },
            POINT { x: 105, y: 204 },
        ] {
            assert!(!lease.usable(key, jittered, start), "{jittered:?}");
        }
    }

    #[test]
    fn cached_list_item_state_must_be_selected_visible_and_onscreen() {
        assert!(is_visible_selected_state(STATE_SYSTEM_SELECTED as i32));
        assert!(is_visible_selected_state(
            (STATE_SYSTEM_SELECTED | 0x20) as i32
        ));
        assert!(!is_visible_selected_state(0));
        assert!(!is_visible_selected_state(-1));
        assert!(!is_visible_selected_state(
            (STATE_SYSTEM_SELECTED | STATE_SYSTEM_INVISIBLE) as i32
        ));
        assert!(!is_visible_selected_state(
            (STATE_SYSTEM_SELECTED | STATE_SYSTEM_OFFSCREEN) as i32
        ));
        assert!(!is_visible_selected_state(STATE_SYSTEM_INVISIBLE as i32));
        assert!(!is_visible_selected_state(STATE_SYSTEM_OFFSCREEN as i32));
    }

    #[test]
    fn archive_folder_exception_accepts_zip_with_regular_file_attributes() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let behavior = BehaviorConfig {
            custom_first_extensions: vec![":archives".into()],
            ..BehaviorConfig::default()
        };
        assert!(selected_attributes_allowed(
            r"C:\demo\bundle.ZIP",
            &behavior,
            SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0,
            || FILE_ATTRIBUTE_ARCHIVE.0,
        ));
    }

    #[test]
    fn archive_folder_exception_rejects_directory_masquerade() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let behavior = BehaviorConfig {
            custom_first_extensions: vec![":archives".into()],
            ..BehaviorConfig::default()
        };
        for attributes in [
            FILE_ATTRIBUTE_DIRECTORY.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_ARCHIVE.0,
        ] {
            assert!(!selected_attributes_allowed(
                r"C:\demo\fake.zip",
                &behavior,
                SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0,
                || attributes,
            ));
        }
    }

    #[test]
    fn archive_folder_exception_rejects_abnormal_file_attributes() {
        let behavior = BehaviorConfig {
            custom_first_extensions: vec![":archives".into()],
            ..BehaviorConfig::default()
        };
        for attributes in [
            INVALID_FILE_ATTRIBUTES,
            FILE_ATTRIBUTE_REPARSE_POINT.0,
            FILE_ATTRIBUTE_OFFLINE.0,
            FILE_ATTRIBUTE_DEVICE.0,
        ] {
            assert!(!selected_attributes_allowed(
                r"C:\demo\bundle.zip",
                &behavior,
                SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0,
                || attributes,
            ));
        }
    }

    #[test]
    fn archive_folder_exception_queries_zero_times_without_config_match() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let path = r"C:\demo\bundle.zip";
        let folder = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
        let mut queries = 0usize;

        let unconfigured = BehaviorConfig::default();
        assert!(!selected_attributes_allowed(
            path,
            &unconfigured,
            folder,
            || {
                queries += 1;
                FILE_ATTRIBUTE_ARCHIVE.0
            }
        ));
        assert_eq!(queries, 0);

        let text_only = BehaviorConfig {
            custom_first_extensions: vec![".txt".into()],
            ..BehaviorConfig::default()
        };
        assert!(!selected_attributes_allowed(
            path,
            &text_only,
            folder,
            || {
                queries += 1;
                FILE_ATTRIBUTE_ARCHIVE.0
            }
        ));
        assert_eq!(queries, 0);

        let documents = BehaviorConfig {
            custom_first_extensions: vec![":documents".into()],
            ..BehaviorConfig::default()
        };
        assert!(!selected_attributes_allowed(
            r"C:\demo\notes.txt",
            &documents,
            folder,
            || {
                queries += 1;
                FILE_ATTRIBUTE_ARCHIVE.0
            }
        ));
        assert_eq!(queries, 0);

        let archives = BehaviorConfig {
            custom_first_extensions: vec![":archives".into()],
            ..BehaviorConfig::default()
        };
        assert!(selected_attributes_allowed(path, &archives, folder, || {
            queries += 1;
            FILE_ATTRIBUTE_ARCHIVE.0
        }));
        assert_eq!(queries, 1);
    }

    #[test]
    fn regular_folders_require_explicit_opt_in_and_verified_attributes() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let folder_shell = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
        let folders = BehaviorConfig {
            custom_first_extensions: vec![":folders".into()],
            ..BehaviorConfig::default()
        };
        let text = BehaviorConfig {
            custom_first_extensions: vec!["txt".into()],
            ..BehaviorConfig::default()
        };
        let mut directory_queries = 0usize;
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, folder_shell, || {
                directory_queries += 1;
                FILE_ATTRIBUTE_DIRECTORY.0
            }),
            Some(SelectedKind::Folder)
        );
        assert_eq!(directory_queries, 1);
        let mut archive_flag_queries = 0usize;
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, folder_shell, || {
                archive_flag_queries += 1;
                FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_ARCHIVE.0
            }),
            Some(SelectedKind::Folder)
        );
        assert_eq!(archive_flag_queries, 1);
        let mut unconfigured_queries = 0usize;
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\Arem Studio", &text, folder_shell, || {
                unconfigured_queries += 1;
                FILE_ATTRIBUTE_DIRECTORY.0
            }),
            None
        );
        assert_eq!(
            selected_kind_allowed(
                r"C:\Projects\Arem Studio",
                &BehaviorConfig::default(),
                folder_shell,
                || {
                    unconfigured_queries += 1;
                    FILE_ATTRIBUTE_DIRECTORY.0
                }
            ),
            None
        );
        assert_eq!(
            unconfigured_queries, 0,
            "non-opted folders must not query disk"
        );
    }

    #[test]
    fn regular_folders_reject_reparse_offline_device_and_non_directory_attributes() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let folders = BehaviorConfig {
            custom_first_extensions: vec![":folders".into()],
            ..BehaviorConfig::default()
        };
        let folder_shell = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
        for attributes in [
            INVALID_FILE_ATTRIBUTES,
            FILE_ATTRIBUTE_REPARSE_POINT.0,
            FILE_ATTRIBUTE_OFFLINE.0,
            FILE_ATTRIBUTE_DEVICE.0,
            FILE_ATTRIBUTE_ARCHIVE.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_OFFLINE.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_DEVICE.0,
        ] {
            let mut queries = 0usize;
            assert_eq!(
                selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, folder_shell, || {
                    queries += 1;
                    attributes
                }),
                None,
                "{attributes:#x}"
            );
            assert_eq!(queries, 1);
        }
        for attributes in [
            SFGAO_FOLDER.0,
            SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0 | SFGAO_LINK.0,
        ] {
            assert_eq!(
                selected_kind_allowed(r"C:\Projects\Arem Studio", &folders, attributes, || {
                    panic!("rejected shell flags must not query disk")
                }),
                None
            );
        }
    }

    #[test]
    fn folders_and_archive_exceptions_remain_separate() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let folders = BehaviorConfig {
            custom_first_extensions: vec![":folders".into()],
            ..BehaviorConfig::default()
        };
        let archives = BehaviorConfig {
            custom_first_extensions: vec![":archives".into()],
            ..BehaviorConfig::default()
        };
        let both = BehaviorConfig {
            custom_first_extensions: vec![":folders".into(), ":archives".into()],
            ..BehaviorConfig::default()
        };
        let folder_shell = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;

        assert_eq!(
            selected_kind_allowed(r"C:\Projects\bundle.zip", &archives, folder_shell, || {
                FILE_ATTRIBUTE_ARCHIVE.0
            }),
            Some(SelectedKind::File)
        );
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\bundle.zip", &archives, folder_shell, || {
                FILE_ATTRIBUTE_DIRECTORY.0
            }),
            None
        );
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\bundle.zip", &folders, folder_shell, || {
                FILE_ATTRIBUTE_ARCHIVE.0
            }),
            None
        );
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\bundle.zip", &folders, folder_shell, || {
                FILE_ATTRIBUTE_DIRECTORY.0
            }),
            Some(SelectedKind::Folder)
        );
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\bundle.zip", &both, folder_shell, || {
                FILE_ATTRIBUTE_ARCHIVE.0
            }),
            Some(SelectedKind::File)
        );
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\bundle.zip", &both, folder_shell, || {
                FILE_ATTRIBUTE_DIRECTORY.0
            }),
            Some(SelectedKind::Folder)
        );
        assert_eq!(
            selected_kind_allowed(r"C:\Projects\notes.txt", &folders, folder_shell, || {
                FILE_ATTRIBUTE_ARCHIVE.0
            }),
            None
        );
    }

    #[test]
    fn folder_path_validation_rejects_unc_and_shortcuts() {
        for path in [
            r"\\server\share\Projects",
            r"C:\Projects\folder.lnk",
            r"C:\Projects\folder.url",
            r"C:\Projects\folder.pif",
        ] {
            assert!(local_file_drive(path).is_none() || shortcut(path), "{path}");
        }
        assert_eq!(local_file_drive(r"C:\Projects\Arem Studio"), Some('C'));
        assert_eq!(local_file_drive(r"\\server\share\Projects"), None);
        assert!(shortcut(r"C:\Projects\folder.LNK"));
        assert!(!shortcut(r"C:\Projects\Arem Studio"));
    }

    #[test]
    fn multi_selection_paths_and_targets_fail_closed() {
        assert_eq!(multi_path_drive(r"C:\demo\a.txt"), Some('C'));
        assert_eq!(multi_path_drive(r"C:\demo\Projects"), Some('C'));
        for path in [
            r"\\server\share\a.txt",
            r"C:\",
            r"C:\demo\",
            r"C:\demo\..\a.txt",
            r"C:\demo\link.lnk",
            r"C:\demo\link.url",
            r"C:\demo\link.pif",
            r"C:relative.txt",
            "",
        ] {
            assert_eq!(multi_path_drive(path), None, "{path}");
        }

        let files = vec![
            SelectedItem {
                path: r"C:\demo\a.txt".into(),
                kind: SelectedKind::File,
                display_name: None,
            },
            SelectedItem {
                path: r"C:\demo\b.md".into(),
                kind: SelectedKind::File,
                display_name: None,
            },
        ];
        assert_eq!(
            multi_selection_targets(&files),
            [TargetKind::File, TargetKind::Multiple]
        );
        let folders = vec![
            SelectedItem {
                path: r"C:\demo\One".into(),
                kind: SelectedKind::Folder,
                display_name: None,
            },
            SelectedItem {
                path: r"C:\demo\Two".into(),
                kind: SelectedKind::Folder,
                display_name: None,
            },
        ];
        assert_eq!(
            multi_selection_targets(&folders),
            [TargetKind::Directory, TargetKind::Multiple]
        );
        let mut mixed = files.clone();
        mixed.push(folders[0].clone());
        assert_eq!(
            multi_selection_targets(&mixed),
            [
                TargetKind::File,
                TargetKind::Directory,
                TargetKind::Multiple
            ]
        );
        assert!(matches_any_selected_name(&wide("b.md"), &files));
        assert!(matches_any_selected_name(&wide("A"), &files));
        assert!(!matches_any_selected_name(&wide("other.txt"), &files));
        assert!(!matches_any_selected_name(&[], &files));
    }

    #[test]
    fn multi_selection_requires_verified_regular_file_or_folder_attributes() {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

        let file_flags = SFGAO_FILESYSTEM.0;
        let folder_flags = SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0;
        assert_eq!(
            multi_selected_kind(file_flags, || FILE_ATTRIBUTE_ARCHIVE.0),
            Some(SelectedKind::File)
        );
        assert_eq!(
            multi_selected_kind(folder_flags, || FILE_ATTRIBUTE_DIRECTORY.0),
            Some(SelectedKind::Folder)
        );
        for shell in [
            SFGAO_FOLDER.0,
            SFGAO_FILESYSTEM.0 | SFGAO_LINK.0,
            SFGAO_LINK.0,
        ] {
            assert_eq!(
                multi_selected_kind(shell, || panic!("rejected shell flags must not query disk")),
                None
            );
        }
        for attributes in [
            INVALID_FILE_ATTRIBUTES,
            FILE_ATTRIBUTE_REPARSE_POINT.0,
            FILE_ATTRIBUTE_OFFLINE.0,
            FILE_ATTRIBUTE_DEVICE.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_OFFLINE.0,
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_DEVICE.0,
        ] {
            assert_eq!(
                multi_selected_kind(file_flags, || attributes),
                None,
                "{attributes:#x}"
            );
            assert_eq!(
                multi_selected_kind(folder_flags, || attributes),
                None,
                "{attributes:#x}"
            );
        }
    }

    #[test]
    fn ordinary_files_and_shell_rejections_skip_file_attribute_queries() {
        let behavior = BehaviorConfig {
            custom_first_extensions: vec![":archives".into()],
            ..BehaviorConfig::default()
        };
        assert!(selected_attributes_allowed(
            r"C:\demo\bundle.zip",
            &behavior,
            SFGAO_FILESYSTEM.0,
            || panic!("ordinary files must not query extra attributes"),
        ));
        assert!(!selected_attributes_allowed(
            r"C:\demo\bundle.zip",
            &behavior,
            SFGAO_FOLDER.0,
            || panic!("missing filesystem attribute must not query extra attributes"),
        ));
        assert!(!selected_attributes_allowed(
            r"C:\demo\bundle.zip",
            &behavior,
            SFGAO_FILESYSTEM.0 | SFGAO_FOLDER.0 | SFGAO_LINK.0,
            || panic!("links must not query extra attributes"),
        ));
    }
}
