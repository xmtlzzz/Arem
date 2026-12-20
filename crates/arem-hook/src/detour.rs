use std::mem::{MaybeUninit, align_of, size_of};
use std::ops::Range;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arem_core::ipc::PopupFilePolicy;
use arem_core::{IpcRequest, IpcResponse, MenuContext, PIPE_NAME, TargetKind};
use arem_win::{PipeClient, modifier_key_state};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Diagnostics::Debug::{
    FlushInstructionCache, IMAGE_DIRECTORY_ENTRY_IMPORT, IMAGE_NT_OPTIONAL_HDR64_MAGIC,
    IMAGE_OPTIONAL_HEADER64, ReadProcessMemory,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
    GetModuleHandleW, GetProcAddress,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_PROTECTION_FLAGS, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY, VirtualProtect, VirtualQuery,
};
use windows::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows::Win32::System::SystemServices::{
    IMAGE_DOS_HEADER, IMAGE_DOS_SIGNATURE, IMAGE_IMPORT_DESCRIPTOR, IMAGE_NT_SIGNATURE,
    IMAGE_ORDINAL_FLAG64,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClassNameW, GetWindowThreadProcessId, HMENU, IsMenu, PostMessageW,
    TPM_RETURNCMD, TPMPARAMS, WM_COMMAND,
};
use windows_core::{BOOL, PCWSTR, s, w};

use crate::catch_ffi;
use crate::hmenu::capture_timed_with_file_options;
use crate::state::{CapturedShellContext, HookGuard, take_shell_context_for_menu};

const MODULE_NAMES: [PCWSTR; 5] = [
    w!("explorer.exe"),
    w!("shell32.dll"),
    w!("windows.storage.dll"),
    w!("explorerframe.dll"),
    w!("comctl32.dll"),
];
const ALL_SCANNED: usize = (1 << MODULE_NAMES.len()) - 1;
const SNAPSHOT_MAX_AGE: Duration = Duration::from_millis(5_000);
const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;

static INSTALL_LOCK: Mutex<()> = Mutex::new(());
static SCANNED_MODULES: AtomicUsize = AtomicUsize::new(0);
static PINNED: AtomicBool = AtomicBool::new(false);
static PATCHES: AtomicPtr<PatchedSlot> = AtomicPtr::new(null_mut());
static ORIGINAL_TRACK_POPUP_MENU_EX: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_TRACK_POPUP_MENU: AtomicUsize = AtomicUsize::new(0);
static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

type TrackPopupMenuExFn =
    unsafe extern "system" fn(HMENU, u32, i32, i32, HWND, *const TPMPARAMS) -> BOOL;
type TrackPopupMenuFn =
    unsafe extern "system" fn(HMENU, u32, i32, i32, i32, HWND, *const RECT) -> BOOL;

#[derive(Clone, Copy)]
enum PopupImport {
    Ex,
    Classic,
}

impl PopupImport {
    fn original(self) -> Option<usize> {
        let (original, name) = match self {
            Self::Ex => (&ORIGINAL_TRACK_POPUP_MENU_EX, s!("TrackPopupMenuEx")),
            Self::Classic => (&ORIGINAL_TRACK_POPUP_MENU, s!("TrackPopupMenu")),
        };
        let address = original.load(Ordering::Acquire);
        if address != 0 {
            return Some(address);
        }
        let user32 = unsafe { GetModuleHandleW(w!("user32.dll")) }.ok()?;
        let address = unsafe { GetProcAddress(user32, name) }? as usize;
        original.store(address, Ordering::Release);
        Some(address)
    }

    fn hook(self) -> usize {
        match self {
            Self::Ex => hooked_track_popup_menu_ex as *const () as usize,
            Self::Classic => hooked_track_popup_menu as *const () as usize,
        }
    }
}

struct ModuleReference(HMODULE);

impl ModuleReference {
    fn loaded(name: PCWSTR) -> Option<Self> {
        let handle = unsafe { GetModuleHandleW(name) }.ok()?;
        let mut retained = HMODULE::default();
        // Take a loader reference before inspecting any address from the module.
        unsafe { GetModuleHandleExW(0, name, &mut retained) }.ok()?;
        let module = Self(retained);
        (retained == handle).then_some(module)
    }
}

impl Drop for ModuleReference {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

// IMAGE_NT_HEADERS begins with this signature and COFF header. The full generated type
// requires the workspace to enable SystemInformation, so read the needed fields here.
#[repr(C)]
#[derive(Clone, Copy)]
struct NtHeaderPrefix {
    signature: u32,
    machine: u16,
    _coff_fields: [u8; 14],
    optional_header_size: u16,
    _characteristics: u16,
}

struct Image {
    base: usize,
    len: usize,
}

impl Image {
    fn loaded(module: HMODULE) -> Option<Self> {
        let mut info = MODULEINFO::default();
        if !unsafe {
            K32GetModuleInformation(
                GetCurrentProcess(),
                module,
                &mut info,
                size_of::<MODULEINFO>() as u32,
            )
        }
        .as_bool()
        {
            return None;
        }
        Some(Self {
            base: info.lpBaseOfDll as usize,
            len: info.SizeOfImage as usize,
        })
    }

    fn address(&self, rva: usize, len: usize) -> Option<usize> {
        if rva.checked_add(len)? > self.len {
            return None;
        }
        self.base.checked_add(rva)
    }

    /// `T` must accept all bit patterns, including those from invalid PE headers.
    unsafe fn read<T: Copy>(&self, rva: usize) -> Option<T> {
        let len = size_of::<T>();
        let address = self.address(rva, len)?;
        let mut value = MaybeUninit::<T>::uninit();
        unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                address as _,
                value.as_mut_ptr().cast(),
                len,
                None,
            )
        }
        .ok()?;
        Some(unsafe { value.assume_init() })
    }

    fn read_name<'a>(&self, rva: usize, buffer: &'a mut [u8; 128]) -> Option<&'a [u8]> {
        let len = self.len.checked_sub(rva)?.min(buffer.len());
        let address = self.address(rva, len)?;
        let mut read = 0;
        // A name can end at the boundary of a readable section.
        let _ = unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                address as _,
                buffer.as_mut_ptr().cast(),
                len,
                Some(&mut read),
            )
        };
        let bytes = buffer.get(..read)?;
        let end = bytes.iter().position(|&byte| byte == 0)?;
        bytes.get(..end)
    }

    fn import_directory(&self) -> Option<Range<usize>> {
        let dos = unsafe { self.read::<IMAGE_DOS_HEADER>(0) }?;
        if dos.e_magic != IMAGE_DOS_SIGNATURE {
            return None;
        }
        let nt = usize::try_from(dos.e_lfanew).ok()?;
        let header = unsafe { self.read::<NtHeaderPrefix>(nt) }?;
        if header.signature != IMAGE_NT_SIGNATURE
            || header.machine != IMAGE_FILE_MACHINE_AMD64
            || (header.optional_header_size as usize) < size_of::<IMAGE_OPTIONAL_HEADER64>()
        {
            return None;
        }
        let optional = unsafe {
            self.read::<IMAGE_OPTIONAL_HEADER64>(nt.checked_add(size_of::<NtHeaderPrefix>())?)
        }?;
        let index = IMAGE_DIRECTORY_ENTRY_IMPORT.0 as usize;
        if optional.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC
            || optional.SizeOfImage as usize != self.len
            || optional.NumberOfRvaAndSizes as usize <= index
        {
            return None;
        }
        let directory = optional.DataDirectory[index];
        let start = directory.VirtualAddress as usize;
        let len = directory.Size as usize;
        if start == 0 {
            return None;
        }
        self.address(start, len)?;
        Some(start..start + len)
    }

    fn visit_popup_imports(&self, mut visit: impl FnMut(usize, PopupImport)) {
        let Some(directory) = self.import_directory() else {
            return;
        };
        let descriptor_size = size_of::<IMAGE_IMPORT_DESCRIPTOR>();
        let mut name = [0u8; 128];
        for index in 0..directory.len() / descriptor_size {
            let rva = directory.start + index * descriptor_size;
            let Some(descriptor) = (unsafe { self.read::<IMAGE_IMPORT_DESCRIPTOR>(rva) }) else {
                break;
            };
            if descriptor.Name == 0 {
                break;
            }
            if !self
                .read_name(descriptor.Name as usize, &mut name)
                .is_some_and(is_menu_library)
            {
                continue;
            }
            let lookup = unsafe { descriptor.Anonymous.OriginalFirstThunk } as usize;
            let iat = descriptor.FirstThunk as usize;
            if lookup == 0 || iat == 0 {
                continue;
            }
            let thunk_size = size_of::<u64>();
            let count = self.len.saturating_sub(lookup.max(iat)) / thunk_size;
            for index in 0..count {
                let offset = index * thunk_size;
                let Some(thunk) = (unsafe { self.read::<u64>(lookup + offset) }) else {
                    break;
                };
                if thunk == 0 {
                    break;
                }
                if thunk & IMAGE_ORDINAL_FLAG64 != 0 {
                    continue;
                }
                // IMAGE_IMPORT_BY_NAME starts with a 16-bit hint before the NUL-terminated name.
                let Ok(name_rva) = u32::try_from(thunk) else {
                    continue;
                };
                let Some(name_rva) = (name_rva as usize).checked_add(size_of::<u16>()) else {
                    continue;
                };
                let import = match self.read_name(name_rva, &mut name) {
                    Some(b"TrackPopupMenuEx") => PopupImport::Ex,
                    Some(b"TrackPopupMenu") => PopupImport::Classic,
                    _ => continue,
                };
                visit(iat + offset, import);
            }
        }
    }
}

fn is_menu_library(name: &[u8]) -> bool {
    name.eq_ignore_ascii_case(b"user32.dll")
        || [b"ext-ms-win-ntuser-menu", b"api-ms-win-ntuser-menu"]
            .iter()
            .any(|prefix| {
                name.get(..prefix.len())
                    .is_some_and(|part| part.eq_ignore_ascii_case(*prefix))
            })
}

struct PatchedSlot {
    base: usize,
    address: usize,
    original: usize,
    hook: usize,
    next: *mut PatchedSlot,
}

fn is_iat_slot_mapped(base: usize, address: usize) -> bool {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    if !address.is_multiple_of(align_of::<AtomicUsize>())
        || unsafe {
            VirtualQuery(
                Some(address as _),
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        } == 0
    {
        return false;
    }
    // Switch protections only on committed data pages belonging to this image.
    info.AllocationBase as usize == base
        && info.State == MEM_COMMIT
        && matches!(
            info.Protect,
            PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY
        )
        && address
            .checked_sub(info.BaseAddress as usize)
            .and_then(|offset| offset.checked_add(size_of::<usize>()))
            .is_some_and(|end| end <= info.RegionSize)
}

fn exchange_slot(patch: &PatchedSlot, installing: bool) -> bool {
    if !is_iat_slot_mapped(patch.base, patch.address) {
        return false;
    }
    let address = patch.address as *mut usize;
    let len = size_of::<usize>();
    let mut protection = PAGE_PROTECTION_FLAGS::default();
    if unsafe { VirtualProtect(address.cast(), len, PAGE_READWRITE, &mut protection) }.is_err() {
        return false;
    }
    let (from, to) = if installing {
        (patch.original, patch.hook)
    } else {
        (patch.hook, patch.original)
    };
    // SAFETY: The slot is aligned, mapped into a retained module and writable here.
    let changed = unsafe { AtomicUsize::from_ptr(address) }
        .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
        .is_ok();
    let mut unused = PAGE_PROTECTION_FLAGS::default();
    let restored = unsafe { VirtualProtect(address.cast(), len, protection, &mut unused) }.is_ok();
    if !restored {
        if changed && installing {
            let _ = unsafe { AtomicUsize::from_ptr(address) }.compare_exchange(
                to,
                from,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        let _ = unsafe { VirtualProtect(address.cast(), len, protection, &mut unused) };
    }
    if changed {
        let _ = unsafe { FlushInstructionCache(GetCurrentProcess(), Some(address.cast()), len) };
    }
    changed && restored
}

fn pin_hook_module() -> bool {
    if PINNED.load(Ordering::Acquire) {
        return true;
    }
    let mut module = HMODULE::default();
    // The IAT can call into this DLL after COM releases its last interface.
    let pinned = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            PCWSTR(hooked_track_popup_menu_ex as *const () as *const u16),
            &mut module,
        )
    }
    .is_ok();
    PINNED.store(pinned, Ordering::Release);
    pinned
}

fn patch_import(image: &Image, rva: usize, import: PopupImport) -> bool {
    let Some(original) = import.original() else {
        return false;
    };
    // Leave slots owned by another detour alone. All replaced slots share the same original.
    if unsafe { image.read::<usize>(rva) } != Some(original) || !pin_hook_module() {
        return false;
    }
    let Some(address) = image.address(rva, size_of::<usize>()) else {
        return false;
    };
    let previous = PATCHES.load(Ordering::Relaxed);
    let patch = Box::into_raw(Box::new(PatchedSlot {
        base: image.base,
        address,
        original,
        hook: import.hook(),
        next: previous,
    }));
    PATCHES.store(patch, Ordering::Release);
    if !exchange_slot(unsafe { &*patch }, true) {
        PATCHES.store(previous, Ordering::Release);
        unsafe { drop(Box::from_raw(patch)) };
        return false;
    }
    true
}

// Called from IShellExtInit only after scoping to Explorer, outside the loader lock.
pub(crate) fn ensure_hooks_installed() {
    if !cfg!(target_arch = "x86_64") || SCANNED_MODULES.load(Ordering::Acquire) == ALL_SCANNED {
        return;
    }
    // Concurrent COM Initialize calls must wait for the active scan instead of
    // entering TrackPopupMenuEx before every IAT slot has been patched.
    let _installing = INSTALL_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if SCANNED_MODULES.load(Ordering::Acquire) == ALL_SCANNED {
        return;
    }
    let mut scanned = SCANNED_MODULES.load(Ordering::Relaxed);
    for (index, name) in MODULE_NAMES.into_iter().enumerate() {
        let bit = 1 << index;
        if scanned & bit != 0 {
            continue;
        }
        let Some(module) = ModuleReference::loaded(name) else {
            continue;
        };
        let Some(image) = Image::loaded(module.0) else {
            continue;
        };
        let mut retained = Some(module);
        image.visit_popup_imports(|rva, import| {
            if patch_import(&image, rva, import)
                && let Some(module) = retained.take()
            {
                // Keep each patched image mapped until process detach.
                std::mem::forget(module);
            }
        });
        scanned |= bit;
        SCANNED_MODULES.store(scanned, Ordering::Release);
    }
}

pub(crate) fn hooks_are_pinned() -> bool {
    PINNED.load(Ordering::Acquire)
}

pub(crate) fn uninstall_hooks() {
    let mut next = PATCHES.swap(null_mut(), Ordering::AcqRel);
    while !next.is_null() {
        // Installed patches pin this DLL until process exit. The records and module references
        // are reclaimed at exit; the loader callback needs neither heap nor loader operations.
        let patch = unsafe { &*next };
        exchange_slot(patch, false);
        next = patch.next;
    }
}

unsafe extern "system" fn hooked_track_popup_menu_ex(
    menu: HMENU,
    flags: u32,
    x: i32,
    y: i32,
    owner: HWND,
    params: *const TPMPARAMS,
) -> BOOL {
    track_popup(menu, flags, x, y, owner, || {
        let Some(address) = PopupImport::Ex.original() else {
            return BOOL(0);
        };
        let original: TrackPopupMenuExFn = unsafe { std::mem::transmute(address) };
        unsafe { original(menu, flags, x, y, owner, params) }
    })
}

unsafe extern "system" fn hooked_track_popup_menu(
    menu: HMENU,
    flags: u32,
    x: i32,
    y: i32,
    reserved: i32,
    owner: HWND,
    rect: *const RECT,
) -> BOOL {
    track_popup(menu, flags, x, y, owner, || {
        let Some(address) = PopupImport::Classic.original() else {
            return BOOL(0);
        };
        let original: TrackPopupMenuFn = unsafe { std::mem::transmute(address) };
        unsafe { original(menu, flags, x, y, reserved, owner, rect) }
    })
}

fn track_popup(
    menu: HMENU,
    flags: u32,
    x: i32,
    y: i32,
    owner: HWND,
    native: impl FnOnce() -> BOOL,
) -> BOOL {
    let guard = catch_ffi(HookGuard::enter).flatten();
    if guard.is_some()
        && let Some(result) = catch_ffi(|| intercept_popup(menu, flags, x, y, owner)).flatten()
    {
        return result;
    }
    // Keep the guard active through fallback in case one native popup API invokes the other.
    catch_ffi(native).unwrap_or(BOOL(0))
}

fn owner_class(owner: HWND) -> String {
    let root = unsafe { GetAncestor(owner, GA_ROOT) };
    let mut buffer = [0u16; 256];
    let len = unsafe { GetClassNameW(if root.is_invalid() { owner } else { root }, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn nilesoft_loaded() -> bool {
    unsafe { GetModuleHandleW(w!("shell.dll")) }
        .and_then(|module| crate::state::module_filename(Some(module)))
        .is_ok_and(|path| {
            std::path::Path::new(&path)
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case("Nilesoft Shell"))
        })
}

fn file_policy_modes(
    policy: Option<&PopupFilePolicy>,
    extension: Option<&str>,
    same_version: bool,
    unmodified: bool,
) -> (bool, bool) {
    if !same_version || !unmodified {
        return (false, false);
    }
    let (Some(policy), Some(extension)) = (policy, extension) else {
        return (false, false);
    };
    (
        extension_matches(&policy.fast_menu_extensions, extension),
        extension_matches(&policy.light_icon_extensions, extension),
    )
}

fn extension_matches(extensions: &[String], extension: &str) -> bool {
    if extension.is_empty() {
        return false;
    }
    extensions.iter().any(|wanted| {
        let wanted = wanted.trim().trim_start_matches('.');
        !wanted.is_empty() && wanted.eq_ignore_ascii_case(extension)
    })
}

fn policy_file_extension(snapshot: &CapturedShellContext) -> Option<&str> {
    if snapshot.virtual_context.is_some() || snapshot.targets.as_slice() != [TargetKind::File] {
        return None;
    }
    let [path] = snapshot.paths.as_slice() else {
        return None;
    };
    local_drive_file_extension(path)
}

fn local_drive_file_extension(path: &str) -> Option<&str> {
    let bytes = path.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
        || matches!(bytes.last().copied(), Some(b'\\' | b'/'))
        || bytes[3..].contains(&b':')
        || bytes[3..].contains(&0)
    {
        return None;
    }
    let extension = std::path::Path::new(path).extension()?.to_str()?;
    (!extension.is_empty()).then_some(extension)
}

fn next_request_id() -> u64 {
    // Different Explorer processes have independent counters but share the
    // same Arem server and its per-request cancellation events.
    let sequence = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed) as u32;
    (u64::from(std::process::id()) << 32) | u64::from(sequence)
}

fn source_view(owner: HWND, x: i32, y: i32) -> u64 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GA_PARENT, WindowFromPoint};

    let root = unsafe { GetAncestor(owner, GA_ROOT) };
    if root.is_invalid() {
        return 0;
    }
    // Never fall back to a global foreground view or another Explorer tab.
    for mut child in [owner, unsafe { WindowFromPoint(POINT { x, y }) }] {
        if child.is_invalid() || unsafe { GetAncestor(child, GA_ROOT) } != root {
            continue;
        }
        for _ in 0..24 {
            if child == root || child.is_invalid() {
                break;
            }
            let mut name = [0u16; 32];
            let n = unsafe { GetClassNameW(child, &mut name) };
            if name[..n as usize]
                .iter()
                .copied()
                .eq("SHELLDLL_DefView".encode_utf16())
            {
                return child.0 as usize as u64;
            }
            child = unsafe { GetAncestor(child, GA_PARENT) };
        }
    }
    0
}

fn intercept_popup(menu: HMENU, flags: u32, x: i32, y: i32, owner: HWND) -> Option<BOOL> {
    // Only the menu bound to the captured shell context may consume it. An
    // unrelated TrackPopupMenuEx must leave the fresh snapshot for our menu.
    let snapshot = take_shell_context_for_menu(menu, SNAPSHOT_MAX_AGE)?;
    // Explorer may spend hundreds of milliseconds building the menu after
    // Shift+F10 or Shift+right-click. Preserve its original extended request.
    let mut modifiers = modifier_key_state();
    modifiers.shift |= snapshot.extended_verbs;
    if modifiers.win || (modifiers.ctrl && modifiers.shift) {
        return None;
    }
    let thread = unsafe { GetCurrentThreadId() };
    if unsafe { GetWindowThreadProcessId(owner, None) } != thread {
        return None;
    }
    // Avoid initializing third-party submenus or reading icons when the
    // resident app is paused, unreachable or saturated.
    let probe = Instant::now();
    let window_class = owner_class(owner);
    let ping = IpcRequest::Ping {
        popup: Some(arem_core::ipc::PopupProbe {
            window_class: window_class.clone(),
            shift_down: modifiers.shift,
            ctrl_down: modifiers.ctrl,
            alt_down: modifiers.alt,
            win_down: modifiers.win,
        }),
    };
    let Ok(IpcResponse::Pong {
        version,
        enabled: true,
        lazy_submenus,
        icon_skip,
        file_policy,
    }) = PipeClient::request(PIPE_NAME, &ping, 60)
    else {
        return None;
    };
    let probe_us = probe.elapsed().as_micros() as u64;
    // Cross-version or legacy apps always receive full icon capture.
    let same_version = version == env!("CARGO_PKG_VERSION");
    let icon_skip = same_version.then_some(icon_skip).flatten();
    let unmodified = !(modifiers.shift || modifiers.ctrl || modifiers.alt || modifiers.win);
    let file_extension = file_policy
        .as_ref()
        .and_then(|_| policy_file_extension(&snapshot));
    let (defer_root, light_icons) = file_policy_modes(
        file_policy.as_ref(),
        file_extension,
        same_version,
        unmodified,
    );
    let (native_items, mut capture, mut session) = unsafe {
        capture_timed_with_file_options(
            menu,
            owner,
            lazy_submenus,
            icon_skip.as_ref(),
            defer_root,
            light_icons,
        )
    };
    if native_items.is_empty() {
        return None;
    }
    let request_id = next_request_id();
    capture.explorer_view = source_view(owner, x, y);
    capture.probe_us = probe_us;
    capture.shell_phases_us = snapshot.shell_phases_us(probe);
    capture.nilesoft_loaded = nilesoft_loaded();
    capture.sent_unix_us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64;
    let req = IpcRequest::ShowContextMenu {
        request_id,
        context: MenuContext {
            paths: snapshot.paths,
            directory: snapshot.directory,
            virtual_context: snapshot.virtual_context,
            targets: snapshot.targets,
            cursor_x: x,
            cursor_y: y,
            shift_down: modifiers.shift,
            ctrl_down: modifiers.ctrl,
            alt_down: modifiers.alt,
            win_down: modifiers.win,
            source_process: "explorer.exe".into(),
            window_class,
            native_items,
            capture: Some(Box::new(capture)),
        },
    };
    let response = PipeClient::request_popup_with_submenus(
        PIPE_NAME,
        &req,
        120,
        2_000,
        120_000,
        Some(&mut |index| session.expand(index)),
    )
    .ok()?;
    let return_command = flags & TPM_RETURNCMD.0 != 0;
    match response {
        IpcResponse::InvokeNative {
            request_id: id,
            command_id,
        } if id == request_id => {
            if !session.valid_command(command_id)
                || !unsafe { IsMenu(menu) }.as_bool()
                || unsafe { GetWindowThreadProcessId(owner, None) } != thread
            {
                // Never reopen or dispatch a different command after the UI was shown.
                return Some(BOOL(i32::from(!return_command)));
            }
            if return_command {
                return Some(BOOL(command_id as i32));
            }
            unsafe {
                PostMessageW(
                    Some(owner),
                    WM_COMMAND,
                    WPARAM(command_id as usize),
                    LPARAM(0),
                )
            }
            .ok()?;
            Some(BOOL(1))
        }
        IpcResponse::ExecutedCustom { request_id: id, .. }
        | IpcResponse::Dismissed { request_id: id }
            if id == request_id =>
        {
            Some(BOOL(i32::from(!return_command)))
        }
        _ => None,
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{TrackPopupMenu, TrackPopupMenuEx};

    fn snapshot_with(
        paths: &[&str],
        targets: Vec<TargetKind>,
        virtual_context: Option<arem_core::VirtualContext>,
    ) -> CapturedShellContext {
        CapturedShellContext {
            extended_verbs: false,
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            directory: Some(r"C:\Work".into()),
            virtual_context,
            targets,
            captured_at: Instant::now(),
            initialize_started_at: None,
            capture_finished_at: None,
            initialize_finished_at: None,
            query_at: None,
        }
    }

    #[test]
    fn file_policy_extensions_are_case_insensitive_and_switches_are_independent() {
        let policy = PopupFilePolicy {
            fast_menu_extensions: vec![" .PNG ".into(), "txt".into()],
            light_icon_extensions: vec!["TXT".into(), "jpeg".into()],
        };
        assert_eq!(
            file_policy_modes(Some(&policy), Some("png"), true, true),
            (true, false)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), Some("PNG"), true, true),
            (true, false)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), Some("TxT"), true, true),
            (true, true)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), Some("JPEG"), true, true),
            (false, true)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), Some("jpg"), true, true),
            (false, false)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), Some("png"), false, true),
            (false, false)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), Some("png"), true, false),
            (false, false)
        );
        assert_eq!(
            file_policy_modes(Some(&policy), None, true, true),
            (false, false)
        );
        assert_eq!(
            file_policy_modes(None, Some("txt"), true, true),
            (false, false)
        );
        let off = PopupFilePolicy::default();
        assert_eq!(
            file_policy_modes(Some(&off), Some("txt"), true, true),
            (false, false)
        );
        let blank = PopupFilePolicy {
            fast_menu_extensions: vec!["".into(), ".".into()],
            light_icon_extensions: Vec::new(),
        };
        assert_eq!(
            file_policy_modes(Some(&blank), Some("txt"), true, true),
            (false, false)
        );
    }

    #[test]
    fn file_policy_requires_one_plain_drive_absolute_local_file() {
        let file = |path: &str| snapshot_with(&[path], vec![TargetKind::File], None);
        assert_eq!(
            policy_file_extension(&file(r"C:\Work\Photo.PNG")),
            Some("PNG")
        );
        assert_eq!(policy_file_extension(&file(r"d:\a\b.psd")), Some("psd"));
        for rejected in [
            r"\\server\share\photo.png",
            r"//server/share/photo.png",
            r"\\?\C:\Work\photo.png",
            r"\\.\C:\Work\photo.png",
            r"C:photo.png",
            r"photo.png",
            r"C:\Work\photo.png\",
            r"C:\Work\photo.png:stream",
            r"C:\Work\noextension",
            r"C:\",
        ] {
            assert_eq!(policy_file_extension(&file(rejected)), None, "{rejected}");
        }
        assert_eq!(
            policy_file_extension(&snapshot_with(
                &[r"C:\Work\a.txt", r"C:\Work\b.txt"],
                vec![TargetKind::File, TargetKind::Multiple],
                None,
            )),
            None
        );
        assert_eq!(
            policy_file_extension(&snapshot_with(
                &[r"C:\Work\a.txt"],
                vec![TargetKind::File, TargetKind::Multiple],
                None,
            )),
            None
        );
        assert_eq!(
            policy_file_extension(&snapshot_with(
                &[r"C:\Work\photo.png"],
                vec![TargetKind::Directory],
                None,
            )),
            None
        );
        assert_eq!(
            policy_file_extension(&snapshot_with(
                &[r"C:\Work\photo.png"],
                vec![TargetKind::File],
                Some(arem_core::VirtualContext {
                    id: arem_core::VirtualFolder::Network,
                    count: 1,
                }),
            )),
            None
        );
        assert_eq!(
            policy_file_extension(&snapshot_with(&[], vec![], None)),
            None
        );
    }

    #[test]
    fn request_ids_distinguish_processes_and_overlapping_menus() {
        let first = next_request_id();
        assert_eq!(first >> 32, u64::from(std::process::id()));
        assert_ne!(first, next_request_id());
    }

    #[test]
    fn finds_and_restores_both_popup_imports_in_the_test_executable() {
        // Give the test executable ordinary imports of both APIs without opening a menu.
        let invalid = HMENU::default();
        let owner = HWND::default();
        assert_eq!(
            unsafe { TrackPopupMenuEx(invalid, TPM_RETURNCMD.0, 0, 0, owner, None) },
            BOOL(0)
        );
        assert_eq!(
            unsafe { TrackPopupMenu(invalid, TPM_RETURNCMD, 0, 0, None, owner, None) },
            BOOL(0)
        );

        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap();
        let image = Image::loaded(module).unwrap();
        let mut found = [false; 2];
        image.visit_popup_imports(|rva, import| {
            let address = image.address(rva, size_of::<usize>()).unwrap();
            let original = import.original().unwrap();
            let patch = PatchedSlot {
                base: image.base,
                address,
                original,
                hook: import.hook(),
                next: null_mut(),
            };
            assert_eq!(unsafe { image.read::<usize>(rva) }, Some(original));
            assert!(exchange_slot(&patch, true));
            let patched_address = unsafe { image.read::<usize>(rva) };
            assert!(exchange_slot(&patch, false));
            assert_eq!(patched_address, Some(patch.hook));
            assert_eq!(unsafe { image.read::<usize>(rva) }, Some(original));
            found[match import {
                PopupImport::Ex => 0,
                PopupImport::Classic => 1,
            }] = true;
        });
        assert_eq!(found, [true; 2]);
    }
}
