use super::*;
use crate::{
    MatchCondition, MenuCaptureStats, MenuScene, MenuView, MenuViewItem, QuickAction, UiLocale,
};

fn native(id: u32, title: &str, verb: Option<&str>) -> NativeMenuItem {
    NativeMenuItem {
        command_id: id,
        raw_title: title.into(),
        verb: verb.map(str::to_owned),
        ..NativeMenuItem::default()
    }
}

fn placeholder() -> NativeMenuItem {
    NativeMenuItem {
        deferred: true,
        enabled: true,
        command_id: 0,
        title: "System menu".into(),
        raw_title: "System menu".into(),
        ..NativeMenuItem::default()
    }
}

fn deferred_context(locale: UiLocale, native_items: Vec<NativeMenuItem>) -> MenuContext {
    let mut ctx = MenuContext::sample_file_for(locale);
    ctx.paths = vec![r"C:\Users\Alex\Documents\Report.TXT".into()];
    ctx.native_items = native_items;
    ctx.capture = Some(Box::new(MenuCaptureStats {
        deferred_root: true,
        ..MenuCaptureStats::default()
    }));
    ctx
}

fn custom_item(id: &str, title: &str, position: MenuPosition) -> MenuItemRule {
    MenuItemRule {
        id: id.into(),
        title: title.into(),
        icon: None,
        enabled: true,
        kind: RuleKind::Item,
        position,
        condition: MatchCondition::default(),
        action: Some(ItemAction::CopyText {
            template: "custom".into(),
        }),
        children: Vec::new(),
    }
}

fn custom_submenu(
    id: &str,
    title: &str,
    position: MenuPosition,
    children: Vec<MenuItemRule>,
) -> MenuItemRule {
    MenuItemRule {
        id: id.into(),
        title: title.into(),
        icon: None,
        enabled: true,
        kind: RuleKind::SubMenu,
        position,
        condition: MatchCondition::default(),
        action: None,
        children,
    }
}

fn quick_action(id: &str, title: &str, target: QuickActionTarget) -> QuickAction {
    QuickAction {
        id: id.into(),
        title: title.into(),
        icon: None,
        enabled: true,
        condition: MatchCondition::default(),
        target,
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

fn non_separator_titles(entries: &[ResolvedEntry]) -> Vec<&str> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            ResolvedEntry::Action(action) => Some(action.title.as_str()),
            ResolvedEntry::SubMenu(submenu) => Some(submenu.title.as_str()),
            ResolvedEntry::Separator => None,
        })
        .collect()
}

fn actions(entries: &[ResolvedEntry]) -> Vec<&ResolvedAction> {
    let mut found = Vec::new();
    for entry in entries {
        match entry {
            ResolvedEntry::Action(action) => found.push(action),
            ResolvedEntry::SubMenu(submenu) => found.extend(actions(&submenu.children)),
            ResolvedEntry::Separator => {}
        }
    }
    found
}

#[test]
fn deferred_root_shows_custom_items_and_quick_actions_before_localized_system_menu() {
    for (locale, expected_title) in [
        (UiLocale::EnUs, "System menu"),
        (UiLocale::ZhCn, "系统菜单"),
    ] {
        let mut config = AremConfig {
            items: vec![
                custom_item("custom-top", "Top custom", MenuPosition::Top),
                custom_submenu(
                    "custom-tools",
                    "Custom tools",
                    MenuPosition::Middle,
                    vec![custom_item(
                        "custom-child",
                        "Child custom",
                        MenuPosition::Middle,
                    )],
                ),
                custom_item("custom-bottom", "Bottom custom", MenuPosition::Bottom),
            ],
            quick_actions: vec![
                quick_action(
                    "native-quick",
                    "Native quick",
                    QuickActionTarget::NativeVerb("copy".into()),
                ),
                quick_action(
                    "custom-quick",
                    "Custom quick",
                    QuickActionTarget::Custom(ItemAction::CopyText {
                        template: "quick".into(),
                    }),
                ),
            ],
            ..AremConfig::default()
        };
        config.behavior.locale = locale;
        config.behavior.compact_quick_actions = true;

        let mut ctx = deferred_context(locale, vec![placeholder()]);
        let before = MenuEngine::resolve(&config, &ctx, None);
        assert_eq!(
            before
                .quick_actions
                .iter()
                .map(|quick| quick.id.as_str())
                .collect::<Vec<_>>(),
            ["custom-quick"]
        );
        assert!(before.quick_actions[0].enabled);
        assert!(matches!(
            before.quick_actions[0].origin.as_ref(),
            Some(ResolvedOrigin::Custom { .. })
        ));
        let before_actions = actions(&before.entries);
        assert_eq!(
            before_actions
                .iter()
                .map(|action| action.id.as_str())
                .collect::<Vec<_>>(),
            ["custom-top", "custom-child", "custom-bottom"]
        );
        assert_eq!(
            non_separator_titles(&before.entries),
            [
                "Top custom",
                "Custom tools",
                "Bottom custom",
                expected_title
            ]
        );
        let Some(ResolvedEntry::SubMenu(system_before)) = before.entries.last() else {
            panic!("system menu entry must be last");
        };
        assert_eq!(system_before.id, "arem.system-menu");
        assert_eq!(system_before.title, expected_title);
        assert_eq!(system_before.deferred_index, Some(0));
        assert!(system_before.enabled);
        assert!(system_before.children.is_empty());

        let view = MenuView::from_resolved(&before);
        let Some(MenuViewItem::SubMenu(system_view)) = view.items.last() else {
            panic!("system menu view must be last");
        };
        assert_eq!(system_view.id, "arem.system-menu");
        assert_eq!(system_view.title, expected_title);
        assert_eq!(system_view.deferred_index, Some(0));
        assert!(system_view.is_expandable());
        assert_eq!(view.deferred_submenus(), vec![0]);

        ctx.native_items[0].children = vec![
            native(10, "&Open", Some("open")),
            native(11, "&Copy", Some("copy")),
            native(12, "Paste", Some("paste")),
            NativeMenuItem {
                children: vec![native(14, "Nested", None)],
                ..native(13, "More", None)
            },
        ];
        let after = MenuEngine::resolve(&config, &ctx, None);
        assert_eq!(
            after
                .quick_actions
                .iter()
                .map(|quick| quick.id.as_str())
                .collect::<Vec<_>>(),
            ["custom-quick"]
        );
        assert!(after.compacted_actions.is_empty());
        assert_eq!(
            non_separator_titles(&after.entries),
            [
                "Top custom",
                "Custom tools",
                "Bottom custom",
                expected_title
            ]
        );
        let Some(ResolvedEntry::SubMenu(system_after)) = after.entries.last() else {
            panic!("system menu entry must stay last after root merge");
        };
        assert_eq!(system_after.id, system_before.id);
        assert_eq!(system_after.title, system_before.title);
        assert_eq!(system_after.deferred_index, Some(0));
        assert!(system_after.enabled);
        assert_eq!(
            non_separator_titles(&system_after.children),
            ["Open", "Copy", "Paste", "More"]
        );
        let native_rows = actions(&system_after.children);
        for id in ["native:10", "native:11", "native:12", "native:14"] {
            assert!(
                native_rows.iter().any(|action| action.id == id),
                "missing {id}"
            );
        }
        let Some(ResolvedEntry::SubMenu(more)) = system_after.children.iter().find(
            |entry| matches!(entry, ResolvedEntry::SubMenu(submenu) if submenu.title == "More"),
        ) else {
            panic!("More must stay a native submenu");
        };
        assert_eq!(more.id, "native-submenu:13:3");
        assert_eq!(non_separator_titles(&more.children), ["Nested"]);
        assert_eq!(actions(&more.children)[0].id, "native:14");
        assert_eq!(
            after.filter_flat("open")[0].path_label(),
            format!("{expected_title} › Open")
        );
    }
}

#[test]
fn deferred_root_applies_root_rules_hidden_apps_and_locale_inside_system_menu() {
    for (locale, expected_title) in [
        (UiLocale::EnUs, "System menu"),
        (UiLocale::ZhCn, "系统菜单"),
    ] {
        let mut config = AremConfig {
            items: vec![custom_item("custom", "Custom item", MenuPosition::Middle)],
            quick_actions: vec![
                quick_action(
                    "custom-quick",
                    "Custom quick",
                    QuickActionTarget::Custom(ItemAction::CopyText {
                        template: "quick".into(),
                    }),
                ),
                quick_action(
                    "native-quick",
                    "Native quick",
                    QuickActionTarget::NativeVerb("copy".into()),
                ),
            ],
            native_rules: vec![
                native_rule(
                    "open",
                    NativeOperation::Rename {
                        new_title: "OPEN_RENAMED".into(),
                        new_icon: Some("folder-open".into()),
                    },
                ),
                native_rule("share", NativeOperation::PinToBottom),
                native_rule("properties", NativeOperation::PromoteToTop),
                NativeItemRule {
                    id: "rename-notepad".into(),
                    enabled: true,
                    verb: None,
                    title: Some("Notepad".into()),
                    find: Vec::new(),
                    parent_path: Some(vec!["Open with".into()]),
                    condition: MatchCondition::default(),
                    operation: NativeOperation::Rename {
                        new_title: "NOTEPAD_RENAMED".into(),
                        new_icon: None,
                    },
                },
            ],
            ..AremConfig::default()
        };
        config.behavior.locale = locale;
        config.behavior.compact_quick_actions = true;
        config
            .behavior
            .hidden_menus
            .files
            .insert(apps::key(apps::Scope::Files, "Git Bash Here"));

        let root = NativeMenuItem {
            children: vec![
                native(10, "&Open", Some("open")),
                native(11, "Git Bash Here", Some("gitbash")),
                native(12, "&Share", Some("share")),
                NativeMenuItem {
                    children: vec![
                        native(21, "Visual Studio Code", None),
                        native(22, "Notepad", None),
                    ],
                    ..native(20, "Open with", None)
                },
                native(13, "P&roperties", Some("properties")),
                native(14, "Copy", Some("copy")),
                native(15, "Compress to ZIP file", None),
            ],
            ..placeholder()
        };
        let ctx = deferred_context(locale, vec![root]);
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert_eq!(
            menu.quick_actions
                .iter()
                .map(|quick| quick.id.as_str())
                .collect::<Vec<_>>(),
            ["custom-quick"]
        );
        assert_eq!(
            non_separator_titles(&menu.entries),
            ["Custom item", expected_title]
        );
        let Some(ResolvedEntry::SubMenu(system)) = menu.entries.last() else {
            panic!("system menu entry must be last");
        };
        assert_eq!(system.title, expected_title);
        assert_eq!(system.deferred_index, Some(0));
        assert!(system.enabled);
        assert_eq!(
            non_separator_titles(&system.children),
            [
                "Properties",
                "OPEN_RENAMED",
                "Open with",
                "Copy",
                "Compress to ZIP file",
                "Share"
            ]
        );
        assert!(
            !non_separator_titles(&system.children).contains(&"Git Bash Here"),
            "hidden application must stay inside the hidden filter scope"
        );
        let rows = actions(&system.children);
        let open = rows
            .iter()
            .find(|action| action.id == "native:10")
            .expect("renamed root item");
        assert_eq!(open.title, "OPEN_RENAMED");
        assert_eq!(open.icon.as_deref(), Some("folder-open"));
        let notepad = rows
            .iter()
            .find(|action| action.id == "native:22")
            .expect("renamed nested item");
        assert_eq!(notepad.title, "NOTEPAD_RENAMED");
        assert!(!rows.iter().any(|action| action.title == "Git Bash Here"));
        assert!(menu.compacted_actions.is_empty());

        config.behavior.show_native_items = false;
        let hidden_native = MenuEngine::resolve(&config, &ctx, None);
        assert_eq!(
            non_separator_titles(&hidden_native.entries),
            ["Custom item"]
        );
        assert!(
            hidden_native.entries.iter().all(
                |entry| !matches!(entry, ResolvedEntry::SubMenu(submenu) if submenu.id == "arem.system-menu")
            )
        );
        assert_eq!(
            hidden_native
                .quick_actions
                .iter()
                .map(|quick| quick.id.as_str())
                .collect::<Vec<_>>(),
            ["custom-quick"]
        );
    }
}

#[test]
fn deferred_root_fallback_keeps_normal_menu_path_and_requires_capture_plus_placeholder() {
    let mut config = AremConfig {
        items: vec![custom_item("custom", "Custom", MenuPosition::Middle)],
        quick_actions: vec![
            quick_action(
                "custom-quick",
                "Custom quick",
                QuickActionTarget::Custom(ItemAction::CopyText {
                    template: "quick".into(),
                }),
            ),
            quick_action(
                "native-quick",
                "Native quick",
                QuickActionTarget::NativeVerb("copy".into()),
            ),
        ],
        ..AremConfig::default()
    };
    config.behavior.locale = UiLocale::EnUs;

    let mut normal_ctx = deferred_context(
        UiLocale::EnUs,
        vec![
            native(10, "&Open", Some("open")),
            native(11, "&Copy", Some("copy")),
        ],
    );
    normal_ctx.capture = None;
    let normal = MenuEngine::resolve(&config, &normal_ctx, None);
    assert_eq!(
        non_separator_titles(&normal.entries),
        ["Custom", "Open", "Copy"]
    );
    assert_eq!(
        normal
            .quick_actions
            .iter()
            .map(|quick| quick.id.as_str())
            .collect::<Vec<_>>(),
        ["custom-quick", "native-quick"]
    );
    assert!(normal.quick_actions[1].enabled);
    assert!(matches!(
        normal.quick_actions[1].origin.as_ref(),
        Some(ResolvedOrigin::Native {
            command_id,
            ..
        }) if *command_id == 11
    ));
    assert!(
        normal.entries.iter().all(
            |entry| !matches!(entry, ResolvedEntry::SubMenu(submenu) if submenu.id == "arem.system-menu")
        )
    );

    let mut lookalike_title_ctx = normal_ctx.clone();
    lookalike_title_ctx.native_items = vec![
        native(10, "System menu", None),
        native(11, "&Copy", Some("copy")),
    ];
    let lookalike_title = MenuEngine::resolve(&config, &lookalike_title_ctx, None);
    assert!(
        lookalike_title.entries.iter().all(
            |entry| !matches!(entry, ResolvedEntry::SubMenu(submenu) if submenu.id == "arem.system-menu")
        )
    );
    let lookalike_row = actions(&lookalike_title.entries)
        .into_iter()
        .find(|action| action.id == "native:10")
        .expect("lookalike title must remain a native action");
    assert_eq!(lookalike_row.title, "System menu");

    let mut custom_title_root = placeholder();
    custom_title_root.title = "Native root".into();
    custom_title_root.raw_title = "Native root".into();
    custom_title_root.children = vec![native(10, "&Open", Some("open"))];
    let custom_title = MenuEngine::resolve(
        &config,
        &deferred_context(UiLocale::EnUs, vec![custom_title_root]),
        None,
    );
    assert_eq!(
        non_separator_titles(&custom_title.entries),
        ["Custom", "System menu"]
    );
    let Some(ResolvedEntry::SubMenu(system)) = custom_title.entries.last() else {
        panic!("structural placeholder must trigger custom-first display");
    };
    assert_eq!(system.id, "arem.system-menu");
    assert_eq!(system.deferred_index, Some(0));
    assert_eq!(non_separator_titles(&system.children), ["Open"]);

    let check_fallback = |items: Vec<NativeMenuItem>| {
        let flagged = deferred_context(UiLocale::EnUs, items);
        let mut legacy = flagged.clone();
        legacy.capture = None;
        let actual = MenuEngine::resolve(&config, &flagged, None);
        let expected = MenuEngine::resolve(&config, &legacy, None);
        assert_eq!(actual, expected);
        assert!(
            actual.entries.iter().all(
                |entry| !matches!(entry, ResolvedEntry::SubMenu(submenu) if submenu.id == "arem.system-menu")
            )
        );
    };

    let mut lookalike = native(10, "System menu", None);
    lookalike.deferred = false;
    check_fallback(vec![lookalike]);

    let mut disabled = placeholder();
    disabled.enabled = false;
    check_fallback(vec![disabled]);

    let mut nonzero_id = placeholder();
    nonzero_id.command_id = 7;
    check_fallback(vec![nonzero_id]);

    let mut separator = placeholder();
    separator.is_separator = true;
    check_fallback(vec![separator]);

    check_fallback(vec![placeholder(), native(99, "Other", Some("other"))]);

    let mut flag_off = deferred_context(UiLocale::EnUs, vec![placeholder()]);
    flag_off.capture = Some(Box::new(MenuCaptureStats::default()));
    let mut no_capture = flag_off.clone();
    no_capture.capture = None;
    assert_eq!(
        MenuEngine::resolve(&config, &flag_off, None),
        MenuEngine::resolve(&config, &no_capture, None)
    );
}

#[test]
fn deferred_root_system_entry_survives_scene_grouping() {
    let mut config = AremConfig {
        items: vec![custom_item("custom", "Custom", MenuPosition::Middle)],
        ..AremConfig::default()
    };
    config.behavior.locale = UiLocale::EnUs;
    config.behavior.menu_scene = MenuScene::Minimal;
    let root = NativeMenuItem {
        children: vec![
            native(10, "&Open", Some("open")),
            native(11, "&Copy", Some("copy")),
        ],
        ..placeholder()
    };
    let ctx = deferred_context(UiLocale::EnUs, vec![root]);
    let menu = MenuEngine::resolve(&config, &ctx, None);
    assert_eq!(
        non_separator_titles(&menu.entries),
        ["More commands", "System menu"]
    );
    let Some(ResolvedEntry::SubMenu(system)) = menu.entries.last() else {
        panic!("system entry must stay last");
    };
    assert_eq!(system.id, "arem.system-menu");
    assert_eq!(system.deferred_index, Some(0));
    assert_eq!(non_separator_titles(&system.children), ["Open", "Copy"]);
    assert_eq!(
        menu.filter_flat("open")[0].path_label(),
        "System menu › Open"
    );
}
