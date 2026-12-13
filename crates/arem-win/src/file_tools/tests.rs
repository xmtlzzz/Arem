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
    let invert_selection =
        |ctx: &MenuContext| selection::select(ctx, BuiltinCommand::InvertSelection);
    let mut ctx = MenuContext::sample_background();
    assert!(selection::select(&ctx, BuiltinCommand::SelectNone).is_err());
    assert!(selection::select(&ctx, BuiltinCommand::SelectAll).is_err());
    assert!(invert_selection(&ctx).is_err());
    assert!(rename(&ctx, Edit::Extension).is_err());
    ctx.capture = Some(Box::default());
    assert!(invert_selection(&ctx).is_err());
    ctx.source_process = "other.exe".into();
    ctx.capture.as_mut().unwrap().explorer_view = 1;
    assert!(invert_selection(&ctx).is_err());
}

#[test]
fn suffix_replace_and_number_preserve_last_extension_and_order() {
    let dir = Scratch::new();
    let files = [dir.create("图-图.tar.gz"), dir.create("无扩展名")];
    let batch = plan(&files, Edit::Suffix, "-新").unwrap();
    assert_eq!(batch[0].to, dir.0.join("图-图.tar-新.gz"));
    assert_eq!(batch[1].to, dir.0.join("无扩展名-新"));
    drop(batch);
    let batch = plan(&files, Edit::Replace, "图|A").unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].to, dir.0.join("A-A.tar.gz"));
    drop(batch);
    assert!(plan(&files, Edit::Replace, "gz|pdf").unwrap().is_empty());
    for (edit, bad) in [
        (Edit::Number, "1234567890"),
        (Edit::Number, "-1"),
        (Edit::Replace, "|abc"),
        (Edit::Replace, "x|y|z"),
        (Edit::Replace, "x|..\\"),
        (Edit::Suffix, "|"),
    ] {
        assert!(plan(&files, edit, bad).is_err());
    }
    let collisions = [dir.create("a.txt"), dir.create("aa.txt")];
    assert!(plan(&collisions, Edit::Replace, "aa|a").is_err());
    apply(&plan(&files, Edit::Number, "009").unwrap()).unwrap();
    assert_eq!(dir.read("009-图-图.tar.gz"), "图-图.tar.gz");
    assert_eq!(dir.read("010-无扩展名"), "无扩展名");
}

#[test]
fn sha256_streams_multiple_blocks_and_handles_empty_files() {
    let dir = Scratch::new();
    let path = dir.create("abc");
    assert_eq!(
        hash::sha256(&path).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    fs::write(&path, b"").unwrap();
    assert_eq!(
        hash::sha256(&path).unwrap(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    fs::write(&path, vec![b'a'; 1_000_000]).unwrap();
    assert_eq!(
        hash::sha256(&path).unwrap(),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
}

#[test]
fn native_transfer_copies_then_moves_in_scratch_directories() {
    use windows::Win32::UI::Shell::FOF_NO_UI;
    let _sta = crate::dialog::StaApartment::initialize().unwrap();
    let source = Scratch::new();
    let dest = Scratch::new();
    let moved = Scratch::new();
    let files = [source.create("一.txt"), source.create("two 2.txt")];
    shell::transfer(&files, dest.0.to_str().unwrap(), false, FOF_NO_UI).unwrap();
    assert_eq!(source.read("一.txt"), "一.txt");
    assert_eq!(dest.read("two 2.txt"), "two 2.txt");
    shell::transfer(&files, moved.0.to_str().unwrap(), true, FOF_NO_UI).unwrap();
    assert_eq!(moved.read("一.txt"), "一.txt");
    assert_eq!(moved.read("two 2.txt"), "two 2.txt");
    assert!(!Path::new(&files[0]).exists());
}

#[test]
fn reads_shortcut_without_running_target() {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows_core::{Interface, PCWSTR};
    let _sta = crate::dialog::StaApartment::initialize().unwrap();
    let dir = Scratch::new();
    let target = dir.create("测试 文件.txt");
    let path = dir.0.join("target.lnk");
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(PCWSTR(wide(&target).unwrap().as_ptr()))
            .unwrap();
        link.cast::<IPersistFile>()
            .unwrap()
            .Save(PCWSTR(wide(&path).unwrap().as_ptr()), true)
            .unwrap();
    }
    // TEMP may use an 8.3 alias while IShellLinkW returns the long path.
    let resolved = shell::shortcut_target(&[path.to_str().unwrap().to_owned()]).unwrap();
    assert_eq!(
        fs::canonicalize(resolved).unwrap(),
        fs::canonicalize(&target).unwrap()
    );
    assert!(shell::shortcut_target(&[target]).is_err());
}
