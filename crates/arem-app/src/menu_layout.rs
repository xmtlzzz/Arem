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

fn measure(entries: &[ResolvedEntry], row: f32) -> f32 {
    entries
        .iter()
        .map(|item| {
            if matches!(item, ResolvedEntry::Separator) {
                SEPARATOR
            } else {
                row
            }
        })
        .sum()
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
        // Preserve the user's row size if a second column fits. Prefer a
        // separator near the middle and never split a command across columns.
        let double = width * 2. + COLUMN_GAP;
        if double <= max_width {
            for candidate in [row, smallest] {
                if let Some((split, taller)) = split_at(entries, candidate, available) {
                    let skip = usize::from(matches!(entries[split], ResolvedEntry::Separator));
                    layout.columns = vec![0..split, split + skip..entries.len()];
                    layout.row = candidate;
                    layout.size = (double, (taller + chrome + 2.).ceil().min(max_height));
                    return layout;
                }
            }
        }
        layout
    }

    pub fn item_y(&self, entries: &[ResolvedEntry], index: usize) -> f32 {
        let start = self
            .columns
            .iter()
            .find(|range| range.contains(&index))
            .map_or(0, |r| r.start);
        measure(&entries[start..index], self.row)
    }
}

fn split_at(entries: &[ResolvedEntry], row: f32, available: f32) -> Option<(usize, f32)> {
    let total = measure(entries, row);
    let mut before = 0.;
    let mut best = None;
    let mut best_cost = f32::INFINITY;
    for (index, item) in entries.iter().enumerate() {
        let separator = matches!(item, ResolvedEntry::Separator);
        let after = total - before - if separator { SEPARATOR } else { 0. };
        let taller = before.max(after);
        let cost = taller + if separator { 0. } else { row * 2. };
        if before > 0. && after > 0. && taller <= available && cost < best_cost {
            best_cost = cost;
            best = Some((index, taller));
        }
        before += if separator { SEPARATOR } else { row };
    }
    best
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
