//! Deterministic merging of configured actions and the menu supplied by Explorer.

pub mod apps;
mod find;
pub mod icon_skip;
mod scene;
pub mod view;
pub use find::validate_native_find;
pub use icon_skip::{BUILTIN_ICON_KEYS, IconSkipManifest, is_builtin_icon_key};
pub use view::{
    MenuActionBinding, MenuActionRow, MenuCommandRef, MenuIconRef, MenuQuickButton, MenuSubMenuRow,
    MenuView, MenuViewItem,
};

use std::cell::LazyCell;
use std::collections::HashMap;

use crate::config::{
    AremConfig, ItemAction, MenuItemRule, MenuPosition, NativeItemRule, NativeOperation,
    QuickActionTarget, RuleKind, SeparatorPosition, TargetKind,
};
use crate::context::{
    MenuContext, MenuIconData, NativeMenuItem, infer_rule_verb, infer_verb, native_display_title,
    native_title_key, verb_name,
};
use crate::eval::Evaluation;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedMenu {
    pub quick_actions: Vec<ResolvedQuickAction>,
    pub entries: Vec<ResolvedEntry>,
    /// Root rows replaced by quick buttons. Search hides the bar, so retain
    /// their original labels, icons and invocation IDs for nonempty queries.
    pub compacted_actions: Vec<ResolvedAction>,
    pub search_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedQuickAction {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub enabled: bool,
    /// An unavailable native verb leaves the corresponding button disabled.
    pub origin: Option<ResolvedOrigin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedEntry {
    Action(ResolvedAction),
    SubMenu(ResolvedSubMenu),
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAction {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub native_icon: Option<MenuIconData>,
    pub enabled: bool,
    pub checked: bool,
    pub origin: ResolvedOrigin,
    /// Ancestor labels in a flattened search result, ordered from the root.
    pub breadcrumb: Vec<String>,
}

impl ResolvedAction {
    pub fn path_label(&self) -> String {
        self.breadcrumb
            .iter()
            .map(String::as_str)
            .chain([self.title.as_str()])
            .collect::<Vec<_>>()
            .join(" › ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSubMenu {
    /// Index in the original root snapshot, independent of sorting and grouping.
    pub deferred_index: Option<usize>,
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub native_icon: Option<MenuIconData>,
    pub enabled: bool,
    pub children: Vec<ResolvedEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedOrigin {
    Custom {
        rule_id: String,
        action: ItemAction,
    },
    Native {
        command_id: u32,
        verb: Option<String>,
    },
}

pub struct MenuEngine;

impl MenuEngine {
    pub fn resolve(
        config: &AremConfig,
        ctx: &MenuContext,
        clipboard: Option<&str>,
    ) -> ResolvedMenu {
        Self::resolve_with(config, &Evaluation::new(ctx), clipboard)
    }

    /// Share one metadata snapshot and clock with related menu text such as subtitles.
    pub fn resolve_with(
        config: &AremConfig,
        evaluation: &Evaluation<'_>,
        clipboard: Option<&str>,
    ) -> ResolvedMenu {
        let ctx = evaluation.ctx;
        let fill = |text: &str| evaluation.expand_template(text, clipboard);
        let quick_actions = if config.enabled && config.behavior.show_quick_actions {
            let commands = LazyCell::new(|| QuickCommands::new(&ctx.native_items));
            config
                .quick_actions
                .iter()
                .filter(|quick| quick.enabled && evaluation.matches_condition(&quick.condition))
                .filter(|quick| {
                    !matches!(&quick.target, QuickActionTarget::Custom(action)
                    if !custom_available(action, ctx, quick.condition.targets.contains(&TargetKind::Virtual)))
                })
                .map(|quick| {
                    let (origin, enabled) = match &quick.target {
                        QuickActionTarget::Custom(action) => (
                            Some(ResolvedOrigin::Custom {
                                rule_id: quick.id.clone(),
                                action: action.clone(),
                            }),
                            true,
                        ),
                        QuickActionTarget::NativeVerb(verb) => commands
                            .find(verb)
                            .map_or((None, false), |(item, enabled)| {
                                (Some(native_origin(item)), enabled)
                            }),
                    };
                    ResolvedQuickAction {
                        id: quick.id.clone(),
                        title: fill(&quick.title),
                        icon: quick.icon.as_deref().map(fill),
                        enabled,
                        origin,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut native = Sections::default();
        let mut custom = Sections::default();
        if config.enabled {
            custom = resolve_custom(&config.items, evaluation, &fill, false);
            if config.behavior.show_native_items {
                native = resolve_native(
                    &ctx.native_items,
                    &active_native_rules(config, evaluation),
                    apps::Filter::new(&config.behavior.hidden_menus, ctx),
                    &mut Vec::new(),
                    true,
                    if config.behavior.compact_quick_actions {
                        &quick_actions
                    } else {
                        &[]
                    },
                    &fill,
                );
            }
            scene::apply(&config.behavior, ctx, &mut custom, &mut native.middle);
        } else {
            native = resolve_native(
                &ctx.native_items,
                &[],
                None,
                &mut Vec::new(),
                true,
                &[],
                &fill,
            );
        }
        ResolvedMenu {
            quick_actions,
            compacted_actions: native.compacted_actions,
            entries: join_sections([
                native.top,
                custom.top,
                custom.middle,
                native.middle,
                custom.bottom,
                native.bottom,
            ]),
            search_enabled: config.enabled && config.behavior.enable_search,
        }
    }
}

impl ResolvedMenu {
    pub fn filter_flat(&self, query: &str) -> Vec<ResolvedAction> {
        fn visit<'a>(
            entries: &'a [ResolvedEntry],
            terms: &[&str],
            path: &mut Vec<(&'a str, String)>,
            found: &mut Vec<ResolvedAction>,
        ) {
            for entry in entries {
                match entry {
                    ResolvedEntry::Action(action) => {
                        let title = action.title.to_lowercase();
                        if terms.iter().all(|term| {
                            title.contains(term)
                                || path.iter().any(|(_, label)| label.contains(term))
                        }) {
                            let mut result = action.clone();
                            result.breadcrumb =
                                path.iter().map(|(label, _)| (*label).to_owned()).collect();
                            found.push(result);
                        }
                    }
                    ResolvedEntry::SubMenu(submenu) => {
                        path.push((&submenu.title, submenu.title.to_lowercase()));
                        visit(&submenu.children, terms, path, found);
                        path.pop();
                    }
                    ResolvedEntry::Separator => {}
                }
            }
        }

        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut found = Vec::new();
        visit(&self.entries, &terms, &mut Vec::new(), &mut found);
        if !terms.is_empty() {
            found.extend(
                self.compacted_actions
                    .iter()
                    .filter(|action| {
                        let title = action.title.to_lowercase();
                        terms.iter().all(|term| title.contains(term))
                    })
                    .cloned(),
            );
        }
        found
    }
}

#[derive(Default)]
struct Sections {
    top: Vec<ResolvedEntry>,
    middle: Vec<ResolvedEntry>,
    bottom: Vec<ResolvedEntry>,
    compacted_actions: Vec<ResolvedAction>,
}

impl Sections {
    fn section(&mut self, position: MenuPosition) -> &mut Vec<ResolvedEntry> {
        match position {
            MenuPosition::Top => &mut self.top,
            MenuPosition::Middle => &mut self.middle,
            MenuPosition::Bottom => &mut self.bottom,
        }
    }

    fn into_entries(self) -> Vec<ResolvedEntry> {
        join_sections([self.top, self.middle, self.bottom])
    }
}

fn join_sections<const N: usize>(sections: [Vec<ResolvedEntry>; N]) -> Vec<ResolvedEntry> {
    let mut merged = Vec::new();
    let mut needs_separator = false;
    for section in sections {
        for entry in section {
            if matches!(entry, ResolvedEntry::Separator) {
                needs_separator = !merged.is_empty();
            } else {
                if needs_separator {
                    merged.push(ResolvedEntry::Separator);
                    needs_separator = false;
                }
                merged.push(entry);
            }
        }
        needs_separator = !merged.is_empty();
    }
    merged
}

// Earlier configurations assume a real path for unscoped commands, including
// launch working directories. Require explicit opt-in on the item or its group.
fn custom_available(action: &ItemAction, ctx: &MenuContext, virtual_opt_in: bool) -> bool {
    if ctx.is_virtual() {
        return virtual_opt_in && action.supports_virtual();
    }
    !action.is_creation() || crate::create::destination(ctx).is_some()
}

fn resolve_custom(
    rules: &[MenuItemRule],
    evaluation: &Evaluation<'_>,
    fill: &impl Fn(&str) -> String,
    parent_virtual: bool,
) -> Sections {
    let mut resolved = Sections::default();
    for rule in rules
        .iter()
        .filter(|rule| rule.enabled && evaluation.matches_condition(&rule.condition))
    {
        let virtual_opt_in =
            parent_virtual || rule.condition.targets.contains(&TargetKind::Virtual);
        let entry = match rule.kind {
            RuleKind::Separator => ResolvedEntry::Separator,
            RuleKind::Item => {
                let Some(action) = &rule.action else { continue };
                if !custom_available(action, evaluation.ctx, virtual_opt_in) {
                    continue;
                }
                ResolvedEntry::Action(ResolvedAction {
                    id: rule.id.clone(),
                    title: fill(&rule.title),
                    icon: rule.icon.as_deref().map(fill),
                    native_icon: None,
                    enabled: true,
                    checked: false,
                    origin: ResolvedOrigin::Custom {
                        rule_id: rule.id.clone(),
                        action: action.clone(),
                    },
                    breadcrumb: Vec::new(),
                })
            }
            RuleKind::SubMenu => {
                let children =
                    resolve_custom(&rule.children, evaluation, fill, virtual_opt_in).into_entries();
                if children.is_empty() {
                    continue;
                }
                ResolvedEntry::SubMenu(ResolvedSubMenu {
                    deferred_index: None,
                    id: rule.id.clone(),
                    title: fill(&rule.title),
                    icon: rule.icon.as_deref().map(fill),
                    native_icon: None,
                    enabled: true,
                    children,
                })
            }
        };
        resolved.section(rule.position).push(entry);
    }
    resolved
}

enum NativePlacement<'a> {
    Section(MenuPosition),
    Group {
        title: &'a str,
        icon: Option<&'a str>,
    },
}

struct ActiveRule<'a> {
    rule: &'a NativeItemRule,
    find: find::TitleFilter,
    title_key: Option<String>,
}

fn active_native_rules<'a>(
    config: &'a AremConfig,
    evaluation: &Evaluation<'_>,
) -> Vec<ActiveRule<'a>> {
    config
        .native_rules
        .iter()
        .filter(|rule| rule.enabled && evaluation.matches_condition(&rule.condition))
        .filter_map(|rule| {
            Some(ActiveRule {
                rule,
                find: find::TitleFilter::compile(&rule.find).ok()?,
                title_key: rule.title.as_deref().map(native_title_key),
            })
        })
        .collect()
}

fn level_rules<'r, 'a>(
    items: &[NativeMenuItem],
    rules: &'r [ActiveRule<'a>],
    parents: &[&NativeMenuItem],
) -> Vec<(&'r ActiveRule<'a>, bool)> {
    // Scope once per level, before any display-only renaming or regrouping.
    rules
        .iter()
        .filter(|active| {
            active
                .rule
                .parent_path
                .as_deref()
                .is_none_or(|path| parent_path_matches(path, parents))
        })
        .map(|active| {
            // A fallback label must not also edit an unrelated sibling when
            // the requested verb is already present at this level.
            let supplied = active
                .rule
                .verb
                .as_deref()
                .map(verb_name)
                .is_some_and(|wanted| {
                    items.iter().any(|item| {
                        !item.is_separator
                            && item
                                .explicit_verb()
                                .is_some_and(|actual| wanted.eq_ignore_ascii_case(actual))
                    })
                });
            (active, supplied)
        })
        .collect()
}

/// Rules matching an original snapshot row, in application order. Indices
/// include separators and precede all reordering, renaming and grouping.
/// A hidden ancestor prevents any rules on its descendants from running.
pub fn matching_native_rules<'a>(
    config: &'a AremConfig,
    ctx: &MenuContext,
    path: &[usize],
) -> Vec<&'a NativeItemRule> {
    if !config.enabled || !config.behavior.show_native_items || path.is_empty() {
        return Vec::new();
    }
    let rules = active_native_rules(config, &Evaluation::new(ctx));
    let filter = apps::Filter::new(&config.behavior.hidden_menus, ctx);
    let mut parents = Vec::new();
    let mut items = ctx.native_items.as_slice();
    for (depth, &index) in path.iter().enumerate() {
        let Some(item) = items.get(index).filter(|item| !item.is_separator) else {
            return Vec::new();
        };
        let title = item.display_title();
        if let Some((scope, set)) = filter.and_then(|f| f.level(&parents))
            && set.contains(&apps::key(scope, &title))
        {
            return Vec::new();
        }
        let normalized = std::cell::OnceCell::new();
        let mut matched = Vec::new();
        for (active, supplied) in level_rules(items, &rules, &parents) {
            if native_matches(
                active,
                item,
                &title,
                &normalized,
                supplied,
                parents.last().copied(),
            ) {
                matched.push(active.rule);
                if active.rule.operation == NativeOperation::Hide {
                    break;
                }
            }
        }
        if depth + 1 == path.len() {
            return matched;
        }
        if matched
            .last()
            .is_some_and(|rule| rule.operation == NativeOperation::Hide)
        {
            return Vec::new();
        }
        parents.push(item);
        items = &item.children;
    }
    Vec::new()
}

struct NativeRow<'a> {
    index: usize,
    placement: NativePlacement<'a>,
    entry: ResolvedEntry,
    keep: bool,
    separator: Option<SeparatorPosition>,
}

struct RelativeMove<'a> {
    order: usize,
    source: usize,
    title: &'a str,
    after: bool,
}

fn has_unique_button(action: &ResolvedAction, buttons: &[ResolvedQuickAction]) -> bool {
    // QuickCommands verifies that the original ID is unique in the snapshot,
    // including hidden/disabled rows. Also reject duplicate button bindings.
    action.enabled
        && buttons
            .iter()
            .filter(|button| button.enabled && button.origin.as_ref() == Some(&action.origin))
            .count()
            == 1
}

fn entry_enabled(entry: &ResolvedEntry) -> bool {
    match entry {
        ResolvedEntry::Action(action) => action.enabled,
        ResolvedEntry::SubMenu(submenu) => submenu.enabled,
        ResolvedEntry::Separator => false,
    }
}

/// Resolve against original sibling labels, then move the already resolved
/// rows. A changed or ambiguous menu must not redirect a saved placement.
fn apply_moves(
    items: &[NativeMenuItem],
    rows: &mut Vec<NativeRow<'_>>,
    mut moves: Vec<RelativeMove<'_>>,
) {
    if moves.is_empty() {
        return;
    }
    let unique_index = |title: &str| {
        let mut found = items.iter().enumerate().filter(|(_, item)| {
            !item.is_separator && title_matches(title, item, &item.display_title())
        });
        let (index, _) = found.next()?;
        found.next().is_none().then_some(index)
    };
    moves.sort_unstable_by_key(|m| m.order);
    for matching in moves.chunk_by(|a, b| a.order == b.order) {
        // A verb rule could select multiple rows even with distinct labels.
        let &[
            RelativeMove {
                source,
                title,
                after,
                ..
            },
        ] = matching
        else {
            continue;
        };
        let Some(anchor) = unique_index(title) else {
            continue;
        };
        if source == anchor || unique_index(&items[source].display_title()) != Some(source) {
            continue;
        }
        let position = |index| {
            rows.iter()
                .position(|row| row.index == index && entry_enabled(&row.entry))
        };
        let (Some(from), Some(to)) = (position(source), position(anchor)) else {
            continue;
        };
        let (NativePlacement::Section(a), NativePlacement::Section(b)) =
            (&rows[from].placement, &rows[to].placement)
        else {
            continue;
        };
        if a != b {
            continue;
        }
        rows[from].keep = true;
        rows[to].keep = true;
        let row = rows.remove(from);
        rows.insert(to - usize::from(from < to) + usize::from(after), row);
    }
}

fn append_native(
    entries: &mut Vec<ResolvedEntry>,
    entry: ResolvedEntry,
    separator: Option<SeparatorPosition>,
) {
    use SeparatorPosition::{After, Before, Both};
    if matches!(separator, Some(Before | Both)) {
        entries.push(ResolvedEntry::Separator);
    }
    entries.push(entry);
    if matches!(separator, Some(After | Both)) {
        entries.push(ResolvedEntry::Separator);
    }
}

fn resolve_native<'a>(
    items: &'a [NativeMenuItem],
    rules: &[ActiveRule<'_>],
    filter: Option<apps::Filter<'_>>,
    parents: &mut Vec<&'a NativeMenuItem>,
    parent_enabled: bool,
    compact: &[ResolvedQuickAction],
    fill: &impl Fn(&str) -> String,
) -> Sections {
    let level_rules = level_rules(items, rules, parents);
    let hidden = filter.and_then(|f| f.level(parents));
    let mut rows = Vec::with_capacity(items.len());
    let mut moves = Vec::new();
    'items: for (index, item) in items.iter().enumerate() {
        if item.is_separator {
            rows.push(NativeRow {
                index,
                placement: NativePlacement::Section(MenuPosition::Middle),
                entry: ResolvedEntry::Separator,
                keep: true,
                separator: None,
            });
            continue;
        }
        let base_title = item.display_title();
        if let Some((scope, set)) = hidden
            && set.contains(&apps::key(scope, &base_title))
        {
            continue;
        }
        let normalized = std::cell::OnceCell::new();
        let mut title = base_title.clone();
        let mut icon = None;
        let mut explicit_builtin_icon = false;
        let mut placement = NativePlacement::Section(MenuPosition::Middle);
        let mut keep = item.checked;
        let mut separator = None;
        for (order, (active, _)) in
            level_rules
                .iter()
                .enumerate()
                .filter(|(_, (active, supplied))| {
                    native_matches(
                        active,
                        item,
                        &base_title,
                        &normalized,
                        *supplied,
                        parents.last().copied(),
                    )
                })
        {
            let rule = active.rule;
            match &rule.operation {
                NativeOperation::Hide => continue 'items,
                NativeOperation::Rename {
                    new_title,
                    new_icon,
                } => {
                    keep = true;
                    title = fill(new_title);
                    if let Some(new_icon) = new_icon {
                        let resolved_icon = fill(new_icon);
                        explicit_builtin_icon = icon_skip::is_builtin_icon_key(&resolved_icon);
                        icon = Some(resolved_icon);
                    }
                }
                NativeOperation::MoveToSubmenu {
                    submenu_title,
                    submenu_icon,
                } => {
                    placement = NativePlacement::Group {
                        title: submenu_title,
                        icon: submenu_icon.as_deref(),
                    };
                }
                NativeOperation::PromoteToTop => {
                    placement = NativePlacement::Section(MenuPosition::Top)
                }
                NativeOperation::PinToBottom => {
                    placement = NativePlacement::Section(MenuPosition::Bottom)
                }
                NativeOperation::PlaceBefore { title } | NativeOperation::PlaceAfter { title } => {
                    moves.push(RelativeMove {
                        order,
                        source: index,
                        title,
                        after: matches!(rule.operation, NativeOperation::PlaceAfter { .. }),
                    })
                }
                NativeOperation::AddSeparator { position } => {
                    keep = true;
                    separator = Some(*position);
                }
            }
        }
        // A truncated/empty submenu can look like a leaf. Explorer reserves
        // zero for dismissal and Arem cannot invoke a command with that ID.
        let deferred_index = (item.deferred && parents.is_empty()).then_some(index);
        let submenu = deferred_index.is_some() || !item.children.is_empty();
        let enabled = parent_enabled && item.enabled && (submenu || item.is_command());
        let entry = if !submenu {
            ResolvedEntry::Action(ResolvedAction {
                id: format!("native:{}", item.command_id),
                title,
                icon,
                native_icon: (!explicit_builtin_icon)
                    .then(|| item.icon_rgba.clone())
                    .flatten(),
                enabled,
                checked: item.checked,
                origin: native_origin(item),
                breadcrumb: Vec::new(),
            })
        } else {
            parents.push(item);
            let children =
                resolve_native(&item.children, rules, filter, parents, enabled, &[], fill)
                    .into_entries();
            parents.pop();
            if children.is_empty() && deferred_index.is_none() {
                continue;
            }
            ResolvedEntry::SubMenu(ResolvedSubMenu {
                deferred_index,
                id: format!("native-submenu:{}:{index}", item.command_id),
                title,
                icon,
                native_icon: (!explicit_builtin_icon)
                    .then(|| item.icon_rgba.clone())
                    .flatten(),
                enabled,
                children,
            })
        };
        rows.push(NativeRow {
            index,
            entry,
            placement,
            keep,
            separator,
        });
    }

    apply_moves(items, &mut rows, moves);
    let mut resolved = Sections::default();
    let mut groups = HashMap::new();
    for NativeRow {
        entry,
        placement,
        keep,
        separator,
        ..
    } in rows
    {
        match placement {
            NativePlacement::Section(position) => match entry {
                ResolvedEntry::Action(action) if !keep && has_unique_button(&action, compact) => {
                    resolved.compacted_actions.push(action)
                }
                _ => append_native(resolved.section(position), entry, separator),
            },
            NativePlacement::Group { title, icon } => {
                let title = fill(title);
                let group = *groups.entry(title.to_lowercase()).or_insert_with(|| {
                    let index = resolved.middle.len();
                    resolved
                        .middle
                        .push(ResolvedEntry::SubMenu(ResolvedSubMenu {
                            deferred_index: None,
                            id: format!("native-group:{title}"),
                            title,
                            icon: icon.map(fill),
                            native_icon: None,
                            enabled: false,
                            children: Vec::new(),
                        }));
                    index
                });
                if let ResolvedEntry::SubMenu(submenu) = &mut resolved.middle[group] {
                    submenu.enabled |= entry_enabled(&entry);
                    if submenu.icon.is_none() {
                        submenu.icon = icon.map(fill);
                    }
                    append_native(&mut submenu.children, entry, separator);
                }
            }
        }
    }
    // Synthetic groups bypass Sections::into_entries, so normalize them here too.
    for index in groups.into_values() {
        if let ResolvedEntry::SubMenu(submenu) = &mut resolved.middle[index]
            && submenu
                .children
                .iter()
                .any(|entry| matches!(entry, ResolvedEntry::Separator))
        {
            submenu.children = join_sections([std::mem::take(&mut submenu.children)]);
        }
    }
    resolved
}

fn native_origin(item: &NativeMenuItem) -> ResolvedOrigin {
    ResolvedOrigin::Native {
        command_id: item.command_id,
        verb: item.verb.clone(),
    }
}

fn title_matches(wanted: &str, item: &NativeMenuItem, display: &str) -> bool {
    let wanted = native_title_key(wanted);
    // Studio accepts display text as well as a copied raw Explorer label.
    !wanted.is_empty()
        && (wanted == native_title_key(display)
            || (wanted.contains('&') && wanted == native_title_key(&item.raw_title)))
}

fn parent_path_matches(path: &[String], parents: &[&NativeMenuItem]) -> bool {
    path.len() == parents.len()
        && path.iter().zip(parents).all(|(segment, parent)| {
            let segment = segment.trim();
            if let Some((prefix, verb)) = segment.split_once(':')
                && prefix.eq_ignore_ascii_case("verb")
            {
                let verb = verb_name(verb);
                !verb.is_empty()
                    && parent
                        .effective_verb()
                        .is_some_and(|actual| verb.eq_ignore_ascii_case(actual))
            } else {
                title_matches(segment, parent, &parent.display_title())
            }
        })
}

fn native_matches(
    active: &ActiveRule<'_>,
    item: &NativeMenuItem,
    base_title: &str,
    normalized: &std::cell::OnceCell<String>,
    supplied: bool,
    parent: Option<&NativeMenuItem>,
) -> bool {
    let rule = active.rule;
    let wanted = rule
        .verb
        .as_deref()
        .map(verb_name)
        .filter(|v| !v.is_empty());
    if !rule.find.is_empty() {
        if !active
            .find
            .matches(normalized.get_or_init(|| native_title_key(base_title)))
        {
            return false;
        }
        if wanted.is_none() && rule.title.is_none() {
            return true;
        }
    }
    if let Some(wanted) = wanted {
        if let Some(actual) = item.explicit_verb() {
            return wanted.eq_ignore_ascii_case(actual);
        }
        if supplied {
            return false;
        }
        if infer_rule_verb(parent, base_title)
            .is_some_and(|actual| wanted.eq_ignore_ascii_case(actual))
        {
            return true;
        }
    }
    active.title_key.as_ref().is_some_and(|title| {
        !title.is_empty()
            && (title == normalized.get_or_init(|| native_title_key(base_title))
                || (title.contains('&') && *title == native_title_key(&item.raw_title)))
    })
}

/// Build once per snapshot, including after a deferred branch is loaded.
struct QuickCommands<'a> {
    items: &'a [NativeMenuItem],
    by_verb: HashMap<String, QuickMatch<'a>>,
}

struct QuickMatch<'a> {
    // Prefer supplied verbs to title guesses, then root commands to extensions.
    rank: (bool, bool),
    unique: Option<(&'a NativeMenuItem, bool)>,
}

impl<'a> QuickCommands<'a> {
    fn new(items: &'a [NativeMenuItem]) -> Self {
        let mut commands = Self {
            items,
            by_verb: HashMap::new(),
        };
        commands.collect(items, true, true);
        commands
    }

    fn collect(&mut self, items: &'a [NativeMenuItem], parent_enabled: bool, root: bool) {
        for item in items.iter().filter(|item| !item.is_separator) {
            let enabled = parent_enabled && item.enabled;
            if !item.children.is_empty() {
                self.collect(&item.children, enabled, false);
                continue;
            }
            if !item.is_command() {
                continue;
            }
            let Some(verb) = item.effective_verb() else {
                continue;
            };
            let rank = (item.explicit_verb().is_some(), root);
            let unique = Some((item, enabled));
            self.by_verb
                .entry(verb.to_ascii_lowercase())
                .and_modify(|best| {
                    // Never resolve a tie by order or enabled state. An
                    // ambiguous verb also blocks all lower-ranked fallbacks.
                    if rank > best.rank {
                        *best = QuickMatch { rank, unique };
                    } else if rank == best.rank {
                        best.unique = None;
                    }
                })
                .or_insert(QuickMatch { rank, unique });
        }
    }

    fn find(&self, verb: &str) -> Option<(&'a NativeMenuItem, bool)> {
        let verb = verb_name(verb);
        let best = self.by_verb.get(&verb.to_ascii_lowercase()).or_else(|| {
            // Localized aliases apply only to the six standard shortcuts.
            // Keep arbitrary extension verbs opaque.
            let alias = infer_verb(&native_display_title(verb))?;
            match alias {
                "cut" | "copy" | "paste" | "rename" | "delete" | "properties" => {
                    self.by_verb.get(alias)
                }
                _ => None,
            }
        })?;
        best.unique
            .filter(|(item, _)| NativeMenuItem::unique_command_id(self.items, item.command_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MatchCondition, QuickAction, SelectionMode, TargetKind};

    fn native(id: u32, title: &str, verb: Option<&str>) -> NativeMenuItem {
        NativeMenuItem {
            command_id: id,
            raw_title: title.into(),
            verb: verb.map(str::to_owned),
            ..NativeMenuItem::default()
        }
    }

    fn native_rule(verb: &str, operation: NativeOperation) -> NativeItemRule {
        NativeItemRule {
            id: verb.into(),
            enabled: true,
            verb: Some(verb.into()),
            title: None,
            find: Vec::new(),
            parent_path: None,
            condition: MatchCondition::default(),
            operation,
        }
    }

    fn custom(id: &str, title: &str, kind: RuleKind) -> MenuItemRule {
        MenuItemRule {
            id: id.into(),
            title: title.into(),
            icon: None,
            enabled: true,
            kind,
            position: MenuPosition::Middle,
            condition: MatchCondition::default(),
            action: (kind == RuleKind::Item).then(|| ItemAction::CopyText {
                template: "@sel.path".into(),
            }),
            children: Vec::new(),
        }
    }

    fn assert_clean(entries: &[ResolvedEntry]) {
        assert_ne!(entries.first(), Some(&ResolvedEntry::Separator));
        assert_ne!(entries.last(), Some(&ResolvedEntry::Separator));
        assert!(
            entries
                .windows(2)
                .all(|pair| pair != [ResolvedEntry::Separator, ResolvedEntry::Separator])
        );
        for entry in entries {
            if let ResolvedEntry::SubMenu(submenu) = entry {
                assert_clean(&submenu.children);
            }
        }
    }

    #[test]
    fn virtual_menu_preserves_native_ids_and_requires_explicit_custom_targets() {
        use crate::{BuiltinCommand, ExecutionError, UiLocale, execute_custom_action};

        for locale in [UiLocale::EnUs, UiLocale::ZhCn] {
            let ctx = MenuContext::sample_virtual_for(locale);
            let mut config = crate::default_nilesoft_config_for(locale);
            let original = MenuEngine::resolve(&config, &ctx, None).filter_flat("");
            assert!(
                original
                    .iter()
                    .all(|row| matches!(row.origin, ResolvedOrigin::Native { .. }))
            );
            assert!(original.iter().any(|row| matches!(&row.origin, ResolvedOrigin::Native { command_id: 0x1030, verb: Some(v) } if v == "emptyrecyclebin")));
            let mut group = custom("virtual-group", "Virtual", RuleKind::SubMenu);
            group.condition.targets = vec![TargetKind::Virtual];
            let mut copy = custom("copy-id", "@sel.virtual_id", RuleKind::Item);
            copy.action = Some(ItemAction::CopyText {
                template: "@sel.virtual_id".into(),
            });
            group.children.push(copy);
            for action in [
                ItemAction::Builtin {
                    command: BuiltinCommand::CopyPaths,
                },
                ItemAction::Builtin {
                    command: BuiltinCommand::MoveToFolder,
                },
                ItemAction::CreateFolder {
                    name: "test".into(),
                },
            ] {
                assert!(matches!(
                    execute_custom_action(&action, &ctx, None),
                    Err(ExecutionError::FilesystemRequired)
                ));
                let mut blocked = custom("blocked", "Blocked", RuleKind::Item);
                blocked.action = Some(action);
                group.children.push(blocked);
            }
            config.quick_actions = vec![
                QuickAction {
                    id: "empty".into(),
                    title: "Empty".into(),
                    icon: None,
                    enabled: true,
                    condition: group.condition.clone(),
                    target: QuickActionTarget::NativeVerb("emptyrecyclebin".into()),
                },
                QuickAction {
                    id: "blocked".into(),
                    title: "Blocked".into(),
                    icon: None,
                    enabled: true,
                    condition: group.condition.clone(),
                    target: QuickActionTarget::Custom(ItemAction::Builtin {
                        command: BuiltinCommand::FileSha256,
                    }),
                },
            ];
            config.items.push(group);
            let result = MenuEngine::resolve(&config, &ctx, None);
            assert_eq!(result.quick_actions.len(), 1);
            assert!(matches!(
                result.quick_actions[0].origin,
                Some(ResolvedOrigin::Native {
                    command_id: 0x1030,
                    ..
                })
            ));
            let rows = result.filter_flat("");
            let custom = rows
                .iter()
                .filter(|row| matches!(row.origin, ResolvedOrigin::Custom { .. }))
                .collect::<Vec<_>>();
            assert_eq!(custom.len(), 1);
            assert_eq!(custom[0].title, "recycle_bin");
        }
    }

    #[test]
    fn resolves_custom_rules_and_searches_nested_labels() {
        let separator = custom("divider", "", RuleKind::Separator);
        let mut child = custom("copy", "Copy @sel.name", RuleKind::Item);
        child.condition = MatchCondition {
            targets: vec![TargetKind::File],
            where_expr: Some("key.shift".into()),
            ..MatchCondition::default()
        };
        let items = vec![
            separator.clone(),
            custom("paste", "Paste @clipboard", RuleKind::Item),
            separator.clone(),
            separator.clone(),
            MenuItemRule {
                children: vec![separator.clone(), child, separator.clone()],
                ..custom("tools", "Dev Tools", RuleKind::SubMenu)
            },
            separator,
        ];
        let config = AremConfig {
            items,
            ..AremConfig::default()
        };
        let menu = MenuEngine::resolve(&config, &MenuContext::sample_shift_file(), Some("note"));
        assert_clean(&menu.entries);
        assert_eq!(menu.filter_flat("paste note")[0].id, "paste");
        let matched = menu.filter_flat("DEV main.rs");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].path_label(), "Dev Tools › Copy main.rs");
        assert!(
            matches!(&matched[0].origin, ResolvedOrigin::Custom { rule_id, action: ItemAction::CopyText { template } } if rule_id == "copy" && template == "@sel.path")
        );
        assert_eq!(
            menu.filter_flat("open with code")[0].path_label(),
            "Open with › Visual Studio Code"
        );
        assert!(
            MenuEngine::resolve(&config, &MenuContext::sample_file(), None)
                .filter_flat("dev tools")
                .is_empty()
        );
    }

    #[test]
    fn applies_native_edits_groups_and_positions_without_losing_ids() {
        let sep = NativeMenuItem {
            is_separator: true,
            ..NativeMenuItem::default()
        };
        let ctx = MenuContext {
            native_items: vec![
                sep.clone(),
                native(10, "&Open", Some("open")),
                sep.clone(),
                native(11, "&Share", Some("share")),
                sep.clone(),
                native(12, "Rena&me", Some("rename")),
                native(13, "&Copy", Some("copy")),
                native(14, "P&roperties", Some("properties")),
                sep,
            ],
            ..MenuContext::sample_file()
        };
        let group = || NativeOperation::MoveToSubmenu {
            submenu_title: "File Tools".into(),
            submenu_icon: Some("folder".into()),
        };
        let config = AremConfig {
            native_rules: vec![
                native_rule("open", NativeOperation::PromoteToTop),
                native_rule("share", NativeOperation::Hide),
                native_rule(
                    "rename",
                    NativeOperation::Rename {
                        new_title: "Change name".into(),
                        new_icon: Some("edit".into()),
                    },
                ),
                native_rule("rename", group()),
                native_rule("copy", group()),
                native_rule("properties", NativeOperation::PinToBottom),
            ],
            items: vec![MenuItemRule {
                position: MenuPosition::Top,
                ..custom("a", "Custom top", RuleKind::Item)
            }],
            ..AremConfig::default()
        };
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert_clean(&menu.entries);
        let all = menu.filter_flat("");
        assert_eq!(
            all.iter()
                .map(|action| action.title.as_str())
                .collect::<Vec<_>>(),
            ["Open", "Custom top", "Change name", "Copy", "Properties"]
        );
        let grouped = menu.filter_flat("file tools");
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].icon.as_deref(), Some("edit"));
        assert_eq!(
            grouped[0].origin,
            ResolvedOrigin::Native {
                command_id: 12,
                verb: Some("rename".into())
            }
        );
        assert!(menu.filter_flat("share").is_empty());
        assert!(menu.entries.iter().any(|entry| matches!(entry, ResolvedEntry::SubMenu(group) if group.title == "File Tools" && group.icon.as_deref() == Some("folder"))));
    }

    #[test]
    fn scopes_same_named_commands_to_original_parents_before_renaming_and_grouping() {
        let config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "rename-parent"
            title = "工具"
            operation = { type = "rename", new_title = "Tools" }
            [[native_rules]]
            id = "rename-copy"
            parent_path = ["工具", "Edit"]
            title = "Copy"
            operation = { type = "rename", new_title = "Duplicate" }
            [[native_rules]]
            id = "group-copy"
            parent_path = ["工具", "Edit"]
            verb = "copy"
            operation = { type = "move_to_submenu", submenu_title = "Group" }
            [[native_rules]]
            id = "hide-root-copy"
            parent_path = []
            verb = "copy"
            operation = { type = "hide" }
            "#,
        )
        .unwrap();
        assert_eq!(
            AremConfig::from_toml_str(&config.to_toml_pretty().unwrap()).unwrap(),
            config
        );
        let copy = |id| native(id, "&Copy\tCtrl+C", Some("copy"));
        let edit = |id| NativeMenuItem {
            children: vec![copy(id)],
            ..native(0, "&Edit…", None)
        };
        let ctx = MenuContext {
            native_items: vec![
                copy(1),
                NativeMenuItem {
                    enabled: false,
                    children: vec![edit(2)],
                    ..native(0, "工具(&T)", None)
                },
                NativeMenuItem {
                    children: vec![edit(3)],
                    ..native(0, "Other", None)
                },
                edit(4),
            ],
            ..MenuContext::default()
        };
        let menu = MenuEngine::resolve(&config, &ctx, None);
        let results = menu.filter_flat("");
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].path_label(), "Tools › Edit… › Group › Duplicate");
        assert_eq!(results[0].id, "native:2");
        assert!(!results[0].enabled);
        assert_eq!(results[1].path_label(), "Other › Edit… › Copy");
        assert!(results[1].enabled);
        assert_eq!(results[2].path_label(), "Edit… › Copy");
    }

    #[test]
    fn scoped_identity_does_not_escape_its_original_submenu() {
        let mut config = AremConfig::default();
        config
            .native_rules
            .push(native_rule("sendto.zip", NativeOperation::Hide));
        for locale in [crate::UiLocale::EnUs, crate::UiLocale::ZhCn] {
            let mut ctx = MenuContext::sample_file_for(locale);
            let zip = ctx.native_items[5].children[0].clone();
            ctx.native_items[1].children.push(zip.clone());
            ctx.native_items.push(zip.clone());
            assert_eq!(matching_native_rules(&config, &ctx, &[5, 0]).len(), 1);
            assert!(matching_native_rules(&config, &ctx, &[1, 4]).is_empty());
            assert!(matching_native_rules(&config, &ctx, &[ctx.native_items.len() - 1]).is_empty());
            assert_eq!(
                MenuEngine::resolve(&config, &ctx, None)
                    .filter_flat(&zip.title)
                    .len(),
                2
            );
            ctx.native_items[5].children[0].verb = Some("vendor.zip".into());
            assert!(matching_native_rules(&config, &ctx, &[5, 0]).is_empty());
        }
    }

    #[test]
    fn parent_verbs_work_across_locales_without_matching_an_unrelated_submenu() {
        let config = AremConfig {
            native_rules: vec![NativeItemRule {
                parent_path: Some(vec!["verb:OPENWITH".into()]),
                title: Some("Visual Studio Code".into()),
                ..native_rule("code", NativeOperation::Hide)
            }],
            ..AremConfig::default()
        };
        for locale in [crate::UiLocale::ZhCn, crate::UiLocale::EnUs] {
            let mut ctx = MenuContext::sample_file_for(locale);
            let mut other = ctx.native_items[1].clone();
            other.verb = Some("other".into());
            other.children[0].command_id = 42;
            ctx.native_items.push(other);
            let menu = MenuEngine::resolve(&config, &ctx, None);
            let matches = menu.filter_flat("Visual Studio Code");
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].id, "native:42");
        }
    }

    #[test]
    fn find_groups_dynamic_bandizip_titles_on_the_original_path() {
        let config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "rename"
            title = 'Compress to "R&D.zip"'
            operation = { type = "rename", new_title = "Create archive" }
            [[native_rules]]
            id = "bandizip"
            parent_path = ["Bandizip"]
            find = ['!*private*', '压缩为 "*.zip"', 'Compress to "*.ZIP"', '!*hidden*']
            operation = { type = "move_to_submenu", submenu_title = "Archives" }
        "#,
        )
        .unwrap();
        assert_eq!(
            AremConfig::from_toml_str(&config.to_toml_pretty().unwrap()).unwrap(),
            config
        );
        let ctx = MenuContext {
            native_items: vec![
                NativeMenuItem {
                    children: vec![
                        native(1, "  &Compress to \"R&&D.zip\"…\tCtrl+Z", Some("bz.zip")),
                        native(2, "压缩为 \"月报.ZIP\"（&Z）...", None),
                        native(3, "Compress to \"PRIVATE.zip\"", None),
                        native(4, "压缩为 \"hidden.zip\"", None),
                        native(5, "压缩为 \"月报.7z\"", None),
                    ],
                    ..native(0, "&Bandizip", None)
                },
                native(6, "压缩为 \"月报.ZIP\"", None),
            ],
            ..Default::default()
        };
        let ids = |path: &[usize]| {
            matching_native_rules(&config, &ctx, path)
                .into_iter()
                .map(|rule| rule.id.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&[0, 0]), ["rename", "bandizip"]);
        assert_eq!(ids(&[0, 1]), ["bandizip"]);
        for path in [&[0, 2][..], &[0, 3], &[0, 4], &[1]] {
            assert!(ids(path).is_empty());
        }
        let menu = MenuEngine::resolve(&config, &ctx, None);
        let rows = menu.filter_flat("");
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].path_label(), "Bandizip › Archives › Create archive");
        assert_eq!(
            rows[0].origin,
            native_origin(&ctx.native_items[0].children[0])
        );
        assert_eq!(rows[1].breadcrumb, ["Bandizip", "Archives"]);
        assert!(
            rows[2..]
                .iter()
                .all(|r| !r.breadcrumb.iter().any(|s| s == "Archives"))
        );
    }

    #[test]
    fn find_narrows_existing_selectors_and_preserves_verb_precedence() {
        let mut config = AremConfig {
            native_rules: vec![NativeItemRule {
                title: Some("Copy".into()),
                find: vec!["C*".into()],
                ..native_rule("copy", NativeOperation::Hide)
            }],
            ..Default::default()
        };
        let ctx = MenuContext {
            native_items: vec![
                native(1, "Copy", None),
                native(2, "Copier", Some("COPY")),
                native(3, "复制", Some("copy")),
                native(4, "Copy", Some("other")),
                native(5, "Copy archive", None),
            ],
            ..Default::default()
        };
        let check_hidden = |config: &AremConfig, hidden: &[usize]| {
            let rows = MenuEngine::resolve(config, &ctx, None).filter_flat("");
            for (i, item) in ctx.native_items.iter().enumerate() {
                assert_eq!(
                    matching_native_rules(config, &ctx, &[i]).is_empty(),
                    !hidden.contains(&i)
                );
                assert_eq!(
                    rows.iter().any(|r| r.origin == native_origin(item)),
                    !hidden.contains(&i)
                );
            }
        };
        check_hidden(&config, &[1]);
        config.native_rules[0].find.clear();
        check_hidden(&config, &[1, 2]);
        config.native_rules[0].verb = None;
        check_hidden(&config, &[0, 3]);
        config.native_rules[0].find = vec!["C*".into()];
        check_hidden(&config, &[0, 3]);
        config.native_rules[0].find = vec!["Copier".into()];
        check_hidden(&config, &[]);
        config.native_rules[0].find = vec!["!other".into()];
        check_hidden(&config, &[]);
    }

    #[test]
    fn inspector_reports_only_reached_rules_on_the_original_path() {
        let mut config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "inactive"
            condition = { where_expr = "key.shift" }
            verb = "copy"
            operation = { type = "hide" }
            [[native_rules]]
            id = "disabled"
            enabled = false
            verb = "copy"
            operation = { type = "hide" }
            [[native_rules]]
            id = "first"
            parent_path = ["verb:openwith"]
            verb = "copy"
            title = "Duplicate"
            operation = { type = "rename", new_title = "First" }
            [[native_rules]]
            id = "last"
            title = "Copy"
            operation = { type = "hide" }
            [[native_rules]]
            id = "unreachable"
            verb = "copy"
            operation = { type = "pin_to_bottom" }
        "#,
        )
        .unwrap();
        let ctx = MenuContext {
            native_items: vec![NativeMenuItem {
                children: vec![
                    native(1, "Duplicate", None),
                    NativeMenuItem {
                        is_separator: true,
                        ..Default::default()
                    },
                    native(2, "&Copy", Some("COPY")),
                ],
                ..native(0, "打开方式(&H)", None)
            }],
            ..Default::default()
        };
        assert_eq!(
            matching_native_rules(&config, &ctx, &[0, 2])
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "last"]
        );
        for path in [&[][..], &[0, 0], &[0, 1], &[0, 3], &[1]] {
            assert!(matching_native_rules(&config, &ctx, path).is_empty());
        }
        assert_eq!(
            MenuEngine::resolve(&config, &ctx, None).filter_flat("")[0].id,
            "native:1"
        );
        config
            .native_rules
            .push(native_rule("openwith", NativeOperation::Hide));
        assert!(matching_native_rules(&config, &ctx, &[0, 2]).is_empty());
        config.behavior.show_native_items = false;
        assert!(matching_native_rules(&config, &ctx, &[0]).is_empty());
    }

    #[test]
    fn place_before_uses_original_labels_and_keeps_invocation_and_deferred_indices() {
        let mut config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "rename"
            title = "Alpha"
            operation = { type = "rename", new_title = "First" }
            [[native_rules]]
            id = "move-submenu"
            verb = "sendto"
            operation = { type = "place_before", title = "Alpha" }
            [[native_rules]]
            id = "move-item"
            title = "Beta"
            operation = { type = "place_before", title = "发送到" }
        "#,
        )
        .unwrap();
        assert_eq!(
            AremConfig::from_toml_str(&config.to_toml_pretty().unwrap()).unwrap(),
            config
        );
        let ctx = MenuContext {
            native_items: vec![
                native(81, "&Alpha…", None),
                native(82, "Beta", None),
                NativeMenuItem {
                    deferred: true,
                    ..native(0, "发送到(&N)", None)
                },
            ],
            ..Default::default()
        };
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert!(matches!(&menu.entries[..], [
            ResolvedEntry::Action(beta),
            ResolvedEntry::SubMenu(send),
            ResolvedEntry::Action(alpha),
        ] if beta.id == "native:82" && send.deferred_index == Some(2) && alpha.title == "First"));
        config.native_rules.remove(1);
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert!(matches!(&menu.entries[0], ResolvedEntry::Action(alpha) if alpha.title == "First"));
    }

    #[test]
    fn place_after_works_in_both_directions_and_obeys_snapshot_conditions() {
        let mut config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "after"
            title = "A"
            parent_path = []
            condition = { selection = "single", extensions = ["txt"], where_expr = "key.shift" }
            operation = { type = "place_after", title = "C" }
        "#,
        )
        .unwrap();
        let mut ctx = MenuContext {
            native_items: vec![
                native(1, "A", None),
                native(2, "B", None),
                native(3, "C", None),
            ],
            paths: vec![r"C:\demo.TXT".into()],
            ..Default::default()
        };
        let titles = |config: &AremConfig, ctx: &MenuContext| {
            MenuEngine::resolve(config, ctx, None)
                .filter_flat("")
                .into_iter()
                .map(|a| a.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(&config, &ctx), ["A", "B", "C"]);
        ctx.shift_down = true;
        assert_eq!(titles(&config, &ctx), ["B", "C", "A"]);
        ctx.paths.push(r"C:\more.txt".into());
        assert_eq!(titles(&config, &ctx), ["A", "B", "C"]);
        ctx.paths = vec![r"C:\demo.pdf".into()];
        assert_eq!(titles(&config, &ctx), ["A", "B", "C"]);
        ctx.paths = vec![r"C:\demo.txt".into()];
        config.native_rules[0].title = Some("C".into());
        config.native_rules[0].operation = NativeOperation::PlaceAfter { title: "A".into() };
        assert_eq!(titles(&config, &ctx), ["A", "C", "B"]);
        ctx.native_items.push(native(4, "A", None));
        assert_eq!(titles(&config, &ctx), ["A", "B", "C", "A"]);
    }

    #[test]
    fn separators_follow_their_command_and_collapse_at_group_edges() {
        let mut config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "frame"
            title = "B"
            operation = { type = "add_separator", position = "both" }
        "#,
        )
        .unwrap();
        assert_eq!(
            AremConfig::from_toml_str(&config.to_toml_pretty().unwrap()).unwrap(),
            config
        );
        let ctx = MenuContext {
            native_items: vec![
                native(1, "A", Some("a")),
                native(2, "B", Some("b")),
                native(3, "C", Some("c")),
            ],
            ..Default::default()
        };
        use ResolvedEntry::{Action, Separator, SubMenu};
        assert!(
            matches!(&MenuEngine::resolve(&config,&ctx,None).entries[..],
            [Action(_),Separator,Action(b),Separator,Action(_)] if b.id=="native:2")
        );
        for (verb, position) in [
            ("a", SeparatorPosition::After),
            ("c", SeparatorPosition::Before),
        ] {
            config.native_rules.push(native_rule(
                verb,
                NativeOperation::AddSeparator { position },
            ));
        }
        for verb in ["a", "b", "c"] {
            config.native_rules.push(native_rule(
                verb,
                NativeOperation::MoveToSubmenu {
                    submenu_title: "Tools".into(),
                    submenu_icon: None,
                },
            ));
        }
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert!(
            matches!(&menu.entries[..], [SubMenu(sub)] if matches!(&sub.children[..],
            [Action(_),Separator,Action(_),Separator,Action(_)]))
        );
        config
            .native_rules
            .push(native_rule("a", NativeOperation::Hide));
        config
            .native_rules
            .push(native_rule("c", NativeOperation::Hide));
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert!(
            matches!(&menu.entries[..], [SubMenu(sub)] if matches!(&sub.children[..],[Action(b)] if b.id=="native:2"))
        );
    }

    #[test]
    fn place_before_skips_ambiguous_disabled_hidden_and_cross_section_moves() {
        let config = AremConfig {
            native_rules: vec![native_rule(
                "source",
                NativeOperation::PlaceBefore {
                    title: "Target".into(),
                },
            )],
            ..Default::default()
        };
        let ctx = MenuContext {
            native_items: vec![
                native(1, "Target", Some("target")),
                native(2, "Middle", None),
                native(3, "Source", Some("source")),
            ],
            ..Default::default()
        };
        let unchanged = |config: &AremConfig, ctx: &MenuContext| {
            let mut baseline = config.clone();
            baseline.native_rules.remove(0);
            assert_eq!(
                MenuEngine::resolve(config, ctx, None),
                MenuEngine::resolve(&baseline, ctx, None)
            );
        };
        for index in [0, 2] {
            let mut disabled = ctx.clone();
            disabled.native_items[index].enabled = false;
            unchanged(&config, &disabled);
        }
        for extra in [
            native(4, "&Target…", None),
            native(5, "Source(&S)", None),
            native(6, "Another", Some("source")),
        ] {
            let mut ambiguous = ctx.clone();
            ambiguous.native_items.push(extra);
            unchanged(&config, &ambiguous);
        }
        for operation in [
            NativeOperation::Hide,
            NativeOperation::PinToBottom,
            NativeOperation::MoveToSubmenu {
                submenu_title: "Group".into(),
                submenu_icon: None,
            },
        ] {
            let mut modified = config.clone();
            modified.native_rules.push(native_rule("target", operation));
            unchanged(&modified, &ctx);
        }
    }

    #[test]
    fn compact_preserves_edits_and_nested_commands_and_restores_search_results() {
        let mut config = crate::default_nilesoft_config();
        config.items.clear();
        config.native_rules = vec![
            native_rule(
                "cut",
                NativeOperation::Rename {
                    new_title: "Clip".into(),
                    new_icon: None,
                },
            ),
            native_rule(
                "copy",
                NativeOperation::MoveToSubmenu {
                    submenu_title: "Tools".into(),
                    submenu_icon: None,
                },
            ),
            native_rule(
                "rename",
                NativeOperation::PlaceBefore {
                    title: "Delete".into(),
                },
            ),
        ];
        let mut ctx = MenuContext::sample_file();
        ctx.native_items.push(NativeMenuItem {
            children: vec![native(55, "Paste", Some("paste"))],
            ..native(0, "More", None)
        });
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert!(menu.quick_actions.iter().all(|action| action.enabled));
        assert_clean(&menu.entries);
        assert_eq!(menu.compacted_actions.len(), 1);
        assert_eq!(menu.compacted_actions[0].title, "Properties");
        assert_eq!(menu.filter_flat("propeRTies"), menu.compacted_actions);
        let visible: Vec<_> = menu
            .filter_flat("")
            .iter()
            .map(ResolvedAction::path_label)
            .collect();
        for name in ["Clip", "Tools › Copy", "More › Paste", "Rename", "Delete"] {
            assert!(visible.iter().any(|title| title == name));
        }
        assert!(!visible.iter().any(|title| title == "Properties"));
    }

    #[test]
    fn compact_requires_one_active_native_button_with_a_unique_command_id() {
        let mut config = crate::default_nilesoft_config();
        config.items.clear();
        config.native_rules.clear();
        config
            .quick_actions
            .retain(|quick| quick.id == "quick-copy");
        let mut ctx = MenuContext {
            native_items: vec![native(1, "Copy", None)],
            ..Default::default()
        };
        assert!(MenuEngine::resolve(&config, &ctx, None).entries.is_empty());
        let remains = |config: &AremConfig, ctx: &MenuContext| {
            let menu = MenuEngine::resolve(config, ctx, None);
            assert!(menu.compacted_actions.is_empty());
            assert!(
                matches!(&menu.entries[0], ResolvedEntry::Action(action) if action.id == "native:1")
            );
        };
        let check = |change: fn(&mut AremConfig)| {
            let mut changed = config.clone();
            change(&mut changed);
            remains(&changed, &ctx);
        };
        check(|c| c.enabled = false);
        check(|c| c.behavior.compact_quick_actions = false);
        check(|c| c.behavior.show_quick_actions = false);
        check(|c| c.quick_actions.clear());
        check(|c| c.quick_actions[0].enabled = false);
        check(|c| c.quick_actions[0].condition.where_expr = Some("key.shift".into()));
        check(|c| {
            c.quick_actions[0].target = QuickActionTarget::Custom(ItemAction::CopyText {
                template: "Copy".into(),
            })
        });
        check(|c| c.quick_actions.push(c.quick_actions[0].clone()));
        ctx.native_items.push(NativeMenuItem {
            enabled: false,
            children: vec![native(1, "Another", None)],
            ..native(0, "Other", None)
        });
        remains(&config, &ctx);
    }

    #[test]
    fn resolves_unc_selections_without_merging_arguments_or_leaking_single_file_rules() {
        let mut batch = custom("batch", "@sel.count in @sel.dir", RuleKind::Item);
        batch.condition = MatchCondition {
            selection: SelectionMode::Multiple,
            extensions: vec![".txt".into()],
            ..MatchCondition::default()
        };
        batch.action = Some(ItemAction::Launch {
            program: "example.exe".into(),
            args: vec!["@sel.paths".into()],
            working_dir: Some("@sel.dir".into()),
            admin: false,
            hidden: false,
            for_each: false,
        });
        let mut single = custom("one", "@sel.name", RuleKind::Item);
        single.condition.selection = SelectionMode::Single;
        let config = AremConfig {
            items: vec![single, batch],
            ..AremConfig::default()
        };
        let directory = r"\\server\共享目录\Team Files";
        let mut ctx = MenuContext {
            targets: vec![TargetKind::File],
            paths: vec![
                format!(r"{directory}\文件 1.TXT"),
                format!(r"{directory}\2.txt"),
            ],
            ..MenuContext::default()
        };
        let actions = MenuEngine::resolve(&config, &ctx, None).filter_flat("");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, format!("2 in {directory}"));
        let ResolvedOrigin::Custom { action, .. } = &actions[0].origin else {
            panic!("expected the batch action");
        };
        let plans = crate::build_command_plan(action, &ctx, None).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].args, ctx.paths);
        assert_eq!(plans[0].working_dir.as_deref(), Some(directory));

        ctx.paths[1] = format!(r"{directory}\2.csv");
        assert!(MenuEngine::resolve(&config, &ctx, None).entries.is_empty());
        ctx.paths.pop();
        let actions = MenuEngine::resolve(&config, &ctx, None).filter_flat("");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "文件 1.TXT");
    }

    #[test]
    fn multi_selection_rename_uses_only_the_command_offered_by_the_current_menu() {
        let config = crate::default_nilesoft_config();
        let mut ctx = MenuContext::sample_multi_select();
        let rename = |ctx: &MenuContext| {
            MenuEngine::resolve(&config, ctx, None)
                .quick_actions
                .into_iter()
                .find(|quick| quick.id == "quick-rename")
                .unwrap()
        };
        let absent = rename(&ctx);
        assert!(!absent.enabled);
        assert_eq!(absent.origin, None);
        for (id, title, verb, enabled) in [
            (42, "Change name", Some("rename"), true),
            (97, "Rena&me\tF2", None, false),
            (18, "重命名(&M)\tF2", None, true),
            (51, "更名(&M)\tF2", None, true),
        ] {
            let mut command = native(id, title, verb);
            command.enabled = enabled;
            ctx.native_items = vec![command];
            let quick = rename(&ctx);
            let menu = MenuEngine::resolve(&config, &ctx, None);
            let original = native_origin(&ctx.native_items[0]);
            assert_eq!(
                menu.filter_flat("")
                    .iter()
                    .any(|row| row.origin == original),
                !enabled
            );
            let actions = menu.filter_flat(&ctx.native_items[0].display_title());
            let row = actions.iter().find(|row| row.origin == original).unwrap();
            assert_eq!(quick.origin.as_ref(), Some(&row.origin), "{title}");
            assert_eq!(quick.enabled, enabled, "{title}");
            assert_eq!(row.enabled, enabled, "{title}");
        }
    }

    #[test]
    fn search_keeps_checked_state_independent_of_disabled_ancestors() {
        let mut ctx = MenuContext::sample_background();
        let view = &mut ctx.native_items[0];
        view.enabled = false;
        let checked = native_origin(&view.children[1]);
        let config = AremConfig {
            native_rules: vec![NativeItemRule {
                title: Some("Details".into()),
                parent_path: Some(vec!["View".into()]),
                ..native_rule(
                    "details",
                    NativeOperation::Rename {
                        new_title: "Columns".into(),
                        new_icon: None,
                    },
                )
            }],
            ..AremConfig::default()
        };
        let menu = MenuEngine::resolve(&config, &ctx, None);
        let results = menu.filter_flat("view columns");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].origin, checked);
        assert!(results[0].checked);
        assert!(!results[0].enabled);
        assert!(!menu.filter_flat("view large")[0].checked);
    }

    #[test]
    fn an_empty_submenu_is_never_invokable_as_command_zero() {
        let context = MenuContext {
            native_items: vec![native(0, "Rename", Some("rename"))],
            ..Default::default()
        };
        assert!(
            QuickCommands::new(&context.native_items)
                .find("rename")
                .is_none()
        );
        let menu = MenuEngine::resolve(&AremConfig::default(), &context, None);
        assert!(!menu.filter_flat("Rename")[0].enabled);
    }

    #[test]
    fn conflicting_commands_disable_only_the_ambiguous_shortcut() {
        for verb in [Some("delete"), None] {
            let ctx = MenuContext {
                native_items: vec![
                    native(1, "&Delete\tDel", verb),
                    native(2, "删除(&D)", verb),
                    native(3, "L&öschen", verb),
                    native(4, "Copier", None),
                ],
                ..MenuContext::sample_file()
            };
            let menu = MenuEngine::resolve(&crate::default_nilesoft_config(), &ctx, None);
            let delete = menu
                .quick_actions
                .iter()
                .find(|q| q.id == "quick-delete")
                .unwrap();
            assert!(!delete.enabled);
            assert_eq!(delete.origin, None);
            let copy = menu
                .quick_actions
                .iter()
                .find(|q| q.id == "quick-copy")
                .unwrap();
            assert_eq!(copy.origin, Some(native_origin(&ctx.native_items[3])));
            let rows = menu.filter_flat("");
            assert_eq!(menu.compacted_actions.len(), 1);
            assert_eq!(
                menu.compacted_actions[0].origin,
                native_origin(&ctx.native_items[3])
            );
            for original in &ctx.native_items[..3] {
                assert!(
                    rows.iter()
                        .any(|r| r.enabled && r.origin == native_origin(original))
                );
            }
        }
    }

    #[test]
    fn ambiguous_nested_verbs_do_not_fall_back_to_a_different_root_label() {
        let branch = |id, enabled| NativeMenuItem {
            enabled,
            children: vec![native(id, "Duplicate", Some("COPY"))],
            ..native(0, "Extension", None)
        };
        let mut items = vec![
            native(1, "コピー(&C)", None),
            branch(2, false),
            branch(3, true),
        ];
        assert_eq!(QuickCommands::new(&items).find("copy"), None);
        items.pop();
        assert_eq!(
            QuickCommands::new(&items).find("copy"),
            Some((&items[1].children[0], false))
        );
        items.push(native(4, "Custom", Some("copy\tCtrl+C")));
        assert_eq!(
            QuickCommands::new(&items).find("复制(&C)\tCtrl+C"),
            Some((&items[2], true))
        );
        items.push(native(4, "Another command", Some("other")));
        assert_eq!(QuickCommands::new(&items).find("copy"), None);
    }

    #[test]
    fn a_rule_uses_the_label_only_at_levels_missing_its_verb() {
        let config = AremConfig {
            native_rules: vec![NativeItemRule {
                title: Some("Preview".into()),
                ..native_rule("preview", NativeOperation::Hide)
            }],
            ..Default::default()
        };
        let ctx = MenuContext {
            native_items: vec![
                native(1, "&Preview", None),
                native(2, "Vorschau", Some("PREVIEW\tAlt+P")),
                NativeMenuItem {
                    children: vec![native(3, "Preview", None)],
                    ..native(0, "Tools", None)
                },
            ],
            ..Default::default()
        };
        let rows = MenuEngine::resolve(&config, &ctx, None).filter_flat("");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "native:1");
    }

    #[test]
    fn localized_verbs_and_raw_labels_match_rules_without_overriding_real_verbs() {
        let rule = NativeItemRule {
            parent_path: Some(vec!["VERB:openwith".into()]),
            title: Some("Rename".into()),
            ..native_rule("rename", NativeOperation::Hide)
        };
        let mut parent = NativeMenuItem {
            children: vec![
                native(11, "名前の変更（&M） …\tF2", None),
                native(12, "Rena&me", Some("extension.rename")),
                native(13, "R&&D", None),
                native(14, "RD", None),
            ],
            ..native(0, "Ö&ffnen mit…", None)
        };
        assert!(parent_path_matches(
            rule.parent_path.as_ref().unwrap(),
            &[&parent]
        ));
        assert!(parent_path_matches(&["Ö&ffnen mit".into()], &[&parent]));
        parent.verb = Some("extension.open".into());
        assert!(!parent_path_matches(
            rule.parent_path.as_ref().unwrap(),
            &[&parent]
        ));
        parent.verb = None;
        let config = AremConfig {
            native_rules: vec![
                rule,
                NativeItemRule {
                    verb: None,
                    title: Some("R&D".into()),
                    ..native_rule("literal", NativeOperation::Hide)
                },
            ],
            ..AremConfig::default()
        };
        let ctx = MenuContext {
            native_items: vec![parent],
            ..Default::default()
        };
        let rows = MenuEngine::resolve(&config, &ctx, None).filter_flat("");
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["native:12", "native:14"]
        );
    }

    #[test]
    fn known_shortcuts_and_invalid_ids_never_identify_a_command_by_themselves() {
        let items = [
            native(1, "Delete (1)\tDel", None),
            native(2, "Delete permanently\tDel", None),
            native(3, "D&&elete", None),
            native(u32::MAX, "Delete", Some("delete")),
            NativeMenuItem {
                deferred: true,
                ..native(4, "Delete", Some("delete"))
            },
        ];
        assert_eq!(QuickCommands::new(&items).find("delete"), None);
    }

    #[test]
    fn quick_actions_choose_root_verbs_and_reject_conflicting_title_fallbacks() {
        let items = [
            NativeMenuItem {
                children: vec![native(1, "Copy", Some("copy"))],
                ..native(0, "Other", None)
            },
            NativeMenuItem {
                enabled: false,
                ..native(2, "复制", Some("copy"))
            },
            native(3, "Paste", Some("paste-special")),
        ];
        assert_eq!(
            QuickCommands::new(&items).find("copy"),
            Some((&items[1], false))
        );
        assert_eq!(
            QuickCommands::new(&items).find("复制"),
            Some((&items[1], false))
        );
        assert_eq!(QuickCommands::new(&items).find("paste"), None);
    }

    #[test]
    fn quick_actions_prefer_verbs_and_fall_back_to_localized_nested_titles() {
        let ctx = MenuContext {
            native_items: vec![
                native(1, "复&制(&C)\tCtrl+C", None),
                native(2, "Duplicate", Some("COPY")),
                NativeMenuItem {
                    children: vec![native(3, "粘贴（&V）…", None)],
                    enabled: false,
                    ..native(0, "Edit", None)
                },
                native(4, "&Properties…", None),
            ],
            ..MenuContext::default()
        };
        let quick_actions = ["copy", "paste", "properties", "rename"]
            .into_iter()
            .map(|verb| QuickAction {
                id: verb.into(),
                title: verb.into(),
                icon: None,
                enabled: true,
                condition: MatchCondition::default(),
                target: QuickActionTarget::NativeVerb(verb.into()),
            })
            .collect();
        let config = AremConfig {
            quick_actions,
            ..AremConfig::default()
        };
        let menu = MenuEngine::resolve(&config, &ctx, None);
        let ids: Vec<_> = menu
            .quick_actions
            .iter()
            .map(|action| match action.origin {
                Some(ResolvedOrigin::Native { command_id, .. }) => Some(command_id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [Some(2), Some(3), Some(4), None]);
        assert!(!menu.quick_actions[1].enabled);
        assert!(!menu.quick_actions[3].enabled);
        assert!(!menu.filter_flat("粘贴")[0].enabled);
    }
}
