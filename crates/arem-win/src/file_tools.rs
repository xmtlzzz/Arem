//! These actions run only on activation, after Explorer has been released.
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use arem_core::{MenuContext, TargetKind, create::validate_leaf, eval::drive_root};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
    SetFileInformationByHandle,
};

use crate::{WinError, wide};

mod dialog;
mod selection;
#[cfg(test)]
mod tests;
pub(super) use selection::invert_selection;

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Extension,
    Prefix,
}

const MAX_BATCH: usize = 512;

pub(super) fn rename(ctx: &MenuContext, edit: Edit) -> Result<(), WinError> {
    if !(1..=MAX_BATCH).contains(&ctx.paths.len())
        || !ctx.targets.contains(&TargetKind::File)
        || ctx
            .targets
            .iter()
            .any(|kind| !matches!(kind, TargetKind::File | TargetKind::Multiple))
    {
        return Err(WinError::InvalidInput(
            "Select 1–512 files / 请选择 1–512 个文件",
        ));
    }
    let result = run_dialog(&ctx.paths, edit);
    if let Err(error) = &result {
        dialog::error(&error.to_string());
    }
    result
}

fn run_dialog(paths: &[String], edit: Edit) -> Result<(), WinError> {
    let Some(input) = dialog::input(edit)? else {
        return Ok(());
    };
    let changes = plan(paths, edit, &input)?;
    if changes.is_empty() {
        return Err(WinError::InvalidInput("Names unchanged / 文件名没有变化"));
    }
    let mut preview = String::new();
    for change in &changes {
        preview.push_str(&format!(
            "{}  →  {}\r\n",
            change.from.display(),
            change.to.file_name().unwrap().to_string_lossy()
        ));
    }
    if dialog::confirm(&preview, changes.len(), paths.len() - changes.len())? {
        apply(&changes)?;
    }
    Ok(())
}

struct Change {
    from: PathBuf,
    to: PathBuf,
    // Keep the checked file open without delete sharing while the user reviews
    // the batch. Both the rename and any rollback use this exact handle.
    file: File,
}

fn plan(paths: &[String], edit: Edit, input: &str) -> Result<Vec<Change>, WinError> {
    let input = match edit {
        Edit::Extension => input.strip_prefix('.').unwrap_or(input),
        Edit::Prefix => input,
    };
    if input.is_empty()
        || input.trim() != input
        || input.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || input.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || (matches!(edit, Edit::Extension) && input.split('.').any(str::is_empty))
    {
        return Err(WinError::InvalidInput(
            "Invalid extension or prefix / 扩展名或前缀无效",
        ));
    }
    let mut targets = HashSet::new();
    let mut changes = Vec::new();
    for path in paths {
        let from = Path::new(path);
        let root = drive_root(path).ok_or(WinError::InvalidInput(
            "Select drive paths / 仅支持盘符路径",
        ))?;
        for part in path[root.len()..].split(['\\', '/']) {
            validate_leaf(part).map_err(WinError::InvalidInput)?;
        }
        let name = from
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(WinError::InvalidInput("Missing filename"))?;
        let leaf = match edit {
            Edit::Extension => format!("{}.{input}", from.file_stem().unwrap().to_string_lossy()),
            Edit::Prefix => format!("{input}{name}"),
        };
        validate_leaf(&leaf).map_err(WinError::InvalidInput)?;
        let to = from.with_file_name(&leaf);
        if !targets.insert(to.to_string_lossy().to_lowercase()) {
            return Err(WinError::InvalidInput(
                "Duplicate destination / 存在重复的目标文件名",
            ));
        }
        let file = OpenOptions::new()
            .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(from)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(WinError::InvalidInput(
                "Regular files only / 仅支持普通文件",
            ));
        }
        if name.eq_ignore_ascii_case(&leaf) {
            continue;
        }
        match fs::symlink_metadata(&to) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Destination exists / 目标已存在 {}", to.display()),
                )
                .into());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        changes.push(Change {
            from: from.to_owned(),
            to,
            file,
        });
    }
    Ok(changes)
}

fn apply(changes: &[Change]) -> Result<(), WinError> {
    for (index, change) in changes.iter().enumerate() {
        if let Err(error) = move_file(&change.file, &change.to) {
            let mut failed = Vec::new();
            for prior in changes[..index].iter().rev() {
                if move_file(&prior.file, &prior.from).is_err() {
                    failed.push(prior.to.display().to_string());
                }
            }
            let mut message = format!("{}\n{error}", change.from.display());
            if !failed.is_empty() {
                message.push_str(&format!(
                    "\nRollback failed / 回滚失败\n{}",
                    failed.join("\n")
                ));
            }
            return Err(io::Error::other(message).into());
        }
    }
    Ok(())
}

fn move_file(file: &File, to: &Path) -> Result<(), WinError> {
    let name = wide(to)?;
    // DWORD-aligned variable-length FILE_RENAME_INFO. Zeroed flags mean
    // ReplaceIfExists = FALSE, including when a conflict appears after preview.
    let bytes = size_of::<FILE_RENAME_INFO>() + name.len() * 2;
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = ((name.len() - 1) * 2) as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info.cast(),
            bytes as u32,
        )?;
    }
    Ok(())
}
