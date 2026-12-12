//! Arem lightweight Explorer shell extension & context menu hook DLL (zero UI dependencies).

#![cfg(windows)]

mod com;
mod detour;
mod hmenu;
mod state;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::Ordering;

use arem_win::WinError;
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_UNEXPECTED, HINSTANCE, HMODULE, S_FALSE, S_OK,
};
use windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_core::{BOOL, GUID, HRESULT};

use crate::state::{DLL_HINSTANCE, DLL_REF_COUNT, module_filename};

// MSVC requires the COM entry points to be PRIVATE in the import library. Emit the
// equivalent of a .def file from source so Cargo's normal build can export them directly.
#[cfg(all(target_arch = "x86_64", target_env = "msvc", not(test)))]
core::arch::global_asm!(
    r#"
    .text
    .p2align 4
    .globl DllGetClassObject
    DllGetClassObject:
        jmp {get_class}
    .p2align 4
    .globl DllCanUnloadNow
    DllCanUnloadNow:
        jmp {can_unload}
    .p2align 4
    .globl DllRegisterServer
    DllRegisterServer:
        jmp {register}
    .p2align 4
    .globl DllUnregisterServer
    DllUnregisterServer:
        jmp {unregister}

    .section .drectve,"yn"
    .ascii " /EXPORT:DllGetClassObject,PRIVATE /EXPORT:DllCanUnloadNow,PRIVATE "
    .ascii " /EXPORT:DllRegisterServer,PRIVATE /EXPORT:DllUnregisterServer,PRIVATE "
    "#,
    get_class = sym DllGetClassObject,
    can_unload = sym DllCanUnloadNow,
    register = sym DllRegisterServer,
    unregister = sym DllUnregisterServer,
);

fn catch_ffi<T>(call: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(call)) {
        Ok(value) => Some(value),
        Err(payload) => {
            // A custom panic payload can have a panicking destructor.
            std::mem::forget(payload);
            None
        }
    }
}

/// # Safety
/// Called by the Windows loader with this DLL's instance handle and notification reason.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    instance: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    match reason {
        DLL_PROCESS_ATTACH => {
            DLL_HINSTANCE.store(instance.0 as isize, Ordering::Release);
            let _ = unsafe { DisableThreadLibraryCalls(HMODULE(instance.0)) };
        }
        DLL_PROCESS_DETACH => {
            detour::uninstall_hooks();
            DLL_HINSTANCE.store(0, Ordering::Release);
        }
        _ => {}
    }
    BOOL(1)
}

/// # Safety
/// Non-null GUID pointers must be readable and `object` writable for a COM interface pointer.
#[cfg_attr(
    not(all(target_arch = "x86_64", target_env = "msvc")),
    unsafe(no_mangle)
)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    catch_ffi(|| unsafe { com::get_class_object(clsid, iid, object) }).unwrap_or(E_UNEXPECTED)
}

/// # Safety
/// The caller must honor COM's rules for unloading in-process servers.
#[cfg_attr(
    not(all(target_arch = "x86_64", target_env = "msvc")),
    unsafe(no_mangle)
)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    if DLL_REF_COUNT.load(Ordering::Acquire) == 0
        && com::SERVER_LOCKS.load(Ordering::Acquire) == 0
        && !detour::hooks_are_pinned()
    {
        S_OK
    } else {
        S_FALSE
    }
}

/// # Safety
/// The Windows loader must have attached the DLL before registration.
#[cfg_attr(
    not(all(target_arch = "x86_64", target_env = "msvc")),
    unsafe(no_mangle)
)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllRegisterServer() -> HRESULT {
    catch_ffi(|| {
        let instance = DLL_HINSTANCE.load(Ordering::Acquire);
        if instance == 0 {
            return E_UNEXPECTED;
        }
        match module_filename(Some(HMODULE(instance as *mut c_void))) {
            Ok(filename) => registration_status(arem_win::register_hook_dll(Path::new(&filename))),
            Err(error) => error.code(),
        }
    })
    .unwrap_or(E_UNEXPECTED)
}

/// # Safety
/// The caller must be authorized to remove the current user's shell extension registration.
#[cfg_attr(
    not(all(target_arch = "x86_64", target_env = "msvc")),
    unsafe(no_mangle)
)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    catch_ffi(|| registration_status(arem_win::unregister_hook_dll())).unwrap_or(E_UNEXPECTED)
}

fn registration_status(result: Result<(), WinError>) -> HRESULT {
    match result {
        Ok(()) => S_OK,
        Err(WinError::Windows(error)) => error.code(),
        Err(WinError::Io(error)) => error
            .raw_os_error()
            .map_or(E_FAIL, |code| HRESULT::from_win32(code as u32)),
        Err(WinError::InvalidInput(_)) => E_INVALIDARG,
        Err(_) => E_FAIL,
    }
}
