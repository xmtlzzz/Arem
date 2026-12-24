//! Keep the resident command path usable before GPUI is initialized.
use super::{
    AppState, IpcRequest, IpcResponse, NoticeLevel, PIPE_NAME, Settings, Text, TrayEvent, UiEvent,
    stop_services,
};
use gpui_kit::{App, Entity, GraphicalEnvironment, WindowingRequest};
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

const POLL: Duration = Duration::from_secs(5);
const HANDOFF: Duration = Duration::from_secs(20);
const BUSY_HANDOFF: Duration = Duration::from_secs(45);

// Run only after the resident service has received a UI request. GPUI 0.13
// compares the default monospace face with a known missing family to detect
// substitution. The first miss can refresh DirectWrite's system collection.
// Resolve the same keys on the shared text system while D3D is starting.
// A changed upstream key is just a cache miss; GPUI still chooses the fonts.
pub fn prepare_fonts(application: &gpui_kit::Application) {
    let text = application.text_system();
    application
        .background_executor()
        .spawn(async move {
            use gpui_kit::{base::TypographyTokens, font};
            let tokens = TypographyTokens::default();
            const FALLBACK_PROBE: &str = "gpui-kit-font-that-is-not-installed";
            for family in [tokens.mono, FALLBACK_PROBE.into(), ".SystemUIFont".into()] {
                let _ = text.resolve_font(&font(family));
            }
        })
        .detach();
}

// Only a speculative hint may yield its place. Never reorder real requests,
// skip a control message or reset the original first-show deadline.
pub fn prefer_queued(first: UiEvent, events: &mpsc::Receiver<UiEvent>) -> UiEvent {
    if matches!(first, UiEvent::PrepareGraphics) {
        events.try_recv().unwrap_or(first)
    } else {
        first
    }
}

// GPUI's Windows backend switches synchronously and returns a ready task.
// Keep the switch on the UI thread, never on the pipe worker.
pub fn ensure_graphics(cx: &App) -> gpui_kit::Result<()> {
    if cx.graphical_environment().is_none() {
        cx.foreground_executor().block_on(
            cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect())),
        )?;
    }
    Ok(())
}

pub fn notify_resident(state: Entity<AppState>, cx: &mut App) {
    let request = cx
        .background_executor()
        .spawn(async { arem_win::PipeClient::request(PIPE_NAME, &IpcRequest::ReloadConfig, 5500) });
    cx.spawn(async move |cx| {
        let (ok, error) = match request.await {
            Ok(IpcResponse::ReloadResult { ok, error }) => (ok, error),
            // Older runtimes confirm a reload with a bare Ack.
            Ok(_) => (true, None),
            Err(error) => (false, Some(error.to_string())),
        };
        if ok {
            return;
        }
        let reason = error
            .unwrap_or_else(|| "The resident runtime did not confirm the new settings.".to_owned());
        tracing::warn!(%reason, "Saved settings were not applied by the runtime");
        cx.update(|cx| {
            AppState::report_notice(
                &state,
                NoticeLevel::Error,
                Text::ResidentReloadFailed,
                reason,
                cx,
            );
        });
    })
    .detach();
}

pub fn wait_for_graphics(
    service: &mut AppState,
    events: &mpsc::Receiver<UiEvent>,
    load_error: &mut Option<super::Message>,
) -> Option<UiEvent> {
    loop {
        match events.recv().ok()? {
            UiEvent::Tray(TrayEvent::Exit) => return None,
            UiEvent::Tray(TrayEvent::ToggleEnabled) => {
                service.runtime_enabled = !service.runtime_enabled;
                service.draft.core.enabled = service.runtime_enabled;
                service.publish_enablement();
            }
            event @ (UiEvent::Reload(_) | UiEvent::Tray(TrayEvent::ReloadConfig)) => {
                match Settings::load() {
                    Ok(settings) => {
                        *load_error = None;
                        service.runtime_enabled = settings.core.enabled;
                        service.applied = settings.clone();
                        service.draft = settings;
                        service.publish_policy();
                    }
                    Err(_) => return Some(event), // Report the error in the normal UI path.
                }
                if let UiEvent::Reload(sender) = &event {
                    let _ = sender.send(IpcResponse::ReloadResult {
                        ok: true,
                        error: None,
                    });
                }
            }
            event => return Some(event),
        }
    }
}

// A clean process releases the graphics device and allocator arenas. Do not
// unload GPUI on a live thread, trim the working set, or terminate the parent.
pub fn wait_for_previous() -> bool {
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
            return true; // Already exited. Pipe ownership is still exclusive.
        };
        let result = WaitForSingleObject(process, 10_000);
        let _ = CloseHandle(process);
        result == WAIT_OBJECT_0
    }
}

fn eligible(state: &AppState) -> bool {
    !state.config_load_failed
        && !state.opening_studio
        && state.popup.idle()
        && Arc::strong_count(&state.actions) == 1
        && state.runtime_enabled == state.applied.core.enabled
        && state.draft == state.applied
}

fn resume() -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg("--daemon")
        .arg(format!("--after-pid={}", std::process::id()))
        .spawn()?;
    Ok(())
}

pub fn watch_idle(state: &Entity<AppState>, cx: &mut App) {
    let weak = state.downgrade();
    let timer = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let mut since = None;
        loop {
            timer.timer(POLL).await;
            let Some(state) = weak.upgrade() else { break };
            let retire = cx.update(|cx| {
                let data = state.read(cx);
                if !cx.windows().is_empty() || !data.popup.idle() || data.opening_studio {
                    since = None;
                    return false;
                }
                // Detaching D3D leaves drafts, commands, tray and IPC intact.
                // Process handoff below has stricter requirements.
                if cx.graphical_environment().is_some() {
                    if let Some(bridge) = &data.bridge {
                        bridge.graphics.store(false, Ordering::Release);
                    }
                    let release = cx.request_windowing(WindowingRequest::Headless);
                    if let Err(error) = cx.foreground_executor().block_on(release) {
                        tracing::warn!(%error, "Could not release graphics");
                    } else {
                        since = None;
                    }
                }
                let idle = if data.popup.frequent() {
                    BUSY_HANDOFF
                } else {
                    HANDOFF
                };
                if !eligible(data) || arem_runtime::diagnostics::cooling_down() {
                    since = None;
                    return false;
                }
                if since.get_or_insert_with(Instant::now).elapsed() < idle {
                    return false;
                }
                since = None;
                // Do not implicitly apply unsaved external changes on handoff.
                let Ok(mut disk) = Settings::load() else {
                    return false;
                };
                disk.folders = data.applied.folders.clone();
                if disk != data.applied {
                    return false;
                }
                // A wake consumed during the disk check means there is a
                // queued UI request. Let dispatch complete it before retiring.
                if let Some(bridge) = &data.bridge
                    && !bridge.waker.lock().is_ok_and(|waker| waker.is_some())
                {
                    return false;
                }
                if let Err(error) = resume() {
                    tracing::warn!(%error, "Retaining active runtime");
                    return false;
                }
                stop_services(&state, cx);
                cx.quit();
                true
            });
            if retire {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_protects_edits_and_running_commands() {
        let mut state = AppState::new(Settings::default());
        assert!(eligible(&state));
        let job = state.actions.clone();
        assert!(!eligible(&state));
        drop(job);
        state.draft.core.enabled = !state.applied.core.enabled;
        assert!(!eligible(&state));
        state.draft = state.applied.clone();
        state.opening_studio = true;
        assert!(!eligible(&state));
        state.opening_studio = false;
        state.config_load_failed = true;
        assert!(!eligible(&state));
    }

    #[test]
    fn tray_toggle_and_exit_need_no_graphics() {
        let mut state = AppState::new(Settings::default());
        let initial = state.runtime_enabled;
        let (tx, rx) = mpsc::channel();
        tx.send(UiEvent::Tray(TrayEvent::ToggleEnabled)).unwrap();
        tx.send(UiEvent::Tray(TrayEvent::Exit)).unwrap();
        assert!(wait_for_graphics(&mut state, &rx, &mut None).is_none());
        assert_ne!(state.runtime_enabled, initial);
        assert_eq!(state.draft.core.enabled, !initial);
    }

    #[test]
    fn first_probe_uses_queued_menu_without_resetting_its_ticket() {
        let (tx, rx) = mpsc::channel();
        assert!(matches!(
            prefer_queued(UiEvent::PrepareGraphics, &rx),
            UiEvent::PrepareGraphics
        ));
        let (reply, _response) = crate::PopupReply::new(207);
        let ticket = reply.ticket.clone();
        tx.send(UiEvent::Show(arem_core::MenuContext::sample_file(), reply))
            .unwrap();
        tx.send(UiEvent::Tray(TrayEvent::Exit)).unwrap();
        assert!(matches!(
            prefer_queued(UiEvent::OpenStudio, &rx),
            UiEvent::OpenStudio
        ));
        let UiEvent::Show(_, reply) = prefer_queued(UiEvent::PrepareGraphics, &rx) else {
            panic!("expected the queued menu");
        };
        assert!(Arc::ptr_eq(&ticket, &reply.ticket));
        assert!(matches!(rx.try_recv(), Ok(UiEvent::Tray(TrayEvent::Exit))));
    }
}
