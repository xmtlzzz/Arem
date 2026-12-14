#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Lightweight resident runtime: Win32 menus, tray, taskbar and IPC without
//! GPUI. The binary deliberately links no graphics stack; the on-demand GPUI
//! compatibility renderer lives in `arem-app.exe --compat-server`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};

use arem_core::{IpcRequest, IpcResponse, MenuContext, PIPE_NAME, TaskbarMode, UiLocale};
use arem_runtime::native_bridge::{self, NativeMenuBridge, NativeTrialRun, PendingCustomAction};
use arem_runtime::service::{FolderScanner, RuntimeHost, RuntimeService, SettingsLoader};
use arem_runtime::settings::Settings;
use arem_runtime::ticket::PopupReply;
use arem_win::pipe::BranchLoader;
use arem_win::{PipeClient, PipeServer, TrayHandle};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

const COMPAT_RESPONSE_TIMEOUT_MS: u32 = 110_000;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--menu-timings")) {
        if args.next().is_some() {
            eprintln!("Usage: arem-runtime.exe --menu-timings");
            std::process::exit(2);
        }
        match PipeClient::request(PIPE_NAME, &IpcRequest::MenuTimings, 1_500) {
            Ok(IpcResponse::MenuTimings { rows }) => {
                for row in rows {
                    println!("{row}");
                }
                return;
            }
            _ => {
                eprintln!("Menu timings unavailable. Check that the Arem runtime is running.");
                std::process::exit(1);
            }
        }
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--check-integration")) {
        if args.next().is_some() {
            eprintln!("Usage: arem-runtime.exe --check-integration");
            std::process::exit(2);
        }
        let status = arem_win::query_hook_status();
        println!("Arem optional Folder handler: {}", status.folder_handler);
        println!(
            "Arem COM registered: {}\nArem handlers complete: {}\nArem DLL present: {}",
            status.com_registered, status.handlers_registered, status.dll_exists_on_disk
        );
        let Some(shared) = status.shared_handlers else {
            eprintln!("Nilesoft Shell registration overlap: unknown");
            std::process::exit(1);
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
        return;
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--check-config")) {
        let (Some(path), None) = (args.next(), args.next()) else {
            eprintln!("Usage: arem-runtime.exe --check-config <config.toml>");
            std::process::exit(2);
        };
        match Settings::read_file(Path::new(&path), false) {
            Ok(settings) => {
                let expanded = settings.expanded();
                println!(
                    "OK: {} top-level items, {} native rules",
                    expanded.core.items.len(),
                    expanded.core.native_rules.len()
                );
                return;
            }
            Err(error) => {
                eprintln!("{}", error.get(UiLocale::EnUs));
                std::process::exit(1);
            }
        }
    }

    let mut daemon = false;
    let mut editor = false;
    let mut preview = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--daemon" || arg == "--runtime" {
            daemon = true;
        }
        if arg == "--edit" {
            editor = true;
        }
        if arg == "--preview-popup" {
            preview = true;
        }
    }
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

    let (quit_sender, quit_receiver) = mpsc::channel();
    if let Some(events) = events {
        let service = service.clone();
        let quit_sender = quit_sender.clone();
        let _ = std::thread::Builder::new()
            .name("arem-runtime-tray".into())
            .spawn(move || {
                for event in events {
                    if service.handle_tray(event) {
                        let _ = quit_sender.send(());
                        break;
                    }
                }
            });
    }

    // No GPUI loop owns this process. Block until the tray asks us to exit; the
    // pipe workers, tray and taskbar listener are joined on drop afterwards.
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

/// Process-owned side effects for [`RuntimeService`].
struct RuntimeHostImpl {
    tray: Mutex<Option<TrayHandle>>,
    taskbar: Mutex<Option<arem_win::taskbar::TaskbarListener>>,
    service: OnceLock<Weak<RuntimeService>>,
    app: Option<PathBuf>,
    compat_launch: Mutex<Option<Instant>>,
}

impl RuntimeHostImpl {
    fn new(app: Option<PathBuf>) -> Self {
        Self {
            tray: Mutex::new(None),
            taskbar: Mutex::new(None),
            service: OnceLock::new(),
            app,
            compat_launch: Mutex::new(None),
        }
    }

    fn attach_service(&self, service: &Arc<RuntimeService>) {
        let _ = self.service.set(Arc::downgrade(service));
    }

    fn set_tray(&self, tray: Option<TrayHandle>) {
        *self.tray.lock().unwrap_or_else(|error| error.into_inner()) = tray;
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
        if !enabled || settings.core.behavior.taskbar_menu == TaskbarMode::Off {
            return;
        }
        let Some(service) = self.service.get().and_then(Weak::upgrade) else {
            return;
        };
        let behavior = settings.core.behavior.clone();
        match arem_win::taskbar::TaskbarListener::start(behavior, move |context| {
            service.show_taskbar(&context);
        }) {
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
            arem_core::ipc::COMPAT_PIPE_NAME,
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
            arem_core::ipc::COMPAT_PIPE_NAME,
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
        bridge: &NativeMenuBridge,
        context: &MenuContext,
        settings: &Settings,
        reply: PopupReply,
        receiver: mpsc::Receiver<IpcResponse>,
        stopping: &AtomicBool,
        load: &mut BranchLoader<'_>,
    ) -> NativeTrialRun {
        let build_start = Instant::now();
        let build_end = Instant::now();
        native_bridge::run_native_trial_popup(
            bridge,
            context,
            settings,
            build_start,
            build_end,
            reply,
            receiver,
            stopping,
            load,
            native_bridge::default_native_popup_executor(),
        )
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

    fn shutdown(&self) {
        *self
            .taskbar
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        *self.tray.lock().unwrap_or_else(|error| error.into_inner()) = None;
        // The reusable native popup host owns a hidden window and a worker thread once the
        // first interactive menu has been shown; tear both down so the process exits clean.
        arem_win::native_menu::shutdown_warm_popup_host();
    }
}
