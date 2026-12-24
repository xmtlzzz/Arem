use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use arem_core::{
    MenuContext, NativeMenuItem, ResolvedAction, ResolvedEntry, ResolvedMenu, ResolvedOrigin,
    ResolvedSubMenu, UiLocale, eval::Evaluation,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, MoveDown, MovePageDown, MovePageUp, MoveUp,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::Text;
use crate::icon_cache::{self, menu_icon};
use crate::menu_layout::{COLUMN_GAP, MenuLayout, Navigation, edge_step, entry_enabled};
use crate::theme::{ParsedTheme, semantic_icon};
use arem_runtime::native_bridge::ShellResolution;
use arem_runtime::settings::{MAX_SUBMENU_DELAY_MS, Settings};
use arem_runtime::ticket::MenuActivation;

pub(crate) struct SubmenuRequest {
    pub model: Rc<MenuModel>,
    pub path: Vec<usize>,
    pub row_y: f32,
    pub column: Option<(f32, f32)>,
    pub focus: bool,
}

pub(crate) enum SubmenuEvent {
    Back,
    Cascade(Option<SubmenuRequest>),
}

type ActivationHandler = dyn Fn(MenuActivation, &mut Window, &mut App);
type CascadeHandler = dyn Fn(Option<SubmenuRequest>, &mut App);
type SubmenuHandler = dyn Fn(SubmenuEvent, &mut App);

pub(crate) enum SurfaceMode {
    Preview,
    Popup(Rc<CascadeHandler>),
    Submenu(Rc<SubmenuHandler>, f32),
}

impl SurfaceMode {
    fn is_preview(&self) -> bool {
        matches!(self, Self::Preview)
    }
}

const PANEL_PADDING: f32 = 5.0;
const PANEL_INSET: f32 = PANEL_PADDING;
const QUICK_ACTION_HEIGHT: f32 = 29.0;
const QUICK_ACTION_GAP: f32 = 2.0;
const QUICK_BAR_PADDING: f32 = 4.0;
const QUICK_BAR_MARGIN: f32 = 3.0;
const SEARCH_BAR_HEIGHT: f32 = 28.0;
const BREADCRUMB_HEIGHT: f32 = 20.0;
const BREADCRUMB_MARGIN: f32 = 2.0;
const SUBMENU_COLLAPSE_DELAY: Duration = Duration::from_millis(110);
const SEARCH_FETCH_DELAY: Duration = Duration::from_millis(120);
const SEARCH_REFRESH_INTERVAL: Duration = Duration::from_millis(48);

// Match the same breadcrumb labels as filter_flat. Search all eligible
// branches eventually, but try likely matches before unrelated extensions.
fn search_branches(entries: &[ResolvedEntry], query: &str) -> Vec<usize> {
    fn visit(
        entries: &[ResolvedEntry],
        terms: &[&str],
        matched: bool,
        order: &mut [Vec<usize>; 2],
    ) {
        for entry in entries {
            let ResolvedEntry::SubMenu(menu) = entry else {
                continue;
            };
            if !menu.enabled {
                continue;
            }
            let label = menu.title.to_lowercase();
            let matched = matched || terms.iter().any(|term| label.contains(term));
            if let Some(index) = menu.deferred_index {
                order[usize::from(!matched)].push(index);
            } else {
                visit(&menu.children, terms, matched, order);
            }
        }
    }
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut order = Default::default();
    visit(entries, &terms, false, &mut order);
    order.into_iter().flatten().collect()
}

fn panel_inset(preview: bool) -> f32 {
    PANEL_INSET + if preview { 1.0 } else { 0.0 }
}

fn breadcrumb_height(font_size: f32) -> f32 {
    let font_size = if font_size.is_finite() {
        font_size
    } else {
        14.0
    };
    BREADCRUMB_HEIGHT.max((font_size + 8.0).ceil())
}

fn search_bar_height(font_size: f32) -> f32 {
    let font_size = if font_size.is_finite() {
        font_size
    } else {
        14.0
    };
    SEARCH_BAR_HEIGHT.max((font_size + 14.0).ceil())
}

#[derive(PartialEq)]
pub(crate) struct MenuModel {
    pub menu: ResolvedMenu,
    pub branches: Option<Rc<crate::branches::Branches>>,
    pub work_size: Option<(f32, f32)>,
    pub theme: ParsedTheme,
    icon_pack: Option<icon_cache::IconPack>,
    pub locale: UiLocale,
    subtitles: BTreeMap<String, String>,
    shortcuts: BTreeMap<u32, String>,
    custom_submenus: BTreeSet<String>,
}

impl MenuModel {
    /// Apply the same local command fallbacks to live menus and captured previews.
    /// Keep the original Shell snapshot intact for inspection and rule matching.
    pub fn from_shell(settings: &Settings, context: &MenuContext) -> Self {
        let mut model = Self::new(settings, context);
        arem_runtime::notepad::resolve_editor(context, &mut model.menu);
        model
    }

    pub fn new(settings: &Settings, context: &MenuContext) -> Self {
        fn collect_shortcuts(items: &[NativeMenuItem], out: &mut BTreeMap<u32, String>) {
            for item in items {
                if let Some((_, shortcut)) = item.raw_title.split_once('\t') {
                    out.insert(item.command_id, shortcut.trim().to_owned());
                }
                collect_shortcuts(&item.children, out);
            }
        }

        let mut shortcuts = BTreeMap::new();
        collect_shortcuts(&context.native_items, &mut shortcuts);
        let ShellResolution {
            menu,
            custom_submenus,
            clipboard,
        } = arem_runtime::native_bridge::resolve_shell(settings, context);
        let evaluation = Evaluation::new(context);
        let theme = ParsedTheme::new(&settings.core.theme, &settings.appearance);
        Self {
            menu,
            branches: None,
            work_size: None,
            theme,
            icon_pack: icon_cache::IconPack::new(&settings.appearance, theme),
            locale: settings.core.behavior.locale,
            subtitles: settings
                .subtitles
                .iter()
                .map(|(id, text)| {
                    (
                        id.clone(),
                        evaluation.expand_template(text, clipboard.as_deref()),
                    )
                })
                .collect(),
            shortcuts,
            custom_submenus,
        }
    }

    pub fn empty(theme: ParsedTheme, locale: UiLocale) -> Self {
        Self {
            menu: ResolvedMenu::default(),
            icon_pack: None,
            branches: None,
            work_size: None,
            theme,
            locale,
            subtitles: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            custom_submenus: BTreeSet::new(),
        }
    }

    fn pack_icon(&self, key: Option<&str>, window: &mut Window, cx: &mut App) -> Option<Img> {
        let pack = self.icon_pack.as_ref()?;
        if icon_cache::automatic_icon(key) {
            return None;
        }
        pack.icon(key?, window, cx)
    }

    fn subtitle(&self, action: &ResolvedAction) -> Option<&str> {
        match &action.origin {
            ResolvedOrigin::Custom { rule_id, .. } => self.subtitles.get(rule_id),
            ResolvedOrigin::Native { command_id, .. } => self.shortcuts.get(command_id),
        }
        .map(String::as_str)
        .filter(|label| !label.is_empty())
    }

    fn text_width(text: &str, font_size: f32) -> f32 {
        text.chars()
            .map(|ch| if ch.is_ascii() { 0.55 } else { 1.0 })
            .sum::<f32>()
            * font_size
    }

    fn entries_width(&self, entries: &[ResolvedEntry]) -> f32 {
        entries
            .iter()
            .map(|entry| match entry {
                ResolvedEntry::Separator => 0.0,
                ResolvedEntry::SubMenu(menu) => {
                    60.0 + self.theme.icon_size
                        + Self::text_width(&menu.title, self.theme.font_size)
                }
                ResolvedEntry::Action(action) => {
                    let subtitle = self.subtitle(action).map_or(0.0, |label| {
                        12.0 + Self::text_width(label, (self.theme.font_size - 2.0).max(9.0))
                    });
                    40.0 + self.theme.icon_size
                        + subtitle
                        + Self::text_width(&action.title, self.theme.font_size)
                }
            })
            .fold(0.0, f32::max)
    }

    pub fn preferred_width(&self) -> f32 {
        let quick_width = self.menu.quick_actions.len().min(6) as f32 * 32.0 + 12.0;
        self.entries_width(&self.menu.entries)
            .max(quick_width)
            .clamp(self.theme.min_width, self.theme.max_width)
    }

    fn quick_bar_height(&self) -> f32 {
        let rows = self.menu.quick_actions.len().div_ceil(6);
        if rows == 0 {
            return 0.;
        }
        rows as f32 * QUICK_ACTION_HEIGHT
            + (rows - 1) as f32 * QUICK_ACTION_GAP
            + QUICK_BAR_PADDING
            + QUICK_BAR_MARGIN
            + 1.0
    }

    pub fn root_layout(&self, work: Option<(f32, f32)>) -> MenuLayout {
        let minimum = if self.menu.search_enabled { 108.0 } else { 0.0 };
        MenuLayout::fit(
            &self.menu.entries,
            self.preferred_width(),
            2.0 * panel_inset(work.is_none()) + self.quick_bar_height(),
            minimum,
            self.theme.item_height + self.theme.row_gap,
            self.theme.font_size,
            work,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Root,
    Child,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor {
    pane: Pane,
    index: usize,
}

struct SearchOrigin {
    cursor: Option<Cursor>,
    scroll: ScrollHandle,
}

impl SearchOrigin {
    fn capture(cursor: Option<Cursor>, root: &mut ScrollHandle) -> Self {
        // Filtering mounts a separate, single-column list. Never leave a
        // pending scroll_to_item for that list on the original handle.
        let scroll = std::mem::take(root);
        root.set_offset(scroll.offset());
        if let Some(cursor) = cursor {
            root.scroll_to_item(cursor.index);
        }
        Self { cursor, scroll }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    Open(usize),
    Row(usize),
    QuickBar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExpandTrigger {
    Hover,
    Keyboard,
}

impl HoverTarget {
    fn delay(
        self,
        current: Option<usize>,
        configured_ms: u32,
        trigger: ExpandTrigger,
    ) -> Option<Duration> {
        if trigger == ExpandTrigger::Keyboard {
            return Some(Duration::ZERO);
        }
        match self {
            Self::Open(i) => (current != Some(i)).then_some(Duration::from_millis(u64::from(
                configured_ms.min(MAX_SUBMENU_DELAY_MS),
            ))),
            Self::Row(_) | Self::QuickBar => current.map(|_| SUBMENU_COLLAPSE_DELAY),
        }
    }

    fn cancels_fetch(self, waiting: Option<(usize, bool)>) -> bool {
        matches!(self, Self::Open(index) if waiting == Some((index, false)))
    }
}

fn cancels_pending(target: HoverTarget, pending: Option<HoverTarget>) -> bool {
    pending == Some(target)
}

pub(crate) struct ContextMenuSurface {
    model: Rc<MenuModel>,
    mode: SurfaceMode,
    focus: FocusHandle,
    search: Entity<InputState>,
    search_origin: Option<SearchOrigin>,
    query: String,
    results: Vec<ResolvedEntry>,
    search_fetch: Option<Task<()>>,
    search_refresh: Option<Task<()>>,
    branch: Vec<usize>,
    open_child: Option<usize>,
    pending_hover: Option<(HoverTarget, Task<()>)>,
    edge_scroll: Option<(bool, Task<()>)>,
    waiting: Option<(usize, bool)>,
    cursor: Option<Cursor>,
    root_scroll: ScrollHandle,
    column_bounds: Vec<ScrollHandle>,
    child_scroll: ScrollHandle,
    on_activation: Rc<ActivationHandler>,
    _search_subscription: Subscription,
}

impl ContextMenuSurface {
    pub fn new(
        model: MenuModel,
        mode: SurfaceMode,
        on_activation: impl Fn(MenuActivation, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder(Text::SearchMenu.get(model.locale)));
        let subscription =
            cx.subscribe_in(&search, window, |this, search, event, _, cx| match event {
                InputEvent::Change => {
                    let value = search.read(cx).value().to_string();
                    if value != this.query {
                        this.set_query(value, cx);
                    }
                }
                InputEvent::Blur if this.query.is_empty() && this.branch.is_empty() => {
                    this.finish_search(cx);
                }
                _ => {}
            });
        Self {
            model: Rc::new(model),
            mode,
            focus: cx.focus_handle(),
            search,
            search_origin: None,
            query: String::new(),
            results: Vec::new(),
            search_fetch: None,
            search_refresh: None,
            branch: Vec::new(),
            open_child: None,
            pending_hover: None,
            edge_scroll: None,
            waiting: None,
            cursor: None,
            root_scroll: ScrollHandle::new(),
            column_bounds: Default::default(),
            child_scroll: ScrollHandle::new(),
            on_activation: Rc::new(on_activation),
            _search_subscription: subscription,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn preferred_size(&self) -> (f32, f32) {
        self.model.root_layout(self.model.work_size).size
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_enabled() {
            self.close_submenu(cx);
            self.edge_scroll = None;
            if self.search_origin.is_none() {
                self.search_origin =
                    Some(SearchOrigin::capture(self.cursor, &mut self.root_scroll));
            }
            self.search.read(cx).focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    fn finish_search(&mut self, cx: &mut Context<Self>) {
        let Some(origin) = self.search_origin.take() else {
            return;
        };
        self.edge_scroll = None;
        self.pending_hover = None;
        self.stop_search_fetch();
        self.query.clear();
        self.results.clear();
        self.root_scroll = origin.scroll;
        self.cursor = origin.cursor;
        cx.notify();
    }

    pub fn replace_model(
        &mut self,
        model: MenuModel,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !reset && *self.model == model {
            return;
        }
        let reset_navigation = reset || self.model.menu != model.menu;
        if self.model.locale != model.locale {
            self.search.update(cx, |search, cx| {
                search.set_placeholder(Text::SearchMenu.get(model.locale), window, cx);
            });
        }
        self.model = Rc::new(model);
        if reset || !self.model.menu.search_enabled {
            self.search_origin = None;
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.query.clear();
        }
        if reset_navigation {
            if let Some(origin) = &mut self.search_origin {
                origin.cursor = None;
                origin.scroll = ScrollHandle::new();
            }
            self.set_query(self.query.clone(), cx);
        }
        cx.notify();
    }

    pub fn reset_popup(
        &mut self,
        model: MenuModel,
        mode: SurfaceMode,
        on_activation: impl Fn(MenuActivation, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_hover = None;
        self.edge_scroll = None;
        self.waiting = None;
        self.branch.clear();
        self.column_bounds.clear();
        self.child_scroll = ScrollHandle::new();
        self.mode = mode;
        self.on_activation = Rc::new(on_activation);
        self.replace_model(model, true, window, cx);
        self.focus(window, cx);
    }

    pub fn reset_submenu(
        &mut self,
        request: SubmenuRequest,
        side_width: f32,
        on_submenu: Rc<SubmenuHandler>,
        on_activation: impl Fn(MenuActivation, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (f32, f32) {
        self.model = request.model;
        self.edge_scroll = None;
        self.pending_hover = None;
        self.mode = SurfaceMode::Submenu(on_submenu, side_width);
        self.branch = request.path;
        self.open_child = None;
        self.column_bounds.clear();
        self.on_activation = Rc::new(on_activation);
        self.child_scroll = ScrollHandle::new();
        self.cursor = if request.focus {
            self.first_enabled(Pane::Child)
        } else {
            None
        };
        self.focus(window, cx);
        cx.notify();
        self.submenu_size()
    }

    fn search_enabled(&self) -> bool {
        !matches!(self.mode, SurfaceMode::Submenu(..)) && self.model.menu.search_enabled
    }

    fn filtering(&self) -> bool {
        self.search_enabled() && !self.query.trim().is_empty()
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.edge_scroll = None;
        self.stop_search_fetch();
        self.close_submenu(cx);
        self.query = query;
        self.root_scroll = ScrollHandle::new();
        self.cursor = None;
        self.results.clear();
        if self.filtering() {
            self.refresh_results();
            if self.model.branches.as_ref().is_some_and(|b| b.can_search()) {
                let timer = cx.background_executor().timer(SEARCH_FETCH_DELAY);
                self.search_fetch = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| {
                        this.search_fetch = None;
                        if this.filtering()
                            && let Some(source) = &this.model.branches
                            && source.plan(search_branches(&this.model.menu.entries, &this.query))
                        {
                            this.fetch_next(cx);
                        }
                        if this.results.is_empty() && !this.searching() {
                            cx.notify();
                        }
                    });
                }));
            }
        }
        cx.notify();
    }

    fn stop_search_fetch(&mut self) {
        self.search_fetch = None;
        if let Some(source) = &self.model.branches {
            source.clear();
        }
        self.resolve_branches();
    }

    fn searching(&self) -> bool {
        self.search_fetch.is_some() || self.model.branches.as_ref().is_some_and(|b| b.pending())
    }

    fn refresh_results(&mut self) -> bool {
        // A deferred branch can insert results above the keyboard selection.
        // Keep the same command selected when it is still present.
        let results = self.model.menu.filter_flat(&self.query);
        let selected = self.cursor.and_then(|cursor| {
            let ResolvedEntry::Action(previous) = self.results.get(cursor.index)? else {
                return None;
            };
            results.iter().position(|item| {
                item.enabled && item.id == previous.id && item.origin == previous.origin
            })
        });
        let results: Vec<_> = results.into_iter().map(ResolvedEntry::Action).collect();
        if self.results == results {
            return false;
        }
        self.results = results;
        let previous = self.cursor;
        self.cursor = selected
            .map(|index| Cursor {
                pane: Pane::Root,
                index,
            })
            .or_else(|| self.first_enabled(Pane::Root));
        if let Some(cursor) = self.cursor
            && self.cursor != previous
        {
            self.root_scroll.scroll_to_item(cursor.index);
        }
        true
    }

    fn set_branch(&mut self, branch: Vec<usize>, cx: &mut Context<Self>) {
        self.cancel_waiting();
        self.pending_hover = None;
        self.branch = branch;
        self.child_scroll = ScrollHandle::new();

        cx.notify();
    }

    fn open_index(&self) -> Option<usize> {
        if matches!(self.mode, SurfaceMode::Submenu(..)) {
            self.open_child
        } else {
            self.branch.first().copied()
        }
    }

    pub fn close_submenu(&mut self, cx: &mut Context<Self>) {
        self.pending_hover = None;
        if let SurfaceMode::Submenu(handler, _) = &self.mode {
            if self.open_child.take().is_some() {
                handler(SubmenuEvent::Cascade(None), cx);
                cx.notify();
            }
            return;
        }
        let Some(&index) = self.branch.first() else {
            return;
        };
        if self.cursor.is_some_and(|cursor| cursor.pane == Pane::Child) {
            self.cursor = Some(Cursor {
                pane: Pane::Root,
                index,
            });
        }
        self.set_branch(Vec::new(), cx);
        if let SurfaceMode::Popup(on_cascade) = &self.mode {
            on_cascade(None, cx);
        }
    }

    fn submenu_path(&self) -> impl Iterator<Item = &ResolvedSubMenu> {
        self.branch
            .iter()
            .scan(self.model.menu.entries.as_slice(), |entries, &index| {
                let ResolvedEntry::SubMenu(menu) = entries.get(index)? else {
                    return None;
                };
                *entries = &menu.children;
                Some(menu)
            })
    }

    fn submenu_size(&self) -> (f32, f32) {
        self.submenu_layout().size
    }

    fn submenu_layout(&self) -> MenuLayout {
        let theme = self.model.theme;
        // Don't add columns that would cover the row opening this cascade.
        let work = self.model.work_size.map(|(width, height)| match self.mode {
            SurfaceMode::Submenu(_, side_width) => (width.min(side_width), height),
            _ => (width, height),
        });
        let entries = self.entries(Pane::Child);
        let breadcrumb = Text::ParentMenu.get(self.model.locale);
        let header_width = 54.0
            + MenuModel::text_width(breadcrumb, 12.0)
            + self
                .submenu_path()
                .map(|menu| 10.0 + MenuModel::text_width(&menu.title, 12.0))
                .sum::<f32>();
        MenuLayout::fit(
            entries,
            self.model
                .entries_width(entries)
                .max(header_width)
                .clamp(theme.min_width, theme.max_width),
            2.0 * panel_inset(self.mode.is_preview())
                + breadcrumb_height(theme.font_size)
                + BREADCRUMB_MARGIN,
            0.,
            theme.item_height + theme.row_gap,
            theme.font_size,
            work,
        )
    }

    fn entries(&self, pane: Pane) -> &[ResolvedEntry] {
        match pane {
            Pane::Root if self.filtering() => &self.results,
            Pane::Root => &self.model.menu.entries,
            Pane::Child => self
                .submenu_path()
                .last()
                .map_or(&[], |menu| menu.children.as_slice()),
        }
    }

    fn first_enabled(&self, pane: Pane) -> Option<Cursor> {
        self.entries(pane)
            .iter()
            .position(entry_enabled)
            .map(|index| Cursor { pane, index })
    }

    fn visible_pane(&self) -> Pane {
        if matches!(self.mode, SurfaceMode::Submenu(..)) {
            Pane::Child
        } else {
            Pane::Root
        }
    }

    fn pane_layout(&self, pane: Pane) -> MenuLayout {
        match pane {
            Pane::Root => {
                let mut layout = self.model.root_layout(self.model.work_size);
                if self.search_origin.is_some() || self.filtering() {
                    layout.columns.clear();
                }
                layout
            }
            Pane::Child => self.submenu_layout(),
        }
    }

    fn cancel_pointer_navigation(&mut self) {
        self.pending_hover = None;
        self.edge_scroll = None;
    }

    fn move_cursor(&mut self, key: Navigation, cx: &mut Context<Self>) -> bool {
        self.cancel_pointer_navigation();
        let pane = self
            .cursor
            .map_or_else(|| self.visible_pane(), |cursor| cursor.pane);
        let layout = self.pane_layout(pane);
        let Some(index) = layout.navigate(
            self.entries(pane),
            self.cursor.map(|cursor| cursor.index),
            key,
            self.scroll(pane).bounds().size.height.as_f32(),
        ) else {
            return false;
        };
        self.cursor = Some(Cursor { pane, index });
        if layout.columns.is_empty() {
            self.scroll(pane).scroll_to_item(index);
        }
        if pane == self.visible_pane() && self.open_index() != Some(index) {
            self.close_submenu(cx);
        }
        true
    }

    fn scroll(&self, pane: Pane) -> &ScrollHandle {
        match pane {
            Pane::Root => &self.root_scroll,
            Pane::Child => &self.child_scroll,
        }
    }

    fn next_edge_offset(&self, pane: Pane, window: &Window) -> Option<(bool, f32)> {
        let scroll = self.scroll(pane);
        let bounds = scroll.bounds();
        let point = window.mouse_position();
        if !window.is_window_hovered() || !bounds.contains(&point) {
            return None;
        }
        let offset = -scroll.offset().y.as_f32();
        let next = edge_step(
            (point.y - bounds.top()).as_f32(),
            bounds.size.height.as_f32(),
            offset,
            scroll.max_offset().y.as_f32(),
        )?;
        Some((next > offset, next))
    }

    fn begin_edge_scroll(&mut self, pane: Pane, window: &Window, cx: &Context<Self>) {
        let Some((down, _)) = self.next_edge_offset(pane, window) else {
            self.edge_scroll = None;
            return;
        };
        if self
            .edge_scroll
            .as_ref()
            .is_some_and(|(active, _)| *active == down)
        {
            return;
        }
        let executor = cx.background_executor().clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            executor.timer(Duration::from_millis(190)).await;
            loop {
                let keep_scrolling = cx
                    .update(|window, cx| {
                        this.update(cx, |this, cx| {
                            let Some((_, offset)) = this
                                .next_edge_offset(pane, window)
                                .filter(|(direction, _)| *direction == down)
                            else {
                                this.edge_scroll = None;
                                return false;
                            };
                            this.pending_hover = None;
                            if pane == this.visible_pane() && this.open_index().is_some() {
                                this.close_submenu(cx);
                            }
                            this.scroll(pane).set_offset(point(px(0.), px(-offset)));
                            this.cursor = None;
                            cx.notify();
                            true
                        })
                        .unwrap_or(false)
                    })
                    .unwrap_or(false);
                if !keep_scrolling {
                    break;
                }
                executor.timer(Duration::from_millis(28)).await;
            }
        });
        self.edge_scroll = Some((down, task));
    }

    fn cancel_waiting(&mut self) {
        if self.waiting.take().is_some()
            && let Some(source) = &self.model.branches
        {
            source.clear();
        }
    }

    fn resolve_branches(&mut self) -> bool {
        self.search_refresh = None;
        let Some(mut model) = self
            .model
            .branches
            .as_ref()
            .and_then(|b| b.resolve_changes())
        else {
            return false;
        };
        model.work_size = self.model.work_size;
        model.branches = self.model.branches.clone();
        self.model = Rc::new(model);
        true
    }

    fn update_search(&mut self, cx: &mut Context<Self>) {
        if self.resolve_branches() && self.filtering() && self.refresh_results() {
            cx.notify();
        }
    }

    fn fetch_next(&self, cx: &Context<Self>) {
        let Some(source) = self.model.branches.clone() else {
            return;
        };
        let Some((index, receiver)) = source.next() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let reply = receiver.recv().await;
            let _ = this.update(cx, |this, cx| {
                if !this
                    .model
                    .branches
                    .as_ref()
                    .is_some_and(|active| Rc::ptr_eq(active, &source))
                {
                    return;
                }
                let Ok(items) = reply else {
                    source.close();
                    this.close_submenu(cx);
                    cx.notify();
                    return;
                };
                if !source.merge(index, items) {
                    return;
                }
                this.fetch_next(cx);
                if source.pending() {
                    // Grouped menus need a single rebuild once complete. Search
                    // also flushes periodically so a slow extension can't hold
                    // back earlier matches.
                    if this.filtering() && this.search_refresh.is_none() {
                        let timer = cx.background_executor().timer(SEARCH_REFRESH_INTERVAL);
                        this.search_refresh = Some(cx.spawn(async move |this, cx| {
                            timer.await;
                            let _ = this.update(cx, |this, cx| this.update_search(cx));
                        }));
                    }
                    return;
                }
                this.update_search(cx);
                if this.filtering() && this.results.is_empty() && !this.searching() {
                    cx.notify();
                }
                if let Some((index, focus)) = this.waiting.take()
                    && this.branch.first() == Some(&index)
                    && let SurfaceMode::Popup(on_cascade) = &this.mode
                {
                    on_cascade(Some(this.submenu_request(index, focus)), cx);
                }
            });
        })
        .detach();
    }

    fn enter_submenu(&mut self, cursor: Cursor, select_child: bool, cx: &mut Context<Self>) {
        // A different group may have been abandoned after receiving only
        // some of its children. Its cached results are usable immediately.
        self.resolve_branches();
        let Some(ResolvedEntry::SubMenu(menu)) = self.entries(cursor.pane).get(cursor.index) else {
            return;
        };
        if !menu.enabled {
            return;
        }
        let mut indices = Vec::new();
        if cursor.pane == Pane::Root && self.model.branches.is_some() {
            crate::branches::collect(menu, &mut indices);
        }
        self.pending_hover = None;
        if cursor.pane == Pane::Root {
            let changed = self.branch.first() != Some(&cursor.index);
            if changed {
                self.set_branch(vec![cursor.index], cx);
            }
            if let SurfaceMode::Popup(on_cascade) = &self.mode {
                if let Some(source) = &self.model.branches
                    && source.plan(indices)
                {
                    self.fetch_next(cx);
                    if source.pending() {
                        self.waiting = Some((cursor.index, select_child));
                    } else {
                        self.branch.clear();
                    }
                    if changed {
                        on_cascade(None, cx);
                    }
                    return;
                }
                if changed || select_child {
                    on_cascade(Some(self.submenu_request(cursor.index, select_child)), cx);
                }
                return;
            }
        } else if let SurfaceMode::Submenu(handler, _) = &self.mode {
            if self.open_child != Some(cursor.index) || select_child {
                self.open_child = Some(cursor.index);
                handler(
                    SubmenuEvent::Cascade(Some(self.submenu_request(cursor.index, select_child))),
                    cx,
                );
                cx.notify();
            }
            return;
        } else {
            let mut branch = self.branch.clone();
            branch.push(cursor.index);
            self.set_branch(branch, cx);
        }
        if select_child {
            self.cursor = self.first_enabled(Pane::Child);
        }
    }

    fn trigger_bounds(&self, layout: &MenuLayout, index: usize) -> Option<Bounds<Pixels>> {
        if let Some(column) = layout.column_index(index) {
            let local_index = index - layout.columns[column].start;
            return self.column_bounds.get(column)?.bounds_for_item(local_index);
        }
        let scroll = self.scroll(self.visible_pane());
        let mut row = scroll.bounds_for_item(index)?;
        row.origin += scroll.offset();
        Some(row.intersect(&scroll.bounds()))
    }

    fn submenu_request(&self, index: usize, focus: bool) -> SubmenuRequest {
        let pane = self.visible_pane();
        let layout = self.pane_layout(pane);
        let bounds = self.trigger_bounds(&layout, index);
        let row_y = bounds.map_or_else(
            || {
                PANEL_INSET
                    + if pane == Pane::Root {
                        self.model.quick_bar_height()
                    } else {
                        breadcrumb_height(self.model.theme.font_size) + BREADCRUMB_MARGIN
                    }
                    + layout.item_y(self.entries(pane), index)
            },
            |row| row.top().as_f32(),
        );
        let column = layout.column_index(index).map(|column| {
            if let Some(row) = bounds {
                (
                    row.left().as_f32() - PANEL_INSET,
                    row.right().as_f32() + PANEL_INSET,
                )
            } else {
                // Keyboard activation can arrive before the first layout pass.
                let stride =
                    (layout.size.0 - 2. * PANEL_INSET + COLUMN_GAP) / layout.columns.len() as f32;
                let left = column as f32 * stride;
                (left, left + stride - COLUMN_GAP + 2. * PANEL_INSET)
            }
        });
        SubmenuRequest {
            model: self.model.clone(),
            path: if pane == Pane::Root {
                vec![index]
            } else {
                self.branch.iter().copied().chain([index]).collect()
            },
            row_y,
            column,
            focus,
        }
    }

    fn hover_target(
        &mut self,
        target: HoverTarget,
        hovered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            // The native fetch may outlive this hover. Keep its cache update,
            // but don't let a late reply open an abandoned branch or cancel
            // the next row's timer. Explicit click and key requests survive.
            if target.cancels_fetch(self.waiting) {
                self.cancel_waiting();
                self.branch.clear();
                cx.notify();
            }
            if cancels_pending(
                target,
                self.pending_hover.as_ref().map(|(pending, _)| *pending),
            ) {
                self.pending_hover = None;
            }
            return;
        }
        self.pending_hover = None;
        let Some(delay) = target.delay(
            self.open_index(),
            self.model.theme.submenu_delay_ms,
            ExpandTrigger::Hover,
        ) else {
            return;
        };
        let timer = cx.background_executor().timer(delay);
        let task = cx.spawn_in(window, async move |this, cx| {
            timer.await;
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if !this
                        .pending_hover
                        .as_ref()
                        .is_some_and(|(pending, _)| *pending == target)
                    {
                        return;
                    }
                    this.pending_hover = None;
                    if !window.is_window_hovered() {
                        return;
                    }
                    match target {
                        HoverTarget::Open(index) => {
                            let pane = this.visible_pane();
                            if (this.edge_scroll.is_none()
                                || this.next_edge_offset(pane, window).is_none())
                                && this
                                    .trigger_bounds(&this.pane_layout(pane), index)
                                    .is_some_and(|bounds| bounds.contains(&window.mouse_position()))
                            {
                                this.enter_submenu(Cursor { pane, index }, false, cx);
                            }
                        }
                        HoverTarget::Row(_) | HoverTarget::QuickBar => this.close_submenu(cx),
                    }
                });
            });
        });
        self.pending_hover = Some((target, task));
    }

    fn expand_immediately(&mut self, cursor: Cursor, select_child: bool, cx: &mut Context<Self>) {
        self.cancel_pointer_navigation();
        // Keyboard activation bypasses the pointer hover timer entirely.
        debug_assert_eq!(
            HoverTarget::Open(cursor.index).delay(
                self.open_index(),
                self.model.theme.submenu_delay_ms,
                ExpandTrigger::Keyboard,
            ),
            Some(Duration::ZERO)
        );
        self.enter_submenu(cursor, select_child, cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.cancel_pointer_navigation();
        if let SurfaceMode::Submenu(handler, _) = &self.mode {
            if self.open_child.is_some() {
                self.close_submenu(cx);
            } else {
                handler(SubmenuEvent::Back, cx);
            }
            return;
        }
        let mut branch = self.branch.clone();
        if let Some(index) = branch.pop() {
            let pane = if branch.is_empty() {
                self.close_submenu(cx);
                Pane::Root
            } else {
                self.set_branch(branch, cx);
                Pane::Child
            };
            self.cursor = Some(Cursor { pane, index });
            if self.pane_layout(pane).columns.is_empty() {
                self.scroll(pane).scroll_to_item(index);
            }
        }
    }

    fn activate(&mut self, cursor: Cursor, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pointer_navigation();
        match self.entries(cursor.pane).get(cursor.index) {
            Some(ResolvedEntry::Action(action)) if action.enabled => {
                (self.on_activation)(
                    MenuActivation::from_origin(&action.origin, &action.title),
                    window,
                    cx,
                );
            }
            Some(ResolvedEntry::SubMenu(_)) => self.expand_immediately(cursor, true, cx),
            _ => {}
        }
    }

    fn activate_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cursor) = self
            .cursor
            .or_else(|| self.first_enabled(self.visible_pane()))
        {
            self.activate(cursor, window, cx);
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.branch.is_empty() {
            self.back(cx);
            cx.notify();
            return;
        }
        if self.search_origin.is_some() {
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.finish_search(cx);
            self.focus(window, cx);
            cx.notify();
            return;
        }
        (self.on_activation)(MenuActivation::Dismissed, window, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let input_focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let cursor = self
            .cursor
            .or_else(|| self.first_enabled(self.visible_pane()));
        match key.key.as_str() {
            "escape" => self.dismiss(window, cx),
            "up" | "down" => {
                self.move_cursor(Navigation::Step(key.key == "down"), cx);
            }
            "home" | "end" if !input_focused => {
                self.move_cursor(Navigation::Edge(key.key == "end"), cx);
            }
            "pageup" | "pagedown" => {
                self.move_cursor(Navigation::Page(key.key == "pagedown"), cx);
            }
            "right" if !input_focused => {
                self.cancel_pointer_navigation();
                if let Some(cursor) = cursor
                    && matches!(
                        self.entries(cursor.pane).get(cursor.index),
                        Some(ResolvedEntry::SubMenu(_))
                    )
                {
                    self.expand_immediately(cursor, true, cx);
                } else {
                    self.move_cursor(Navigation::Column(true), cx);
                }
            }
            "left" if !input_focused => {
                if !self.move_cursor(Navigation::Column(false), cx) {
                    if self.branch.is_empty() {
                        return;
                    }
                    self.back(cx);
                }
            }
            "enter" if input_focused || self.focus.is_focused(window) => {
                self.activate_current(window, cx)
            }
            "f" if key.modifiers.control && self.search_enabled() => self.focus_search(window, cx),
            _ if self.search_enabled()
                && !input_focused
                && !key.modifiers.control
                && !key.modifiers.platform
                && !key.modifiers.alt =>
            {
                let Some(typed) = key
                    .key_char
                    .as_deref()
                    .or_else(|| (key.key.chars().count() == 1).then_some(key.key.as_str()))
                    .filter(|value| !value.is_empty() && !value.chars().any(char::is_control))
                else {
                    return;
                };
                let mut query = self.query.clone();
                query.push_str(typed);
                self.focus_search(window, cx);
                self.search
                    .update(cx, |search, cx| search.set_value(query.clone(), window, cx));
                self.set_query(query, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn quick_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = self.model.theme;
        let mut bar = div()
            .id("menu-quick-bar")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(QUICK_ACTION_GAP))
            .pb(px(QUICK_BAR_PADDING))
            .mb(px(QUICK_BAR_MARGIN))
            .border_b_1()
            .border_color(theme.border)
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.hover_target(HoverTarget::QuickBar, *hovered, window, cx);
            }));
        for (row, actions) in self.model.menu.quick_actions.chunks(6).enumerate() {
            let mut controls = div().flex().items_center().gap(px(QUICK_ACTION_GAP));
            for (index, action) in actions.iter().enumerate() {
                let title: SharedString = action.title.clone().into();
                let label = if action.enabled {
                    title.clone()
                } else {
                    format!("{title} · {}", Text::Unavailable.get(self.model.locale)).into()
                };
                let activation = action.origin.clone();
                let style = ButtonCustomVariant::new(cx)
                    .color(transparent_black())
                    .foreground(theme.accent)
                    .hover_foreground(theme.accent)
                    .hover(theme.hover)
                    .active(theme.hover)
                    .shadow(false);
                let mut button = Button::new(("quick-action", row * 6 + index))
                    .small()
                    .compact()
                    .flex_1()
                    .min_w_0()
                    .h(px(QUICK_ACTION_HEIGHT))
                    .custom(style)
                    .accessibility_label(title.clone())
                    .tooltip(label)
                    .disabled(!action.enabled);
                let image = self
                    .model
                    .pack_icon(action.icon.as_deref(), window, cx)
                    .or_else(|| {
                        icon_cache::launch_icon(
                            activation.as_ref()?,
                            action.icon.as_deref(),
                            window,
                            cx,
                        )
                        .map(menu_icon)
                    });
                button = if let Some(image) = image {
                    button.child(
                        image
                            .size(px(theme.icon_size))
                            .when(!action.enabled, |image| image.opacity(0.5)),
                    )
                } else {
                    button.icon(
                        Icon::new(semantic_icon(action.icon.as_deref()))
                            .size(px(theme.icon_size))
                            .text_color(if action.enabled {
                                theme.accent
                            } else {
                                theme.muted.opacity(0.5)
                            }),
                    )
                };
                if let Some(origin) = activation.filter(|_| action.enabled) {
                    button = button.on_click(cx.listener(move |this, _, window, cx| {
                        (this.on_activation)(
                            MenuActivation::from_origin(&origin, &title),
                            window,
                            cx,
                        );
                    }));
                }
                controls = controls.child(button);
            }
            bar = bar.child(controls);
        }
        bar
    }

    fn breadcrumbs(&self, cx: &Context<Self>) -> impl IntoElement {
        let labels: Vec<_> = self
            .submenu_path()
            .map(|menu| menu.title.as_str())
            .collect();
        let theme = self.model.theme;
        div()
            .id("submenu-back")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(breadcrumb_height(theme.font_size)))
            .mb(px(BREADCRUMB_MARGIN))
            .rounded(px(5.))
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover))
            .text_color(theme.accent)
            .text_xs()
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus(window, cx);
                this.back(cx);
            }))
            .child(Icon::new(IconName::ChevronLeft).size(px(14.)))
            .child(
                div()
                    .flex_shrink_0()
                    .child(Text::ParentMenu.get(self.model.locale)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted)
                    .child(labels.join(" › ")),
            )
    }

    fn pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = self.model.theme;
        let preview = self.mode.is_preview();
        let layout = self.pane_layout(pane);
        if pane == self.visible_pane() {
            self.column_bounds
                .resize_with(layout.columns.len(), ScrollHandle::new);
        }
        let entries = self.entries(pane);
        let pane_id = if pane == Pane::Root {
            "menu-root-list"
        } else {
            "menu-child-list"
        };
        let mut list = div()
            .id(pane_id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(self.scroll(pane));
        if layout.columns.is_empty() {
            if !preview {
                list = list
                    .on_scroll(cx.listener(move |this, _, _, cx| {
                        this.cancel_pointer_navigation();
                        if pane == this.visible_pane() {
                            this.close_submenu(cx);
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, _, window, cx| {
                        this.begin_edge_scroll(pane, window, cx);
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                        if !hovered {
                            this.edge_scroll = None;
                        }
                    }));
            }
            for (index, height) in layout
                .row_heights(entries, window.scale_factor())
                .enumerate()
            {
                list = list.child(self.row(
                    &entries[index],
                    Cursor { pane, index },
                    height,
                    window,
                    cx,
                ));
            }
        }
        if entries.is_empty() {
            list = list.child(
                div().py_4().px_2().text_sm().text_color(theme.muted).child(
                    (if self.filtering() && self.searching() {
                        Text::Searching
                    } else if self.filtering() {
                        Text::NoSearchMatches
                    } else {
                        Text::EmptyMenu
                    })
                    .get(self.model.locale),
                ),
            );
        }
        // Live popups fill the HWND so DWM can clip the corners and draw the border.
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .p(px(PANEL_PADDING))
            .bg(theme.fill());
        if preview {
            panel = panel
                .rounded(px(theme.corner_radius))
                .border_1()
                .border_color(theme.border);
        }
        if preview && theme.shadow {
            panel = panel.shadow_lg();
        }
        if pane == Pane::Child {
            if preview {
                panel = panel.h(px(self.submenu_size().1)).max_h_full();
            }
            panel = panel.child(self.breadcrumbs(cx));
        } else {
            if !self.model.menu.quick_actions.is_empty() && !self.filtering() {
                panel = panel.child(self.quick_bar(window, cx));
            }
            if self.model.menu.search_enabled && (self.search_origin.is_some() || self.filtering())
            {
                panel = panel.child(
                    div().mb_1().child(
                        Input::new(&self.search)
                            .small()
                            .h(px(search_bar_height(theme.font_size)))
                            .aria_label(Text::SearchMenu.get(self.model.locale))
                            .prefix(Icon::new(IconName::Search)),
                    ),
                );
            }
        }
        if layout.columns.is_empty() {
            // The list owns scrolling. Do not overlay a thumb on submenu arrows.
            return panel.child(list);
        }
        let mut columns = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap(px((COLUMN_GAP - 1.) / 2.));
        for (column_index, range) in layout.columns.iter().enumerate() {
            if column_index != 0 {
                columns = columns.child(div().w(px(1.)).bg(theme.border));
            }
            let mut column = div().id(("menu-column", column_index)).flex_1().min_w_0();
            if pane == self.visible_pane() {
                column = column.track_scroll(&self.column_bounds[column_index]);
            }
            let heights = layout.row_heights(&entries[range.clone()], window.scale_factor());
            for (index, height) in range.clone().zip(heights) {
                column = column.child(self.row(
                    &entries[index],
                    Cursor { pane, index },
                    height,
                    window,
                    cx,
                ));
            }
            columns = columns.child(column);
        }
        panel.child(columns)
    }

    fn row(
        &self,
        entry: &ResolvedEntry,
        cursor: Cursor,
        row_stride: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.model.theme;
        let (title, icon, image, enabled, checked, submenu, custom, subtitle) = match entry {
            ResolvedEntry::Separator => {
                return div()
                    .h(px(row_stride))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_2()
                    .child(div().w_full().h(px(1.)).bg(theme.border))
                    .into_any_element();
            }
            ResolvedEntry::Action(action) => {
                let native_verb = match &action.origin {
                    ResolvedOrigin::Native { verb, .. } => verb.as_deref(),
                    _ => None,
                };
                let key = action.icon.as_deref().or(native_verb);
                let image = self.model.pack_icon(key, window, cx).or_else(|| {
                    action
                        .native_icon
                        .as_ref()
                        .and_then(|data| icon_cache::native_icon(data, cx))
                        .or_else(|| {
                            icon_cache::launch_icon(
                                &action.origin,
                                action.icon.as_deref(),
                                window,
                                cx,
                            )
                        })
                        .map(menu_icon)
                });
                (
                    action.path_label(),
                    semantic_icon(key),
                    image,
                    action.enabled,
                    action.checked,
                    false,
                    matches!(action.origin, ResolvedOrigin::Custom { .. }),
                    self.model.subtitle(action),
                )
            }
            ResolvedEntry::SubMenu(ResolvedSubMenu {
                id,
                title,
                icon,
                native_icon,
                enabled,
                ..
            }) => (
                title.clone(),
                semantic_icon(icon.as_deref().or(Some("folder"))),
                self.model
                    .pack_icon(icon.as_deref().or(Some("folder")), window, cx)
                    .or_else(|| icon_cache::native_icon(native_icon.as_ref()?, cx).map(menu_icon)),
                *enabled,
                false,
                true,
                self.model.custom_submenus.contains(id),
                self.model.subtitles.get(id).map(String::as_str),
            ),
        };
        let selected = self.cursor == Some(cursor)
            || (cursor.pane == self.visible_pane()
                && self.open_index() == Some(cursor.index)
                && submenu);
        let title: SharedString = title.into();
        let check_after_title = checked && image.is_some();
        let glyph = if let Some(image) = image {
            image
                .size(px(theme.icon_size))
                .when(!enabled, |image| image.opacity(0.5))
                .into_any_element()
        } else {
            Icon::new(if checked { IconName::Check } else { icon })
                .size(px(theme.icon_size))
                .text_color(if !enabled {
                    theme.muted.opacity(0.5)
                } else if checked || custom {
                    theme.accent
                } else {
                    theme.muted
                })
                .into_any_element()
        };
        let mut row = div()
            .id(("menu-row", cursor.index))
            .flex()
            .items_center()
            .gap(px(7.))
            .px_2()
            .h(px((row_stride - theme.row_gap).max(1.0)))
            .rounded(px((theme.corner_radius - 3.0).max(0.0)))
            .text_size(px(theme.font_size))
            .text_color(if enabled {
                theme.text
            } else {
                theme.muted.opacity(0.65)
            })
            .when(selected && enabled, |row| row.bg(theme.hover))
            .child(glyph)
            .child(div().flex_1().min_w_0().truncate().child(title.clone()));
        if let Some(subtitle) = subtitle {
            row = row.child(
                div()
                    .max_w(px(96.))
                    .truncate()
                    .text_size(px((theme.font_size - 2.).max(9.)))
                    .text_color(theme.muted)
                    .child(SharedString::from(subtitle.to_owned())),
            );
        }
        if self.mode.is_preview() {
            let tooltip_text = subtitle.map_or_else(
                || title.clone(),
                |subtitle| format!("{title} · {subtitle}").into(),
            );
            let (label, color) = if custom {
                (Text::Custom, theme.accent)
            } else {
                (Text::Native, theme.muted)
            };
            row = row
                .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(4.))
                        .rounded(px(3.))
                        .bg(color.opacity(0.12))
                        .text_color(color)
                        .text_size(px(9.))
                        .child(label.get(self.model.locale)),
                );
        }
        if check_after_title {
            row = row.child(
                Icon::new(IconName::Check)
                    .size(px(13.))
                    .text_color(theme.accent),
            );
        }
        if submenu {
            row = row.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(13.))
                    .text_color(theme.muted),
            );
        }
        row = row.on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
            if cursor.pane == this.visible_pane() {
                let target = if submenu && enabled {
                    HoverTarget::Open(cursor.index)
                } else {
                    HoverTarget::Row(cursor.index)
                };
                this.hover_target(target, *hovered, window, cx);
            }
            if *hovered && enabled && this.cursor != Some(cursor) {
                this.cursor = Some(cursor);
                cx.notify();
            }
        }));
        if enabled {
            row = row
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus(window, cx);
                    this.cursor = Some(cursor);
                    if submenu
                        && this.mode.is_preview()
                        && cursor.pane == Pane::Root
                        && this.branch.first() == Some(&cursor.index)
                        && this.waiting.is_none()
                    {
                        this.close_submenu(cx);
                    } else {
                        this.activate(cursor, window, cx);
                    }
                    cx.notify();
                }));
        }
        div()
            .h(px(row_stride))
            .flex_shrink_0()
            .child(row)
            .into_any_element()
    }
}

impl Render for ContextMenuSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu_font = arem_win::native_menu::system_menu_font_info().face;
        let mut surface = div()
            .id("context-menu-surface")
            .size_full()
            .flex()
            .gap(px(6.))
            .font_family(menu_font)
            .track_focus(&self.focus)
            .tab_stop(true)
            .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                if !hovered {
                    this.cancel_pointer_navigation();
                }
            }))
            .capture_key_down(cx.listener(Self::key_down))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_cursor(Navigation::Step(false), cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_cursor(Navigation::Step(true), cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &MovePageUp, _, cx| {
                this.move_cursor(Navigation::Page(false), cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &MovePageDown, _, cx| {
                this.move_cursor(Navigation::Page(true), cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.activate_current(window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.dismiss(window, cx);
                cx.stop_propagation();
            }));
        surface = surface.child(self.pane(self.visible_pane(), window, cx));
        if self.mode.is_preview() && !self.branch.is_empty() {
            surface = surface.child(self.pane(Pane::Child, window, cx));
        }
        surface
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cursor, Duration, ExpandTrigger, HoverTarget, MAX_SUBMENU_DELAY_MS, Pane,
        SUBMENU_COLLAPSE_DELAY, ScrollHandle, SearchOrigin, cancels_pending, point, px,
    };

    #[test]
    fn search_prefers_matching_breadcrumbs_without_losing_unrelated_branches() {
        use arem_core::{ResolvedEntry::SubMenu, ResolvedSubMenu};
        let branch = |name: &str, index, enabled, children| {
            SubMenu(ResolvedSubMenu {
                id: name.into(),
                title: name.into(),
                icon: None,
                native_icon: None,
                deferred_index: index,
                enabled,
                children,
            })
        };
        let entries = vec![
            branch("Archive", Some(0), true, vec![]),
            branch(
                "Tools",
                None,
                true,
                vec![
                    branch("Copy", Some(3), true, vec![]),
                    branch("Open", Some(4), false, vec![]),
                ],
            ),
            branch("Open with", Some(2), true, vec![]),
            branch(
                "Tools",
                None,
                false,
                vec![branch("Send", Some(5), true, vec![])],
            ),
        ];
        assert_eq!(super::search_branches(&entries, "TOOLS open"), [3, 2, 0]);
        assert_eq!(super::search_branches(&entries, "open"), [2, 0, 3]);
    }

    #[test]
    fn search_preserves_the_original_scroll_and_selection() {
        let mut list = ScrollHandle::new();
        list.set_offset(point(px(0.), px(-326.5)));
        let cursor = Some(Cursor {
            pane: Pane::Root,
            index: 23,
        });
        let origin = SearchOrigin::capture(cursor, &mut list);
        assert_eq!(list.offset().y, px(-326.5));
        list.set_offset(point(px(0.), px(-42.)));
        assert_eq!(origin.scroll.offset().y, px(-326.5));
        assert_eq!(origin.cursor, cursor);
    }

    #[test]
    fn leaving_a_loading_submenu_only_cancels_its_hover_request() {
        use HoverTarget::*;
        let waiting = Some((7, false));
        assert!(Open(7).cancels_fetch(waiting));
        assert!(!Open(9).cancels_fetch(waiting));
        assert!(!Open(7).cancels_fetch(Some((7, true))));
        assert!(!Open(7).cancels_fetch(None));
        assert!(!Row(7).cancels_fetch(waiting));
        assert!(!QuickBar.cancels_fetch(waiting));
    }

    #[test]
    fn hover_only_schedules_changes_and_keeps_existing_branch_during_switch() {
        use HoverTarget::*;
        assert_eq!(
            Open(4).delay(None, 150, ExpandTrigger::Hover),
            Some(Duration::from_millis(150))
        );
        assert_eq!(Open(4).delay(Some(4), 150, ExpandTrigger::Hover), None);
        assert_eq!(
            Open(5).delay(Some(4), 150, ExpandTrigger::Hover),
            Some(Duration::from_millis(150))
        );
        for target in [Row(3), QuickBar] {
            assert_eq!(target.delay(None, 150, ExpandTrigger::Hover), None);
            assert_eq!(
                target.delay(Some(4), 150, ExpandTrigger::Hover),
                Some(SUBMENU_COLLAPSE_DELAY)
            );
        }
    }

    #[test]
    fn hover_delay_uses_the_configured_submenu_delay_and_clamps_it() {
        use HoverTarget::*;
        assert_eq!(
            Open(4).delay(None, 250, ExpandTrigger::Hover),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            Open(4).delay(None, 0, ExpandTrigger::Hover),
            Some(Duration::ZERO)
        );
        assert_eq!(
            Open(4).delay(None, u32::MAX, ExpandTrigger::Hover),
            Some(Duration::from_millis(u64::from(MAX_SUBMENU_DELAY_MS)))
        );
    }

    #[test]
    fn leaving_a_row_cancels_only_its_own_pending_hover() {
        use HoverTarget::*;
        assert!(cancels_pending(Open(3), Some(Open(3))));
        assert!(!cancels_pending(Open(4), Some(Open(3))));
        assert!(!cancels_pending(Row(3), None));
    }

    #[test]
    fn keyboard_submenu_expansion_never_waits_on_the_hover_delay() {
        use HoverTarget::*;
        for configured in [0, 150, MAX_SUBMENU_DELAY_MS] {
            assert_eq!(
                Open(2).delay(Some(2), configured, ExpandTrigger::Keyboard),
                Some(Duration::ZERO)
            );
        }
    }

    #[test]
    fn configured_row_gap_increases_layout_stride_and_popup_height() {
        use super::{MenuContext, MenuModel, Settings, UiLocale};
        use arem_runtime::settings::MenuDensity;

        let mut settings = Settings::preset(UiLocale::ZhCn);
        settings.appearance.density = MenuDensity::Compact;
        settings.appearance.row_spacing = Some(0.0);
        let context = MenuContext::sample_file_for(UiLocale::ZhCn);
        let compact = MenuModel::new(&settings, &context).root_layout(Some((1250.0, 900.0)));
        settings.appearance.row_spacing = Some(6.0);
        let spaced = MenuModel::new(&settings, &context).root_layout(Some((1250.0, 900.0)));
        assert_eq!(spaced.row, compact.row + 6.0);
        assert!(spaced.size.1 > compact.size.1);
    }

    #[test]
    fn gpui_model_and_shared_menu_view_agree_on_actions_and_origins() {
        use super::{
            MenuActivation, MenuContext, MenuModel, NativeMenuItem, ResolvedEntry, Settings,
            UiLocale,
        };
        use arem_core::{MenuCommandRef, MenuView, MenuViewItem};

        fn assert_tree_parity(
            resolved: &[ResolvedEntry],
            view_items: &[MenuViewItem],
            view: &MenuView,
            active: bool,
        ) {
            assert_eq!(resolved.len(), view_items.len());
            for (r, v) in resolved.iter().zip(view_items) {
                match (r, v) {
                    (ResolvedEntry::Separator, MenuViewItem::Separator) => {}
                    (ResolvedEntry::Action(ra), MenuViewItem::Action(va)) => {
                        assert_eq!(ra.id, va.id);
                        assert_eq!(ra.title, va.title);
                        assert_eq!(ra.enabled, va.enabled);
                        assert_eq!(ra.checked, va.checked);
                        assert_eq!(
                            va.binding_index.is_some(),
                            active && ra.enabled,
                            "binding mismatch for {}",
                            ra.id
                        );
                        if let Some(idx) = va.binding_index {
                            let binding = &view.actions[idx];
                            match (
                                MenuActivation::from_origin(&ra.origin, &ra.title),
                                &binding.command,
                            ) {
                                (
                                    MenuActivation::Custom { rule_id: g_id, .. },
                                    MenuCommandRef::Custom { rule_id: v_id },
                                ) => assert_eq!(&g_id, v_id),
                                (
                                    MenuActivation::Native {
                                        command_id: g_cmd, ..
                                    },
                                    MenuCommandRef::Native {
                                        command_id: v_cmd, ..
                                    },
                                ) => assert_eq!(g_cmd, *v_cmd),
                                _ => panic!(
                                    "origin mismatch between GPUI and MenuView for {}",
                                    ra.id
                                ),
                            }
                        }
                    }
                    (ResolvedEntry::SubMenu(rs), MenuViewItem::SubMenu(vs)) => {
                        assert_eq!(rs.id, vs.id);
                        assert_eq!(rs.title, vs.title);
                        assert_eq!(rs.enabled, vs.enabled);
                        assert_eq!(rs.deferred_index, vs.deferred_index);
                        assert_tree_parity(&rs.children, &vs.children, view, active && rs.enabled);
                    }
                    _ => panic!("entry variant mismatch"),
                }
            }
        }

        let settings = Settings::preset(UiLocale::ZhCn);
        for mut ctx in [
            MenuContext::sample_file_for(UiLocale::ZhCn),
            MenuContext::sample_folder_for(UiLocale::ZhCn),
            MenuContext::sample_background_for(UiLocale::ZhCn),
            MenuContext::sample_multi_select_for(UiLocale::ZhCn),
        ] {
            ctx.native_items.push(NativeMenuItem {
                deferred: true,
                command_id: 0,
                title: "Deferred Sample".into(),
                raw_title: "Deferred Sample".into(),
                enabled: true,
                ..Default::default()
            });
            let model = MenuModel::new(&settings, &ctx);
            let view = MenuView::from_resolved(&model.menu);
            assert_eq!(view.quick_actions.len(), model.menu.quick_actions.len());
            assert_eq!(view.search_enabled, model.menu.search_enabled);
            assert_tree_parity(&model.menu.entries, &view.items, &view, true);
        }
    }
}
