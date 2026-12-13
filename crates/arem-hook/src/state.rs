use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, AtomicU32};
use std::time::{Duration, Instant};

use arem_core::{TargetKind, VirtualContext};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HMODULE};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::UI::WindowsAndMessaging::HMENU;
use windows_core::Error;

pub(crate) static DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);
pub(crate) static DLL_HINSTANCE: AtomicIsize = AtomicIsize::new(0);

pub(crate) const MAX_PATH_UNITS: usize = 32_768;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CapturedShellContext {
    pub extended_verbs: bool,
    pub paths: Vec<String>,
    pub directory: Option<String>,
    pub virtual_context: Option<VirtualContext>,
    pub targets: Vec<TargetKind>,
    pub captured_at: Instant,
}

struct LastShellContext {
    extension_id: usize,
    menu: HMENU,
    snapshot: CapturedShellContext,
}

thread_local! {
    static LAST_SHELL_CONTEXT: RefCell<Option<LastShellContext>> = const { RefCell::new(None) };
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn save_shell_context(extension_id: usize, snapshot: Option<CapturedShellContext>) {
    let _ = LAST_SHELL_CONTEXT.try_with(|last| {
        if let Ok(mut last) = last.try_borrow_mut() {
            *last = snapshot.map(|snapshot| LastShellContext {
                extension_id,
                menu: HMENU::default(),
                snapshot,
            });
        }
    });
}

pub(crate) fn bind_shell_menu(extension_id: usize, menu: HMENU, extended_verbs: bool) {
    let _ = LAST_SHELL_CONTEXT.try_with(|last| {
        if let Ok(mut last) = last.try_borrow_mut()
            && let Some(last) = last.as_mut()
            && last.extension_id == extension_id
        {
            last.menu = menu;
            last.snapshot.extended_verbs = !menu.is_invalid() && extended_verbs;
        }
    });
}

pub(crate) fn matches_shell_menu(menu: HMENU) -> bool {
    !menu.is_invalid()
        && LAST_SHELL_CONTEXT
            .try_with(|last| {
                last.try_borrow()
                    .is_ok_and(|last| last.as_ref().is_some_and(|last| last.menu == menu))
            })
            .unwrap_or(false)
}

/// Consumes the snapshot even when it has expired.
pub(crate) fn take_fresh_shell_context(max_age: Duration) -> Option<CapturedShellContext> {
    LAST_SHELL_CONTEXT
        .try_with(|last| last.try_borrow_mut().ok()?.take())
        .ok()?
        .map(|last| last.snapshot)
        .filter(|snapshot| snapshot.captured_at.elapsed() < max_age)
}

pub(crate) struct HookGuard(PhantomData<*const ()>);

impl HookGuard {
    pub(crate) fn enter() -> Option<Self> {
        let was_in_hook = IN_HOOK.try_with(|active| active.replace(true)).ok()?;
        (!was_in_hook).then(|| Self(PhantomData))
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        let _ = IN_HOOK.try_with(|active| active.set(false));
    }
}

pub(crate) fn is_explorer_process() -> bool {
    module_filename(None).is_ok_and(|image| {
        Path::new(&image)
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
    })
}

pub(crate) fn module_filename(module: Option<HMODULE>) -> windows_core::Result<OsString> {
    let mut buffer = vec![0u16; 260];
    loop {
        let length = unsafe { GetModuleFileNameW(module, &mut buffer) } as usize;
        if length == 0 {
            return Err(Error::from_thread());
        }
        if length < buffer.len() {
            return Ok(OsString::from_wide(&buffer[..length]));
        }
        if buffer.len() == MAX_PATH_UNITS {
            return Err(ERROR_INSUFFICIENT_BUFFER.to_hresult().into());
        }
        buffer.resize((buffer.len() * 2).min(MAX_PATH_UNITS), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_AGE: Duration = Duration::from_millis(2_500);

    fn snapshot(captured_at: Instant) -> CapturedShellContext {
        CapturedShellContext {
            extended_verbs: false,
            paths: vec![r"C:\Example\file.txt".into()],
            directory: Some(r"C:\Example".into()),
            targets: vec![TargetKind::File],
            virtual_context: None,
            captured_at,
        }
    }

    #[test]
    fn takes_fresh_snapshot_once_and_discards_expired_snapshot() {
        let now = Instant::now();
        save_shell_context(1, Some(snapshot(now)));
        assert_eq!(take_fresh_shell_context(MAX_AGE), Some(snapshot(now)));
        assert!(take_fresh_shell_context(MAX_AGE).is_none());

        save_shell_context(1, Some(snapshot(now - MAX_AGE)));
        assert!(take_fresh_shell_context(MAX_AGE).is_none());
        assert!(take_fresh_shell_context(Duration::MAX).is_none());
    }

    #[test]
    fn matches_only_the_menu_built_for_the_latest_snapshot() {
        let shell_menu = HMENU(std::ptr::without_provenance_mut(1));
        let unrelated = HMENU(std::ptr::without_provenance_mut(2));
        save_shell_context(2, Some(snapshot(Instant::now())));
        bind_shell_menu(1, unrelated, true);
        assert!(!matches_shell_menu(unrelated));
        bind_shell_menu(2, shell_menu, false);
        assert!(matches_shell_menu(shell_menu));
        assert!(!matches_shell_menu(unrelated));
        assert!(!take_fresh_shell_context(MAX_AGE).unwrap().extended_verbs);
        assert!(!matches_shell_menu(shell_menu));
    }

    #[test]
    fn extended_verbs_follow_only_the_current_menu_binding() {
        let menu = HMENU(std::ptr::without_provenance_mut(1));
        for (rebind, expected) in [
            (None, true),
            (Some(menu), false),
            (Some(HMENU::default()), false),
        ] {
            save_shell_context(2, Some(snapshot(Instant::now())));
            bind_shell_menu(2, menu, true);
            bind_shell_menu(1, menu, false);
            if let Some(other) = rebind {
                bind_shell_menu(2, other, other.is_invalid());
            }
            assert_eq!(
                take_fresh_shell_context(MAX_AGE).unwrap().extended_verbs,
                expected
            );
        }
    }

    #[test]
    fn rejected_reentry_leaves_the_outer_guard_active() {
        let outer = HookGuard::enter().unwrap();
        assert!(HookGuard::enter().is_none());
        assert!(HookGuard::enter().is_none());
        drop(outer);
        assert!(HookGuard::enter().is_some());
    }
}
