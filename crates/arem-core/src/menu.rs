//! Deterministic merging of configured actions and the menu supplied by Explorer.

pub mod apps;
mod find;
pub mod icon_skip;
mod rules;
mod scene;
use rules::{ActiveRule, active_native_rules, level_rules, native_matches, title_matches};
pub use rules::{
    NativeRuleExplanation, RuleLookupTrace, RuleMatchMode, RuleMatchOutcome, RuleMissReason,
    explain_native_rules, matching_native_rules,
};
pub mod view;
pub use find::validate_native_find;
pub use icon_skip::{BUILTIN_ICON_KEYS, IconSkipManifest, is_builtin_icon_key};
pub use view::{
    IconSourceKind, MenuActionBinding, MenuActionRow, MenuCommandRef, MenuIconRef, MenuQuickButton,
    MenuSubMenuRow, MenuView, MenuViewItem,
};

use std::cell::LazyCell;
use std::collections::HashMap;

use crate::config::{
    AremConfig, ItemAction, MenuItemRule, MenuPosition, NativeItemRule, NativeOperation,
    QuickActionTarget, RuleKind, SeparatorPosition, TargetKind, UiLocale,
};
use crate::context::{
    MenuContext, MenuIconData, NativeMenuItem, infer_verb, native_display_title, verb_name,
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
        evaluation.set_file_predicates(config.behavior.file_predicates);
        let fill = |text: &str| evaluation.expand_template(text, clipboard);
        let deferred_root = deferred_root_placeholder(ctx);
        let quick_actions = if config.enabled && config.behavior.show_quick_actions {
            let commands = LazyCell::new(|| QuickCommands::new(&ctx.native_items));
            config
                .quick_actions
                .iter()
                .filter(|quick| {
                    deferred_root.is_none()
                        || !matches!(quick.target, QuickActionTarget::NativeVerb(_))
                })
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

        if let Some(root) = deferred_root {
            return resolve_deferred_root(config, ctx, evaluation, &fill, quick_actions, root);
        }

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

/// The fast-mode root placeholder is identified by capture metadata and structure, not its title.
fn deferred_root_placeholder(ctx: &MenuContext) -> Option<&NativeMenuItem> {
    let capture = ctx.capture.as_deref()?;
    if !capture.deferred_root {
        return None;
    }
    let [item] = ctx.native_items.as_slice() else {
        return None;
    };
    (item.deferred && item.enabled && item.command_id == 0 && !item.is_separator).then_some(item)
}

fn resolve_deferred_root(
    config: &AremConfig,
    ctx: &MenuContext,
    evaluation: &Evaluation<'_>,
    fill: &impl Fn(&str) -> String,
    quick_actions: Vec<ResolvedQuickAction>,
    root: &NativeMenuItem,
) -> ResolvedMenu {
    let mut custom = Sections::default();
    let mut native_children = Sections::default();
    if config.enabled {
        custom = resolve_custom(&config.items, evaluation, fill, false);
        if config.behavior.show_native_items {
            // Merged root contents keep original root-level parent paths and filters.
            let rules = active_native_rules(config, evaluation);
            let filter = apps::Filter::new(&config.behavior.hidden_menus, ctx);
            native_children = resolve_native(
                &root.children,
                &rules,
                filter,
                &mut Vec::new(),
                true,
                // Never compact native commands hidden inside the system menu.
                &[],
                fill,
            );
        }
        // Scene grouping may reorganize custom rows, but the system entry stays last.
        let mut no_native = Vec::new();
        scene::apply(&config.behavior, ctx, &mut custom, &mut no_native);
    } else if config.behavior.show_native_items {
        native_children =
            resolve_native(&root.children, &[], None, &mut Vec::new(), true, &[], fill);
    }
    let Sections {
        top,
        middle,
        bottom,
        compacted_actions,
    } = native_children;
    let children = join_sections([top, middle, bottom]);
    let system = if config.behavior.show_native_items {
        let title = match config.behavior.locale {
            UiLocale::ZhCn => "系统菜单",
            UiLocale::EnUs => "System menu",
        };
        vec![ResolvedEntry::SubMenu(ResolvedSubMenu {
            deferred_index: Some(0),
            id: "arem.system-menu".into(),
            title: title.into(),
            icon: None,
            native_icon: None,
            enabled: true,
            children,
        })]
    } else {
        Vec::new()
    };
    ResolvedMenu {
        quick_actions,
        compacted_actions,
        entries: join_sections([custom.top, custom.middle, custom.bottom, system]),
        search_enabled: config.enabled && config.behavior.enable_search,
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
mod tests;

#[cfg(test)]
mod deferred_root_tests;
