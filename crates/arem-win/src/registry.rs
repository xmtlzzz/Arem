//! Per-user Explorer integration and registration of Arem's shell extension.

pub mod menu_catalog;

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, WAIT_OBJECT_0, WAIT_TIMEOUT,
    WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{CommitTransaction, CreateTransaction};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE,
    KEY_WOW64_64KEY, REG_BINARY, REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, REG_DWORD,
    REG_EXPAND_SZ, REG_MULTI_SZ, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegCreateKeyTransactedW,
    RegDeleteKeyTransactedW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegOpenKeyTransactedW,
    RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows_core::{Error, PCWSTR, PWSTR, w};

use crate::{WinError, raw_handle, take_handle, wide};

pub use crate::file_lock::find_locking_processes;

pub const WIN11_CLASSIC_MENU_CLSID: &str = "{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";
pub const AREM_COM_CLSID: &str = "{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}";

const HANDLER_TYPES: [&str; 5] = [
    "*",
    "Directory",
    r"Directory\Background",
    "Drive",
    "DesktopBackground",
];
// Folder also covers non-filesystem Shell folders. Keep the broader
// association separate so ordinary registration and upgrades stay opt-in.
const FOLDER_HANDLER: &str = "Folder";
const EXPLORER_ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
static REGISTRY_EDITS: Mutex<()> = Mutex::new(());

const CLASSES: &str = r"Software\Classes";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const CLASSIC_BACKUP: PCWSTR = w!("Arem.ClassicMenu.v1");
const REGISTERED_DLL: PCWSTR = w!("Arem.RegisteredDll.v1");
const STARTUP_VALUE: PCWSTR = w!("Arem");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClassicMenuState {
    #[default]
    Unknown,
    Disabled,
    External,
    Owned,
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupStatus {
    Disabled,
    EnabledCurrent(String),
    LegacySameDir(String),
    OtherInstall(String),
    External(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookRegistrationStatus {
    pub shared_handlers: Option<Vec<&'static str>>,
    pub dll_path: Option<String>,
    pub com_registered: bool,
    pub handlers_registered: bool,
    pub folder_handler: bool,
    pub win11_classic_menu: bool,
    pub classic_state: ClassicMenuState,
    pub dll_exists_on_disk: bool,
}

const NILESOFT_CLSID: &str = "{BAE3934B-8A6A-4BFB-81BD-3FC599A1BAF1}";

// Query the merged classes view so per-machine and per-user registrations are
// compared on the same target. Registration does not imply a loaded extension.
fn shared_handlers(
    mut read: impl FnMut(&str) -> Result<Option<String>, WinError>,
) -> Result<Vec<&'static str>, WinError> {
    let mut shared = Vec::new();
    for target in HANDLER_TYPES.into_iter().chain([FOLDER_HANDLER]) {
        let base = format!(r"{target}\shellex\ContextMenuHandlers");
        if !read(&format!(r"{base}\Arem"))?
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(AREM_COM_CLSID))
        {
            continue;
        }
        for name in [" @nilesoft.shell", "@nilesoft.shell", "Nilesoft Shell"] {
            if read(&format!(r"{base}\{name}"))?
                .is_some_and(|s| s.trim().eq_ignore_ascii_case(NILESOFT_CLSID))
            {
                shared.push(target);
                break;
            }
        }
    }
    Ok(shared)
}

pub fn is_win11_classic_menu_enabled() -> bool {
    classic_status(CLASSES).0
}

fn classic_status(root: &str) -> (bool, ClassicMenuState) {
    use ClassicMenuState::*;
    let key = match Key::open(&inproc_key(root, WIN11_CLASSIC_MENU_CLSID), KEY_QUERY_VALUE) {
        Ok(Some(key)) => key,
        Ok(None) => return (false, Disabled),
        Err(_) => return (false, Unknown),
    };
    let Ok(current) = key.read_raw(PCWSTR::null()) else {
        return (false, Unknown);
    };
    let enabled = current.as_ref().is_some_and(RawValue::empty_string);
    let state = match key.backup() {
        Ok(Some(_)) if current == Some(RawValue::classic()) => Owned,
        Ok(Some(_)) => Changed,
        Ok(None) if enabled => External,
        Ok(None) => Disabled,
        Err(_) => Unknown,
    };
    (enabled, state)
}

pub fn set_win11_classic_menu(enabled: bool) -> Result<(), WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    edit_registry(CLASSES, |edit| edit.classic(enabled))?;
    notify_explorer();
    Ok(())
}

/// A Studio snapshot may already be stale. Discarding a record must never
/// restore a value that has since become managed again.
pub fn discard_stale_classic_backup() -> Result<(), WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    edit_registry(CLASSES, |edit| edit.discard_stale_backup())
}

pub fn query_hook_status() -> HookRegistrationStatus {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let com_key = inproc_key(CLASSES, AREM_COM_CLSID);
    let (win11_classic_menu, classic_state) = classic_status(CLASSES);
    let dll = read_existing_string(&com_key, PCWSTR::null()).filter(|path| !path.is_empty());
    let model = read_existing_string(&com_key, w!("ThreadingModel"));
    HookRegistrationStatus {
        shared_handlers: shared_handlers(|path| {
            let Some(key) = Key::open_at(HKEY_CLASSES_ROOT, path, KEY_QUERY_VALUE)? else {
                return Ok(None);
            };
            Ok(key
                .read_string(PCWSTR::null())?
                .map(|s| String::from_utf16_lossy(&s)))
        })
        .ok(),
        dll_path: dll.as_ref().map(|path| String::from_utf16_lossy(path)),
        com_registered: dll.is_some()
            && model.is_some_and(|value| {
                String::from_utf16_lossy(&value).eq_ignore_ascii_case("Apartment")
            }),
        handlers_registered: HANDLER_TYPES.iter().all(|target| {
            default_value(&handler_key(CLASSES, target))
                .is_some_and(|value| value.eq_ignore_ascii_case(AREM_COM_CLSID))
        }),
        folder_handler: default_value(&handler_key(CLASSES, FOLDER_HANDLER))
            .is_some_and(|value| value.eq_ignore_ascii_case(AREM_COM_CLSID)),
        win11_classic_menu,
        classic_state,
        dll_exists_on_disk: dll
            .is_some_and(|path| PathBuf::from(OsString::from_wide(&path)).is_file()),
    }
}

/// The per-user destination Inno Setup will reuse for a silent upgrade.
/// Arem's installer AppId is the same GUID as its shell extension CLSID.
pub fn arem_install_directory() -> Option<PathBuf> {
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{AREM_COM_CLSID}_is1");
    let value = read_existing_string(&key, w!("Inno Setup: App Path"))?;
    let path = PathBuf::from(OsString::from_wide(&value));
    path.is_absolute().then_some(path)
}

/// Compares two Windows paths without requiring either one to exist on disk.
/// Canonicalizes paths on disk (and the longest existing ancestor of planned
/// paths) so Windows junctions and symlinks resolve to the same target. Falls
/// back to `std::path::absolute`, normalizes verbatim prefixes and separators,
/// and folds ASCII case.
pub fn same_windows_path(a: &Path, b: &Path) -> bool {
    normalize_windows_path(a) == normalize_windows_path(b)
}

fn normalize_windows_path(path: &Path) -> String {
    let resolved = resolve_windows_path(path);
    let lowered = resolved
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let stripped = strip_verbatim_text(&lowered);
    let trimmed = stripped.trim_end_matches('\\');
    if trimmed.is_empty() {
        stripped
    } else if trimmed.len() == 2 && trimmed.as_bytes().get(1) == Some(&b':') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_owned()
    }
}

fn resolve_windows_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    let Ok(absolute) = std::path::absolute(path) else {
        return path.to_path_buf();
    };
    // A planned file may not exist yet while its parent directory (possibly a
    // junction or symlink) does. Canonicalize the deepest existing ancestor
    // and append the remaining suffix so sibling paths resolve consistently.
    let mut ancestor = absolute.as_path();
    while let Some(parent) = ancestor.parent() {
        if let Ok(canonical) = std::fs::canonicalize(parent)
            && let Ok(suffix) = absolute.strip_prefix(parent)
        {
            return canonical.join(suffix);
        }
        ancestor = parent;
    }
    absolute
}

fn strip_verbatim_text(text: &str) -> String {
    if text
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        format!(r"\\{}", &text[8..])
    } else if text
        .get(..4)
        .is_some_and(|prefix| prefix == r"\\?\" || prefix == r"\\.\")
    {
        text[4..].to_owned()
    } else {
        text.to_owned()
    }
}

fn startup_command_text(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    strip_verbatim_text(&text)
}

fn startup_command_for(install_dir: &Path) -> Result<String, WinError> {
    let dir = std::path::absolute(install_dir)?;
    let exe = if dir.join("arem-runtime.exe").is_file() {
        dir.join("arem-runtime.exe")
    } else {
        dir.join("arem-app.exe")
    };
    Ok(format!("\"{}\" --runtime", startup_command_text(&exe)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AremStartupKind {
    Runtime,
    App,
}

fn parse_arem_startup_command(command: &str) -> Option<(PathBuf, AremStartupKind)> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (exe, rest) = if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        (&after_quote[..end], &after_quote[end + 1..])
    } else {
        let end = trimmed
            .find(|character: char| character.is_whitespace())
            .unwrap_or(trimmed.len());
        (&trimmed[..end], &trimmed[end..])
    };
    let mut args = rest.split_whitespace();
    if !args
        .next()
        .is_some_and(|arg| arg.eq_ignore_ascii_case("--runtime"))
        || args.next().is_some()
    {
        return None;
    }
    let path = Path::new(exe);
    if !path.is_absolute() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let kind = if name.eq_ignore_ascii_case("arem-runtime.exe") {
        AremStartupKind::Runtime
    } else if name.eq_ignore_ascii_case("arem-app.exe") {
        AremStartupKind::App
    } else {
        return None;
    };
    Some((path.to_path_buf(), kind))
}

fn classify_startup_command(command: &str, install_dir: &Path, has_runtime: bool) -> StartupStatus {
    let Some((exe, kind)) = parse_arem_startup_command(command) else {
        return StartupStatus::External(command.to_owned());
    };
    let same_dir = exe
        .parent()
        .is_some_and(|dir| same_windows_path(dir, install_dir));
    match (same_dir, kind) {
        (true, AremStartupKind::Runtime) => StartupStatus::EnabledCurrent(command.to_owned()),
        (true, AremStartupKind::App) if has_runtime => {
            StartupStatus::LegacySameDir(command.to_owned())
        }
        (true, AremStartupKind::App) => StartupStatus::EnabledCurrent(command.to_owned()),
        (false, _) => StartupStatus::OtherInstall(command.to_owned()),
    }
}

fn read_startup_raw_at(key_path: &str) -> Result<Option<RawValue>, WinError> {
    let Some(key) = Key::open(key_path, KEY_QUERY_VALUE)? else {
        return Ok(None);
    };
    key.read_raw(STARTUP_VALUE)
}

fn startup_status_at(key_path: &str, install_dir: &Path) -> StartupStatus {
    match read_startup_raw_at(key_path) {
        Ok(Some(raw)) => match raw.as_string() {
            Some(value) => {
                let command = value.to_string_lossy();
                let has_runtime = install_dir.join("arem-runtime.exe").is_file();
                classify_startup_command(&command, install_dir, has_runtime)
            }
            None => StartupStatus::External(String::new()),
        },
        _ => StartupStatus::Disabled,
    }
}

pub fn query_startup_status(install_dir: &Path) -> StartupStatus {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    startup_status_at(RUN_KEY, install_dir)
}

fn set_startup_enabled_at(
    key_path: &str,
    install_dir: &Path,
    enabled: bool,
) -> Result<(), WinError> {
    let current = read_startup_raw_at(key_path)?;
    let current_command = match current {
        Some(raw) => match raw.as_string() {
            Some(value) => Some(value.to_string_lossy().into_owned()),
            None => {
                return Err(WinError::Unavailable(
                    "the startup entry belongs to another program",
                ));
            }
        },
        None => None,
    };
    if let Some(command) = current_command.as_deref()
        && parse_arem_startup_command(command).is_none()
    {
        return Err(WinError::Unavailable(
            "the startup entry belongs to another program",
        ));
    }
    if enabled {
        let command = startup_command_for(install_dir)?;
        let (key, _) = Key::create(key_path, KEY_READ | KEY_SET_VALUE)?;
        key.set_string(STARTUP_VALUE, &wide(command)?)?;
    } else if current_command.is_some()
        && let Some(key) = Key::open(key_path, KEY_QUERY_VALUE | KEY_SET_VALUE)?
    {
        key.delete_value(STARTUP_VALUE)?;
    }
    Ok(())
}

pub fn set_startup_enabled(install_dir: &Path, enabled: bool) -> Result<(), WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    set_startup_enabled_at(RUN_KEY, install_dir, enabled)
}

fn remove_arem_startup_at(key_path: &str) -> Result<bool, WinError> {
    let Some(raw) = read_startup_raw_at(key_path)? else {
        return Ok(false);
    };
    let Some(value) = raw.as_string() else {
        return Ok(false);
    };
    let command = value.to_string_lossy();
    if parse_arem_startup_command(&command).is_none() {
        return Ok(false);
    }
    let Some(key) = Key::open(key_path, KEY_QUERY_VALUE | KEY_SET_VALUE)? else {
        return Ok(false);
    };
    key.delete_value(STARTUP_VALUE)?;
    Ok(true)
}

pub fn remove_arem_startup() -> Result<bool, WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    remove_arem_startup_at(RUN_KEY)
}

pub fn register_hook_dll(dll_path: &Path) -> Result<(), WinError> {
    let dll_path = std::path::absolute(dll_path)?;
    let dll = wide(&dll_path)?;
    if !std::fs::metadata(&dll_path)?.is_file() {
        return Err(WinError::InvalidInput(
            "the shell extension path must be a file",
        ));
    }

    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    edit_registry(CLASSES, |edit| edit.register(&dll))?;
    notify_explorer();
    Ok(())
}

pub fn unregister_hook_dll() -> Result<(), WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let result = unregister(CLASSES);
    notify_explorer();
    result
}

pub fn set_folder_handler(enabled: bool) -> Result<(), WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    edit_registry(CLASSES, |edit| edit.folder_handler(enabled))?;
    notify_explorer();
    Ok(())
}

fn unregister(root: &str) -> Result<(), WinError> {
    edit_registry(root, |edit| edit.unregister_hook())?;
    // A damaged backup must not prevent removal of the hook.
    edit_registry(root, |edit| edit.classic(false))
}

/// Returns the resulting visibility of hidden files.
pub fn toggle_hidden_files() -> Result<bool, WinError> {
    toggle_explorer_setting(w!("Hidden"), 1, 2)
}

/// Returns the resulting visibility of file extensions.
pub fn toggle_file_extensions() -> Result<bool, WinError> {
    toggle_explorer_setting(w!("HideFileExt"), 0, 1)
}

fn toggle_explorer_setting(name: PCWSTR, visible: u32, hidden: u32) -> Result<bool, WinError> {
    let _edit = REGISTRY_EDITS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (key, _) = Key::create(EXPLORER_ADVANCED, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let mut current = hidden;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            key.0,
            PCWSTR::null(),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut current).cast()),
            Some(&mut size),
        )
    };
    if absent(status) {
        current = hidden;
    } else {
        status.ok()?;
    }
    let show = current != visible;
    let value = if show { visible } else { hidden };
    unsafe { RegSetValueExW(key.0, name, None, REG_DWORD, Some(&value.to_le_bytes())) }.ok()?;
    notify_explorer();
    Ok(show)
}

pub fn restart_explorer() -> Result<(), WinError> {
    let shell = unsafe { GetShellWindow() };
    if shell.0.is_null() {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or(WinError::Unavailable(
                "could not locate the Windows installation",
            ))?;
        Command::new(root.join("explorer.exe")).spawn()?;
        return Ok(());
    }

    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(shell, Some(&mut pid)) } == 0 || pid == std::process::id()
    {
        return Err(WinError::Unavailable(
            "could not identify a separate Explorer shell process",
        ));
    }
    let process = unsafe {
        take_handle(OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )?)
    };
    let mut image = vec![0u16; 32_768];
    let mut len = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            raw_handle(&process),
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut len,
        )
    }?;
    let path = PathBuf::from(OsString::from_wide(&image[..len as usize]));
    if !path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
    {
        return Err(WinError::Unavailable("the desktop shell is not Explorer"));
    }

    unsafe { TerminateProcess(raw_handle(&process), 0) }?;
    match unsafe { WaitForSingleObject(raw_handle(&process), 5_000) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Explorer did not exit").into());
        }
        _ => return Err(Error::from_thread().into()),
    }
    if unsafe { GetShellWindow() }.0.is_null() {
        Command::new(path).spawn()?;
    }
    Ok(())
}

fn notify_explorer() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn clsid_key(root: &str, clsid: &str) -> String {
    format!(r"{root}\CLSID\{clsid}")
}

fn inproc_key(root: &str, clsid: &str) -> String {
    format!(r"{}\InprocServer32", clsid_key(root, clsid))
}

fn handler_key(root: &str, target: &str) -> String {
    format!(r"{root}\{target}\shellex\ContextMenuHandlers\Arem")
}

fn read_existing_string(path: &str, name: PCWSTR) -> Option<Vec<u16>> {
    Key::open(path, KEY_QUERY_VALUE)
        .ok()??
        .read_string(name)
        .ok()
        .flatten()
}

fn default_value(path: &str) -> Option<String> {
    read_existing_string(path, PCWSTR::null()).map(|value| String::from_utf16_lossy(&value))
}

fn absent(status: WIN32_ERROR) -> bool {
    matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

// A marker lives on the same key as its value, so deleting and recreating the
// key cannot leave a detached backup that would later claim the new value.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RawValue {
    kind: u32,
    bytes: Vec<u8>,
}

impl RawValue {
    fn classic() -> Self {
        Self {
            kind: REG_SZ.0,
            bytes: vec![0, 0],
        }
    }

    fn empty_string(&self) -> bool {
        self.kind == REG_SZ.0 && self.bytes.iter().all(|b| *b == 0)
    }

    // RegSetValueExW can add a missing string terminator. Don't take
    // ownership of malformed strings whose raw bytes may not round-trip.
    fn restorable(&self) -> bool {
        let suffix: &[u8] = match REG_VALUE_TYPE(self.kind) {
            REG_SZ | REG_EXPAND_SZ => &[0, 0],
            REG_MULTI_SZ => &[0, 0, 0, 0],
            _ => return true,
        };
        self.bytes.len().is_multiple_of(2) && self.bytes.ends_with(suffix)
    }

    // For ownership checks, do not expand REG_EXPAND_SZ, normalize a
    // missing terminator, or ignore data following an embedded NUL.
    fn as_string(&self) -> Option<OsString> {
        let (pairs, remainder) = self.bytes.as_chunks::<2>();
        if self.kind != REG_SZ.0 || !remainder.is_empty() {
            return None;
        }
        let units: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        let units = units.strip_suffix(&[0])?;
        (!units.contains(&0)).then(|| OsString::from_wide(units))
    }

    fn matches(&self, expected: &str) -> bool {
        self.as_string().is_some_and(|s| s == expected)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassicBackup {
    created_class: bool,
    created_key: bool,
    // Missing field is corrupt, explicit null means the value was absent.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    original: Option<RawValue>,
}

// The backup and the value it protects must commit together, including
// across Studio and regsvr32 processes. Closing an uncommitted transaction
// rolls it back. Never retry a failed transaction with non-transactional writes.
struct RegistryEdit<'a> {
    root: &'a str,
    transaction: std::os::windows::io::OwnedHandle,
}

fn edit_registry(
    root: &str,
    edit: impl FnOnce(&RegistryEdit<'_>) -> Result<(), WinError>,
) -> Result<(), WinError> {
    let transaction = unsafe {
        take_handle(CreateTransaction(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            PCWSTR::null(),
        )?)
    };
    let scope = RegistryEdit { root, transaction };
    edit(&scope)?;
    unsafe { CommitTransaction(raw_handle(&scope.transaction)) }?;
    Ok(())
}

impl RegistryEdit<'_> {
    fn create(&self, path: &str) -> Result<(Key, bool), WinError> {
        let path = wide(path)?;
        let mut key = HKEY::default();
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        unsafe {
            RegCreateKeyTransactedW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
                None,
                &mut key,
                Some(&mut disposition),
                raw_handle(&self.transaction),
                None,
            )
        }
        .ok()?;
        Ok((Key(key), disposition == REG_CREATED_NEW_KEY))
    }

    fn open(&self, path: &str) -> Result<Option<Key>, WinError> {
        let path = wide(path)?;
        let mut key = HKEY::default();
        let status = unsafe {
            RegOpenKeyTransactedW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
                &mut key,
                raw_handle(&self.transaction),
                None,
            )
        };
        if absent(status) {
            return Ok(None);
        }
        status.ok()?;
        Ok(Some(Key(key)))
    }

    fn prune(&self, path: &str) -> Result<(), WinError> {
        let Some(key) = self.open(path)? else {
            return Ok(());
        };
        let (mut subkeys, mut values) = (0, 0);
        unsafe {
            RegQueryInfoKeyW(
                key.0,
                None,
                None,
                None,
                Some(&mut subkeys),
                None,
                None,
                Some(&mut values),
                None,
                None,
                None,
                None,
            )
        }
        .ok()?;
        if subkeys == 0 && values == 0 {
            drop(key);
            let path = wide(path)?;
            unsafe {
                RegDeleteKeyTransactedW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    KEY_WOW64_64KEY.0,
                    None,
                    raw_handle(&self.transaction),
                    None,
                )
            }
            .ok()?;
        }
        Ok(())
    }

    fn classic(&self, enabled: bool) -> Result<(), WinError> {
        let class = clsid_key(self.root, WIN11_CLASSIC_MENU_CLSID);
        let path = inproc_key(self.root, WIN11_CLASSIC_MENU_CLSID);
        let name = PCWSTR::null();
        if enabled {
            let (_, created_class) = self.create(&class)?;
            let (key, created_key) = self.create(&path)?;
            let original = key.read_raw(name)?;
            if key.backup()?.is_some() {
                if original != Some(RawValue::classic()) {
                    return Err(WinError::Unavailable(
                        "classic menu setting changed outside Arem",
                    ));
                }
                return Ok(());
            }
            if original.as_ref().is_some_and(RawValue::empty_string) {
                return Ok(());
            }
            if original.as_ref().is_some_and(|v| !v.restorable()) {
                return Err(WinError::InvalidInput(
                    "cannot safely restore the current menu value",
                ));
            }
            let backup = ClassicBackup {
                created_class,
                created_key,
                original,
            };
            let data = serde_json::to_vec(&backup).map_err(io::Error::other)?;
            key.set_raw(CLASSIC_BACKUP, REG_BINARY, &data)?;
            let desired = RawValue::classic();
            return key.set_raw(name, REG_SZ, &desired.bytes);
        }

        let Some(key) = self.open(&path)? else {
            return Ok(());
        };
        let Some(backup) = key.backup()? else {
            // This includes classic mode enabled by older versions of Arem.
            return Ok(());
        };
        let unchanged = key.read_raw(name)? == Some(RawValue::classic());
        if unchanged {
            if let Some(original) = &backup.original {
                key.set_raw(name, REG_VALUE_TYPE(original.kind), &original.bytes)?;
            } else {
                key.delete_value(name)?;
            }
            if key.read_raw(name)? != backup.original {
                return Err(WinError::Unavailable(
                    "could not verify the restored menu value",
                ));
            }
        }
        key.delete_value(CLASSIC_BACKUP)?;
        drop(key);
        if unchanged && backup.created_key {
            self.prune(&path)?;
            if backup.created_class {
                self.prune(&class)?;
            }
        }
        Ok(())
    }

    fn discard_stale_backup(&self) -> Result<(), WinError> {
        if let Some(key) = self.open(&inproc_key(self.root, WIN11_CLASSIC_MENU_CLSID))?
            && key.backup()?.is_some()
            && key.read_raw(PCWSTR::null())? != Some(RawValue::classic())
        {
            key.delete_value(CLASSIC_BACKUP)?;
        }
        Ok(())
    }

    fn register(&self, dll: &[u16]) -> Result<(), WinError> {
        let (key, _) = self.create(&inproc_key(self.root, AREM_COM_CLSID))?;
        if key.read_raw(PCWSTR::null())?.is_some() && !key.owns_com_server()?
            || key
                .read_raw(w!("ThreadingModel"))?
                .is_some_and(|v| !v.matches("Apartment"))
        {
            return Err(WinError::Unavailable(
                "another COM server uses the Arem CLSID",
            ));
        }
        key.set_string(w!("ThreadingModel"), &wide("Apartment")?)?;
        key.set_string(PCWSTR::null(), dll)?;
        key.set_string(REGISTERED_DLL, dll)?;
        for target in HANDLER_TYPES {
            self.add_handler(target)?;
        }
        Ok(())
    }

    fn add_handler(&self, target: &str) -> Result<(), WinError> {
        let (key, _) = self.create(&handler_key(self.root, target))?;
        if key
            .read_raw(PCWSTR::null())?
            .is_some_and(|v| !v.matches(AREM_COM_CLSID))
        {
            return Err(WinError::Unavailable(
                "another extension uses an Arem handler key",
            ));
        }
        key.set_string(PCWSTR::null(), &wide(AREM_COM_CLSID)?)
    }

    fn remove_handler(&self, target: &str) -> Result<bool, WinError> {
        let path = handler_key(self.root, target);
        if let Some(key) = self.open(&path)?
            && key
                .read_raw(PCWSTR::null())?
                .is_some_and(|v| v.matches(AREM_COM_CLSID))
        {
            key.delete_value(PCWSTR::null())?;
            drop(key);
            self.prune(&path)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn folder_handler(&self, enabled: bool) -> Result<(), WinError> {
        if !enabled {
            return self.remove_handler(FOLDER_HANDLER).map(|_| ());
        }
        if let Some(key) = self.open(&inproc_key(self.root, AREM_COM_CLSID))?
            && key.owns_com_server()?
        {
            return self.add_handler(FOLDER_HANDLER);
        }
        Err(WinError::Unavailable("Register the Arem hook first"))
    }

    fn unregister_hook(&self) -> Result<(), WinError> {
        for target in HANDLER_TYPES.into_iter().chain([FOLDER_HANDLER]) {
            self.remove_handler(target)?;
        }
        let path = inproc_key(self.root, AREM_COM_CLSID);
        if let Some(key) = self.open(&path)? {
            let owned = key.owns_com_server()?;
            if owned {
                key.delete_value(PCWSTR::null())?;
                if key
                    .read_raw(w!("ThreadingModel"))?
                    .is_some_and(|v| v.matches("Apartment"))
                {
                    key.delete_value(w!("ThreadingModel"))?;
                }
            }
            if key
                .read_raw(REGISTERED_DLL)?
                .is_some_and(|v| v.as_string().is_some())
            {
                key.delete_value(REGISTERED_DLL)?;
            }
            if owned {
                drop(key);
                self.prune(&path)?;
                self.prune(&clsid_key(self.root, AREM_COM_CLSID))?;
            }
        }
        Ok(())
    }
}

struct Key(HKEY);

impl Key {
    fn open(path: &str, access: REG_SAM_FLAGS) -> Result<Option<Self>, WinError> {
        Self::open_at(HKEY_CURRENT_USER, path, access)
    }

    fn open_at(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Result<Option<Self>, WinError> {
        let path = wide(path)?;
        let mut key = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(path.as_ptr()),
                None,
                access | KEY_WOW64_64KEY,
                &mut key,
            )
        };
        if absent(status) {
            return Ok(None);
        }
        status.ok()?;
        Ok(Some(Self(key)))
    }

    fn create(path: &str, access: REG_SAM_FLAGS) -> Result<(Self, bool), WinError> {
        let path = wide(path)?;
        let mut key = HKEY::default();
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access | KEY_WOW64_64KEY,
                None,
                &mut key,
                Some(&mut disposition),
            )
        }
        .ok()?;
        Ok((Self(key), disposition == REG_CREATED_NEW_KEY))
    }

    fn read_raw(&self, name: PCWSTR) -> Result<Option<RawValue>, WinError> {
        let mut bytes = vec![0u8; 256];
        loop {
            let mut len = bytes.len() as u32;
            let mut kind = REG_VALUE_TYPE::default();
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    name,
                    None,
                    Some(&mut kind),
                    Some(bytes.as_mut_ptr()),
                    Some(&mut len),
                )
            };
            if absent(status) {
                return Ok(None);
            }
            if status == ERROR_MORE_DATA && len as usize > bytes.len() && len <= 4 * 1024 * 1024 {
                bytes.resize(len as usize, 0);
                continue;
            }
            status.ok()?;
            bytes.truncate(len as usize);
            return Ok(Some(RawValue {
                kind: kind.0,
                bytes,
            }));
        }
    }

    fn backup(&self) -> Result<Option<ClassicBackup>, WinError> {
        let Some(value) = self.read_raw(CLASSIC_BACKUP)? else {
            return Ok(None);
        };
        if value.kind == REG_BINARY.0
            && let Ok(backup) = serde_json::from_slice::<ClassicBackup>(&value.bytes)
            && (!backup.created_class || backup.created_key)
            && (!backup.created_key || backup.original.is_none())
            && backup
                .original
                .as_ref()
                .is_none_or(|v| v.restorable() && !v.empty_string())
        {
            return Ok(Some(backup));
        }
        Err(WinError::InvalidInput("invalid Arem classic menu backup"))
    }

    fn set_raw(&self, name: PCWSTR, kind: REG_VALUE_TYPE, bytes: &[u8]) -> Result<(), WinError> {
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(WinError::InvalidInput("registry backup too large"));
        }
        unsafe { RegSetValueExW(self.0, name, None, kind, Some(bytes)) }.ok()?;
        Ok(())
    }

    fn delete_value(&self, name: PCWSTR) -> Result<(), WinError> {
        let status = unsafe { RegDeleteValueW(self.0, name) };
        if !absent(status) {
            status.ok()?;
        }
        Ok(())
    }

    fn owns_com_server(&self) -> Result<bool, WinError> {
        let Some(current) = self.read_raw(PCWSTR::null())? else {
            return Ok(false);
        };
        let Some(path) = current.as_string() else {
            return Ok(false);
        };
        if let Some(expected) = self.read_raw(REGISTERED_DLL)?
            && current == expected
            && expected.as_string().is_some()
        {
            return Ok(true);
        }
        // Legacy and partially cleaned Arem installs may lack or mismatch the
        // marker while still pointing at Arem's uniquely named shell extension.
        Ok(Path::new(&path)
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("arem_hook.dll")))
    }

    fn read_string(&self, name: PCWSTR) -> Result<Option<Vec<u16>>, WinError> {
        let mut value = vec![0u16; 256];
        loop {
            let mut bytes = (value.len() * size_of::<u16>()) as u32;
            let status = unsafe {
                RegGetValueW(
                    self.0,
                    PCWSTR::null(),
                    name,
                    RRF_RT_REG_SZ,
                    None,
                    Some(value.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            if absent(status) {
                return Ok(None);
            }
            let units = (bytes as usize).div_ceil(size_of::<u16>());
            if status == ERROR_MORE_DATA && units > value.len() && units <= 32_768 {
                value.resize(units, 0);
                continue;
            }
            status.ok()?;
            value.truncate(units);
            if let Some(terminator) = value.iter().position(|unit| *unit == 0) {
                value.truncate(terminator);
            }
            return Ok(Some(value));
        }
    }

    fn set_string(&self, name: PCWSTR, value: &[u16]) -> Result<(), WinError> {
        let bytes =
            unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), size_of_val(value)) };
        unsafe { RegSetValueExW(self.0, name, None, REG_SZ, Some(bytes)) }.ok()?;
        Ok(())
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_shared_registrations_by_clsid_and_target() {
        let shared = shared_handlers(|path| {
            Ok(match path.rsplit_once('\\').unwrap().1 {
                "Arem" if !path.starts_with("Drive") => Some(AREM_COM_CLSID.into()),
                " @nilesoft.shell"
                    if path.starts_with("Directory") || path.starts_with("Drive") =>
                {
                    Some(NILESOFT_CLSID.to_lowercase())
                }
                "@nilesoft.shell" if path.starts_with('*') => Some(NILESOFT_CLSID.into()),
                _ => Some("different-handler".into()),
            })
        })
        .unwrap();
        assert_eq!(shared, ["*", "Directory", r"Directory\Background"]);
        assert!(shared_handlers(|_| Ok(None)).unwrap().is_empty());
        assert!(shared_handlers(|_| Err(WinError::Unavailable("query failed"))).is_err());
    }
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Sandbox(String);

    impl Sandbox {
        fn new() -> Self {
            static INDEX: AtomicUsize = AtomicUsize::new(0);
            let root = format!(
                r"Software\Arem-Registry-Test-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                INDEX.fetch_add(1, Ordering::Relaxed)
            );
            assert!(Key::create(&root, KEY_READ).unwrap().1);
            Self(root)
        }

        fn classic(&self, enabled: bool) {
            edit_registry(&self.0, |edit| edit.classic(enabled)).unwrap();
        }

        fn menu_key(&self) -> Key {
            Key::create(
                &inproc_key(&self.0, WIN11_CLASSIC_MENU_CLSID),
                KEY_READ | KEY_SET_VALUE,
            )
            .unwrap()
            .0
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            use windows::Win32::System::Registry::RegDeleteTreeW;
            let path = wide(&self.0).unwrap();
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) }
                .ok()
                .unwrap();
        }
    }

    #[test]
    fn uninstall_restores_only_created_classic_keys() {
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        let class = clsid_key(root, WIN11_CLASSIC_MENU_CLSID);
        sandbox.classic(true);
        sandbox.classic(true);
        assert_eq!(classic_status(root), (true, ClassicMenuState::Owned));
        edit_registry(root, |edit| edit.register(&wide(r"C:\Arem\arem_hook.dll")?)).unwrap();
        unregister(root).unwrap();
        unregister(root).unwrap();
        assert!(Key::open(&class, KEY_READ).unwrap().is_none());
        assert!(
            Key::open(&clsid_key(root, AREM_COM_CLSID), KEY_READ)
                .unwrap()
                .is_none()
        );
        for target in HANDLER_TYPES {
            assert!(
                Key::open(&handler_key(root, target), KEY_READ)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn folder_handler_is_optional_reversible_and_respects_foreign_values() -> Result<(), WinError> {
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        let folder = handler_key(root, FOLDER_HANDLER);
        let toggle = |enabled| edit_registry(root, |edit| edit.folder_handler(enabled));
        assert!(toggle(true).is_err());
        edit_registry(root, |edit| edit.register(&wide(r"C:\Arem\arem_hook.dll")?))?;
        assert!(default_value(&folder).is_none());
        toggle(true)?;
        toggle(true)?;
        assert_eq!(default_value(&folder).as_deref(), Some(AREM_COM_CLSID));
        toggle(false)?;
        assert!(default_value(&folder).is_none());
        assert_eq!(
            default_value(&handler_key(root, "Directory")).as_deref(),
            Some(AREM_COM_CLSID)
        );
        toggle(true)?;
        unregister(root)?;
        assert!(default_value(&folder).is_none());
        edit_registry(root, |edit| edit.register(&wide(r"C:\Arem\arem_hook.dll")?))?;
        Key::create(&folder, KEY_SET_VALUE)?
            .0
            .set_string(PCWSTR::null(), &wide("other")?)?;
        assert!(toggle(true).is_err());
        toggle(false)?;
        unregister(root)?;
        assert_eq!(default_value(&folder).as_deref(), Some("other"));
        Ok(())
    }

    #[test]
    fn reinstall_uses_fresh_backup_and_keeps_coexisting_extensions() -> Result<(), WinError> {
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        let menu = sandbox.menu_key();
        let name = PCWSTR::null();
        menu.set_string(name, &wide("before first install")?)?;

        let com = inproc_key(root, AREM_COM_CLSID);
        let directory = handler_key(root, "Directory");
        let sibling = format!(r"{root}\Directory\shellex\ContextMenuHandlers\Other");
        let child = format!(r"{directory}\OtherData");
        let other_id = "{9A6A7BFA-A066-4DEC-96AE-DC140F417B39}";
        Key::create(&sibling, KEY_SET_VALUE)?
            .0
            .set_string(name, &wide(other_id)?)?;

        let external = RawValue {
            kind: REG_BINARY.0,
            bytes: vec![0, 1, 255],
        };
        for (cycle, dll) in [r"C:\First\arem_hook.dll", r"D:\新位置 Arem\arem_hook.dll"]
            .into_iter()
            .enumerate()
        {
            edit_registry(root, |edit| edit.register(&wide(dll)?))?;
            assert_eq!(default_value(&com).as_deref(), Some(dll));
            for target in HANDLER_TYPES {
                assert_eq!(
                    default_value(&handler_key(root, target)).as_deref(),
                    Some(AREM_COM_CLSID)
                );
            }
            assert_eq!(default_value(&sibling).as_deref(), Some(other_id));
            sandbox.classic(true);
            assert_eq!(classic_status(root), (true, ClassicMenuState::Owned));
            if cycle == 0 {
                // Another extension updates the menu and adds data while Arem is active.
                menu.set_raw(name, REG_BINARY, &external.bytes)?;
                Key::create(&child, KEY_SET_VALUE)?
                    .0
                    .set_string(name, &wide("keep")?)?;
                Key::open(&com, KEY_SET_VALUE)?.unwrap().set_raw(
                    w!("OtherValue"),
                    REG_BINARY,
                    &[7],
                )?;
            } else {
                // A reinstall must snapshot the replacement, not revive the first backup.
                assert_eq!(menu.backup()?.unwrap().original.as_ref(), Some(&external));
            }

            unregister(root)?;
            assert_eq!(menu.read_raw(name)?.as_ref(), Some(&external));
            assert!(menu.backup()?.is_none());
            let server = Key::open(&com, KEY_READ)?.unwrap();
            for value in [name, REGISTERED_DLL, w!("ThreadingModel")] {
                assert!(server.read_raw(value)?.is_none());
            }
            assert_eq!(server.read_raw(w!("OtherValue"))?.unwrap().bytes, [7]);
            assert!(
                Key::open(&directory, KEY_READ)?
                    .unwrap()
                    .read_raw(name)?
                    .is_none()
            );
            assert_eq!(default_value(&child).as_deref(), Some("keep"));
            assert_eq!(default_value(&sibling).as_deref(), Some(other_id));
            for target in HANDLER_TYPES.into_iter().filter(|t| *t != "Directory") {
                assert!(Key::open(&handler_key(root, target), KEY_READ)?.is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn existing_or_legacy_classic_mode_is_never_claimed() {
        let sandbox = Sandbox::new();
        let key = sandbox.menu_key();
        for data in [&[0, 0][..], &[]] {
            key.set_raw(PCWSTR::null(), REG_SZ, data).unwrap();
            sandbox.classic(true);
            assert_eq!(
                classic_status(&sandbox.0),
                (true, ClassicMenuState::External)
            );
            assert!(key.backup().unwrap().is_none());
            sandbox.classic(false);
            unregister(&sandbox.0).unwrap();
            assert_eq!(key.read_raw(PCWSTR::null()).unwrap().unwrap().bytes, data);
        }
    }

    #[test]
    fn malformed_registry_strings_are_not_safe_to_replace() {
        for (kind, bytes) in [
            (REG_SZ, vec![65, 0, 0, 0, 66, 0]),
            (REG_EXPAND_SZ, vec![65, 0, 0]),
            (REG_MULTI_SZ, vec![65, 0, 0, 0]),
        ] {
            assert!(
                !RawValue {
                    kind: kind.0,
                    bytes
                }
                .restorable()
            );
        }
    }

    #[test]
    fn disable_preserves_preexisting_empty_keys_and_exact_raw_values() {
        let sandbox = Sandbox::new();
        let key = sandbox.menu_key();
        sandbox.classic(true);
        sandbox.classic(false);
        assert!(key.read_raw(PCWSTR::null()).unwrap().is_none());
        assert!(key.backup().unwrap().is_none());
        for (kind, bytes) in [
            (REG_SZ, vec![65, 0, 0, 0, 66, 0, 0, 0]),
            (REG_BINARY, vec![255; 512]),
        ] {
            key.set_raw(PCWSTR::null(), kind, &bytes).unwrap();
            let initial = key.read_raw(PCWSTR::null()).unwrap();
            assert_eq!(
                initial,
                Some(RawValue {
                    kind: kind.0,
                    bytes
                })
            );
            sandbox.classic(true);
            sandbox.classic(true);
            sandbox.classic(false);
            sandbox.classic(false);
            assert_eq!(key.read_raw(PCWSTR::null()).unwrap(), initial);
            assert!(key.backup().unwrap().is_none());
        }
    }

    #[test]
    fn uninstall_keeps_other_values_and_children_on_created_keys() {
        let sandbox = Sandbox::new();
        sandbox.classic(true);
        let key = sandbox.menu_key();
        key.set_raw(w!("Other"), REG_BINARY, &[1, 2]).unwrap();
        let child = format!(
            r"{}\ThirdParty",
            inproc_key(&sandbox.0, WIN11_CLASSIC_MENU_CLSID)
        );
        Key::create(&child, KEY_READ).unwrap();
        unregister(&sandbox.0).unwrap();
        assert!(key.read_raw(PCWSTR::null()).unwrap().is_none());
        assert_eq!(key.read_raw(w!("Other")).unwrap().unwrap().bytes, [1, 2]);
        assert!(Key::open(&child, KEY_READ).unwrap().is_some());
    }

    #[test]
    fn overwritten_or_deleted_value_invalidates_backup() {
        let sandbox = Sandbox::new();
        let key = sandbox.menu_key();
        let name = PCWSTR::null();
        for deleted in [false, true] {
            key.set_string(name, &wide("previous").unwrap()).unwrap();
            sandbox.classic(true);
            edit_registry(&sandbox.0, |edit| edit.discard_stale_backup()).unwrap();
            assert_eq!(classic_status(&sandbox.0), (true, ClassicMenuState::Owned));
            if deleted {
                key.delete_value(name).unwrap();
            } else {
                key.set_raw(name, REG_BINARY, &[0, 0]).unwrap();
            }
            let current = key.read_raw(name).unwrap();
            assert_eq!(
                classic_status(&sandbox.0),
                (false, ClassicMenuState::Changed)
            );
            assert!(edit_registry(&sandbox.0, |edit| edit.classic(true)).is_err());
            if deleted {
                edit_registry(&sandbox.0, |edit| edit.discard_stale_backup()).unwrap();
            } else {
                unregister(&sandbox.0).unwrap();
            }
            assert_eq!(key.read_raw(name).unwrap(), current);
            assert!(key.backup().unwrap().is_none());
            key.set_string(name, &[0]).unwrap();
            unregister(&sandbox.0).unwrap();
            assert_eq!(
                classic_status(&sandbox.0),
                (true, ClassicMenuState::External)
            );
        }
    }

    #[test]
    fn corrupt_backup_is_preserved_without_blocking_hook_removal() {
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        edit_registry(root, |edit| edit.register(&wide(r"C:\Arem\arem_hook.dll")?)).unwrap();
        let key = sandbox.menu_key();
        let invalid = br#"{"created_key":true,"created_class":true}"#;
        key.set_raw(CLASSIC_BACKUP, REG_BINARY, invalid).unwrap();
        key.set_string(PCWSTR::null(), &[0]).unwrap();
        assert_eq!(classic_status(root), (true, ClassicMenuState::Unknown));
        assert!(edit_registry(root, |edit| edit.classic(true)).is_err());
        assert!(unregister(root).is_err());
        assert_eq!(
            key.read_raw(CLASSIC_BACKUP).unwrap().unwrap().bytes,
            invalid
        );
        assert_eq!(
            key.read_raw(PCWSTR::null()).unwrap(),
            Some(RawValue::classic())
        );
        assert!(
            Key::open(&inproc_key(root, AREM_COM_CLSID), KEY_READ)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn failed_edits_roll_back_including_the_marker() {
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        assert!(
            edit_registry(root, |edit| {
                edit.classic(true)?;
                Err(WinError::Unavailable("injected abort"))
            })
            .is_err()
        );
        assert!(
            Key::open(&clsid_key(root, WIN11_CLASSIC_MENU_CLSID), KEY_READ)
                .unwrap()
                .is_none()
        );
        sandbox.classic(true);
        assert!(
            edit_registry(root, |edit| {
                edit.classic(false)?;
                Err(WinError::Unavailable("injected abort"))
            })
            .is_err()
        );
        assert_eq!(classic_status(root), (true, ClassicMenuState::Owned));
        sandbox.classic(false);
    }

    #[test]
    fn hook_conflicts_rollback_and_third_party_replacements_survive() {
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        let register =
            || edit_registry(root, |edit| edit.register(&wide(r"C:\Arem\arem_hook.dll")?));
        let name = PCWSTR::null();
        let path = inproc_key(root, AREM_COM_CLSID);
        let handler = Key::create(
            &handler_key(root, HANDLER_TYPES[4]),
            KEY_READ | KEY_SET_VALUE,
        )
        .unwrap()
        .0;
        handler.set_raw(name, REG_DWORD, &[1, 0, 0, 0]).unwrap();
        assert!(register().is_err());
        assert!(Key::open(&path, KEY_READ).unwrap().is_none());
        handler.delete_value(name).unwrap();
        register().unwrap();
        register().unwrap();
        let key = Key::open(&path, KEY_READ | KEY_SET_VALUE).unwrap().unwrap();
        key.set_string(name, &wide(r"C:\Other\third_party.dll").unwrap())
            .unwrap();
        handler.set_raw(name, REG_DWORD, &[1, 0, 0, 0]).unwrap();
        assert!(register().is_err());
        unregister(root).unwrap();
        unregister(root).unwrap();
        assert_eq!(handler.read_raw(name).unwrap().unwrap().kind, REG_DWORD.0);
        assert!(
            key.read_raw(name)
                .unwrap()
                .unwrap()
                .matches(r"C:\Other\third_party.dll")
        );
    }

    fn write_legacy_com_registration(root: &str, default_dll: &str, marker: Option<&str>) {
        let key = Key::create(&inproc_key(root, AREM_COM_CLSID), KEY_READ | KEY_SET_VALUE)
            .unwrap()
            .0;
        key.set_string(PCWSTR::null(), &wide(default_dll).unwrap())
            .unwrap();
        if let Some(marker) = marker {
            key.set_string(REGISTERED_DLL, &wide(marker).unwrap())
                .unwrap();
        }
    }

    #[test]
    fn legacy_partial_and_mismatched_arem_dll_registrations_are_owned() {
        for (default_dll, marker) in [
            (r"C:\Legacy\arem_hook.dll", None),
            (r"C:\Partial\arem_hook.dll", None),
            (r"C:\Current\arem_hook.dll", Some(r"C:\Other\arem_hook.dll")),
        ] {
            let sandbox = Sandbox::new();
            let root = &sandbox.0;
            write_legacy_com_registration(root, default_dll, marker);
            unregister(root).unwrap();
            assert!(
                Key::open(&clsid_key(root, AREM_COM_CLSID), KEY_READ)
                    .unwrap()
                    .is_none(),
                "default={default_dll} marker={marker:?}"
            );
        }
    }

    #[test]
    fn legacy_partial_and_mismatched_arem_dll_registrations_can_be_replaced() -> Result<(), WinError>
    {
        for (default_dll, marker) in [
            (r"C:\Legacy\arem_hook.dll", None),
            (r"C:\Partial\arem_hook.dll", None),
            (r"C:\Current\arem_hook.dll", Some(r"C:\Other\arem_hook.dll")),
        ] {
            let sandbox = Sandbox::new();
            let root = &sandbox.0;
            write_legacy_com_registration(root, default_dll, marker);
            let replacement = r"C:\Replacement\arem_hook.dll";
            edit_registry(root, |edit| edit.register(&wide(replacement)?))?;
            let server = Key::open(&inproc_key(root, AREM_COM_CLSID), KEY_READ)?.unwrap();
            assert!(
                server
                    .read_raw(PCWSTR::null())?
                    .unwrap()
                    .matches(replacement)
            );
            assert!(
                server
                    .read_raw(REGISTERED_DLL)?
                    .unwrap()
                    .matches(replacement)
            );
            for target in HANDLER_TYPES {
                assert_eq!(
                    default_value(&handler_key(root, target)).as_deref(),
                    Some(AREM_COM_CLSID)
                );
            }
            unregister(root)?;
            assert!(Key::open(&clsid_key(root, AREM_COM_CLSID), KEY_READ)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn windows_path_equality_normalizes_case_separators_and_verbatim_prefixes() {
        assert!(same_windows_path(
            Path::new(r"C:\Arem\arem_hook.dll"),
            Path::new(r"c:/arem/AREM_HOOK.DLL")
        ));
        assert!(same_windows_path(
            Path::new(r"\\?\C:\Arem\arem_hook.dll"),
            Path::new(r"C:\Arem\arem_hook.dll")
        ));
        assert!(same_windows_path(
            Path::new(r"\\?\UNC\Server\Share\arem_hook.dll"),
            Path::new(r"\\server\share\AREM_HOOK.DLL")
        ));
        assert!(same_windows_path(
            Path::new(r"C:\Arem\"),
            Path::new(r"C:\Arem")
        ));
        assert!(!same_windows_path(
            Path::new(r"C:\Arem\arem_hook.dll"),
            Path::new(r"D:\Arem\arem_hook.dll")
        ));
    }

    #[test]
    fn windows_path_equality_resolves_real_junctions_and_planned_children() {
        let root = temp_install_dir("junction");
        let target = root.join("real-desktop");
        let link = root.join("desktop-link");
        let target_debug = target
            .join("code")
            .join("Arem")
            .join("target")
            .join("debug");
        std::fs::create_dir_all(&target_debug).unwrap();
        std::fs::write(target_debug.join("arem_hook.dll"), b"dll").unwrap();

        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");

        let via_link = link.join("code").join("Arem").join("target").join("debug");
        let existing_via_link = via_link.join("arem_hook.dll");
        let existing_via_target = target_debug.join("arem_hook.dll");
        assert!(same_windows_path(&existing_via_link, &existing_via_target));
        assert!(same_windows_path(
            &existing_via_link,
            &std::fs::canonicalize(&existing_via_target).unwrap()
        ));

        let planned_via_link = via_link.join("not-built-yet.dll");
        let planned_via_target = target_debug.join("not-built-yet.dll");
        assert!(same_windows_path(&planned_via_link, &planned_via_target));

        let _ = std::fs::remove_dir(&link);
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn temp_install_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "arem-registry-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn startup_command_classification_handles_all_variants() {
        let current = Path::new(r"C:\Arem");
        let runtime = r#""C:\Arem\arem-runtime.exe" --runtime"#;
        let legacy = r#""C:\Arem\arem-app.exe" --runtime"#;
        let other_runtime = r#""D:\Other Arem\arem-runtime.exe" --runtime"#;
        let other_app = r#""D:\Other Arem\arem-app.exe" --runtime"#;
        let external = r#""C:\Tools\not-arem.exe" --runtime"#;
        assert_eq!(
            classify_startup_command(runtime, current, true),
            StartupStatus::EnabledCurrent(runtime.to_owned())
        );
        assert_eq!(
            classify_startup_command(legacy, current, true),
            StartupStatus::LegacySameDir(legacy.to_owned())
        );
        assert_eq!(
            classify_startup_command(other_runtime, current, true),
            StartupStatus::OtherInstall(other_runtime.to_owned())
        );
        assert_eq!(
            classify_startup_command(other_app, current, true),
            StartupStatus::OtherInstall(other_app.to_owned())
        );
        assert_eq!(
            classify_startup_command(external, current, true),
            StartupStatus::External(external.to_owned())
        );
        assert_eq!(
            classify_startup_command(r#""C:\Arem\arem-app.exe""#, current, true),
            StartupStatus::External(r#""C:\Arem\arem-app.exe""#.to_owned())
        );
        // Unquoted absolute paths and mixed separators are recognized.
        assert_eq!(
            classify_startup_command(r"C:/Arem/arem-runtime.exe --runtime", current, true),
            StartupStatus::EnabledCurrent(r"C:/Arem/arem-runtime.exe --runtime".to_owned())
        );
        // Single-EXE installs without arem-runtime.exe treat the same-folder
        // arem-app.exe entry as the current, canonical startup command.
        assert_eq!(
            classify_startup_command(legacy, current, false),
            StartupStatus::EnabledCurrent(legacy.to_owned())
        );
        assert_eq!(
            classify_startup_command(runtime, current, false),
            StartupStatus::EnabledCurrent(runtime.to_owned())
        );
        assert_eq!(
            classify_startup_command(other_app, current, false),
            StartupStatus::OtherInstall(other_app.to_owned())
        );
    }

    #[test]
    fn startup_registry_status_enable_migrate_disable_and_external_protection() {
        let sandbox = Sandbox::new();
        let run = format!(r"{}\Run", sandbox.0);
        let dir = temp_install_dir("startup-current");
        std::fs::write(dir.join("arem-runtime.exe"), b"").unwrap();
        let other = temp_install_dir("startup-other");
        std::fs::write(other.join("arem-runtime.exe"), b"").unwrap();

        assert_eq!(startup_status_at(&run, &dir), StartupStatus::Disabled);

        let runtime_command = format!("\"{}\\arem-runtime.exe\" --runtime", dir.display());
        set_startup_enabled_at(&run, &dir, true).unwrap();
        assert_eq!(
            startup_status_at(&run, &dir),
            StartupStatus::EnabledCurrent(runtime_command.clone())
        );
        assert_eq!(
            read_startup_raw_at(&run)
                .unwrap()
                .unwrap()
                .as_string()
                .unwrap()
                .to_string_lossy(),
            runtime_command
        );

        let legacy_command = format!("\"{}\\arem-app.exe\" --runtime", dir.display());
        let key = Key::open(&run, KEY_SET_VALUE).unwrap().unwrap();
        key.set_string(STARTUP_VALUE, &wide(&legacy_command).unwrap())
            .unwrap();
        assert_eq!(
            startup_status_at(&run, &dir),
            StartupStatus::LegacySameDir(legacy_command)
        );
        set_startup_enabled_at(&run, &dir, true).unwrap();
        assert_eq!(
            startup_status_at(&run, &dir),
            StartupStatus::EnabledCurrent(runtime_command)
        );

        let other_command = format!("\"{}\\arem-runtime.exe\" --runtime", other.display());
        key.set_string(STARTUP_VALUE, &wide(&other_command).unwrap())
            .unwrap();
        assert_eq!(
            startup_status_at(&run, &dir),
            StartupStatus::OtherInstall(other_command)
        );
        set_startup_enabled_at(&run, &dir, true).unwrap();
        assert!(matches!(
            startup_status_at(&run, &dir),
            StartupStatus::EnabledCurrent(_)
        ));
        assert!(remove_arem_startup_at(&run).unwrap());
        assert!(!remove_arem_startup_at(&run).unwrap());
        assert_eq!(startup_status_at(&run, &dir), StartupStatus::Disabled);

        // Legacy and other-install entries are also removable when disabling.
        let legacy_command = format!("\"{}\\arem-app.exe\" --runtime", dir.display());
        key.set_string(STARTUP_VALUE, &wide(&legacy_command).unwrap())
            .unwrap();
        set_startup_enabled_at(&run, &dir, false).unwrap();
        assert!(read_startup_raw_at(&run).unwrap().is_none());

        // A missing arem-runtime.exe falls back to arem-app.exe.
        let app_only = temp_install_dir("startup-app-only");
        set_startup_enabled_at(&run, &app_only, true).unwrap();
        let expected_app = format!("\"{}\\arem-app.exe\" --runtime", app_only.display());
        assert_eq!(
            startup_status_at(&run, &app_only),
            StartupStatus::EnabledCurrent(expected_app)
        );

        // Foreign commands are never overwritten or deleted.
        let external = r#""C:\Tools\other.exe" --background"#;
        key.set_string(STARTUP_VALUE, &wide(external).unwrap())
            .unwrap();
        assert_eq!(
            startup_status_at(&run, &dir),
            StartupStatus::External(external.to_owned())
        );
        assert!(set_startup_enabled_at(&run, &dir, true).is_err());
        assert!(set_startup_enabled_at(&run, &dir, false).is_err());
        assert!(!remove_arem_startup_at(&run).unwrap());
        assert!(
            read_startup_raw_at(&run)
                .unwrap()
                .unwrap()
                .matches(external)
        );

        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
        std::fs::remove_dir_all(&app_only).unwrap();
    }
}
