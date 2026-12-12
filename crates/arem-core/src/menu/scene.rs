//! Organize resolved rows only. No file probes, new actions or rule edits.

use super::{
    ResolvedEntry, ResolvedOrigin, ResolvedSubMenu, Sections, entry_enabled, join_sections,
};
use crate::config::{BehaviorConfig, BuiltinCommand, ItemAction, MenuScene, TargetKind, UiLocale};
use crate::context::{MenuContext, NativeCategory, native_command, native_command_by_title};
use std::path::Path;

fn development_files(ctx: &MenuContext) -> bool {
    const EXTENSIONS: &[&str] = &[
        "rs", "toml", "c", "h", "cpp", "hpp", "cs", "go", "java", "kt", "swift", "py", "rb", "php",
        "js", "jsx", "ts", "tsx", "vue", "html", "css", "sql", "sh", "ps1", "bat", "cmd",
    ];
    !ctx.paths.is_empty()
        && ctx.targets.contains(&TargetKind::File)
        && ctx
            .targets
            .iter()
            .all(|t| matches!(t, TargetKind::File | TargetKind::Multiple))
        && ctx.paths.iter().all(|path| {
            Path::new(path)
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
        })
}

fn secondary_custom(entry: &ResolvedEntry, scene: MenuScene) -> bool {
    let (id, icon, action) = match entry {
        ResolvedEntry::Action(row) => {
            let ResolvedOrigin::Custom { action, .. } = &row.origin else {
                return false;
            };
            (row.id.as_str(), row.icon.as_deref(), Some(action))
        }
        ResolvedEntry::SubMenu(group) => (group.id.as_str(), group.icon.as_deref(), None),
        ResolvedEntry::Separator => return false,
    };
    let developer = matches!(
        id,
        "terminal-folder" | "terminal-here" | "vscode" | "develop"
    ) || matches!(icon, Some("terminal" | "code" | "git"))
        || match action {
            Some(ItemAction::ShellCommand { .. }) => true,
            Some(ItemAction::Launch { program, .. }) => {
                let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
                [
                    "wt.exe",
                    "cmd.exe",
                    "powershell.exe",
                    "pwsh.exe",
                    "code.exe",
                    "code.cmd",
                    "git.exe",
                ]
                .iter()
                .any(|exe| name.eq_ignore_ascii_case(exe))
            }
            _ => false,
        };
    match scene {
        MenuScene::Development => {
            !developer
                && id != "copy-path"
                && icon != Some("copy")
                && !matches!(
                    action,
                    Some(
                        ItemAction::CopyText { .. }
                            | ItemAction::Builtin {
                                command: BuiltinCommand::CopyPaths
                                    | BuiltinCommand::CopyPosixPaths
                                    | BuiltinCommand::CopyFileNames,
                            }
                    )
                )
        }
        MenuScene::Daily => developer || id == "system",
        MenuScene::Minimal => true,
        _ => false,
    }
}

fn secondary_native(entry: &ResolvedEntry, scene: MenuScene) -> bool {
    // Keep submenus at their original depth for lazy loading. Leave disabled
    // placeholders accessible to the app's subsequent editor resolution.
    let ResolvedEntry::Action(row) = entry else {
        return false;
    };
    let ResolvedOrigin::Native { verb, .. } = &row.origin else {
        return false;
    };
    if !row.enabled || row.checked {
        return false;
    }
    let command = match verb.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(verb) => native_command(verb),
        None => native_command_by_title(&row.title),
    };
    match scene {
        MenuScene::Development => command.is_some_and(|cmd| {
            matches!(
                cmd.category,
                NativeCategory::Sharing | NativeCategory::Media | NativeCategory::Organize
            )
        }),
        MenuScene::Daily => {
            command.is_some_and(|cmd| matches!(cmd.verb, "OpenInTerminal" | "powershell" | "cmd"))
        }
        MenuScene::Minimal => !command.is_some_and(|cmd| {
            matches!(
                cmd.verb,
                "open"
                    | "openwith"
                    | "cut"
                    | "copy"
                    | "paste"
                    | "rename"
                    | "delete"
                    | "properties"
                    | "new"
                    | "newfolder"
                    | "refresh"
                    | "undo"
                    | "redo"
                    | "eject"
                    | "undelete"
            )
        }),
        _ => false,
    }
}

pub(super) fn apply(
    behavior: &BehaviorConfig,
    ctx: &MenuContext,
    custom: &mut Sections,
    native_middle: &mut Vec<ResolvedEntry>,
) {
    if behavior.menu_scene == MenuScene::Off
        || ctx.shift_down
        || ctx.targets.contains(&TargetKind::Taskbar)
    {
        return;
    }
    let scene = match behavior.menu_scene {
        MenuScene::Auto if development_files(ctx) => MenuScene::Development,
        MenuScene::Auto => MenuScene::Daily,
        scene => scene,
    };
    // Keep each section's order and separators in both destinations.
    // join_sections normalizes the remaining separators on both paths.
    let mut more = Vec::new();
    let mut collect = |rows: &mut Vec<ResolvedEntry>,
                       secondary: fn(&ResolvedEntry, MenuScene) -> bool| {
        more.push(ResolvedEntry::Separator);
        for row in std::mem::take(rows) {
            if matches!(row, ResolvedEntry::Separator) {
                more.push(ResolvedEntry::Separator);
            }
            if secondary(&row, scene) {
                more.push(row);
            } else {
                rows.push(row);
            }
        }
    };
    collect(&mut custom.top, secondary_custom);
    collect(&mut custom.middle, secondary_custom);
    collect(native_middle, secondary_native);
    collect(&mut custom.bottom, secondary_custom);
    let children = join_sections([more]);
    if children.is_empty() {
        return;
    }
    custom.bottom.push(ResolvedEntry::Separator);
    custom.bottom.push(ResolvedEntry::SubMenu(ResolvedSubMenu {
        deferred_index: None,
        id: "arem.scene.more".into(),
        title: match behavior.locale {
            UiLocale::ZhCn => "更多命令",
            UiLocale::EnUs => "More commands",
        }
        .into(),
        icon: Some("ellipsis".into()),
        native_icon: None,
        enabled: children.iter().any(entry_enabled),
        children,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AremConfig, MenuEngine, NativeMenuItem, ResolvedMenu, default_nilesoft_config_for,
    };

    fn resolve(scene: MenuScene, ctx: &MenuContext) -> ResolvedMenu {
        let mut config = default_nilesoft_config_for(UiLocale::EnUs);
        config.behavior.menu_scene = scene;
        MenuEngine::resolve(&config, ctx, None)
    }

    #[test]
    fn scene_is_opt_in_and_round_trips() {
        let mut config = AremConfig::from_toml_str("[behavior]\nenable_search = false").unwrap();
        assert_eq!(config.behavior.menu_scene, MenuScene::Off);
        assert!(!config.to_toml_pretty().unwrap().contains("menu_scene"));
        config.behavior.menu_scene = MenuScene::Development;
        let saved = config.to_toml_pretty().unwrap();
        assert!(saved.contains("menu_scene = \"development\""));
        assert_eq!(AremConfig::from_toml_str(&saved).unwrap(), config);
    }

    #[test]
    fn auto_requires_only_recognized_source_files() {
        let mut ctx = MenuContext::sample_multi_select();
        ctx.paths[0] = "MAIN.RS".into();
        let check = |ctx: &MenuContext, expected| {
            assert_eq!(resolve(MenuScene::Auto, ctx), resolve(expected, ctx));
        };
        check(&ctx, MenuScene::Development);
        ctx.targets.push(TargetKind::Directory);
        check(&ctx, MenuScene::Daily);
        ctx.targets.pop();
        ctx.paths.push("notes.pdf".into());
        check(&ctx, MenuScene::Daily);
        check(&MenuContext::sample_background(), MenuScene::Daily);
    }

    #[test]
    fn shift_and_taskbar_keep_the_original_layout() {
        let mut ctx = MenuContext::sample_shift_file();
        assert_eq!(
            resolve(MenuScene::Minimal, &ctx),
            resolve(MenuScene::Off, &ctx)
        );
        ctx.shift_down = false;
        ctx.targets = vec![TargetKind::Taskbar];
        assert_eq!(
            resolve(MenuScene::Auto, &ctx),
            resolve(MenuScene::Off, &ctx)
        );
    }

    #[test]
    fn scenes_reorganize_existing_commands_without_losing_identity_or_search() {
        let mut ctx = MenuContext::sample_file();
        let deferred_index = ctx.native_items.len();
        ctx.native_items.push(NativeMenuItem {
            deferred: true,
            title: "Cloud".into(),
            ..Default::default()
        });
        let full = resolve(MenuScene::Off, &ctx);
        let actions = |menu: &ResolvedMenu| {
            let mut rows = menu.filter_flat("");
            for row in &mut rows {
                row.breadcrumb.clear();
            }
            rows.sort_by(|a, b| a.id.cmp(&b.id));
            rows
        };
        for scene in [MenuScene::Development, MenuScene::Daily, MenuScene::Minimal] {
            let menu = resolve(scene, &ctx);
            assert_eq!(actions(&menu), actions(&full));
            assert_eq!(menu.quick_actions, full.quick_actions);
            assert_eq!(menu.compacted_actions, full.compacted_actions);
            assert!(
                menu.entries
                    .iter()
                    .any(|entry| matches!(entry, ResolvedEntry::SubMenu(group)
                if group.deferred_index == Some(deferred_index)))
            );
            let root = |id| {
                menu.entries.iter().any(|row| match row {
                    ResolvedEntry::Action(a) => a.id == id,
                    ResolvedEntry::SubMenu(group) => group.id == id,
                    _ => false,
                })
            };
            assert!(root("native:4096")); // Open
            assert_eq!(root("terminal-here"), scene == MenuScene::Development);
            assert_eq!(root("vscode"), scene == MenuScene::Development);
            assert_eq!(root("goto"), scene == MenuScene::Daily);
            assert_eq!(root("copy-path"), scene != MenuScene::Minimal);
            assert!(
                menu.filter_flat("More commands")
                    .iter()
                    .any(|a| a.id == "open-studio")
            );
        }
    }

    #[test]
    fn minimal_keeps_disabled_checked_and_common_rows_and_skips_empty_groups() {
        let mut config = AremConfig::default();
        config.behavior.menu_scene = MenuScene::Minimal;
        let mut ctx = MenuContext::sample_file();
        ctx.native_items.truncate(4);
        ctx.native_items[2].checked = true;
        ctx.native_items[3].enabled = false;
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert_eq!(menu.entries.len(), 4);
        ctx.native_items[2].checked = false;
        let menu = MenuEngine::resolve(&config, &ctx, None);
        assert_eq!(menu.filter_flat("更多命令 Share")[0].id, "native:4100");
        assert!(menu.filter_flat("更多命令 Open").is_empty());
    }
}
