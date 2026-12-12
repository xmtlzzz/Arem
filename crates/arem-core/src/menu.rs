//! Deterministic merging of configured actions and the menu supplied by Explorer.

use std::cell::LazyCell;
use std::collections::HashMap;

use crate::config::{
    AremConfig, ItemAction, MenuItemRule, MenuPosition, NativeItemRule, NativeOperation,
    QuickActionTarget, RuleKind,
};
use crate::context::{
    MenuContext, MenuIconData, NativeMenuItem, infer_verb, native_display_title, native_title_key,
};
use crate::eval::{expand_template, matches_condition};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedMenu {
    pub quick_actions: Vec<ResolvedQuickAction>,
    pub entries: Vec<ResolvedEntry>,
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
        let fill = |text: &str| expand_template(text, ctx, clipboard);
        let quick_actions = if config.enabled && config.behavior.show_quick_actions {
            let commands = LazyCell::new(|| QuickCommands::new(&ctx.native_items));
            config
                .quick_actions
                .iter()
                .filter(|quick| quick.enabled && matches_condition(&quick.condition, ctx))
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
            custom = resolve_custom(&config.items, ctx, &fill);
            if config.behavior.show_native_items {
                let active_rules: Vec<_> = config
                    .native_rules
                    .iter()
                    .filter(|rule| rule.enabled && matches_condition(&rule.condition, ctx))
                    .collect();
                native = resolve_native(
                    &ctx.native_items,
                    &active_rules,
                    &mut Vec::new(),
                    true,
                    &fill,
                );
            }
        } else {
            native = resolve_native(&ctx.native_items, &[], &mut Vec::new(), true, &fill);
        }
        ResolvedMenu {
            quick_actions,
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
        found
    }
}

#[derive(Default)]
struct Sections {
    top: Vec<ResolvedEntry>,
    middle: Vec<ResolvedEntry>,
    bottom: Vec<ResolvedEntry>,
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

fn resolve_custom(
    rules: &[MenuItemRule],
    ctx: &MenuContext,
    fill: &impl Fn(&str) -> String,
) -> Sections {
    let mut resolved = Sections::default();
    for rule in rules
        .iter()
        .filter(|rule| rule.enabled && matches_condition(&rule.condition, ctx))
    {
        let entry = match rule.kind {
            RuleKind::Separator => ResolvedEntry::Separator,
            RuleKind::Item => {
                let Some(action) = &rule.action else { continue };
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
                let children = resolve_custom(&rule.children, ctx, fill).into_entries();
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

fn resolve_native<'a>(
    items: &'a [NativeMenuItem],
    rules: &[&NativeItemRule],
    parents: &mut Vec<&'a NativeMenuItem>,
    parent_enabled: bool,
    fill: &impl Fn(&str) -> String,
) -> Sections {
    // Scope once per level, before any display-only renaming or regrouping.
    let level_rules: Vec<_> = rules
        .iter()
        .copied()
        .filter(|rule| {
            rule.parent_path
                .as_deref()
                .is_none_or(|path| parent_path_matches(path, parents))
        })
        .map(|rule| {
            // A fallback label must not also edit an unrelated sibling when
            // the requested verb is already present at this level.
            let supplied = rule.verb.as_deref().map(verb_name).is_some_and(|wanted| {
                items.iter().any(|item| {
                    !item.is_separator
                        && explicit_verb(item)
                            .is_some_and(|actual| wanted.eq_ignore_ascii_case(actual))
                })
            });
            (rule, supplied)
        })
        .collect();
    let mut resolved = Sections::default();
    let mut groups = HashMap::new();
    'items: for (index, item) in items.iter().enumerate() {
        if item.is_separator {
            resolved.middle.push(ResolvedEntry::Separator);
            continue;
        }
        let base_title = item.display_title();
        let mut title = base_title.clone();
        let mut icon = None;
        let mut placement = NativePlacement::Section(MenuPosition::Middle);
        for (rule, _) in level_rules
            .iter()
            .filter(|(rule, supplied)| native_matches(rule, item, &base_title, *supplied))
        {
            match &rule.operation {
                NativeOperation::Hide => continue 'items,
                NativeOperation::Rename {
                    new_title,
                    new_icon,
                } => {
                    title = fill(new_title);
                    if let Some(new_icon) = new_icon {
                        icon = Some(fill(new_icon));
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
                native_icon: item.icon_rgba.clone(),
                enabled,
                checked: item.checked,
                origin: native_origin(item),
                breadcrumb: Vec::new(),
            })
        } else {
            parents.push(item);
            let children =
                resolve_native(&item.children, rules, parents, enabled, fill).into_entries();
            parents.pop();
            if children.is_empty() && deferred_index.is_none() {
                continue;
            }
            ResolvedEntry::SubMenu(ResolvedSubMenu {
                deferred_index,
                id: format!("native-submenu:{}:{index}", item.command_id),
                title,
                icon,
                native_icon: item.icon_rgba.clone(),
                enabled,
                children,
            })
        };
        match placement {
            NativePlacement::Section(position) => resolved.section(position).push(entry),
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
                    submenu.enabled |= enabled;
                    if submenu.icon.is_none() {
                        submenu.icon = icon.map(fill);
                    }
                    submenu.children.push(entry);
                }
            }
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

fn verb_name(verb: &str) -> &str {
    verb.split('\t').next().unwrap_or_default().trim()
}

fn explicit_verb(item: &NativeMenuItem) -> Option<&str> {
    item.verb
        .as_deref()
        .map(verb_name)
        .filter(|v| !v.is_empty())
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
                    && explicit_verb(parent)
                        .or_else(|| infer_verb(&parent.display_title()))
                        .is_some_and(|actual| verb.eq_ignore_ascii_case(actual))
            } else {
                title_matches(segment, parent, &parent.display_title())
            }
        })
}

fn native_matches(
    rule: &NativeItemRule,
    item: &NativeMenuItem,
    base_title: &str,
    supplied: bool,
) -> bool {
    if let Some(wanted) = rule
        .verb
        .as_deref()
        .map(verb_name)
        .filter(|v| !v.is_empty())
    {
        if let Some(actual) = explicit_verb(item) {
            return wanted.eq_ignore_ascii_case(actual);
        }
        if supplied {
            return false;
        }
        if infer_verb(base_title).is_some_and(|actual| wanted.eq_ignore_ascii_case(actual)) {
            return true;
        }
    }
    rule.title
        .as_deref()
        .is_some_and(|title| title_matches(title, item, base_title))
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
            let explicit = explicit_verb(item);
            let Some(verb) = explicit.or_else(|| infer_verb(&item.display_title())) else {
                continue;
            };
            let rank = (explicit.is_some(), root);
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
            let actions = MenuEngine::resolve(&config, &ctx, None).filter_flat("");
            let original = native_origin(&ctx.native_items[0]);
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
            for original in &ctx.native_items {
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
