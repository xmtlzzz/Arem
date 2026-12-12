use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Instant;

use arem_core::{MAX_IPC_FRAME_BYTES, TargetKind};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOTIMPL, E_POINTER,
    E_UNEXPECTED, S_OK,
};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IClassFactory, IClassFactory_Impl, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Registry::HKEY;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CMF_DEFAULTONLY, CMF_OPTIMIZEFORINVOKE, CMINVOKECOMMANDINFO, CSIDL_DESKTOP,
    CSIDL_DESKTOPDIRECTORY, DragQueryFileW, GPFIDL_DEFAULT, HDROP, IContextMenu, IContextMenu_Impl,
    ILFree, ILIsEqual, IShellExtInit, IShellExtInit_Impl, SHGetFolderPathW, SHGetPathFromIDListEx,
    SHGetPathFromIDListW, SHGetSpecialFolderLocation,
};
use windows::Win32::UI::WindowsAndMessaging::HMENU;
use windows_core::{
    BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PSTR, Ref, Result, implement,
};

use crate::catch_ffi;
use crate::detour::ensure_hooks_installed;
use crate::state::{
    CapturedShellContext, DLL_REF_COUNT, MAX_PATH_UNITS, bind_shell_menu, is_explorer_process,
    save_shell_context,
};

static NEXT_EXTENSION_ID: AtomicUsize = AtomicUsize::new(1);
pub(crate) static SERVER_LOCKS: AtomicU32 = AtomicU32::new(0);
const MAX_SELECTED_PATHS: u32 = 4_096;

fn arem_com_clsid() -> Result<GUID> {
    GUID::try_from(arem_win::AREM_COM_CLSID.trim_matches(['{', '}']))
}

struct DllReference;

impl DllReference {
    fn new() -> Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for DllReference {
    fn drop(&mut self) {
        DLL_REF_COUNT.fetch_sub(1, Ordering::AcqRel);
    }
}

#[implement(IShellExtInit, IContextMenu)]
struct ShellExtension {
    id: usize,
    _dll: DllReference,
}

impl IShellExtInit_Impl for ShellExtension_Impl {
    fn Initialize(
        &self,
        pidl_folder: *const ITEMIDLIST,
        data: Ref<IDataObject>,
        _key: HKEY,
    ) -> Result<()> {
        catch_ffi(|| {
            if is_explorer_process() {
                save_shell_context(self.id, None);
                if let Some(snapshot) = unsafe { capture_shell_context(pidl_folder, data.as_ref()) }
                {
                    save_shell_context(self.id, Some(snapshot));
                    ensure_hooks_installed();
                }
            }
        })
        .ok_or_else(|| E_UNEXPECTED.into())
    }
}

impl IContextMenu_Impl for ShellExtension_Impl {
    fn QueryContextMenu(
        &self,
        menu: HMENU,
        _index: u32,
        _id_first: u32,
        _id_last: u32,
        flags: u32,
    ) -> HRESULT {
        // Explorer can query for verbs during default-command lookup without showing a menu.
        let menu = if flags & (CMF_DEFAULTONLY | CMF_OPTIMIZEFORINVOKE) == 0 {
            menu
        } else {
            HMENU::default()
        };
        bind_shell_menu(self.id, menu);
        S_OK
    }

    fn InvokeCommand(&self, _info: *const CMINVOKECOMMANDINFO) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetCommandString(
        &self,
        _id: usize,
        _kind: u32,
        _reserved: *const u32,
        _name: PSTR,
        _capacity: u32,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
}

#[implement(IClassFactory)]
struct ClassFactory {
    _dll: DllReference,
}

impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        catch_ffi(|| {
            if object.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { object.write(null_mut()) };
            if iid.is_null() {
                return Err(E_POINTER.into());
            }
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let extension: IShellExtInit = ShellExtension {
                id: NEXT_EXTENSION_ID.fetch_add(1, Ordering::Relaxed),
                _dll: DllReference::new(),
            }
            .into();
            unsafe { extension.query(iid, object).ok() }
        })
        .unwrap_or_else(|| Err(E_UNEXPECTED.into()))
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        SERVER_LOCKS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                if lock.as_bool() {
                    count.checked_add(1)
                } else {
                    count.checked_sub(1)
                }
            })
            .map(|_| ())
            .map_err(|_| E_UNEXPECTED.into())
    }
}

pub(crate) unsafe fn get_class_object(
    clsid: *const GUID,
    iid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if object.is_null() {
        return E_POINTER;
    }
    unsafe { object.write(null_mut()) };
    if clsid.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let Ok(arem_clsid) = arem_com_clsid() else {
        return E_UNEXPECTED;
    };
    if unsafe { *clsid } != arem_clsid {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = ClassFactory {
        _dll: DllReference::new(),
    }
    .into();
    unsafe { factory.query(iid, object) }
}

// The workspace's windows features omit StructuredStorage. Declare the leading IDataObject
// vtable entries and STGMEDIUM ABI needed for GetData and ReleaseStgMedium.
#[repr(C)]
struct DataObjectVtable {
    _unknown: IUnknown_Vtbl,
    get_data:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut StorageMedium) -> HRESULT,
}

#[repr(C)]
#[derive(Default)]
struct StorageMedium {
    tymed: u32,
    handle: *mut c_void,
    release_unknown: *mut c_void,
}

windows_core::link!("ole32.dll" "system" fn ReleaseStgMedium(medium: *mut StorageMedium));

struct AcquiredMedium(StorageMedium);

impl Drop for AcquiredMedium {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

fn selected_paths(data: &IDataObject) -> Option<Vec<String>> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    // SAFETY: GetData is the first IDataObject vtable entry after IUnknown.
    let vtable = unsafe { &*std::ptr::from_ref(data.vtable()).cast::<DataObjectVtable>() };
    let mut medium = StorageMedium::default();
    if unsafe { (vtable.get_data)(data.as_raw(), &format, &mut medium) }.is_err() {
        return None;
    }
    let medium = AcquiredMedium(medium);
    if medium.0.tymed != format.tymed || medium.0.handle.is_null() {
        return None;
    }
    let drop_handle = HDROP(medium.0.handle);
    let count = unsafe { DragQueryFileW(drop_handle, u32::MAX, None) };
    if count == 0 || count > MAX_SELECTED_PATHS {
        return None;
    }

    let mut paths = Vec::with_capacity(count as usize);
    let mut buffer = Vec::new();
    let mut remaining_units = MAX_IPC_FRAME_BYTES / size_of::<u16>();
    for index in 0..count {
        let length = unsafe { DragQueryFileW(drop_handle, index, None) } as usize;
        if length == 0 || length >= MAX_PATH_UNITS {
            return None;
        }
        remaining_units = remaining_units.checked_sub(length + 1)?;
        buffer.resize(length + 1, 0);
        if unsafe { DragQueryFileW(drop_handle, index, Some(&mut buffer)) } as usize != length {
            return None;
        }
        paths.push(String::from_utf16(&buffer[..length]).ok()?);
    }
    Some(paths)
}

unsafe fn capture_shell_context(
    folder: *const ITEMIDLIST,
    data: Option<&IDataObject>,
) -> Option<CapturedShellContext> {
    let mut directory = folder_path(folder);
    let (paths, targets) = if let Some(data) = data {
        let paths = selected_paths(data)?;
        let mut targets = Vec::new();
        for path in paths.iter().map(Path::new) {
            let kind = if path.has_root() && path.parent().is_none() {
                TargetKind::Drive
            } else if path.is_dir() {
                TargetKind::Directory
            } else {
                TargetKind::File
            };
            if !targets.contains(&kind) {
                targets.push(kind);
            }
        }
        if paths.len() > 1 {
            targets.push(TargetKind::Multiple);
        }
        if directory.is_none()
            && let Some(parent) = Path::new(paths.first()?).parent()
            && paths
                .iter()
                .all(|path| Path::new(path).parent() == Some(parent))
        {
            directory = parent.to_str().map(str::to_owned);
        }
        (paths, targets)
    } else if is_desktop_folder(folder) {
        if directory.is_none() {
            let mut path = [0u16; 260];
            if unsafe { SHGetFolderPathW(None, CSIDL_DESKTOPDIRECTORY as i32, None, 0, &mut path) }
                .is_ok()
            {
                directory = path_string(&path);
            }
        }
        (Vec::new(), vec![TargetKind::Desktop])
    } else {
        directory.as_ref()?;
        (Vec::new(), vec![TargetKind::Background])
    };
    Some(CapturedShellContext {
        paths,
        directory,
        targets,
        captured_at: Instant::now(),
    })
}

fn folder_path(folder: *const ITEMIDLIST) -> Option<String> {
    if folder.is_null() {
        return None;
    }
    let mut path = [0u16; 260];
    if unsafe { SHGetPathFromIDListW(folder, &mut path) }.as_bool() {
        return path_string(&path);
    }
    let mut long_path = vec![0u16; MAX_PATH_UNITS];
    if unsafe { SHGetPathFromIDListEx(folder, &mut long_path, GPFIDL_DEFAULT) }.as_bool() {
        return path_string(&long_path);
    }
    None
}

fn path_string(buffer: &[u16]) -> Option<String> {
    let end = buffer.iter().position(|&unit| unit == 0)?;
    if end == 0 {
        return None;
    }
    String::from_utf16(&buffer[..end]).ok()
}

fn is_desktop_folder(folder: *const ITEMIDLIST) -> bool {
    if folder.is_null() {
        return false;
    }
    let Ok(desktop) = (unsafe { SHGetSpecialFolderLocation(None, CSIDL_DESKTOP as i32) }) else {
        return false;
    };
    let same = !desktop.is_null() && unsafe { ILIsEqual(folder, desktop) }.as_bool();
    unsafe { ILFree(Some(desktop)) };
    same
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clsid_matches_the_registered_guid() {
        assert_eq!(
            arem_com_clsid().unwrap(),
            GUID::from_u128(0xa7e4b910_5c3d_4e8a_9f12_6d8c2b4e10f9),
        );
    }

    #[test]
    fn factory_and_extension_hold_the_server_open() {
        use crate::{DllCanUnloadNow, DllGetClassObject};
        use windows::Win32::Foundation::S_FALSE;

        let mut factory = null_mut();
        unsafe {
            assert_eq!(DllCanUnloadNow(), S_OK);
            DllGetClassObject(
                &arem_com_clsid().unwrap(),
                &IClassFactory::IID,
                &mut factory,
            )
            .ok()
            .unwrap();
            let factory = IClassFactory::from_raw(factory);
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            let extension: IShellExtInit = factory.CreateInstance(None::<&IUnknown>).unwrap();
            assert!(extension.cast::<IContextMenu>().is_ok());
            factory.LockServer(true).unwrap();
            drop(extension);
            assert_eq!(DLL_REF_COUNT.load(Ordering::Acquire), 1);
            factory.LockServer(false).unwrap();
            drop(factory);
            assert_eq!(DllCanUnloadNow(), S_OK);
        }
    }
}
