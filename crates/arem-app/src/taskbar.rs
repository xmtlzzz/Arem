//! Taskbar menus have no selection. Only explicitly scoped top-level items
//! belong here. A submenu's children inherit its scope and can use predicates.
use crate::Settings;
use crate::i18n::builtin_label;
use arem_core::{
    BuiltinCommand, ItemAction, MatchCondition, MenuContext, MenuItemRule, MenuPosition, RuleKind,
    TargetKind, UiLocale,
};

pub(crate) fn context() -> MenuContext {
    MenuContext {
        targets: vec![TargetKind::Taskbar],
        source_process: "explorer.exe".into(),
        window_class: "Shell_TrayWnd".into(),
        ..Default::default()
    }
}

pub(crate) fn for_taskbar(settings: &Settings) -> Settings {
    let mut scoped = settings.clone();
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
    let launch = |name: &str| ItemAction::Launch {
        program: windows
            .join(name)
            .with_extension("exe")
            .to_string_lossy()
            .into_owned(),
        args: Vec::new(),
        working_dir: None,
        admin: false,
        hidden: false,
        for_each: false,
    };
    let settings_url = |page: &str| ItemAction::OpenUrl {
        url: format!("ms-settings:{page}"),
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
    core.items.extend([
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
    ]);
    scoped
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{MenuEngine, ResolvedEntry, ResolvedOrigin, TaskbarMode};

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
}
