//! Layout is in logical pixels. Only the final HWND is placed in device pixels.
use arem_core::ResolvedEntry;
use std::ops::Range;

pub const SEPARATOR: f32 = 9.;
pub const COLUMN_GAP: f32 = 11.;
const MIN_ROW: f32 = 24.;
const PREVIEW_LIMIT: f32 = 568.;

pub struct MenuLayout {
    pub size: (f32, f32),
    pub row: f32,
    pub columns: Vec<Range<usize>>,
}

fn height(entry: &ResolvedEntry, row: f32) -> f32 {
    if matches!(entry, ResolvedEntry::Separator) {
        SEPARATOR
    } else {
        row
    }
}

fn measure(entries: &[ResolvedEntry], row: f32) -> f32 {
    entries.iter().map(|item| height(item, row)).sum()
}

pub fn entry_enabled(entry: &ResolvedEntry) -> bool {
    match entry {
        ResolvedEntry::Action(action) => action.enabled,
        ResolvedEntry::SubMenu(menu) => menu.enabled,
        ResolvedEntry::Separator => false,
    }
}

#[derive(Clone, Copy)]
pub enum Navigation {
    Step(bool),
    Edge(bool),
    Page(bool),
    Column(bool),
}

impl MenuLayout {
    pub fn fit(
        entries: &[ResolvedEntry],
        width: f32,
        chrome: f32,
        minimum: f32,
        row: f32,
        font: f32,
        work: Option<(f32, f32)>,
    ) -> Self {
        let height = if entries.is_empty() {
            52.
        } else {
            measure(entries, row)
        };
        let natural = (height + chrome).max(minimum);
        let mut layout = Self {
            size: (width, natural),
            row,
            columns: Vec::new(),
        };
        let Some((max_width, max_height)) = work else {
            layout.size.1 = natural.min(PREVIEW_LIMIT);
            return layout;
        };
        // A little slack for fractional scaling and the native border.
        let available = max_height.floor() - chrome - 2.;
        layout.size.1 = (natural.ceil() + 2.).min(max_height);
        if height <= available || entries.is_empty() {
            return layout;
        }
        let rows = entries
            .iter()
            .filter(|e| !matches!(e, ResolvedEntry::Separator))
            .count();
        let fixed = (entries.len() - rows) as f32 * SEPARATOR;
        let compact = ((available - fixed) / rows.max(1) as f32).floor();
        let smallest = MIN_ROW.max(font + 8.).min(row);
        if rows > 0 && compact >= smallest {
            layout.row = compact.min(row);
            layout.size.1 = (fixed + rows as f32 * layout.row + chrome + 2.)
                .ceil()
                .max(minimum)
                .min(max_height);
            return layout;
        }
        // Keep the narrowest popup that can show every command. If even
        // compact rows don't fit, leave the original scrolling list intact.
        let limit = ((max_width + COLUMN_GAP) / (width + COLUMN_GAP)).floor() as usize;
        if limit < 2 || rows < 2 || available < smallest {
            return layout;
        }
        let Some(compact) = pack_columns(entries, smallest, available, limit) else {
            return layout;
        };
        if compact.len() < 2 {
            return layout;
        }
        let (row, mut columns) = match pack_columns(entries, row, available, compact.len()) {
            Some(natural) => (row, natural),
            None => (smallest, compact),
        };
        balance_columns(entries, row, available, &mut columns);
        let tallest = columns
            .iter()
            .map(|range| measure(&entries[range.clone()], row))
            .fold(0., f32::max);
        let count = columns.len() as f32;
        layout.size = (
            count * width + (count - 1.) * COLUMN_GAP,
            (tallest + chrome + 2.).ceil().max(minimum).min(max_height),
        );
        layout.row = row;
        layout.columns = columns;
        layout
    }

    pub fn column_index(&self, index: usize) -> Option<usize> {
        self.columns.iter().position(|range| range.contains(&index))
    }

    pub fn item_y(&self, entries: &[ResolvedEntry], index: usize) -> f32 {
        let start = self
            .columns
            .iter()
            .find(|range| range.contains(&index))
            .map_or(0, |r| r.start);
        measure(&entries[start..index], self.row)
    }

    // GPUI snaps each explicit height to device pixels. Snap the running
    // boundaries instead, so rounding errors cannot add up down a column.
    pub fn row_heights<'a>(
        &self,
        entries: &'a [ResolvedEntry],
        scale: f32,
    ) -> impl Iterator<Item = f32> + use<'a> {
        let row = self.row;
        entries.iter().scan(0_f32, move |y, entry| {
            let top = (*y * scale).round();
            *y += height(entry, row);
            Some(((*y * scale).round() - top) / scale)
        })
    }

    pub fn navigate(
        &self,
        entries: &[ResolvedEntry],
        current: Option<usize>,
        key: Navigation,
        viewport: f32,
    ) -> Option<usize> {
        let current = current.filter(|&i| entries.get(i).is_some_and(entry_enabled));
        let first = || entries.iter().position(entry_enabled);
        let last = || entries.iter().rposition(entry_enabled);
        match key {
            Navigation::Edge(false) => first(),
            Navigation::Edge(true) => last(),
            Navigation::Step(true) => (current.map_or(0, |i| i + 1)..entries.len())
                .find(|&i| entry_enabled(&entries[i]))
                .or_else(first),
            Navigation::Step(false) => (0..current.unwrap_or(entries.len()))
                .rfind(|&i| entry_enabled(&entries[i]))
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
                    if entries[range.clone()].iter().any(entry_enabled) {
                        break range.clone();
                    }
                };
                let y = self.item_y(entries, from);
                let mut top = 0.;
                target
                    .filter_map(|i| {
                        let distance = (y - top).abs();
                        top += height(&entries[i], self.row);
                        entry_enabled(&entries[i]).then_some((distance, i))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, i)| i)
            }
            Navigation::Page(down) => {
                // All columns fit on one page. No list scroll handle is mounted.
                if !self.columns.is_empty() {
                    return if down { last() } else { first() };
                }
                let Some(from) = current else {
                    return if down { first() } else { last() };
                };
                // Leave one row of overlap. Disabled rows and separators still
                // occupy space. Always advance at least one enabled command.
                let mut distance = 0.;
                let mut target = None;
                let remaining = if down { entries.len() - from - 1 } else { from };
                for delta in 1..=remaining {
                    let i = if down { from + delta } else { from - delta };
                    distance += height(&entries[i], self.row);
                    if target.is_some() && distance + self.row > viewport {
                        break;
                    }
                    if entry_enabled(&entries[i]) {
                        target = Some(i);
                    }
                }
                Some(target.unwrap_or(from))
            }
        }
    }
}

// Pack from the end. Each start is the earliest feasible start of the
// remaining columns, so a later balancing pass can safely move it forward.
fn pack_columns(
    entries: &[ResolvedEntry],
    row: f32,
    available: f32,
    limit: usize,
) -> Option<Vec<Range<usize>>> {
    let mut columns = Vec::new();
    let mut end = entries.len();
    while end > 0 {
        if matches!(entries[end - 1], ResolvedEntry::Separator) {
            end -= 1;
            continue;
        }
        if columns.len() == limit || row > available {
            return None;
        }
        let mut start = end;
        let mut used = 0.;
        while start > 0 {
            let next = used + height(&entries[start - 1], row);
            if next > available {
                break;
            }
            used = next;
            start -= 1;
        }
        while matches!(entries[start], ResolvedEntry::Separator) {
            start += 1;
        }
        columns.push(start..end);
        end = start;
    }
    columns.reverse();
    Some(columns)
}

fn balance_columns(
    entries: &[ResolvedEntry],
    row: f32,
    available: f32,
    columns: &mut [Range<usize>],
) {
    let mut remaining = measure(entries, row);
    for i in 1..columns.len() {
        let target = remaining / (columns.len() + 1 - i) as f32;
        let start = columns[i - 1].start;
        let mut used = measure(&entries[start..columns[i - 1].end], row);
        let mut end = columns[i - 1].end;
        let mut best = f32::INFINITY;
        let range = columns[i].clone();
        for (at, entry) in entries[range.clone()].iter().enumerate() {
            let split = range.start + at;
            if matches!(entry, ResolvedEntry::Separator) {
                continue;
            }
            // Prefer a group boundary within two rows of the ideal break.
            let cost = (used - target).abs() + if split == end { row * 2. } else { 0. };
            if cost < best {
                best = cost;
                columns[i - 1].end = end;
                columns[i].start = split;
            }
            used += row + (split - end) as f32 * SEPARATOR;
            if used > available {
                break;
            }
            end = split + 1;
        }
        remaining -= measure(&entries[start..columns[i].start], row);
    }
}

// Positive offsets mean distance scrolled from the top.
pub fn edge_step(y: f32, height: f32, offset: f32, limit: f32) -> Option<f32> {
    if y < 0. || y > height || height < 40. || limit <= 1. {
        return None;
    }
    let step = if y <= 14. {
        -8.
    } else if height - y <= 14. {
        8.
    } else {
        return None;
    };
    let next = (offset + step).clamp(0., limit);
    (next != offset).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::ResolvedSubMenu;
    fn rows(n: usize) -> Vec<ResolvedEntry> {
        vec![
            ResolvedEntry::SubMenu(ResolvedSubMenu {
                deferred_index: None,
                id: String::new(),
                title: String::new(),
                enabled: true,
                children: vec![],
                icon: None,
                native_icon: None,
            });
            n
        ]
    }
    fn fit(entries: &[ResolvedEntry], work: Option<(f32, f32)>) -> MenuLayout {
        MenuLayout::fit(entries, 260., 47., 108., 32., 14., work)
    }
    fn disable(entries: &mut [ResolvedEntry], i: usize) {
        let ResolvedEntry::SubMenu(menu) = &mut entries[i] else {
            panic!()
        };
        menu.enabled = false;
    }

    #[test]
    fn keyboard_navigation_skips_disabled_rows_and_clamps_pages() {
        use Navigation::*;
        let mut entries = rows(13);
        for i in [0, 2, 3, 6, 7, 8, 10, 11] {
            disable(&mut entries, i);
        }
        let layout = fit(&entries, None);
        let go = |i, key| layout.navigate(&entries, i, key, 160.);
        assert_eq!(layout.navigate(&[], None, Edge(false), 160.), None);
        assert_eq!(go(None, Edge(false)), Some(1));
        assert_eq!(go(Some(4), Edge(true)), Some(12));
        assert_eq!(go(Some(1), Step(false)), Some(12));
        assert_eq!(go(Some(12), Step(true)), Some(1));
        assert_eq!(go(Some(1), Page(true)), Some(5));
        assert_eq!(go(Some(9), Page(true)), Some(12));
        assert_eq!(go(Some(4), Page(false)), Some(1));
        assert_eq!(go(Some(9), Page(false)), Some(5));
        assert_eq!(layout.navigate(&entries, Some(1), Page(true), 25.), Some(4));
    }

    #[test]
    fn pages_use_compact_row_size_and_count_separators() {
        let mut entries = rows(25);
        entries.insert(3, ResolvedEntry::Separator);
        let layout = fit(&entries, Some((1250., 710.)));
        assert_eq!(layout.row, 26.);
        let down = |viewport| layout.navigate(&entries, Some(0), Navigation::Page(true), viewport);
        assert_eq!(down(26. * 5. + SEPARATOR - 1.), Some(4));
        assert_eq!(down(26. * 5. + SEPARATOR), Some(5));
    }

    #[test]
    fn columns_match_visible_heights_and_keep_linear_navigation() {
        use Navigation::*;
        let mut entries = rows(36);
        entries.insert(2, ResolvedEntry::Separator);
        entries.insert(4, ResolvedEntry::Separator);
        entries.insert(19, ResolvedEntry::Separator);
        disable(&mut entries, 21);
        let layout = fit(&entries, Some((1250., 680.)));
        assert_eq!(layout.columns, vec![0..19, 20..39]);
        let go = |i, key| layout.navigate(&entries, Some(i), key, 0.);
        assert_eq!(go(1, Column(true)), Some(20));
        assert_eq!(go(5, Column(true)), Some(24));
        assert_eq!(go(38, Column(false)), Some(18));
        assert_eq!(go(20, Column(true)), None);
        assert_eq!(go(0, Column(false)), None);
        assert_eq!(go(18, Step(true)), Some(20));
        assert_eq!(go(20, Step(false)), Some(18));
        assert_eq!(go(5, Page(true)), Some(38));
        assert_eq!(go(32, Page(false)), Some(0));
        assert_eq!(layout.navigate(&entries, None, Page(true), 0.), Some(38));
        assert_eq!(layout.navigate(&entries, None, Page(false), 0.), Some(0));
        for i in 20..39 {
            disable(&mut entries, i);
        }
        assert_eq!(layout.navigate(&entries, Some(1), Column(true), 0.), None);
    }

    #[test]
    fn fractional_dpi_does_not_accumulate_row_or_separator_rounding() {
        let mut entries = rows(47);
        for i in (1..47).step_by(4) {
            entries.insert(i, ResolvedEntry::Separator);
        }
        for scale in [1., 1.25, 1.5, 1.75, 2., 2.25] {
            let work = (1920. / scale, 1080. / scale);
            let layout = MenuLayout::fit(&entries, 260., 47., 108., 33., 14., Some(work));
            assert!(layout.size.0 <= work.0 && layout.size.1 <= work.1);
            let mut ranges = layout.columns.clone();
            if ranges.is_empty() {
                ranges.push(0..entries.len());
            }
            for range in ranges {
                let mut device_y = 0.;
                let heights = layout.row_heights(&entries[range.clone()], scale);
                for (i, h) in range.zip(heights) {
                    assert_eq!(device_y, (layout.item_y(&entries, i) * scale).round());
                    device_y += (h * scale).round();
                }
                if !layout.columns.is_empty() {
                    assert!(device_y <= (layout.size.1 - 47.) * scale);
                }
            }
        }
    }
    #[test]
    fn live_menu_can_grow_past_preview_and_compact_only_when_needed() {
        let entries = rows(25);
        assert_eq!(fit(&entries, None).size.1, 568.);
        let natural = fit(&entries, Some((1250., 900.)));
        assert_eq!(natural.size, (260., 849.));
        let compact = fit(&entries, Some((1250., 710.)));
        assert_eq!(compact.row, 26.);
        assert_eq!(compact.size, (260., 699.));
    }
    #[test]
    fn columns_keep_every_command_and_anchor_submenus_in_their_own_column() {
        let mut entries = rows(36);
        entries.insert(17, ResolvedEntry::Separator);
        let layout = fit(&entries, Some((1250., 680.)));
        assert_eq!(layout.columns, vec![0..17, 18..37]);
        assert_eq!(layout.item_y(&entries, 18), 0.);
        assert_eq!(layout.item_y(&entries, 19), 32.);
        assert_eq!(layout.size, (531., 657.));
        assert_eq!(fit(&entries, Some((400., 660.))).size, (260., 660.));
        assert!(fit(&rows(120), Some((1250., 710.))).columns.is_empty());
    }
    #[test]
    fn wide_screens_fit_three_or_more_columns_without_losing_groups() {
        for count in [60, 84, 99] {
            let mut entries = rows(count);
            for i in (3..count).step_by(7).rev() {
                entries.insert(i, ResolvedEntry::Separator);
            }
            let layout = fit(&entries, Some((1440., 655.)));
            assert!(layout.columns.len() >= 3);
            assert!(layout.size.0 <= 1440. && layout.size.1 <= 655.);
            let commands = |i: &usize| !matches!(entries[*i], ResolvedEntry::Separator);
            assert!(layout.columns.iter().all(|r| commands(&r.start)
                && commands(&(r.end - 1))
                && measure(&entries[r.clone()], layout.row) <= 655. - 47.));
            let actual: Vec<_> = layout
                .columns
                .iter()
                .cloned()
                .flatten()
                .filter(commands)
                .collect();
            assert_eq!(
                actual,
                (0..entries.len()).filter(commands).collect::<Vec<_>>()
            );
            assert!(fit(&entries, Some((535., 655.))).columns.is_empty());
        }
    }

    #[test]
    fn horizontal_navigation_skips_disabled_middle_column() {
        let mut entries = rows(60);
        let layout = fit(&entries, Some((900., 660.)));
        assert_eq!(layout.columns.len(), 3);
        for i in layout.columns[1].clone() {
            disable(&mut entries, i);
        }
        let third = layout.columns[2].start + 1;
        assert_eq!(
            layout.navigate(&entries, Some(1), Navigation::Column(true), 0.),
            Some(third)
        );
        assert_eq!(
            layout.navigate(&entries, Some(third), Navigation::Column(false), 0.),
            Some(1)
        );
    }

    #[test]
    fn extreme_lists_reach_both_edges_at_fractional_dpi() {
        let entries = rows(300);
        for scale in [1.25, 1.5, 1.75, 2.] {
            let work = (1920. / scale, 1040. / scale);
            let layout = fit(&entries, Some(work));
            assert!(layout.columns.is_empty());
            let viewport = layout.size.1 - 47.;
            let limit = measure(&entries, layout.row) - viewport;
            let mut offset = 0.;
            for (y, end) in [(viewport - 14., limit), (14., 0.)] {
                for _ in 0..=(limit / 8.).ceil() as usize {
                    let Some(next) = edge_step(y, viewport, offset, limit) else {
                        break;
                    };
                    assert!((next - offset).abs() <= 8.);
                    offset = next;
                }
                assert_eq!(offset, end);
                assert_eq!(edge_step(y, viewport, offset, limit), None);
            }
        }
    }

    #[test]
    fn hover_scroll_stops_outside_edges_and_at_both_ends() {
        assert_eq!(edge_step(395., 400., 95., 100.), Some(100.));
        assert_eq!(edge_step(395., 400., 100., 100.), None);
        assert_eq!(edge_step(1., 400., 5., 100.), Some(0.));
        assert_eq!(edge_step(1., 400., 0., 100.), None);
        for y in [-1., 40., 200., 401.] {
            assert_eq!(edge_step(y, 400., 25., 100.), None);
        }
    }
}
