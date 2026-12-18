//! Windows 11 can publish a third-party shell handler twice (an enabled
//! sparse-package command plus a greyed-out classic placeholder), and some
//! ExplorerCommand handlers publish a disabled placeholder before Explorer's
//! native menu loop completes state evaluation. This post-processing drops only
//! redundant disabled placeholders and keeps the local Notepad++ fallback.
//! Never invoke a disabled placeholder ID.
use arem_core::context::native_title_key;
use arem_core::{
    ItemAction, MenuContext, NativeMenuItem, ResolvedEntry, ResolvedMenu, ResolvedOrigin,
    ResolvedSubMenu, TargetKind,
};
use std::collections::{HashMap, HashSet};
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

fn edit_label_text(display_title: &str) -> bool {
    // Localized command labels from NppShell. A name containing just the
    // product name could be a different action, e.g. extension settings.
    let title = native_title_key(display_title);
    if !title.contains("notepad++") {
        return false;
    }
    matches!(
        title.as_str(),
        "edit dengan notepad++"
            | "editar com o notepad++"
            | "editar con notepad++"
            | "editează cu notepad++"
            | "editovat pomocí notepad++"
            | "edytuj w notepad++"
            | "mit notepad++ bearbeiten"
            | "modifica con notepad++"
            | "mudificà cù notepad++"
            | "notepad++ में एडिट करें"
            | "notepad++ பயன்படுத்தி தொகுக்க"
            | "notepad++ で編集"
            | "notepad++로 편집"
            | "rediger i notepad++"
            | "rediger med notepad++"
            | "redigera med notepad++"
            | "sửa bằng notepad++"
            | "uredi s notepad++"
            | "éditer avec notepad++"
            | "επεξεργασία στο notepad++"
            | "редагувати в notepad++"
            | "редактиране с notepad++"
            | "редактировать в notepad++"
    ) || matches!(
        title.split_whitespace().collect::<String>().as_str(),
        "editwithnotepad++"
            | "以notepad++编辑"
            | "用notepad++编辑"
            | "使用notepad++编辑"
            | "使用notepad++編輯"
            | "以notepad++編輯"
            | "用notepad++編輯"
            | "使用notepad++打開"
            | "使用notepad++打开"
    )
}

fn edit_label(item: &NativeMenuItem) -> bool {
    edit_label_text(&item.display_title())
}

fn no_explicit_verb(item: &NativeMenuItem) -> bool {
    item.verb
        .as_deref()
        .is_none_or(|verb| verb.trim().is_empty())
}

fn is_synthetic_container(submenu: &ResolvedSubMenu) -> bool {
    submenu.id.starts_with("native-group:") || submenu.id == "arem.scene.more"
}

fn entry_enabled(entry: &ResolvedEntry) -> bool {
    match entry {
        ResolvedEntry::Action(action) => action.enabled,
        ResolvedEntry::SubMenu(submenu) => submenu.enabled,
        ResolvedEntry::Separator => false,
    }
}

fn normalize_separators(entries: &mut Vec<ResolvedEntry>) {
    let mut normalized = Vec::with_capacity(entries.len());
    let mut needs_separator = false;
    for entry in entries.drain(..) {
        if matches!(entry, ResolvedEntry::Separator) {
            needs_separator = !normalized.is_empty();
        } else {
            if needs_separator {
                normalized.push(ResolvedEntry::Separator);
                needs_separator = false;
            }
            normalized.push(entry);
        }
    }
    *entries = normalized;
}

fn menu_has_enabled_native(menu: &ResolvedMenu, target_id: u32) -> bool {
    let matches_enabled = |entry: &ResolvedEntry| {
        matches!(
            entry,
            ResolvedEntry::Action(action)
                if action.enabled
                    && matches!(
                        action.origin,
                        ResolvedOrigin::Native { command_id, .. } if command_id == target_id
                    )
        )
    };
    menu.entries.iter().any(|entry| match entry {
        entry if matches_enabled(entry) => true,
        ResolvedEntry::SubMenu(group) if is_synthetic_container(group) => {
            group.children.iter().any(matches_enabled)
        }
        _ => false,
    })
}

/// On Windows 11, Notepad++ can register both a Packaged COM sparse package
/// (`NppShell.msix`) and a classic `HKCR\*\shell\ANotepad++64` handler, causing
/// Explorer to emit an enabled entry alongside a disabled placeholder (or two
/// enabled duplicates). When an enabled native entry is already present in the
/// resolved menu, drop the redundant duplicate entries and normalize separators.
fn deduplicate_editors(
    context: &MenuContext,
    menu: &mut ResolvedMenu,
    candidates: &[&NativeMenuItem],
) -> bool {
    let Some(kept) = candidates
        .iter()
        .copied()
        .filter(|item| {
            item.enabled
                && item.is_command()
                && !item.checked
                && no_explicit_verb(item)
                && menu_has_enabled_native(menu, item.command_id)
        })
        .find(|item| NativeMenuItem::unique_command_id(&context.native_items, item.command_id))
    else {
        return false;
    };
    let kept_id = kept.command_id;

    let mut drop_disabled_ids = HashSet::new();
    let mut drop_zero_disabled = false;
    let mut drop_enabled_ids = HashSet::new();

    for &item in candidates {
        if item.checked || !no_explicit_verb(item) {
            continue;
        }
        if !item.enabled {
            if item.is_command() {
                if item.command_id != kept_id
                    && NativeMenuItem::unique_command_id(&context.native_items, item.command_id)
                {
                    drop_disabled_ids.insert(item.command_id);
                }
            } else if item.command_id == 0 {
                drop_zero_disabled = true;
            }
        } else if item.is_command()
            && item.command_id != kept_id
            && NativeMenuItem::unique_command_id(&context.native_items, item.command_id)
        {
            drop_enabled_ids.insert(item.command_id);
        }
    }

    if drop_disabled_ids.is_empty() && !drop_zero_disabled && drop_enabled_ids.is_empty() {
        return true;
    }

    let should_drop = |entry: &ResolvedEntry| {
        let ResolvedEntry::Action(action) = entry else {
            return false;
        };
        let ResolvedOrigin::Native { command_id, verb } = &action.origin else {
            return false;
        };
        if !action.enabled {
            drop_disabled_ids.contains(command_id)
                || (drop_zero_disabled
                    && *command_id == 0
                    && verb.as_deref().is_none_or(|v| v.trim().is_empty())
                    && edit_label_text(&action.title))
        } else {
            drop_enabled_ids.contains(command_id)
        }
    };

    let mut root_changed = false;
    let mut index = 0;
    while index < menu.entries.len() {
        if should_drop(&menu.entries[index]) {
            menu.entries.remove(index);
            root_changed = true;
            continue;
        }
        if let ResolvedEntry::SubMenu(group) = &mut menu.entries[index]
            && is_synthetic_container(group)
        {
            let before = group.children.len();
            group.children.retain(|child| !should_drop(child));
            if group.children.len() != before {
                normalize_separators(&mut group.children);
                if group.children.is_empty() {
                    menu.entries.remove(index);
                    root_changed = true;
                    continue;
                }
                group.enabled = group.children.iter().any(entry_enabled);
            }
        }
        index += 1;
    }
    if root_changed {
        normalize_separators(&mut menu.entries);
    }
    true
}

pub fn resolve_editor(context: &MenuContext, menu: &mut ResolvedMenu) {
    resolve_with(context, menu, app_path);
}

/// A root leaf that may participate in a duplicate pair. Explicit verbs,
/// checkmarks and submenus carry user-visible semantics and are never touched.
fn duplicate_leaf(item: &NativeMenuItem) -> bool {
    item.is_command() && !item.checked && no_explicit_verb(item)
}

fn menu_contains_enabled_native(entries: &[ResolvedEntry], target_id: u32) -> bool {
    entries.iter().any(|entry| match entry {
        ResolvedEntry::Action(action) => {
            action.enabled
                && matches!(
                    action.origin,
                    ResolvedOrigin::Native { command_id, .. } if command_id == target_id
                )
        }
        ResolvedEntry::SubMenu(submenu) if submenu.enabled => {
            menu_contains_enabled_native(&submenu.children, target_id)
        }
        _ => false,
    })
}

fn remove_disabled_native(entries: &mut Vec<ResolvedEntry>, drop_ids: &HashSet<u32>) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index < entries.len() {
        let remove = matches!(
            &entries[index],
            ResolvedEntry::Action(action)
                if !action.enabled
                    && matches!(
                        action.origin,
                        ResolvedOrigin::Native { command_id, .. } if drop_ids.contains(&command_id)
                    )
        );
        if remove {
            entries.remove(index);
            changed = true;
            continue;
        }
        if let ResolvedEntry::SubMenu(group) = &mut entries[index]
            && remove_disabled_native(&mut group.children, drop_ids)
        {
            changed = true;
            normalize_separators(&mut group.children);
            if is_synthetic_container(group) {
                if group.children.is_empty() {
                    entries.remove(index);
                    continue;
                }
                group.enabled = group.children.iter().any(entry_enabled);
            }
        }
        index += 1;
    }
    if changed {
        normalize_separators(entries);
    }
    changed
}

/// Windows 11 can expose any third-party handler twice: an enabled
/// sparse-package command and a greyed-out classic placeholder. When the root
/// capture contains exactly one enabled leaf and exactly one disabled leaf with
/// the same normalized title (no explicit verb, no checkmark, no children, and
/// a unique command id each), and the enabled row is still displayed after rule
/// resolution, drop the placeholder wherever the rules moved it (root,
/// `native-group:*`, or `arem.scene.more`) and normalize separators.
///
/// Deliberately conservative: an explicit verb, a checkmark, children, or a
/// disabled row without an enabled counterpart is never removed.
fn drop_redundant_placeholders(
    context: &MenuContext,
    root_items: &[NativeMenuItem],
    menu: &mut ResolvedMenu,
) -> bool {
    let mut groups: HashMap<String, (Vec<u32>, Vec<u32>)> = HashMap::new();
    for item in root_items.iter().filter(|item| duplicate_leaf(item)) {
        let key = native_title_key(&item.display_title());
        if key.trim().is_empty() {
            continue;
        }
        let (enabled, disabled) = groups.entry(key).or_default();
        if item.enabled {
            enabled.push(item.command_id);
        } else {
            disabled.push(item.command_id);
        }
    }

    let mut drop_ids = HashSet::new();
    for (enabled, disabled) in groups.values() {
        let ([enabled_id], [disabled_id]) = (enabled.as_slice(), disabled.as_slice()) else {
            continue;
        };
        if enabled_id == disabled_id
            || !NativeMenuItem::unique_command_id(&context.native_items, *enabled_id)
            || !NativeMenuItem::unique_command_id(&context.native_items, *disabled_id)
        {
            continue;
        }
        if menu_contains_enabled_native(&menu.entries, *enabled_id) {
            drop_ids.insert(*disabled_id);
        }
    }
    if drop_ids.is_empty() {
        return false;
    }
    remove_disabled_native(&mut menu.entries, &drop_ids)
}

fn resolve_with(
    context: &MenuContext,
    menu: &mut ResolvedMenu,
    locate: impl FnOnce() -> Option<String>,
) {
    if context.capture.as_deref().is_some_and(|s| s.deferred_root) {
        let [root] = context.native_items.as_slice() else {
            return;
        };
        if root.is_separator
            || !root.enabled
            || !root.deferred
            || root.command_id != 0
            || root.children.is_empty()
        {
            return;
        }
        let Some(group) = menu.entries.iter_mut().find_map(|entry| match entry {
            ResolvedEntry::SubMenu(group) if group.deferred_index == Some(0) => Some(group),
            _ => None,
        }) else {
            return;
        };
        let children = std::mem::take(&mut group.children);
        let mut resolved = ResolvedMenu {
            entries: children,
            ..Default::default()
        };
        resolve_root(context, &root.children, &mut resolved, locate);
        group.children = resolved.entries;
        return;
    }
    resolve_root(context, &context.native_items, menu, locate);
}

fn resolve_root(
    context: &MenuContext,
    root_items: &[NativeMenuItem],
    menu: &mut ResolvedMenu,
    locate: impl FnOnce() -> Option<String>,
) {
    // Clean every third-party duplicate before the Notepad++-specific pass so a
    // grey placeholder never survives into the Win32 or GPUI renderer.
    drop_redundant_placeholders(context, root_items, menu);
    let candidates: Vec<&NativeMenuItem> = root_items
        .iter()
        .filter(|item| {
            !item.is_separator && !item.deferred && item.children.is_empty() && edit_label(item)
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    if deduplicate_editors(context, menu, &candidates) {
        return;
    }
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
    let [item] = candidates.as_slice() else {
        return;
    };
    if item.enabled
        || item.checked
        || !item.is_command()
        || !no_explicit_verb(item)
        || !NativeMenuItem::unique_command_id(&context.native_items, item.command_id)
    {
        return;
    }
    // A placement rule may have moved this root command into a synthetic
    // group. Never enter or re-enable a submenu supplied by Explorer.
    let candidate = |entry: &ResolvedEntry| {
        matches!(entry, ResolvedEntry::Action(a) if !a.enabled &&
            matches!(a.origin, ResolvedOrigin::Native { command_id, .. } if command_id == item.command_id))
    };
    let Some((ResolvedEntry::Action(action), parent)) =
        menu.entries.iter_mut().find_map(|entry| match entry {
            entry if candidate(entry) => Some((entry, None)),
            ResolvedEntry::SubMenu(group) if group.id.starts_with("native-group:") => group
                .children
                .iter_mut()
                .find(|child| candidate(child))
                .map(|child| (child, Some(&mut group.enabled))),
            _ => None,
        })
    else {
        return;
    };
    let Some(program) = locate() else { return };
    if let Some(enabled) = parent {
        *enabled = true;
    }
    action.enabled = true;
    let automatic_icon = action.icon.as_deref().is_none_or(|icon| {
        let icon = icon.trim();
        icon.is_empty() || icon.eq_ignore_ascii_case("auto")
    });
    if context
        .capture
        .as_deref()
        .is_some_and(|capture| capture.light_icons)
        && action.native_icon.is_none()
        && automatic_icon
    {
        action.icon = Some("edit".into());
    }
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
    use arem_core::{
        AremConfig, MenuActionRow, MenuEngine, MenuView, MenuViewItem, NativeMenuItem,
        build_command_plan,
    };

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
    fn resolve_with_config(
        ctx: &MenuContext,
        config: &AremConfig,
        locate: impl FnOnce() -> Option<String>,
    ) -> ResolvedMenu {
        let mut menu = MenuEngine::resolve(config, ctx, None);
        resolve_with(ctx, &mut menu, locate);
        menu
    }
    fn find_view_action<'a>(items: &'a [MenuViewItem], title: &str) -> Option<&'a MenuActionRow> {
        items.iter().find_map(|item| match item {
            MenuViewItem::Action(row) if row.title.contains(title) => Some(row),
            MenuViewItem::SubMenu(sub) => find_view_action(&sub.children, title),
            _ => None,
        })
    }
    fn icon_config(icon: &str) -> AremConfig {
        let mut config = AremConfig::from_toml_str(&format!(
            r#"
            [[native_rules]]
            id = "icon"
            find = ["*Notepad++*"]
            operation = {{ type = "rename", new_title = "以 Notepad++ 编辑", new_icon = "{icon}" }}
            "#
        ))
        .unwrap();
        config.behavior.show_native_items = true;
        config
    }
    fn light_context(light_icons: bool) -> MenuContext {
        let mut ctx = sample();
        ctx.capture = Some(Box::new(arem_core::MenuCaptureStats {
            light_icons,
            ..Default::default()
        }));
        ctx
    }
    #[test]
    fn grouped_editor_enables_its_synthetic_parent_only_when_installed() {
        let ctx = sample();
        let mut config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "editors"
            find = ["*Notepad++*"]
            operation = { type = "move_to_submenu", submenu_title = "Editors" }
        "#,
        )
        .unwrap();
        config.behavior.show_native_items = true;
        let mut menu = MenuEngine::resolve(&config, &ctx, None);
        for installed in [false, true] {
            resolve_with(&ctx, &mut menu, || {
                installed.then(|| r"D:\Apps\Notepad++\notepad++.exe".into())
            });
            let group = menu
                .entries
                .iter()
                .find_map(|entry| match entry {
                    ResolvedEntry::SubMenu(g) if g.title == "Editors" => Some(g),
                    _ => None,
                })
                .unwrap();
            assert_eq!(group.enabled, installed);
            assert!(
                matches!(&group.children[..], [ResolvedEntry::Action(a)] if a.enabled == installed)
            );
        }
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
    fn light_icons_fallback_uses_builtin_edit_without_launch_program() {
        let program = r"D:\Apps\Notepad++\notepad++.exe";
        let ctx = light_context(true);
        let menu = resolve(&ctx, || Some(program.into()));
        let view = MenuView::from_resolved(&menu);
        let row = find_view_action(&view.items, "Notepad++").unwrap();
        assert!(row.enabled);
        assert_eq!(row.icon.key.as_deref(), Some("edit"));
        assert_eq!(row.icon.launch_program, None);
        let action = menu.filter_flat("Notepad++").pop().unwrap();
        let ResolvedOrigin::Custom { action, .. } = &action.origin else {
            panic!()
        };
        let plans = build_command_plan(action, &ctx, None).unwrap();
        assert_eq!(plans[0].args, ctx.paths);
        assert_eq!(plans[0].program, program);

        for icon in ["", "auto", " AUTO "] {
            let menu = resolve_with_config(&ctx, &icon_config(icon), || Some(program.into()));
            let view = MenuView::from_resolved(&menu);
            let row = find_view_action(&view.items, "Notepad++").unwrap();
            assert_eq!(row.icon.key.as_deref(), Some("edit"), "{icon:?}");
            assert_eq!(row.icon.launch_program, None, "{icon:?}");
        }

        let explicit = resolve_with_config(&ctx, &icon_config("terminal"), || Some(program.into()));
        let view = MenuView::from_resolved(&explicit);
        let row = find_view_action(&view.items, "Notepad++").unwrap();
        assert_eq!(row.icon.key.as_deref(), Some("terminal"));
        assert_eq!(row.icon.launch_program, None);

        let mut with_bitmap = light_context(true);
        with_bitmap.native_items[0].icon_rgba =
            arem_core::MenuIconData::from_rgba(1, 1, &[1, 2, 3, 255]);
        let menu = resolve(&with_bitmap, || Some(program.into()));
        let view = MenuView::from_resolved(&menu);
        let row = find_view_action(&view.items, "Notepad++").unwrap();
        assert_eq!(row.icon.key, None);
        assert!(row.icon.native.is_some());

        let normal = resolve(&light_context(false), || Some(program.into()));
        let view = MenuView::from_resolved(&normal);
        let row = find_view_action(&view.items, "Notepad++").unwrap();
        assert_eq!(row.icon.key, None);
        assert_eq!(row.icon.launch_program.as_deref(), Some(program));
    }

    #[test]
    fn light_icons_deferred_root_fallback_avoids_launch_program() {
        let program = r"D:\Apps\Notepad++\notepad++.exe";
        for light_icons in [false, true] {
            let mut ctx = sample();
            let children = ctx.native_items.clone();
            ctx.native_items = vec![NativeMenuItem {
                enabled: true,
                deferred: true,
                command_id: 0,
                title: "System".into(),
                children,
                ..Default::default()
            }];
            ctx.capture = Some(Box::new(arem_core::MenuCaptureStats {
                deferred_root: true,
                light_icons,
                ..Default::default()
            }));
            let menu = resolve(&ctx, || Some(program.into()));
            let view = MenuView::from_resolved(&menu);
            let row = find_view_action(&view.items, "Notepad++").unwrap();
            assert!(row.enabled);
            if light_icons {
                assert_eq!(row.icon.key.as_deref(), Some("edit"));
                assert_eq!(row.icon.launch_program, None);
            } else {
                assert_eq!(row.icon.key, None);
                assert_eq!(row.icon.launch_program.as_deref(), Some(program));
            }
        }
    }
    #[test]
    fn localized_editor_labels_accept_mnemonics_but_reject_conflicting_commands() {
        let mut ctx = sample();
        ctx.native_items[0].title.clear();
        for label in [
            "Edit with &Notepad++\tCtrl+E",
            "以 &Notepad++ 編輯(&E)",
            "&Notepad++ で編集",
            "Éditer avec &Notepad++",
            "Mit &Notepad++ bearbeiten",
            "Редактировать в &Notepad++",
            "&Notepad++로 편집",
        ] {
            ctx.native_items[0].raw_title = label.into();
            let menu = resolve(&ctx, || Some(r"D:\Apps\Notepad++\notepad++.exe".into()));
            assert!(menu.filter_flat("Notepad++")[0].enabled, "{label}");
        }
        ctx.native_items[0].verb = Some("extension.settings".into());
        resolve(&ctx, || panic!());
        ctx.native_items[0].verb = None;
        ctx.native_items.push(NativeMenuItem {
            children: vec![NativeMenuItem {
                command_id: 88,
                title: "Other".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        resolve(&ctx, || panic!());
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

    #[test]
    fn drops_disabled_duplicate_when_enabled_native_editor_exists() {
        for disabled_first in [false, true] {
            let enabled_item = NativeMenuItem {
                command_id: 31001,
                title: "以 Notepad++ 编辑".into(),
                enabled: true,
                ..Default::default()
            };
            let disabled_item = NativeMenuItem {
                command_id: 31110,
                title: "以 Notepad++ 编辑".into(),
                enabled: false,
                ..Default::default()
            };
            let mut ctx = sample();
            ctx.native_items = if disabled_first {
                vec![
                    NativeMenuItem {
                        command_id: 1,
                        title: "打开".into(),
                        ..Default::default()
                    },
                    disabled_item,
                    NativeMenuItem {
                        is_separator: true,
                        ..Default::default()
                    },
                    enabled_item,
                ]
            } else {
                vec![
                    NativeMenuItem {
                        command_id: 1,
                        title: "打开".into(),
                        ..Default::default()
                    },
                    enabled_item,
                    NativeMenuItem {
                        is_separator: true,
                        ..Default::default()
                    },
                    disabled_item,
                ]
            };
            let menu = resolve(&ctx, || {
                panic!("must not launch fallback when enabled entry exists")
            });
            let editors = menu.filter_flat("Notepad++");
            assert_eq!(editors.len(), 1, "disabled_first={disabled_first}");
            assert!(editors[0].enabled);
            assert_eq!(
                editors[0].origin,
                ResolvedOrigin::Native {
                    command_id: 31001,
                    verb: None,
                }
            );
            assert!(
                !matches!(menu.entries.last(), Some(ResolvedEntry::Separator)),
                "trailing separator must be normalized"
            );
        }
    }

    #[test]
    fn drops_duplicate_enabled_editor_and_respects_hidden_menus() {
        let mut ctx = sample();
        ctx.native_items = vec![
            NativeMenuItem {
                command_id: 31001,
                title: "以 Notepad++ 编辑".into(),
                enabled: true,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 31110,
                title: "以 Notepad++ 编辑".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        let menu = resolve(&ctx, || panic!());
        let editors = menu.filter_flat("Notepad++");
        assert_eq!(editors.len(), 1);
        assert_eq!(
            editors[0].origin,
            ResolvedOrigin::Native {
                command_id: 31001,
                verb: None,
            }
        );

        let mut config = AremConfig::default();
        config.behavior.show_native_items = true;
        config
            .behavior
            .hidden_menus
            .files
            .insert("app:Notepad++".into());
        let mut hidden_menu = MenuEngine::resolve(&config, &ctx, None);
        resolve_with(&ctx, &mut hidden_menu, || panic!());
        assert!(hidden_menu.filter_flat("Notepad++").is_empty());
    }

    #[test]
    fn deduplicates_in_synthetic_groups_minimal_scene_and_renamed_rules() {
        let mut ctx = sample();
        ctx.native_items = vec![
            NativeMenuItem {
                command_id: 31001,
                title: "以 Notepad++ 编辑".into(),
                enabled: true,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 31110,
                title: "以 Notepad++ 编辑".into(),
                enabled: false,
                ..Default::default()
            },
        ];

        // 1. Grouped into synthetic native-group submenu + renamed.
        let mut grouped_config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "rename-npp"
            find = ["*Notepad++*"]
            operation = { type = "rename", new_title = "N++" }

            [[native_rules]]
            id = "editors"
            find = ["*Notepad++*"]
            operation = { type = "move_to_submenu", submenu_title = "Editors" }
        "#,
        )
        .unwrap();
        grouped_config.behavior.show_native_items = true;
        let mut grouped = MenuEngine::resolve(&grouped_config, &ctx, None);
        resolve_with(&ctx, &mut grouped, || panic!());
        let group = grouped
            .entries
            .iter()
            .find_map(|entry| match entry {
                ResolvedEntry::SubMenu(g) if g.title == "Editors" => Some(g),
                _ => None,
            })
            .unwrap();
        assert!(group.enabled);
        assert_eq!(group.children.len(), 1);
        assert!(matches!(
            &group.children[0],
            ResolvedEntry::Action(a)
                if a.enabled
                    && a.title == "N++"
                    && matches!(a.origin, ResolvedOrigin::Native { command_id: 31001, .. })
        ));

        // 2. Minimal scene moves the enabled entry into `arem.scene.more` while
        //    leaving the disabled placeholder at root; the root duplicate must be dropped.
        let mut minimal_config = AremConfig::default();
        minimal_config.behavior.show_native_items = true;
        minimal_config.behavior.menu_scene = arem_core::MenuScene::Minimal;
        let mut minimal = MenuEngine::resolve(&minimal_config, &ctx, None);
        resolve_with(&ctx, &mut minimal, || panic!());
        let editors = minimal.filter_flat("Notepad++");
        assert_eq!(editors.len(), 1);
        assert!(editors[0].enabled);
        assert_eq!(
            editors[0].origin,
            ResolvedOrigin::Native {
                command_id: 31001,
                verb: None,
            }
        );
        assert!(minimal.entries.iter().all(|entry| !matches!(
            entry,
            ResolvedEntry::Action(a) if a.title.contains("Notepad++")
        )));
    }

    #[test]
    fn deduplicates_regardless_of_target_and_preserves_explicit_verbs_and_other_zero_ids() {
        let mut ctx = sample();
        ctx.targets = vec![
            TargetKind::File,
            TargetKind::Directory,
            TargetKind::Multiple,
        ];
        ctx.paths = vec![r"\\server\share\doc.txt".into()];
        ctx.native_items = vec![
            NativeMenuItem {
                command_id: 31001,
                title: "以 Notepad++ 编辑".into(),
                enabled: true,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 0,
                title: "以 Notepad++ 编辑".into(),
                enabled: false,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 0,
                title: "Other disabled item".into(),
                enabled: false,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 31112,
                title: "以 Notepad++ 编辑".into(),
                verb: Some("custom.verb".into()),
                enabled: false,
                ..Default::default()
            },
        ];
        let menu = resolve(&ctx, || panic!());
        let editors = menu.filter_flat("Notepad++");
        assert_eq!(editors.len(), 2);
        assert_eq!(
            editors[0].origin,
            ResolvedOrigin::Native {
                command_id: 31001,
                verb: None,
            }
        );
        assert_eq!(
            editors[1].origin,
            ResolvedOrigin::Native {
                command_id: 31112,
                verb: Some("custom.verb".into()),
            }
        );
        assert_eq!(menu.filter_flat("Other disabled item").len(), 1);
    }

    #[test]
    fn drops_disabled_placeholder_for_any_third_party_app_and_normalizes_separators() {
        let ctx = MenuContext {
            targets: vec![TargetKind::File],
            paths: vec![r"C:\Users\Alex\Projects\Arem Studio\report.pdf".into()],
            native_items: vec![
                NativeMenuItem {
                    command_id: 5001,
                    title: "Open with Foo".into(),
                    enabled: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    is_separator: true,
                    ..Default::default()
                },
                // Same normalized title with a mnemonic and shortcut suffix.
                NativeMenuItem {
                    command_id: 5002,
                    raw_title: "&Open with Foo\tCtrl+Shift+F".into(),
                    enabled: false,
                    ..Default::default()
                },
                NativeMenuItem {
                    is_separator: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 9,
                    title: "Properties".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let menu = resolve(&ctx, || panic!());
        let editors = menu.filter_flat("Open with Foo");
        assert_eq!(editors.len(), 1);
        assert!(editors[0].enabled);
        assert_eq!(
            editors[0].origin,
            ResolvedOrigin::Native {
                command_id: 5001,
                verb: None,
            }
        );
        assert_eq!(menu.filter_flat("Properties").len(), 1);
        let separators = menu
            .entries
            .iter()
            .filter(|entry| matches!(entry, ResolvedEntry::Separator))
            .count();
        assert_eq!(separators, 1, "duplicate separators must be normalized");
        assert!(!matches!(
            menu.entries.first(),
            Some(ResolvedEntry::Separator)
        ));
        assert!(!matches!(
            menu.entries.last(),
            Some(ResolvedEntry::Separator)
        ));
    }

    #[test]
    fn drops_third_party_placeholders_inside_groups_scene_more_and_renames() {
        let ctx = MenuContext {
            targets: vec![TargetKind::File],
            paths: vec![r"C:\docs\archive.zip".into()],
            native_items: vec![
                NativeMenuItem {
                    command_id: 6001,
                    title: "Compress to ZIP file".into(),
                    enabled: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 6002,
                    title: "Compress to ZIP file".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // 1. A synthetic native-group plus a rename keeps only the enabled row.
        let mut grouped_config = AremConfig::from_toml_str(
            r#"
            [[native_rules]]
            id = "rename-zip"
            find = ["*Compress*"]
            operation = { type = "rename", new_title = "ZIP" }

            [[native_rules]]
            id = "archive"
            find = ["*Compress*"]
            operation = { type = "move_to_submenu", submenu_title = "Archive" }
        "#,
        )
        .unwrap();
        grouped_config.behavior.show_native_items = true;
        let mut grouped = MenuEngine::resolve(&grouped_config, &ctx, None);
        resolve_with(&ctx, &mut grouped, || panic!());
        let group = grouped
            .entries
            .iter()
            .find_map(|entry| match entry {
                ResolvedEntry::SubMenu(g) if g.title == "Archive" => Some(g),
                _ => None,
            })
            .expect("synthetic group");
        assert!(group.enabled);
        assert_eq!(group.children.len(), 1);
        assert!(matches!(
            &group.children[0],
            ResolvedEntry::Action(a)
                if a.enabled
                    && a.title == "ZIP"
                    && matches!(a.origin, ResolvedOrigin::Native { command_id: 6001, .. })
        ));

        // 2. Minimal scene may move the enabled row into `arem.scene.more`
        //    while the disabled placeholder stays at root.
        let mut minimal_config = AremConfig::default();
        minimal_config.behavior.show_native_items = true;
        minimal_config.behavior.menu_scene = arem_core::MenuScene::Minimal;
        let mut minimal = MenuEngine::resolve(&minimal_config, &ctx, None);
        resolve_with(&ctx, &mut minimal, || panic!());
        let entries = minimal.filter_flat("Compress to ZIP file");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].enabled);
        assert_eq!(
            entries[0].origin,
            ResolvedOrigin::Native {
                command_id: 6001,
                verb: None,
            }
        );
    }

    #[test]
    fn never_removes_explicit_verbs_checks_submenus_or_unpaired_disabled_rows() {
        let ctx = MenuContext {
            targets: vec![TargetKind::File],
            paths: vec![r"C:\docs\report.pdf".into()],
            native_items: vec![
                NativeMenuItem {
                    command_id: 7001,
                    title: "Open with Foo".into(),
                    enabled: true,
                    ..Default::default()
                },
                // The only safe duplicate: exact same normalized title.
                NativeMenuItem {
                    command_id: 7002,
                    title: "Open with Foo".into(),
                    enabled: false,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7003,
                    title: "Open with Foo".into(),
                    enabled: false,
                    verb: Some("foo.settings".into()),
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7004,
                    title: "Open with Foo".into(),
                    enabled: false,
                    checked: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    title: "Open with Foo".into(),
                    enabled: false,
                    children: vec![NativeMenuItem {
                        command_id: 70055,
                        title: "Nested Foo".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7006,
                    title: "Unpaired disabled row".into(),
                    enabled: false,
                    ..Default::default()
                },
                // Ambiguous groups: two enabled rows or a shared command id.
                NativeMenuItem {
                    command_id: 7010,
                    title: "Ambiguous".into(),
                    enabled: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7011,
                    title: "Ambiguous".into(),
                    enabled: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7012,
                    title: "Ambiguous".into(),
                    enabled: false,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7020,
                    title: "Shared id".into(),
                    enabled: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 7020,
                    title: "Shared id".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let menu = resolve(&ctx, || panic!());
        let mut ids: Vec<u32> = menu
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ResolvedEntry::Action(action) if action.title == "Open with Foo" => {
                    match action.origin {
                        ResolvedOrigin::Native { command_id, .. } => Some(command_id),
                        ResolvedOrigin::Custom { .. } => None,
                    }
                }
                _ => None,
            })
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, [7001, 7003, 7004]);
        assert!(
            menu.entries.iter().any(
                |entry| matches!(entry, ResolvedEntry::SubMenu(g) if g.title == "Open with Foo")
            )
        );
        assert_eq!(menu.filter_flat("Nested Foo").len(), 1);
        assert_eq!(menu.filter_flat("Unpaired disabled row").len(), 1);
        assert_eq!(menu.filter_flat("Ambiguous").len(), 3);
        assert_eq!(menu.filter_flat("Shared id").len(), 2);
    }

    #[test]
    fn placeholder_cleanup_keeps_quick_actions_and_compacted_rows_untouched() {
        let ctx = MenuContext {
            targets: vec![TargetKind::File],
            paths: vec![r"C:\docs\report.pdf".into()],
            native_items: vec![
                NativeMenuItem {
                    command_id: 8001,
                    title: "Open with Foo".into(),
                    enabled: true,
                    ..Default::default()
                },
                NativeMenuItem {
                    command_id: 8002,
                    title: "Open with Foo".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut config = AremConfig::default();
        config.behavior.show_native_items = true;
        let mut menu = MenuEngine::resolve(&config, &ctx, None);
        let quick_actions = menu.quick_actions.clone();
        let compacted_actions = menu.compacted_actions.clone();
        assert!(drop_redundant_placeholders(
            &ctx,
            &ctx.native_items,
            &mut menu
        ));
        assert_eq!(menu.quick_actions, quick_actions);
        assert_eq!(menu.compacted_actions, compacted_actions);
        assert_eq!(menu.filter_flat("Open with Foo").len(), 1);
    }

    #[test]
    fn deferred_root_cleans_third_party_duplicates_and_skips_unexpanded_lookup() {
        let mut ctx = MenuContext {
            targets: vec![TargetKind::File],
            paths: vec![r"C:\docs\archive.zip".into()],
            native_items: vec![NativeMenuItem {
                enabled: true,
                deferred: true,
                command_id: 0,
                title: "System".into(),
                children: vec![
                    NativeMenuItem {
                        command_id: 6001,
                        title: "Compress to ZIP file".into(),
                        enabled: true,
                        ..Default::default()
                    },
                    NativeMenuItem {
                        command_id: 6002,
                        title: "Compress to ZIP file".into(),
                        enabled: false,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            capture: Some(Box::new(arem_core::MenuCaptureStats {
                deferred_root: true,
                ..Default::default()
            })),
            ..Default::default()
        };
        let menu = resolve(&ctx, || panic!("cleanup must not locate an editor"));
        let group = menu
            .entries
            .iter()
            .find_map(|entry| match entry {
                ResolvedEntry::SubMenu(group) if group.deferred_index == Some(0) => Some(group),
                _ => None,
            })
            .unwrap();
        assert_eq!(group.children.len(), 1);
        assert!(matches!(
            &group.children[0],
            ResolvedEntry::Action(action)
                if action.enabled
                    && matches!(
                        action.origin,
                        ResolvedOrigin::Native { command_id: 6001, .. }
                    )
        ));

        ctx.native_items[0].children.clear();
        let unexpanded = resolve(&ctx, || {
            panic!("unexpanded root must not touch the registry")
        });
        assert!(matches!(
            unexpanded.entries.as_slice(),
            [ResolvedEntry::SubMenu(group)]
                if group.deferred_index == Some(0) && group.children.is_empty()
        ));
    }

    #[test]
    fn deferred_root_expands_notepad_editor_single_item_fallback() {
        let mut ctx = sample();
        ctx.native_items = vec![NativeMenuItem {
            enabled: true,
            deferred: true,
            command_id: 0,
            title: "System".into(),
            children: ctx.native_items.clone(),
            ..Default::default()
        }];
        ctx.capture = Some(Box::new(arem_core::MenuCaptureStats {
            deferred_root: true,
            ..Default::default()
        }));
        let menu = resolve(&ctx, || Some(r"D:\Apps\Notepad++\notepad++.exe".into()));
        let group = menu
            .entries
            .iter()
            .find_map(|entry| match entry {
                ResolvedEntry::SubMenu(group) if group.deferred_index == Some(0) => Some(group),
                _ => None,
            })
            .unwrap();
        let [ResolvedEntry::Action(action)] = &group.children[..] else {
            panic!("expected one expanded editor row");
        };
        assert!(action.enabled);
        let ResolvedOrigin::Custom { rule_id, action } = &action.origin else {
            panic!("expected direct launch fallback");
        };
        assert_eq!(rule_id, "arem.edit-with-notepad-plus-plus");
        assert!(matches!(
            action,
            ItemAction::Launch { program, .. }
                if program == r"D:\Apps\Notepad++\notepad++.exe"
        ));
        assert!(!ctx.native_items[0].children[0].enabled);

        let missing = resolve(&ctx, || None);
        let group = missing
            .entries
            .iter()
            .find_map(|entry| match entry {
                ResolvedEntry::SubMenu(group) if group.deferred_index == Some(0) => Some(group),
                _ => None,
            })
            .unwrap();
        assert!(matches!(
            &group.children[..],
            [ResolvedEntry::Action(action)]
                if !action.enabled
                    && matches!(action.origin, ResolvedOrigin::Native { command_id: 88, .. })
        ));
    }
}
