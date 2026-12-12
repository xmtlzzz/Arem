//! Some ExplorerCommand handlers publish a disabled placeholder before
//! Explorer's native menu loop completes state evaluation. Never invoke that ID.
use arem_core::{ItemAction, MenuContext, ResolvedEntry, ResolvedMenu, ResolvedOrigin, TargetKind};
use std::path::Path;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{PCWSTR, w};

fn app_path() -> Option<String> {
    // Never search the selected directory or PATH for a replacement program.
    let mut buffer = vec![0u16; 32768];
    let mut size = (buffer.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\notepad++.exe"),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let value = String::from_utf16(&buffer[..buffer.iter().position(|&c| c == 0)?]).ok()?;
    let value = value.trim().trim_matches('"');
    let path = Path::new(value);
    (path.is_absolute()
        && !value.starts_with(r"\\")
        && !value.contains('@')
        && path.file_name()?.eq_ignore_ascii_case("notepad++.exe")
        && path.is_file())
    .then(|| value.to_owned())
}

fn edit_label(title: &str) -> bool {
    let normalized = title
        .split_whitespace()
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "editwithnotepad++"
            | "以notepad++编辑"
            | "用notepad++编辑"
            | "使用notepad++编辑"
            | "使用notepad++編輯"
            | "以notepad++編輯"
            | "用notepad++編輯"
    )
}

pub fn resolve_editor(context: &MenuContext, menu: &mut ResolvedMenu) {
    resolve_with(context, menu, app_path);
}

fn resolve_with(
    context: &MenuContext,
    menu: &mut ResolvedMenu,
    locate: impl FnOnce() -> Option<String>,
) {
    if !context.targets.contains(&TargetKind::File)
        || context
            .targets
            .iter()
            .any(|t| !matches!(t, TargetKind::File | TargetKind::Multiple))
        || context.paths.is_empty()
        || context.paths.iter().any(|p| !Path::new(p).is_absolute())
    {
        return;
    }
    let mut candidates = context
        .native_items
        .iter()
        .filter(|item| !item.is_separator && item.children.is_empty() && edit_label(&item.title));
    let Some(item) = candidates.next() else {
        return;
    };
    if item.enabled || item.command_id == 0 || candidates.next().is_some() {
        return;
    }
    // Only the original root entry may be substituted. Preserve hide, rename,
    // placement and icon rules. Never revive a disabled parent or a duplicate ID.
    let Some(ResolvedEntry::Action(action)) = menu.entries.iter_mut().find(|entry| {
        matches!(entry, ResolvedEntry::Action(a) if !a.enabled &&
            matches!(a.origin, ResolvedOrigin::Native { command_id, .. } if command_id == item.command_id))
    }) else { return };
    if context
        .native_items
        .iter()
        .filter(|other| other.command_id == item.command_id)
        .count()
        != 1
    {
        return;
    }
    let Some(program) = locate() else { return };
    action.enabled = true;
    action.origin = ResolvedOrigin::Custom {
        rule_id: "arem.edit-with-notepad-plus-plus".into(),
        action: ItemAction::Launch {
            program,
            args: vec!["@sel.paths".into()],
            working_dir: None,
            admin: false,
            hidden: false,
            for_each: false,
        },
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{AremConfig, MenuEngine, NativeMenuItem, build_command_plan};

    fn sample() -> MenuContext {
        MenuContext {
            targets: vec![TargetKind::File, TargetKind::Multiple],
            paths: vec![r"C:\a document.txt".into(), r"C:\项目\@sel.path.rs".into()],
            native_items: vec![NativeMenuItem {
                command_id: 88,
                title: "以 Notepad++ 编辑".into(),
                enabled: false,
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    fn resolve(ctx: &MenuContext, locate: impl FnOnce() -> Option<String>) -> ResolvedMenu {
        let mut config = AremConfig::default();
        config.behavior.show_native_items = true;
        let mut menu = MenuEngine::resolve(&config, ctx, None);
        resolve_with(ctx, &mut menu, locate);
        menu
    }
    #[test]
    fn disabled_editor_gets_a_separate_direct_launch_for_all_files() {
        let ctx = sample();
        let menu = resolve(&ctx, || Some(r"D:\Apps\Notepad++\notepad++.exe".into()));
        let action = menu.filter_flat("Notepad++").pop().unwrap();
        assert!(action.enabled);
        let ResolvedOrigin::Custom { action, .. } = action.origin else {
            panic!()
        };
        let plans = build_command_plan(&action, &ctx, None).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].args, ctx.paths);
        assert_eq!(plans[0].program, r"D:\Apps\Notepad++\notepad++.exe");
        assert!(!plans[0].admin);
        assert!(!ctx.native_items[0].enabled);
    }
    #[test]
    fn preserve_active_entries_mixed_selections_missing_editors_and_other_commands() {
        let mut ctx = sample();
        assert!(!resolve(&ctx, || None).filter_flat("Notepad++")[0].enabled);
        ctx.native_items[0].enabled = true;
        let menu = resolve(&ctx, || panic!());
        assert!(matches!(
            menu.filter_flat("Notepad++")[0].origin,
            ResolvedOrigin::Native { command_id: 88, .. }
        ));
        ctx.native_items[0].enabled = false;
        ctx.targets.push(TargetKind::Directory);
        resolve(&ctx, || panic!());
        ctx.targets.pop();
        ctx.native_items[0].title = "Notepad++ settings".into();
        resolve(&ctx, || panic!());
        ctx.native_items[0].title = "Edit with Notepad++".into();
        ctx.native_items.push(ctx.native_items[0].clone());
        resolve(&ctx, || panic!());
    }
}
