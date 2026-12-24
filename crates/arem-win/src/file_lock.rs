//! On-demand detection of processes that currently hold a file open.
//!
//! Uses the Windows Restart Manager API loaded dynamically from
//! `rstrtmgr.dll` so no additional Cargo dependency or static DLL import is
//! required by the lightweight runtime.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, FILETIME, FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_core::{PWSTR, s, w};

use crate::{raw_handle, take_handle, wide};

const CCH_RM_SESSION_KEY: usize = 32;
const CCH_RM_MAX_APP_NAME: usize = 255;
const CCH_RM_MAX_SVC_NAME: usize = 63;

#[repr(C)]
#[derive(Clone, Copy)]
struct RmUniqueProcess {
    pid: u32,
    start_time: FILETIME,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RmProcessInfo {
    process: RmUniqueProcess,
    app_name: [u16; CCH_RM_MAX_APP_NAME + 1],
    service_short_name: [u16; CCH_RM_MAX_SVC_NAME + 1],
    application_type: i32,
    app_status: u32,
    ts_session_id: u32,
    restartable: i32,
}

impl Default for RmProcessInfo {
    fn default() -> Self {
        Self {
            process: RmUniqueProcess {
                pid: 0,
                start_time: FILETIME {
                    dwLowDateTime: 0,
                    dwHighDateTime: 0,
                },
            },
            app_name: [0; CCH_RM_MAX_APP_NAME + 1],
            service_short_name: [0; CCH_RM_MAX_SVC_NAME + 1],
            application_type: 0,
            app_status: 0,
            ts_session_id: 0,
            restartable: 0,
        }
    }
}

type RmStartSessionFn = unsafe extern "system" fn(*mut u32, u32, *mut u16) -> u32;
type RmRegisterResourcesFn = unsafe extern "system" fn(
    u32,
    u32,
    *const *const u16,
    u32,
    *const RmUniqueProcess,
    u32,
    *const *const u16,
) -> u32;
type RmGetListFn =
    unsafe extern "system" fn(u32, *mut u32, *mut u32, *mut RmProcessInfo, *mut u32) -> u32;
type RmEndSessionFn = unsafe extern "system" fn(u32) -> u32;

struct LoadedModule(HMODULE);

impl Drop for LoadedModule {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

struct RestartManagerApi {
    _module: LoadedModule,
    start_session: RmStartSessionFn,
    register_resources: RmRegisterResourcesFn,
    get_list: RmGetListFn,
    end_session: RmEndSessionFn,
}

impl RestartManagerApi {
    fn load() -> Option<Self> {
        let module = unsafe { LoadLibraryW(w!("rstrtmgr.dll")).ok()? };
        let module = LoadedModule(module);
        unsafe {
            let start_session: RmStartSessionFn =
                std::mem::transmute(GetProcAddress(module.0, s!("RmStartSession"))?);
            let register_resources: RmRegisterResourcesFn =
                std::mem::transmute(GetProcAddress(module.0, s!("RmRegisterResources"))?);
            let get_list: RmGetListFn =
                std::mem::transmute(GetProcAddress(module.0, s!("RmGetList"))?);
            let end_session: RmEndSessionFn =
                std::mem::transmute(GetProcAddress(module.0, s!("RmEndSession"))?);
            Some(Self {
                _module: module,
                start_session,
                register_resources,
                get_list,
                end_session,
            })
        }
    }
}

struct RestartManagerSession<'a> {
    api: &'a RestartManagerApi,
    handle: u32,
}

impl Drop for RestartManagerSession<'_> {
    fn drop(&mut self) {
        let _ = unsafe { (self.api.end_session)(self.handle) };
    }
}

/// Returns deduplicated, sorted executable/display names of processes that
/// currently hold `path` open. Returns an empty vector when the file does not
/// exist or the Restart Manager API is unavailable.
pub fn find_locking_processes(path: &Path) -> Vec<String> {
    if !path.is_file() {
        return Vec::new();
    }
    let Some(api) = RestartManagerApi::load() else {
        return Vec::new();
    };
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let Ok(file) = wide(&absolute) else {
        return Vec::new();
    };
    let mut handle = 0u32;
    let mut session_key = [0u16; CCH_RM_SESSION_KEY + 1];
    let status = unsafe { (api.start_session)(&mut handle, 0, session_key.as_mut_ptr()) };
    if status != ERROR_SUCCESS.0 {
        return Vec::new();
    }
    let session = RestartManagerSession { api: &api, handle };
    let files = [file.as_ptr()];
    let status = unsafe {
        (api.register_resources)(
            session.handle,
            1,
            files.as_ptr(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
        )
    };
    if status != ERROR_SUCCESS.0 {
        return Vec::new();
    }

    let mut names = Vec::new();
    let mut buffer: Vec<RmProcessInfo> = Vec::new();
    for _ in 0..8 {
        let mut needed = 0u32;
        let mut count = buffer.len() as u32;
        let mut reasons = 0u32;
        let pointer = if buffer.is_empty() {
            std::ptr::null_mut()
        } else {
            buffer.as_mut_ptr()
        };
        let status = unsafe {
            (api.get_list)(
                session.handle,
                &mut needed,
                &mut count,
                pointer,
                &mut reasons,
            )
        };
        if status == ERROR_SUCCESS.0 {
            let used = (count as usize).min(buffer.len());
            for info in &buffer[..used] {
                let app_name = utf16_to_string(&info.app_name);
                let name = process_display_name(info.process.pid, app_name);
                if !name.is_empty() {
                    names.push(name);
                }
            }
            break;
        }
        if status != ERROR_MORE_DATA.0 {
            break;
        }
        let capacity = needed.max(1) as usize;
        buffer = vec![RmProcessInfo::default(); capacity];
    }
    names.sort();
    names.dedup();
    names
}

fn utf16_to_string(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

fn process_display_name(pid: u32, app_name: String) -> String {
    if let Some(image) = process_image_name(pid) {
        return image;
    }
    if !app_name.trim().is_empty() {
        return app_name;
    }
    if pid == 0 {
        String::new()
    } else {
        format!("PID {pid}")
    }
}

fn process_image_name(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let process = unsafe { take_handle(handle) };
    let mut image = vec![0u16; 32_768];
    let mut len = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            raw_handle(&process),
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let path = std::path::PathBuf::from(OsString::from_wide(&image[..len as usize]));
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_path(tag: &str) -> std::path::PathBuf {
        static INDEX: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arem-lock-test-{tag}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            INDEX.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_returns_an_empty_list() {
        let dir = temp_path("missing");
        let path = dir.join("absent.dll");
        assert!(find_locking_processes(&path).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_handle_query_is_safe_and_sorted() {
        let dir = temp_path("open");
        let path = dir.join("arem_hook.dll");
        std::fs::write(&path, b"not a real dll").unwrap();
        let handle = std::fs::File::open(&path).unwrap();
        let lockers = find_locking_processes(&path);
        assert!(lockers.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(lockers.iter().all(|name| !name.trim().is_empty()));
        drop(handle);
        let _ = find_locking_processes(&path);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn current_executable_query_is_safe() {
        let exe = std::env::current_exe().unwrap();
        let lockers = find_locking_processes(&exe);
        assert!(lockers.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(lockers.iter().all(|name| !name.trim().is_empty()));
    }
}
