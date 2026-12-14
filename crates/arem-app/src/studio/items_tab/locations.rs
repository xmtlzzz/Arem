//! Editable Explorer shortcuts. No launching or file system access during resolution.
use super::{ItemAction, MenuItemRule, RuleKind, TargetKind, Text, UiLocale, launch, new_item};

pub(super) fn copy_tools(locale: UiLocale) -> MenuItemRule {
    let mut group = new_item(
        RuleKind::SubMenu,
        Text::CopyTools.get(locale),
        Some("copy"),
        None,
    );
    // Explorer may omit target kinds for UNC paths with unknown attributes.
    group.condition.where_expr =
        Some("sel.count > 0 || ((sel.is_back || sel.is_desktop) && sel.dir != '')".into());
    let copy = |zh, en, icon, template: &str, condition: &str| {
        let mut item = new_item(
            RuleKind::Item,
            if locale == UiLocale::ZhCn { zh } else { en },
            Some(icon),
            Some(ItemAction::CopyText {
                template: template.into(),
            }),
        );
        item.condition.where_expr = Some(condition.into());
        item
    };
    let selected = "sel.count > 0";
    let files = "sel.count > 0 && sel.is_file && !sel.is_dir && !sel.is_drive";
    let absolute = "sel.count > 0 && sel.root != ''";
    group.children = vec![
        copy(
            "当前文件夹路径",
            "Current folder path",
            "folder",
            "@sel.dir",
            "sel.count == 0",
        ),
        copy(
            "上级文件夹路径",
            "Parent folder path",
            "folder",
            "@sel.parent",
            "sel.count == 0 && sel.parent != '' && sel.parent != sel.dir",
        ),
        copy(
            "完整路径",
            "Full paths",
            "copy",
            "@sel.paths_lines",
            selected,
        ),
        copy(
            "带引号的路径",
            "Quoted paths",
            "code",
            "@sel.paths",
            selected,
        ),
        copy(
            "正斜杠路径",
            "Forward-slash paths",
            "code",
            "@sel.posix_lines",
            selected,
        ),
        copy(
            "所在文件夹路径（去重）",
            "Containing folders (unique)",
            "folder",
            "@sel.dirs_lines",
            "sel.count > 0 && !sel.is_drive && sel.parent != ''",
        ),
        copy(
            "名称",
            "Names",
            "file",
            "@sel.names_lines",
            "sel.count > 0 && !sel.is_drive",
        ),
        copy(
            "文件名（不含扩展名）",
            "Names without extensions",
            "file",
            "@sel.stems_lines",
            files,
        ),
        copy(
            "文件扩展名",
            "File extensions",
            "file",
            "@sel.exts_lines",
            &format!("{files} && sel.has_ext"),
        ),
        copy("文件 URI", "File URIs", "link", "@sel.uris_lines", absolute),
        copy(
            "Markdown 链接",
            "Markdown links",
            "link",
            "@sel.markdown_lines",
            absolute,
        ),
    ];
    group
}

pub(super) fn places(locale: UiLocale) -> MenuItemRule {
    let mut group = new_item(
        RuleKind::SubMenu,
        Text::Places.get(locale),
        Some("folder"),
        None,
    );
    // Taskbar configuration retains only top-level rules explicitly targeting it.
    group.condition.targets = vec![TargetKind::Any, TargetKind::Taskbar];
    for (zh, en, target) in [
        ("此电脑", "This PC", "shell:MyComputerFolder"),
        ("用户文件夹", "User profile", "shell:Profile"),
        ("桌面", "Desktop", "shell:Desktop"),
        ("下载", "Downloads", "shell:Downloads"),
        ("文档", "Documents", "shell:Personal"),
        ("图片", "Pictures", "shell:My Pictures"),
        ("最近使用的项目", "Recent items", "shell:Recent"),
        ("回收站", "Recycle Bin", "shell:RecycleBinFolder"),
        ("应用程序", "Applications", "shell:AppsFolder"),
    ] {
        group.children.push(new_item(
            RuleKind::Item,
            if locale == UiLocale::ZhCn { zh } else { en },
            Some("folder"),
            Some(launch("explorer.exe", &[target])),
        ));
    }
    group
        .children
        .push(new_item(RuleKind::Separator, "", None, None));
    for (zh, en, url) in [
        ("Windows 设置", "Windows Settings", "ms-settings:"),
        ("显示设置", "Display settings", "ms-settings:display"),
        (
            "网络和 Internet",
            "Network and Internet",
            "ms-settings:network",
        ),
        (
            "Windows 更新",
            "Windows Update",
            "ms-settings:windowsupdate",
        ),
    ] {
        group.children.push(new_item(
            RuleKind::Item,
            if locale == UiLocale::ZhCn { zh } else { en },
            Some("settings"),
            Some(ItemAction::OpenUrl { url: url.into() }),
        ));
    }
    group
}

#[cfg(test)]
mod tests {
    use super::super::{QuickTemplate, Settings};
    use super::*;
    use arem_core::{
        AremConfig, MenuContext, MenuEngine, ResolvedEntry, ResolvedOrigin, expand_template,
    };

    fn preset(template: QuickTemplate, locale: UiLocale) -> Settings {
        let mut settings = Settings {
            core: AremConfig::default(),
            ..Settings::default()
        };
        settings.core.behavior.locale = locale;
        settings.core.behavior.show_native_items = false;
        settings.core.items.push(template.rule(locale));
        let parsed = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
        assert_eq!(parsed.core.items, settings.core.items);
        parsed
    }

    #[test]
    fn copy_tools_hide_inapplicable_actions_in_mixed_and_background_contexts() {
        let settings = preset(QuickTemplate::CopyTools, UiLocale::EnUs);
        let templates = |ctx: &MenuContext| {
            let entries = MenuEngine::resolve(&settings.core, ctx, None).entries;
            if entries.is_empty() {
                return Vec::new();
            }
            let [ResolvedEntry::SubMenu(group)] = &entries[..] else {
                panic!("{entries:?}")
            };
            assert_eq!(group.title, "Copy tools");
            group
                .children
                .iter()
                .map(|entry| {
                    let ResolvedEntry::Action(row) = entry else {
                        panic!("{entry:?}")
                    };
                    let ResolvedOrigin::Custom {
                        action: ItemAction::CopyText { template },
                        ..
                    } = &row.origin
                    else {
                        panic!("{row:?}")
                    };
                    assert!(
                        !expand_template(template, ctx, None).is_empty(),
                        "{template}"
                    );
                    template.clone()
                })
                .collect::<Vec<_>>()
        };
        let mut ctx = MenuContext::sample_multi_select();
        let files = templates(&ctx);
        for name in [
            "@sel.exts_lines",
            "@sel.stems_lines",
            "@sel.uris_lines",
            "@sel.markdown_lines",
        ] {
            assert!(files.iter().any(|s| s == name));
        }
        ctx.targets.push(TargetKind::Directory);
        ctx.paths.push(r"C:\folder.v2".into());
        for selection in [&ctx, &MenuContext::sample_folder()] {
            let names = templates(selection);
            assert!(names.iter().any(|s| s == "@sel.names_lines"));
            assert!(
                !names
                    .iter()
                    .any(|s| matches!(s.as_str(), "@sel.exts_lines" | "@sel.stems_lines"))
            );
        }
        let mut ctx = MenuContext::sample_file();
        ctx.paths[0] = r"C:\LICENSE".into();
        assert!(!templates(&ctx).iter().any(|s| s == "@sel.exts_lines"));
        ctx.targets = vec![TargetKind::Drive];
        ctx.paths[0] = r"C:\".into();
        assert!(!templates(&ctx).iter().any(|s| s == "@sel.names_lines"));
        ctx.targets.clear();
        ctx.paths[0] = r"\\server\share\untyped.txt".into();
        let untyped = templates(&ctx);
        assert!(untyped.iter().any(|s| s == "@sel.uris_lines"));
        assert!(!untyped.iter().any(|s| s == "@sel.exts_lines"));
        let mut ctx = MenuContext::sample_background();
        assert_eq!(templates(&ctx), ["@sel.dir", "@sel.parent"]);
        ctx.directory = Some(r"C:\".into());
        assert_eq!(templates(&ctx), ["@sel.dir"]);
        ctx.directory = None;
        assert!(templates(&ctx).is_empty());
        assert!(templates(&arem_runtime::taskbar::context()).is_empty());
    }

    #[test]
    fn places_use_known_folders_and_settings_without_requiring_a_selection() {
        for (locale, title) in [(UiLocale::EnUs, "Go to"), (UiLocale::ZhCn, "常用位置")] {
            let settings = preset(QuickTemplate::Places, locale);
            let scoped = arem_runtime::taskbar::for_taskbar(&settings);
            for (config, ctx) in [
                (&settings.core, MenuContext::sample_file()),
                (&settings.core, MenuContext::sample_background()),
                (&scoped.core, arem_runtime::taskbar::context()),
            ] {
                let menu = MenuEngine::resolve(config, &ctx, None);
                let group = menu
                    .entries
                    .iter()
                    .find_map(|entry| match entry {
                        ResolvedEntry::SubMenu(group) if group.title == title => Some(group),
                        _ => None,
                    })
                    .unwrap();
                let mut targets = Vec::new();
                for entry in &group.children {
                    let ResolvedEntry::Action(row) = entry else {
                        continue;
                    };
                    let ResolvedOrigin::Custom { action, .. } = &row.origin else {
                        panic!("{row:?}")
                    };
                    match action {
                        ItemAction::Launch {
                            program,
                            args,
                            admin: false,
                            hidden: false,
                            for_each: false,
                            ..
                        } if program == "explorer.exe"
                            && args.len() == 1
                            && args[0].starts_with("shell:") =>
                        {
                            targets.push(args[0].as_str())
                        }
                        ItemAction::OpenUrl { url } if url.starts_with("ms-settings:") => {
                            targets.push(url.as_str())
                        }
                        _ => panic!("{action:?}"),
                    }
                }
                assert!(targets.contains(&"shell:Downloads"));
                assert!(targets.contains(&"ms-settings:display"));
            }
        }
    }
}
