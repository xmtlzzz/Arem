//! Pure interactive state machine for the Win32 native menu.
//!
//! Consumes `arem_core::MenuView` directly (no rule-engine duplication) and manages:
//! - Quick-action bar focus/hover/click (skipping disabled buttons)
//! - Inline CN/EN search & IME composition preview with breadcrumb preservation & Esc restoration
//! - Multi-level submenu stack with exact parent selection restoration & B-03 deferred hooks
//! - Full keyboard navigation, mouse hit-testing, wheel scrolling, and hover edge-scrolling

use std::sync::Arc;

use arem_core::{
    MenuActionBinding, MenuActionRow, MenuView, MenuViewItem, ResolvedEntry, UiLocale,
};

use super::layout::{
    COLUMN_GAP, LayoutSpec, NativeMenuLayout, Navigation, edge_step, item_enabled,
};
use super::theme::NativeMenuPalette;

/// Localized fixed labels rendered by the Win32 native menu surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeMenuText {
    SearchPlaceholder,
    BreadcrumbBack,
    Loading,
    NoMatches,
    EmptyMenu,
}

impl NativeMenuText {
    pub fn get(self, locale: UiLocale) -> &'static str {
        match (self, locale) {
            (Self::SearchPlaceholder, UiLocale::ZhCn) => "搜索菜单…",
            (Self::SearchPlaceholder, UiLocale::EnUs) => "Search menu…",
            (Self::BreadcrumbBack, UiLocale::ZhCn) => "返回",
            (Self::BreadcrumbBack, UiLocale::EnUs) => "Back",
            (Self::Loading, UiLocale::ZhCn) => "正在加载…",
            (Self::Loading, UiLocale::EnUs) => "Loading…",
            (Self::NoMatches, UiLocale::ZhCn) => "无匹配项",
            (Self::NoMatches, UiLocale::EnUs) => "No matches",
            (Self::EmptyMenu, UiLocale::ZhCn) => "空菜单",
            (Self::EmptyMenu, UiLocale::EnUs) => "Empty menu",
        }
    }
}

/// Keyboard inputs normalized from Win32 `WM_KEYDOWN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Escape,
    Tab,
    ShiftTab,
    Backspace,
}

/// Active keyboard/pointer focus target inside the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveSelection {
    QuickBar(usize),
    Item(usize),
}

/// Logical hit-test target for pointer hover and click events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTarget {
    QuickAction(usize),
    SearchBox,
    BreadcrumbBack,
    Item(usize),
    Outside,
}

/// Outcome of pointer movement over the menu surface, including hover-expand cancellation state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverMoveOutcome {
    /// Whether visual hover/selection state changed and requires repaint.
    pub repainted: bool,
    /// Whether an in-flight hover-triggered deferred expansion was cancelled by hovering away.
    pub cancelled_expand: bool,
    /// Expandable row under the pointer, including already populated branches.
    pub hovered_submenu: Option<usize>,
    /// Hovered unloaded deferred submenu `(visible_item_index, deferred_index)`, if any.
    pub hovered_deferred: Option<(usize, usize)>,
}

/// One level in the navigated submenu stack.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmenuLevel {
    /// Index of this submenu row inside its parent level.
    pub parent_index: usize,
    /// Display title for the breadcrumb header.
    pub title: String,
    /// Original deferred root submenu index awaiting lazy expansion (B-03).
    pub deferred_index: Option<usize>,
    /// Parent list scroll offset restored upon ascending.
    pub parent_scroll_offset: f32,
}

/// Hook emitted when a user expands an unloaded deferred submenu (B-03 integration).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredExpandRequest {
    pub deferred_index: usize,
    pub generation: u64,
    pub submenu_path: Vec<usize>,
}

/// One flattened search match with its ancestor submenu breadcrumb labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilteredRow {
    pub action: MenuActionRow,
    pub breadcrumb: Vec<String>,
}

/// Result produced by state transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateOutcome {
    /// Input had no observable effect (e.g., clicking a separator or disabled item).
    None,
    /// State changed and the popup should be repainted (and resized if layout size changed).
    Changed,
    /// An enabled action was chosen; host should close popup and dispatch this binding.
    Activated(MenuActionBinding),
    /// User navigated into an unloaded deferred submenu; host (B-03) may fetch children.
    RequestExpand(DeferredExpandRequest),
    /// User cancelled or clicked outside; host should close popup with zero execution.
    Dismissed,
}

impl StateOutcome {
    /// Resolves the final action binding (`None` for cancel, disabled items, navigation, etc.).
    pub fn into_binding(self) -> Option<MenuActionBinding> {
        match self {
            Self::Activated(binding) => Some(binding),
            Self::None | Self::Changed | Self::RequestExpand(_) | Self::Dismissed => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Activated(_) | Self::Dismissed)
    }
}

#[derive(Clone, Debug)]
struct SearchSavedState {
    submenu_stack: Vec<SubmenuLevel>,
    selection: Option<ActiveSelection>,
    scroll_offset: f32,
}

/// Complete Win32 native menu interaction state.
#[derive(Clone, Debug)]
pub struct NativeMenuState {
    // The parent and its flyout share the item tree, icons and binding table.
    view: Arc<MenuView>,
    palette: NativeMenuPalette,
    locale: UiLocale,
    work_logical: Option<(f32, f32)>,
    submenu_stack: Vec<SubmenuLevel>,
    selection: Option<ActiveSelection>,
    breadcrumb_hovered: bool,
    scroll_offset: f32,
    search_active: bool,
    query: String,
    ime_composition: String,
    search_saved: Option<SearchSavedState>,
    filtered_rows: Vec<FilteredRow>,
    filtered_items: Vec<MenuViewItem>,
    expand_generation: u64,
    pending_expand: Option<DeferredExpandRequest>,
    pending_expand_is_hover: bool,
    layout: NativeMenuLayout,
}

impl NativeMenuState {
    pub fn new(
        view: MenuView,
        palette: NativeMenuPalette,
        work_logical: Option<(f32, f32)>,
    ) -> Self {
        let mut state = Self {
            view: Arc::new(view),
            palette,
            locale: UiLocale::ZhCn,
            work_logical,
            submenu_stack: Vec::new(),
            selection: None,
            breadcrumb_hovered: false,
            scroll_offset: 0.0,
            search_active: false,
            query: String::new(),
            ime_composition: String::new(),
            search_saved: None,
            filtered_rows: Vec::new(),
            filtered_items: Vec::new(),
            expand_generation: 0,
            pending_expand: None,
            pending_expand_is_hover: false,
            layout: NativeMenuLayout {
                size: (palette.min_width, 108.0),
                column_width: palette.min_width,
                row: palette.item_height,
                row_gap: palette.row_gap,
                columns: Vec::new(),
                quick_bar_rect: super::layout::RectF::ZERO,
                search_bar_rect: super::layout::RectF::ZERO,
                breadcrumb_rect: super::layout::RectF::ZERO,
                content_rect: super::layout::RectF::ZERO,
                content_height: 0.0,
                scroll_limit: 0.0,
            },
        };
        state.recompute_layout();
        state
    }

    pub fn view(&self) -> &MenuView {
        &self.view
    }

    pub fn palette(&self) -> &NativeMenuPalette {
        &self.palette
    }

    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
    }

    pub fn locale(&self) -> UiLocale {
        self.locale
    }

    pub fn layout(&self) -> &NativeMenuLayout {
        &self.layout
    }

    pub fn selection(&self) -> Option<ActiveSelection> {
        self.selection
    }

    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    pub fn submenu_stack(&self) -> &[SubmenuLevel] {
        &self.submenu_stack
    }

    pub fn breadcrumb_hovered(&self) -> bool {
        self.breadcrumb_hovered
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn ime_composition(&self) -> &str {
        &self.ime_composition
    }

    pub fn search_active(&self) -> bool {
        self.search_active
    }

    pub fn filtering(&self) -> bool {
        self.view.search_enabled && !self.query.trim().is_empty()
    }

    pub fn search_box_visible(&self) -> bool {
        self.view.search_enabled
            && (self.search_active || !self.query.is_empty() || !self.ime_composition.is_empty())
    }

    pub fn quick_bar_visible(&self) -> bool {
        self.submenu_stack.is_empty() && !self.filtering() && !self.view.quick_actions.is_empty()
    }

    pub fn breadcrumb_visible(&self) -> bool {
        !self.filtering() && !self.submenu_stack.is_empty()
    }

    pub fn pending_expand(&self) -> Option<&DeferredExpandRequest> {
        self.pending_expand.as_ref()
    }

    pub fn expand_generation(&self) -> u64 {
        self.expand_generation
    }

    pub fn set_palette(&mut self, palette: NativeMenuPalette) {
        self.palette = palette;
        self.recompute_layout();
    }

    pub fn set_work_area(&mut self, work_logical: Option<(f32, f32)>) {
        self.work_logical = work_logical;
        self.recompute_layout();
        self.ensure_selection_visible();
    }

    /// Active slice of items currently displayed (filtered matches or current submenu level).
    pub fn visible_items(&self) -> &[MenuViewItem] {
        if self.filtering() {
            &self.filtered_items
        } else {
            self.level_items(&self.submenu_stack)
        }
    }

    /// Breadcrumb metadata for search result row `index` when filtering.
    pub fn filtered_breadcrumb(&self, index: usize) -> Option<&[String]> {
        self.filtering()
            .then(|| {
                self.filtered_rows
                    .get(index)
                    .map(|r| r.breadcrumb.as_slice())
            })
            .flatten()
    }

    /// Explicit setter for tests/render previews to inspect hover/selection visuals cleanly.
    pub fn set_selection(&mut self, selection: Option<ActiveSelection>) {
        self.selection = match selection {
            Some(ActiveSelection::QuickBar(idx))
                if self.quick_bar_visible()
                    && self.view.quick_actions.get(idx).is_some_and(|q| q.enabled) =>
            {
                Some(ActiveSelection::QuickBar(idx))
            }
            Some(ActiveSelection::Item(idx))
                if self.visible_items().get(idx).is_some_and(item_enabled) =>
            {
                Some(ActiveSelection::Item(idx))
            }
            _ => None,
        };
    }

    /// Activates inline search bar without typing yet (e.g., clicking search box or IME start).
    pub fn start_search(&mut self) -> bool {
        if !self.view.search_enabled {
            return false;
        }
        if !self.search_active {
            self.capture_search_origin();
            self.search_active = true;
            self.recompute_layout();
        }
        true
    }

    /// Appends one printable Unicode character (CN or EN) to the search query.
    pub fn push_char(&mut self, ch: char) -> bool {
        if !self.view.search_enabled || ch.is_control() {
            return false;
        }
        self.capture_search_origin();
        self.search_active = true;
        self.ime_composition.clear();
        self.query.push(ch);
        self.refresh_search_results();
        true
    }

    /// Appends a string (e.g., committed IME string or pasted text) to the search query.
    pub fn push_str(&mut self, text: &str) -> bool {
        if !self.view.search_enabled {
            return false;
        }
        let filtered: String = text.chars().filter(|ch| !ch.is_control()).collect();
        if filtered.is_empty() {
            return false;
        }
        self.capture_search_origin();
        self.search_active = true;
        self.ime_composition.clear();
        self.query.push_str(&filtered);
        self.refresh_search_results();
        true
    }

    /// Updates the live IME composition preview string (`WM_IME_COMPOSITION` / `GCS_COMPSTR`).
    pub fn set_ime_composition(&mut self, composition: impl Into<String>) -> bool {
        if !self.view.search_enabled {
            return false;
        }
        let next = composition.into();
        if next == self.ime_composition {
            return false;
        }
        if !next.is_empty() {
            self.capture_search_origin();
            self.search_active = true;
        }
        self.ime_composition = next;
        self.recompute_layout();
        true
    }

    pub fn clear_ime_composition(&mut self) -> bool {
        if self.ime_composition.is_empty() {
            return false;
        }
        self.ime_composition.clear();
        self.recompute_layout();
        true
    }

    /// Removes the last character from the search query, or exits search if already empty.
    pub fn backspace(&mut self) -> bool {
        if !self.ime_composition.is_empty() {
            self.ime_composition.clear();
            self.recompute_layout();
            return true;
        }
        if self.query.pop().is_some() {
            self.refresh_search_results();
            return true;
        }
        if self.search_active {
            self.clear_query();
            return true;
        }
        false
    }

    /// Clears the search query & IME composition and restores the prior submenu branch and focus.
    pub fn clear_query(&mut self) -> bool {
        if !self.search_active && self.query.is_empty() && self.ime_composition.is_empty() {
            return false;
        }
        self.search_active = false;
        self.query.clear();
        self.ime_composition.clear();
        self.filtered_rows.clear();
        self.filtered_items.clear();
        if let Some(saved) = self.search_saved.take() {
            self.submenu_stack = saved.submenu_stack;
            self.recompute_layout();
            self.scroll_offset = saved.scroll_offset.clamp(0.0, self.layout.scroll_limit);
            self.set_selection(saved.selection);
        } else {
            self.recompute_layout();
            self.scroll_offset = 0.0;
        }
        true
    }

    /// Cancels any pending B-03 deferred expansion request (called on dismiss or branch switch).
    pub fn cancel_pending_expand(&mut self) {
        if self.pending_expand.take().is_some() {
            self.pending_expand_is_hover = false;
            self.expand_generation = self.expand_generation.wrapping_add(1);
        }
    }

    /// Returns `(visible_item_index, deferred_index)` when the currently selected item is an
    /// unloaded enabled deferred submenu and search filtering is not active.
    pub fn hovered_deferred_item(&self) -> Option<(usize, usize)> {
        if self.filtering() {
            return None;
        }
        let ActiveSelection::Item(idx) = self.selection? else {
            return None;
        };
        let MenuViewItem::SubMenu(sub) = self.visible_items().get(idx)? else {
            return None;
        };
        (sub.enabled && sub.children.is_empty())
            .then_some(sub.deferred_index)
            .flatten()
            .map(|deferred_idx| (idx, deferred_idx))
    }

    /// Triggers an in-place deferred submenu expansion for a hovered deferred submenu row
    /// without abruptly replacing the current root list; hovering away cancels the request.
    pub fn request_hover_expand(&mut self, item_index: usize) -> StateOutcome {
        if self.filtering() {
            return StateOutcome::None;
        }
        let deferred_idx = match self.visible_items().get(item_index) {
            Some(MenuViewItem::SubMenu(sub)) if sub.enabled && sub.children.is_empty() => {
                match sub.deferred_index {
                    Some(idx) => idx,
                    None => return StateOutcome::None,
                }
            }
            _ => return StateOutcome::None,
        };
        self.selection = Some(ActiveSelection::Item(item_index));
        let path = self
            .submenu_stack
            .iter()
            .map(|l| l.parent_index)
            .chain([item_index])
            .collect();
        self.request_flyout(deferred_idx, path)
    }

    // All panels share the root's request generation and action indices.
    pub(super) fn request_flyout(
        &mut self,
        deferred_index: usize,
        submenu_path: Vec<usize>,
    ) -> StateOutcome {
        if self.pending_expand_is_hover
            && self.pending_expand.as_ref().is_some_and(|req| {
                req.deferred_index == deferred_index && req.submenu_path == submenu_path
            })
        {
            return StateOutcome::None;
        }
        self.cancel_pending_expand();
        self.expand_generation = self.expand_generation.wrapping_add(1);
        let request = DeferredExpandRequest {
            deferred_index,
            generation: self.expand_generation,
            submenu_path,
        };
        self.pending_expand = Some(request.clone());
        self.pending_expand_is_hover = true;
        StateOutcome::RequestExpand(request)
    }

    pub(super) fn sync_view(&mut self, root: &Self) {
        if !Arc::ptr_eq(&self.view, &root.view) {
            self.view = Arc::clone(&root.view);
            self.recompute_layout();
        }
    }

    /// Applies an asynchronous B-03 deferred submenu expansion response.
    ///
    /// Returns `false` and ignores stale responses whose `generation` no longer matches.
    pub fn apply_deferred_branch(
        &mut self,
        generation: u64,
        deferred_index: usize,
        entries: &[ResolvedEntry],
    ) -> bool {
        if generation == 0 || generation != self.expand_generation {
            return false;
        }
        if let Some(pending) = &self.pending_expand
            && (pending.generation != generation || pending.deferred_index != deferred_index)
        {
            return false;
        }
        if !has_deferred_submenu(&self.view.items, deferred_index) {
            return false;
        }
        let view = Arc::make_mut(&mut self.view);
        let mut projected = Some(view.project_branch(entries));
        if !attach_deferred_children(&mut view.items, deferred_index, &mut projected) {
            return false;
        }
        if let Some(level) = self
            .submenu_stack
            .iter_mut()
            .find(|level| level.deferred_index == Some(deferred_index))
        {
            level.deferred_index = None;
        }
        if self
            .pending_expand
            .as_ref()
            .is_some_and(|req| req.deferred_index == deferred_index)
        {
            self.pending_expand = None;
            self.pending_expand_is_hover = false;
        }
        if self.filtering() {
            self.refresh_search_results();
        } else {
            self.recompute_layout();
            if self.selection.is_none() {
                self.selection = self
                    .visible_items()
                    .iter()
                    .position(item_enabled)
                    .map(ActiveSelection::Item);
            }
        }
        true
    }

    /// Handles normalized keyboard input.
    pub fn on_key(&mut self, key: MenuKey) -> StateOutcome {
        match key {
            MenuKey::Escape => {
                if !self.ime_composition.is_empty() {
                    self.clear_ime_composition();
                    return StateOutcome::Changed;
                }
                if self.search_active || !self.query.is_empty() {
                    self.clear_query();
                    return StateOutcome::Changed;
                }
                if self.ascend_submenu() {
                    return StateOutcome::Changed;
                }
                self.cancel_pending_expand();
                StateOutcome::Dismissed
            }
            MenuKey::Backspace => {
                if self.backspace() {
                    return StateOutcome::Changed;
                }
                if !self.filtering() && self.ascend_submenu() {
                    return StateOutcome::Changed;
                }
                StateOutcome::None
            }
            MenuKey::Up | MenuKey::Down => {
                let down = key == MenuKey::Down;
                let items = self.visible_items();
                let current_item = match self.selection {
                    Some(ActiveSelection::Item(i)) => Some(i),
                    Some(ActiveSelection::QuickBar(_)) | None => None,
                };
                let next = if matches!(self.selection, Some(ActiveSelection::QuickBar(_))) {
                    self.layout
                        .navigate(items, None, Navigation::Edge(!down), 0.0)
                } else {
                    self.layout
                        .navigate(items, current_item, Navigation::Step(down), 0.0)
                };
                let next_sel = next.map(ActiveSelection::Item);
                if next_sel != self.selection {
                    self.selection = next_sel;
                    self.ensure_selection_visible();
                    StateOutcome::Changed
                } else {
                    StateOutcome::None
                }
            }
            MenuKey::Home | MenuKey::End => {
                let items = self.visible_items();
                let next = self.layout.navigate(
                    items,
                    None,
                    Navigation::Edge(key == MenuKey::End),
                    self.layout.content_rect.height,
                );
                let next_sel = next.map(ActiveSelection::Item);
                if next_sel != self.selection {
                    self.selection = next_sel;
                    self.ensure_selection_visible();
                    StateOutcome::Changed
                } else {
                    StateOutcome::None
                }
            }
            MenuKey::PageUp | MenuKey::PageDown => {
                let items = self.visible_items();
                let current_item = match self.selection {
                    Some(ActiveSelection::Item(i)) => Some(i),
                    _ => None,
                };
                let next = self.layout.navigate(
                    items,
                    current_item,
                    Navigation::Page(key == MenuKey::PageDown),
                    self.layout.content_rect.height,
                );
                let next_sel = next.map(ActiveSelection::Item);
                if next_sel != self.selection {
                    self.selection = next_sel;
                    self.ensure_selection_visible();
                    StateOutcome::Changed
                } else {
                    StateOutcome::None
                }
            }
            MenuKey::Left => self.handle_left(),
            MenuKey::Right => self.handle_right(),
            MenuKey::Tab | MenuKey::ShiftTab => self.handle_tab(key == MenuKey::ShiftTab),
            MenuKey::Enter => self.activate_selection(),
        }
    }

    /// Logical-pixel hit test against quick bar, search bar, breadcrumb, and menu items.
    pub fn hit_test(&self, logical_x: f32, logical_y: f32) -> HitTarget {
        if logical_x < 0.0
            || logical_y < 0.0
            || logical_x >= self.layout.size.0
            || logical_y >= self.layout.size.1
        {
            return HitTarget::Outside;
        }
        if self.quick_bar_visible() && self.layout.quick_bar_rect.contains(logical_x, logical_y) {
            let total = self.view.quick_actions.len();
            for idx in 0..total {
                if let Some(rect) = self.layout.quick_button_rect(idx, total)
                    && rect.contains(logical_x, logical_y)
                {
                    return HitTarget::QuickAction(idx);
                }
            }
        }
        if self.search_box_visible() && self.layout.search_bar_rect.contains(logical_x, logical_y) {
            return HitTarget::SearchBox;
        }
        if self.breadcrumb_visible() && self.layout.breadcrumb_rect.contains(logical_x, logical_y) {
            return HitTarget::BreadcrumbBack;
        }
        if self.layout.content_rect.contains(logical_x, logical_y) {
            let items = self.visible_items();
            if self.layout.columns.is_empty() {
                let target_y = logical_y - self.layout.content_rect.y + self.scroll_offset;
                let mut y = 0.0;
                for (index, item) in items.iter().enumerate() {
                    let h = self.layout.row_advance(item);
                    if target_y >= y && target_y < y + h {
                        return HitTarget::Item(index);
                    }
                    y += h;
                }
            } else {
                for (col_idx, range) in self.layout.columns.iter().enumerate() {
                    let col_rect = self.layout.column_rect(col_idx);
                    if logical_x >= col_rect.x && logical_x < col_rect.right() {
                        let target_y = logical_y - col_rect.y;
                        let mut y = 0.0;
                        for index in range.clone() {
                            let h = self.layout.row_advance(&items[index]);
                            if target_y >= y && target_y < y + h {
                                return HitTarget::Item(index);
                            }
                            y += h;
                        }
                        break;
                    }
                }
            }
        }
        HitTarget::Outside
    }

    /// Updates hover focus from logical pointer coordinates.
    pub fn on_mouse_move(&mut self, logical_x: f32, logical_y: f32) -> bool {
        self.on_mouse_move_with_hover(logical_x, logical_y)
            .repainted
    }

    /// Updates hover focus from logical pointer coordinates and reports hover-expand target and
    /// cancellation when hovering away from a deferred submenu row.
    pub fn on_mouse_move_with_hover(&mut self, logical_x: f32, logical_y: f32) -> HoverMoveOutcome {
        let hit = self.hit_test(logical_x, logical_y);
        let prev_sel = self.selection;
        let prev_bread = self.breadcrumb_hovered;
        self.breadcrumb_hovered = hit == HitTarget::BreadcrumbBack;
        match hit {
            HitTarget::QuickAction(idx) => {
                if self.view.quick_actions.get(idx).is_some_and(|q| q.enabled) {
                    self.selection = Some(ActiveSelection::QuickBar(idx));
                } else {
                    self.selection = None;
                }
            }
            HitTarget::Item(idx) => {
                if self.visible_items().get(idx).is_some_and(item_enabled) {
                    self.selection = Some(ActiveSelection::Item(idx));
                } else {
                    self.selection = None;
                }
            }
            HitTarget::BreadcrumbBack | HitTarget::SearchBox | HitTarget::Outside => {}
        }
        let hovered_submenu = if !self.filtering()
            && let HitTarget::Item(idx) = hit
            && let Some(MenuViewItem::SubMenu(sub)) = self.visible_items().get(idx)
            && sub.is_expandable()
        {
            Some(idx)
        } else {
            None
        };
        let hovered_deferred = hovered_submenu.and_then(|_| self.hovered_deferred_item());
        let mut cancelled_expand = false;
        if self.pending_expand_is_hover
            && let Some(pending) = &self.pending_expand
            && hovered_deferred.map(|(_, d)| d) != Some(pending.deferred_index)
        {
            self.cancel_pending_expand();
            cancelled_expand = true;
        }
        HoverMoveOutcome {
            repainted: self.selection != prev_sel || self.breadcrumb_hovered != prev_bread,
            cancelled_expand,
            hovered_submenu,
            hovered_deferred,
        }
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        self.on_mouse_leave_with_hover().repainted
    }

    pub fn on_mouse_leave_with_hover(&mut self) -> HoverMoveOutcome {
        let mut repainted = false;
        if self.breadcrumb_hovered {
            self.breadcrumb_hovered = false;
            repainted = true;
        }
        let mut cancelled_expand = false;
        if self.pending_expand_is_hover && self.pending_expand.is_some() {
            self.cancel_pending_expand();
            cancelled_expand = true;
        }
        HoverMoveOutcome {
            repainted,
            cancelled_expand,
            hovered_submenu: None,
            hovered_deferred: None,
        }
    }

    /// Handles left-click activation at logical coordinates.
    pub fn on_click(&mut self, logical_x: f32, logical_y: f32) -> StateOutcome {
        match self.hit_test(logical_x, logical_y) {
            HitTarget::QuickAction(idx) => self.activate_quick_action(idx),
            HitTarget::SearchBox => {
                if self.start_search() {
                    StateOutcome::Changed
                } else {
                    StateOutcome::None
                }
            }
            HitTarget::BreadcrumbBack => {
                if self.ascend_submenu() {
                    StateOutcome::Changed
                } else {
                    StateOutcome::None
                }
            }
            HitTarget::Item(idx) => self.activate_item(idx),
            HitTarget::Outside => {
                self.cancel_pending_expand();
                StateOutcome::Dismissed
            }
        }
    }

    /// Handles mouse wheel scrolling (positive notches scroll up, negative scroll down).
    pub fn on_wheel(&mut self, delta_notches: f32) -> bool {
        if !self.layout.is_scrollable() || !delta_notches.is_finite() || delta_notches == 0.0 {
            return false;
        }
        let step = -delta_notches * (self.layout.row + self.layout.row_gap) * 2.0;
        let next = (self.scroll_offset + step).clamp(0.0, self.layout.scroll_limit);
        if (next - self.scroll_offset).abs() > f32::EPSILON {
            self.scroll_offset = next;
            true
        } else {
            false
        }
    }

    /// Evaluates whether hover edge-scrolling can advance from logical Y coordinate.
    pub fn edge_scroll_target(&self, logical_y: f32) -> Option<f32> {
        if !self.layout.is_scrollable() {
            return None;
        }
        let local_y = logical_y - self.layout.content_rect.y;
        edge_step(
            local_y,
            self.layout.content_rect.height,
            self.scroll_offset,
            self.layout.scroll_limit,
        )
    }

    /// Applies one hover edge-scroll tick if pointer is in top/bottom 14px zone.
    pub fn step_edge_scroll(&mut self, logical_y: f32) -> bool {
        if let Some(next) = self.edge_scroll_target(logical_y) {
            self.scroll_offset = next;
            true
        } else {
            false
        }
    }

    fn handle_left(&mut self) -> StateOutcome {
        if let Some(ActiveSelection::QuickBar(idx)) = self.selection {
            if let Some(prev) = self.step_quick_action(idx, false) {
                self.selection = Some(ActiveSelection::QuickBar(prev));
                return StateOutcome::Changed;
            }
            return StateOutcome::None;
        }
        if !self.layout.columns.is_empty()
            && let Some(ActiveSelection::Item(idx)) = self.selection
            && let Some(next) = self.layout.navigate(
                self.visible_items(),
                Some(idx),
                Navigation::Column(false),
                0.0,
            )
        {
            self.selection = Some(ActiveSelection::Item(next));
            return StateOutcome::Changed;
        }
        if !self.filtering() && self.ascend_submenu() {
            return StateOutcome::Changed;
        }
        StateOutcome::None
    }

    fn handle_right(&mut self) -> StateOutcome {
        if let Some(ActiveSelection::QuickBar(idx)) = self.selection {
            if let Some(next) = self.step_quick_action(idx, true) {
                self.selection = Some(ActiveSelection::QuickBar(next));
                return StateOutcome::Changed;
            }
            return StateOutcome::None;
        }
        if !self.filtering()
            && let Some(ActiveSelection::Item(idx)) = self.selection
            && let Some(MenuViewItem::SubMenu(sub)) = self.visible_items().get(idx)
            && sub.is_expandable()
        {
            return self.descend_submenu(idx);
        }
        if !self.layout.columns.is_empty()
            && let Some(ActiveSelection::Item(idx)) = self.selection
            && let Some(next) = self.layout.navigate(
                self.visible_items(),
                Some(idx),
                Navigation::Column(true),
                0.0,
            )
        {
            self.selection = Some(ActiveSelection::Item(next));
            return StateOutcome::Changed;
        }
        StateOutcome::None
    }

    fn handle_tab(&mut self, reverse: bool) -> StateOutcome {
        if self.quick_bar_visible() {
            let enabled_quick: Vec<usize> = self
                .view
                .quick_actions
                .iter()
                .enumerate()
                .filter_map(|(i, q)| q.enabled.then_some(i))
                .collect();
            if !enabled_quick.is_empty() {
                match self.selection {
                    Some(ActiveSelection::QuickBar(idx)) => {
                        let pos = enabled_quick.iter().position(|&i| i == idx);
                        let next_quick = match (pos, reverse) {
                            (Some(p), false) if p + 1 < enabled_quick.len() => {
                                Some(enabled_quick[p + 1])
                            }
                            (Some(p), true) if p > 0 => Some(enabled_quick[p - 1]),
                            _ => None,
                        };
                        if let Some(q) = next_quick {
                            self.selection = Some(ActiveSelection::QuickBar(q));
                            return StateOutcome::Changed;
                        }
                        let item = self.layout.navigate(
                            self.visible_items(),
                            None,
                            Navigation::Edge(reverse),
                            0.0,
                        );
                        self.selection = item
                            .map(ActiveSelection::Item)
                            .or_else(|| Some(ActiveSelection::QuickBar(enabled_quick[0])));
                        self.ensure_selection_visible();
                        return StateOutcome::Changed;
                    }
                    _ => {
                        let target = if reverse {
                            *enabled_quick.last().unwrap()
                        } else {
                            enabled_quick[0]
                        };
                        self.selection = Some(ActiveSelection::QuickBar(target));
                        return StateOutcome::Changed;
                    }
                }
            }
        }
        self.on_key(if reverse { MenuKey::Up } else { MenuKey::Down })
    }

    fn step_quick_action(&self, current: usize, forward: bool) -> Option<usize> {
        let quick = &self.view.quick_actions;
        if forward {
            (current + 1..quick.len())
                .find(|&i| quick[i].enabled)
                .or_else(|| (0..current).find(|&i| quick[i].enabled))
        } else {
            (0..current)
                .rfind(|&i| quick[i].enabled)
                .or_else(|| (current + 1..quick.len()).rfind(|&i| quick[i].enabled))
        }
    }

    fn activate_selection(&mut self) -> StateOutcome {
        match self.selection {
            Some(ActiveSelection::QuickBar(idx)) => self.activate_quick_action(idx),
            Some(ActiveSelection::Item(idx)) => self.activate_item(idx),
            None => StateOutcome::None,
        }
    }

    fn activate_quick_action(&mut self, index: usize) -> StateOutcome {
        let Some(button) = self.view.quick_actions.get(index) else {
            return StateOutcome::None;
        };
        if !button.enabled {
            return StateOutcome::None;
        }
        let Some(binding_idx) = button.binding_index else {
            return StateOutcome::None;
        };
        let Some(binding) = self.view.actions.get(binding_idx).cloned() else {
            return StateOutcome::None;
        };
        self.cancel_pending_expand();
        StateOutcome::Activated(binding)
    }

    fn activate_item(&mut self, index: usize) -> StateOutcome {
        match self.visible_items().get(index) {
            None | Some(MenuViewItem::Separator) => StateOutcome::None,
            Some(MenuViewItem::Action(row)) => {
                if !row.enabled {
                    return StateOutcome::None;
                }
                let Some(binding_idx) = row.binding_index else {
                    return StateOutcome::None;
                };
                let Some(binding) = self.view.actions.get(binding_idx).cloned() else {
                    return StateOutcome::None;
                };
                self.cancel_pending_expand();
                StateOutcome::Activated(binding)
            }
            Some(MenuViewItem::SubMenu(sub)) => {
                if !sub.is_expandable() {
                    return StateOutcome::None;
                }
                self.descend_submenu(index)
            }
        }
    }

    fn descend_submenu(&mut self, index: usize) -> StateOutcome {
        let (title, deferred_index, has_children) = match self.visible_items().get(index) {
            Some(MenuViewItem::SubMenu(sub)) if sub.is_expandable() => (
                sub.title.clone(),
                sub.deferred_index,
                !sub.children.is_empty(),
            ),
            _ => return StateOutcome::None,
        };
        let reuse_pending_hover = !has_children
            && deferred_index
                .is_some_and(|deferred_idx| self.pending_hover_expand_matches(deferred_idx, index));
        if !reuse_pending_hover {
            self.cancel_pending_expand();
        }
        self.submenu_stack.push(SubmenuLevel {
            parent_index: index,
            title,
            deferred_index,
            parent_scroll_offset: self.scroll_offset,
        });
        self.scroll_offset = 0.0;
        self.breadcrumb_hovered = false;
        self.recompute_layout();

        if reuse_pending_hover {
            self.pending_expand_is_hover = false;
            self.selection = None;
            return StateOutcome::Changed;
        }

        if !has_children && let Some(deferred_idx) = deferred_index {
            self.expand_generation = self.expand_generation.wrapping_add(1);
            let request = DeferredExpandRequest {
                deferred_index: deferred_idx,
                generation: self.expand_generation,
                submenu_path: self.submenu_stack.iter().map(|l| l.parent_index).collect(),
            };
            self.pending_expand = Some(request.clone());
            self.pending_expand_is_hover = false;
            self.selection = None;
            return StateOutcome::RequestExpand(request);
        }

        self.selection = self
            .visible_items()
            .iter()
            .position(item_enabled)
            .map(ActiveSelection::Item);
        StateOutcome::Changed
    }

    fn pending_hover_expand_matches(&self, deferred_index: usize, item_index: usize) -> bool {
        if !self.pending_expand_is_hover {
            return false;
        }
        let Some(request) = self.pending_expand.as_ref() else {
            return false;
        };
        request.generation == self.expand_generation
            && request.deferred_index == deferred_index
            && request.submenu_path.iter().copied().eq(self
                .submenu_stack
                .iter()
                .map(|level| level.parent_index)
                .chain(std::iter::once(item_index)))
    }

    fn ascend_submenu(&mut self) -> bool {
        let Some(level) = self.submenu_stack.pop() else {
            return false;
        };
        self.cancel_pending_expand();
        self.breadcrumb_hovered = false;
        self.recompute_layout();
        self.scroll_offset = level
            .parent_scroll_offset
            .clamp(0.0, self.layout.scroll_limit);
        let parent_enabled = self
            .visible_items()
            .get(level.parent_index)
            .is_some_and(item_enabled);
        self.selection = if parent_enabled {
            Some(ActiveSelection::Item(level.parent_index))
        } else {
            self.visible_items()
                .iter()
                .position(item_enabled)
                .map(ActiveSelection::Item)
        };
        self.ensure_selection_visible();
        true
    }

    fn capture_search_origin(&mut self) {
        if self.search_saved.is_none() {
            self.search_saved = Some(SearchSavedState {
                submenu_stack: self.submenu_stack.clone(),
                selection: self.selection,
                scroll_offset: self.scroll_offset,
            });
        }
    }

    fn refresh_search_results(&mut self) {
        if self.pending_expand_is_hover {
            self.cancel_pending_expand();
        }
        self.filtered_rows.clear();
        self.filtered_items.clear();
        let lowered = self.query.to_lowercase();
        let terms: Vec<&str> = lowered.split_whitespace().collect();
        if !terms.is_empty() {
            collect_search_matches(
                &self.view.items,
                &terms,
                &mut Vec::new(),
                &mut self.filtered_rows,
            );
            self.filtered_items = self
                .filtered_rows
                .iter()
                .map(|row| MenuViewItem::Action(row.action.clone()))
                .collect();
        }
        self.scroll_offset = 0.0;
        self.recompute_layout();
        self.selection = self
            .visible_items()
            .iter()
            .position(item_enabled)
            .map(ActiveSelection::Item);
    }

    fn recompute_layout(&mut self) {
        let quick_count = if self.quick_bar_visible() {
            self.view.quick_actions.len()
        } else {
            0
        };
        let show_search_bar = self.search_box_visible();
        let show_breadcrumb = self.breadcrumb_visible();
        let allow_multi_column = !self.filtering();
        let spec = LayoutSpec {
            quick_count,
            show_search_bar,
            show_breadcrumb,
            search_enabled: self.view.search_enabled,
            allow_multi_column,
            work_logical: self.work_logical,
        };
        let items = self.visible_items();
        self.layout = NativeMenuLayout::compute(items, &self.palette, spec);
        self.scroll_offset = self.scroll_offset.clamp(0.0, self.layout.scroll_limit);
    }

    fn ensure_selection_visible(&mut self) {
        if !self.layout.is_scrollable() {
            return;
        }
        let Some(ActiveSelection::Item(index)) = self.selection else {
            return;
        };
        let items = self.visible_items();
        let Some(item) = items.get(index) else {
            return;
        };
        let top = self.layout.item_y(items, index);
        let bottom = top + self.layout.row_advance(item);
        let viewport = self.layout.content_rect.height;
        if top < self.scroll_offset {
            self.scroll_offset = top.clamp(0.0, self.layout.scroll_limit);
        } else if bottom > self.scroll_offset + viewport {
            self.scroll_offset = (bottom - viewport).clamp(0.0, self.layout.scroll_limit);
        }
    }

    fn level_items<'a>(&'a self, stack: &[SubmenuLevel]) -> &'a [MenuViewItem] {
        let mut current = self.view.items.as_slice();
        for level in stack {
            match current.get(level.parent_index) {
                Some(MenuViewItem::SubMenu(sub)) => current = sub.children.as_slice(),
                _ => return &[],
            }
        }
        current
    }
}

/// Computes the vertical divider X coordinate (logical px) between column `col_idx - 1` and `col_idx`.
pub fn column_divider_x(layout: &NativeMenuLayout, col_idx: usize) -> Option<f32> {
    if col_idx == 0 || col_idx >= layout.columns.len() {
        return None;
    }
    let left_col = layout.column_rect(col_idx - 1);
    Some(left_col.right() + COLUMN_GAP * 0.5)
}

fn collect_search_matches<'a>(
    items: &'a [MenuViewItem],
    terms: &[&str],
    path: &mut Vec<(&'a str, String)>,
    out: &mut Vec<FilteredRow>,
) {
    for item in items {
        match item {
            MenuViewItem::Separator => {}
            MenuViewItem::Action(action) => {
                let title = action.title.to_lowercase();
                if terms
                    .iter()
                    .all(|term| title.contains(term) || path.iter().any(|(_, p)| p.contains(term)))
                {
                    out.push(FilteredRow {
                        action: action.clone(),
                        breadcrumb: path.iter().map(|(label, _)| (*label).to_owned()).collect(),
                    });
                }
            }
            MenuViewItem::SubMenu(sub) => {
                if !sub.enabled {
                    continue;
                }
                path.push((&sub.title, sub.title.to_lowercase()));
                collect_search_matches(&sub.children, terms, path, out);
                path.pop();
            }
        }
    }
}

fn has_deferred_submenu(items: &[MenuViewItem], deferred_index: usize) -> bool {
    for item in items {
        let MenuViewItem::SubMenu(sub) = item else {
            continue;
        };
        if sub.deferred_index == Some(deferred_index)
            || has_deferred_submenu(&sub.children, deferred_index)
        {
            return true;
        }
    }
    false
}

fn attach_deferred_children(
    items: &mut [MenuViewItem],
    deferred_index: usize,
    children: &mut Option<Vec<MenuViewItem>>,
) -> bool {
    for item in items {
        let MenuViewItem::SubMenu(sub) = item else {
            continue;
        };
        if sub.deferred_index == Some(deferred_index) {
            if let Some(resolved) = children.take() {
                sub.children = resolved;
                sub.deferred_index = None;
                return true;
            }
            return false;
        }
        if attach_deferred_children(&mut sub.children, deferred_index, children) {
            return true;
        }
    }
    false
}
