use super::*;
use crate::settings::MenuModule;
use std::sync::Arc;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "Arem 历史 {} {}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn continuous_edits_merge_until_control_or_save_changes() {
    let mut draft = Settings::default();
    let mut history = History {
        control: Some(1),
        ..History::default()
    };
    history.edit(&mut draft, |s| s.appearance.opacity = Some(0.7));
    history.edit(&mut draft, |s| s.appearance.opacity = Some(0.8));
    history.control = Some(2);
    history.edit(&mut draft, |s| s.appearance.shadow = false);
    history.checkpoint();
    history.edit(&mut draft, |s| s.appearance.shadow = true);
    let live_index = Arc::new(crate::folders::Index::default());
    draft.folders = live_index.clone();
    assert!(history.step(&mut draft, true));
    assert!(!draft.appearance.shadow);
    assert!(history.step(&mut draft, true));
    assert_eq!(draft.appearance.opacity, Some(0.8));
    assert!(history.step(&mut draft, true));
    assert!(draft.appearance.opacity.is_none());
    assert!(!history.can_step(true));
    assert!(history.step(&mut draft, false));
    assert_eq!(draft.appearance.opacity, Some(0.8));
    assert!(Arc::ptr_eq(&draft.folders, &live_index));
    history.edit(&mut draft, |_| {});
    assert!(history.can_step(false));
    history.edit(&mut draft, |s| s.core.enabled = false);
    assert!(!history.can_step(false));
}

#[test]
fn history_is_bounded_and_recovery_requires_exact_reviewed_draft() {
    let mut draft = Settings::default();
    let mut history = History::default();
    for _ in 0..MAX_EDITS + 5 {
        history.edit(&mut draft, |s| s.core.enabled = !s.core.enabled);
    }
    assert_eq!(history.undo.len(), MAX_EDITS);
    history.mark_recovery(&draft);
    assert!(history.is_recovery(&draft));
    assert!(history.step(&mut draft, true));
    assert!(!history.is_recovery(&draft));
    assert!(history.step(&mut draft, false));
    assert!(history.is_recovery(&draft));
    history.checkpoint();
    assert!(!history.is_recovery(&draft));
}

#[test]
fn backup_preserves_previous_bytes_and_handles_corruption() {
    let f = Fixture::new();
    let path = f.0.join("config.toml");
    let old = "# user comment\nenabled=false\n";
    fs::write(&path, old).unwrap();
    let draft = Settings::default();
    assert!(draft.save_at(&path).unwrap().is_none());
    assert!(draft.save_at(&path).unwrap().is_none());
    assert_eq!(fs::read_to_string(f.0.join(PREVIOUS)).unwrap(), old);
    assert!(!Settings::recover_at(&path).unwrap().core.enabled);
    fs::write(&path, "[invalid").unwrap();
    let rescue = Settings::recover_at(&path).unwrap();
    assert_eq!(draft, rescue);
    assert!(rescue.save_at(&path).unwrap().is_none());
    assert_eq!(
        fs::read_to_string(f.0.join("config.invalid.toml")).unwrap(),
        "[invalid"
    );
    assert_eq!(fs::read_to_string(f.0.join(PREVIOUS)).unwrap(), old);
}

#[test]
fn backup_failure_does_not_overwrite_the_original() {
    let f = Fixture::new();
    let path = f.0.join("config.toml");
    fs::write(&path, "enabled=false").unwrap();
    fs::create_dir(f.0.join(PREVIOUS)).unwrap();
    assert!(Settings::default().save_at(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "enabled=false");
}

#[cfg(windows)]
#[test]
fn replacing_read_only_previous_backup_succeeds() {
    let f = Fixture::new();
    let path = f.0.join("config.toml");
    fs::write(&path, "enabled=false").unwrap();
    let previous = f.0.join(PREVIOUS);
    fs::write(&previous, "# old backup").unwrap();
    let mut permissions = fs::metadata(&previous).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&previous, permissions).unwrap();

    let draft = Settings::default();
    let result = draft.save_at(&path);

    let mut permissions = fs::metadata(&previous).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    let _ = fs::set_permissions(&previous, permissions);

    assert!(result.unwrap().is_none());
    assert_eq!(fs::read_to_string(&previous).unwrap(), "enabled=false");
    assert_eq!(Settings::read_file(&path, false).unwrap(), draft);
}

#[cfg(windows)]
#[test]
fn replacing_previous_backup_held_without_delete_share_succeeds_after_retry() {
    use std::{
        os::windows::{
            ffi::OsStrExt,
            io::{FromRawHandle, OwnedHandle},
        },
        thread,
    };
    use windows::{
        Win32::Foundation::GENERIC_READ,
        Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        core::PCWSTR,
    };

    let f = Fixture::new();
    let path = f.0.join("config.toml");
    fs::write(&path, "enabled=false").unwrap();
    let previous = f.0.join(PREVIOUS);
    fs::write(&previous, "# old backup").unwrap();
    let wide: Vec<u16> = previous
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .unwrap();
    let held = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        drop(held);
    });

    let draft = Settings::default();
    let result = draft.save_at(&path);
    release.join().unwrap();

    assert!(result.unwrap().is_none());
    assert_eq!(fs::read_to_string(&previous).unwrap(), "enabled=false");
    assert_eq!(Settings::read_file(&path, false).unwrap(), draft);
}

#[test]
fn export_only_referenced_modules_relocates_and_rescue_survives_lost_modules() {
    let f = Fixture::new();
    MenuModule::create_example(&f.0).unwrap();
    fs::write(f.0.join("imports/off.toml"), "# disabled").unwrap();
    fs::write(f.0.join("imports/unrelated.toml"), "# private").unwrap();
    let mut draft = Settings::from_toml_in(
        "imports=[{file='batch-copy.toml'}, {file='off.toml', enabled=false}]",
        &f.0,
    )
    .unwrap();
    draft.appearance.opacity = Some(0.88);
    let path = f.0.join("config.toml");
    assert!(draft.save_at(&path).unwrap().is_none());
    assert_eq!(Settings::recover_at(&path).unwrap(), draft);
    let dest = f.0.join("relocated directory");
    fs::rename(draft.export_at(&f.0).unwrap(), &dest).unwrap();
    fs::remove_file(f.0.join("imports/batch-copy.toml")).unwrap();
    assert!(draft.export_at(&f.0).is_err());
    assert!(dest.join("imports/off.toml").exists());
    assert!(!dest.join("imports/unrelated.toml").exists());
    assert_eq!(
        Settings::read_file(&dest.join("config.toml"), false).unwrap(),
        draft
    );
    assert_eq!(Settings::recover_at(&path).unwrap(), *draft.expanded());
    let changes = draft.changes(&Settings::default(), UiLocale::ZhCn);
    assert!(changes.contains("外观与主题"));
    assert!(changes.contains("菜单模块 0 → 2"));
}
