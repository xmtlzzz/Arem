use std::cell::LazyCell;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::Instant;

use arem_core::eval::{common_directory, drive_root, unc_root};
use arem_core::{MAX_IPC_FRAME_BYTES, TargetKind, VirtualContext, VirtualFolder};
use arem_win::{ModifierState, modifier_key_state};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOTIMPL, E_POINTER,
    E_UNEXPECTED, HGLOBAL, S_OK,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IClassFactory, IClassFactory_Impl, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Registry::HKEY;
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CFSTR_FILE_ATTRIBUTES_ARRAY, CMF_DEFAULTONLY, CMF_EXTENDEDVERBS, CMF_OPTIMIZEFORINVOKE,
    CMINVOKECOMMANDINFO, CSIDL_BITBUCKET, CSIDL_CONTROLS, CSIDL_DESKTOP, CSIDL_DESKTOPDIRECTORY,
    CSIDL_DRIVES, CSIDL_NETWORK, DragQueryFileW, GPFIDL_DEFAULT, HDROP, IContextMenu,
    IContextMenu_Impl, ILFree, ILIsEqual, IShellExtInit, IShellExtInit_Impl, IShellItem,
    IShellItemArray, SHCreateItemFromIDList, SHCreateShellItemArrayFromDataObject,
    SHGetFolderPathW, SHGetIDListFromObject, SHGetPathFromIDListEx, SHGetPathFromIDListW,
    SHGetSpecialFolderLocation, SIATTRIBFLAGS_OR,
};
use windows::Win32::UI::WindowsAndMessaging::HMENU;
use windows_core::{
    BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PSTR, Ref, Result, implement,
};

use crate::catch_ffi;
use crate::detour::ensure_hooks_installed;
use crate::state::{
    CapturedShellContext, DLL_REF_COUNT, MAX_PATH_UNITS, bind_shell_menu, is_explorer_process,
    mark_shell_context_initialized, save_shell_context,
};

static NEXT_EXTENSION_ID: AtomicUsize = AtomicUsize::new(1);
pub(crate) static SERVER_LOCKS: AtomicU32 = AtomicU32::new(0);
static POPUP_WARM_HINT_SENT: AtomicBool = AtomicBool::new(false);
const MAX_SELECTED_PATHS: u32 = 4_096;

fn try_signal_popup_warm_hint(
    sent: &AtomicBool,
    menu: HMENU,
    flags: u32,
    matches_menu: impl FnOnce(HMENU) -> bool,
    modifier_state: impl FnOnce() -> ModifierState,
    emit: impl FnOnce(),
) -> bool {
    if sent.load(Ordering::Relaxed) {
        return false;
    }
    if flags & (CMF_DEFAULTONLY | CMF_OPTIMIZEFORINVOKE | CMF_EXTENDEDVERBS) != 0
        || menu.is_invalid()
        || !matches_menu(menu)
    {
        return false;
    }
    let modifiers = modifier_state();
    if modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.win {
        return false;
    }
    if sent.swap(true, Ordering::Relaxed) {
        return false;
    }
    emit();
    true
}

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
        let initialize_started_at = Instant::now();
        catch_ffi(|| {
            if is_explorer_process() {
                save_shell_context(self.id, None);
                if let Some(mut snapshot) =
                    unsafe { capture_shell_context(pidl_folder, data.as_ref()) }
                {
                    snapshot.initialize_started_at = Some(initialize_started_at);
                    snapshot.capture_finished_at = Some(Instant::now());
                    save_shell_context(self.id, Some(snapshot));
                    ensure_hooks_installed();
                    mark_shell_context_initialized(self.id, Instant::now());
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
        bind_shell_menu(self.id, menu, flags & CMF_EXTENDEDVERBS != 0);
        try_signal_popup_warm_hint(
            &POPUP_WARM_HINT_SENT,
            menu,
            flags,
            crate::state::matches_shell_menu,
            modifier_key_state,
            arem_win::pipe::PopupWarmHint::signal,
        );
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

fn acquire_medium(data: &IDataObject, format_id: u16) -> Option<AcquiredMedium> {
    let format = FORMATETC {
        cfFormat: format_id,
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
    Some(medium)
}

fn selected_paths(data: &IDataObject) -> Option<Vec<String>> {
    let medium = acquire_medium(data, CF_HDROP.0)?;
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

// FILE_ATTRIBUTES_ARRAY is a count, union and intersection followed by one DWORD per item.
// Only use it when it covers exactly the CF_HDROP selection.
fn item_attributes(words: &[u32], count: usize) -> Option<&[u32]> {
    let [items, _, _, attributes @ ..] = words else {
        return None;
    };
    if *items as usize != count {
        return None;
    }
    attributes.get(..count)
}

fn selection_attributes(data: &IDataObject, count: usize) -> Option<Vec<u32>> {
    let format = unsafe { RegisterClipboardFormatW(CFSTR_FILE_ATTRIBUTES_ARRAY) };
    if format == 0 {
        return None;
    }
    let medium = acquire_medium(data, format.try_into().ok()?)?;
    let memory = HGLOBAL(medium.0.handle);
    let words = count + 3; // count bounded by MAX_SELECTED_PATHS
    if unsafe { GlobalSize(memory) } < words * size_of::<u32>() {
        return None;
    }
    let ptr = unsafe { GlobalLock(memory) }.cast::<u32>();
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the locked HGLOBAL is DWORD-aligned and contains at least words DWORDs.
    let result = item_attributes(unsafe { std::slice::from_raw_parts(ptr, words) }, count)
        .map(<[u32]>::to_vec);
    let _ = unsafe { GlobalUnlock(memory) };
    result
}

fn selection_targets(
    paths: &[String],
    attributes: impl Fn(usize) -> Option<u32>,
    is_dir: impl Fn(&Path) -> bool,
) -> Vec<TargetKind> {
    let mut targets = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let kind = if let Some(share) = unc_root(path) {
            // Never stat a UNC selection on Explorer's menu thread. If the data object
            // lacks attributes, leave unknown items untyped rather than guessing File.
            if path == share || path.ends_with(['\\', '/']) {
                TargetKind::Directory
            } else {
                match attributes(index) {
                    None | Some(INVALID_FILE_ATTRIBUTES) => continue,
                    Some(attr) if attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0 => TargetKind::Directory,
                    Some(_) => TargetKind::File,
                }
            }
        } else if let Some(drive) = drive_root(path) {
            if path.trim_end_matches(['\\', '/']).len() < drive.len() {
                TargetKind::Drive
            } else if is_dir(Path::new(path)) {
                TargetKind::Directory
            } else {
                TargetKind::File
            }
        } else {
            // Incomplete UNC paths and device namespaces are not local drive paths.
            continue;
        };
        if !targets.contains(&kind) {
            targets.push(kind);
        }
    }
    if paths.len() > 1 {
        targets.push(TargetKind::Multiple);
    }
    targets
}

unsafe fn capture_shell_context(
    folder: *const ITEMIDLIST,
    data: Option<&IDataObject>,
) -> Option<CapturedShellContext> {
    let mut directory = folder_path(folder);
    let (paths, targets) = if let Some(data) = data {
        let Some(paths) = selected_paths(data) else {
            // A selection is never a background, even if its data object is unreadable.
            return virtual_selection(data);
        };
        let attributes = LazyCell::new(|| selection_attributes(data, paths.len()));
        let targets = selection_targets(
            &paths,
            |index| attributes.as_ref()?.get(index).copied(),
            Path::is_dir,
        );
        if directory.is_none() {
            directory = common_directory(&paths).map(str::to_owned);
        }
        (paths, targets)
    } else if is_special_folder(folder, CSIDL_DESKTOP) {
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
        if directory.is_none() {
            return virtual_background(folder);
        }
        (Vec::new(), vec![TargetKind::Background])
    };
    Some(CapturedShellContext {
        extended_verbs: false,
        paths,
        directory,
        virtual_context: None,
        targets,
        captured_at: Instant::now(),
        initialize_started_at: None,
        capture_finished_at: None,
        initialize_finished_at: None,
        query_at: None,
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

fn is_special_folder(folder: *const ITEMIDLIST, csidl: u32) -> bool {
    if folder.is_null() {
        return false;
    }
    let Ok(known) = (unsafe { SHGetSpecialFolderLocation(None, csidl as i32) }) else {
        return false;
    };
    let same = !known.is_null() && unsafe { ILIsEqual(folder, known) }.as_bool();
    unsafe { ILFree(Some(known)) };
    same
}

fn virtual_identity(pidl: *const ITEMIDLIST) -> VirtualFolder {
    [
        (CSIDL_BITBUCKET, VirtualFolder::RecycleBin),
        (CSIDL_DRIVES, VirtualFolder::ThisPc),
        (CSIDL_NETWORK, VirtualFolder::Network),
        (CSIDL_CONTROLS, VirtualFolder::ControlPanel),
    ]
    .into_iter()
    .find_map(|(csidl, id)| is_special_folder(pidl, csidl).then_some(id))
    .unwrap_or(VirtualFolder::Other)
}

fn virtual_snapshot(id: VirtualFolder, count: u32) -> CapturedShellContext {
    CapturedShellContext {
        extended_verbs: false,
        paths: Vec::new(),
        directory: None,
        targets: vec![TargetKind::Virtual],
        virtual_context: Some(VirtualContext { id, count }),
        captured_at: Instant::now(),
        initialize_started_at: None,
        capture_finished_at: None,
        initialize_finished_at: None,
        query_at: None,
    }
}

fn virtual_background(folder: *const ITEMIDLIST) -> Option<CapturedShellContext> {
    if folder.is_null() {
        return None;
    }
    let item: IShellItem = unsafe { SHCreateItemFromIDList(folder) }.ok()?;
    let mask = SFGAO_FILESYSTEM | SFGAO_FOLDER;
    let flags = unsafe { item.GetAttributes(mask) }.ok()?;
    // An unresolved file path alone is insufficient evidence of a virtual folder.
    (flags & mask == SFGAO_FOLDER).then(|| virtual_snapshot(virtual_identity(folder), 0))
}

fn virtual_selection(data: &IDataObject) -> Option<CapturedShellContext> {
    let items: IShellItemArray = unsafe { SHCreateShellItemArrayFromDataObject(data) }.ok()?;
    let count = unsafe { items.GetCount() }.ok()?;
    if !(1..=MAX_SELECTED_PATHS).contains(&count) {
        return None;
    }
    // OR rejects a mixed array as soon as any member has filesystem semantics.
    let flags = unsafe { items.GetAttributes(SIATTRIBFLAGS_OR, SFGAO_FILESYSTEM) }.ok()?;
    if flags.contains(SFGAO_FILESYSTEM) {
        return None;
    }
    let id = if count == 1 {
        let item = unsafe { items.GetItemAt(0) }.ok()?;
        let pidl = unsafe { SHGetIDListFromObject(&item) }.ok()?;
        if pidl.is_null() {
            return None;
        }
        let id = virtual_identity(pidl);
        unsafe { ILFree(Some(pidl)) };
        id
    } else {
        VirtualFolder::Other
    };
    Some(virtual_snapshot(id, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_shell_pidls_round_trip_without_paths_or_hooks() {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        use windows::Win32::UI::Shell::{CSIDL_WINDOWS, SHCreateDataObject};

        // Exercise real Shell PIDLs and IDataObject conversion on this worker only.
        // Never initialize the extension, display a menu or invoke any command.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let root = SHGetSpecialFolderLocation(None, CSIDL_DESKTOP as i32).unwrap();
            let pc = SHGetSpecialFolderLocation(None, CSIDL_DRIVES as i32).unwrap();
            let bin = SHGetSpecialFolderLocation(None, CSIDL_BITBUCKET as i32).unwrap();
            assert!(capture_shell_context(std::ptr::null(), None).is_none());
            for (pidl, id) in [
                (pc, VirtualFolder::ThisPc),
                (bin, VirtualFolder::RecycleBin),
            ] {
                let background = capture_shell_context(pidl, None).unwrap();
                assert_eq!(
                    background.virtual_context,
                    Some(VirtualContext { id, count: 0 })
                );
                assert_eq!(background.targets, [TargetKind::Virtual]);
                assert!(background.paths.is_empty() && background.directory.is_none());
                let data: IDataObject =
                    SHCreateDataObject(Some(root), Some(&[pidl]), None).unwrap();
                let selected = capture_shell_context(std::ptr::null(), Some(&data)).unwrap();
                assert_eq!(
                    selected.virtual_context,
                    Some(VirtualContext { id, count: 1 })
                );
                assert_eq!(selected.targets, [TargetKind::Virtual]);
                assert!(selected.paths.is_empty() && selected.directory.is_none());
            }
            let data: IDataObject = SHCreateDataObject(Some(root), Some(&[pc, bin]), None).unwrap();
            let multi = capture_shell_context(pc, Some(&data)).unwrap();
            assert_eq!(
                multi.virtual_context,
                Some(VirtualContext {
                    id: VirtualFolder::Other,
                    count: 2
                })
            );
            drop(data);
            let windows = SHGetSpecialFolderLocation(None, CSIDL_WINDOWS as i32).unwrap();
            assert!(virtual_background(windows).is_none());
            let fs = capture_shell_context(windows, None).unwrap();
            assert_eq!(fs.targets, [TargetKind::Background]);
            assert!(fs.directory.is_some() && fs.virtual_context.is_none());
            let mixed: IDataObject =
                SHCreateDataObject(Some(root), Some(&[pc, windows]), None).unwrap();
            assert!(virtual_selection(&mixed).is_none());
            drop(mixed);
            ILFree(Some(windows));
            ILFree(Some(pc));
            ILFree(Some(root));
            ILFree(Some(bin));
            CoUninitialize();
        }
    }

    #[test]
    fn unc_and_drive_roots_never_probe_the_file_system() {
        let paths = [
            r"C:\",
            r"\\?\D:\",
            r"\\host\share",
            r"\\?\UNC\host\a b\",
            "//host/share/",
        ]
        .map(str::to_owned);
        let no_probe = |path: &Path| panic!("unexpected stat on {path:?}");
        assert_eq!(
            selection_targets(&paths, |_| panic!("unexpected Shell query"), no_probe),
            [
                TargetKind::Drive,
                TargetKind::Directory,
                TargetKind::Multiple
            ]
        );
        assert_eq!(
            selection_targets(&paths[2..3], |_| None, no_probe),
            [TargetKind::Directory]
        );
        let incomplete = [r"\\host", r"\\?\UNC\host", r"\\.\pipe\name"].map(str::to_owned);
        assert_eq!(
            selection_targets(&incomplete, |_| None, no_probe),
            [TargetKind::Multiple]
        );
    }

    #[test]
    fn unc_targets_use_only_matching_shell_attributes() {
        let paths = [r"\\host\share\folder.txt", r"\\?\UNC\host\share\README"].map(str::to_owned);
        let no_probe = |path: &Path| panic!("unexpected stat on {path:?}");
        let words = [2, 0, 0, FILE_ATTRIBUTE_DIRECTORY.0, 128];
        assert_eq!(
            selection_targets(&paths, |i| Some(item_attributes(&words, 2)?[i]), no_probe),
            [
                TargetKind::Directory,
                TargetKind::File,
                TargetKind::Multiple
            ]
        );
        assert_eq!(item_attributes(&words, 1), None);
        assert_eq!(item_attributes(&words[..4], 2), None);
        assert_eq!(item_attributes(&words[..1], 2), None);
        assert_eq!(
            selection_targets(&paths, |_| None, no_probe),
            [TargetKind::Multiple]
        );
        assert!(
            selection_targets(&paths[..1], |_| Some(INVALID_FILE_ATTRIBUTES), no_probe).is_empty()
        );
    }

    #[test]
    fn local_and_unc_paths_keep_their_original_attribute_indices() {
        let paths = [r"\\host\share\a", r"D:\b", r"\\host\share\c"].map(str::to_owned);
        let types = selection_targets(
            &paths,
            |index| match index {
                0 => Some(128),
                2 => Some(FILE_ATTRIBUTE_DIRECTORY.0),
                _ => panic!("unexpected Shell index"),
            },
            |path| {
                assert_eq!(path, Path::new(r"D:\b"));
                false
            },
        );
        assert_eq!(
            types,
            [
                TargetKind::File,
                TargetKind::Directory,
                TargetKind::Multiple
            ]
        );
    }

    #[test]
    fn clsid_matches_the_registered_guid() {
        assert_eq!(
            arem_com_clsid().unwrap(),
            GUID::from_u128(0xa7e4b910_5c3d_4e8a_9f12_6d8c2b4e10f9),
        );
    }

    #[test]
    fn popup_warm_hint_ignores_invalid_queries_and_signals_once() {
        let sent = AtomicBool::new(false);
        let menu = HMENU(std::ptr::without_provenance_mut(1));
        let modifiers = ModifierState::default();
        let emitted = std::cell::Cell::new(0);

        for flags in [CMF_EXTENDEDVERBS, CMF_DEFAULTONLY, CMF_OPTIMIZEFORINVOKE] {
            assert!(!try_signal_popup_warm_hint(
                &sent,
                menu,
                flags,
                |_| true,
                || panic!("modifiers must not be checked for an invalid query"),
                || emitted.set(emitted.get() + 1),
            ));
        }
        assert!(!try_signal_popup_warm_hint(
            &sent,
            HMENU::default(),
            0,
            |_| true,
            || panic!("modifiers must not be checked for an invalid menu"),
            || emitted.set(emitted.get() + 1),
        ));
        assert!(!try_signal_popup_warm_hint(
            &sent,
            menu,
            0,
            |_| false,
            || panic!("modifiers must not be checked for an unrelated menu"),
            || emitted.set(emitted.get() + 1),
        ));
        for modifiers in [
            ModifierState {
                ctrl: true,
                ..Default::default()
            },
            ModifierState {
                alt: true,
                ..Default::default()
            },
            ModifierState {
                shift: true,
                ..Default::default()
            },
            ModifierState {
                win: true,
                ..Default::default()
            },
        ] {
            assert!(!try_signal_popup_warm_hint(
                &sent,
                menu,
                0,
                |_| true,
                || modifiers,
                || emitted.set(emitted.get() + 1),
            ));
        }
        assert_eq!(emitted.get(), 0);
        assert!(!sent.load(Ordering::Relaxed));

        let checks = std::cell::Cell::new(0);
        assert!(try_signal_popup_warm_hint(
            &sent,
            menu,
            0,
            |_| {
                checks.set(checks.get() + 1);
                true
            },
            || {
                checks.set(checks.get() + 1);
                modifiers
            },
            || {
                checks.set(checks.get() + 1);
                emitted.set(emitted.get() + 1);
            },
        ));
        assert_eq!(checks.get(), 3);
        assert_eq!(emitted.get(), 1);
        assert!(sent.load(Ordering::Relaxed));

        assert!(!try_signal_popup_warm_hint(
            &sent,
            menu,
            0,
            |_| panic!("sent query must stop at the cheap load"),
            || panic!("sent query must stop at the cheap load"),
            || panic!("must not signal twice"),
        ));
        assert_eq!(emitted.get(), 1);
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
