use super::*;
use crate::native_bridge::resolve_shell;
use arem_core::{MenuContext, NativeMenuItem, ResolvedEntry};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const CONFIG: &str = "imports = [{file='batch-copy.toml'}]";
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
