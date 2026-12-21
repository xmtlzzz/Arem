use std::collections::HashMap;
use std::mem::size_of;
use std::ptr::NonNull;

use arem_core::context::{infer_verb, native_display_title, native_title_key};
use arem_core::{IconSkipManifest, IconSkipMode, MenuIconData};
use arem_win::icon::MenuBitmapReader;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, GdiFlush, HBITMAP, HDC, HGDIOBJ, RestoreDC, SaveDC, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuItemCount, GetMenuItemInfoW, GetSystemMetrics, HBMMENU_CALLBACK, HBMMENU_POPUP_MINIMIZE,
    HMENU, MENUITEMINFOW, MFS_CHECKED, MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_FTYPE, MIIM_STRING,
    SM_CXSMICON, SM_CYSMICON, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW,
    WM_DRAWITEM, WM_MEASUREITEM,
};
use windows_core::Owned;

use super::{CaptureBudget, is_owner_thread, read_title};

pub(super) const ODT_MENU: u32 = 1;
pub(super) const ODA_DRAWENTIRE: u32 = 1;

// DRAWITEMSTRUCT and MEASUREITEMSTRUCT are gated behind Win32_UI_Controls in windows-rs.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct DrawItemStruct {
    pub(super) control_type: u32,
    pub(super) control_id: u32,
    pub(super) item_id: u32,
    pub(super) item_action: u32,
    pub(super) item_state: u32,
    pub(super) menu: HWND,
    pub(super) dc: HDC,
    pub(super) rect: RECT,
    pub(super) item_data: usize,
}

#[repr(C)]
pub(super) struct MeasureItemStruct {
    pub(super) control_type: u32,
    pub(super) control_id: u32,
    pub(super) item_id: u32,
    pub(super) item_width: u32,
    pub(super) item_height: u32,
    pub(super) item_data: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SkipDecision {
    Capture,
    Observe,
    Skip,
}

#[derive(Default)]
pub(super) struct RootUniqueness {
    verbs: HashMap<String, usize>,
    titles: HashMap<String, usize>,
}

impl RootUniqueness {
    pub(super) fn scan(menu: HMENU, limit: usize) -> Self {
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

#[allow(clippy::too_many_arguments)]
pub(super) fn decide_icon_skip(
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

pub(super) fn capture_item_icon(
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

pub(super) struct MenuIconDc {
    pub(super) handle: HDC,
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
pub(super) struct MenuIconCanvas {
    pub(super) dc: MenuIconDc,
    _bitmap: Owned<HBITMAP>,
    bits: NonNull<[u8; 4]>,
    pub(super) width: i32,
    pub(super) height: i32,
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
pub(super) struct MenuCaptureScratch {
    bitmaps: MenuBitmapReader,
    pub(super) canvas: Option<MenuIconCanvas>,
}

pub(super) fn capture_drawn_icon(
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

pub(super) fn owner_draw_height(measured: u32, small_icon: i32) -> i32 {
    // Explorer sometimes reports only the padding (0, 3 or 6 px) while
    // drawing a full DPI-scaled small icon.
    (measured.clamp(18, 32) as i32).max(small_icon.clamp(0, 64))
}

pub(super) fn row_icon(
    mut pixels: Vec<[u8; 4]>,
    width: usize,
    height: usize,
) -> Option<MenuIconData> {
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

pub(super) fn copy_icon_columns(pixels: &[[u8; 4]], width: usize, columns: usize) -> Vec<[u8; 4]> {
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
