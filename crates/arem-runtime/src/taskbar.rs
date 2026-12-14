//! Taskbar menus have no selection. Only explicitly scoped top-level items
//! belong here. A submenu's children inherit its scope and can use predicates.
use crate::message::builtin_label;
use crate::settings::Settings;
use arem_core::{
    BehaviorConfig, BuiltinCommand, EscapeKey, ItemAction, MatchCondition, MenuContext,
    MenuItemRule, MenuPosition, RuleKind, TargetKind, TaskbarMode, UiLocale,
};

/// Opt-in taskbar modifier group. `Default` is the historical menu and is the
/// only group used unless `behavior.taskbar_modifier_groups` is enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TaskbarGroup {
    #[default]
    Default,
    Windows,
    SystemPlaces,
    AdminTools,
}

pub fn context() -> MenuContext {
    MenuContext {
        targets: vec![TargetKind::Taskbar],
        source_process: "explorer.exe".into(),
        window_class: "Shell_TrayWnd".into(),
        ..Default::default()
    }
}

/// Picks a modifier group without ever stealing the configured bypass key.
pub fn group_for_context(behavior: &BehaviorConfig, ctx: &MenuContext) -> TaskbarGroup {
    if !behavior.taskbar_modifier_groups {
        return TaskbarGroup::Default;
    }
    if ctx.shift_down && behavior.escape_key != EscapeKey::Shift {
        return TaskbarGroup::Windows;
    }
    if ctx.alt_down && behavior.escape_key != EscapeKey::Alt {
        return TaskbarGroup::SystemPlaces;
    }
    if ctx.ctrl_down && behavior.taskbar_menu == TaskbarMode::RightClick {
        return TaskbarGroup::AdminTools;
    }
    TaskbarGroup::Default
}

/// Backwards-compatible entry point: no modifier is held, so this always builds
/// the historical default taskbar menu.
pub fn for_taskbar(settings: &Settings) -> Settings {
    for_taskbar_context(settings, &context())
}

pub fn for_taskbar_context(settings: &Settings, ctx: &MenuContext) -> Settings {
    let mut scoped = settings.clone();
    let group = group_for_context(&scoped.core.behavior, ctx);
    let core = &mut scoped.core;
    core.quick_actions.clear();
    core.native_rules.clear();
    core.behavior.show_native_items = false;
    core.items
        .retain(|rule| rule.condition.targets.contains(&TargetKind::Taskbar));

    let zh = core.behavior.locale == UiLocale::ZhCn;
    let item = |id: &str, cn: &str, en: &str, icon: &str, action: ItemAction| MenuItemRule {
        id: format!("arem.taskbar.{id}"),
        title: if zh { cn } else { en }.into(),
        icon: Some(icon.into()),
        enabled: true,
        kind: RuleKind::Item,
        position: MenuPosition::Bottom,
        condition: MatchCondition::default(),
        action: Some(action),
        children: Vec::new(),
    };
    let windows = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let program = |name: &str| {
        windows
            .join(name)
            .with_extension("exe")
            .to_string_lossy()
            .into_owned()
    };
    let launch = |name: &str| ItemAction::Launch {
        program: program(name),
        args: Vec::new(),
        working_dir: None,
        admin: false,
        hidden: false,
        for_each: false,
    };
    let launch_program = |program: &str| ItemAction::Launch {
        program: program.to_owned(),
        args: Vec::new(),
        working_dir: None,
        admin: false,
        hidden: false,
        for_each: false,
    };
    let launch_args = |name: &str, args: Vec<String>| ItemAction::Launch {
        program: program(name),
        args,
        working_dir: None,
        admin: false,
        hidden: false,
        for_each: false,
    };
    let settings_url = |page: &str| ItemAction::OpenUrl {
        url: format!("ms-settings:{page}"),
    };
    let place = |id: &str, cn: &str, en: &str, icon: &str, url: &str| {
        item(id, cn, en, icon, ItemAction::OpenUrl { url: url.into() })
    };
    let builtin = |id, command, icon| {
        let label = builtin_label(command);
        item(
            id,
            label.get(UiLocale::ZhCn),
            label.get(UiLocale::EnUs),
            icon,
            ItemAction::Builtin { command },
        )
    };
    let studio = builtin("studio", BuiltinCommand::OpenStudio, "settings");
    let divider = |id: &str| MenuItemRule {
        kind: RuleKind::Separator,
        id: format!("arem.taskbar.{id}"),
        title: String::new(),
        icon: None,
        action: None,
        ..studio.clone()
    };
    let apps = MenuItemRule {
        kind: RuleKind::SubMenu,
        title: if zh { "应用" } else { "Apps" }.into(),
        icon: Some("folder".into()),
        children: vec![
            item(
                "explorer",
                "文件资源管理器",
                "File Explorer",
                "folder",
                launch("explorer"),
            ),
            item(
                "notepad",
                "记事本",
                "Notepad",
                "auto",
                launch(r"System32\notepad"),
            ),
            item(
                "calc",
                "计算器",
                "Calculator",
                "auto",
                launch(r"System32\calc"),
            ),
        ],
        ..divider("apps")
    };
    let window_menu = MenuItemRule {
        kind: RuleKind::SubMenu,
        title: if zh { "窗口" } else { "Windows" }.into(),
        icon: Some("windows".into()),
        children: vec![
            builtin("desktop", BuiltinCommand::ToggleDesktop, "desktop"),
            builtin("minimize", BuiltinCommand::MinimizeAll, "minimize"),
            builtin("undo-minimize", BuiltinCommand::UndoMinimizeAll, "restore"),
            divider("arrange"),
            builtin("cascade", BuiltinCommand::CascadeWindows, "copy"),
            builtin("stacked", BuiltinCommand::ShowWindowsStacked, "rows"),
            builtin(
                "side-by-side",
                BuiltinCommand::ShowWindowsSideBySide,
                "columns",
            ),
        ],
        ..divider("windows")
    };
    let entries = match group {
        TaskbarGroup::Default => vec![
            divider("tools"),
            apps,
            window_menu,
            item(
                "settings",
                "Windows 设置",
                "Windows Settings",
                "settings",
                settings_url(""),
            ),
            studio.clone(),
            divider("system"),
            item(
                "manager",
                "任务管理器",
                "Task Manager",
                "auto",
                launch(r"System32\Taskmgr"),
            ),
            item(
                "bar-settings",
                "任务栏设置",
                "Taskbar settings",
                "settings",
                settings_url("taskbar"),
            ),
        ],
        TaskbarGroup::Windows => vec![
            builtin("win.desktop", BuiltinCommand::ToggleDesktop, "desktop"),
            builtin("win.minimize", BuiltinCommand::MinimizeAll, "minimize"),
            builtin(
                "win.undo-minimize",
                BuiltinCommand::UndoMinimizeAll,
                "restore",
            ),
            builtin("win.cascade", BuiltinCommand::CascadeWindows, "copy"),
            builtin("win.stacked", BuiltinCommand::ShowWindowsStacked, "rows"),
            builtin(
                "win.side-by-side",
                BuiltinCommand::ShowWindowsSideBySide,
                "columns",
            ),
            divider("win.separator"),
            studio.clone(),
        ],
        TaskbarGroup::SystemPlaces => vec![
            place(
                "this-pc",
                "此电脑",
                "This PC",
                "desktop",
                "shell:MyComputerFolder",
            ),
            place(
                "downloads",
                "下载",
                "Downloads",
                "folder",
                "shell:Downloads",
            ),
            place("desktop", "桌面", "Desktop", "desktop", "shell:Desktop"),
            place("appdata", "应用数据", "AppData", "folder", "shell:AppData"),
            place("startup", "启动", "Startup", "settings", "shell:Startup"),
            place(
                "control-panel",
                "控制面板",
                "Control Panel",
                "settings",
                "shell:ControlPanelFolder",
            ),
            item(
                "settings",
                "Windows 设置",
                "Windows Settings",
                "settings",
                settings_url(""),
            ),
            divider("places.separator"),
            studio.clone(),
        ],
        TaskbarGroup::AdminTools => vec![
            item(
                "admin.manager",
                "任务管理器",
                "Task Manager",
                "auto",
                launch(r"System32\Taskmgr"),
            ),
            item(
                "admin.terminal",
                "Windows 终端",
                "Windows Terminal",
                "terminal",
                launch_program("wt.exe"),
            ),
            item(
                "admin.powershell",
                "PowerShell",
                "PowerShell",
                "terminal",
                launch(r"System32\WindowsPowerShell\v1.0\powershell"),
            ),
            item(
                "admin.device-manager",
                "设备管理器",
                "Device Manager",
                "settings",
                launch_args(
                    r"System32\mmc",
                    vec![
                        windows
                            .join(r"System32\devmgmt.msc")
                            .to_string_lossy()
                            .into_owned(),
                    ],
                ),
            ),
            item(
                "admin.services",
                "服务",
                "Services",
                "settings",
                launch_args(
                    r"System32\mmc",
                    vec![
                        windows
                            .join(r"System32\services.msc")
                            .to_string_lossy()
                            .into_owned(),
                    ],
                ),
            ),
            item(
                "admin.settings",
                "Windows 设置",
                "Windows Settings",
                "settings",
                settings_url(""),
            ),
            divider("admin.separator"),
            studio.clone(),
        ],
    };
    core.items.extend(entries);
    scoped
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{MenuEngine, ResolvedEntry, ResolvedOrigin};

    #[test]
    fn window_menu_resolves_to_six_localized_builtins_only_on_taskbar() {
        for (locale, title) in [(UiLocale::ZhCn, "窗口"), (UiLocale::EnUs, "Windows")] {
            let settings = Settings::preset(locale);
            let scoped = for_taskbar(&settings);
            let menu = MenuEngine::resolve(&scoped.core, &context(), None);
            let windows = menu
                .entries
                .iter()
                .find_map(|entry| match entry {
                    ResolvedEntry::SubMenu(menu) if menu.id == "arem.taskbar.windows" => Some(menu),
                    _ => None,
                })
                .unwrap();
            assert_eq!(windows.title, title);
            assert_eq!(windows.children.len(), 7);
            assert!(matches!(windows.children[3], ResolvedEntry::Separator));
            for (index, command) in [
                (0, BuiltinCommand::ToggleDesktop),
                (1, BuiltinCommand::MinimizeAll),
                (2, BuiltinCommand::UndoMinimizeAll),
                (4, BuiltinCommand::CascadeWindows),
                (5, BuiltinCommand::ShowWindowsStacked),
                (6, BuiltinCommand::ShowWindowsSideBySide),
            ] {
                let ResolvedEntry::Action(action) = &windows.children[index] else {
                    panic!("missing window action at {index}");
                };
                assert_eq!(action.title, builtin_label(command).get(locale));
                assert_eq!(
                    action.origin,
                    ResolvedOrigin::Custom {
                        rule_id: action.id.clone(),
                        action: ItemAction::Builtin { command },
                    }
                );
            }
            let file = MenuEngine::resolve(&settings.core, &MenuContext::sample_file(), None);
            assert!(!file.entries.iter().any(|entry| matches!(entry,
                ResolvedEntry::SubMenu(menu) if menu.id == windows.id)));
        }
    }

    #[test]
    fn legacy_settings_are_off_and_file_actions_stay_out_of_the_taskbar() {
        let mut settings = Settings::preset(UiLocale::EnUs);
        assert_eq!(
            Settings::from_toml("[behavior]")
                .unwrap()
                .core
                .behavior
                .taskbar_menu,
            TaskbarMode::Off
        );
        let ctx = context();
        assert_eq!(
            arem_core::eval_where("sel.is_taskbar && sel.count == 0", &ctx),
            Ok(true)
        );
        assert!(ctx.paths.is_empty() && ctx.directory.is_none());
        let mut extra = settings.core.items[0].clone();
        extra.id = "example".into();
        extra.title = "My toolbar tool".into();
        extra.condition = MatchCondition {
            targets: vec![TargetKind::Taskbar],
            ..Default::default()
        };
        settings.core.items.push(extra);
        settings.core.behavior.taskbar_menu = TaskbarMode::CtrlRightClick;
        let loaded = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
        assert_eq!(loaded, settings);
        let scoped = for_taskbar(&loaded);
        let menu = MenuEngine::resolve(&scoped.core, &ctx, None);
        assert!(menu.quick_actions.is_empty());
        assert!(menu.filter_flat("Terminal").is_empty());
        for title in [
            "Task Manager",
            "Taskbar settings",
            "Calculator",
            "My toolbar tool",
        ] {
            assert_eq!(menu.filter_flat(title).len(), 1);
        }
        let file = MenuEngine::resolve(&loaded.core, &MenuContext::sample_file(), None);
        assert!(file.filter_flat("My toolbar tool").is_empty());
        assert!(!file.quick_actions.is_empty());
    }

    #[test]
    fn modifier_groups_stay_off_by_default_and_never_change_the_default_menu() {
        let settings = Settings::preset(UiLocale::EnUs);
        let mut shift = context();
        shift.shift_down = true;
        let mut alt = context();
        alt.alt_down = true;
        let mut ctrl = context();
        ctrl.ctrl_down = true;
        let baseline = for_taskbar(&settings);
        for ctx in [&shift, &alt, &ctrl] {
            assert_eq!(
                group_for_context(&settings.core.behavior, ctx),
                TaskbarGroup::Default
            );
            assert_eq!(for_taskbar_context(&settings, ctx), baseline);
        }
        let mut behavior = settings.core.behavior.clone();
        behavior.taskbar_modifier_groups = true;
        behavior.taskbar_menu = TaskbarMode::RightClick;
        assert_eq!(
            group_for_context(&behavior, &context()),
            TaskbarGroup::Default
        );
    }

    #[test]
    fn enabled_modifier_groups_select_windows_places_and_admin_tools() {
        let mut settings = Settings::preset(UiLocale::EnUs);
        settings.core.behavior.taskbar_modifier_groups = true;

        let mut shift = context();
        shift.shift_down = true;
        assert_eq!(
            group_for_context(&settings.core.behavior, &shift),
            TaskbarGroup::Windows
        );
        let windows = for_taskbar_context(&settings, &shift);
        let commands = windows
            .core
            .items
            .iter()
            .filter_map(|item| match &item.action {
                Some(ItemAction::Builtin { command }) => Some(*command),
                _ => None,
            })
            .collect::<Vec<_>>();
        for command in [
            BuiltinCommand::ToggleDesktop,
            BuiltinCommand::MinimizeAll,
            BuiltinCommand::UndoMinimizeAll,
            BuiltinCommand::CascadeWindows,
            BuiltinCommand::ShowWindowsStacked,
            BuiltinCommand::ShowWindowsSideBySide,
        ] {
            assert!(commands.contains(&command), "{command:?}");
        }
        assert!(
            windows
                .core
                .items
                .iter()
                .any(|item| item.id == "arem.taskbar.studio")
        );
        assert!(
            windows
                .core
                .items
                .iter()
                .any(|item| item.kind == RuleKind::Separator)
        );

        let mut alt = context();
        alt.alt_down = true;
        assert_eq!(
            group_for_context(&settings.core.behavior, &alt),
            TaskbarGroup::SystemPlaces
        );
        let places = for_taskbar_context(&settings, &alt);
        let urls = places
            .core
            .items
            .iter()
            .filter_map(|item| match &item.action {
                Some(ItemAction::OpenUrl { url }) => Some(url.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for url in [
            "shell:MyComputerFolder",
            "shell:Downloads",
            "shell:Desktop",
            "shell:AppData",
            "shell:Startup",
            "shell:ControlPanelFolder",
            "ms-settings:",
        ] {
            assert!(urls.contains(&url), "{url}");
        }

        settings.core.behavior.taskbar_menu = TaskbarMode::RightClick;
        let mut ctrl = context();
        ctrl.ctrl_down = true;
        assert_eq!(
            group_for_context(&settings.core.behavior, &ctrl),
            TaskbarGroup::AdminTools
        );
        let admin = for_taskbar_context(&settings, &ctrl);
        let programs = admin
            .core
            .items
            .iter()
            .filter_map(|item| match &item.action {
                Some(ItemAction::Launch { program, .. }) => Some(program.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            programs
                .iter()
                .any(|program| program.ends_with("Taskmgr.exe"))
        );
        assert!(programs.contains(&"wt.exe"));
        assert!(
            programs
                .iter()
                .any(|program| program.ends_with("powershell.exe"))
        );
        let arguments = admin
            .core
            .items
            .iter()
            .filter_map(|item| match &item.action {
                Some(ItemAction::Launch { args, .. }) => Some(args.as_slice()),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>();
        assert!(
            arguments
                .iter()
                .any(|argument| argument.ends_with("devmgmt.msc"))
        );
        assert!(
            arguments
                .iter()
                .any(|argument| argument.ends_with("services.msc"))
        );
        assert!(admin.core.items.iter().any(|item| matches!(
            &item.action,
            Some(ItemAction::OpenUrl { url }) if url == "ms-settings:"
        )));

        settings.core.behavior.taskbar_menu = TaskbarMode::CtrlRightClick;
        assert_eq!(
            group_for_context(&settings.core.behavior, &ctrl),
            TaskbarGroup::Default
        );
        assert_eq!(
            for_taskbar_context(&settings, &ctrl),
            for_taskbar(&settings)
        );
    }

    #[test]
    fn configured_escape_keys_are_never_hijacked_by_a_group() {
        let mut settings = Settings::preset(UiLocale::EnUs);
        settings.core.behavior.taskbar_modifier_groups = true;
        settings.core.behavior.taskbar_menu = TaskbarMode::RightClick;
        let mut shift = context();
        shift.shift_down = true;
        let mut alt = context();
        alt.alt_down = true;
        let mut ctrl = context();
        ctrl.ctrl_down = true;

        settings.core.behavior.escape_key = EscapeKey::Shift;
        assert_eq!(
            group_for_context(&settings.core.behavior, &shift),
            TaskbarGroup::Default
        );
        assert_eq!(
            group_for_context(&settings.core.behavior, &alt),
            TaskbarGroup::SystemPlaces
        );

        settings.core.behavior.escape_key = EscapeKey::Alt;
        assert_eq!(
            group_for_context(&settings.core.behavior, &alt),
            TaskbarGroup::Default
        );
        assert_eq!(
            group_for_context(&settings.core.behavior, &shift),
            TaskbarGroup::Windows
        );

        settings.core.behavior.escape_key = EscapeKey::Win;
        assert_eq!(
            group_for_context(&settings.core.behavior, &ctrl),
            TaskbarGroup::AdminTools
        );
        let mut ctrl_alt = context();
        ctrl_alt.ctrl_down = true;
        ctrl_alt.alt_down = true;
        settings.core.behavior.taskbar_menu = TaskbarMode::CtrlRightClick;
        assert_eq!(
            group_for_context(&settings.core.behavior, &ctrl),
            TaskbarGroup::Default
        );
        assert_eq!(
            group_for_context(&settings.core.behavior, &ctrl_alt),
            TaskbarGroup::SystemPlaces
        );
    }

    #[test]
    fn user_scoping_is_preserved_and_the_source_settings_are_never_mutated() {
        let mut settings = Settings::preset(UiLocale::EnUs);
        settings.core.behavior.taskbar_modifier_groups = true;
        settings.core.behavior.taskbar_menu = TaskbarMode::RightClick;
        let template = settings.core.items[0].clone();
        for (id, target) in [
            ("user.taskbar", TargetKind::Taskbar),
            ("user.file", TargetKind::File),
            ("user.background", TargetKind::Background),
        ] {
            let mut rule = template.clone();
            rule.id = id.into();
            rule.title = id.into();
            rule.condition = MatchCondition {
                targets: vec![target],
                ..Default::default()
            };
            settings.core.items.push(rule);
        }
        let snapshot = settings.clone();
        let mut shift = context();
        shift.shift_down = true;
        let mut alt = context();
        alt.alt_down = true;
        let mut ctrl = context();
        ctrl.ctrl_down = true;
        for ctx in [context(), shift, alt, ctrl] {
            let scoped = for_taskbar_context(&settings, &ctx);
            assert!(
                scoped
                    .core
                    .items
                    .iter()
                    .any(|item| item.id == "user.taskbar")
            );
            assert!(!scoped.core.items.iter().any(|item| item.id == "user.file"));
            assert!(
                !scoped
                    .core
                    .items
                    .iter()
                    .any(|item| item.id == "user.background")
            );
            assert!(scoped.core.items.iter().all(|item| {
                item.condition.targets.is_empty()
                    || item.condition.targets.contains(&TargetKind::Taskbar)
            }));
        }
        assert_eq!(settings, snapshot);
    }
}
