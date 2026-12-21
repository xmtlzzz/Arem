use super::*;
use crate::native_bridge::resolve_shell;
use arem_core::{MenuContext, NativeMenuItem, ResolvedEntry};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const CONFIG: &str = "imports = [{file='batch-copy.toml'}]";

fn same_config(left: &Settings, right: &Settings) -> bool {
    left.core == right.core
        && left.appearance == right.appearance
        && left.imports == right.imports
        && left.subtitles == right.subtitles
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "Arem 模块 {} {} {}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("imports")).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, data: &str) {
        fs::write(self.0.join("imports").join(name), data).unwrap();
    }
    fn parse(&self, text: &str) -> Result<Settings, crate::message::RuntimeMessage> {
        Settings::from_toml_in(text, &self.0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let imports = self.0.join("imports");
        for entry in fs::read_dir(&imports).unwrap().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        for file in [
            "config.toml",
            "config.last-good.toml",
            "config.invalid.toml",
            "config.previous.toml",
        ] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(imports);
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn unsafe_creation_names_fail_in_main_and_imported_submenus() {
    let f = Fixture::new();
    let invalid = r#"
        [[items]]
        id = "templates"
        kind = "submenu"
        [[items.children]]
        id = "new-file"
        action = {type="create_file", name="../escape.txt"}
    "#;
    let valid = invalid.replace("../escape.txt", "{date}.txt");
    assert!(f.parse(&valid).is_ok());
    assert!(f.parse(invalid).is_err());
    f.write("batch-copy.toml", &valid);
    assert!(f.parse(CONFIG).is_ok());
    f.write("batch-copy.toml", invalid);
    assert!(f.parse(CONFIG).is_err());
}

#[test]
fn invalid_title_patterns_cannot_replace_a_working_configuration() {
    let f = Fixture::new();
    let valid = r#"
        [[native_rules]]
        id = "archives"
        find = ["*.zip", "!private*"]
        operation = { type = "hide" }
    "#;
    let invalid = valid.replace("\"*.zip\", ", "");
    assert!(f.parse(&invalid).is_err());
    f.write("batch-copy.toml", &invalid);
    assert!(f.parse(CONFIG).is_err());
    f.write("batch-copy.toml", valid);
    assert!(f.parse(CONFIG).is_ok());
    let mut settings = f.parse(valid).unwrap();
    let file = f.0.join("config.toml");
    settings.save_at(&file).unwrap();
    let saved = fs::read(&file).unwrap();
    settings.core.native_rules[0].find.remove(0);
    assert!(settings.save_at(&file).is_err());
    assert_eq!(fs::read(&file).unwrap(), saved);
}

#[test]
fn example_runs_through_preview_and_saves_only_references() {
    let f = Fixture::new();
    MenuModule::create_example(&f.0).unwrap();
    assert!(MenuModule::create_example(&f.0).is_err());
    let settings = f.parse(CONFIG).unwrap();
    assert!(settings.core.items.is_empty());
    let preview = |ctx: &MenuContext| resolve_shell(&settings, ctx).menu.filter_flat("批量复制");
    assert!(preview(&MenuContext::sample_file()).is_empty());
    let ctx = MenuContext::sample_multi_select();
    let matches = preview(&ctx);
    assert_eq!(matches.len(), 4);
    assert_eq!(matches[0].breadcrumb, ["批量复制（2 项）"]);
    let arem_core::ResolvedOrigin::Custom {
        action: arem_core::ItemAction::CopyText { template },
        ..
    } = &matches[0].origin
    else {
        panic!()
    };
    assert_eq!(
        arem_core::expand_template(template, &ctx, None),
        "main.rs\nCargo.toml"
    );
    let path = f.0.join("config.toml");
    settings.save_at(&path).unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(!text.contains("batch-copy-names"));
    assert_eq!(settings, f.parse(&text).unwrap());
    assert_eq!(
        fs::read_to_string(f.0.join("imports/batch-copy.toml")).unwrap(),
        EXAMPLE
    );
}

#[test]
fn rejects_external_changes_before_replacing_configuration_and_keeps_live_snapshot() {
    let f = Fixture::new();
    f.write("batch-copy.toml", EXAMPLE);
    let settings = f.parse(CONFIG).unwrap();
    let main = f.0.join("config.toml");
    fs::write(&main, CONFIG).unwrap();
    f.write("batch-copy.toml", &EXAMPLE.replace("批量复制", "更新"));
    assert!(settings.save_at(&main).is_err());
    assert_eq!(fs::read_to_string(&main).unwrap(), CONFIG);
    assert!(
        f.parse(CONFIG).unwrap().expanded().core.items[0]
            .title
            .starts_with("更新")
    );
    f.write("batch-copy.toml", "[broken");
    assert!(f.parse(CONFIG).is_err());
    assert!(
        settings.expanded().core.items[0]
            .title
            .starts_with("批量复制")
    );
    let mut disabled = settings.clone();
    disabled.imports[0].enabled = false;
    disabled.load_modules(&f.0).unwrap();
    assert!(disabled.expanded().core.items.is_empty());
    disabled.save_at(&main).unwrap();
}

#[test]
fn native_rules_follow_module_order_and_taskbar_items_keep_their_scope() {
    let f = Fixture::new();
    f.write(
        "a.toml",
        r#"
        [[native_rules]]
        id = "first"
        title = "Alpha"
        operation = {type="rename",new_title="First"}
    "#,
    );
    f.write(
        "b.toml",
        r#"
        [[native_rules]]
        id = "second"
        title = "Alpha"
        operation = {type="rename",new_title="Second"}

        [[items]]
        id = "bar"
        title = "Only on taskbar"
        condition = {targets=["taskbar"]}
        action = {type="copy_text",template="OK"}
    "#,
    );
    let settings = f
        .parse("imports=[{file='a.toml'}, {file='b.toml'}]")
        .unwrap();
    let ctx = MenuContext {
        native_items: vec![NativeMenuItem {
            command_id: 1,
            title: "Alpha".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(settings.rule_source("second"), Some("b.toml"));
    let menu = resolve_shell(&settings, &ctx).menu;
    assert!(matches!(&menu.entries[..],[ResolvedEntry::Action(action)] if action.title=="Second"));
    let taskbar = resolve_shell(&settings, &crate::taskbar::context()).menu;
    assert_eq!(taskbar.filter_flat("Only on taskbar").len(), 1);
}

#[test]
fn rejects_missing_recursive_oversize_and_conflicting_imports() {
    let f = Fixture::new();
    assert!(f.parse(CONFIG).is_err());
    assert!(
        f.parse("imports=[{file='missing.toml',enabled=false}]")
            .is_ok()
    );
    for data in [
        "imports=[{file='batch-copy.toml'}]",
        "[theme]\nopacity=0",
        "[[items]]\nid='empty'",
    ] {
        f.write("batch-copy.toml", data);
        assert!(f.parse(CONFIG).is_err());
    }
    f.write(
        "batch-copy.toml",
        &format!("{EXAMPLE}\n#{}", "a".repeat(MAX_FILE as usize)),
    );
    assert!(f.parse(CONFIG).is_err());
    f.write(
        "batch-copy.toml",
        &EXAMPLE.replace("!sel.is_dir", "invalid.key"),
    );
    assert!(f.parse(CONFIG).is_err());
    f.write("batch-copy.toml", EXAMPLE);
    assert!(
        f.parse(&format!("{CONFIG}\n[[items]]\nid='batch-copy-names'"))
            .is_err()
    );
    assert!(
        f.parse("imports=[{file='batch-copy.toml'}, {file='BATCH-copy.toml',enabled=false}]")
            .is_err()
    );
    let mut many = Settings {
        imports: vec![MenuModule::new("batch-copy.toml".into()); MAX_MODULES + 1],
        ..Default::default()
    };
    assert!(many.load_modules(&f.0).is_err());
}

#[test]
fn filenames_must_be_plain_toml_basenames() {
    for bad in [
        "../x.toml",
        r"C:\x.toml",
        r"\\host\x.toml",
        r"..\x.toml",
        "x:secret.toml",
        "COM1.toml",
        "nul.2.toml",
        "prn .toml",
        "x.nss",
        ".toml",
        "a.toml ",
    ] {
        assert!(!valid_filename(bad), "{bad}");
    }
    assert!(valid_filename("我的工具 1.toml"));
}

const LOCAL_IMPORT_CONFIG: &str = r#"
[[items]]
id = "open-terminal"
title = "Open Terminal"
icon = "auto"
action = { type = "launch", program = "wt.exe" }

[[native_rules]]
id = "hide-send-to"
title = "Send to"
find = ["Send to*"]
operation = { type = "hide" }
"#;

const INCOMING_IMPORT_FRAGMENT: &str = r#"
[[items]]
id = "open-terminal"
title = "Imported Terminal"
action = { type = "launch", program = "cmd.exe" }

[[items]]
id = "my-custom-tool"
title = "My Custom Tool"
action = { type = "copy_text", template = "@sel.path" }

[[native_rules]]
id = "hide-send-to"
title = "Send To (imported)"
find = ["Send to*"]
operation = { type = "rename", new_title = "Hidden" }

[[native_rules]]
id = "rename-copy"
title = "Copy"
find = ["Copy*"]
operation = { type = "rename", new_title = "Duplicate" }
"#;

#[test]
fn import_preview_warns_and_application_never_overwrites_local_rules() {
    let before = Settings::from_toml(LOCAL_IMPORT_CONFIG).unwrap();
    let preview = before
        .preview_import_toml(INCOMING_IMPORT_FRAGMENT)
        .unwrap();
    assert_eq!(preview.conflicts.len(), 2);

    let item_conflict = preview
        .conflicts
        .iter()
        .find(|conflict| conflict.kind == ImportItemKind::CustomItem)
        .unwrap();
    assert_eq!(item_conflict.id, "open-terminal");
    assert_eq!(item_conflict.local_label, "Open Terminal");
    assert_eq!(item_conflict.incoming_label, "Imported Terminal");

    let native_conflict = preview
        .conflicts
        .iter()
        .find(|conflict| conflict.kind == ImportItemKind::NativeRule)
        .unwrap();
    assert_eq!(native_conflict.id, "hide-send-to");
    assert_eq!(native_conflict.local_label, "Send to");
    assert_eq!(native_conflict.incoming_label, "Send To (imported)");

    assert!(preview.has_conflict(ImportItemKind::CustomItem, "open-terminal"));
    assert!(preview.has_conflict(ImportItemKind::NativeRule, "hide-send-to"));
    let selectable_items = preview.selectable_item_ids();
    assert_eq!(selectable_items.len(), 1);
    assert!(selectable_items.contains("my-custom-tool"));
    let selectable_native = preview.selectable_native_ids();
    assert_eq!(selectable_native.len(), 1);
    assert!(selectable_native.contains("rename-copy"));
    assert!(preview.selectable_modules().is_empty());

    let selected_items = ["open-terminal", "my-custom-tool"]
        .into_iter()
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let selected_native = ["hide-send-to", "rename-copy"]
        .into_iter()
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let result =
        before.apply_import_selection(&preview, &selected_items, &selected_native, &HashSet::new());

    assert_eq!(result.added_items, 1);
    assert_eq!(result.added_native_rules, 1);
    assert_eq!(result.added_modules, 0);
    assert_eq!(result.skipped_conflicts.len(), 2);
    assert!(
        result
            .skipped_conflicts
            .iter()
            .any(|conflict| conflict.kind == ImportItemKind::CustomItem
                && conflict.id == "open-terminal")
    );
    assert!(result.skipped_conflicts.iter().any(|conflict| conflict.kind
        == ImportItemKind::NativeRule
        && conflict.id == "hide-send-to"));

    let next = &result.next;
    assert_eq!(next.core.items.len(), 2);
    let local_item = next
        .core
        .items
        .iter()
        .find(|item| item.id == "open-terminal")
        .unwrap();
    assert_eq!(local_item.title, "Open Terminal");
    assert!(
        matches!(&local_item.action, Some(arem_core::ItemAction::Launch { program, .. })
            if program == "wt.exe")
    );
    assert!(
        next.core
            .items
            .iter()
            .any(|item| item.id == "my-custom-tool")
    );
    assert_eq!(next.core.native_rules.len(), 2);
    let local_native = next
        .core
        .native_rules
        .iter()
        .find(|rule| rule.id == "hide-send-to")
        .unwrap();
    assert_eq!(local_native.title.as_deref(), Some("Send to"));
    assert!(matches!(
        &local_native.operation,
        arem_core::NativeOperation::Hide
    ));
    assert!(
        next.core
            .native_rules
            .iter()
            .any(|rule| rule.id == "rename-copy")
    );

    // Applying is non-destructive.
    assert_eq!(before.core.items.len(), 1);
    assert_eq!(before.core.native_rules.len(), 1);

    let mut history = crate::settings::History::default();
    let mut draft = before.clone();
    history.edit(&mut draft, |settings| *settings = result.next.clone());
    assert_eq!(draft, result.next);
    assert!(history.can_step(true));
    assert!(history.step(&mut draft, true));
    assert_eq!(draft, before);
    assert!(same_config(&before, &draft));
}

#[test]
fn nested_child_id_conflicts_block_the_whole_incoming_submenu() {
    let before = Settings::from_toml(LOCAL_IMPORT_CONFIG).unwrap();
    let preview = before
        .preview_import_toml(
            r#"
[[items]]
id = "tools"
title = "Tools"
kind = "submenu"

[[items.children]]
id = "open-terminal"
title = "Nested Terminal"
action = { type = "copy_text", template = "x" }
"#,
        )
        .unwrap();
    assert!(preview.has_conflict(ImportItemKind::CustomItem, "open-terminal"));
    assert!(!preview.has_conflict(ImportItemKind::CustomItem, "tools"));
    assert!(preview.selectable_item_ids().is_empty());

    let selected = ["tools".to_owned()].into_iter().collect::<HashSet<_>>();
    let result =
        before.apply_import_selection(&preview, &selected, &HashSet::new(), &HashSet::new());
    assert_eq!(result.added_items, 0);
    assert_eq!(result.skipped_conflicts.len(), 1);
    assert_eq!(result.skipped_conflicts[0].id, "open-terminal");
    assert_eq!(result.skipped_conflicts[0].local_label, "Open Terminal");
    assert_eq!(
        result.skipped_conflicts[0].incoming_label,
        "Nested Terminal"
    );
    assert!(!result.next.core.items.iter().any(|item| item.id == "tools"));
    assert_eq!(result.next.core.items.len(), 1);
}

#[test]
fn applying_a_subset_imports_only_the_selected_rules() {
    let before = Settings::from_toml("[behavior]").unwrap();
    let preview = before
        .preview_import_toml(
            r#"
[[items]]
id = "alpha"
title = "Alpha"
action = { type = "copy_text", template = "a" }

[[items]]
id = "beta"
title = "Beta"
action = { type = "copy_text", template = "b" }

[[native_rules]]
id = "one"
title = "One"
operation = { type = "hide" }

[[native_rules]]
id = "two"
title = "Two"
operation = { type = "hide" }
"#,
        )
        .unwrap();
    assert!(preview.conflicts.is_empty());

    let selected_items = ["alpha".to_owned()].into_iter().collect::<HashSet<_>>();
    let selected_native = ["two".to_owned()].into_iter().collect::<HashSet<_>>();
    let result =
        before.apply_import_selection(&preview, &selected_items, &selected_native, &HashSet::new());
    assert_eq!(result.added_items, 1);
    assert_eq!(result.added_native_rules, 1);
    assert!(result.skipped_conflicts.is_empty());
    assert_eq!(
        result
            .next
            .core
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["alpha"]
    );
    assert_eq!(
        result
            .next
            .core
            .native_rules
            .iter()
            .map(|rule| rule.id.as_str())
            .collect::<Vec<_>>(),
        ["two"]
    );
}

#[test]
fn duplicate_ids_inside_the_incoming_fragment_are_conflicts() {
    let before = Settings::from_toml("[behavior]").unwrap();
    let preview = before
        .preview_import_toml(
            r#"
[[items]]
id = "dup"
title = "First"
action = { type = "copy_text", template = "a" }

[[items]]
id = "dup"
title = "Second"
action = { type = "copy_text", template = "b" }
"#,
        )
        .unwrap();
    assert!(preview.has_conflict(ImportItemKind::CustomItem, "dup"));
    assert!(preview.selectable_item_ids().is_empty());
    let selected = ["dup".to_owned()].into_iter().collect::<HashSet<_>>();
    let result =
        before.apply_import_selection(&preview, &selected, &HashSet::new(), &HashSet::new());
    assert_eq!(result.added_items, 0);
    assert_eq!(result.skipped_conflicts.len(), 1);
    assert_eq!(result.skipped_conflicts[0].local_label, "First");
    assert_eq!(result.skipped_conflicts[0].incoming_label, "Second");
    assert!(result.next.core.items.is_empty());
}

#[test]
fn full_documents_are_previewable_but_empty_or_invalid_input_is_rejected() {
    let before = Settings::from_toml("[behavior]").unwrap();
    let preview = before
        .preview_import_toml(
            r#"
version = 1

[theme]
opacity = 0.9

[behavior]
locale = "en-US"

[[items]]
id = "from-full"
title = "From Full"
action = { type = "copy_text", template = "x" }
"#,
        )
        .unwrap();
    assert_eq!(preview.items.len(), 1);
    assert_eq!(preview.items[0].id, "from-full");
    assert!(before.preview_import_toml("").is_err());
    assert!(before.preview_import_toml("[broken").is_err());
}

#[test]
fn module_filenames_and_module_contents_are_conflict_checked() {
    let f = Fixture::new();
    f.write("batch-copy.toml", EXAMPLE);
    // On case-insensitive Windows NTFS, writing `BATCH-copy.toml` would overwrite
    // `batch-copy.toml`. Leave it absent on disk to also prove filename conflicts
    // are flagged before reading any file.
    f.write(
        "extra.toml",
        r#"
[[items]]
id = "batch-copy-names"
title = "Shadow"
action = { type = "copy_text", template = "x" }
"#,
    );
    f.write(
        "fresh.toml",
        r#"
[[native_rules]]
id = "fresh-rule"
title = "Fresh"
operation = { type = "hide" }
"#,
    );
    let before = f.parse(CONFIG).unwrap();
    let preview = before
        .preview_import_toml_in(
            r#"
[[imports]]
file = "BATCH-copy.toml"

[[imports]]
file = "extra.toml"

[[imports]]
file = "fresh.toml"
"#,
            &f.0,
        )
        .unwrap();

    let filename_conflict = preview
        .conflicts
        .iter()
        .find(|conflict| {
            conflict.kind == ImportItemKind::Module && conflict.id == "BATCH-copy.toml"
        })
        .unwrap();
    assert_eq!(filename_conflict.local_label, "batch-copy.toml");
    assert!(preview.has_conflict(ImportItemKind::Module, "extra.toml"));
    assert!(preview.has_conflict(ImportItemKind::CustomItem, "batch-copy-names"));
    let selectable = preview.selectable_modules();
    assert_eq!(selectable.len(), 1);
    assert!(selectable.contains("fresh.toml"));

    let selected_modules = ["BATCH-copy.toml", "extra.toml", "fresh.toml"]
        .into_iter()
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let result = before.apply_import_selection(
        &preview,
        &HashSet::new(),
        &HashSet::new(),
        &selected_modules,
    );
    assert_eq!(result.added_modules, 1);
    assert_eq!(result.skipped_conflicts.len(), 2);
    assert_eq!(result.next.imports.len(), 2);
    assert_eq!(result.next.imports[1].file, "fresh.toml");
    assert!(result.next.imports[1].data.is_some());
    assert_eq!(before.imports.len(), 1);
}

#[test]
fn converted_nss_fragment_passes_import_preview_and_can_be_applied() {
    let conversion = arem_core::nss::convert_nss_to_toml(
        r#"
        menu(title='Tools' type='file' pos='top') {
            item(title='Edit' cmd='notepad.exe' args='@sel.path' ext='.txt')
        }
        item(title='Copy' cmd='cmd.clip(@sel.paths)' type='file|dir' mode='multiple')
        modify(find='Open with' title='Open using')
        remove(find='Share')
        "#,
    )
    .unwrap();
    assert_eq!(conversion.warnings, []);
    let settings = Settings::default();
    let preview = settings
        .preview_import_toml_in(&conversion.toml, &std::env::temp_dir())
        .expect("converted .nss TOML must pass the import preview");
    assert_eq!(preview.items.len(), 2);
    assert_eq!(preview.native_rules.len(), 2);
    assert!(preview.conflicts.is_empty());
    let selected_items = preview.selectable_item_ids();
    let selected_native = preview.selectable_native_ids();
    let result = settings.apply_import_selection_in(
        &preview,
        &selected_items,
        &selected_native,
        &HashSet::new(),
        &std::env::temp_dir(),
    );
    assert_eq!(result.added_items, 2);
    assert_eq!(result.added_native_rules, 2);
    assert!(result.skipped_conflicts.is_empty());
    assert!(
        result
            .next
            .core
            .items
            .iter()
            .any(|item| item.id == "nss-menu-1")
    );
}
