use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use arem_core::{
    ItemAction, MenuContext, MenuEngine, MenuItemRule, NativeMenuItem, NativeOperation,
    ResolvedAction, ResolvedEntry, ResolvedMenu, ResolvedOrigin, ResolvedSubMenu, UiLocale,
    expand_template,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::Text;
use crate::icon_cache::{self, menu_icon};
use crate::menu_layout::{COLUMN_GAP, MenuLayout, SEPARATOR, edge_step};
use crate::settings::Settings;
use crate::theme::{ParsedTheme, semantic_icon};

pub(crate) enum MenuActivation {
    Custom {
        rule_id: String,
        title: String,
        action: ItemAction,
    },
    Native {
        command_id: u32,
        title: String,
    },
    Dismissed,
}

impl MenuActivation {
    fn from_origin(origin: &ResolvedOrigin, title: &str) -> Self {
        match origin {
            ResolvedOrigin::Custom { rule_id, action } => Self::Custom {
                rule_id: rule_id.clone(),
                title: title.to_owned(),
                action: action.clone(),
            },
            ResolvedOrigin::Native { command_id, .. } => Self::Native {
                command_id: *command_id,
                title: title.to_owned(),
            },
        }
    }
}

pub(crate) struct SubmenuRequest {
    pub model: Rc<MenuModel>,
    pub index: usize,
    pub row_y: f32,
    pub focus: bool,
}

pub(crate) enum SubmenuEvent {
    Back,
    Resize((f32, f32)),
}

type ActivationHandler = dyn Fn(MenuActivation, &mut Window, &mut App);
type CascadeHandler = dyn Fn(Option<SubmenuRequest>, &mut App);
type SubmenuHandler = dyn Fn(SubmenuEvent, &mut App);

pub(crate) enum SurfaceMode {
    Preview,
    Popup(Rc<CascadeHandler>),
    Submenu(Rc<SubmenuHandler>),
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
const BREADCRUMB_HEIGHT: f32 = 20.0;
const BREADCRUMB_MARGIN: f32 = 2.0;
const SUBMENU_COLLAPSE_DELAY: Duration = Duration::from_millis(110);

fn panel_inset(preview: bool) -> f32 {
    PANEL_INSET + if preview { 1.0 } else { 0.0 }
}

#[derive(PartialEq)]
pub(crate) struct MenuModel {
    pub menu: ResolvedMenu,
    pub branches: Option<Rc<crate::branches::Branches>>,
    pub work_size: Option<(f32, f32)>,
    pub theme: ParsedTheme,
    pub locale: UiLocale,
    subtitles: BTreeMap<String, String>,
    shortcuts: BTreeMap<u32, String>,
    custom_submenus: BTreeSet<String>,
}

impl MenuModel {
    pub fn new(settings: &Settings, context: &MenuContext) -> Self {
        fn collect_shortcuts(items: &[NativeMenuItem], out: &mut BTreeMap<u32, String>) {
            for item in items {
                if let Some((_, shortcut)) = item.raw_title.split_once('\t') {
                    out.insert(item.command_id, shortcut.trim().to_owned());
                }
                collect_shortcuts(&item.children, out);
            }
        }

        fn collect_submenus(rules: &[MenuItemRule], out: &mut BTreeSet<String>) {
            for rule in rules {
                if rule.kind == arem_core::RuleKind::SubMenu {
                    out.insert(rule.id.clone());
                }
                collect_submenus(&rule.children, out);
            }
        }

        fn clipboard_in_rules(rules: &[MenuItemRule]) -> bool {
            rules.iter().any(|rule| {
                rule.title.contains("@clipboard")
                    || rule
                        .icon
                        .as_deref()
                        .is_some_and(|icon| icon.contains("@clipboard"))
                    || clipboard_in_rules(&rule.children)
            })
        }

        let uses_clipboard = clipboard_in_rules(&settings.core.items)
            || settings
                .subtitles
                .values()
                .any(|subtitle| subtitle.contains("@clipboard"))
            || settings.core.quick_actions.iter().any(|quick| {
                quick.title.contains("@clipboard")
                    || quick
                        .icon
                        .as_deref()
                        .is_some_and(|icon| icon.contains("@clipboard"))
            })
            || settings
                .core
                .native_rules
                .iter()
                .any(|rule| match &rule.operation {
                    NativeOperation::Rename {
                        new_title,
                        new_icon,
                    } => {
                        new_title.contains("@clipboard")
                            || new_icon
                                .as_deref()
                                .is_some_and(|icon| icon.contains("@clipboard"))
                    }
                    NativeOperation::MoveToSubmenu {
                        submenu_title,
                        submenu_icon,
                    } => {
                        submenu_title.contains("@clipboard")
                            || submenu_icon
                                .as_deref()
                                .is_some_and(|icon| icon.contains("@clipboard"))
                    }
                    _ => false,
                });
        let clipboard = uses_clipboard.then(arem_win::get_clipboard_text).flatten();
        let clipboard = clipboard.as_deref();
        let mut shortcuts = BTreeMap::new();
        collect_shortcuts(&context.native_items, &mut shortcuts);
        let mut custom_submenus = BTreeSet::new();
        collect_submenus(&settings.core.items, &mut custom_submenus);
        Self {
            menu: MenuEngine::resolve(&settings.core, context, clipboard),
            branches: None,
            work_size: None,
            theme: ParsedTheme::new(&settings.core.theme, &settings.appearance),
            locale: settings.core.behavior.locale,
            subtitles: settings
                .subtitles
                .iter()
                .map(|(id, text)| (id.clone(), expand_template(text, context, clipboard)))
                .collect(),
            shortcuts,
            custom_submenus,
        }
    }

    pub fn empty(theme: ParsedTheme, locale: UiLocale) -> Self {
        Self {
            menu: ResolvedMenu::default(),
            branches: None,
            work_size: None,
            theme,
            locale,
            subtitles: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            custom_submenus: BTreeSet::new(),
        }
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
                    76.0 + Self::text_width(&menu.title, self.theme.font_size)
                }
                ResolvedEntry::Action(action) => {
                    let subtitle = self.subtitle(action).map_or(0.0, |label| {
                        12.0 + Self::text_width(label, (self.theme.font_size - 2.0).max(10.0))
                    });
                    56.0 + subtitle + Self::text_width(&action.title, self.theme.font_size)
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
            self.theme.item_height,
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

#[derive(Clone, Copy)]
enum Navigation {
    Step(bool),
    Edge(bool),
    Page(bool, usize),
}

fn navigate(enabled: &[usize], current: Option<usize>, key: Navigation) -> Option<usize> {
    let last = enabled.len().checked_sub(1)?;
    let position = current.and_then(|index| enabled.binary_search(&index).ok());
    let next = match key {
        Navigation::Edge(false) => 0,
        Navigation::Edge(true) => last,
        Navigation::Step(true) => position.map_or(0, |pos| (pos + 1) % enabled.len()),
        Navigation::Step(false) => position.map_or(last, |pos| (pos + last) % enabled.len()),
        Navigation::Page(true, rows) => {
            position.map_or(0, |pos| pos.saturating_add(rows).min(last))
        }
        Navigation::Page(false, rows) => position.map_or(last, |pos| pos.saturating_sub(rows)),
    };
    Some(enabled[next])
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollapseTarget {
    Row(usize),
    QuickBar,
}

pub(crate) struct ContextMenuSurface {
    model: Rc<MenuModel>,
    mode: SurfaceMode,
    focus: FocusHandle,
    search: Entity<InputState>,
    search_open: bool,
    query: String,
    results: Vec<ResolvedEntry>,
    branch: Vec<usize>,
    pending_collapse: Option<(CollapseTarget, Task<()>)>,
    edge_scroll: Option<Task<()>>,
    waiting: Option<(usize, bool)>,
    cursor: Option<Cursor>,
    root_scroll: ScrollHandle,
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
                    this.set_query(value, cx);
                }
                InputEvent::Blur if this.query.is_empty() => {
                    this.search_open = false;
                    cx.notify();
                }
                _ => {}
            });
        Self {
            model: Rc::new(model),
            mode,
            focus: cx.focus_handle(),
            search,
            search_open: false,
            query: String::new(),
            results: Vec::new(),
            branch: Vec::new(),
            pending_collapse: None,
            edge_scroll: None,
            waiting: None,
            cursor: None,
            root_scroll: ScrollHandle::new(),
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
            if !self.branch.is_empty() {
                self.close_submenu(cx);
                self.cursor = self.first_enabled(Pane::Root);
            }
            self.search_open = true;
            self.search.read(cx).focus_handle(cx).focus(window, cx);
            cx.notify();
        }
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
            self.search_open = false;
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.query.clear();
        }
        if reset_navigation {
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
        self.pending_collapse = None;
        self.edge_scroll = None;
        self.waiting = None;
        self.branch.clear();
        self.child_scroll.set_offset(point(px(0.), px(0.)));
        self.mode = mode;
        self.on_activation = Rc::new(on_activation);
        self.replace_model(model, true, window, cx);
        self.focus(window, cx);
    }

    pub fn reset_submenu(
        &mut self,
        request: SubmenuRequest,
        on_submenu: Rc<SubmenuHandler>,
        on_activation: impl Fn(MenuActivation, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (f32, f32) {
        self.model = request.model;
        self.edge_scroll = None;
        self.mode = SurfaceMode::Submenu(on_submenu);
        self.branch = vec![request.index];
        self.on_activation = Rc::new(on_activation);
        self.child_scroll.set_offset(point(px(0.), px(0.)));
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
        !matches!(self.mode, SurfaceMode::Submenu(_)) && self.model.menu.search_enabled
    }

    fn filtering(&self) -> bool {
        self.search_enabled() && !self.query.trim().is_empty()
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.edge_scroll = None;
        self.query = query;
        if self.filtering() && self.model.branches.is_some() {
            let mut indices = vec![];
            for item in &self.model.menu.entries {
                if let ResolvedEntry::SubMenu(submenu) = item {
                    crate::branches::collect(submenu, &mut indices);
                }
            }
            self.fetch_branches(&indices, cx);
        }
        self.results = if self.filtering() {
            self.model
                .menu
                .filter_flat(&self.query)
                .into_iter()
                .map(ResolvedEntry::Action)
                .collect()
        } else {
            Vec::new()
        };
        self.close_submenu(cx);
        self.root_scroll.set_offset(point(px(0.), px(0.)));
        self.cursor = self
            .filtering()
            .then(|| self.first_enabled(Pane::Root))
            .flatten();
        cx.notify();
    }

    fn set_branch(&mut self, branch: Vec<usize>, cx: &mut Context<Self>) {
        self.waiting = None;
        if matches!(self.mode, SurfaceMode::Submenu(_)) {
            self.edge_scroll = None;
        }
        self.branch = branch;
        self.child_scroll.set_offset(point(px(0.), px(0.)));
        if let SurfaceMode::Submenu(on_submenu) = &self.mode {
            on_submenu(SubmenuEvent::Resize(self.submenu_size()), cx);
        }
        cx.notify();
    }

    pub fn close_submenu(&mut self, cx: &mut Context<Self>) {
        self.pending_collapse = None;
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
            2.0 * panel_inset(self.mode.is_preview()) + BREADCRUMB_HEIGHT + BREADCRUMB_MARGIN,
            0.,
            theme.item_height,
            theme.font_size,
            self.model.work_size,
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
        if matches!(self.mode, SurfaceMode::Submenu(_)) {
            Pane::Child
        } else {
            Pane::Root
        }
    }

    fn move_cursor(&mut self, key: Navigation, cx: &mut Context<Self>) {
        self.pending_collapse = None;
        let pane = self
            .cursor
            .map_or_else(|| self.visible_pane(), |cursor| cursor.pane);
        let enabled: Vec<_> = self
            .entries(pane)
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry_enabled(entry).then_some(index))
            .collect();
        let Some(index) = navigate(&enabled, self.cursor.map(|cursor| cursor.index), key) else {
            return;
        };
        self.cursor = Some(Cursor { pane, index });
        self.scroll(pane).scroll_to_item(index);
        if pane == Pane::Root && self.branch.first() != Some(&index) {
            self.close_submenu(cx);
        }
    }

    fn scroll(&self, pane: Pane) -> &ScrollHandle {
        match pane {
            Pane::Root => &self.root_scroll,
            Pane::Child => &self.child_scroll,
        }
    }

    fn next_edge_offset(&self, pane: Pane, window: &Window) -> Option<f32> {
        let scroll = self.scroll(pane);
        let bounds = scroll.bounds();
        let point = window.mouse_position();
        if !window.is_window_hovered() || !bounds.contains(&point) {
            return None;
        }
        edge_step(
            (point.y - bounds.top()).as_f32(),
            bounds.size.height.as_f32(),
            -scroll.offset().y.as_f32(),
            scroll.max_offset().y.as_f32(),
        )
    }

    fn begin_edge_scroll(&mut self, pane: Pane, window: &Window, cx: &Context<Self>) {
        if self.next_edge_offset(pane, window).is_none() {
            self.edge_scroll = None;
            return;
        }
        if self.edge_scroll.is_some() {
            return;
        }
        let executor = cx.background_executor().clone();
        self.edge_scroll = Some(cx.spawn_in(window, async move |this, cx| {
            executor.timer(Duration::from_millis(190)).await;
            loop {
                let keep_scrolling = cx
                    .update(|window, cx| {
                        this.update(cx, |this, cx| {
                            let Some(offset) = this.next_edge_offset(pane, window) else {
                                this.edge_scroll = None;
                                return false;
                            };
                            if pane == Pane::Root && !this.branch.is_empty() {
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
        }));
    }

    fn fetch_branches(&self, indices: &[usize], cx: &Context<Self>) -> bool {
        let Some(source) = &self.model.branches else {
            return false;
        };
        for &index in indices {
            let Some(receiver) = source.request(index) else {
                continue;
            };
            let source = source.clone();
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                let items = loop {
                    match receiver.try_recv() {
                        Ok(items) => break items,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            executor.timer(Duration::from_millis(8)).await;
                        }
                    }
                };
                let _ = this.update(cx, |this, cx| {
                    // Warm windows are reused. A late reply belongs only to its original popup.
                    if !this
                        .model
                        .branches
                        .as_ref()
                        .is_some_and(|active| Rc::ptr_eq(active, &source))
                    {
                        return;
                    }
                    let mut model = source.merge(index, items);
                    model.work_size = this.model.work_size;
                    model.branches = Some(source);
                    this.model = Rc::new(model);
                    if this.filtering() {
                        this.set_query(this.query.clone(), cx);
                    } else if let Some((index, focus)) = this.waiting.take() {
                        this.branch.clear();
                        this.enter_submenu(
                            Cursor {
                                pane: Pane::Root,
                                index,
                            },
                            focus,
                            cx,
                        );
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        indices.iter().any(|&index| source.pending(index))
    }

    fn enter_submenu(&mut self, cursor: Cursor, select_child: bool, cx: &mut Context<Self>) {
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
        self.pending_collapse = None;
        if cursor.pane == Pane::Root {
            let changed = self.branch.first() != Some(&cursor.index);
            if changed {
                self.set_branch(vec![cursor.index], cx);
            }
            if let SurfaceMode::Popup(on_cascade) = &self.mode {
                if self.fetch_branches(&indices, cx) {
                    self.waiting = Some((cursor.index, select_child));
                    if changed {
                        on_cascade(None, cx);
                    }
                    return;
                }
                if changed || select_child {
                    on_cascade(
                        Some(SubmenuRequest {
                            model: self.model.clone(),
                            index: cursor.index,
                            row_y: self.trigger_row_y(cursor.index),
                            focus: select_child,
                        }),
                        cx,
                    );
                }
                return;
            }
        } else {
            let mut branch = self.branch.clone();
            branch.push(cursor.index);
            self.set_branch(branch, cx);
        }
        if select_child {
            self.cursor = self.first_enabled(Pane::Child);
        }
    }

    fn trigger_row_y(&self, index: usize) -> f32 {
        let layout = self.model.root_layout(self.model.work_size);
        let item_y = || {
            PANEL_INSET
                + self.model.quick_bar_height()
                + layout.item_y(&self.model.menu.entries, index)
        };
        if !layout.columns.is_empty() {
            return item_y();
        }
        self.root_scroll
            .bounds_for_item(index)
            .map_or_else(item_y, |row| {
                let viewport = self.root_scroll.bounds();
                (row.top() + self.root_scroll.offset().y)
                    .clamp(viewport.top(), viewport.bottom())
                    .as_f32()
            })
    }

    fn hover_collapse(
        &mut self,
        target: CollapseTarget,
        hovered: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        if !hovered {
            if self
                .pending_collapse
                .as_ref()
                .is_some_and(|(pending, _)| *pending == target)
            {
                self.pending_collapse = None;
            }
            return;
        }
        if self.branch.is_empty() {
            return;
        }
        let timer = cx.background_executor().timer(SUBMENU_COLLAPSE_DELAY);
        let task = cx.spawn_in(window, async move |this, cx| {
            timer.await;
            let _ = cx.update(|window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if !this
                        .pending_collapse
                        .as_ref()
                        .is_some_and(|(pending, _)| *pending == target)
                    {
                        return;
                    }
                    this.pending_collapse = None;
                    if window.is_window_hovered() {
                        this.close_submenu(cx);
                    }
                });
            });
        });
        self.pending_collapse = Some((target, task));
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let mut branch = self.branch.clone();
        if let Some(index) = branch.pop() {
            let pane = if branch.is_empty() {
                if let SurfaceMode::Submenu(on_submenu) = &self.mode {
                    on_submenu(SubmenuEvent::Back, cx);
                    return;
                }
                self.close_submenu(cx);
                Pane::Root
            } else {
                self.set_branch(branch, cx);
                Pane::Child
            };
            self.cursor = Some(Cursor { pane, index });
            self.scroll(pane).scroll_to_item(index);
        }
    }

    fn activate(&mut self, cursor: Cursor, window: &mut Window, cx: &mut Context<Self>) {
        match self.entries(cursor.pane).get(cursor.index) {
            Some(ResolvedEntry::Action(action)) if action.enabled => {
                (self.on_activation)(
                    MenuActivation::from_origin(&action.origin, &action.title),
                    window,
                    cx,
                );
            }
            Some(ResolvedEntry::SubMenu(_)) => self.enter_submenu(cursor, true, cx),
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
        if self.search_open {
            self.search_open = false;
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.set_query(String::new(), cx);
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
            "up" | "down" => self.move_cursor(Navigation::Step(key.key == "down"), cx),
            "home" | "end" if !input_focused => {
                self.move_cursor(Navigation::Edge(key.key == "end"), cx);
            }
            "pageup" | "pagedown" if !input_focused => {
                let pane = cursor.map_or_else(|| self.visible_pane(), |cursor| cursor.pane);
                let rows = (self.scroll(pane).bounds().size.height.as_f32()
                    / self.model.theme.item_height)
                    .floor() as usize;
                self.move_cursor(
                    Navigation::Page(key.key == "pagedown", rows.saturating_sub(1).max(1)),
                    cx,
                );
            }
            "right" if !input_focused => {
                if let Some(cursor) = cursor {
                    self.enter_submenu(cursor, true, cx);
                }
            }
            "left" if !input_focused && !self.branch.is_empty() => self.back(cx),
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
                self.search
                    .update(cx, |search, cx| search.set_value(query.clone(), window, cx));
                self.set_query(query, cx);
                self.focus_search(window, cx);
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
                this.hover_collapse(CollapseTarget::QuickBar, *hovered, window, cx);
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
                let image = activation.as_ref().and_then(|origin| {
                    icon_cache::launch_icon(origin, action.icon.as_deref(), window, cx)
                });
                button = if let Some(image) = image {
                    button.child(menu_icon(image).when(!action.enabled, |image| image.opacity(0.5)))
                } else {
                    button.icon(
                        Icon::new(semantic_icon(action.icon.as_deref()))
                            .size(px(16.))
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
            .h(px(BREADCRUMB_HEIGHT))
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

    fn pane(&self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = self.model.theme;
        let preview = self.mode.is_preview();
        let entries = self.entries(pane);
        let pane_id = if pane == Pane::Root {
            "menu-root-list"
        } else {
            "menu-child-list"
        };
        let mut layout = match pane {
            Pane::Root => self.model.root_layout(self.model.work_size),
            Pane::Child => self.submenu_layout(),
        };
        if pane == Pane::Root && (self.search_open || self.filtering()) {
            layout.columns.clear();
        }
        let mut list = div()
            .id(pane_id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(self.scroll(pane));
        if layout.columns.is_empty() {
            if !preview {
                list = list.on_mouse_move(cx.listener(move |this, _, window, cx| {
                    this.begin_edge_scroll(pane, window, cx);
                }));
            }
            for (index, entry) in entries.iter().enumerate() {
                list = list.child(self.row(entry, Cursor { pane, index }, layout.row, window, cx));
            }
        }
        if entries.is_empty() {
            list = list.child(
                div().py_4().px_2().text_sm().text_color(theme.muted).child(
                    (if self.filtering() {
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
            if self.model.menu.search_enabled && (self.search_open || self.filtering()) {
                panel = panel.child(
                    div().mb_1().child(
                        Input::new(&self.search)
                            .small()
                            .aria_label(Text::SearchMenu.get(self.model.locale))
                            .prefix(Icon::new(IconName::Search)),
                    ),
                );
            }
        }
        if layout.columns.is_empty() {
            return panel.child(list.vertical_scrollbar(self.scroll(pane)));
        }
        let mut columns = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap(px((COLUMN_GAP - 1.) / 2.));
        for range in layout.columns {
            if range.start != 0 {
                columns = columns.child(div().w(px(1.)).bg(theme.border));
            }
            let mut column = div().flex_1().min_w_0();
            for index in range {
                column = column.child(self.row(
                    &entries[index],
                    Cursor { pane, index },
                    layout.row,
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
        row_height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.model.theme;
        let (title, icon, image, enabled, checked, submenu, custom, subtitle) = match entry {
            ResolvedEntry::Separator => {
                return div()
                    .h(px(SEPARATOR))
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
                let image = action
                    .native_icon
                    .as_ref()
                    .and_then(|data| icon_cache::native_icon(data, cx))
                    .or_else(|| {
                        icon_cache::launch_icon(&action.origin, action.icon.as_deref(), window, cx)
                    });
                (
                    action.path_label(),
                    semantic_icon(action.icon.as_deref().or(native_verb)),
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
                native_icon
                    .as_ref()
                    .and_then(|data| icon_cache::native_icon(data, cx)),
                *enabled,
                false,
                true,
                self.model.custom_submenus.contains(id),
                self.model.subtitles.get(id).map(String::as_str),
            ),
        };
        let selected = self.cursor == Some(cursor)
            || (cursor.pane == Pane::Root && self.branch.first() == Some(&cursor.index) && submenu);
        let title: SharedString = title.into();
        let check_after_title = checked && image.is_some();
        let glyph = if let Some(image) = image {
            menu_icon(image)
                .when(!enabled, |image| image.opacity(0.5))
                .into_any_element()
        } else {
            Icon::new(if checked { IconName::Check } else { icon })
                .size(px(16.))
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
            .h(px(row_height))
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
                    .text_size(px((theme.font_size - 2.).max(10.)))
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
            if cursor.pane == Pane::Root {
                if submenu && enabled {
                    if *hovered {
                        this.enter_submenu(cursor, false, cx);
                    }
                } else {
                    this.hover_collapse(CollapseTarget::Row(cursor.index), *hovered, window, cx);
                }
            }
            if *hovered && enabled {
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
                        && cursor.pane == Pane::Root
                        && this.branch.first() == Some(&cursor.index)
                    {
                        this.close_submenu(cx);
                    } else {
                        this.activate(cursor, window, cx);
                    }
                    cx.notify();
                }));
        }
        row.into_any_element()
    }
}

fn entry_enabled(entry: &ResolvedEntry) -> bool {
    match entry {
        ResolvedEntry::Action(action) => action.enabled,
        ResolvedEntry::SubMenu(menu) => menu.enabled,
        ResolvedEntry::Separator => false,
    }
}

impl Render for ContextMenuSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut surface = div()
            .id("context-menu-surface")
            .size_full()
            .flex()
            .gap(px(6.))
            .track_focus(&self.focus)
            .tab_stop(true)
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
    use super::{Navigation::*, navigate};

    #[test]
    fn keyboard_navigation_skips_disabled_rows_and_clamps_pages() {
        let enabled = [1, 4, 5, 9, 12];
        assert_eq!(navigate(&[], None, Edge(false)), None);
        assert_eq!(navigate(&enabled, None, Edge(false)), Some(1));
        assert_eq!(navigate(&enabled, Some(4), Edge(true)), Some(12));
        assert_eq!(navigate(&enabled, Some(1), Step(false)), Some(12));
        assert_eq!(navigate(&enabled, Some(12), Step(true)), Some(1));
        assert_eq!(navigate(&enabled, Some(1), Page(true, 2)), Some(5));
        assert_eq!(navigate(&enabled, Some(9), Page(true, 5)), Some(12));
        assert_eq!(navigate(&enabled, Some(4), Page(false, 4)), Some(1));
    }
}
