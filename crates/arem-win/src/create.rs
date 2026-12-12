//! Only called by the background executor after a real menu activation.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use arem_core::create::{Creation, render_name, validate_leaf};
use windows::Win32::System::{Com::CoCreateGuid, SystemInformation::GetLocalTime};

use crate::WinError;

pub(super) fn create(request: &Creation) -> Result<PathBuf, WinError> {
    let dir = Path::new(&request.directory);
    if !dir.is_absolute() {
        return Err(WinError::InvalidInput(
            "Missing absolute destination directory",
        ));
    }
    let now = unsafe { GetLocalTime() };
    let date = format!("{:04}-{:02}-{:02}", now.wYear, now.wMonth, now.wDay);
    let time = format!("{:02}{:02}{:02}", now.wHour, now.wMinute, now.wSecond);
    let guid = if request.name.contains("{guid}") {
        format!("{:?}", unsafe { CoCreateGuid()? })
    } else {
        String::new()
    };
    let name = render_name(&request.name, &date, &time, &guid).map_err(WinError::InvalidInput)?;
    let suffix = if request.content.is_some() {
        Path::new(&name)
            .extension()
            .and_then(|ext| ext.to_str())
            .map_or(name.len(), |ext| name.len() - ext.len() - 1)
    } else {
        name.len()
    };
    let (stem, ext) = name.split_at(suffix);
    for index in 1..=100 {
        let leaf = if index == 1 {
            name.clone()
        } else {
            format!("{stem} ({index}){ext}")
        };
        validate_leaf(&leaf).map_err(WinError::InvalidInput)?;
        let path = dir.join(leaf);
        // Reserve the name in one filesystem operation. Never retry a write failure.
        let result = if let Some(content) = &request.content {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(&path)
            {
                Ok(mut file) => {
                    file.write_all(content.as_bytes())?;
                    Ok(())
                }
                Err(e) => Err(e),
            }
        } else {
            fs::create_dir(&path)
        };
        match result {
            Ok(()) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && index < 100 => continue,
            Err(err) => return Err(err.into()),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute_action_windows;
    use arem_core::{ItemAction, MenuContext};

    #[test]
    fn dispatch_creates_utf8_files_and_folders_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("Arem 新建 {:?}", unsafe {
            CoCreateGuid().unwrap()
        }));
        fs::create_dir(&dir).unwrap();
        let ctx = MenuContext {
            directory: Some(dir.to_string_lossy().into_owned()),
            ..MenuContext::sample_background()
        };
        let file = |content: &str| ItemAction::CreateFile {
            name: "新建.note.md".into(),
            content: content.into(),
        };
        execute_action_windows(&file("original"), &ctx).unwrap();
        execute_action_windows(&file("内容 @clipboard"), &ctx).unwrap();
        for (name, text) in [
            ("新建.note.md", "original"),
            ("新建.note (2).md", "内容 @clipboard"),
        ] {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), text);
            fs::remove_file(dir.join(name)).unwrap();
        }
        let folder = ItemAction::CreateFolder {
            name: "v1.0".into(),
        };
        for name in ["v1.0", "v1.0 (2)"] {
            execute_action_windows(&folder, &ctx).unwrap();
            assert!(dir.join(name).is_dir());
        }
        fs::remove_dir(dir.join("v1.0")).unwrap();
        fs::remove_dir(dir.join("v1.0 (2)")).unwrap();
        let generated = create(&Creation {
            directory: ctx.directory.unwrap(),
            name: "{date}-{time}-{guid}".into(),
            content: None,
        })
        .unwrap();
        assert_eq!(generated.file_name().unwrap().len(), 54);
        fs::remove_dir(generated).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
