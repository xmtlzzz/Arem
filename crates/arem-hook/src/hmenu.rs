use std::mem::size_of;
use std::time::{Duration, Instant};

use arem_core::context::{IconCaptureStats, MenuCaptureStats, infer_verb, native_display_title};
use arem_core::{IconSkipManifest, NativeMenuItem};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuItemCount, GetMenuItemInfoW, GetWindowThreadProcessId, HMENU, IsMenu, MENUITEMINFOW,
    MFS_CHECKED, MFS_DISABLED, MFS_GRAYED, MFT_SEPARATOR, MIIM_BITMAP, MIIM_CHECKMARKS, MIIM_DATA,
    MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_INITMENUPOPUP,
};
use windows_core::PWSTR;

mod icon;

use icon::{MenuCaptureScratch, RootUniqueness, capture_item_icon, decide_icon_skip};

const MAX_DEPTH: usize = 6;
const MAX_ITEMS: usize = 512;
const MAX_ICONS: usize = 64;
const MAX_TITLE_UNITS: usize = 2_048;

#[derive(Clone)]
struct MenuRow {
    menu: HMENU,
    position: u32,
    submenu: HMENU,
    id: u32,
    title: String,
    enabled: bool,
}

impl MenuRow {
    fn still_valid(&self) -> bool {
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID | MIIM_STATE | MIIM_FTYPE | MIIM_SUBMENU | MIIM_STRING,
            ..Default::default()
        };
        self.enabled
            && unsafe { GetMenuItemInfoW(self.menu, self.position, true, &mut info) }.is_ok()
            && info.fType.0 & MFT_SEPARATOR.0 == 0
            && info.fState.0 & (MFS_DISABLED | MFS_GRAYED).0 == 0
            && info.hSubMenu == self.submenu
            && info.wID == self.id
            && read_title(self.menu, self.position, info.cch) == self.title
    }
}

/// Never leaves the intercepted call or crosses a thread boundary.
pub(crate) struct CaptureBudget {
    items: usize,
    icons: usize,
    icon_time: Duration,
    icon_stats: IconCaptureStats,
    icon_skip: Option<IconSkipManifest>,
    initialization_time: Duration,
    initialized_submenus: u32,
    owner: HWND,
    defer: bool,
    root: HMENU,
    root_pending: bool,
    light_icons: bool,
    pending: Vec<(usize, MenuRow)>,
    parents: Vec<MenuRow>,
    commands: Vec<(MenuRow, Vec<MenuRow>)>,
}

impl CaptureBudget {
    pub fn expand(&mut self, index: usize) -> Vec<NativeMenuItem> {
        if self.root_pending {
            if index != 0 {
                return Vec::new();
            }
            self.root_pending = false;
            return self.expand_root();
        }
        let Some(pos) = self.pending.iter().position(|(i, _)| *i == index) else {
            return Vec::new();
        };
        let (_, row) = self.pending.swap_remove(pos);
        if !is_owner_thread(self.owner) || !row.still_valid() || self.items == 0 {
            return Vec::new();
        }
        initialize_popup(row.submenu, self.owner, row.position);
        self.initialized_submenus += 1;
        if !row.still_valid() || !is_owner_thread(self.owner) {
            return Vec::new();
        }
        let menu = row.submenu;
        self.parents.push(row);
        let items = {
            let mut scratch = MenuCaptureScratch::default();
            capture_level(menu, self.owner, 1, self, &mut scratch)
        };
        let valid = self.parents.pop().is_some_and(|row| row.still_valid());
        if valid { items } else { Vec::new() }
    }

    fn expand_root(&mut self) -> Vec<NativeMenuItem> {
        let root = self.root;
        if !is_owner_thread(self.owner) || self.items == 0 || !unsafe { IsMenu(root) }.as_bool() {
            return Vec::new();
        }
        initialize_popup(root, self.owner, 0);
        if !is_owner_thread(self.owner) || !unsafe { IsMenu(root) }.as_bool() {
            return Vec::new();
        }
        // Expanding the deferred native root captures level one and its
        // descendants eagerly under the remaining item/icon budget.
        self.defer = false;
        let mut scratch = MenuCaptureScratch::default();
        capture_level(root, self.owner, 0, self, &mut scratch)
    }

    pub fn valid_command(&self, id: u32) -> bool {
        if id == 0 || id == u32::MAX || !is_owner_thread(self.owner) {
            return false;
        }
        let mut matches = self.commands.iter().filter(|(row, _)| row.id == id);
        let Some((row, parents)) = matches.next() else {
            return false;
        };
        matches.next().is_none() && parents.iter().all(MenuRow::still_valid) && row.still_valid()
    }
}

#[cfg(test)]
unsafe fn capture_hmenu(hmenu: HMENU, hwnd_owner: HWND) -> Vec<NativeMenuItem> {
    unsafe { capture_timed(hmenu, hwnd_owner, false) }.0
}

#[cfg(test)]
pub unsafe fn capture_timed(
    hmenu: HMENU,
    hwnd_owner: HWND,
    defer: bool,
) -> (Vec<NativeMenuItem>, MenuCaptureStats, CaptureBudget) {
    unsafe { capture_timed_with_policy(hmenu, hwnd_owner, defer, None) }
}

/// Asks the owner to initialize the popup and its submenus before reading them.
///
/// # Safety
/// Call on the menu's owning thread while the caller still owns the menu. Its owner must
/// be prepared to handle `WM_INITMENUPOPUP`, `WM_MEASUREITEM`, and `WM_DRAWITEM` synchronously.
#[cfg(test)]
pub unsafe fn capture_timed_with_policy(
    hmenu: HMENU,
    hwnd_owner: HWND,
    defer: bool,
    icon_skip: Option<&IconSkipManifest>,
) -> (Vec<NativeMenuItem>, MenuCaptureStats, CaptureBudget) {
    unsafe { capture_timed_with_file_options(hmenu, hwnd_owner, defer, icon_skip, false, false) }
}

/// Extended capture entry for negotiated per-file presentation modes.
///
/// `defer_root` returns the fast native-root placeholder without initializing
/// the popup or reading icons; the first `expand(0)` initializes and eagerly
/// captures the root. `light_icons` skips owner-draw callback rendering for
/// unchecked rows while preserving real bitmaps.
///
/// # Safety
/// Same caller requirements as `capture_timed_with_policy`.
pub unsafe fn capture_timed_with_file_options(
    hmenu: HMENU,
    hwnd_owner: HWND,
    defer: bool,
    icon_skip: Option<&IconSkipManifest>,
    defer_root: bool,
    light_icons: bool,
) -> (Vec<NativeMenuItem>, MenuCaptureStats, CaptureBudget) {
    let started = Instant::now();
    let mut budget = CaptureBudget {
        items: MAX_ITEMS,
        icons: MAX_ICONS,
        icon_time: Duration::ZERO,
        icon_stats: IconCaptureStats::default(),
        icon_skip: icon_skip.filter(|m| m.is_active()).cloned(),
        initialization_time: Duration::ZERO,
        initialized_submenus: 0,
        owner: hwnd_owner,
        defer,
        root: hmenu,
        root_pending: defer_root,
        light_icons,
        pending: Vec::new(),
        parents: Vec::new(),
        commands: Vec::new(),
    };
    let items = if defer_root {
        vec![NativeMenuItem {
            deferred: true,
            title: "System menu".into(),
            ..Default::default()
        }]
    } else {
        if is_owner_thread(hwnd_owner) {
            let init = Instant::now();
            initialize_popup(hmenu, hwnd_owner, 0);
            budget.initialization_time += init.elapsed();
        }
        let mut scratch = MenuCaptureScratch::default();
        capture_level(hmenu, hwnd_owner, 0, &mut budget, &mut scratch)
    };
    let stats = MenuCaptureStats {
        total_us: started.elapsed().as_micros() as u64,
        icons_us: budget.icon_time.as_micros() as u64,
        icon_stats: Some(budget.icon_stats),
        initialization_us: Some(budget.initialization_time.as_micros() as u64),
        initialized_submenus: budget.initialized_submenus,
        deferred_root: defer_root,
        light_icons,
        ..Default::default()
    };
    (items, stats, budget)
}

fn is_owner_thread(owner: HWND) -> bool {
    !owner.is_invalid()
        && unsafe { GetWindowThreadProcessId(owner, None) } == unsafe { GetCurrentThreadId() }
}

fn initialize_popup(menu: HMENU, owner: HWND, position: u32) {
    unsafe {
        SendMessageTimeoutW(
            owner,
            WM_INITMENUPOPUP,
            WPARAM(menu.0 as usize),
            LPARAM(position as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            50,
            None,
        );
    }
}

fn capture_level(
    menu: HMENU,
    owner: HWND,
    depth: usize,
    budget: &mut CaptureBudget,
    scratch: &mut MenuCaptureScratch,
) -> Vec<NativeMenuItem> {
    let count = unsafe { GetMenuItemCount(Some(menu)) };
    let root_uniqueness = (depth == 0
        && budget
            .icon_skip
            .as_ref()
            .is_some_and(IconSkipManifest::is_active))
    .then(|| RootUniqueness::scan(menu, budget.items));
    let mut items = Vec::with_capacity((count.max(0) as usize).min(budget.items));
    for position in 0..count.max(0) as u32 {
        if budget.items == 0 {
            break;
        }
        budget.items -= 1;

        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID
                | MIIM_FTYPE
                | MIIM_STATE
                | MIIM_STRING
                | MIIM_SUBMENU
                | MIIM_BITMAP
                | MIIM_CHECKMARKS
                | MIIM_DATA,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(menu, position, true, &mut info) }.is_err() {
            continue;
        }
        if info.fType.0 & MFT_SEPARATOR.0 != 0 {
            items.push(NativeMenuItem {
                enabled: false,
                is_separator: true,
                ..Default::default()
            });
            continue;
        }

        let raw_title = read_title(menu, position, info.cch);
        let title = native_display_title(&raw_title);
        let verb = infer_verb(&title).map(str::to_owned);
        let submenu = info.hSubMenu;
        let skip_decision = decide_icon_skip(
            depth,
            submenu.is_invalid(),
            info.fState.contains(MFS_CHECKED),
            &raw_title,
            &title,
            verb.as_deref(),
            budget.icon_skip.as_ref(),
            root_uniqueness.as_ref(),
        );
        let started = Instant::now();
        let icon_rgba = capture_item_icon(menu, owner, &info, budget, scratch, skip_decision);
        budget.icon_time += started.elapsed();
        let enabled = info.fState.0 & (MFS_DISABLED | MFS_GRAYED).0 == 0;
        let row = MenuRow {
            menu,
            position,
            submenu,
            enabled,
            id: info.wID,
            title: raw_title.clone(),
        };
        let deferred = budget.defer && depth == 0 && !submenu.is_invalid();
        let mut children = Vec::new();
        if deferred {
            budget.pending.push((items.len(), row));
        } else if !submenu.is_invalid() && depth < MAX_DEPTH && budget.items > 0 {
            if !owner.is_invalid() {
                // The owner may populate a previously empty submenu or replace its items.
                budget.initialized_submenus += 1;
                let init = Instant::now();
                initialize_popup(submenu, owner, position);
                budget.initialization_time += init.elapsed();
            }
            budget.parents.push(row);
            children = capture_level(submenu, owner, depth + 1, budget, scratch);
            budget.parents.pop();
        } else if submenu.is_invalid() && enabled {
            budget.commands.push((row, budget.parents.clone()));
        }

        items.push(NativeMenuItem {
            deferred,
            command_id: if submenu.is_invalid() && info.wID != u32::MAX {
                info.wID
            } else {
                0
            },
            title,
            raw_title,
            verb,
            enabled,
            checked: info.fState.0 & MFS_CHECKED.0 != 0,
            is_separator: false,
            children,
            icon_rgba,
        });
    }
    items
}

fn read_title(menu: HMENU, position: u32, units: u32) -> String {
    if units == 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; (units as usize).min(MAX_TITLE_UNITS) + 1];
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_STRING,
        dwTypeData: PWSTR(buffer.as_mut_ptr()),
        cch: buffer.len() as u32,
        ..Default::default()
    };
    if unsafe { GetMenuItemInfoW(menu, position, true, &mut info) }.is_err() {
        return String::new();
    }
    String::from_utf16_lossy(buffer.split(|&ch| ch == 0).next().unwrap_or_default())
}

#[cfg(test)]
mod tests;
