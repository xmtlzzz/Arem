use super::{
    AppState, ConvertNssCliError, MenuPolicy, NoticeLevel, ResidentFlags, Settings, UiEvent,
    UiSender, app_should_bootstrap_runtime, app_should_delegate_to_runtime, handle_compat_ipc,
    handle_ipc, handle_ipc_with, nss_cli_summary, parse_convert_nss_args, parse_resident_flags,
    run_convert_nss, runtime_delegation_args, wait_for_runtime_ready,
};
use crate::i18n::{Message, Text};
use arem_core::{
    EscapeKey, IpcRequest, IpcResponse, MenuContext, NativeRendererMode, TargetKind, UiLocale,
};
use arem_win::native_menu::{NativePopupOutcome, NativeRendererSupport, native_renderer_support};
use arem_win::{PipeClient, PipeServer, TrayEvent, WinError};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, atomic::AtomicBool, mpsc};
use std::time::Duration;

fn resident_args(values: &[&str]) -> Vec<std::ffi::OsString> {
    values.iter().map(std::ffi::OsString::from).collect()
}

#[test]
fn parses_resident_flags_and_anti_loop_guard() {
    let flags = parse_resident_flags(&resident_args(&[
        "--runtime",
        "--after-pid=12",
        "--no-delegate",
    ]));
    assert!(flags.daemon);
    assert!(flags.no_delegate);
    assert!(!flags.editor && !flags.preview);

    let flags = parse_resident_flags(&resident_args(&["--daemon", "--edit"]));
    assert!(flags.daemon);
    assert!(flags.editor);
    assert!(flags.standalone_studio);
    assert!(!flags.no_delegate);

    let flags = parse_resident_flags(&resident_args(&[
        "--compat-server",
        "--in-process",
        "--preview-popup",
        "--standalone-studio",
    ]));
    assert!(flags.compat_server);
    assert!(flags.in_process);
    assert!(flags.preview);
    assert!(flags.standalone_studio);
    assert!(!flags.daemon);

    assert_eq!(parse_resident_flags(&[]), ResidentFlags::default());
}

#[test]
fn app_delegation_prefers_runtime_unless_gpui_resident_or_guarded() {
    let mut settings = Settings::default();
    for mode in [
        NativeRendererMode::Off,
        NativeRendererMode::TrialLocalFiles,
        NativeRendererMode::Enabled,
    ] {
        settings.core.behavior.native_renderer = mode;
        assert_eq!(
            app_should_delegate_to_runtime(Some(&settings), false, true),
            !mode.is_off(),
            "{mode:?}"
        );
    }
    let mut off = Settings::default();
    off.core.behavior.native_renderer = NativeRendererMode::Off;
    assert!(!app_should_delegate_to_runtime(Some(&off), true, true));
    assert!(!app_should_delegate_to_runtime(None, false, true));
    assert!(!app_should_delegate_to_runtime(Some(&off), false, false));
}

#[test]
fn app_bootstrap_policy_requires_native_interactive_launch_and_sibling() {
    let mut enabled = Settings::default();
    enabled.core.behavior.native_renderer = NativeRendererMode::Enabled;

    assert!(app_should_bootstrap_runtime(
        ResidentFlags::default(),
        Some(&enabled),
        true
    ));
    assert!(app_should_bootstrap_runtime(
        parse_resident_flags(&resident_args(&["--preview-popup"])),
        Some(&enabled),
        true
    ));
    for flag in [
        "--daemon",
        "--runtime",
        "--edit",
        "--standalone-studio",
        "--compat-server",
        "--in-process",
        "--no-delegate",
    ] {
        assert!(
            !app_should_bootstrap_runtime(
                parse_resident_flags(&resident_args(&[flag])),
                Some(&enabled),
                true
            ),
            "{flag} must keep the resident in this process"
        );
    }

    for mode in [
        NativeRendererMode::Off,
        NativeRendererMode::TrialLocalFiles,
        NativeRendererMode::Enabled,
    ] {
        let mut settings = enabled.clone();
        settings.core.behavior.native_renderer = mode;
        assert_eq!(
            app_should_bootstrap_runtime(ResidentFlags::default(), Some(&settings), true),
            !mode.is_off(),
            "{mode:?}"
        );
    }
    assert!(!app_should_bootstrap_runtime(
        ResidentFlags::default(),
        None,
        true
    ));
    assert!(!app_should_bootstrap_runtime(
        ResidentFlags::default(),
        Some(&enabled),
        false
    ));
}

#[test]
fn bootstrap_runtime_waits_for_a_live_resident_pong() {
    let name = format!(r"\\.\pipe\arem-boot-wait-{}", std::process::id());
    let calls = Arc::new(AtomicUsize::new(0));
    let server_calls = Arc::clone(&calls);
    let _server = PipeServer::start(&name, move |request| {
        assert!(matches!(request, IpcRequest::Ping { popup: None }));
        if server_calls.fetch_add(1, Ordering::AcqRel) == 0 {
            IpcResponse::Ack
        } else {
            IpcResponse::Pong {
                version: env!("CARGO_PKG_VERSION").into(),
                enabled: true,
                lazy_submenus: false,
                icon_skip: None,
                file_policy: None,
            }
        }
    })
    .unwrap();
    assert!(wait_for_runtime_ready(
        &name,
        Duration::from_secs(1),
        Duration::from_millis(10)
    ));
    assert!(calls.load(Ordering::Acquire) >= 2);
}

#[test]
fn bootstrap_runtime_wait_times_out_without_a_resident() {
    let name = format!(r"\\.\pipe\arem-boot-missing-{}", std::process::id());
    assert!(!wait_for_runtime_ready(
        &name,
        Duration::from_millis(80),
        Duration::from_millis(10)
    ));
}

#[test]
fn runtime_delegation_args_are_loop_guarded() {
    assert_eq!(
        runtime_delegation_args(42),
        [
            "--runtime".to_owned(),
            "--after-pid=42".to_owned(),
            "--no-delegate".to_owned(),
        ]
    );
}

#[test]
fn reload_request_confirms_the_new_settings_or_reports_the_reason() {
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::new(Mutex::new(None)),
    };
    let policy = Mutex::new(MenuPolicy::new(&Settings::default(), 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let mut loader = |_| vec![];
    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            handle_ipc(
                IpcRequest::ReloadConfig,
                &bridge,
                &policy,
                &stopping,
                &armed,
                &mut loader,
            )
        });
        let UiEvent::Reload(reply) = events.recv_timeout(Duration::from_secs(2)).unwrap() else {
            panic!("expected a reload event");
        };
        reply
            .send(IpcResponse::ReloadResult {
                ok: false,
                error: Some("line 4: unknown key".into()),
            })
            .unwrap();
        assert_eq!(
            client.join().unwrap(),
            IpcResponse::ReloadResult {
                ok: false,
                error: Some("line 4: unknown key".into()),
            }
        );
    });
}

#[test]
fn unpolled_menu_times_out_even_when_studio_control_requests_are_serviced() {
    let name = format!(r"\\.\pipe\arem-app-stall-{}", std::process::id());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::new(Mutex::new(None)),
    };
    let policy = Mutex::new(MenuPolicy::new(&Settings::default(), 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let _server = PipeServer::start(&name, move |request| {
        handle_ipc(
            request,
            &bridge,
            &policy,
            &stopping,
            &armed,
            &mut |_| vec![],
        )
    })
    .unwrap();
    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            PipeClient::request_popup(
                &name,
                &IpcRequest::ShowContextMenu {
                    request_id: 120,
                    context: MenuContext::sample_file(),
                },
                500,
                2500,
                4000,
            )
        });
        let UiEvent::Show(_, reply) = events.recv_timeout(Duration::from_secs(2)).unwrap() else {
            panic!("expected a popup");
        };
        assert!(PipeServer::try_bind(&name).unwrap().is_none());
        assert_eq!(
            PipeClient::request(&name, &IpcRequest::OpenStudio, 500).unwrap(),
            IpcResponse::Ack
        );
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(500)),
            Ok(UiEvent::OpenStudio)
        ));
        assert!(matches!(
            client.join().unwrap().unwrap(),
            IpcResponse::FallbackNative {
                request_id: 120,
                ..
            }
        ));
        assert!(
            !reply.pending(),
            "stale UI dispatch must not show the popup"
        );
    });
}

#[test]
fn probe_only_prepares_graphics_once_for_an_eligible_popup() {
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let mut settings = Settings::default();
    settings
        .core
        .behavior
        .excluded_window_classes
        .push("WorkerW".to_owned());
    settings.core.behavior.escape_key = EscapeKey::Alt;
    let policy = Mutex::new(MenuPolicy::new(&settings, 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let request = |msg| handle_ipc(msg, &bridge, &policy, &stopping, &armed, &mut |_| vec![]);
    let check = |class: &str, alt_down| {
        let popup = Some(arem_core::ipc::PopupProbe {
            window_class: class.into(),
            alt_down,
            shift_down: true,
            ..Default::default()
        });
        let IpcResponse::Pong { enabled, .. } = request(IpcRequest::Ping { popup }) else {
            panic!("missing reply")
        };
        enabled
    };
    assert!(
        matches!(request(IpcRequest::MenuTimings), IpcResponse::MenuTimings { rows } if !rows.is_empty())
    );
    assert!(!check("WorkerW", false));
    assert!(!check("CabinetWClass", true));
    policy.lock().unwrap().enabled = false;
    assert!(!check("CabinetWClass", false));
    policy.lock().unwrap().enabled = true;
    assert!(events.try_recv().is_err());
    assert!(check("CabinetWClass", false));
    assert!(check("CabinetWClass", false));
    assert!(matches!(events.try_recv(), Ok(UiEvent::PrepareGraphics)));
    assert!(events.try_recv().is_err());
    bridge
        .graphics
        .store(false, std::sync::atomic::Ordering::Release);
    assert!(!check("WorkerW", false));
    assert!(events.try_recv().is_err());
    assert!(check("CabinetWClass", false));
    assert!(matches!(events.try_recv(), Ok(UiEvent::PrepareGraphics)));
    stopping.store(true, std::sync::atomic::Ordering::Release);
    assert!(!check("CabinetWClass", false));
}

#[test]
fn stop_resident_queues_the_same_graceful_exit_as_the_tray() {
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let policy = Mutex::new(MenuPolicy::new(&Settings::default(), 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    assert_eq!(
        handle_ipc(
            IpcRequest::StopResident,
            &bridge,
            &policy,
            &stopping,
            &armed,
            &mut |_| vec![],
        ),
        IpcResponse::Ack
    );
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(1)),
        Ok(UiEvent::Tray(TrayEvent::Exit))
    ));
    assert!(
        !stopping.load(std::sync::atomic::Ordering::Acquire),
        "teardown stays on the existing UI/tray exit path"
    );
}

#[test]
fn compat_stop_resident_marks_stopping_and_queues_ui_teardown() {
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let policy = Mutex::new(MenuPolicy::new(&Settings::default(), 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    assert_eq!(
        handle_compat_ipc(
            IpcRequest::StopResident,
            &bridge,
            &policy,
            &stopping,
            &armed,
            &mut |_| vec![],
        ),
        IpcResponse::Ack
    );
    assert!(stopping.load(std::sync::atomic::Ordering::Acquire));
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(1)),
        Ok(UiEvent::Tray(TrayEvent::Exit))
    ));
}

#[test]
fn compat_reload_round_trips_through_the_ui_and_preserves_failures() {
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let policy = Mutex::new(MenuPolicy::new(&Settings::default(), 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    for expected in [
        IpcResponse::ReloadResult {
            ok: false,
            error: Some("line 4: unknown key".into()),
        },
        IpcResponse::ReloadResult {
            ok: true,
            error: None,
        },
    ] {
        std::thread::scope(|scope| {
            let reply = expected.clone();
            let client = scope.spawn(|| {
                handle_compat_ipc(
                    IpcRequest::ReloadConfig,
                    &bridge,
                    &policy,
                    &stopping,
                    &armed,
                    &mut |_| vec![],
                )
            });
            let UiEvent::Reload(reply_channel) =
                events.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("expected a reload event");
            };
            reply_channel.send(reply).unwrap();
            assert_eq!(client.join().unwrap(), expected);
        });
    }
}

#[test]
fn compat_state_never_starts_taskbar_listener_on_publish_enablement() {
    let mut settings = Settings::default();
    settings.core.enabled = true;
    settings.core.behavior.taskbar_menu = arem_core::TaskbarMode::RightClick;
    let mut state = super::AppState::new(settings);
    state.owns_taskbar = false;
    let (sender, _events) = mpsc::channel();
    state.bridge = Some(UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    });
    state.publish_enablement();
    assert!(
        state.taskbar.is_none(),
        "compat server must never install a duplicate taskbar hook on reload"
    );
}

#[test]
fn named_pipe_replies_to_ping_bypass_and_popup_dismissal() {
    let name = format!(r"\\.\pipe\arem-app-test-{}", std::process::id());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::new(Mutex::new(None)),
    };
    let policy = Mutex::new(MenuPolicy {
        enabled: true,
        settings: Arc::new(Settings::default()),
        lazy_submenus: true,
        icon_skip: None,
        file_policy: None,
        behavior: arem_core::BehaviorConfig {
            escape_key: EscapeKey::Shift,
            ..Default::default()
        },
    });
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let _server = PipeServer::start(&name, move |request| {
        handle_ipc(
            request,
            &bridge,
            &policy,
            &stopping,
            &armed,
            &mut |_| vec![],
        )
    })
    .unwrap();
    assert_eq!(
        PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 2_000).unwrap(),
        IpcResponse::Pong {
            lazy_submenus: true,
            version: env!("CARGO_PKG_VERSION").into(),
            enabled: true,
            icon_skip: None,
            file_policy: None,
        }
    );
    let bypass = IpcRequest::ShowContextMenu {
        request_id: 21,
        context: MenuContext::sample_shift_file(),
    };
    assert!(matches!(
        PipeClient::request(&name, &bypass, 2_000).unwrap(),
        IpcResponse::FallbackNative { request_id: 21, .. }
    ));
    assert!(events.try_recv().is_err());

    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            PipeClient::request(
                &name,
                &IpcRequest::ShowContextMenu {
                    request_id: 22,
                    context: MenuContext::sample_file(),
                },
                2_000,
            )
        });
        let event = events.recv_timeout(Duration::from_secs(2));
        drop(events);
        let Ok(UiEvent::Show(context, reply)) = event else {
            panic!("popup request was not dispatched")
        };
        assert_eq!(context, MenuContext::sample_file());
        drop(reply);
        assert_eq!(
            client.join().unwrap().unwrap(),
            IpcResponse::Dismissed { request_id: 22 }
        );
    });
}

#[test]
fn pong_negotiates_icon_skip_manifest_and_suppresses_for_inspector_or_icon_pack() {
    let (sender, _events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let mut settings = Settings::default();
    settings.core.behavior.compact_quick_actions = true;
    settings.core.behavior.icon_skip_mode = arem_core::IconSkipMode::Enabled;

    let policy = Mutex::new(MenuPolicy::new(&settings, 9));
    let stopping = AtomicBool::new(false);
    let recorder = crate::inspection::Recorder::default();
    let armed = recorder.armed_until_flag();
    let probe = || IpcRequest::Ping {
        popup: Some(arem_core::ipc::PopupProbe {
            window_class: "CabinetWClass".into(),
            ..Default::default()
        }),
    };

    let IpcResponse::Pong {
        enabled: true,
        icon_skip: Some(manifest),
        ..
    } = handle_ipc(
        probe(),
        &bridge,
        &policy,
        &stopping,
        &armed,
        &mut |_| vec![],
    )
    else {
        panic!("expected negotiated icon skip manifest");
    };
    assert_eq!(manifest.generation, 9);
    assert_eq!(manifest.mode, arem_core::IconSkipMode::Enabled);
    assert!(manifest.contains_verb("cut"));

    // Armed Inspector suppresses skipping completely so full snapshot icons are preserved.
    let capture = recorder.arm();
    let IpcResponse::Pong {
        enabled: true,
        icon_skip: None,
        ..
    } = handle_ipc(
        probe(),
        &bridge,
        &policy,
        &stopping,
        &armed,
        &mut |_| vec![],
    )
    else {
        panic!("expected full capture while Inspector is armed");
    };
    drop(capture);

    // Active file icon pack suppresses built-in skip manifest.
    settings.appearance.icon_pack = "custom-pack".into();
    *policy.lock().unwrap() = MenuPolicy::new(&settings, 10);
    let IpcResponse::Pong {
        enabled: true,
        icon_skip: None,
        ..
    } = handle_ipc(
        probe(),
        &bridge,
        &policy,
        &stopping,
        &armed,
        &mut |_| vec![],
    )
    else {
        panic!("expected full capture while file icon pack is active");
    };
}

static NATIVE_TRIAL_TEST_LOCK: Mutex<()> = Mutex::new(());

fn trial_settings() -> Settings {
    let mut settings = Settings::default();
    settings.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
    settings
}

fn trial_txt_context() -> MenuContext {
    let mut context = MenuContext::sample_file();
    context.paths = vec![r"C:\Users\Alex\Projects\Arem Studio\notes.txt".into()];
    context.targets = vec![TargetKind::File];
    context
}

fn trial_folder_context() -> MenuContext {
    let mut context = MenuContext::sample_folder();
    context.paths = vec![r"D:\Work\Arem".into()];
    context.targets = vec![TargetKind::Directory];
    context
}

fn noop_native_executor() -> arem_runtime::native_bridge::NativePopupExecutor {
    Box::new(|_, _, _, _| Ok(NativePopupOutcome::Dismissed))
}

#[test]
fn trial_ping_and_local_txt_or_folder_never_prestart_or_show_gpui() {
    let _guard = NATIVE_TRIAL_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let settings = trial_settings();
    let native_ready = matches!(
        native_renderer_support(&settings.core.theme),
        NativeRendererSupport::Supported { .. }
    );
    let policy = Mutex::new(MenuPolicy::new(&settings, 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let ping = IpcRequest::Ping {
        popup: Some(arem_core::ipc::PopupProbe {
            window_class: "CabinetWClass".into(),
            ..Default::default()
        }),
    };
    let IpcResponse::Pong { enabled: true, .. } = handle_ipc_with(
        ping,
        &bridge,
        &policy,
        &stopping,
        &armed,
        &mut |_| vec![],
        noop_native_executor(),
    ) else {
        panic!("expected enabled pong");
    };
    if !native_ready {
        // Screen readers or unsupported system themes intentionally keep the
        // existing GPUI prewarm path.
        assert!(matches!(events.try_recv(), Ok(UiEvent::PrepareGraphics)));
        return;
    }
    assert!(
        events.try_recv().is_err(),
        "eligible trial pings must not prestart GPUI"
    );

    let txt_executor: arem_runtime::native_bridge::NativePopupExecutor =
        Box::new(|view, _theme, _cursor, mut options| {
            assert!((options.can_show.take().expect("can_show"))());
            assert!((options.on_shown.take().expect("on_shown"))());
            let binding = view
                .find_by_action_id("open-studio")
                .expect("open-studio binding")
                .clone();
            Ok(NativePopupOutcome::Activated(binding))
        });
    assert_eq!(
        handle_ipc_with(
            IpcRequest::ShowContextMenu {
                request_id: 7001,
                context: trial_txt_context(),
            },
            &bridge,
            &policy,
            &stopping,
            &armed,
            &mut |_| vec![],
            txt_executor,
        ),
        IpcResponse::ExecutedCustom {
            request_id: 7001,
            item_id: "open-studio".into(),
        }
    );
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(1)),
        Ok(UiEvent::OpenStudio)
    ));
    assert!(events.try_recv().is_err());

    let folder_executor: arem_runtime::native_bridge::NativePopupExecutor =
        Box::new(|view, _theme, _cursor, mut options| {
            assert!((options.can_show.take().expect("can_show"))());
            assert!((options.on_shown.take().expect("on_shown"))());
            let binding = view
                .find_by_action_id("reload-config")
                .expect("reload-config binding")
                .clone();
            Ok(NativePopupOutcome::Activated(binding))
        });
    assert_eq!(
        handle_ipc_with(
            IpcRequest::ShowContextMenu {
                request_id: 7002,
                context: trial_folder_context(),
            },
            &bridge,
            &policy,
            &stopping,
            &armed,
            &mut |_| vec![],
            folder_executor,
        ),
        IpcResponse::ExecutedCustom {
            request_id: 7002,
            item_id: "reload-config".into(),
        }
    );
    assert!(matches!(
        events.recv_timeout(Duration::from_secs(1)),
        Ok(UiEvent::Tray(arem_win::TrayEvent::ReloadConfig))
    ));
    assert!(events.try_recv().is_err());
}

#[test]
fn ineligible_trial_scene_records_reason_and_falls_back_to_gpui() {
    let _guard = NATIVE_TRIAL_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let settings = trial_settings();
    let policy = Mutex::new(MenuPolicy::new(&settings, 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            handle_ipc_with(
                IpcRequest::ShowContextMenu {
                    request_id: 7101,
                    context: MenuContext::sample_background(),
                },
                &bridge,
                &policy,
                &stopping,
                &armed,
                &mut |_| vec![],
                noop_native_executor(),
            )
        });
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)),
            Ok(UiEvent::PrepareGraphics)
        ));
        let Ok(UiEvent::Show(_, reply)) = events.recv_timeout(Duration::from_secs(2)) else {
            panic!("expected GPUI fallback Show");
        };
        assert!(reply.pending());
        drop(reply);
        assert_eq!(
            client.join().unwrap(),
            IpcResponse::Dismissed { request_id: 7101 }
        );
    });
    assert_eq!(
        arem_runtime::diagnostics::last_native_fallback_code(),
        Some("unsupported_scene")
    );
}

#[test]
fn pre_display_window_failure_falls_back_with_the_original_ticket_deadline() {
    let _guard = NATIVE_TRIAL_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let settings = trial_settings();
    let policy = Mutex::new(MenuPolicy::new(&settings, 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            handle_ipc_with(
                IpcRequest::ShowContextMenu {
                    request_id: 7201,
                    context: trial_txt_context(),
                },
                &bridge,
                &policy,
                &stopping,
                &armed,
                &mut |_| vec![],
                Box::new(|_, _, _, _| {
                    Err(WinError::Unavailable("injected native window init failure"))
                }),
            )
        });
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)),
            Ok(UiEvent::PrepareGraphics)
        ));
        let Ok(UiEvent::Show(_, reply)) = events.recv_timeout(Duration::from_secs(2)) else {
            panic!("expected GPUI fallback Show");
        };
        assert!(reply.pending());
        let first_deadline = reply.ticket.first_deadline();
        let remaining = first_deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            remaining <= Duration::from_millis(1_200),
            "fallback must retain the original first-show deadline, got {remaining:?}"
        );
        drop(reply);
        assert_eq!(
            client.join().unwrap(),
            IpcResponse::Dismissed { request_id: 7201 }
        );
    });
    assert_eq!(
        arem_runtime::diagnostics::last_native_fallback_code(),
        Some("window_init_failed")
    );
}

#[test]
fn pre_display_timeout_releases_the_system_native_menu_without_gpui() {
    let _guard = NATIVE_TRIAL_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let settings = trial_settings();
    let policy = Mutex::new(MenuPolicy::new(&settings, 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let response = handle_ipc_with(
        IpcRequest::ShowContextMenu {
            request_id: 7301,
            context: trial_txt_context(),
        },
        &bridge,
        &policy,
        &stopping,
        &armed,
        &mut |_| vec![],
        Box::new(|_, _, _, _| {
            std::thread::sleep(Duration::from_millis(1_400));
            Ok(NativePopupOutcome::Dismissed)
        }),
    );
    assert_eq!(
        response,
        IpcResponse::FallbackNative {
            request_id: 7301,
            reason: "Arem menu did not appear in time".into(),
        }
    );
    assert!(
        events.try_recv().is_err(),
        "timed-out pre-display must not start GPUI"
    );
}

#[test]
fn post_show_error_is_terminal_and_never_falls_back_or_replays() {
    let _guard = NATIVE_TRIAL_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (sender, events) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let settings = trial_settings();
    let policy = Mutex::new(MenuPolicy::new(&settings, 1));
    let stopping = AtomicBool::new(false);
    let armed = std::sync::atomic::AtomicU64::new(0);
    let response = handle_ipc_with(
        IpcRequest::ShowContextMenu {
            request_id: 7401,
            context: trial_txt_context(),
        },
        &bridge,
        &policy,
        &stopping,
        &armed,
        &mut |_| vec![],
        Box::new(|_, _, _, mut options| {
            assert!((options.can_show.take().expect("can_show"))());
            assert!((options.on_shown.take().expect("on_shown"))());
            Err(WinError::Unavailable("injected post-show failure"))
        }),
    );
    assert_eq!(response, IpcResponse::Dismissed { request_id: 7401 });
    assert!(
        events.try_recv().is_err(),
        "a shown menu must never fall back to GPUI or replay"
    );
}

fn temp_nss_path(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "arem-convert-nss-{label}-{}-{}.nss",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ))
}

#[test]
fn convert_nss_cli_parses_strict_arguments_and_exit_codes() {
    assert_eq!(
        parse_convert_nss_args(&resident_args(&["menu.nss"])),
        Ok(std::path::PathBuf::from("menu.nss"))
    );
    for invalid in [&[][..], &["a.nss", "b.nss"][..]] {
        let error = parse_convert_nss_args(&resident_args(invalid)).unwrap_err();
        assert!(error.starts_with("Usage: arem-app.exe --convert-nss"));
    }
    assert_eq!(ConvertNssCliError::Usage("usage".into()).exit_code(), 2);
    assert_eq!(ConvertNssCliError::TooLarge("large".into()).exit_code(), 2);
    assert_eq!(ConvertNssCliError::Failure("failed".into()).exit_code(), 1);

    let path = temp_nss_path("ok");
    std::fs::write(
        &path,
        "item(title='Edit' cmd='notepad.exe' args='@sel.path')\n",
    )
    .unwrap();
    let conversion = run_convert_nss(&path).unwrap();
    assert_eq!(conversion.items.len(), 1);
    assert!(conversion.warnings.is_empty());
    assert!(conversion.toml.contains("[[items]]"));
    let summary = nss_cli_summary(&conversion);
    assert!(summary.contains("1 custom item(s)"), "{summary}");
    assert!(summary.contains("0 warning(s)"), "{summary}");
    std::fs::remove_file(&path).unwrap();

    let malformed = temp_nss_path("bad");
    std::fs::write(&malformed, "/* unterminated").unwrap();
    let error = run_convert_nss(&malformed).unwrap_err();
    assert!(matches!(error, ConvertNssCliError::Failure(_)));
    assert_eq!(error.exit_code(), 1);
    std::fs::remove_file(&malformed).unwrap();

    let oversized = temp_nss_path("large");
    std::fs::write(&oversized, " ".repeat(arem_core::nss::MAX_INPUT_BYTES + 1)).unwrap();
    let error = run_convert_nss(&oversized).unwrap_err();
    assert!(matches!(error, ConvertNssCliError::TooLarge(_)));
    assert_eq!(error.exit_code(), 2);
    std::fs::remove_file(&oversized).unwrap();

    let missing = temp_nss_path("missing");
    let error = run_convert_nss(&missing).unwrap_err();
    assert!(matches!(error, ConvertNssCliError::Failure(_)));
    assert_eq!(error.exit_code(), 1);
}

#[test]
fn notice_queue_drains_in_order_and_maps_status_levels() {
    let mut state = AppState::new(Settings::default());
    assert!(!state.has_pending_notices());
    assert!(state.take_notices().is_empty());

    let info = state.push_notice(
        NoticeLevel::Info,
        Text::ReviewAndSave,
        Text::SaveToApply.into(),
    );
    let success = state.push_status(Text::Saved, Text::Applied.into(), false);
    let error = state.push_status(Text::SaveFailed, Text::SaveFailed.into(), true);
    assert_eq!((info, success, error), (1, 2, 3));
    assert!(state.has_pending_notices());

    let notices = state.take_notices();
    assert!(!state.has_pending_notices());
    assert_eq!(notices.len(), 3);
    assert_eq!(notices[0].id, info);
    assert_eq!(notices[0].level, NoticeLevel::Info);
    assert!(matches!(notices[0].title, Text::ReviewAndSave));
    assert_eq!(notices[1].id, success);
    assert_eq!(notices[1].level, NoticeLevel::Success);
    assert!(matches!(notices[1].title, Text::Saved));
    assert_eq!(notices[2].id, error);
    assert_eq!(notices[2].level, NoticeLevel::Error);
    assert!(matches!(notices[2].title, Text::SaveFailed));
    assert!(state.take_notices().is_empty());
}

#[test]
fn notice_queue_caps_at_sixteen_and_drops_oldest() {
    let mut state = AppState::new(Settings::default());
    for index in 0..20 {
        state.push_notice(
            NoticeLevel::Info,
            Text::ConfigHistory,
            Message::from(format!("notice {index}")),
        );
    }
    let notices = state.take_notices();
    assert_eq!(notices.len(), 16);
    assert_eq!(notices.first().map(|notice| notice.id), Some(5));
    assert_eq!(notices.last().map(|notice| notice.id), Some(20));
    assert_eq!(notices[0].text.get(UiLocale::EnUs).to_string(), "notice 4");
    assert_eq!(
        notices[15].text.get(UiLocale::EnUs).to_string(),
        "notice 19"
    );
}

#[test]
fn save_guard_rejects_and_queues_an_error_notice() {
    let mut state = AppState::new(Settings::default());
    state.config_load_failed = true;
    let notice = state
        .save_blocked_notice()
        .expect("config load failure must block saving");
    assert_eq!(notice.level, NoticeLevel::Error);
    assert!(matches!(notice.title, Text::SaveFailed));
    assert_eq!(
        notice.text.get(UiLocale::EnUs).to_string(),
        Text::FixConfigBeforeSave.get(UiLocale::EnUs).to_string()
    );

    let id = state.push_notice(notice.level, notice.title, notice.text);
    let queued = state.take_notices();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id, id);
    assert_eq!(queued[0].level, NoticeLevel::Error);
    assert!(matches!(queued[0].title, Text::SaveFailed));
}
