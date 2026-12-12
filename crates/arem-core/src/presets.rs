//! A Windows 11 starter menu inspired by Nilesoft Shell.

use crate::config::*;

type Titles = (&'static str, &'static str);

const QUICK_ACTIONS: [(&str, Titles, &str); 6] = [
    ("cut", ("Cut", "剪切"), "scissors"),
    ("copy", ("Copy", "复制"), "copy"),
    ("paste", ("Paste", "粘贴"), "clipboard"),
    ("rename", ("Rename", "重命名"), "edit"),
    ("delete", ("Delete", "删除"), "trash"),
    ("properties", ("Properties", "属性"), "info"),
];

const SEND_TO_GROUP_TITLES: Titles = ("More Explorer Commands", "更多系统选项");

pub fn default_nilesoft_config() -> AremConfig {
    default_nilesoft_config_for(UiLocale::ZhCn)
}

pub fn default_nilesoft_config_for(locale: UiLocale) -> AremConfig {
    let quick_actions = QUICK_ACTIONS
        .into_iter()
        .map(|(verb, (title, _), icon)| QuickAction {
            id: format!("quick-{verb}"),
            title: title.into(),
            icon: Some(icon.into()),
            enabled: true,
            condition: MatchCondition::default(),
            target: QuickActionTarget::NativeVerb(verb.into()),
        })
        .collect();

    let selected = MatchCondition {
        where_expr: Some("sel.count > 0".into()),
        ..MatchCondition::default()
    };
    let selected_folder = MatchCondition {
        targets: vec![TargetKind::Directory, TargetKind::Drive],
        selection: SelectionMode::Single,
        ..MatchCondition::default()
    };
    let containing_folder = MatchCondition {
        where_expr: Some("!(sel.is_dir || sel.is_drive) || sel.count != 1".into()),
        ..MatchCondition::default()
    };

    let mut items = vec![
        MenuItemRule {
            condition: selected_folder,
            position: MenuPosition::Top,
            ..action(
                "terminal-folder",
                "terminal",
                launch("wt.exe", &["-d", "@sel.path"], None),
            )
        },
        MenuItemRule {
            condition: containing_folder,
            position: MenuPosition::Top,
            ..action(
                "terminal-here",
                "terminal",
                launch("wt.exe", &["-d", "@sel.dir"], None),
            )
        },
        MenuItemRule {
            condition: selected.clone(),
            position: MenuPosition::Top,
            ..action(
                "vscode",
                "code",
                launch("code.cmd", &["--reuse-window", "@sel.paths"], None),
            )
        },
        MenuItemRule {
            condition: selected,
            ..submenu(
                "copy-path",
                "copy",
                vec![
                    builtin("copy-full-path", "copy", BuiltinCommand::CopyPaths),
                    builtin("copy-posix-path", "copy", BuiltinCommand::CopyPosixPaths),
                    builtin("copy-file-name", "file", BuiltinCommand::CopyFileNames),
                    action(
                        "copy-quoted-path",
                        "code",
                        ItemAction::CopyText {
                            template: "@sel.paths".into(),
                        },
                    ),
                    action(
                        "copy-containing-folder",
                        "folder",
                        ItemAction::CopyText {
                            template: "@sel.dir".into(),
                        },
                    ),
                ],
            )
        },
        submenu(
            "develop",
            "code",
            vec![
                action(
                    "powershell-here",
                    "terminal",
                    launch("powershell.exe", &["-NoLogo"], Some("@sel.dir")),
                ),
                action(
                    "cmd-here",
                    "terminal",
                    launch("cmd.exe", &["/D"], Some("@sel.dir")),
                ),
                MenuItemRule {
                    condition: MatchCondition {
                        targets: vec![TargetKind::File],
                        selection: SelectionMode::Single,
                        ..MatchCondition::default()
                    },
                    ..action(
                        "notepad",
                        "edit",
                        launch("notepad.exe", &["@sel.path"], None),
                    )
                },
            ],
        ),
        submenu(
            "goto",
            "folder",
            [
                ("goto-current-folder", "@sel.dir"),
                ("goto-profile", "@env.USERPROFILE"),
                ("goto-downloads", "shell:Downloads"),
                ("goto-documents", "shell:Personal"),
                ("goto-this-pc", "shell:MyComputerFolder"),
            ]
            .into_iter()
            .map(|(id, target)| action(id, "folder", launch("explorer.exe", &[target], None)))
            .collect(),
        ),
    ];

    let mut system = submenu(
        "system",
        "settings",
        vec![
            builtin("open-studio", "settings", BuiltinCommand::OpenStudio),
            builtin("open-config-dir", "folder", BuiltinCommand::OpenConfigDir),
            builtin("reload-config", "refresh", BuiltinCommand::ReloadConfig),
            separator("system-divider"),
            builtin("toggle-hidden", "eye", BuiltinCommand::ToggleHiddenFiles),
            builtin(
                "toggle-extensions",
                "file",
                BuiltinCommand::ToggleFileExtensions,
            ),
            MenuItemRule {
                enabled: false,
                ..builtin(
                    "restart-explorer",
                    "refresh",
                    BuiltinCommand::RestartExplorer,
                )
            },
        ],
    );
    system.position = MenuPosition::Bottom;
    items.push(system);

    let native_rules = vec![
        native_rule("promote-open", "open", true, NativeOperation::PromoteToTop),
        native_rule(
            "hide-duplicate-terminal",
            "OpenInTerminal",
            true,
            NativeOperation::Hide,
        ),
        native_rule(
            "group-send-to",
            "sendto",
            true,
            NativeOperation::MoveToSubmenu {
                submenu_title: SEND_TO_GROUP_TITLES.0.into(),
                submenu_icon: Some("folder".into()),
            },
        ),
        native_rule("hide-share", "share", false, NativeOperation::Hide),
        native_rule(
            "hide-quick-access-pin",
            "pintohome",
            false,
            NativeOperation::Hide,
        ),
        native_rule(
            "pin-properties",
            "properties",
            true,
            NativeOperation::PinToBottom,
        ),
    ];

    let mut config = AremConfig {
        behavior: BehaviorConfig {
            compact_quick_actions: true,
            ..BehaviorConfig::default()
        },
        theme: ThemeConfig::from_preset(ThemePreset::NilesoftDark),
        quick_actions,
        items,
        native_rules,
        ..AremConfig::default()
    };
    localize_builtin_items(&mut config, locale);
    config
}

/// Updates the locale and translates preset titles that still have a built-in label.
pub fn localize_builtin_items(config: &mut AremConfig, locale: UiLocale) {
    config.behavior.locale = locale;

    for quick in &mut config.quick_actions {
        if let Some(verb) = quick.id.strip_prefix("quick-")
            && let Some((_, titles, _)) = QUICK_ACTIONS.iter().find(|entry| entry.0 == verb)
        {
            localize_title(&mut quick.title, *titles, locale);
        }
    }
    localize_items(&mut config.items, locale);
    for rule in &mut config.native_rules {
        if let Some(titles) = native_titles(&rule.id)
            && let Some(title) = &mut rule.title
        {
            localize_title(title, titles, locale);
        }
        if rule.id == "group-send-to"
            && let NativeOperation::MoveToSubmenu { submenu_title, .. } = &mut rule.operation
        {
            localize_title(submenu_title, SEND_TO_GROUP_TITLES, locale);
        }
    }
}

fn localize_items(items: &mut [MenuItemRule], locale: UiLocale) {
    for item in items {
        if let Some(titles) = item_titles(&item.id) {
            localize_title(&mut item.title, titles, locale);
        }
        localize_items(&mut item.children, locale);
    }
}

fn localize_title(title: &mut String, (english, chinese): Titles, locale: UiLocale) {
    if title == english || title == chinese {
        let translated = match locale {
            UiLocale::ZhCn => chinese,
            UiLocale::EnUs => english,
        };
        if title != translated {
            translated.clone_into(title);
        }
    }
}

fn item_titles(id: &str) -> Option<Titles> {
    Some(match id {
        "terminal-folder" | "terminal-here" => ("Open in Terminal", "在终端中打开"),
        "vscode" => ("Open in VS Code", "用 VS Code 打开"),
        "copy-path" => ("Copy Path", "复制路径"),
        "copy-full-path" => ("Full path", "完整路径"),
        "copy-posix-path" => ("POSIX path", "POSIX 路径"),
        "copy-file-name" => ("File name", "文件名"),
        "copy-quoted-path" => ("Quoted path", "带引号路径"),
        "copy-containing-folder" => ("Containing folder", "所在文件夹"),
        "develop" => ("Develop", "开发工具"),
        "powershell-here" => ("PowerShell here", "在此打开 PowerShell"),
        "cmd-here" => ("Command Prompt here", "在此打开命令提示符"),
        "notepad" => ("Edit in Notepad", "用记事本编辑"),
        "goto" => ("Goto", "快速跳转"),
        "goto-current-folder" => ("Current folder", "当前文件夹"),
        "goto-profile" => ("Home", "用户主目录"),
        "goto-downloads" => ("Downloads", "下载"),
        "goto-documents" => ("Documents", "文档"),
        "goto-this-pc" => ("This PC", "此电脑"),
        "system" => ("System", "系统工具"),
        "open-studio" => ("Open Arem Studio", "打开 Arem Studio"),
        "open-config-dir" => ("Open configuration folder", "打开配置文件夹"),
        "reload-config" => ("Reload configuration", "重新加载配置"),
        "toggle-hidden" => ("Toggle hidden files", "切换隐藏文件"),
        "toggle-extensions" => ("Toggle file extensions", "切换文件扩展名"),
        "restart-explorer" => ("Restart Explorer", "重启资源管理器"),
        _ => return None,
    })
}

fn native_titles(id: &str) -> Option<Titles> {
    Some(match id {
        "promote-open" => ("Open", "打开"),
        "hide-duplicate-terminal" => ("Open in Terminal", "在终端中打开"),
        "group-send-to" => ("Send to", "发送到"),
        "hide-share" => ("Share", "共享"),
        "hide-quick-access-pin" => ("Pin to Quick access", "固定到快速访问"),
        "pin-properties" => ("Properties", "属性"),
        _ => return None,
    })
}

fn action(id: &str, icon: &str, action: ItemAction) -> MenuItemRule {
    MenuItemRule {
        action: Some(action),
        ..rule(id, Some(icon), RuleKind::Item)
    }
}

fn submenu(id: &str, icon: &str, children: Vec<MenuItemRule>) -> MenuItemRule {
    MenuItemRule {
        children,
        ..rule(id, Some(icon), RuleKind::SubMenu)
    }
}

fn rule(id: &str, icon: Option<&str>, kind: RuleKind) -> MenuItemRule {
    let title = if kind == RuleKind::Separator {
        ""
    } else {
        item_titles(id).expect("preset items have titles").0
    };
    MenuItemRule {
        id: id.into(),
        title: title.into(),
        icon: icon.map(str::to_owned),
        enabled: true,
        kind,
        position: MenuPosition::Middle,
        condition: MatchCondition::default(),
        action: None,
        children: Vec::new(),
    }
}

fn separator(id: &str) -> MenuItemRule {
    rule(id, None, RuleKind::Separator)
}

fn builtin(id: &str, icon: &str, command: BuiltinCommand) -> MenuItemRule {
    action(id, icon, ItemAction::Builtin { command })
}

fn launch(program: &str, args: &[&str], working_dir: Option<&str>) -> ItemAction {
    ItemAction::Launch {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        working_dir: working_dir.map(str::to_owned),
        admin: false,
        hidden: false,
        for_each: false,
    }
}

fn native_rule(id: &str, verb: &str, enabled: bool, operation: NativeOperation) -> NativeItemRule {
    NativeItemRule {
        find: Vec::new(),
        id: id.into(),
        verb: Some(verb.into()),
        title: Some(
            native_titles(id)
                .expect("preset native rules have titles")
                .0
                .into(),
        ),
        parent_path: Some(Vec::new()),
        enabled,
        condition: MatchCondition::default(),
        operation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MenuContext, MenuEngine};

    #[test]
    fn presets_resolve_in_each_preview() {
        for (locale, quick_titles, [terminal, vscode, system]) in [
            (
                UiLocale::ZhCn,
                ["剪切", "复制", "粘贴", "重命名", "删除", "属性"],
                ["在终端中打开", "用 VS Code 打开", "系统工具 切换隐藏文件"],
            ),
            (
                UiLocale::EnUs,
                ["Cut", "Copy", "Paste", "Rename", "Delete", "Properties"],
                ["open in terminal", "open in vs code", "system hidden files"],
            ),
        ] {
            let config = default_nilesoft_config_for(locale);
            assert_eq!(config.behavior.locale, locale);
            for ctx in [
                MenuContext::sample_file_for(locale),
                MenuContext::sample_folder_for(locale),
                MenuContext::sample_background_for(locale),
                MenuContext::sample_multi_select_for(locale),
                MenuContext::sample_shift_file_for(locale),
            ] {
                let menu = MenuEngine::resolve(&config, &ctx, None);
                let titles: Vec<_> = menu
                    .quick_actions
                    .iter()
                    .map(|quick| quick.title.as_str())
                    .collect();
                assert_eq!(titles, quick_titles);
                assert_eq!(menu.filter_flat(terminal).len(), 1);
                assert_eq!(
                    menu.filter_flat(vscode).len(),
                    usize::from(!ctx.paths.is_empty())
                );
                assert_eq!(menu.filter_flat(system).len(), 1);
            }
        }
    }

    #[test]
    fn applies_chinese_defaults_and_switches_presets_in_both_directions() {
        let english = default_nilesoft_config_for(UiLocale::EnUs);
        let mut config = english.clone();
        config.behavior.locale = UiLocale::ZhCn;
        localize_builtin_items(&mut config, UiLocale::ZhCn);
        assert_eq!(config, default_nilesoft_config_for(UiLocale::ZhCn));
        assert_eq!(config, default_nilesoft_config());
        localize_builtin_items(&mut config, UiLocale::EnUs);
        assert_eq!(config, english);
    }

    #[test]
    fn localization_respects_custom_rules_and_renamed_preset_titles() {
        let mut config = default_nilesoft_config_for(UiLocale::EnUs);
        let mut custom_quick = config.quick_actions[0].clone();
        custom_quick.id = "custom-cut".into();
        config.quick_actions[0].title = "Cut selection".into();
        config.quick_actions.push(custom_quick.clone());

        let copy_path = config
            .items
            .iter_mut()
            .find(|item| item.id == "copy-path")
            .unwrap();
        let mut custom_submenu = copy_path.clone();
        custom_submenu.id = "custom-submenu".into();
        custom_submenu.children = vec![copy_path.children.remove(0)];
        copy_path.children[0].title = "Copy as Unix path".into();
        config.items.push(custom_submenu);

        let group = config
            .native_rules
            .iter_mut()
            .find(|rule| rule.id == "group-send-to")
            .unwrap();
        let mut custom_rule = group.clone();
        custom_rule.id = "custom-send-to".into();
        group.title = Some("File destinations".into());
        let NativeOperation::MoveToSubmenu { submenu_title, .. } = &mut group.operation else {
            panic!("Send to rule must group commands");
        };
        *submenu_title = "My Explorer Commands".into();
        let edited_group = group.clone();
        config.native_rules.push(custom_rule.clone());

        localize_builtin_items(&mut config, UiLocale::ZhCn);

        assert_eq!(config.quick_actions[0].title, "Cut selection");
        assert_eq!(config.quick_actions[1].title, "复制");
        assert_eq!(config.quick_actions.last(), Some(&custom_quick));
        let copy_path = config
            .items
            .iter()
            .find(|item| item.id == "copy-path")
            .unwrap();
        assert_eq!(copy_path.title, "复制路径");
        assert_eq!(copy_path.children[0].title, "Copy as Unix path");
        let custom_submenu = config.items.last().unwrap();
        assert_eq!(custom_submenu.title, "Copy Path");
        assert_eq!(custom_submenu.children[0].title, "完整路径");
        assert!(config.native_rules.contains(&custom_rule));
        assert!(config.native_rules.contains(&edited_group));
    }

    #[test]
    fn groups_send_to_in_both_languages_by_verb_or_localized_title() {
        for (locale, fallback, group) in [
            (UiLocale::ZhCn, "发送到", "更多系统选项"),
            (UiLocale::EnUs, "Send to", "More Explorer Commands"),
        ] {
            let config = default_nilesoft_config_for(locale);
            let rule = config
                .native_rules
                .iter()
                .find(|rule| rule.id == "group-send-to")
                .unwrap();
            assert_eq!(rule.verb.as_deref(), Some("sendto"));
            assert_eq!(rule.title.as_deref(), Some(fallback));
            for preview_locale in [UiLocale::ZhCn, UiLocale::EnUs] {
                let mut ctx = MenuContext::sample_file_for(preview_locale);
                let menu = MenuEngine::resolve(&config, &ctx, None);
                assert_eq!(menu.filter_flat(group).len(), 3);

                if preview_locale == locale {
                    let send_to = ctx
                        .native_items
                        .iter_mut()
                        .find(|item| item.verb.as_deref() == Some("sendto"))
                        .unwrap();
                    send_to.verb = None;
                    assert_eq!(
                        MenuEngine::resolve(&config, &ctx, None)
                            .filter_flat(group)
                            .len(),
                        3
                    );
                }
            }
        }
    }
}
