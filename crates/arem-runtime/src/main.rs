#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Lightweight resident runtime: Win32 menus, tray, taskbar and IPC without
//! GPUI. The binary deliberately links no graphics stack; the on-demand GPUI
//! compatibility renderer lives in `arem-app.exe --compat-server`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};

use arem_core::{
    COMPAT_PIPE_NAME, IpcRequest, IpcResponse, MenuContext, NativeRendererMode, PIPE_NAME,
    TaskbarMode, UiLocale,
};
use arem_runtime::native_bridge::{self, NativeMenuBridge, NativeTrialRun, PendingCustomAction};
use arem_runtime::service::{FolderScanner, RuntimeHost, RuntimeService, SettingsLoader};
use arem_runtime::settings::Settings;
use arem_runtime::ticket::PopupReply;
use arem_win::pipe::{BranchLoader, PopupWarmHint};
use arem_win::{PipeClient, PipeServer, TrayHandle};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

const COMPAT_RESPONSE_TIMEOUT_MS: u32 = 110_000;
const STOP_RESIDENT_CONNECT_TIMEOUT_MS: u32 = 400;
const STOP_RESIDENT_RESPONSE_TIMEOUT_MS: u32 = 2_000;
const STOP_RESIDENT_RELEASE_TIMEOUT: Duration = Duration::from_secs(10);
const COMPAT_STOP_CONNECT_TIMEOUT_MS: u32 = 120;
const COMPAT_STOP_RESPONSE_TIMEOUT_MS: u32 = 400;
const COMPAT_STOP_RELEASE_TIMEOUT: Duration = Duration::from_secs(3);
const COMPAT_RELOAD_CONNECT_TIMEOUT_MS: u32 = 120;
const COMPAT_RELOAD_RESPONSE_TIMEOUT_MS: u32 = 2_000;
const NO_DELEGATE_FLAG: &str = "--no-delegate";
const CLEANUP_SETTLE: Duration = Duration::from_millis(300);

/// Zero-argument maintenance commands used by the installer and uninstaller.
/// Every one of them runs against HKCU for the current user and never starts
/// GPUI, the tray, the taskbar listener or a resident pipe server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZeroArgCommand {
    MenuTimings,
    CheckIntegration,
    RegisterHook,
    UnregisterHook,
    EnableClassicMenu,
    DisableClassicMenu,
    RestartExplorer,
    StopResident,
    Cleanup,
}

impl ZeroArgCommand {
    fn parse(arg: &std::ffi::OsStr) -> Option<Self> {
        match arg.to_str()? {
            "--menu-timings" => Some(Self::MenuTimings),
            "--check-integration" => Some(Self::CheckIntegration),
            "--register-hook" => Some(Self::RegisterHook),
            "--unregister-hook" => Some(Self::UnregisterHook),
            "--enable-classic-menu" => Some(Self::EnableClassicMenu),
            "--disable-classic-menu" => Some(Self::DisableClassicMenu),
            "--restart-explorer" => Some(Self::RestartExplorer),
            "--stop-resident" => Some(Self::StopResident),
            "--cleanup" => Some(Self::Cleanup),
            _ => None,
        }
    }

    const fn flag(self) -> &'static str {
        match self {
            Self::MenuTimings => "--menu-timings",
            Self::CheckIntegration => "--check-integration",
            Self::RegisterHook => "--register-hook",
            Self::UnregisterHook => "--unregister-hook",
            Self::EnableClassicMenu => "--enable-classic-menu",
            Self::DisableClassicMenu => "--disable-classic-menu",
            Self::RestartExplorer => "--restart-explorer",
            Self::StopResident => "--stop-resident",
            Self::Cleanup => "--cleanup",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CliCommand {
    ZeroArg(ZeroArgCommand),
    CheckConfig(PathBuf),
}

/// Strictly parses the installer-facing commands. `--daemon`, `--edit` and the
/// other resident flags are intentionally not handled here.
fn parse_cli(args: &[std::ffi::OsString]) -> Result<Option<CliCommand>, String> {
    let Some(first) = args.first() else {
        return Ok(None);
    };
    if first.to_str() == Some("--check-config") {
        let [_, path] = args else {
            return Err("Usage: arem-runtime.exe --check-config <config.toml>".into());
        };
        let path = PathBuf::from(path);
        if path.as_os_str().is_empty() {
            return Err("Usage: arem-runtime.exe --check-config <config.toml>".into());
        }
        return Ok(Some(CliCommand::CheckConfig(path)));
    }
    let Some(command) = ZeroArgCommand::parse(first) else {
        return Ok(None);
    };
    if args.len() > 1 {
        return Err(format!("Usage: arem-runtime.exe {}", command.flag()));
    }
    Ok(Some(CliCommand::ZeroArg(command)))
}

/// Resident-mode flags (as opposed to the maintenance commands parsed above).
/// `--no-delegate` is the cross-binary anti-loop guard: neither resident
/// process may hand off to the other one when it is present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ResidentFlags {
    daemon: bool,
    editor: bool,
    preview: bool,
    no_delegate: bool,
}

fn parse_resident_flags(args: &[std::ffi::OsString]) -> ResidentFlags {
    let mut flags = ResidentFlags::default();
    for arg in args {
        if arg == "--daemon" || arg == "--runtime" {
            flags.daemon = true;
        } else if arg == "--edit" {
            flags.editor = true;
        } else if arg == "--preview-popup" {
            flags.preview = true;
        } else if arg == NO_DELEGATE_FLAG {
            flags.no_delegate = true;
        }
    }
    flags
}

fn run_cli(command: CliCommand) -> i32 {
    let result = match command {
        CliCommand::CheckConfig(path) => check_config(&path),
        CliCommand::ZeroArg(ZeroArgCommand::MenuTimings) => menu_timings(),
        CliCommand::ZeroArg(ZeroArgCommand::CheckIntegration) => check_integration(),
        CliCommand::ZeroArg(ZeroArgCommand::RegisterHook) => register_hook(),
        CliCommand::ZeroArg(ZeroArgCommand::UnregisterHook) => unregister_hook(),
        CliCommand::ZeroArg(ZeroArgCommand::EnableClassicMenu) => set_classic_menu(true),
        CliCommand::ZeroArg(ZeroArgCommand::DisableClassicMenu) => set_classic_menu(false),
        CliCommand::ZeroArg(ZeroArgCommand::RestartExplorer) => restart_explorer(),
        CliCommand::ZeroArg(ZeroArgCommand::StopResident) => stop_resident(),
        CliCommand::ZeroArg(ZeroArgCommand::Cleanup) => cleanup(),
    };
    match result {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            1
        }
    }
}

fn menu_timings() -> Result<(), String> {
    match PipeClient::request(PIPE_NAME, &IpcRequest::MenuTimings, 1_500) {
        Ok(IpcResponse::MenuTimings { rows }) => {
            for row in rows {
                println!("{row}");
            }
            Ok(())
        }
        _ => Err("Menu timings unavailable. Check that the Arem runtime is running.".into()),
    }
}

fn check_integration() -> Result<(), String> {
    let status = arem_win::query_hook_status();
    println!("Arem optional Folder handler: {}", status.folder_handler);
    println!(
        "Arem COM registered: {}\nArem handlers complete: {}\nArem DLL present: {}",
        status.com_registered, status.handlers_registered, status.dll_exists_on_disk
    );
    let Some(shared) = status.shared_handlers else {
        return Err("Nilesoft Shell registration overlap: unknown".into());
    };
    if shared.is_empty() {
        println!("Nilesoft Shell registration overlap: 0");
    } else {
        println!(
            "Nilesoft Shell registration overlap: {} ({})",
            shared.len(),
            shared.join(", ")
        );
    }
    println!("Registration only. Loaded Explorer modules were not checked.");
    Ok(())
}

fn check_config(path: &Path) -> Result<(), String> {
    match Settings::read_file(path, false) {
        Ok(settings) => {
            let expanded = settings.expanded();
            println!(
                "OK: {} top-level items, {} native rules",
                expanded.core.items.len(),
                expanded.core.native_rules.len()
            );
            Ok(())
        }
        Err(error) => Err(error.get(UiLocale::EnUs).to_owned()),
    }
}

/// The hook DLL always ships next to `arem-runtime.exe`; never search PATH.
fn locate_hook_dll(runtime: &Path) -> Result<PathBuf, String> {
    let dll = runtime.with_file_name("arem_hook.dll");
    if dll.is_file() {
        Ok(dll)
    } else {
        Err(format!(
            "arem_hook.dll was not found next to {}",
            runtime.display()
        ))
    }
}

fn register_hook() -> Result<(), String> {
    let runtime = std::env::current_exe()
        .map_err(|error| format!("Could not locate arem-runtime.exe: {error}"))?;
    let dll = locate_hook_dll(&runtime)?;
    arem_win::register_hook_dll(&dll).map_err(|error| error.to_string())?;
    println!("Registered {}", dll.display());
    Ok(())
}

fn unregister_hook() -> Result<(), String> {
    arem_win::unregister_hook_dll().map_err(|error| error.to_string())?;
    println!("Unregistered the Arem shell hook and restored the previous menu setting.");
    Ok(())
}

fn set_classic_menu(enabled: bool) -> Result<(), String> {
    arem_win::set_win11_classic_menu(enabled).map_err(|error| error.to_string())?;
    println!(
        "Windows 11 classic context menu {}.",
        if enabled { "enabled" } else { "disabled" }
    );
    Ok(())
}

fn restart_explorer() -> Result<(), String> {
    arem_win::restart_explorer().map_err(|error| error.to_string())?;
    println!("Explorer restarted.");
    Ok(())
}

fn cleanup_dll_paths(registered: Option<String>, sibling: Option<PathBuf>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let candidates = registered.map(PathBuf::from).into_iter().chain(sibling);
    for path in candidates {
        if path.as_os_str().is_empty()
            || paths
                .iter()
                .any(|existing| arem_win::same_windows_path(existing, &path))
        {
            continue;
        }
        paths.push(path);
    }
    paths
}

/// One-step cleanup for portable/installer uninstallation: remembers the
/// registered DLL, unregisters the hook and owned classic menu, removes an
/// Arem startup entry, stops the resident runtime, restarts Explorer, and
/// reports whether the old hook DLL is still locked.
fn cleanup() -> Result<(), String> {
    let status = arem_win::query_hook_status();
    let sibling = std::env::current_exe()
        .ok()
        .map(|runtime| runtime.with_file_name("arem_hook.dll"));
    let check_paths = cleanup_dll_paths(status.dll_path, sibling);

    let mut errors = Vec::new();
    if let Err(error) = unregister_hook() {
        errors.push(error);
    }
    match arem_win::remove_arem_startup() {
        Ok(true) => println!("Removed the Arem startup entry."),
        Ok(false) => {}
        Err(error) => errors.push(format!("Could not remove the Arem startup entry: {error}")),
    }
    if let Err(error) = stop_resident() {
        errors.push(error);
    }
    if let Err(error) = restart_explorer() {
        errors.push(error);
    }
    std::thread::sleep(CLEANUP_SETTLE);
    if check_paths.is_empty() {
        println!("No hook DLL path to check.");
    }
    for path in &check_paths {
        let lockers = arem_win::find_locking_processes(path);
        if lockers.is_empty() {
            println!(
                "{} is no longer locked and is safe to delete or update.",
                path.display()
            );
        } else {
            println!(
                "{} is still locked by: {}",
                path.display(),
                lockers.join(", ")
            );
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

/// Asks the resident `arem-runtime.exe`/`arem-app.exe` to exit through the
/// same graceful tray-exit path and waits for the named pipe to be released.
fn stop_resident() -> Result<(), String> {
    stop_resident_for(PIPE_NAME, COMPAT_PIPE_NAME, STOP_RESIDENT_RELEASE_TIMEOUT)
}

fn stop_resident_for(
    pipe_name: &str,
    compat_pipe_name: &str,
    release_timeout: Duration,
) -> Result<(), String> {
    let result = stop_resident_in(pipe_name, release_timeout);
    // The compatibility renderer is a companion process on its own pipe. Stop
    // it best-effort so `--stop-resident` cannot leave it behind.
    if !stop_compat_server_in(
        compat_pipe_name,
        COMPAT_STOP_CONNECT_TIMEOUT_MS,
        COMPAT_STOP_RESPONSE_TIMEOUT_MS,
        COMPAT_STOP_RELEASE_TIMEOUT,
    ) {
        tracing::warn!(
            pipe = compat_pipe_name,
            "The Arem compatibility renderer did not release its named pipe in time"
        );
    }
    result
}

fn stop_resident_in(pipe_name: &str, release_timeout: Duration) -> Result<(), String> {
    // A missing or already stopped resident is an idempotent success so an
    // installer can retry without failing the upgrade.
    if PipeClient::request(
        pipe_name,
        &IpcRequest::Ping { popup: None },
        STOP_RESIDENT_CONNECT_TIMEOUT_MS,
    )
    .is_err()
    {
        println!("Arem resident runtime is not running.");
        return Ok(());
    }
    let _ = PipeClient::request(
        pipe_name,
        &IpcRequest::StopResident,
        STOP_RESIDENT_RESPONSE_TIMEOUT_MS,
    );
    if wait_for_pipe_release(pipe_name, release_timeout) {
        println!("Arem resident runtime stopped.");
        Ok(())
    } else {
        Err(
            "The Arem resident runtime did not release its named pipe in time; close it from the tray and retry."
                .into(),
        )
    }
}

fn wait_for_pipe_release(pipe_name: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        // Claiming and immediately dropping the first pipe instance proves the
        // previous owner is gone without touching any other process.
        if let Ok(Some(listener)) = PipeServer::try_bind(pipe_name) {
            drop(listener);
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Best-effort stop for an optional companion pipe server. Returns `true` when
/// the pipe is absent, already released, or released within `release_timeout`.
fn stop_compat_server_in(
    pipe_name: &str,
    connect_timeout_ms: u32,
    response_timeout_ms: u32,
    release_timeout: Duration,
) -> bool {
    if PipeClient::request(
        pipe_name,
        &IpcRequest::Ping { popup: None },
        connect_timeout_ms,
    )
    .is_err()
    {
        return true;
    }
    let _ = PipeClient::request(pipe_name, &IpcRequest::StopResident, response_timeout_ms);
    wait_for_pipe_release(pipe_name, release_timeout)
}

fn notify_compat_stop(pipe_name: &str) {
    // Short bounded timeout: shutdown must never wait on a hung companion.
    let _ = PipeClient::request_with_timeouts(
        pipe_name,
        &IpcRequest::StopResident,
        COMPAT_STOP_CONNECT_TIMEOUT_MS,
        Some(COMPAT_STOP_RESPONSE_TIMEOUT_MS),
    );
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match parse_cli(&args) {
        Ok(Some(command)) => std::process::exit(run_cli(command)),
        Ok(None) => {}
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    }

    let resident = parse_resident_flags(&args);
    let daemon = resident.daemon;
    let editor = resident.editor;
    let preview = resident.preview;
    // Editors and previews belong to arem-app.exe. Never bind the resident pipe
    // for a delegated one-shot process.
    if editor {
        spawn_app("--edit");
        return;
    }
    if preview {
        spawn_app("--preview-popup");
        return;
    }
    if daemon && !wait_for_previous() {
        return;
    }
    // When the GPUI resident renderer is explicitly configured, hand the
    // resident service to arem-app.exe. Corrupt settings, a missing sibling or
    // the anti-loop guard leave this lightweight process resident instead.
    if daemon && delegate_to_app(Settings::load().ok().as_ref(), resident.no_delegate) {
        return;
    }

    let listener = match PipeServer::try_bind(PIPE_NAME) {
        Ok(Some(listener)) => listener,
        Ok(None) => {
            if !daemon {
                let request = IpcRequest::OpenStudio;
                let _ = PipeClient::request(PIPE_NAME, &request, 1_500);
            }
            return;
        }
        Err(error) => {
            tracing::error!(%error, "Could not claim the Arem runtime pipe");
            return;
        }
    };

    init_tracing();
    let (settings, load_error) = load_settings();
    let host = Arc::new(RuntimeHostImpl::new(app_exe()));
    let service = Arc::new(RuntimeService::with_parts(
        settings,
        host.clone(),
        default_loader(),
        default_scanner(),
    ));
    host.attach_service(&service);
    let (quit_sender, quit_receiver) = mpsc::channel();
    host.set_quit_sender(quit_sender);
    // Install the warm-hint listener before the tray or pipe can wake the main
    // thread, so a very early `StopResident` or tray exit is never lost.
    let warm_hint = PopupWarmHint::listen();

    let (tray, events) = match TrayHandle::spawn() {
        Ok((tray, events)) => (Some(tray), Some(events)),
        Err(error) => {
            tracing::error!(%error, "Could not start the Arem tray");
            (None, None)
        }
    };
    host.set_tray(tray);

    let server = match listener.serve_with_submenus({
        let service = service.clone();
        move |request, load| service.handle(request, load)
    }) {
        Ok(server) => server,
        Err(error) => {
            tracing::error!(%error, "Could not serve the Arem runtime pipe");
            return;
        }
    };
    service.start();
    if load_error {
        tracing::warn!("Using Nilesoft defaults because the configuration could not be read");
    }

    if let Some(events) = events {
        let service = service.clone();
        let host = Arc::clone(&host);
        let _ = std::thread::Builder::new()
            .name("arem-runtime-tray".into())
            .spawn(move || {
                for event in events {
                    if service.handle_tray(event) {
                        host.request_exit();
                        break;
                    }
                }
            });
    }

    // No GPUI loop owns this process. Wait without any periodic timer: either
    // the one-shot menu warm hint or an exit request wakes the main thread.
    // `StopResident` signals both the warm hint and `quit_sender`.
    let mut prewarm_from_hint = false;
    if !service.exit_requested()
        && let Some(hint) = warm_hint.as_ref()
    {
        prewarm_from_hint = hint.wait(u32::MAX);
    }
    drop(warm_hint);
    if service.exit_requested() {
        service.shutdown();
        drop(server);
        return;
    }
    if prewarm_from_hint {
        service.try_early_prewarm();
    }
    // Pure blocking wait: the idle resident consumes zero periodic wakeups.
    let _ = quit_receiver.recv();
    service.shutdown();
    drop(server);
}

fn load_settings() -> (Settings, bool) {
    match Settings::load() {
        Ok(settings) => (settings, false),
        Err(error) => {
            tracing::warn!(?error, "Could not read the Arem configuration");
            (Settings::default(), true)
        }
    }
}

fn default_loader() -> SettingsLoader {
    Arc::new(|| Settings::load().map_err(|error| error.get(UiLocale::EnUs).to_owned()))
}

fn default_scanner() -> FolderScanner {
    Arc::new(|settings| arem_runtime::folders::scan_settings(settings, None))
}

fn app_exe() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name("arem-app.exe");
    path.is_file().then_some(path)
}

/// Pure delegation policy for `arem-runtime.exe --runtime`/`--daemon`. Only an
/// explicit GPUI resident choice (`native_renderer = "off"`) hands off to
/// `arem-app.exe`; unreadable settings, a missing sibling or the anti-loop
/// guard keep the lightweight runtime resident.
fn should_delegate_to_app(
    settings: Option<&Settings>,
    no_delegate: bool,
    app_exists: bool,
) -> bool {
    !no_delegate
        && app_exists
        && settings.is_some_and(|settings| settings.core.behavior.native_renderer.is_off())
}

fn app_delegation_args(pid: u32) -> [String; 3] {
    [
        "--runtime".into(),
        format!("--after-pid={pid}"),
        NO_DELEGATE_FLAG.into(),
    ]
}

fn spawn_app_resident(path: &Path) -> bool {
    let mut command = std::process::Command::new(path);
    command.args(app_delegation_args(std::process::id()));
    match command.spawn() {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(%error, "Could not hand the resident service to arem-app.exe");
            false
        }
    }
}

fn delegate_to_app(settings: Option<&Settings>, no_delegate: bool) -> bool {
    let app = app_exe();
    if !should_delegate_to_app(settings, no_delegate, app.is_some()) {
        return false;
    }
    let Some(app) = app else {
        return false;
    };
    match PipeServer::try_bind(PIPE_NAME) {
        Ok(Some(listener)) => drop(listener),
        // Another resident instance already owns the name and handles requests.
        Ok(None) | Err(_) => return false,
    }
    spawn_app_resident(&app)
}

fn studio_running() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows::core::PCWSTR;
    let title: Vec<u16> = "Arem Studio\0".encode_utf16().collect();
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) }
        && !hwnd.is_invalid()
    {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
        return true;
    }
    false
}

fn spawn_app(arg: &str) {
    let Some(path) = app_exe() else {
        tracing::warn!(arg, "arem-app.exe is not next to the runtime");
        return;
    };
    let mut command = std::process::Command::new(path);
    command.arg(arg);
    if arg == "--preview-popup" {
        // The runtime owns PIPE_NAME: keep the delegated preview out of the
        // resident-service path so it cannot re-forward itself in a loop.
        command.arg("--standalone-studio");
    }
    match command.spawn() {
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, arg, "Could not start arem-app.exe"),
    }
}

fn wait_for_previous() -> bool {
    let Some(pid) = std::env::args_os().find_map(|arg| {
        arg.to_str()?
            .strip_prefix("--after-pid=")?
            .parse::<u32>()
            .ok()
    }) else {
        return true;
    };
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return true;
        };
        let result = WaitForSingleObject(process, 10_000);
        let _ = CloseHandle(process);
        result == WAIT_OBJECT_0
    }
}

fn init_tracing() {
    use tracing_subscriber::{filter::Targets, prelude::*};
    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.parse::<Targets>().ok())
        .unwrap_or_else(|| {
            Targets::new()
                .with_default(tracing::Level::WARN)
                .with_target("arem_runtime", tracing::Level::INFO)
        });
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .try_init();
}

fn custom_first_configured(extensions: &[String]) -> bool {
    extensions
        .iter()
        .any(|extension| !extension.trim().eq_ignore_ascii_case(":slow"))
}

/// Process-owned side effects for [`RuntimeService`].
struct RuntimeHostImpl {
    tray: Mutex<Option<TrayHandle>>,
    taskbar: Mutex<Option<arem_win::taskbar::TaskbarListener>>,
    service: OnceLock<Weak<RuntimeService>>,
    app: Option<PathBuf>,
    compat_launch: Mutex<Option<Instant>>,
    compat_pipe: String,
    compat_shutdown_notified: AtomicBool,
    quit_sender: Mutex<Option<mpsc::Sender<()>>>,
}

impl RuntimeHostImpl {
    fn new(app: Option<PathBuf>) -> Self {
        Self {
            tray: Mutex::new(None),
            taskbar: Mutex::new(None),
            service: OnceLock::new(),
            app,
            compat_launch: Mutex::new(None),
            compat_pipe: COMPAT_PIPE_NAME.to_owned(),
            compat_shutdown_notified: AtomicBool::new(false),
            quit_sender: Mutex::new(None),
        }
    }

    fn attach_service(&self, service: &Arc<RuntimeService>) {
        let _ = self.service.set(Arc::downgrade(service));
    }

    fn set_tray(&self, tray: Option<TrayHandle>) {
        *self.tray.lock().unwrap_or_else(|error| error.into_inner()) = tray;
    }

    fn set_quit_sender(&self, sender: mpsc::Sender<()>) {
        *self
            .quit_sender
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(sender);
    }

    fn wake_exit(&self) {
        if let Some(sender) = self
            .quit_sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            let _ = sender.send(());
        }
        // Also wake a main thread blocked on the prewarm hint event.
        PopupWarmHint::signal();
    }

    fn apply_tray(&self, settings: &Settings, enabled: bool) {
        let tray = self.tray.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(tray) = tray.as_ref() {
            tray.set_locale(settings.core.behavior.locale);
            tray.set_enabled(enabled);
        }
    }

    fn apply_taskbar(&self, settings: &Settings, enabled: bool) {
        let mut taskbar = self
            .taskbar
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *taskbar = None;
        let behavior = settings.core.behavior.clone();
        let custom_first = custom_first_configured(&behavior.custom_first_extensions)
            && behavior.native_renderer == NativeRendererMode::Enabled
            && behavior.show_native_items
            && native_bridge::native_taskbar_eligible(settings);
        if !enabled || (behavior.taskbar_menu == TaskbarMode::Off && !custom_first) {
            return;
        }
        let Some(service) = self.service.get().and_then(Weak::upgrade) else {
            return;
        };
        let started = if custom_first {
            let custom_service = service.clone();
            let prepare_service = service.clone();
            let send_service = service;
            arem_win::taskbar::TaskbarListener::start_with_custom_first_and_prepare(
                behavior,
                move || prepare_service.try_early_prewarm(),
                move |context| send_service.show_taskbar(&context),
                move |context| custom_service.show_custom_first(&context),
            )
        } else {
            arem_win::taskbar::TaskbarListener::start(behavior, move |context| {
                service.show_taskbar(&context);
            })
        };
        match started {
            Ok(listener) => *taskbar = Some(listener),
            Err(error) => tracing::warn!(%error, "Could not start the taskbar runtime menu"),
        }
    }

    fn ensure_compat_server(&self, budget: Duration) -> Result<&Path, String> {
        let app = self
            .app
            .as_deref()
            .filter(|path| path.is_file())
            .ok_or_else(|| "arem-app.exe is not next to the runtime".to_owned())?;
        let probe_ms = budget.as_millis().clamp(1, 120) as u32;
        // A reachable compatibility server needs no extra process.
        if PipeClient::request(
            &self.compat_pipe,
            &IpcRequest::Ping { popup: None },
            probe_ms,
        )
        .is_ok()
        {
            return Ok(app);
        }
        let mut launch = self
            .compat_launch
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if launch.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
            let mut command = std::process::Command::new(app);
            command.arg("--compat-server");
            match command.spawn() {
                Ok(_) => {
                    *launch = Some(Instant::now());
                    // The pipe is bound before GPUI starts; a short pause avoids
                    // a needless connect retry storm.
                    std::thread::sleep(budget.min(Duration::from_millis(40)) / 4);
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(app)
    }
}

impl RuntimeHost for RuntimeHostImpl {
    fn launch_studio(&self) {
        if studio_running() {
            return;
        }
        spawn_app("--edit");
    }

    fn launch_preview(&self) {
        spawn_app("--preview-popup");
    }

    fn show_compat(
        &self,
        request_id: u64,
        context: &MenuContext,
        first_show: Duration,
        load: &mut BranchLoader<'_>,
    ) -> Result<IpcResponse, String> {
        if first_show < Duration::from_millis(50) {
            return Err("not enough time left for the compatibility renderer".into());
        }
        self.ensure_compat_server(first_show)?;
        let first_ms = first_show.as_millis().clamp(1, 1_200) as u32;
        let request = IpcRequest::ShowContextMenu {
            request_id,
            context: context.clone(),
        };
        PipeClient::request_popup_with_submenus(
            &self.compat_pipe,
            &request,
            first_ms,
            first_ms,
            COMPAT_RESPONSE_TIMEOUT_MS,
            Some(load),
        )
        .map_err(|error| error.to_string())
    }

    fn native_popup(
        &self,
        bridge: &mut NativeMenuBridge,
        context: &MenuContext,
        settings: &Settings,
        reply: PopupReply,
        receiver: mpsc::Receiver<IpcResponse>,
        stopping: &AtomicBool,
        load: &mut BranchLoader<'_>,
    ) -> NativeTrialRun {
        native_bridge::run_default_native_trial_popup(
            bridge, context, settings, reply, receiver, stopping, load,
        )
    }

    fn prewarm_native_popup(&self, settings: &Settings) {
        arem_win::native_menu::prewarm_popup_host_for_locale(
            &settings.core.theme,
            settings.core.behavior.locale,
        );
    }

    fn execute_custom(&self, pending: PendingCustomAction) {
        let _ = std::thread::Builder::new()
            .name("arem-runtime-command".into())
            .spawn(move || {
                if let Err(error) = NativeMenuBridge::execute_custom_windows(&pending) {
                    tracing::warn!(rule_id = %pending.rule_id, %error, "Runtime menu command failed");
                }
            });
    }

    fn apply_settings(&self, settings: &Settings, enabled: bool) {
        self.apply_tray(settings, enabled);
        self.apply_taskbar(settings, enabled);
    }

    fn request_exit(&self) {
        self.wake_exit();
    }

    fn notify_compat_reload(&self) {
        let pipe = self.compat_pipe.clone();
        let spawned = std::thread::Builder::new()
            .name("arem-compat-reload".into())
            .spawn(move || {
                let _ = PipeClient::request_with_timeouts(
                    &pipe,
                    &IpcRequest::ReloadConfig,
                    COMPAT_RELOAD_CONNECT_TIMEOUT_MS,
                    Some(COMPAT_RELOAD_RESPONSE_TIMEOUT_MS),
                );
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "Could not notify the compatibility renderer about the reload");
        }
    }

    fn shutdown(&self) {
        *self
            .taskbar
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        *self.tray.lock().unwrap_or_else(|error| error.into_inner()) = None;
        // Best-effort, bounded notification so a running compatibility renderer
        // exits with the resident runtime instead of staying behind.
        if !self.compat_shutdown_notified.swap(true, Ordering::AcqRel) {
            notify_compat_stop(&self.compat_pipe);
        }
        // The reusable native popup host owns a hidden window and a worker thread once
        // prewarmed or shown; tear both down so the process exits clean.
        arem_win::native_menu::shutdown_warm_popup_host();
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicBool, Ordering};

    use arem_win::PipeServer;

    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn custom_first_ignores_slow_learning_token() {
        assert!(!custom_first_configured(&[]));
        for token in [":slow", " :SLOW ", "\t:Slow"] {
            assert!(!custom_first_configured(&[token.into()]), "{token:?}");
        }
        assert!(custom_first_configured(&[":slow".into(), ".TXT".into()]));
        assert!(custom_first_configured(&[
            " :slow ".into(),
            ":images".into()
        ]));
        assert!(custom_first_configured(&[" :multi ".into()]));
    }

    #[test]
    fn parses_every_zero_argument_maintenance_command_strictly() {
        for (flag, expected) in [
            ("--menu-timings", ZeroArgCommand::MenuTimings),
            ("--check-integration", ZeroArgCommand::CheckIntegration),
            ("--register-hook", ZeroArgCommand::RegisterHook),
            ("--unregister-hook", ZeroArgCommand::UnregisterHook),
            ("--enable-classic-menu", ZeroArgCommand::EnableClassicMenu),
            ("--disable-classic-menu", ZeroArgCommand::DisableClassicMenu),
            ("--restart-explorer", ZeroArgCommand::RestartExplorer),
            ("--stop-resident", ZeroArgCommand::StopResident),
            ("--cleanup", ZeroArgCommand::Cleanup),
        ] {
            assert_eq!(
                parse_cli(&args(&[flag])),
                Ok(Some(CliCommand::ZeroArg(expected))),
                "{flag}"
            );
            let error = parse_cli(&args(&[flag, "unexpected"])).unwrap_err();
            assert!(error.starts_with("Usage: arem-runtime.exe "), "{flag}");
        }
    }

    #[test]
    fn parses_check_config_and_ignores_resident_flags() {
        assert_eq!(
            parse_cli(&args(&["--check-config", "config.toml"])),
            Ok(Some(CliCommand::CheckConfig(PathBuf::from("config.toml"))))
        );
        assert!(parse_cli(&args(&["--check-config"])).is_err());
        assert!(parse_cli(&args(&["--check-config", "a", "b"])).is_err());
        for resident in [
            "--daemon",
            "--runtime",
            "--edit",
            "--preview-popup",
            "--after-pid=12",
            "--no-delegate",
        ] {
            assert_eq!(parse_cli(&args(&[resident])), Ok(None), "{resident}");
        }
        assert_eq!(parse_cli(&[]), Ok(None));
        assert_eq!(
            parse_cli(&[OsString::from("--daemon"), OsString::from("--after-pid=12")]),
            Ok(None)
        );
    }

    #[test]
    fn parses_resident_flags_and_anti_loop_guard() {
        let flags = parse_resident_flags(&args(&["--runtime", "--after-pid=7", "--no-delegate"]));
        assert!(flags.daemon);
        assert!(flags.no_delegate);
        assert!(!flags.editor);
        assert!(!flags.preview);

        let flags = parse_resident_flags(&args(&["--daemon"]));
        assert!(flags.daemon);
        assert!(!flags.no_delegate);

        let flags = parse_resident_flags(&args(&["--edit", "--preview-popup"]));
        assert!(flags.editor);
        assert!(flags.preview);
        assert!(!flags.daemon);

        let flags = parse_resident_flags(&[]);
        assert_eq!(flags, ResidentFlags::default());
        assert!(!flags.daemon && !flags.editor && !flags.preview && !flags.no_delegate);
    }

    fn settings_with_renderer(mode: NativeRendererMode) -> Settings {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = mode;
        settings
    }

    #[test]
    fn runtime_delegates_to_app_only_for_explicit_gpui_off() {
        for mode in [
            NativeRendererMode::Off,
            NativeRendererMode::TrialLocalFiles,
            NativeRendererMode::Enabled,
        ] {
            let settings = settings_with_renderer(mode);
            assert_eq!(
                should_delegate_to_app(Some(&settings), false, true),
                mode.is_off(),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn corrupt_settings_or_missing_app_keep_runtime_resident() {
        let off = settings_with_renderer(NativeRendererMode::Off);
        let corrupt = Settings::from_toml("[behavior\nnative_renderer = \"off\"").ok();
        assert!(corrupt.is_none(), "the fixture must be corrupt TOML");
        assert!(
            !should_delegate_to_app(corrupt.as_ref(), false, true),
            "corrupt or unreadable settings must fail open to the runtime"
        );
        assert!(
            !should_delegate_to_app(Some(&off), false, false),
            "a missing arem-app.exe must keep the runtime resident"
        );
    }

    #[test]
    fn anti_loop_guard_stops_runtime_from_delegating_back_to_app() {
        let off = settings_with_renderer(NativeRendererMode::Off);
        assert!(!should_delegate_to_app(Some(&off), true, true));
    }

    #[test]
    fn runtime_delegation_args_handoff_and_loop_guard() {
        let args = app_delegation_args(42);
        assert_eq!(
            args,
            [
                "--runtime".to_owned(),
                "--after-pid=42".to_owned(),
                "--no-delegate".to_owned(),
            ]
        );
    }

    #[test]
    fn locates_the_hook_only_next_to_the_runtime() {
        assert!(locate_hook_dll(Path::new(r"C:\Arem\missing\arem-runtime.exe")).is_err());
        let dir = std::env::temp_dir().join(format!("arem-cli-hook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = dir.join("arem-runtime.exe");
        std::fs::write(&runtime, b"").unwrap();
        assert!(locate_hook_dll(&runtime).is_err());
        let dll = dir.join("arem_hook.dll");
        std::fs::write(&dll, b"").unwrap();
        assert_eq!(locate_hook_dll(&runtime).unwrap(), dll);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cleanup_checks_registered_and_sibling_dll_once() {
        assert_eq!(
            cleanup_dll_paths(
                Some(r"D:\Old\arem_hook.dll".into()),
                Some(PathBuf::from(r"d:/old/AREM_HOOK.DLL")),
            )
            .len(),
            1
        );
        assert_eq!(
            cleanup_dll_paths(
                Some(r"D:\Old\arem_hook.dll".into()),
                Some(PathBuf::from(r"D:\New\arem_hook.dll")),
            )
            .len(),
            2
        );
        assert!(cleanup_dll_paths(None, None).is_empty());
    }

    #[test]
    fn stop_resident_is_idempotent_when_nothing_is_listening() {
        let name = format!(
            r"\\.\pipe\arem-stop-absent-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        assert!(stop_resident_in(&name, Duration::from_millis(100)).is_ok());
    }

    #[test]
    fn stop_resident_requests_a_graceful_exit_and_waits_for_the_pipe() {
        let name = format!(
            r"\\.\pipe\arem-stop-present-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let requested = Arc::new(AtomicBool::new(false));
        let mut server = PipeServer::try_bind(&name)
            .unwrap()
            .unwrap()
            .serve({
                let requested = Arc::clone(&requested);
                move |request| {
                    if request == IpcRequest::StopResident {
                        requested.store(true, Ordering::Release);
                    }
                    IpcResponse::Ack
                }
            })
            .unwrap();
        std::thread::scope(|scope| {
            let client = scope.spawn(|| stop_resident_in(&name, Duration::from_secs(5)));
            let deadline = Instant::now() + Duration::from_secs(5);
            while !requested.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                requested.load(Ordering::Acquire),
                "the resident never received StopResident"
            );
            // Model the resident's graceful teardown: stop owning the pipe.
            server.shutdown();
            let result = client.join().unwrap();
            assert!(result.is_ok(), "{result:?}");
        });
    }

    fn unique_pipe(tag: &str) -> String {
        format!(
            r"\\.\pipe\arem-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )
    }

    fn stop_server(pipe_name: &str, requested: Arc<AtomicBool>) -> PipeServer {
        PipeServer::try_bind(pipe_name)
            .unwrap()
            .unwrap()
            .serve(move |request| {
                if request == IpcRequest::StopResident {
                    requested.store(true, Ordering::Release);
                }
                IpcResponse::Ack
            })
            .unwrap()
    }

    fn wait_for_flag(flag: &AtomicBool, message: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !flag.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(flag.load(Ordering::Acquire), "{message}");
    }

    #[test]
    fn stop_resident_also_stops_an_absent_or_running_compat_server() {
        assert!(stop_compat_server_in(
            &unique_pipe("compat-absent"),
            30,
            30,
            Duration::from_millis(50),
        ));

        let primary = unique_pipe("primary-present");
        let compat = unique_pipe("compat-present");
        let primary_requested = Arc::new(AtomicBool::new(false));
        let compat_requested = Arc::new(AtomicBool::new(false));
        let mut primary_server = stop_server(&primary, Arc::clone(&primary_requested));
        let mut compat_server = stop_server(&compat, Arc::clone(&compat_requested));
        std::thread::scope(|scope| {
            let client =
                scope.spawn(|| stop_resident_for(&primary, &compat, Duration::from_secs(5)));
            wait_for_flag(
                &primary_requested,
                "the resident never received StopResident",
            );
            primary_server.shutdown();
            wait_for_flag(
                &compat_requested,
                "the compatibility renderer never received StopResident",
            );
            compat_server.shutdown();
            let result = client.join().unwrap();
            assert!(result.is_ok(), "{result:?}");
        });
    }

    #[test]
    fn stop_resident_skips_absent_compat_pipe_without_error() {
        let primary = unique_pipe("stop-primary-absent");
        let compat = unique_pipe("stop-compat-absent");
        assert!(stop_resident_for(&primary, &compat, Duration::from_millis(100)).is_ok());
    }

    #[test]
    fn runtime_host_shutdown_notifies_running_compat_server() {
        let compat = unique_pipe("compat-shutdown");
        let requested = Arc::new(AtomicBool::new(false));
        let _server = stop_server(&compat, Arc::clone(&requested));
        let mut host = RuntimeHostImpl::new(None);
        host.compat_pipe = compat;
        let started = Instant::now();
        host.shutdown();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown must not block on the compatibility renderer"
        );
        assert!(
            requested.load(Ordering::Acquire),
            "shutdown must notify the compatibility renderer"
        );
    }

    #[test]
    fn runtime_host_shutdown_without_compat_server_is_bounded() {
        let mut host = RuntimeHostImpl::new(None);
        host.compat_pipe = unique_pipe("compat-shutdown-absent");
        let started = Instant::now();
        host.shutdown();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown without a compatibility renderer must stay short"
        );
    }

    #[test]
    fn runtime_host_reload_notifies_compat_server_asynchronously() {
        let compat = unique_pipe("compat-reload");
        let requested = Arc::new(AtomicBool::new(false));
        let _server = PipeServer::try_bind(&compat)
            .unwrap()
            .unwrap()
            .serve({
                let requested = Arc::clone(&requested);
                move |request| {
                    if request == IpcRequest::ReloadConfig {
                        requested.store(true, Ordering::Release);
                        // A synchronous notification would stall for this response.
                        std::thread::sleep(Duration::from_millis(300));
                        IpcResponse::ReloadResult {
                            ok: true,
                            error: None,
                        }
                    } else {
                        IpcResponse::Ack
                    }
                }
            })
            .unwrap();
        let mut host = RuntimeHostImpl::new(None);
        host.compat_pipe = compat;
        let started = Instant::now();
        host.notify_compat_reload();
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "hot reload must not wait for the compatibility renderer"
        );
        wait_for_flag(
            &requested,
            "the compatibility renderer never received ReloadConfig",
        );
    }

    #[test]
    fn runtime_host_reload_without_compat_server_is_async() {
        let mut host = RuntimeHostImpl::new(None);
        host.compat_pipe = unique_pipe("compat-reload-absent");
        let started = Instant::now();
        host.notify_compat_reload();
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "hot reload must not wait for an absent compatibility renderer"
        );
    }

    #[test]
    fn stop_resident_wakes_the_quit_channel_immediately() {
        let mut host = RuntimeHostImpl::new(None);
        host.compat_pipe = unique_pipe("compat-exit");
        let (quit_sender, quit_receiver) = mpsc::channel();
        host.set_quit_sender(quit_sender);
        let host: Arc<dyn RuntimeHost> = Arc::new(host);
        let service = RuntimeService::with_parts(
            Settings::default(),
            host,
            Arc::new(|| Ok(Settings::default())),
            Arc::new(|_| arem_runtime::folders::Index::default()),
        );
        let mut loader = |_| vec![];
        assert_eq!(
            service.handle(IpcRequest::StopResident, &mut loader),
            IpcResponse::Ack
        );
        assert!(service.exit_requested());
        assert!(
            quit_receiver.recv_timeout(Duration::from_secs(1)).is_ok(),
            "StopResident must wake the main loop without polling"
        );
    }
}
