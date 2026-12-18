use std::collections::HashMap;
use std::mem::size_of;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use arem_core::context::{
    IconCaptureStats, MenuCaptureStats, infer_verb, native_display_title, native_title_key,
};
use arem_core::{IconSkipManifest, IconSkipMode, MenuIconData, NativeMenuItem};
use arem_win::icon::MenuBitmapReader;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, GdiFlush, HBITMAP, HDC, HGDIOBJ, RestoreDC, SaveDC, SelectObject,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuItemCount, GetMenuItemInfoW, GetSystemMetrics, GetWindowThreadProcessId,
    HBMMENU_CALLBACK, HBMMENU_POPUP_MINIMIZE, HMENU, IsMenu, MENUITEMINFOW, MFS_CHECKED,
    MFS_DISABLED, MFS_GRAYED, MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_BITMAP, MIIM_CHECKMARKS,
    MIIM_DATA, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, SM_CXSMICON,
    SM_CYSMICON, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_DRAWITEM,
    WM_INITMENUPOPUP, WM_MEASUREITEM,
};
use windows_core::{Owned, PWSTR};

const MAX_DEPTH: usize = 6;
const MAX_ITEMS: usize = 512;
const MAX_ICONS: usize = 64;
const MAX_TITLE_UNITS: usize = 2_048;

const ODT_MENU: u32 = 1;
const ODA_DRAWENTIRE: u32 = 1;

// DRAWITEMSTRUCT and MEASUREITEMSTRUCT are gated behind Win32_UI_Controls in windows-rs.
#[repr(C)]
#[derive(Clone, Copy)]
struct DrawItemStruct {
    control_type: u32,
    control_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    menu: HWND,
    dc: HDC,
    rect: RECT,
    item_data: usize,
}

#[repr(C)]
struct MeasureItemStruct {
    control_type: u32,
    control_id: u32,
    item_id: u32,
    item_width: u32,
    item_height: u32,
    item_data: usize,
}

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkipDecision {
    Capture,
    Observe,
    Skip,
}

#[derive(Default)]
struct RootUniqueness {
    verbs: HashMap<String, usize>,
    titles: HashMap<String, usize>,
}

impl RootUniqueness {
    fn scan(menu: HMENU, limit: usize) -> Self {
        let mut counts = Self::default();
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        let capped = (count.max(0) as usize).min(limit);
        for position in 0..capped as u32 {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_STRING,
                ..Default::default()
            };
            if unsafe { GetMenuItemInfoW(menu, position, true, &mut info) }.is_err()
                || info.fType.0 & MFT_SEPARATOR.0 != 0
            {
                continue;
            }
            let raw_title = read_title(menu, position, info.cch);
            let title = native_display_title(&raw_title);
            let title_key = native_title_key(&title);
            if !title_key.is_empty() {
                *counts.titles.entry(title_key).or_insert(0) += 1;
            }
            if let Some(verb) = infer_verb(&title) {
                *counts.verbs.entry(verb.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }
        counts
    }

    fn is_unique(&self, verb: &str, title: &str) -> bool {
        let title_key = native_title_key(title);
        !title_key.is_empty()
            && self.verbs.get(&verb.to_ascii_lowercase()) == Some(&1)
            && self.titles.get(&title_key) == Some(&1)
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

#[allow(clippy::too_many_arguments)]
fn decide_icon_skip(
    depth: usize,
    is_leaf: bool,
    checked: bool,
    raw_title: &str,
    title: &str,
    verb: Option<&str>,
    manifest: Option<&IconSkipManifest>,
    uniqueness: Option<&RootUniqueness>,
) -> SkipDecision {
    if depth != 0 || !is_leaf || checked || raw_title.trim().is_empty() {
        return SkipDecision::Capture;
    }
    let (Some(verb), Some(manifest), Some(uniqueness)) = (verb, manifest, uniqueness) else {
        return SkipDecision::Capture;
    };
    if !manifest.contains_verb(verb) || !uniqueness.is_unique(verb, title) {
        return SkipDecision::Capture;
    }
    match manifest.mode {
        IconSkipMode::Off => SkipDecision::Capture,
        IconSkipMode::ObserveOnly => SkipDecision::Observe,
        IconSkipMode::Enabled => SkipDecision::Skip,
    }
}

fn capture_item_icon(
    menu: HMENU,
    owner: HWND,
    info: &MENUITEMINFOW,
    budget: &mut CaptureBudget,
    scratch: &mut MenuCaptureScratch,
    skip_decision: SkipDecision,
) -> Option<MenuIconData> {
    let checked = info.fState.contains(MFS_CHECKED);
    let checkmark = if checked {
        info.hbmpChecked
    } else {
        info.hbmpUnchecked
    };
    let bitmaps = [
        Some(info.hbmpItem),
        (checkmark != info.hbmpItem).then_some(checkmark),
    ];
    let is_real_bitmap = |bitmap: HBITMAP| {
        !bitmap.is_invalid()
            && bitmap != HBMMENU_CALLBACK
            && !(1..=HBMMENU_POPUP_MINIMIZE.0 as usize).contains(&(bitmap.0 as usize))
    };
    let owner_draw_eligible = (info.hbmpItem == HBMMENU_CALLBACK
        || info.fType.contains(MFT_OWNERDRAW))
        && is_owner_thread(owner);
    let skip_owner_draw = budget.light_icons && !checked;
    let has_bitmap = bitmaps.iter().flatten().copied().any(is_real_bitmap);
    if !has_bitmap && (!owner_draw_eligible || skip_owner_draw) {
        return None;
    }

    budget.icon_stats.candidates += 1;
    match skip_decision {
        SkipDecision::Capture => {}
        SkipDecision::Observe => {
            budget.icon_stats.would_skip_builtin += 1;
        }
        SkipDecision::Skip => {
            budget.icon_stats.skipped_builtin += 1;
            return None;
        }
    }
    let mut attempted = false;

    for bitmap in bitmaps.into_iter().flatten() {
        if budget.icons == 0 {
            if attempted {
                budget.icon_stats.failed += 1;
            } else {
                budget.icon_stats.budget_capped += 1;
            }
            return None;
        }
        if !is_real_bitmap(bitmap) {
            continue;
        }
        budget.icons -= 1;
        attempted = true;
        if let Some(icon) = unsafe { scratch.bitmaps.hbitmap_to_rgba(bitmap) } {
            budget.icon_stats.converted += 1;
            budget.icon_stats.image_bytes = budget
                .icon_stats
                .image_bytes
                .saturating_add(icon.raw_rgba_bytes());
            return Some(icon);
        }
    }

    if !owner_draw_eligible || skip_owner_draw {
        if attempted {
            budget.icon_stats.failed += 1;
        } else {
            budget.icon_stats.budget_capped += 1;
        }
        return None;
    }
    if budget.icons == 0 {
        if attempted {
            budget.icon_stats.failed += 1;
        } else {
            budget.icon_stats.budget_capped += 1;
        }
        return None;
    }
    budget.icons -= 1;
    let icon = capture_drawn_icon(menu, owner, info, scratch);
    if let Some(icon) = icon {
        budget.icon_stats.converted += 1;
        budget.icon_stats.image_bytes = budget
            .icon_stats
            .image_bytes
            .saturating_add(icon.raw_rgba_bytes());
        Some(icon)
    } else {
        budget.icon_stats.failed += 1;
        None
    }
}

struct MenuIconDc {
    handle: HDC,
    previous_bitmap: HGDIOBJ,
}

impl MenuIconDc {
    fn acquire(bitmap: HBITMAP) -> Option<Self> {
        let handle = unsafe { CreateCompatibleDC(None) };
        if handle.is_invalid() {
            return None;
        }
        let previous_bitmap = unsafe { SelectObject(handle, bitmap.into()) };
        let dc = Self {
            handle,
            previous_bitmap,
        };
        (!previous_bitmap.is_invalid()).then_some(dc)
    }
}

impl Drop for MenuIconDc {
    fn drop(&mut self) {
        unsafe {
            if !self.previous_bitmap.is_invalid() {
                SelectObject(self.handle, self.previous_bitmap);
            }
            let _ = DeleteDC(self.handle);
        }
    }
}

// Only our own scratch surface is shared during a synchronous traversal. The
// DC must drop before the DIB so that the bitmap is deselected before deletion.
struct MenuIconCanvas {
    dc: MenuIconDc,
    _bitmap: Owned<HBITMAP>,
    bits: NonNull<[u8; 4]>,
    width: i32,
    height: i32,
}

impl MenuIconCanvas {
    fn new(width: i32, height: i32) -> Option<Self> {
        let dib = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = unsafe {
            Owned::new(CreateDIBSection(None, &dib, DIB_RGB_COLORS, &mut bits, None, 0).ok()?)
        };
        Some(Self {
            dc: MenuIconDc::acquire(*bitmap)?,
            _bitmap: bitmap,
            bits: NonNull::new(bits.cast())?,
            width,
            height,
        })
    }

    fn render(
        &mut self,
        owner: HWND,
        mut draw: DrawItemStruct,
        background: [u8; 4],
    ) -> Option<&[[u8; 4]]> {
        // A same-thread send keeps the draw struct and DC valid through the callback.
        if !is_owner_thread(owner) {
            return None;
        }
        let dc = self.dc.handle;
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return None;
        }
        let len = self.width as usize * self.height as usize;
        unsafe { std::slice::from_raw_parts_mut(self.bits.as_ptr(), len) }.fill(background);
        let result = unsafe {
            SendMessageTimeoutW(
                owner,
                WM_DRAWITEM,
                WPARAM(0),
                LPARAM((&raw mut draw) as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                40,
                None,
            )
        };
        let flushed = unsafe { GdiFlush() }.as_bool();
        let restored = unsafe { RestoreDC(dc, saved) }.as_bool();
        if result.0 == 0 || !flushed || !restored {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(self.bits.as_ptr(), len) })
    }
}

// One short-lived scratch per capture_level traversal, shared with recursive
// levels, owns the lazy screen DC and reusable owner-draw surface.
#[derive(Default)]
struct MenuCaptureScratch {
    bitmaps: MenuBitmapReader,
    canvas: Option<MenuIconCanvas>,
}

fn capture_drawn_icon(
    menu: HMENU,
    owner: HWND,
    info: &MENUITEMINFOW,
    scratch: &mut MenuCaptureScratch,
) -> Option<MenuIconData> {
    let mut measure = MeasureItemStruct {
        control_type: ODT_MENU,
        control_id: 0,
        item_id: info.wID,
        item_width: 0,
        item_height: 0,
        item_data: info.dwItemData,
    };
    // capture_item_icon checks that the owner is on this thread before passing a stack pointer.
    unsafe {
        SendMessageTimeoutW(
            owner,
            WM_MEASUREITEM,
            WPARAM(0),
            LPARAM((&raw mut measure) as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            30,
            None,
        );
    }
    // Some shell extensions set both flags and draw the entire row, including
    // the icon gutter. Only a bitmap-only callback gets an icon-sized canvas.
    let bitmap_callback = info.hbmpItem == HBMMENU_CALLBACK
        && !info.fType.contains(MFT_OWNERDRAW)
        && measure.item_width <= 48;
    let (width, height) = if bitmap_callback {
        let icon_dimension = |measured, metric| {
            if (12..=48).contains(&measured) {
                measured as i32
            } else {
                unsafe { GetSystemMetrics(metric) }.max(1)
            }
        };
        (
            icon_dimension(measure.item_width, SM_CXSMICON),
            icon_dimension(measure.item_height, SM_CYSMICON),
        )
    } else {
        let height = owner_draw_height(measure.item_height, unsafe {
            GetSystemMetrics(SM_CYSMICON)
        });
        (measure.item_width.clamp(160, 280) as i32, height)
    };
    // Drop a mismatched or failed surface, including after a failed RestoreDC.
    let mut canvas = match scratch.canvas.take() {
        Some(canvas) if (canvas.width, canvas.height) == (width, height) => canvas,
        _ => MenuIconCanvas::new(width, height)?,
    };
    let draw = DrawItemStruct {
        control_type: ODT_MENU,
        control_id: 0,
        item_id: info.wID,
        item_action: ODA_DRAWENTIRE,
        item_state: 0,
        menu: HWND(menu.0),
        dc: canvas.dc.handle,
        rect: RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        },
        item_data: info.dwItemData,
    };
    // Give extensions the full row for layout, but copy and convert only the
    // area inspected by row_icon. Alpha in the label must not mask a GDI icon.
    let columns = if bitmap_callback { width } else { 2 * height } as usize;
    let black = canvas.render(owner, draw, [0; 4])?;
    let mut pixels = copy_icon_columns(black, width as usize, columns);
    if pixels.iter().all(|pixel| pixel[3] == 0) {
        // Recover legacy GDI coverage directly from the white pass in the DIB.
        let white = canvas.render(owner, draw, [255, 255, 255, 0])?;
        for (row, matte) in pixels
            .chunks_exact_mut(columns)
            .zip(white.chunks_exact(width as usize))
        {
            for (pixel, &background) in row.iter_mut().zip(matte) {
                *pixel = drawn_pixel_to_rgba(*pixel, Some(background));
            }
        }
    } else {
        for pixel in &mut pixels {
            *pixel = drawn_pixel_to_rgba(*pixel, None);
        }
    }
    scratch.canvas = Some(canvas);
    if !bitmap_callback {
        return row_icon(pixels, columns, height as usize);
    }
    if pixels.iter().all(|pixel| pixel[3] == 0) {
        return None;
    }
    MenuIconData::from_rgba(width as u32, height as u32, pixels.as_flattened())
}

fn owner_draw_height(measured: u32, small_icon: i32) -> i32 {
    // Explorer sometimes reports only the padding (0, 3 or 6 px) while
    // drawing a full DPI-scaled small icon.
    (measured.clamp(18, 32) as i32).max(small_icon.clamp(0, 64))
}

fn row_icon(mut pixels: Vec<[u8; 4]>, width: usize, height: usize) -> Option<MenuIconData> {
    // Skip any transparent border. A solid panel painted over both mattes
    // has the same color in the padding on both sides of the icon.
    let middle = &pixels[height / 2 * width..][..height / 2];
    let rows = pixels.chunks_exact(width);
    let background = middle
        .windows(2)
        .position(|pair| pair[0][3] == 255 && pair[0] == pair[1])
        .filter(|&x| {
            rows.clone()
                .filter(|row| {
                    row[x] == middle[x] && row[3 * height / 2..2 * height].contains(&middle[x])
                })
                .count()
                >= height / 2
        })
        .map(|x| middle[x]);
    if let Some(background) = background {
        for row in pixels.chunks_exact_mut(width) {
            for pixel in &mut row[..2 * height] {
                if *pixel == background {
                    *pixel = [0; 4];
                }
            }
        }
    }

    // Padding scales with DPI. Search only the gutter so a text-only row
    // falls back to its semantic icon instead of capturing the label.
    let rows = pixels.chunks_exact(width);
    let has_ink = |x: usize| rows.clone().any(|row| row[x][3] != 0);
    let mut left = (0..height).find(|&x| has_ink(x))?;
    if background.is_some() {
        // Keep narrower glyphs centered in the square.
        let trailing = (left..left + height)
            .rev()
            .take_while(|&x| !has_ink(x))
            .count();
        left = left.saturating_sub(trailing / 2);
    }
    // Compact the square into the same buffer. Each destination ends before
    // the next source row because the gutter is at least one square wide.
    for y in 0..height {
        let start = y * width + left;
        pixels.copy_within(start..start + height, y * height);
    }
    let icon = &pixels[..height * height];
    MenuIconData::from_rgba(height as u32, height as u32, icon.as_flattened())
}

fn copy_icon_columns(pixels: &[[u8; 4]], width: usize, columns: usize) -> Vec<[u8; 4]> {
    if width == columns {
        return pixels.to_vec();
    }
    let rows = pixels.chunks_exact(width);
    let mut icon = Vec::with_capacity(rows.len() * columns);
    for row in rows {
        icon.extend_from_slice(&row[..columns]);
    }
    icon
}

fn drawn_pixel_to_rgba(black: [u8; 4], white: Option<[u8; 4]>) -> [u8; 4] {
    let [blue, green, red, drawn_alpha] = black;
    let alpha = if drawn_alpha != 0 {
        drawn_alpha
    } else if white == Some(black) {
        255
    } else if let Some(white) = white {
        // The increase from the black pass to the white pass is visible background.
        let uncovered: u16 = (0..3)
            .map(|i| u16::from(white[i].saturating_sub(black[i])))
            .sum();
        255 - ((uncovered + 1) / 3) as u8
    } else {
        0
    };
    if alpha == 0 {
        return [0; 4];
    }
    if alpha == 255 || (drawn_alpha != 0 && red.max(green).max(blue) > drawn_alpha) {
        return [red, green, blue, alpha];
    }
    let straight = |channel| {
        let alpha = u16::from(alpha);
        ((u16::from(channel) * 255 + alpha / 2) / alpha).min(255) as u8
    };
    [straight(red), straight(green), straight(blue), alpha]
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
mod tests {
    use super::*;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, LRESULT};
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, FillRect, GetPixel, SetPixelV};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        IsMenu, MF_BYPOSITION, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
        MFT_STRING, RegisterClassW, SetMenuItemBitmaps, SetMenuItemInfoW, UnregisterClassW,
        WINDOW_EX_STYLE, WNDCLASSW, WS_POPUP,
    };
    use windows_core::{PCWSTR, w};

    struct Menu(HMENU);

    impl Drop for Menu {
        fn drop(&mut self) {
            let _ = unsafe { DestroyMenu(self.0) };
        }
    }

    const LAZY_ICON_ID: u32 = 103;
    const DRAW_ITEM_DATA: usize = 0x2345;

    struct MenuOwner {
        hwnd: HWND,
        instance: HINSTANCE,
        class_name: PCWSTR,
    }

    impl MenuOwner {
        fn new(class_name: PCWSTR) -> Self {
            let instance = HINSTANCE(unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap().0);
            let class = WNDCLASSW {
                lpfnWndProc: Some(menu_owner_proc),
                hInstance: instance,
                lpszClassName: class_name,
                ..Default::default()
            };
            assert_ne!(unsafe { RegisterClassW(&class) }, 0);
            let mut owner = Self {
                hwnd: HWND::default(),
                instance,
                class_name,
            };
            owner.hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(instance),
                    None,
                )
            }
            .unwrap();
            owner
        }
    }

    impl Drop for MenuOwner {
        fn drop(&mut self) {
            unsafe {
                if !self.hwnd.is_invalid() {
                    let _ = DestroyWindow(self.hwnd);
                }
                let _ = UnregisterClassW(self.class_name, Some(self.instance));
            }
        }
    }

    unsafe extern "system" fn menu_owner_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_INITMENUPOPUP if lparam.0 == 0 => {
                attach_lazy_icon(HMENU(wparam.0 as _));
                LRESULT(0)
            }
            WM_MEASUREITEM => measure_icon(wparam, lparam),
            WM_DRAWITEM => draw_icon(wparam, lparam),
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn attach_lazy_icon(menu: HMENU) {
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_DATA,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(menu, LAZY_ICON_ID, false, &mut info) }.is_ok() {
            info.fMask = MIIM_BITMAP;
            info.hbmpItem = HBITMAP(info.dwItemData as _);
            let _ = unsafe { SetMenuItemInfoW(menu, LAZY_ICON_ID, false, &info) };
        }
    }

    fn measure_icon(wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let Some(measure) = (unsafe { (lparam.0 as *mut MeasureItemStruct).as_mut() }) else {
            return LRESULT(0);
        };
        if measure.control_type != ODT_MENU
            || measure.control_id != 0
            || wparam.0 != 0
            || measure.item_width != 0
            || measure.item_height != 0
            || measure.item_data != DRAW_ITEM_DATA
        {
            return LRESULT(0);
        }
        (measure.item_width, measure.item_height) = match measure.item_id {
            101 => (24, 20),
            102 => (350, 40),
            104..=108 => (240, 24),
            _ => return LRESULT(0),
        };
        LRESULT(1)
    }

    fn draw_icon(wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let Some(draw) = (unsafe { (lparam.0 as *const DrawItemStruct).as_ref() }) else {
            return LRESULT(0);
        };
        let (width, height, x) = match draw.item_id {
            101 => (24, 20, 1),
            102 => (280, 32, 5),
            104..=108 => (240, 24, 12),
            _ => return LRESULT(0),
        };
        if draw.control_type != ODT_MENU
            || draw.control_id != 0
            || wparam.0 != 0
            || draw.item_action != ODA_DRAWENTIRE
            || draw.item_state != 0
            || draw.item_data != DRAW_ITEM_DATA
            || !unsafe { IsMenu(HMENU(draw.menu.0)) }.as_bool()
            || (
                draw.rect.left,
                draw.rect.top,
                draw.rect.right,
                draw.rect.bottom,
            ) != (0, 0, width, height)
        {
            return LRESULT(0);
        }
        unsafe {
            if draw.item_id == 107 {
                return LRESULT(1);
            }
            if draw.item_id == 108 {
                // Simulate an extension accidentally popping our saved state.
                let _ = RestoreDC(draw.dc, -1);
                return LRESULT(1);
            }
            if (104..=106).contains(&draw.item_id) {
                // The shell draws the menu background, an optional icon after
                // 12 px of padding, and the start of the command label.
                let background = Owned::new(CreateSolidBrush(COLORREF(0x002c_2c2c)));
                let foreground = Owned::new(CreateSolidBrush(COLORREF(0x00d7_7800)));
                // Explorer can leave a transparent border outside the painted
                // background, including on rows with no icon at all.
                let panel = RECT {
                    left: if draw.item_id == 106 { 0 } else { 3 },
                    top: if draw.item_id == 104 { 3 } else { 0 },
                    ..draw.rect
                };
                FillRect(draw.dc, &panel, *background);
                let label = RECT {
                    left: 48,
                    top: 4,
                    right: 92,
                    bottom: 20,
                };
                FillRect(draw.dc, &label, *foreground);
                if draw.item_id != 104 {
                    let icon = RECT {
                        left: x,
                        top: 0,
                        right: x + height,
                        bottom: height,
                    };
                    FillRect(draw.dc, &icon, *foreground);
                    let _ = SetPixelV(draw.dc, x + height - 1, 12, COLORREF(0x0000_00ff));
                }
                return LRESULT(1);
            }
            let y = 1;
            let _ = SetPixelV(draw.dc, x, y, COLORREF(0x00C0_6020));
            let _ = SetPixelV(draw.dc, x + 1, y, COLORREF(0));
            // Paint the antialiased edge of a red stroke at 50 percent coverage.
            let matte = GetPixel(draw.dc, x + 2, y).0;
            let blended = 0x80 + ((matte & 0x00FE_FEFE) >> 1);
            let _ = SetPixelV(draw.dc, x + 2, y, COLORREF(blended));
            if draw.item_id == 102 {
                // Model a row label starting immediately after the icon square.
                let _ = SetPixelV(draw.dc, x + height, y, COLORREF(0x0000_FFFF));
            }
        }
        LRESULT(1)
    }

    #[test]
    fn captures_real_menu_tree_with_flags_mnemonics_and_verbs() {
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 100, w!("&Open")).unwrap();
            AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null()).unwrap();
            AppendMenuW(menu.0, MF_STRING | MF_GRAYED, 101, w!("Properties(&R)")).unwrap();
            AppendMenuW(
                submenu.0,
                MF_STRING | MF_CHECKED,
                102,
                w!("复制(&C)\tCtrl+C"),
            )
            .unwrap();
            AppendMenuW(menu.0, MF_POPUP, submenu.0.0 as usize, w!("新建（&W）")).unwrap();
        }
        // DestroyMenu on the parent also destroys its owned submenu.
        std::mem::forget(submenu);

        assert_eq!(
            unsafe { capture_hmenu(menu.0, HWND::default()) },
            vec![
                NativeMenuItem {
                    command_id: 100,
                    title: "Open".into(),
                    raw_title: "&Open".into(),
                    verb: Some("open".into()),
                    ..Default::default()
                },
                NativeMenuItem {
                    enabled: false,
                    is_separator: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 101,
                    title: "Properties(R)".into(),
                    raw_title: "Properties(&R)".into(),
                    verb: Some("properties".into()),
                    enabled: false,
                    ..Default::default()
                },
                NativeMenuItem {
                    title: "新建（W）".into(),
                    raw_title: "新建（&W）".into(),
                    verb: Some("new".into()),
                    children: vec![NativeMenuItem {
                        command_id: 102,
                        title: "复制(C)".into(),
                        raw_title: "复制(&C)\tCtrl+C".into(),
                        verb: Some("copy".into()),
                        checked: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ]
        );
    }

    #[test]
    fn captured_localized_commands_share_the_resolver_and_keep_their_original_ids() {
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 41, w!("切り取り(&T)\tCtrl+X")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 42, w!("복사（&C）…")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 43, w!("&EINFÜGEN\tStrg+V")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 44, w!("Пере&именовать\tF2")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 45, w!("&Eliminar")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 46, w!("P&ROPRIÉTÉS …")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 47, w!("Delete (1)")).unwrap();
        }
        let ctx = arem_core::MenuContext {
            native_items: unsafe { capture_hmenu(menu.0, HWND::default()) },
            ..arem_core::MenuContext::sample_file()
        };
        assert_eq!(ctx.native_items[6].verb, None);
        let resolved =
            arem_core::MenuEngine::resolve(&arem_core::default_nilesoft_config(), &ctx, None);
        assert_eq!(resolved.quick_actions.len(), 6);
        for (index, action) in resolved.quick_actions.iter().enumerate() {
            assert!(action.enabled);
            assert!(
                matches!(action.origin, Some(arem_core::ResolvedOrigin::Native {command_id, ..}) if command_id == index as u32 + 41)
            );
        }
    }

    #[test]
    fn hiding_share_and_quick_access_preserves_permissions_and_favorites() {
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let access = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 101, w!("&Share…")).unwrap();
            AppendMenuW(access.0, MF_STRING, 102, w!("特定用户…")).unwrap();
            AppendMenuW(
                menu.0,
                MF_POPUP,
                access.0.0 as usize,
                w!("授予访问权限(&G)"),
            )
            .unwrap();
            std::mem::forget(access);
            AppendMenuW(menu.0, MF_STRING, 103, w!("固定到快速访问")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 104, w!("添加到收藏夹")).unwrap();
        }
        let ctx = arem_core::MenuContext {
            native_items: unsafe { capture_hmenu(menu.0, HWND::default()) },
            ..arem_core::MenuContext::sample_file()
        };
        let mut config = arem_core::default_nilesoft_config();
        config.items.clear();
        for rule in &mut config.native_rules {
            if matches!(rule.id.as_str(), "hide-share" | "hide-quick-access-pin") {
                rule.enabled = true;
            }
        }
        let resolved = arem_core::MenuEngine::resolve(&config, &ctx, None);
        let rows = resolved.filter_flat("");
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["native:102", "native:104"]
        );
        assert_eq!(rows[0].path_label(), "授予访问权限(G) › 特定用户…");
    }

    #[test]
    fn infers_common_explorer_verbs_from_english_and_chinese_titles() {
        for (titles, verb) in [
            (&["Paste", "粘贴(P)", "貼上（P）"][..], "paste"),
            (
                &[
                    "Open file location (I)",
                    "打开文件所在的位置",
                    "開啟檔案位置",
                ][..],
                "openlocation",
            ),
            (
                &[
                    "Run as administrator",
                    "以管理员身份运行",
                    "以系統管理員身分執行",
                ][..],
                "runas",
            ),
            (
                &["Copy as path", "复制文件地址", "複製為路徑"][..],
                "copyaspath",
            ),
            (
                &["Pin to Quick access", "固定到快速访问", "釘選到快速存取"][..],
                "pintohome",
            ),
            (
                &["Add to Favorites", "添加到收藏夹", "加入我的最愛"][..],
                "addtofavorites",
            ),
            (&["Share", "共享", "共用"][..], "share"),
            (&["Create shortcut", "创建快捷方式", "建立捷徑"][..], "link"),
            (
                &["Restore previous versions", "还原以前的版本", "還原舊版"][..],
                "restore",
            ),
            (
                &["Give access to", "授予访问权限", "授與存取權"][..],
                "giveaccessto",
            ),
            (
                &[
                    "Troubleshoot compatibility…",
                    "兼容性疑难解答",
                    "相容性疑難排解",
                ][..],
                "wrench",
            ),
            (&["Refresh", "刷新", "重新整理"][..], "refresh"),
            (&["View", "查看", "檢視"][..], "eye"),
        ] {
            for title in titles {
                assert_eq!(infer_verb(title), Some(verb), "{title}");
            }
        }
    }

    #[test]
    fn rejects_invalid_menu_and_limits_total_items() {
        assert!(unsafe { capture_hmenu(HMENU::default(), HWND::default()) }.is_empty());
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        for _ in 0..MAX_ITEMS + 1 {
            unsafe { AppendMenuW(menu.0, MF_STRING, 1, w!("&Open")) }.unwrap();
        }
        assert_eq!(
            unsafe { capture_hmenu(menu.0, HWND::default()) }.len(),
            MAX_ITEMS
        );
    }

    fn menu_bitmap(bgra: [u8; 4]) -> Owned<HBITMAP> {
        let dib_info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 16,
                biHeight: -16,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = unsafe {
            Owned::new(
                CreateDIBSection(None, &dib_info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap(),
            )
        };
        assert!(!bits.is_null());
        unsafe { std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), 16 * 16) }.fill(bgra);
        bitmap
    }

    #[test]
    fn capture_metrics_include_initialization_and_keep_all_commands() {
        let owner = MenuOwner::new(w!("AremCaptureTimingTest"));
        let parent = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let child = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(child.0, MF_STRING, 123, w!("Copy")).unwrap();
            AppendMenuW(parent.0, MF_POPUP, child.0.0 as usize, w!("Tools")).unwrap();
        }
        std::mem::forget(child);
        let (items, stats, _) = unsafe { capture_timed(parent.0, owner.hwnd, false) };
        assert_eq!(items[0].children[0].command_id, 123);
        assert_eq!(stats.initialized_submenus, 1);
        assert!(stats.icons_us + stats.initialization_us.unwrap() <= stats.total_us);
        let (root, stats, mut session) = unsafe { capture_timed(parent.0, owner.hwnd, true) };
        assert!(root[0].deferred && root[0].children.is_empty());
        assert_eq!(stats.initialized_submenus, 0);
        assert!(!session.valid_command(123));
        assert_eq!(session.expand(0), items[0].children);
        assert!(session.expand(0).is_empty());
        assert!(session.valid_command(123));
        let info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_STATE,
            fState: MFS_GRAYED,
            ..Default::default()
        };
        unsafe { SetMenuItemInfoW(parent.0, 0, true, &info) }.unwrap();
        assert!(!session.valid_command(123));
    }

    #[test]
    fn initializes_the_root_popup_before_capturing_lazy_icons() {
        let owner = MenuOwner::new(w!("AremMenuInitTestWindow"));
        let bitmap = menu_bitmap([5, 30, 60, 255]);
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_DATA,
            dwItemData: (*bitmap).0 as usize,
            ..Default::default()
        };
        unsafe {
            AppendMenuW(menu.0, MF_STRING, LAZY_ICON_ID as usize, w!("Lazy icon")).unwrap();
            SetMenuItemInfoW(menu.0, LAZY_ICON_ID, false, &info).unwrap();
        }
        let before = unsafe { capture_hmenu(menu.0, HWND::default()) };
        assert!(before[0].icon_rgba.is_none());

        let items = unsafe { capture_hmenu(menu.0, owner.hwnd) };
        let icon = items[0].icon_rgba.as_ref().expect("lazy root menu bitmap");
        assert_eq!((icon.width, icon.height), (16, 16));
        assert_eq!(
            icon.decode_rgba().unwrap(),
            [60, 30, 5, 255].repeat(16 * 16)
        );
    }

    #[test]
    fn captures_checked_and_unchecked_bitmaps_when_hbmp_item_is_null() {
        let unchecked = menu_bitmap([5, 30, 60, 255]);
        let checked = menu_bitmap([45, 15, 1, 255]);
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        for (position, state) in [MF_STRING, MF_STRING | MF_CHECKED].into_iter().enumerate() {
            unsafe {
                AppendMenuW(menu.0, state, position + 1, w!("Checkmark icon")).unwrap();
                SetMenuItemBitmaps(
                    menu.0,
                    position as u32,
                    MF_BYPOSITION,
                    Some(*unchecked),
                    Some(*checked),
                )
                .unwrap();
                let mut info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_BITMAP,
                    ..Default::default()
                };
                GetMenuItemInfoW(menu.0, position as u32, true, &mut info).unwrap();
                assert!(info.hbmpItem.is_invalid());
            }
        }
        let items = unsafe { capture_hmenu(menu.0, HWND::default()) };
        assert_eq!(items.len(), 2);
        for (item, expected) in items.iter().zip([[60, 30, 5, 255], [1, 15, 45, 255]]) {
            let icon = item.icon_rgba.as_ref().expect("checkmark bitmap");
            assert_eq!((icon.width, icon.height), (16, 16));
            assert_eq!(icon.decode_rgba().unwrap(), expected.repeat(16 * 16));
        }
    }

    #[test]
    fn measures_callback_icons_and_crops_full_owner_drawn_rows() {
        let owner = MenuOwner::new(w!("AremMenuDrawTestWindow"));
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        for (position, (bitmap, kind)) in [
            (HBMMENU_CALLBACK, MFT_STRING),
            (HBITMAP::default(), MFT_OWNERDRAW),
        ]
        .into_iter()
        .enumerate()
        {
            let info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: kind,
                hbmpItem: bitmap,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            };
            unsafe {
                AppendMenuW(menu.0, MF_STRING, 101 + position, w!("Drawn icon")).unwrap();
                SetMenuItemInfoW(menu.0, position as u32, true, &info).unwrap();
            }
        }

        let items = unsafe { capture_hmenu(menu.0, owner.hwnd) };
        assert_eq!(items.len(), 2);
        for (item, (width, height, left)) in items.into_iter().zip([(24, 20, 1), (32, 32, 0)]) {
            let icon = item.icon_rgba.expect("owner-drawn menu icon");
            assert_eq!((icon.width, icon.height), (width, height));
            let mut expected = vec![[0; 4]; (width * height) as usize];
            let start = (width + left) as usize;
            expected[start..start + 3].copy_from_slice(&[
                [32, 96, 192, 255],
                [0, 0, 0, 255],
                [255, 0, 0, 128],
            ]);
            assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
        }
    }

    #[test]
    fn alpha_in_the_row_label_does_not_suppress_legacy_icon_recovery() {
        let mut pixels = vec![[0; 4]; 280 * 32];
        for (y, row) in pixels.as_chunks_mut::<280>().0.iter_mut().enumerate() {
            row[63] = [y as u8, 100, 200, 0];
            row[64..].fill([255; 4]);
        }
        let gutter = copy_icon_columns(&pixels, 280, 64);
        assert_eq!(gutter.len(), 64 * 32);
        assert!(gutter.iter().all(|pixel| pixel[3] == 0));
        assert_eq!(gutter.last(), Some(&[31, 100, 200, 0]));
        assert_eq!(copy_icon_columns(&pixels, 280, 280), pixels);
    }

    #[test]
    fn owner_draw_canvas_fits_the_scaled_system_icon() {
        for measured in [0, 3, 6, 16, 24] {
            assert_eq!(owner_draw_height(measured, 24), 24);
        }
        assert_eq!(owner_draw_height(40, 16), 32);
        assert_eq!(owner_draw_height(16, 48), 48);
    }

    #[test]
    fn centers_inset_icons_without_erasing_solid_icons_on_transparent_rows() {
        let mut pixels = vec![[0; 4]; 160 * 24];
        let blue = [0, 120, 215, 255];
        for row in pixels.as_chunks_mut::<160>().0 {
            row[3..27].fill(blue);
        }
        let icon = row_icon(pixels, 160, 24).unwrap();
        assert_eq!(icon.decode_rgba().unwrap(), [blue; 24 * 24].as_flattened());

        let mut pixels = vec![[0; 4]; 160 * 24];
        for row in pixels.as_chunks_mut::<160>().0 {
            row[3..].fill([240, 240, 240, 255]);
            row[16..32].fill(blue);
        }
        let icon = row_icon(pixels, 160, 24).unwrap();
        let mut expected = [[0; 4]; 24 * 24];
        for row in expected.as_chunks_mut::<24>().0 {
            row[4..20].fill(blue);
        }
        assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
    }

    #[test]
    fn reuses_only_clean_matching_owner_draw_surfaces() {
        let owner = MenuOwner::new(w!("AremMenuCanvasTestWindow"));
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let capture = |id, scratch: &mut MenuCaptureScratch| {
            let info = MENUITEMINFOW {
                wID: id,
                fType: MFT_OWNERDRAW,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            };
            capture_drawn_icon(menu.0, owner.hwnd, &info, scratch)
        };
        let mut scratch = MenuCaptureScratch::default();
        let first = capture(105, &mut scratch).unwrap();
        let dc = scratch.canvas.as_ref().unwrap().dc.handle;
        assert!(capture(107, &mut scratch).is_none(), "stale pixels");
        assert_eq!(scratch.canvas.as_ref().unwrap().dc.handle, dc);
        assert_eq!(capture(105, &mut scratch).unwrap(), first);
        assert!(capture(108, &mut scratch).is_none());
        assert!(scratch.canvas.is_none(), "kept a DC after RestoreDC failed");
        assert_eq!(capture(105, &mut scratch).unwrap(), first);
        assert_eq!(capture(102, &mut scratch).unwrap().width, 32);
        let canvas = scratch.canvas.as_ref().unwrap();
        assert_eq!((canvas.width, canvas.height), (280, 32));
    }

    #[test]
    fn skips_empty_gutters_and_preserves_both_edges_of_padded_shell_icons() {
        let owner = MenuOwner::new(w!("AremPaddedMenuTestWindow"));
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        for id in 104..=106 {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            };
            if id == 106 {
                info.fMask |= MIIM_BITMAP;
                info.hbmpItem = HBMMENU_CALLBACK;
            }
            unsafe {
                AppendMenuW(menu.0, MF_STRING, id, w!("Menu item")).unwrap();
                SetMenuItemInfoW(menu.0, id as u32, false, &info).unwrap();
            }
        }
        let items = unsafe { capture_hmenu(menu.0, owner.hwnd) };
        assert_eq!(items.len(), 3);
        assert!(
            items[0].icon_rgba.is_none(),
            "plain background hid the fallback icon"
        );
        let mut expected = [[0, 120, 215, 255]; 24 * 24];
        expected[12 * 24 + 23] = [255, 0, 0, 255];
        for item in &items[1..] {
            let icon = item.icon_rgba.as_ref().expect("padded shell icon");
            assert_eq!((icon.width, icon.height), (24, 24));
            assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
        }
    }

    #[test]
    fn captures_real_menu_bitmap_icons_with_a_tree_wide_budget() {
        let bitmap = menu_bitmap([50, 25, 10, 128]);
        let item_info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: *bitmap,
            ..Default::default()
        };

        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(submenu.0, MF_STRING, 1, w!("Nested item")).unwrap();
            SetMenuItemInfoW(submenu.0, 0, true, &item_info).unwrap();
            AppendMenuW(menu.0, MF_POPUP, submenu.0.0 as usize, w!("Submenu")).unwrap();
        }
        std::mem::forget(submenu);
        for position in 1..MAX_ITEMS - 1 {
            unsafe {
                AppendMenuW(menu.0, MF_STRING, position + 1, w!("Item")).unwrap();
                SetMenuItemInfoW(menu.0, position as u32, true, &item_info).unwrap();
            }
        }

        let items = unsafe { capture_hmenu(menu.0, HWND::default()) };
        assert_eq!(items.len() + items[0].children.len(), MAX_ITEMS);
        let icon = items[0].children[0]
            .icon_rgba
            .as_ref()
            .expect("submenu icon");
        assert_eq!((icon.width, icon.height), (16, 16));
        assert_eq!(
            icon.decode_rgba().unwrap(),
            [20, 50, 100, 128].repeat(16 * 16)
        );
        assert!(
            items[1..MAX_ICONS]
                .iter()
                .all(|item| item.icon_rgba.is_some())
        );
        assert!(
            items[MAX_ICONS..]
                .iter()
                .all(|item| item.icon_rgba.is_none())
        );
    }

    #[test]
    fn icon_capture_telemetry_tracks_text_only_mixed_and_budget_capped_menus() {
        // 1. Plain text-only menu: zero icon candidates and zero image bytes.
        let plain = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(plain.0, MF_STRING, 1, w!("Open")).unwrap();
            AppendMenuW(plain.0, MF_SEPARATOR, 0, None).unwrap();
            AppendMenuW(plain.0, MF_STRING, 2, w!("Properties")).unwrap();
        }
        let (plain_items, plain_stats, _) =
            unsafe { capture_timed(plain.0, HWND::default(), false) };
        assert_eq!(plain_items.len(), 3);
        assert_eq!(
            plain_stats.icon_stats,
            Some(IconCaptureStats {
                candidates: 0,
                converted: 0,
                failed: 0,
                budget_capped: 0,
                skipped_builtin: 0,
                would_skip_builtin: 0,
                image_bytes: 0,
            })
        );

        // 2. Mixed owner-draw menu (1 failed plain background + 2 converted 24x24 icons).
        let owner = MenuOwner::new(w!("AremIconTelemetryMixedWindow"));
        let mixed = Menu(unsafe { CreatePopupMenu() }.unwrap());
        for id in 104..=106 {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            };
            if id == 106 {
                info.fMask |= MIIM_BITMAP;
                info.hbmpItem = HBMMENU_CALLBACK;
            }
            unsafe {
                AppendMenuW(mixed.0, MF_STRING, id, w!("Menu item")).unwrap();
                SetMenuItemInfoW(mixed.0, id as u32, false, &info).unwrap();
            }
        }
        let (mixed_items, mixed_stats, _) = unsafe { capture_timed(mixed.0, owner.hwnd, false) };
        let mixed_icon_stats = mixed_stats.icon_stats.expect("icon telemetry present");
        assert_eq!(mixed_icon_stats.candidates, 3);
        assert_eq!(mixed_icon_stats.converted, 2);
        assert_eq!(mixed_icon_stats.failed, 1);
        assert_eq!(mixed_icon_stats.budget_capped, 0);
        assert_eq!(mixed_icon_stats.image_bytes, 2 * 24 * 24 * 4);
        assert_eq!(
            mixed_items.iter().filter(|i| i.icon_rgba.is_some()).count(),
            2
        );

        // 3. Icon-dense menu exceeding MAX_ICONS budget.
        let bitmap = menu_bitmap([50, 25, 10, 128]);
        let item_info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: *bitmap,
            ..Default::default()
        };
        let dense = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let total_rows = MAX_ICONS + 10;
        for pos in 0..total_rows {
            unsafe {
                AppendMenuW(dense.0, MF_STRING, pos + 1, w!("Dense")).unwrap();
                SetMenuItemInfoW(dense.0, pos as u32, true, &item_info).unwrap();
            }
        }
        let (dense_items, dense_stats, _) =
            unsafe { capture_timed(dense.0, HWND::default(), false) };
        let dense_icon_stats = dense_stats.icon_stats.expect("icon telemetry present");
        assert_eq!(dense_items.len(), total_rows);
        assert_eq!(dense_icon_stats.candidates, total_rows as u32);
        assert_eq!(dense_icon_stats.converted, MAX_ICONS as u32);
        assert_eq!(dense_icon_stats.failed, 0);
        assert_eq!(dense_icon_stats.budget_capped, 10);
        assert_eq!(dense_icon_stats.image_bytes, MAX_ICONS as u64 * 16 * 16 * 4);
        assert_eq!(
            dense_icon_stats.candidates,
            dense_icon_stats.converted
                + dense_icon_stats.failed
                + dense_icon_stats.budget_capped
                + dense_icon_stats.skipped_builtin
        );
    }

    #[test]
    fn builtin_icon_skip_observes_and_skips_only_unique_leaf_manifest_verbs() {
        let bitmap = menu_bitmap([10, 80, 200, 255]);
        let set_bmp = |menu: HMENU, id: u32| {
            let info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                hbmpItem: *bitmap,
                ..Default::default()
            };
            unsafe { SetMenuItemInfoW(menu, id, false, &info).unwrap() };
        };

        let build_sample_menu = || {
            let root = Menu(unsafe { CreatePopupMenu() }.unwrap());
            let sub = unsafe { CreatePopupMenu() }.unwrap();
            unsafe {
                // Nested child with verb "cut" inside submenu must NEVER be skipped.
                AppendMenuW(sub, MF_STRING, 601, w!("&Cut")).unwrap();
                set_bmp(sub, 601);

                // Unique top-level manifest verbs: Cut (501) & Copy (502, disabled).
                AppendMenuW(root.0, MF_STRING, 501, w!("剪切(&T)")).unwrap();
                set_bmp(root.0, 501);
                AppendMenuW(root.0, MF_STRING | MF_GRAYED, 502, w!("&Copy")).unwrap();
                set_bmp(root.0, 502);

                // Duplicate verb/title "Delete" (503, 504): ambiguity must prevent skipping BOTH.
                AppendMenuW(root.0, MF_STRING, 503, w!("&Delete")).unwrap();
                set_bmp(root.0, 503);
                AppendMenuW(root.0, MF_STRING, 504, w!("删除(&D)")).unwrap();
                set_bmp(root.0, 504);

                // Checked item "Paste" (505): keep=true in MenuEngine, must NOT be skipped.
                AppendMenuW(root.0, MF_STRING | MF_CHECKED, 505, w!("&Paste")).unwrap();
                set_bmp(root.0, 505);

                // Third-party items (Notepad++, Bandizip): must ALWAYS retain full icon.
                AppendMenuW(root.0, MF_STRING, 506, w!("Edit with Notepad++")).unwrap();
                set_bmp(root.0, 506);
                AppendMenuW(root.0, MF_STRING, 507, w!("Bandizip")).unwrap();
                set_bmp(root.0, 507);

                // Submenu whose title happens to match a manifest verb ("Properties"): never skip.
                AppendMenuW(root.0, MF_POPUP, sub.0 as usize, w!("&Properties")).unwrap();
                let sub_info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_BITMAP,
                    hbmpItem: *bitmap,
                    ..Default::default()
                };
                SetMenuItemInfoW(root.0, 7, true, &sub_info).unwrap();
            }
            root
        };

        let make_manifest = |mode| IconSkipManifest {
            generation: 5,
            mode,
            verbs: vec![
                "copy".into(),
                "cut".into(),
                "delete".into(),
                "paste".into(),
                "properties".into(),
            ],
        };

        let owner = MenuOwner::new(w!("AremIconSkipTestWindow"));

        // 1. Baseline (no manifest / legacy): all 9 bitmaps converted.
        let m_base = build_sample_menu();
        let (base_items, base_stats, _) =
            unsafe { capture_timed_with_policy(m_base.0, owner.hwnd, false, None) };
        let base_icons = base_stats.icon_stats.unwrap();
        assert_eq!(base_icons.candidates, 9);
        assert_eq!(base_icons.converted, 9);
        assert_eq!(base_icons.skipped_builtin, 0);
        assert_eq!(base_icons.would_skip_builtin, 0);

        // 2. ObserveOnly: counts 2 eligible rows (Cut, Copy), yet output is 100% identical to baseline.
        let m_obs = build_sample_menu();
        let obs_manifest = make_manifest(IconSkipMode::ObserveOnly);
        let (obs_items, obs_stats, _) =
            unsafe { capture_timed_with_policy(m_obs.0, owner.hwnd, false, Some(&obs_manifest)) };
        let obs_icons = obs_stats.icon_stats.unwrap();
        assert_eq!(obs_items, base_items);
        assert_eq!(obs_icons.candidates, 9);
        assert_eq!(obs_icons.converted, 9);
        assert_eq!(obs_icons.skipped_builtin, 0);
        assert_eq!(obs_icons.would_skip_builtin, 2);

        // 3. Enabled: skips ONLY Cut (101) and Copy (102); keeps commands, enabled states, duplicates,
        // checked, third-party icons, submenu icon, and nested Cut child icon intact.
        let m_skip = build_sample_menu();
        let skip_manifest = make_manifest(IconSkipMode::Enabled);
        let (skip_items, skip_stats, budget) =
            unsafe { capture_timed_with_policy(m_skip.0, owner.hwnd, false, Some(&skip_manifest)) };
        let skip_icons = skip_stats.icon_stats.unwrap();
        assert_eq!(skip_icons.candidates, 9);
        assert_eq!(skip_icons.converted, 7);
        assert_eq!(skip_icons.skipped_builtin, 2);
        assert_eq!(skip_icons.would_skip_builtin, 0);
        assert_eq!(
            skip_icons.candidates,
            skip_icons.converted
                + skip_icons.failed
                + skip_icons.budget_capped
                + skip_icons.skipped_builtin
        );
        // Command IDs, enabled states, titles, verbs, and valid_command remain 100% intact.
        assert_eq!(skip_items[0].command_id, 501);
        assert!(skip_items[0].enabled);
        assert_eq!(skip_items[0].icon_rgba, None);
        assert!(budget.valid_command(501));
        assert_eq!(skip_items[1].command_id, 502);
        assert!(!skip_items[1].enabled);
        assert_eq!(skip_items[1].icon_rgba, None);
        assert!(!budget.valid_command(502));
        // Duplicates (103, 104), checked (105), Notepad++ (106), Bandizip (107), submenu & nested child all kept!
        for (idx, item) in skip_items.iter().enumerate().take(8).skip(2) {
            assert!(
                item.icon_rgba.is_some(),
                "item {idx} ({}) must retain original icon",
                item.title
            );
        }
        assert!(skip_items[7].children[0].icon_rgba.is_some());
    }

    #[test]
    fn fast_deferred_root_uses_placeholder_and_eager_expand_after_init() {
        let owner = MenuOwner::new(w!("AremDeferredRootExpandTestWindow"));
        let bitmap = menu_bitmap([5, 30, 60, 255]);
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let data = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_DATA,
            dwItemData: (*bitmap).0 as usize,
            ..Default::default()
        };
        unsafe {
            AppendMenuW(submenu.0, MF_STRING, 124, w!("Nested")).unwrap();
            AppendMenuW(menu.0, MF_POPUP, submenu.0.0 as usize, w!("Tools")).unwrap();
            AppendMenuW(menu.0, MF_STRING, LAZY_ICON_ID as usize, w!("Lazy icon")).unwrap();
            SetMenuItemInfoW(menu.0, LAZY_ICON_ID, false, &data).unwrap();
        }
        std::mem::forget(submenu);

        let (placeholder, stats, mut session) =
            unsafe { capture_timed_with_file_options(menu.0, owner.hwnd, true, None, true, false) };
        assert_eq!(
            placeholder,
            vec![NativeMenuItem {
                deferred: true,
                title: "System menu".into(),
                ..Default::default()
            }]
        );
        assert!(stats.deferred_root);
        assert!(!stats.light_icons);
        assert_eq!(stats.initialization_us, Some(0));
        assert_eq!(stats.initialized_submenus, 0);
        assert_eq!(stats.icons_us, 0);

        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            ..Default::default()
        };
        unsafe { GetMenuItemInfoW(menu.0, LAZY_ICON_ID, false, &mut info) }.unwrap();
        assert!(
            info.hbmpItem.is_invalid(),
            "fast capture must not send WM_INITMENUPOPUP"
        );

        assert!(session.expand(1).is_empty());
        let items = session.expand(0);
        assert_eq!(items.len(), 2);
        assert!(!items[0].deferred);
        assert_eq!(items[0].title, "Tools");
        assert_eq!(items[0].children.len(), 1);
        assert_eq!(items[0].children[0].command_id, 124);
        assert!(!items[0].children[0].deferred);
        assert_eq!(items[1].command_id, LAZY_ICON_ID);
        let icon = items[1]
            .icon_rgba
            .as_ref()
            .expect("expand initialized the root and captured its icon");
        assert_eq!(
            icon.decode_rgba().unwrap(),
            [60, 30, 5, 255].repeat(16 * 16)
        );
        assert!(session.valid_command(124));
        assert!(session.valid_command(LAZY_ICON_ID));
        assert!(session.expand(0).is_empty());
    }

    #[test]
    fn deferred_root_expand_rejects_stale_owner_and_destroyed_menu() {
        let owner = MenuOwner::new(w!("AremDeferredRootStaleTestWindow"));
        let live = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe { AppendMenuW(live.0, MF_STRING, 1, w!("Open")).unwrap() };
        let (placeholder, stats, mut session) = unsafe {
            capture_timed_with_file_options(live.0, HWND::default(), false, None, true, false)
        };
        assert_eq!(placeholder.len(), 1);
        assert!(stats.deferred_root);
        assert!(session.expand(0).is_empty());
        assert!(session.expand(0).is_empty());

        let stale = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe { AppendMenuW(stale.0, MF_STRING, 1, w!("Open")).unwrap() };
        let handle = stale.0;
        let (_, _, mut session) = unsafe {
            capture_timed_with_file_options(handle, owner.hwnd, false, None, true, false)
        };
        let _ = unsafe { DestroyMenu(handle) };
        std::mem::forget(stale);
        assert!(session.expand(0).is_empty());
        assert!(session.expand(0).is_empty());
    }

    #[test]
    fn light_mode_skips_unchecked_owner_draw_and_keeps_bitmaps_and_checked() {
        let owner = MenuOwner::new(w!("AremLightModeInitialTestWindow"));
        let bitmap = menu_bitmap([5, 30, 60, 255]);
        let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let set_item = |position: u32, info: MENUITEMINFOW| {
            unsafe { SetMenuItemInfoW(menu.0, position, true, &info).unwrap() };
        };
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 101, w!("Unchecked callback")).unwrap();
            AppendMenuW(menu.0, MF_STRING, 102, w!("Unchecked owner draw")).unwrap();
            AppendMenuW(
                menu.0,
                MF_STRING | MF_CHECKED,
                102,
                w!("Checked owner draw"),
            )
            .unwrap();
            AppendMenuW(menu.0, MF_STRING, 201, w!("Owner draw bitmap")).unwrap();
        }
        set_item(
            0,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_STRING,
                hbmpItem: HBMMENU_CALLBACK,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        set_item(
            1,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                hbmpItem: HBITMAP::default(),
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        set_item(
            2,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                hbmpItem: HBITMAP::default(),
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        set_item(
            3,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                hbmpItem: *bitmap,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );

        let (baseline_items, _, _) = unsafe { capture_timed(menu.0, owner.hwnd, false) };
        assert!(baseline_items.iter().all(|item| item.icon_rgba.is_some()));

        let (items, stats, _) = unsafe {
            capture_timed_with_file_options(menu.0, owner.hwnd, false, None, false, true)
        };
        assert_eq!(items.len(), 4);
        assert!(stats.light_icons);
        assert!(!stats.deferred_root);
        assert!(items[0].icon_rgba.is_none());
        assert!(items[1].icon_rgba.is_none());
        assert!(items[2].checked);
        assert!(items[2].icon_rgba.is_some());
        let icon = items[3]
            .icon_rgba
            .as_ref()
            .expect("real HBITMAP icon must be preserved");
        assert_eq!((icon.width, icon.height), (16, 16));
        assert_eq!(
            icon.decode_rgba().unwrap(),
            [60, 30, 5, 255].repeat(16 * 16)
        );
        let icon_stats = stats.icon_stats.expect("icon telemetry");
        assert_eq!(icon_stats.candidates, 2);
        assert_eq!(icon_stats.converted, 2);
        assert_eq!(icon_stats.failed, 0);
        assert_eq!(icon_stats.budget_capped, 0);
        assert_eq!(icon_stats.skipped_builtin, 0);
    }

    #[test]
    fn light_mode_applies_to_deferred_root_and_lazy_submenu_expansion() {
        let owner = MenuOwner::new(w!("AremLightModeDeferredTestWindow"));
        let set_item = |menu: HMENU, position: u32, info: MENUITEMINFOW| {
            unsafe { SetMenuItemInfoW(menu, position, true, &info).unwrap() };
        };

        let root = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let submenu_handle = submenu.0;
        unsafe {
            AppendMenuW(submenu_handle, MF_STRING, 101, w!("Unchecked callback")).unwrap();
            AppendMenuW(
                submenu_handle,
                MF_STRING | MF_CHECKED,
                102,
                w!("Checked owner draw"),
            )
            .unwrap();
            AppendMenuW(root.0, MF_POPUP, submenu_handle.0 as usize, w!("Lazy")).unwrap();
        }
        set_item(
            submenu_handle,
            0,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_STRING,
                hbmpItem: HBMMENU_CALLBACK,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        set_item(
            submenu_handle,
            1,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                hbmpItem: HBITMAP::default(),
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        std::mem::forget(submenu);

        let (initial, stats, mut session) =
            unsafe { capture_timed_with_file_options(root.0, owner.hwnd, true, None, false, true) };
        assert!(stats.light_icons);
        assert!(!stats.deferred_root);
        assert_eq!(initial.len(), 1);
        assert!(initial[0].deferred && initial[0].children.is_empty());
        let children = session.expand(0);
        assert_eq!(children.len(), 2);
        assert!(children[0].icon_rgba.is_none());
        assert!(children[1].checked);
        assert!(children[1].icon_rgba.is_some());
        assert!(session.valid_command(102));

        let fast = Menu(unsafe { CreatePopupMenu() }.unwrap());
        unsafe {
            AppendMenuW(fast.0, MF_STRING, 101, w!("Unchecked callback")).unwrap();
            AppendMenuW(
                fast.0,
                MF_STRING | MF_CHECKED,
                102,
                w!("Checked owner draw"),
            )
            .unwrap();
        }
        set_item(
            fast.0,
            0,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_STRING,
                hbmpItem: HBMMENU_CALLBACK,
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        set_item(
            fast.0,
            1,
            MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW,
                hbmpItem: HBITMAP::default(),
                dwItemData: DRAW_ITEM_DATA,
                ..Default::default()
            },
        );
        let (placeholder, stats, mut session) =
            unsafe { capture_timed_with_file_options(fast.0, owner.hwnd, false, None, true, true) };
        assert_eq!(placeholder.len(), 1);
        assert!(placeholder[0].deferred);
        assert!(stats.deferred_root && stats.light_icons);
        let items = session.expand(0);
        assert_eq!(items.len(), 2);
        assert!(items[0].icon_rgba.is_none());
        assert!(items[1].checked);
        assert!(items[1].icon_rgba.is_some());
    }
}
