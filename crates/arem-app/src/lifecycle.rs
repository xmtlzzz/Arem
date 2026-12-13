//! Keep the resident command path usable before GPUI is initialized.
use super::{
    AppState, IpcRequest, IpcResponse, PIPE_NAME, Settings, TrayEvent, UiEvent, stop_services,
};
use gpui_kit::{App, Entity};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

const IDLE: Duration = Duration::from_secs(120);

pub fn notify_resident(cx: &App) {
    cx.background_executor().spawn(async {
        if let Err(error) = arem_win::PipeClient::request(PIPE_NAME, &IpcRequest::ReloadConfig, 5500) {
            tracing::warn!(%error, "Editor saved to disk but runtime did not acknowledge reload");
        }
    }).detach();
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
                if let UiEvent::Reload(sender) = event {
                    let _ = sender.send(IpcResponse::Ack);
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
            timer.timer(Duration::from_secs(10)).await;
            let Some(state) = weak.upgrade() else { break };
            let retire = cx.update(|cx| {
                let data = state.read(cx);
                if !cx.windows().is_empty() || !eligible(data) {
                    since = None;
                    return false;
                }
                if since.get_or_insert_with(Instant::now).elapsed() < IDLE {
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
}
