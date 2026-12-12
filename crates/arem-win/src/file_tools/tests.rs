use super::*;
use windows::Win32::System::Com::CoCreateGuid;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("Arem 文件 {:?}", unsafe {
            CoCreateGuid().unwrap()
        }));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn create(&self, name: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, name).unwrap();
        path.to_str().unwrap().to_owned()
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn batch_preview_cancel_apply_and_prefix() {
    let dir = Scratch::new();
    let files = [
        dir.create("数据 A.tar.gz"),
        dir.create(".config"),
        dir.create("same.TXT"),
    ];
    let preview = plan(&files, Edit::Extension, ".txt").unwrap();
    assert_eq!(preview.len(), 2);
    assert!(!dir.0.join("数据 A.tar.txt").exists());
    drop(preview);
    assert_eq!(dir.read(".config"), ".config");
    apply(&plan(&files, Edit::Extension, "txt").unwrap()).unwrap();
    assert_eq!(dir.read("数据 A.tar.txt"), "数据 A.tar.gz");
    assert_eq!(dir.read(".config.txt"), ".config");
    assert_eq!(dir.read("same.TXT"), "same.TXT");
    apply(&plan(&files[2..], Edit::Prefix, "一-").unwrap()).unwrap();
    assert_eq!(dir.read("一-same.TXT"), "same.TXT");
}

#[test]
fn invalid_input_and_conflicts_do_not_change_files() {
    let dir = Scratch::new();
    let files = [dir.create("a.doc"), dir.create("A.bin")];
    for bad in [
        "",
        ".",
        "..",
        ".x.",
        "x..y",
        "../x",
        "x:y",
        "a\\b",
        "x\0",
        " txt",
        "*",
        "x\u{202e}txt",
    ] {
        assert!(plan(&files[..1], Edit::Extension, bad).is_err(), "{bad}");
    }
    assert!(plan(&files, Edit::Extension, "txt").is_err());
    assert!(plan(&[dir.0.to_str().unwrap().into()], Edit::Extension, "txt").is_err());
    assert!(plan(&files[..1], Edit::Prefix, "../").is_err());
    dir.create("a.txt");
    assert!(plan(&files[..1], Edit::Extension, "txt").is_err());
    assert_eq!(dir.read("a.doc"), "a.doc");
    assert_eq!(dir.read("a.txt"), "a.txt");
}

#[test]
fn late_conflict_preserves_newcomer_and_rolls_back_prior_changes() {
    let dir = Scratch::new();
    let files = [dir.create("a.doc"), dir.create("b.doc")];
    let batch = plan(&files, Edit::Extension, "txt").unwrap();
    assert!(fs::remove_file(&files[0]).is_err());
    dir.create("b.txt");
    assert!(apply(&batch).is_err());
    drop(batch);
    assert_eq!(dir.read("a.doc"), "a.doc");
    assert_eq!(dir.read("b.doc"), "b.doc");
    assert_eq!(dir.read("b.txt"), "b.txt");
    assert!(!dir.0.join("a.txt").exists());
}

#[test]
fn no_desktop_or_foreground_fallback() {
    let mut ctx = MenuContext::sample_background();
    assert!(invert_selection(&ctx).is_err());
    assert!(rename(&ctx, Edit::Extension).is_err());
    ctx.capture = Some(Box::default());
    assert!(invert_selection(&ctx).is_err());
    ctx.source_process = "other.exe".into();
    ctx.capture.as_mut().unwrap().explorer_view = 1;
    assert!(invert_selection(&ctx).is_err());
}
