use super::{BuiltinCommand, ItemAction, MenuItemRule, RuleKind, Text, UiLocale, launch, new_item};
use crate::i18n::builtin_label;
use std::path::{Path, PathBuf};

pub(super) fn preset(locale: UiLocale) -> MenuItemRule {
    let mut group = new_item(
        RuleKind::SubMenu,
        Text::FileTools.get(locale),
        Some("folder"),
        None,
    );
    let files = "sel.count > 0 && sel.count <= 512 && sel.is_file && !sel.is_dir && !sel.is_drive";
    let items = "sel.count > 0 && sel.count <= 512 && (sel.is_file || sel.is_dir) && !sel.is_drive";
    for (command, condition) in [
        (BuiltinCommand::ChangeExtension, files),
        (BuiltinCommand::AddFilePrefix, files),
        (BuiltinCommand::AddFileSuffix, files),
        (BuiltinCommand::ReplaceFileText, files),
        (BuiltinCommand::NumberFiles, files),
        (BuiltinCommand::CopyToFolder, items),
        (BuiltinCommand::MoveToFolder, items),
        (
            BuiltinCommand::OpenShortcutLocation,
            "sel.count == 1 && sel.is_file && has_ext('lnk')",
        ),
        (BuiltinCommand::FileSha256, files),
        (BuiltinCommand::InvertSelection, "sel.has_view"),
        (BuiltinCommand::SelectAll, "sel.has_view"),
        (BuiltinCommand::SelectNone, "sel.has_view"),
    ] {
        let mut item = new_item(
            RuleKind::Item,
            builtin_label(command).get(locale),
            Some("file"),
            Some(ItemAction::Builtin { command }),
        );
        item.condition.where_expr = Some(condition.into());
        group.children.push(item);
    }
    group
}

// A bounded list of install locations, probed only on the explicit Studio click.
// Never resolve a relative executable against the selected folder or the PATH.
pub(super) fn installed(locale: UiLocale) -> MenuItemRule {
    let roots = ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    detected(locale, &roots, registered, |p| {
        p.symlink_metadata().is_ok_and(|m| m.is_file())
    })
}

fn registered(name: &str) -> Vec<PathBuf> {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::core::PCWSTR;
    let key: Vec<_> = format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{name}\0")
        .encode_utf16()
        .collect();
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|hive| {
            let mut data = vec![0u16; 4096];
            let mut len = (data.len() * 2) as u32;
            unsafe {
                RegGetValueW(
                    hive,
                    PCWSTR(key.as_ptr()),
                    None,
                    RRF_RT_REG_SZ,
                    None,
                    Some(data.as_mut_ptr().cast()),
                    Some(&mut len),
                )
            }
            .ok()
            .ok()?;
            let value = String::from_utf16(&data[..data.iter().position(|&u| u == 0)?]).ok()?;
            Some(PathBuf::from(value.trim_matches('"')))
        })
        .collect()
}

fn detected(
    locale: UiLocale,
    roots: &[PathBuf],
    app_paths: impl Fn(&str) -> Vec<PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> MenuItemRule {
    let mut group = new_item(
        RuleKind::SubMenu,
        Text::InstalledTools.get(locale),
        Some("folder"),
        None,
    );
    let editor = "sel.count > 0 && (sel.is_file || sel.is_dir) && !sel.is_drive";
    let files = "sel.count > 0 && sel.is_file && !sel.is_dir && !sel.is_drive";
    let single = "sel.count == 1 && (sel.is_file || sel.is_dir) && !sel.is_drive";
    let apps: &[(&str, &str, &[&str], &str)] = &[
        (
            "Visual Studio Code",
            r"Microsoft VS Code\Code.exe",
            &["@sel.paths"],
            editor,
        ),
        (
            "Notepad++",
            r"Notepad++\notepad++.exe",
            &["@sel.paths"],
            files,
        ),
        (
            "Windows Terminal",
            r"Microsoft\WindowsApps\wt.exe",
            &["-d", "@expr(if(sel.is_back, sel.dir, sel.path))"],
            "(sel.is_back || (sel.is_dir && sel.count == 1)) && !(sel.path contains ';') && !(sel.dir contains ';')",
        ),
        (
            "Sublime Text",
            r"Sublime Text\sublime_text.exe",
            &["@sel.paths"],
            editor,
        ),
        ("7-Zip", r"7-Zip\7zFM.exe", &["@sel.path"], single),
        ("WinRAR", r"WinRAR\WinRAR.exe", &["@sel.path"], single),
        ("VLC", r"VideoLAN\VLC\vlc.exe", &["@sel.paths"], files),
    ];
    for &(title, relative, args, condition) in apps {
        let name = relative.rsplit('\\').next().unwrap();
        let exe = roots
            .iter()
            .filter(|root| root.is_absolute())
            .flat_map(|root| [root.join(relative), root.join("Programs").join(relative)])
            .chain(app_paths(name))
            .find(|p| {
                p.is_absolute()
                    && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))
                    && p.to_str()
                        .is_some_and(|s| !s.contains('@') && !s.starts_with(r"\\"))
                    && exists(p)
            });
        if let Some(path) = exe.and_then(|p| p.into_os_string().into_string().ok()) {
            let mut item = new_item(RuleKind::Item, title, None, Some(launch(&path, args)));
            item.condition.where_expr = Some(condition.into());
            group.children.push(item);
        }
    }
    group
}

#[cfg(test)]
mod tests {
    use super::super::{MenuContext, QuickTemplate, Settings};
    use super::*;
    use arem_core::{AremConfig, MenuEngine};

    #[test]
    fn file_tools_round_trip_and_require_the_right_context() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let mut settings = Settings {
                core: AremConfig::default(),
                ..Settings::default()
            };
            settings
                .core
                .items
                .push(QuickTemplate::FileTools.rule(locale));
            settings.core.behavior.show_native_items = false;
            let parsed = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
            assert_eq!(parsed.core.items, settings.core.items);
            let resolve =
                |ctx: &MenuContext| MenuEngine::resolve(&parsed.core, ctx, None).filter_flat("");
            assert_eq!(resolve(&MenuContext::sample_folder()).len(), 2);
            let mut ctx = MenuContext::sample_multi_select();
            assert_eq!(resolve(&ctx).len(), 8);
            let mut link = MenuContext::sample_file();
            link.paths[0] = r"C:\Test\示例.LNK".into();
            assert_eq!(resolve(&link).len(), 9);
            ctx.capture = Some(Box::default());
            ctx.capture.as_mut().unwrap().explorer_view = 123;
            assert_eq!(resolve(&ctx).len(), 11);
            let mut background = MenuContext::sample_background();
            background.capture = ctx.capture;
            assert_eq!(
                resolve(&background)[0].title,
                Text::InvertSelection.get(locale)
            );
        }
    }

    #[test]
    fn installed_group_uses_only_detected_programs_once() {
        let roots = [
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"D:\Tools"),
        ];
        let locale = UiLocale::ZhCn;
        assert!(
            detected(locale, &roots, |_| vec![], |_| false)
                .children
                .is_empty()
        );
        let group = detected(
            locale,
            &roots,
            |_| vec![],
            |path| {
                matches!(
                    path.file_name().unwrap().to_str(),
                    Some("Code.exe" | "wt.exe")
                )
            },
        );
        assert_eq!(group.children.len(), 2);
        let ctx = MenuContext::sample_multi_select();
        let plans =
            arem_core::build_command_plan(group.children[0].action.as_ref().unwrap(), &ctx, None)
                .unwrap();
        assert_eq!(
            plans[0].program,
            r"C:\Program Files\Microsoft VS Code\Code.exe"
        );
        assert_eq!(plans[0].args, ctx.paths);
        let condition = group.children[1].condition.where_expr.as_ref().unwrap();
        assert!(arem_core::eval::eval_where(condition, &MenuContext::sample_folder()).unwrap());
        assert!(arem_core::eval::eval_where(condition, &MenuContext::sample_background()).unwrap());
        assert!(!arem_core::eval::eval_where(condition, &ctx).unwrap());
        let background = MenuContext::sample_background();
        let plans = arem_core::build_command_plan(
            group.children[1].action.as_ref().unwrap(),
            &background,
            None,
        )
        .unwrap();
        assert_eq!(plans[0].args[1], background.directory.unwrap());
        let tools = detected(
            locale,
            &[],
            |_| vec![PathBuf::from(r"D:\Tools\Notepad++\notepad++.exe")],
            |_| true,
        );
        assert_eq!(tools.children.len(), 1);
        assert_eq!(tools.children[0].title, "Notepad++");
    }

    #[test]
    fn installed_rules_point_to_existing_files() {
        for tool in installed(UiLocale::ZhCn).children {
            let Some(ItemAction::Launch { program, .. }) = tool.action else {
                panic!("Expected a launch")
            };
            assert!(Path::new(&program).is_absolute());
            assert!(Path::new(&program).symlink_metadata().is_ok());
            println!("Detected {}", tool.title);
        }
    }
}
