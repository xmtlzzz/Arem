//! Layout, multi-column packing, DPI boundary snapping, edge-scroll, and keyboard navigation
//! for `arem_core::MenuViewItem`.
//!
//! Mirrors `crates/arem-app/src/menu_layout.rs` so GPUI and Win32 share identical sizing,
//! column balancing, fractional-DPI rounding stability, and navigation semantics.

use std::ops::Range;

use arem_core::MenuViewItem;

use super::theme::{DEFAULT_ROW_GAP, MAX_ROW_GAP, MIN_ROW_GAP, NativeMenuPalette};

pub const PANEL_PADDING: f32 = 5.0;
pub const QUICK_ACTION_HEIGHT: f32 = 29.0;
pub const QUICK_ACTION_GAP: f32 = 2.0;
pub const QUICK_BAR_PADDING: f32 = 4.0;
pub const QUICK_BAR_MARGIN: f32 = 3.0;
pub const QUICK_ACTION_MAX_PER_ROW: usize = 6;

pub const SEARCH_BAR_HEIGHT: f32 = 28.0;
pub const SEARCH_BAR_MARGIN: f32 = 4.0;
pub const BREADCRUMB_HEIGHT: f32 = 22.0;
pub const BREADCRUMB_MARGIN: f32 = 3.0;

pub const SEPARATOR_HEIGHT: f32 = 9.0;
pub const COLUMN_GAP: f32 = 11.0;
pub const EDGE_SCROLL_ZONE: f32 = 14.0;
pub const EDGE_SCROLL_STEP: f32 = 8.0;

const MIN_ROW: f32 = 24.0;
const PREVIEW_LIMIT: f32 = 568.0;
const EMPTY_CONTENT_HEIGHT: f32 = 52.0;

/// Logical-pixel rectangle inside the popup panel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        !self.is_empty() && px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// Converts a logical dimension to physical device pixels at the given DPI (96 = 100%).
pub fn scale_px(logical: f32, dpi: u32) -> i32 {
    let scale = dpi.max(96) as f32 / 96.0;
    (logical * scale).round() as i32
}

/// Converts a logical-pixel length using an explicit scale factor.
pub fn dpi_scale(dpi: u32) -> f32 {
    dpi.max(96) as f32 / 96.0
}

pub fn item_enabled(item: &MenuViewItem) -> bool {
    match item {
        MenuViewItem::Action(action) => action.enabled,
        MenuViewItem::SubMenu(menu) => menu.enabled,
        MenuViewItem::Separator => false,
    }
}

pub fn item_height(item: &MenuViewItem, row: f32) -> f32 {
    if matches!(item, MenuViewItem::Separator) {
        SEPARATOR_HEIGHT
    } else {
        row
    }
}

/// Vertical advance of one row: its painted height plus the configured inter-row gap.
///
/// Every consumer (painting, hit-testing, scrolling, and multi-column balancing) uses this same
/// advance, so rows never overlap and the popup height always matches the sum of the advances.
pub fn item_advance(item: &MenuViewItem, row: f32, gap: f32) -> f32 {
    item_height(item, row) + gap.max(0.0)
}

/// Total logical height of `items`, including one row gap per item.
pub fn measure_items(items: &[MenuViewItem], row: f32, gap: f32) -> f32 {
    items.iter().map(|item| item_advance(item, row, gap)).sum()
}

pub fn text_width(text: &str, font_size: f32) -> f32 {
    text.chars()
        .map(|ch| if ch.is_ascii() { 0.55 } else { 1.0 })
        .sum::<f32>()
        * font_size
}

pub fn items_width(items: &[MenuViewItem], font_size: f32, icon_size: f32) -> f32 {
    items
        .iter()
        .map(|item| match item {
            MenuViewItem::Separator => 0.0,
            MenuViewItem::SubMenu(menu) => 60.0 + icon_size + text_width(&menu.title, font_size),
            MenuViewItem::Action(action) => 44.0 + icon_size + text_width(&action.title, font_size),
        })
        .fold(0.0, f32::max)
}

pub fn quick_bar_height(quick_count: usize) -> f32 {
    let rows = quick_count.div_ceil(QUICK_ACTION_MAX_PER_ROW);
    if rows == 0 {
        return 0.0;
    }
    rows as f32 * QUICK_ACTION_HEIGHT
        + (rows - 1) as f32 * QUICK_ACTION_GAP
        + QUICK_BAR_PADDING
        + QUICK_BAR_MARGIN
        + 1.0
}

pub fn quick_bar_min_width(quick_count: usize) -> f32 {
    if quick_count == 0 {
        return 0.0;
    }
    quick_count.min(QUICK_ACTION_MAX_PER_ROW) as f32 * 32.0 + 12.0
}

/// Search box height, growing with font size so large text never clips vertically.
pub fn search_bar_height(font_size: f32) -> f32 {
    let font_size = if font_size.is_finite() {
        font_size
    } else {
        14.0
    };
    SEARCH_BAR_HEIGHT.max((font_size + 14.0).ceil())
}

/// Submenu breadcrumb height, growing with font size so large text never clips vertically.
pub fn breadcrumb_height(font_size: f32) -> f32 {
    let font_size = if font_size.is_finite() {
        font_size
    } else {
        14.0
    };
    BREADCRUMB_HEIGHT.max((font_size + 8.0).ceil())
}

pub fn search_bar_total_height(visible: bool) -> f32 {
    search_bar_total_height_for_font(visible, 14.0)
}

pub fn search_bar_total_height_for_font(visible: bool, font_size: f32) -> f32 {
    if visible {
        search_bar_height(font_size) + SEARCH_BAR_MARGIN
    } else {
        0.0
    }
}

pub fn breadcrumb_total_height(visible: bool) -> f32 {
    breadcrumb_total_height_for_font(visible, 14.0)
}

pub fn breadcrumb_total_height_for_font(visible: bool, font_size: f32) -> f32 {
    if visible {
        breadcrumb_height(font_size) + BREADCRUMB_MARGIN + 1.0
    } else {
        0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Step(bool),
    Edge(bool),
    Page(bool),
    Column(bool),
}

/// Layout configuration passed to [`NativeMenuLayout::compute`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutSpec {
    pub quick_count: usize,
    pub show_search_bar: bool,
    pub show_breadcrumb: bool,
    pub search_enabled: bool,
    pub allow_multi_column: bool,
    /// Optional monitor work area in logical pixels `(max_width, max_height)`.
    pub work_logical: Option<(f32, f32)>,
}

/// Full computed popup layout in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeMenuLayout {
    pub size: (f32, f32),
    pub column_width: f32,
    pub row: f32,
    /// Vertical gap between adjacent rows in logical pixels, sourced from the palette.
    pub row_gap: f32,
    pub columns: Vec<Range<usize>>,
    pub quick_bar_rect: RectF,
    pub search_bar_rect: RectF,
    pub breadcrumb_rect: RectF,
    pub content_rect: RectF,
    pub content_height: f32,
    pub scroll_limit: f32,
}

impl NativeMenuLayout {
    /// Core 3-stage layout fitting algorithm mirrored from `crates/arem-app/src/menu_layout.rs`.
    #[allow(clippy::too_many_arguments)]
    pub fn fit_core(
        items: &[MenuViewItem],
        width: f32,
        chrome: f32,
        minimum: f32,
        row: f32,
        row_gap: f32,
        font: f32,
        work: Option<(f32, f32)>,
        allow_columns: bool,
    ) -> ((f32, f32), f32, Vec<Range<usize>>) {
        let row_gap = row_gap.max(0.0);
        let height = if items.is_empty() {
            EMPTY_CONTENT_HEIGHT
        } else {
            measure_items(items, row, row_gap)
        };
        let natural = (height + chrome).max(minimum);
        let mut size = (width, natural);
        let mut final_row = row;
        let mut columns = Vec::new();

        let Some((max_width, max_height)) = work else {
            size.1 = natural.min(PREVIEW_LIMIT);
            return (size, final_row, columns);
        };

        // Leave 2 logical pixels of slack for fractional DPI rounding and border chrome.
        let available = max_height.floor() - chrome - 2.0;
        size.1 = (natural.ceil() + 2.0).min(max_height);
        if height <= available || items.is_empty() {
            return (size, final_row, columns);
        }

        let rows = items
            .iter()
            .filter(|e| !matches!(e, MenuViewItem::Separator))
            .count();
        // Separators keep their own height; every item (separator included) also carries one gap.
        let fixed = (items.len() - rows) as f32 * SEPARATOR_HEIGHT + items.len() as f32 * row_gap;
        let compact = ((available - fixed) / rows.max(1) as f32).floor();
        let smallest = MIN_ROW.max(font + 8.0).min(row);
        if rows > 0 && compact >= smallest {
            final_row = compact.min(row);
            size.1 = (fixed + rows as f32 * final_row + chrome + 2.0)
                .ceil()
                .max(minimum)
                .min(max_height);
            return (size, final_row, columns);
        }

        if !allow_columns {
            return (size, final_row, columns);
        }

        let limit = ((max_width + COLUMN_GAP) / (width + COLUMN_GAP)).floor() as usize;
        if limit < 2 || rows < 2 || available < smallest {
            return (size, final_row, columns);
        }
        let Some(compact_cols) = pack_columns(items, smallest, row_gap, available, limit) else {
            return (size, final_row, columns);
        };
        if compact_cols.len() < 2 {
            return (size, final_row, columns);
        }
        let (chosen_row, mut chosen_cols) =
            match pack_columns(items, row, row_gap, available, compact_cols.len()) {
                Some(natural_cols) => (row, natural_cols),
                None => (smallest, compact_cols),
            };
        balance_columns(items, chosen_row, row_gap, available, &mut chosen_cols);
        let tallest = chosen_cols
            .iter()
            .map(|range| measure_items(&items[range.clone()], chosen_row, row_gap))
            .fold(0.0, f32::max);
        let count = chosen_cols.len() as f32;
        size = (
            (count * width + (count - 1.0) * COLUMN_GAP).min(max_width),
            (tallest + chrome + 2.0).ceil().max(minimum).min(max_height),
        );
        final_row = chosen_row;
        columns = chosen_cols;
        (size, final_row, columns)
    }

    /// Computes complete layout metrics for the active popup state and palette.
    pub fn compute(items: &[MenuViewItem], palette: &NativeMenuPalette, spec: LayoutSpec) -> Self {
        let row_gap = if palette.row_gap.is_finite() {
            palette.row_gap.clamp(MIN_ROW_GAP, MAX_ROW_GAP)
        } else {
            DEFAULT_ROW_GAP
        };
        let quick_h = quick_bar_height(spec.quick_count);
        let search_h = search_bar_total_height_for_font(spec.show_search_bar, palette.font_size);
        let bread_h = breadcrumb_total_height_for_font(spec.show_breadcrumb, palette.font_size);
        let chrome = PANEL_PADDING * 2.0 + quick_h + search_h + bread_h;

        let preferred_width = items_width(items, palette.font_size, palette.icon_size)
            .max(quick_bar_min_width(spec.quick_count))
            .clamp(palette.min_width, palette.max_width);
        let preferred_width = match spec.work_logical {
            Some((max_w, _)) => preferred_width.min(max_w.max(120.0)),
            None => preferred_width,
        };

        let minimum = if spec.search_enabled { 108.0 } else { 0.0 };
        let (size, row, columns) = Self::fit_core(
            items,
            preferred_width,
            chrome,
            minimum,
            palette.item_height,
            row_gap,
            palette.font_size,
            spec.work_logical,
            spec.allow_multi_column,
        );

        let inner_width = (size.0 - PANEL_PADDING * 2.0).max(1.0);
        let mut cursor_y = PANEL_PADDING;

        let quick_bar_rect = if quick_h > 0.0 {
            let rect = RectF::new(PANEL_PADDING, cursor_y, inner_width, quick_h);
            cursor_y += quick_h;
            rect
        } else {
            RectF::ZERO
        };

        let search_bar_rect = if spec.show_search_bar {
            let rect = RectF::new(
                PANEL_PADDING,
                cursor_y,
                inner_width,
                search_bar_height(palette.font_size),
            );
            cursor_y += search_h;
            rect
        } else {
            RectF::ZERO
        };

        let breadcrumb_rect = if spec.show_breadcrumb {
            let rect = RectF::new(
                PANEL_PADDING,
                cursor_y,
                inner_width,
                breadcrumb_height(palette.font_size),
            );
            cursor_y += bread_h;
            rect
        } else {
            RectF::ZERO
        };

        let content_h_avail = (size.1 - cursor_y - PANEL_PADDING).max(0.0);
        let content_rect = RectF::new(PANEL_PADDING, cursor_y, inner_width, content_h_avail);

        let column_width = if columns.is_empty() {
            inner_width
        } else {
            let n = columns.len() as f32;
            ((inner_width - (n - 1.0) * COLUMN_GAP) / n).max(1.0)
        };

        let content_height = if items.is_empty() {
            EMPTY_CONTENT_HEIGHT
        } else if columns.is_empty() {
            measure_items(items, row, row_gap)
        } else {
            columns
                .iter()
                .map(|r| measure_items(&items[r.clone()], row, row_gap))
                .fold(0.0, f32::max)
        };

        let scroll_limit = if columns.is_empty() {
            (content_height - content_rect.height).max(0.0)
        } else {
            0.0
        };

        Self {
            size,
            column_width,
            row,
            row_gap,
            columns,
            quick_bar_rect,
            search_bar_rect,
            breadcrumb_rect,
            content_rect,
            content_height,
            scroll_limit,
        }
    }

    pub fn is_scrollable(&self) -> bool {
        self.columns.is_empty() && self.scroll_limit > 1.0
    }

    pub fn column_index(&self, index: usize) -> Option<usize> {
        self.columns.iter().position(|range| range.contains(&index))
    }

    /// Vertical advance of `item` at this layout's row height and gap.
    pub fn row_advance(&self, item: &MenuViewItem) -> f32 {
        item_advance(item, self.row, self.row_gap)
    }

    /// Logical rectangle of column `col_idx` (or the single content rect when not multi-column).
    pub fn column_rect(&self, col_idx: usize) -> RectF {
        if self.columns.is_empty() {
            return self.content_rect;
        }
        let x = self.content_rect.x + col_idx as f32 * (self.column_width + COLUMN_GAP);
        RectF::new(
            x,
            self.content_rect.y,
            self.column_width,
            self.content_rect.height,
        )
    }

    /// Allocation-free `(column_index, item_range)` pairs for single- and multi-column layouts.
    ///
    /// Empty `columns` represents one column spanning every item.
    pub(super) fn column_ranges<'a>(
        &'a self,
        items: &'a [MenuViewItem],
    ) -> impl Iterator<Item = (usize, Range<usize>)> + use<'a> {
        let single = self.columns.is_empty().then_some((0, 0..items.len()));
        single
            .into_iter()
            .chain(self.columns.iter().cloned().enumerate())
    }

    /// Logical Y coordinate of item `index` relative to the top of its column.
    pub fn item_y(&self, items: &[MenuViewItem], index: usize) -> f32 {
        let start = self
            .columns
            .iter()
            .find(|range| range.contains(&index))
            .map_or(0, |r| r.start);
        measure_items(&items[start..index], self.row, self.row_gap)
    }

    /// Cumulative device-pixel snapped heights in logical units, eliminating fractional-DPI drift.
    pub fn row_heights<'a>(
        &self,
        items: &'a [MenuViewItem],
        scale: f32,
    ) -> impl Iterator<Item = f32> + use<'a> {
        let row = self.row;
        let row_gap = self.row_gap;
        items.iter().scan(0.0_f32, move |y, item| {
            let top = (*y * scale).round();
            *y += item_advance(item, row, row_gap);
            Some(((*y * scale).round() - top) / scale)
        })
    }

    /// Allocation-free cumulative device-pixel `[top, bottom)` row bounds.
    pub(super) fn row_device_bounds_iter<'a>(
        &self,
        items: &'a [MenuViewItem],
        range: Range<usize>,
        origin_y_logical: f32,
        scroll_offset: f32,
        dpi: u32,
    ) -> impl Iterator<Item = (usize, i32, i32)> + use<'a> {
        let scale = dpi_scale(dpi);
        let base_logical = origin_y_logical - scroll_offset;
        let row = self.row;
        let row_gap = self.row_gap;
        let mut y = 0.0_f32;
        range.map(move |index| {
            let top = ((base_logical + y) * scale).round() as i32;
            y += item_advance(&items[index], row, row_gap);
            let bottom = ((base_logical + y) * scale).round() as i32;
            (index, top, bottom)
        })
    }

    /// Allocation-free clipped row bounds for one column range within device-pixel `clip`
    /// `(top, bottom)`. Rows above the clip are skipped and iteration stops at its bottom.
    pub(super) fn clipped_row_device_bounds_iter<'a>(
        &self,
        items: &'a [MenuViewItem],
        range: Range<usize>,
        scroll_offset: f32,
        dpi: u32,
        clip: (i32, i32),
    ) -> impl Iterator<Item = (usize, i32, i32)> + use<'a> {
        self.row_device_bounds_iter(items, range, self.content_rect.y, scroll_offset, dpi)
            .take_while(move |&(_, top, _)| top < clip.1)
            .filter(move |&(_, _, bottom)| bottom > clip.0)
    }

    /// Cumulative device-pixel `[top, bottom)` boundaries for a contiguous slice of items.
    pub fn row_device_bounds(
        &self,
        items: &[MenuViewItem],
        range: Range<usize>,
        origin_y_logical: f32,
        scroll_offset: f32,
        dpi: u32,
    ) -> Vec<(usize, i32, i32)> {
        self.row_device_bounds_iter(items, range, origin_y_logical, scroll_offset, dpi)
            .collect()
    }

    /// Logical rectangle of quick-action button `index` out of `total` buttons.
    pub fn quick_button_rect(&self, index: usize, total: usize) -> Option<RectF> {
        if total == 0 || index >= total || self.quick_bar_rect.is_empty() {
            return None;
        }
        let row = index / QUICK_ACTION_MAX_PER_ROW;
        let col = index % QUICK_ACTION_MAX_PER_ROW;
        let row_start = row * QUICK_ACTION_MAX_PER_ROW;
        let cols_in_row = (total - row_start).min(QUICK_ACTION_MAX_PER_ROW);
        let total_gaps = (cols_in_row.saturating_sub(1)) as f32 * QUICK_ACTION_GAP;
        let btn_w = ((self.quick_bar_rect.width - total_gaps) / cols_in_row as f32).max(16.0);
        let x = self.quick_bar_rect.x + col as f32 * (btn_w + QUICK_ACTION_GAP);
        let y = self.quick_bar_rect.y + row as f32 * (QUICK_ACTION_HEIGHT + QUICK_ACTION_GAP);
        Some(RectF::new(x, y, btn_w, QUICK_ACTION_HEIGHT))
    }

    /// Keyboard navigation skipping separators and disabled items.
    pub fn navigate(
        &self,
        items: &[MenuViewItem],
        current: Option<usize>,
        key: Navigation,
        viewport: f32,
    ) -> Option<usize> {
        let current = current.filter(|&i| items.get(i).is_some_and(item_enabled));
        let first = || items.iter().position(item_enabled);
        let last = || items.iter().rposition(item_enabled);
        match key {
            Navigation::Edge(false) => first(),
            Navigation::Edge(true) => last(),
            Navigation::Step(true) => (current.map_or(0, |i| i + 1)..items.len())
                .find(|&i| item_enabled(&items[i]))
                .or_else(first),
            Navigation::Step(false) => (0..current.unwrap_or(items.len()))
                .rfind(|&i| item_enabled(&items[i]))
                .or_else(last),
            Navigation::Column(right) => {
                let from = current?;
                let mut column = self.column_index(from)?;
                let target = loop {
                    column = if right {
                        column + 1
                    } else {
                        column.checked_sub(1)?
                    };
                    let range = self.columns.get(column)?;
                    if items[range.clone()].iter().any(item_enabled) {
                        break range.clone();
                    }
                };
                let y = self.item_y(items, from);
                let mut top = 0.0;
                target
                    .filter_map(|i| {
                        let distance = (y - top).abs();
                        top += self.row_advance(&items[i]);
                        item_enabled(&items[i]).then_some((distance, i))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, i)| i)
            }
            Navigation::Page(down) => {
                if !self.columns.is_empty() {
                    return if down { last() } else { first() };
                }
                let Some(from) = current else {
                    return if down { first() } else { last() };
                };
                let mut distance = 0.0;
                let mut target = None;
                let remaining = if down { items.len() - from - 1 } else { from };
                for delta in 1..=remaining {
                    let i = if down { from + delta } else { from - delta };
                    distance += self.row_advance(&items[i]);
                    if target.is_some() && distance + self.row + self.row_gap > viewport {
                        break;
                    }
                    if item_enabled(&items[i]) {
                        target = Some(i);
                    }
                }
                Some(target.unwrap_or(from))
            }
        }
    }
}

/// Hover edge-scrolling step (positive offset = scrolled down from top).
/// Stops cleanly outside the content viewport and at both scroll bounds (`0.0` and `limit`).
pub fn edge_step(y: f32, height: f32, offset: f32, limit: f32) -> Option<f32> {
    if y < 0.0 || y > height || height < 40.0 || limit <= 1.0 {
        return None;
    }
    let step = if y <= EDGE_SCROLL_ZONE {
        -EDGE_SCROLL_STEP
    } else if height - y <= EDGE_SCROLL_ZONE {
        EDGE_SCROLL_STEP
    } else {
        return None;
    };
    let next = (offset + step).clamp(0.0, limit);
    (next != offset).then_some(next)
}

fn pack_columns(
    items: &[MenuViewItem],
    row: f32,
    row_gap: f32,
    available: f32,
    limit: usize,
) -> Option<Vec<Range<usize>>> {
    let mut columns = Vec::new();
    let mut end = items.len();
    while end > 0 {
        if matches!(items[end - 1], MenuViewItem::Separator) {
            end -= 1;
            continue;
        }
        if columns.len() == limit || row > available {
            return None;
        }
        let mut start = end;
        let mut used = 0.0;
        while start > 0 {
            let next = used + item_advance(&items[start - 1], row, row_gap);
            if next > available {
                break;
            }
            used = next;
            start -= 1;
        }
        while matches!(items[start], MenuViewItem::Separator) {
            start += 1;
        }
        columns.push(start..end);
        end = start;
    }
    columns.reverse();
    Some(columns)
}

fn balance_columns(
    items: &[MenuViewItem],
    row: f32,
    row_gap: f32,
    available: f32,
    columns: &mut [Range<usize>],
) {
    let row_gap = row_gap.max(0.0);
    let advance = row + row_gap;
    let mut remaining = measure_items(items, row, row_gap);
    for i in 1..columns.len() {
        let target = remaining / (columns.len() + 1 - i) as f32;
        let start = columns[i - 1].start;
        let mut used = measure_items(&items[start..columns[i - 1].end], row, row_gap);
        let mut end = columns[i - 1].end;
        let mut best = f32::INFINITY;
        let range = columns[i].clone();
        for (at, item) in items[range.clone()].iter().enumerate() {
            let split = range.start + at;
            if matches!(item, MenuViewItem::Separator) {
                continue;
            }
            // Prefer a separator group boundary within two rows of the ideal split.
            let cost = (used - target).abs() + if split == end { advance * 2.0 } else { 0.0 };
            if cost < best {
                best = cost;
                columns[i - 1].end = end;
                columns[i].start = split;
            }
            used += advance + (split - end) as f32 * (SEPARATOR_HEIGHT + row_gap);
            if used > available {
                break;
            }
            end = split + 1;
        }
        remaining -= measure_items(&items[start..columns[i].start], row, row_gap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{MenuActionRow, MenuCommandRef, MenuIconRef, ThemeConfig, ThemePreset};

    fn items(count: usize) -> Vec<MenuViewItem> {
        (0..count)
            .map(|_| {
                MenuViewItem::Action(MenuActionRow {
                    id: String::new(),
                    title: "菜单项".into(),
                    icon: MenuIconRef::default(),
                    enabled: true,
                    checked: false,
                    binding_index: None,
                    command: MenuCommandRef::Custom {
                        rule_id: String::new(),
                    },
                })
            })
            .collect()
    }

    fn layout(items: &[MenuViewItem], work: Option<(f32, f32)>, columns: bool) -> NativeMenuLayout {
        let palette =
            NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
        let spec = LayoutSpec {
            quick_count: 0,
            show_search_bar: false,
            show_breadcrumb: false,
            search_enabled: false,
            allow_multi_column: columns,
            work_logical: work,
        };
        NativeMenuLayout::compute(items, &palette, spec)
    }

    #[test]
    fn row_bounds_preserve_cumulative_dpi_and_collect_compatibility() {
        let items = items(9);
        let layout = layout(&items, None, false);
        let (origin, scroll) = (layout.content_rect.y, 14.25);
        for dpi in [96u32, 120, 144, 175, 192, 240] {
            let scale = dpi_scale(dpi);
            let (mut y, mut expected) = (0.0_f32, Vec::new());
            for (index, item) in items.iter().enumerate() {
                let top = (((origin - scroll) + y) * scale).round() as i32;
                y += layout.row_advance(item);
                expected.push((index, top, (((origin - scroll) + y) * scale).round() as i32));
            }
            let range = 0..items.len();
            assert_eq!(
                layout.row_device_bounds(&items, range.clone(), origin, scroll, dpi),
                expected
            );
            let clipped: Vec<_> = layout
                .clipped_row_device_bounds_iter(&items, range, scroll, dpi, (i32::MIN, i32::MAX))
                .collect();
            assert_eq!(clipped, expected, "dpi={dpi}");
        }
    }

    #[test]
    fn clipped_row_bounds_skip_above_and_stop_per_column() {
        let items = items(24);
        let single = layout(&items, Some((600.0, 180.0)), false);
        assert!(single.is_scrollable());
        assert_eq!(
            single.column_ranges(&items).collect::<Vec<_>>(),
            vec![(0, 0..items.len())]
        );
        let (dpi, scroll) = (144u32, 100.0);
        let scale = dpi_scale(dpi);
        let clip_top = (single.content_rect.y * scale).round() as i32;
        let clip_bottom = (single.content_rect.bottom() * scale).round() as i32;
        let full: Vec<_> = single
            .row_device_bounds_iter(&items, 0..items.len(), single.content_rect.y, scroll, dpi)
            .collect();
        let first = full.iter().position(|b| b.2 > clip_top).unwrap();
        let end = full.iter().position(|b| b.1 >= clip_bottom).unwrap();
        let clipped: Vec<_> = single
            .clipped_row_device_bounds_iter(
                &items,
                0..items.len(),
                scroll,
                dpi,
                (clip_top, clip_bottom),
            )
            .collect();
        assert_eq!(clipped.as_slice(), &full[first..end]);
        assert!(first > 0 && end < full.len());
        let boundary: Vec<_> = single
            .clipped_row_device_bounds_iter(
                &items,
                0..items.len(),
                scroll,
                dpi,
                (full[3].2, full[5].1),
            )
            .collect();
        assert_eq!(boundary.as_slice(), &full[4..5]);

        let multi = layout(&items, Some((2000.0, 160.0)), true);
        let first_rows: Vec<_> = multi
            .columns
            .iter()
            .map(|range| {
                multi.row_device_bounds(&items, range.clone(), multi.content_rect.y, 0.0, dpi)[0]
            })
            .collect();
        assert!(first_rows.len() >= 2);
        let clip = (
            (multi.content_rect.y * scale).round() as i32,
            first_rows[0].2,
        );
        let mut visible = Vec::new();
        for (col_idx, range) in multi.column_ranges(&items) {
            for bound in multi.clipped_row_device_bounds_iter(&items, range, 0.0, dpi, clip) {
                visible.push((col_idx, bound));
            }
        }
        let expected: Vec<_> = first_rows
            .iter()
            .enumerate()
            .map(|(i, &b)| (i, b))
            .collect();
        assert_eq!(visible, expected);
    }
}
