//! Native Win32 file and folder picker dialogs.

use std::{marker::PhantomData, thread};

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows_core::{HRESULT, PCWSTR, PWSTR, w};

use crate::{WinError, wide};

pub fn pick_executable_file(title: &str) -> Result<Option<String>, WinError> {
    pick_path(title, PickerKind::Program)
}

pub fn pick_folder(title: &str) -> Result<Option<String>, WinError> {
    pick_path(title, PickerKind::Folder)
}

enum PickerKind {
    Program,
    Folder,
}

fn pick_path(title: &str, kind: PickerKind) -> Result<Option<String>, WinError> {
    let title = wide(title)?;
    thread::Builder::new()
        .name("arem-file-picker".into())
        .spawn(move || show_dialog(&title, kind))?
        .join()
        .map_err(|_| WinError::Unavailable("the file picker thread panicked"))?
}

fn show_dialog(title: &[u16], kind: PickerKind) -> Result<Option<String>, WinError> {
    let _apartment = StaApartment::initialize()?;
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }?;
    unsafe {
        dialog.SetTitle(PCWSTR(title.as_ptr()))?;
        let options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        match kind {
            PickerKind::Program => {
                dialog.SetOptions(options | FOS_FILEMUSTEXIST)?;
                dialog.SetFileTypes(&[
                    COMDLG_FILTERSPEC {
                        pszName: w!("Programs (*.exe;*.cmd;*.bat;*.ps1;*.lnk)"),
                        pszSpec: w!("*.exe;*.cmd;*.bat;*.ps1;*.lnk"),
                    },
                    COMDLG_FILTERSPEC {
                        pszName: w!("All Files (*.*)"),
                        pszSpec: w!("*.*"),
                    },
                ])?;
            }
            PickerKind::Folder => dialog.SetOptions(options | FOS_PICKFOLDERS)?,
        }
    }

    match unsafe { dialog.Show(None) } {
        Ok(()) => {}
        Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let item = unsafe { dialog.GetResult() }?;
    let path = ShellPath(unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }?);
    if path.0.is_null() {
        return Err(WinError::Unavailable("the file picker returned no path"));
    }
    let path = unsafe { path.0.to_string() }
        .map_err(|_| WinError::Unavailable("the selected path cannot be represented as UTF-8"))?;
    Ok(Some(path))
}

pub(crate) struct StaApartment(PhantomData<*mut ()>);

impl StaApartment {
    pub(crate) fn initialize() -> windows_core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
        Ok(Self(PhantomData))
    }
}

impl Drop for StaApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct ShellPath(PWSTR);

impl Drop for ShellPath {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) };
    }
}
