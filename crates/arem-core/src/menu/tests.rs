use super::rules::parent_path_matches;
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

fn title_rule(id: &str, title: &str, operation: NativeOperation) -> NativeItemRule {
    NativeItemRule {
        id: id.into(),
        enabled: true,
        verb: None,
        title: Some(title.into()),
        find: Vec::new(),
        parent_path: None,
        condition: MatchCondition::default(),
        operation,
    }
}

fn branch(id: u32, title: &str, child_id: u32, child: &str) -> NativeMenuItem {
    NativeMenuItem {
        children: vec![native(child_id, child, None)],
        ..native(id, title, None)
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

#[test]
fn parent_scoped_rule_edits_only_its_branch_and_is_explained_per_row() {
    let ctx = MenuContext {
        targets: vec![TargetKind::Directory, TargetKind::Multiple],
        native_items: vec![
            branch(10, "Branch A", 101, "压缩文件夹"),
            branch(20, "Branch B", 201, "压缩文件夹"),
        ],
        ..MenuContext::default()
    };
    let config = AremConfig {
        native_rules: vec![NativeItemRule {
            parent_path: Some(vec!["Branch A".into()]),
            ..title_rule(
                "rename-a",
                "压缩文件夹",
                NativeOperation::Rename {
                    new_title: "压缩文件夹 (A)".into(),
                    new_icon: None,
                },
            )
        }],
        ..AremConfig::default()
    };
    let menu = MenuEngine::resolve(&config, &ctx, None);
    let [
        ResolvedEntry::SubMenu(first),
        ResolvedEntry::SubMenu(second),
    ] = menu.entries.as_slice()
    else {
        panic!("expected two native branches")
    };
    let [ResolvedEntry::Action(first_child)] = first.children.as_slice() else {
        panic!("expected the first branch child")
    };
    let [ResolvedEntry::Action(second_child)] = second.children.as_slice() else {
        panic!("expected the second branch child")
    };
    assert_eq!(first_child.title, "压缩文件夹 (A)");
    assert_eq!(second_child.title, "压缩文件夹");

    let first_explanation = explain_native_rules(&config, &ctx, &[0, 0]).unwrap();
    assert_eq!(first_explanation.display_title, "压缩文件夹");
    assert_eq!(first_explanation.parent_path, ["Branch A"]);
    assert_eq!(first_explanation.traces.len(), 1);
    assert_eq!(
        first_explanation.traces[0].outcome,
        RuleMatchOutcome::Matched {
            mode: RuleMatchMode::Title,
            parent_scoped: true,
            hit_order: 1,
        }
    );

    let second_explanation = explain_native_rules(&config, &ctx, &[1, 0]).unwrap();
    assert_eq!(second_explanation.display_title, "压缩文件夹");
    assert_eq!(second_explanation.parent_path, ["Branch B"]);
    assert_eq!(
        second_explanation.traces[0].outcome,
        RuleMatchOutcome::Unmatched {
            reason: RuleMissReason::ParentPathMismatch {
                expected: vec!["Branch A".into()],
                actual: vec!["Branch B".into()],
            },
        }
    );
    assert!(explain_native_rules(&config, &ctx, &[]).is_none());
    assert!(explain_native_rules(&config, &ctx, &[9]).is_none());
}

#[test]
fn explanation_reports_hit_order_and_rules_shadowed_by_an_earlier_hide() {
    let ctx = MenuContext {
        native_items: vec![native(1, "Rename", Some("rename"))],
        ..MenuContext::default()
    };
    let config = AremConfig {
        native_rules: vec![
            title_rule(
                "rename-first",
                "Rename",
                NativeOperation::Rename {
                    new_title: "Renamed".into(),
                    new_icon: None,
                },
            ),
            NativeItemRule {
                id: "hide".into(),
                ..native_rule("rename", NativeOperation::Hide)
            },
            title_rule("promote", "Rename", NativeOperation::PromoteToTop),
        ],
        ..AremConfig::default()
    };
    let explanation = explain_native_rules(&config, &ctx, &[0]).unwrap();
    assert_eq!(
        explanation.traces[0].outcome,
        RuleMatchOutcome::Matched {
            mode: RuleMatchMode::Title,
            parent_scoped: false,
            hit_order: 1,
        }
    );
    assert_eq!(
        explanation.traces[1].outcome,
        RuleMatchOutcome::Matched {
            mode: RuleMatchMode::Verb,
            parent_scoped: false,
            hit_order: 2,
        }
    );
    assert_eq!(
        explanation.traces[2].outcome,
        RuleMatchOutcome::ShadowedByHide {
            mode: RuleMatchMode::Title,
            parent_scoped: false,
            hide_rule_index: 1,
            hide_rule_id: "hide".into(),
        }
    );
    let matched = matching_native_rules(&config, &ctx, &[0]);
    assert_eq!(matched.len(), 2);
    assert_eq!(matched[1].id, "hide");
    assert!(MenuEngine::resolve(&config, &ctx, None).entries.is_empty());
}

#[test]
fn explanation_reports_every_selector_mode() {
    let ctx = MenuContext {
        native_items: vec![native(1, "Rename", Some("rename"))],
        ..MenuContext::default()
    };
    let mut find_glob = NativeItemRule {
        find: vec!["ren*".into()],
        ..title_rule("find-glob", "unused", NativeOperation::PromoteToTop)
    };
    find_glob.title = None;
    let mut find_and_verb = title_rule("find-verb", "unused", NativeOperation::PromoteToTop);
    find_and_verb.title = None;
    find_and_verb.verb = Some("rename".into());
    find_and_verb.find = vec!["ren*".into()];
    let mut find_and_title = title_rule("find-title", "Rename", NativeOperation::PromoteToTop);
    find_and_title.find = vec!["ren*".into()];
    let config = AremConfig {
        native_rules: vec![
            find_glob,
            find_and_verb,
            find_and_title,
            native_rule("rename", NativeOperation::PromoteToTop),
            title_rule("title", "Rename", NativeOperation::PromoteToTop),
        ],
        ..AremConfig::default()
    };
    let explanation = explain_native_rules(&config, &ctx, &[0]).unwrap();
    let modes = explanation
        .traces
        .iter()
        .map(|trace| match &trace.outcome {
            RuleMatchOutcome::Matched {
                mode, hit_order, ..
            } => Some((mode.clone(), *hit_order)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        modes,
        [
            Some((RuleMatchMode::FindGlob, 1)),
            Some((RuleMatchMode::FindAndVerb, 2)),
            Some((RuleMatchMode::FindAndTitle, 3)),
            Some((RuleMatchMode::Verb, 4)),
            Some((RuleMatchMode::Title, 5)),
        ]
    );
}

#[test]
fn explanation_reports_disabled_conditions_and_selector_mismatches() {
    let ctx = MenuContext {
        native_items: vec![
            native(1, "压缩文件夹", None),
            native(2, "Copy", Some("copy")),
        ],
        ..MenuContext::default()
    };
    let disabled = NativeItemRule {
        enabled: false,
        ..title_rule("disabled", "压缩文件夹", NativeOperation::PromoteToTop)
    };
    let mut conditional = title_rule("conditional", "压缩文件夹", NativeOperation::PromoteToTop);
    conditional.condition = MatchCondition {
        where_expr: Some("false".into()),
        ..MatchCondition::default()
    };
    let invalid_find = NativeItemRule {
        id: "invalid-find".into(),
        enabled: true,
        verb: None,
        title: None,
        find: vec!["!vetoed".into()],
        parent_path: None,
        condition: MatchCondition::default(),
        operation: NativeOperation::PromoteToTop,
    };
    let empty_selector = NativeItemRule {
        id: "empty".into(),
        enabled: true,
        verb: None,
        title: None,
        find: Vec::new(),
        parent_path: None,
        condition: MatchCondition::default(),
        operation: NativeOperation::PromoteToTop,
    };
    let mut find_mismatch = title_rule("find", "unused", NativeOperation::PromoteToTop);
    find_mismatch.title = None;
    find_mismatch.find = vec!["*zip*".into()];
    let mut verb_mismatch = native_rule("copy", NativeOperation::PromoteToTop);
    verb_mismatch.verb = Some("delete".into());
    let supplied = NativeItemRule {
        title: Some("压缩文件夹".into()),
        ..native_rule("copy", NativeOperation::PromoteToTop)
    };
    let config = AremConfig {
        native_rules: vec![
            disabled,
            conditional,
            invalid_find,
            empty_selector,
            find_mismatch,
            verb_mismatch,
            title_rule("title", "复制", NativeOperation::PromoteToTop),
            supplied,
        ],
        ..AremConfig::default()
    };
    let explanation = explain_native_rules(&config, &ctx, &[0]).unwrap();
    let reasons = explanation
        .traces
        .iter()
        .map(|trace| match &trace.outcome {
            RuleMatchOutcome::Unmatched { reason } => reason.clone(),
            other => panic!("expected an unmatched rule, got {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [
            RuleMissReason::RuleDisabled,
            RuleMissReason::ConditionNotMet,
            RuleMissReason::InvalidFindPattern,
            RuleMissReason::EmptySelector,
            RuleMissReason::FindMismatch,
            RuleMissReason::VerbMismatch {
                expected: "delete".into(),
                actual: None,
                supplied_elsewhere: false,
            },
            RuleMissReason::TitleMismatch {
                expected: "复制".into(),
                actual: "压缩文件夹".into(),
            },
            RuleMissReason::VerbMismatch {
                expected: "copy".into(),
                actual: None,
                supplied_elsewhere: true,
            },
        ]
    );
}

#[test]
fn explanation_reports_hidden_ancestors_from_filters_and_hide_rules() {
    let mut filtered = AremConfig {
        native_rules: vec![title_rule(
            "rename",
            "压缩文件夹",
            NativeOperation::Rename {
                new_title: "Renamed".into(),
                new_icon: None,
            },
        )],
        ..AremConfig::default()
    };
    filtered
        .behavior
        .hidden_menus
        .files
        .insert(apps::key(apps::Scope::Files, "Branch A"));
    let ctx = MenuContext {
        targets: vec![TargetKind::File],
        native_items: vec![branch(10, "Branch A", 101, "压缩文件夹")],
        ..MenuContext::default()
    };
    let explanation = explain_native_rules(&filtered, &ctx, &[0, 0]).unwrap();
    assert_eq!(
        explanation.ancestor_hidden,
        Some((0, "Branch A".into(), None))
    );
    assert_eq!(
        explanation.traces[0].outcome,
        RuleMatchOutcome::Unmatched {
            reason: RuleMissReason::AncestorHidden {
                depth: 0,
                title: "Branch A".into(),
                hidden_by_rule_index: None,
            },
        }
    );
    assert!(matching_native_rules(&filtered, &ctx, &[0, 0]).is_empty());

    let hidden_by_rule = AremConfig {
        native_rules: vec![
            title_rule("hide-branch", "Branch A", NativeOperation::Hide),
            title_rule(
                "rename",
                "压缩文件夹",
                NativeOperation::Rename {
                    new_title: "Renamed".into(),
                    new_icon: None,
                },
            ),
        ],
        ..AremConfig::default()
    };
    let explanation = explain_native_rules(&hidden_by_rule, &ctx, &[0, 0]).unwrap();
    assert_eq!(
        explanation.ancestor_hidden,
        Some((0, "Branch A".into(), Some(0)))
    );
    assert_eq!(
        explanation.traces[1].outcome,
        RuleMatchOutcome::Unmatched {
            reason: RuleMissReason::AncestorHidden {
                depth: 0,
                title: "Branch A".into(),
                hidden_by_rule_index: Some(0),
            },
        }
    );
    assert!(matching_native_rules(&hidden_by_rule, &ctx, &[0, 0]).is_empty());
}

#[test]
fn explanation_reports_globally_disabled_menus_before_any_rule() {
    let ctx = MenuContext {
        native_items: vec![native(1, "Rename", Some("rename"))],
        ..MenuContext::default()
    };
    let mut config = AremConfig {
        native_rules: vec![native_rule("rename", NativeOperation::PromoteToTop)],
        ..AremConfig::default()
    };
    config.enabled = false;
    let explanation = explain_native_rules(&config, &ctx, &[0]).unwrap();
    assert_eq!(
        explanation.traces[0].outcome,
        RuleMatchOutcome::Unmatched {
            reason: RuleMissReason::MenuDisabled,
        }
    );
    config.enabled = true;
    config.behavior.show_native_items = false;
    let explanation = explain_native_rules(&config, &ctx, &[0]).unwrap();
    assert_eq!(
        explanation.traces[0].outcome,
        RuleMatchOutcome::Unmatched {
            reason: RuleMissReason::NativeItemsDisabled,
        }
    );
    assert!(matching_native_rules(&config, &ctx, &[0]).is_empty());
}

#[test]
fn menu_resolution_honors_disabled_file_predicates() {
    let ctx = MenuContext {
        paths: vec![r"\\server\share\file.txt".into()],
        targets: vec![TargetKind::File],
        native_items: vec![native(1, "Rename", Some("rename"))],
        ..MenuContext::default()
    };
    let mut config = AremConfig {
        native_rules: vec![NativeItemRule {
            condition: MatchCondition {
                where_expr: Some("sel.probe_reason == 'network_path'".into()),
                ..MatchCondition::default()
            },
            ..native_rule(
                "rename",
                NativeOperation::Rename {
                    new_title: "Renamed".into(),
                    new_icon: None,
                },
            )
        }],
        ..AremConfig::default()
    };
    assert_eq!(matching_native_rules(&config, &ctx, &[0]).len(), 1);
    let menu = MenuEngine::resolve(&config, &ctx, None);
    let [ResolvedEntry::Action(row)] = menu.entries.as_slice() else {
        panic!("expected one native row")
    };
    assert_eq!(row.title, "Renamed");

    config.behavior.file_predicates = false;
    assert!(matching_native_rules(&config, &ctx, &[0]).is_empty());
    let explanation = explain_native_rules(&config, &ctx, &[0]).unwrap();
    assert_eq!(
        explanation.traces[0].outcome,
        RuleMatchOutcome::Unmatched {
            reason: RuleMissReason::ConditionNotMet,
        }
    );
    let menu = MenuEngine::resolve(&config, &ctx, None);
    let [ResolvedEntry::Action(row)] = menu.entries.as_slice() else {
        panic!("expected one native row")
    };
    assert_eq!(row.title, "Rename");
}
