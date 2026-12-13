//! Native operations are queued on an STA only after the user activates a rule.
use std::{fs, path::Path, thread};

use arem_core::{BuiltinCommand, MenuContext, TargetKind};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOFX_ADDUNDORECORD, FileOperation, IFileOperation, IShellItem, IShellLinkW,
    SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SHParseDisplayName, ShellLink,
};
use windows_core::{Interface, PCWSTR};

use super::{MAX_BATCH, WinError, validate_source, wide};
use crate::dialog::StaApartment;

pub(super) fn run(ctx: &MenuContext, command: BuiltinCommand) -> Result<(), WinError> {
    if !(1..=MAX_BATCH).contains(&ctx.paths.len())
        || !ctx
            .targets
            .iter()
            .any(|t| matches!(t, TargetKind::File | TargetKind::Directory))
        || ctx.targets.iter().any(|t| {
            !matches!(
                t,
                TargetKind::File | TargetKind::Directory | TargetKind::Multiple
            )
        })
    {
        return Err(WinError::InvalidInput(
            "Select 1–512 files or folders / 请选择 1–512 个文件或文件夹",
        ));
    }
    let paths = ctx.paths.clone();
    thread::Builder::new()
        .name("arem-file-tools".into())
        .spawn(move || {
            let _sta = StaApartment::initialize()?;
            for path in &paths {
                validate_source(path)?;
                fs::symlink_metadata(path)?;
            }
            if command == BuiltinCommand::OpenShortcutLocation {
                return reveal(&paths);
            }
            let moving = command == BuiltinCommand::MoveToFolder;
            let title = if moving {
                "移动到 / Move to"
            } else {
                "复制到 / Copy to"
            };
            if let Some(dest) = crate::pick_folder(&format!("{title} · {}", paths.len()))? {
                transfer(&paths, &dest, moving, FOFX_ADDUNDORECORD)?;
            }
            Ok(())
        })?
        .join()
        .map_err(|_| WinError::Unavailable("Shell operation thread failed"))?
}

fn item(path: &str) -> Result<IShellItem, WinError> {
    Ok(unsafe { SHCreateItemFromParsingName(PCWSTR(wide(path)?.as_ptr()), None) }?)
}

pub(super) fn transfer(
    paths: &[String],
    dest: &str,
    moving: bool,
    flags: windows::Win32::UI::Shell::FILEOPERATION_FLAGS,
) -> Result<(), WinError> {
    if !Path::new(dest).is_absolute() || !Path::new(dest).is_dir() {
        return Err(WinError::InvalidInput("Invalid destination / 目标目录无效"));
    }
    let destination = item(dest)?;
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)? };
    // Keep native progress, conflict and cancellation UI. Never request silent overwrites.
    unsafe {
        operation.SetOperationFlags(flags)?;
        for path in paths {
            let source = item(path)?;
            if moving {
                operation.MoveItem(&source, &destination, None, None)?;
            } else {
                operation.CopyItem(&source, &destination, None, None)?;
            }
        }
        operation.PerformOperations()?;
        if operation.GetAnyOperationsAborted()?.as_bool() {
            return Err(WinError::Unavailable(
                "Cancelled or incomplete / 操作已取消或未全部完成",
            ));
        }
    }
    Ok(())
}

pub(super) fn shortcut_target(paths: &[String]) -> Result<String, WinError> {
    let [path] = paths else {
        return Err(WinError::InvalidInput(
            "Select one shortcut / 请选择一个快捷方式",
        ));
    };
    if !Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        return Err(WinError::InvalidInput(
            "Select a .lnk file / 请选择 .lnk 文件",
        ));
    }
    let mut buf = vec![0u16; 32768];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(PCWSTR(wide(path)?.as_ptr()), STGM_READ)?;
        link.GetPath(&mut buf, std::ptr::null_mut(), 0)?;
    }
    let n = buf.iter().position(|&ch| ch == 0).unwrap_or_default();
    let path =
        String::from_utf16(&buf[..n]).map_err(|_| WinError::InvalidInput("Invalid Unicode"))?;
    if !Path::new(&path).is_absolute() || !Path::new(&path).try_exists()? {
        return Err(WinError::InvalidInput(
            "Target unavailable / 快捷方式目标不可用",
        ));
    }
    Ok(path)
}

fn reveal(paths: &[String]) -> Result<(), WinError> {
    let target = wide(shortcut_target(paths)?)?;
    unsafe {
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(target.as_ptr()), None, &mut pidl, 0, None)?;
        let result = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl.cast()));
        result?;
    }
    Ok(())
}
