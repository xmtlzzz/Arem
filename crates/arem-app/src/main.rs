#![cfg_attr(not(test), windows_subsystem = "windows")]

mod assets;
mod branches;
mod folders;
mod i18n;
mod icon_cache;
mod inspection;
mod lifecycle;
mod menu_layout;
mod menu_view;
mod popup;
#[cfg(test)]
mod popup_stress;
#[cfg(test)]
mod runtime_parity;
mod studio;
mod theme;
mod updater;

use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

use arem_core::{
    BuiltinCommand, COMPAT_PIPE_NAME, IpcRequest, IpcResponse, ItemAction, MenuContext, PIPE_NAME,
};
use arem_runtime::policy::MenuPolicy;
use arem_runtime::settings::Settings;
use arem_runtime::ticket::{MenuActivation, PopupReply, PopupTicket};
use arem_runtime::{diagnostics, native_bridge};
use arem_win::{PipeServer, TrayEvent, TrayHandle};
use gpui_kit::component::TitleBar;
use gpui_kit::*;

use i18n::{Message, Text, sync_component_locale};
use popup::PopupWindows;
use studio::{StudioView, describe_activation, sample_context};

struct Status {
    title: Text,
    text: Message,
    error: bool,
}

struct AppState {
    actions: Arc<()>,
    notify_resident: bool,
    owns_taskbar: bool,
    folder_refresh: Option<Task<()>>,
    folder_due: Option<Instant>,
    config_load_failed: bool,
    history: arem_runtime::settings::History,
    draft: Settings,
    applied: Settings,
    runtime_enabled: bool,
    generation: u64,
    revision: u64,
    policy_generation: u64,
    status: Option<Status>,
    policy: Arc<Mutex<MenuPolicy>>,
    stopping: Arc<AtomicBool>,
    pipe: Option<PipeServer>,
    tray: Option<TrayHandle>,
    taskbar: Option<arem_win::taskbar::TaskbarListener>,
    bridge: Option<UiSender>,
    _dispatch: Option<Task<()>>,
    studio: Option<AnyWindowHandle>,
    opening_studio: bool,
    popup: PopupWindows,
    inspection: inspection::Recorder,
}

impl AppState {
    fn new(settings: Settings) -> Self {
        let policy = Arc::new(Mutex::new(MenuPolicy::new(&settings, 1)));
        Self {
            actions: Arc::new(()),
            notify_resident: false,
            owns_taskbar: true,
            folder_refresh: None,
            folder_due: None,
            config_load_failed: false,
            history: arem_runtime::settings::History::default(),
            runtime_enabled: settings.core.enabled,
            applied: settings.clone(),
            draft: settings,
            generation: 0,
            revision: 0,
            policy_generation: 1,
            status: None,
            policy,
            stopping: Arc::new(AtomicBool::new(false)),
            pipe: None,
            tray: None,
            taskbar: None,
            bridge: None,
            _dispatch: None,
            studio: None,
            opening_studio: false,
            popup: PopupWindows::default(),
            inspection: inspection::Recorder::default(),
        }
    }

    fn publish_policy(&mut self) {
        self.publish_enablement();
        if let Some(tray) = &self.tray {
            tray.set_locale(self.applied.core.behavior.locale);
        }
    }

    fn publish_enablement(&mut self) {
        self.policy_generation = self.policy_generation.wrapping_add(1).max(1);
        *self.policy.lock().unwrap_or_else(PoisonError::into_inner) = self.runtime_policy();
        if let Some(tray) = &self.tray {
            tray.set_enabled(self.runtime_enabled);
        }
        self.taskbar = None;
        let behavior = &self.applied.core.behavior;
        if self.owns_taskbar
            && self.runtime_enabled
            && behavior.taskbar_menu != arem_core::TaskbarMode::Off
            && let Some(bridge) = self.bridge.clone()
        {
            let hint = bridge.clone();
            match arem_win::taskbar::TaskbarListener::start_with_prepare(
                behavior.clone(),
                move || hint.prepare_graphics(),
                move |context| {
                    bridge.send(UiEvent::Taskbar(context, Instant::now()));
                },
            ) {
                Ok(service) => self.taskbar = Some(service),
                Err(error) => tracing::warn!(%error, "Could not start taskbar menu"),
            }
        }
    }

    fn runtime_policy(&self) -> MenuPolicy {
        let mut settings = self.applied.clone();
        settings.core.enabled = self.runtime_enabled;
        let mut policy = MenuPolicy::new(&settings, self.policy_generation);
        policy.enabled = self.runtime_enabled;
        policy
    }

    fn edit(&mut self, edit: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let previous_locale = self.draft.core.behavior.locale;
        self.history.edit(&mut self.draft, edit);
        self.draft_changed(previous_locale, cx);
    }

    fn step_history(&mut self, undo: bool, cx: &mut Context<Self>) {
        let previous_locale = self.draft.core.behavior.locale;
        if self.history.step(&mut self.draft, undo) {
            self.generation = self.generation.wrapping_add(1);
            self.draft_changed(previous_locale, cx);
            self.set_status(Text::ConfigHistory, Text::ReviewAndSave, false, cx);
        }
    }

    fn draft_changed(&mut self, previous_locale: arem_core::UiLocale, cx: &mut Context<Self>) {
        let locale = self.draft.core.behavior.locale;
        if locale != previous_locale {
            sync_component_locale(locale);
            if let Some(tray) = &self.tray {
                tray.set_locale(locale);
            }
        }
        self.revision = self.revision.wrapping_add(1);
        theme::sync_gpui_theme(&self.draft.core.theme, cx);
        cx.notify();
    }

    fn replace_draft(&mut self, mut settings: Settings, cx: &mut Context<Self>) {
        settings.folders = self.draft.folders.clone();
        self.generation = self.generation.wrapping_add(1);
        self.edit(|draft| *draft = settings, cx);
    }

    fn report(
        state: &Entity<Self>,
        title: Text,
        text: impl Into<Message>,
        error: bool,
        cx: &mut App,
    ) {
        state.update(cx, |state, cx| state.set_status(title, text, error, cx));
    }

    fn set_status(
        &mut self,
        title: Text,
        text: impl Into<Message>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        self.status = Some(Status {
            title,
            text: text.into(),
            error,
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.config_load_failed && !self.history.is_recovery(&self.draft) {
            self.set_status(Text::SaveFailed, Text::FixConfigBeforeSave, true, cx);
            return;
        }
        match self.draft.save() {
            Ok(warning) => {
                self.config_load_failed = false;
                self.history.checkpoint();
                self.applied = self.draft.clone();
                self.runtime_enabled = self.applied.core.enabled;
                self.refresh_folders(false, cx);
                self.publish_policy();
                if self.notify_resident {
                    lifecycle::notify_resident(cx.entity(), cx);
                }
                if let Some(error) = warning {
                    self.set_status(Text::BackupFailed, error, true, cx);
                } else {
                    self.set_status(Text::Saved, Text::Applied, false, cx);
                }
            }
            Err(err) => self.set_status(Text::SaveFailed, err, true, cx),
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let loaded = match Settings::load() {
            Ok(loaded) => loaded,
            Err(message) => {
                let err = message.get(self.draft.core.behavior.locale).to_string();
                self.set_status(Text::ReloadFailed, message, true, cx);
                return Err(err);
            }
        };
        self.config_load_failed = false;
        self.history.checkpoint();
        let dirty = self.draft != self.applied;
        self.runtime_enabled = loaded.core.enabled;
        self.applied = loaded.clone();
        self.publish_policy();
        if !dirty {
            self.replace_draft(loaded, cx);
        }
        self.refresh_folders(false, cx);
        self.set_status(
            Text::Reloaded,
            if dirty {
                Text::DraftKept
            } else {
                Text::ExplorerMenuUpdated
            },
            false,
            cx,
        );
        Ok(())
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.runtime_enabled = enabled;
        self.edit(|draft| draft.core.enabled = enabled, cx);
        self.publish_enablement();
        self.set_status(
            if enabled {
                Text::AremEnabled
            } else {
                Text::AremPaused
            },
            Text::EnablementHint,
            false,
            cx,
        );
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        // PipeServer joins its worker on drop. Release any outstanding reply wait first.
        self.stopping.store(true, Ordering::Release);
    }
}

enum UiEvent {
    PrepareGraphics,
    OpenStudio,
    Reload(mpsc::SyncSender<IpcResponse>),
    Show(MenuContext, PopupReply),
    MenuClosed(std::sync::Weak<PopupTicket>),
    Taskbar(MenuContext, Instant),
    Tray(TrayEvent),
}

#[derive(Clone)]
struct UiSender {
    graphics: Arc<AtomicBool>,
    sender: mpsc::Sender<UiEvent>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl UiSender {
    fn prepare_graphics(&self) {
        if !self.graphics.swap(true, Ordering::AcqRel) {
            self.send(UiEvent::PrepareGraphics);
        }
    }

    fn send(&self, event: UiEvent) -> bool {
        if self.sender.send(event).is_err() {
            return false;
        }
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }
}

fn start_services(
    state: &mut AppState,
    listener: Result<arem_win::pipe::PipeListener, arem_win::WinError>,
) -> (mpsc::Receiver<UiEvent>, Vec<(Text, String)>) {
    let (sender, receiver) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let pipe_bridge = bridge.clone();
    state.bridge = Some(bridge.clone());
    let policy = state.policy.clone();
    let stopping = state.stopping.clone();
    let inspector_armed = state.inspection.armed_until_flag();
    let pipe = listener.and_then(|listener| {
        listener.serve_with_submenus(move |request, load| {
            handle_ipc(
                request,
                &pipe_bridge,
                &policy,
                &stopping,
                &inspector_armed,
                load,
            )
        })
    });
    let tray = TrayHandle::spawn().and_then(|(tray, events)| {
        std::thread::Builder::new()
            .name("arem-tray-dispatch".into())
            .spawn(move || {
                for event in events {
                    if !bridge.send(UiEvent::Tray(event)) {
                        break;
                    }
                }
            })?;
        Ok(tray)
    });

    let mut failures = Vec::new();
    match pipe {
        Ok(pipe) => state.pipe = Some(pipe),
        Err(err) => failures.push((Text::NamedPipe, err.to_string())),
    }
    match tray {
        Ok(tray) => state.tray = Some(tray),
        Err(err) => failures.push((Text::SystemTray, err.to_string())),
    }
    state.publish_policy();
    (receiver, failures)
}

fn start_dispatch(
    state: &Entity<AppState>,
    receiver: mpsc::Receiver<UiEvent>,
    failures: Vec<(Text, String)>,
    cx: &mut App,
) {
    let waker = state.read(cx).bridge.as_ref().unwrap().waker.clone();
    state.update(cx, |state, cx| {
        if !failures.is_empty() {
            tracing::warn!(?failures, "Arem services unavailable");
            let message = Message::bilingual(|locale| {
                failures
                    .iter()
                    .map(|(service, err)| format!("{} · {err}", service.get(locale)))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            state.set_status(Text::ServicesUnavailable, message, true, cx);
        }
    });

    let weak = state.downgrade();
    let dispatch = cx.spawn(async move |cx| {
        loop {
            let event = poll_fn(|cx| {
                // Subscribe under the same lock used by send, so a wake cannot be lost
                // between checking the queue and going back to sleep.
                let mut waker = waker.lock().unwrap_or_else(PoisonError::into_inner);
                match receiver.try_recv() {
                    Ok(event) => Poll::Ready(Some(event)),
                    Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
                    Err(mpsc::TryRecvError::Empty) => {
                        *waker = Some(cx.waker().clone());
                        Poll::Pending
                    }
                }
            })
            .await;
            let Some(event) = event else { break };
            let Some(state) = weak.upgrade() else { break };
            if cx.update(|cx| handle_event(&state, event, cx)) {
                break;
            }
        }
    });
    state.update(cx, |state, _| state._dispatch = Some(dispatch));
}

fn handle_ipc(
    request: IpcRequest,
    bridge: &UiSender,
    policy: &Mutex<MenuPolicy>,
    stopping: &AtomicBool,
    inspector_armed: &std::sync::atomic::AtomicU64,
    load: &mut arem_win::pipe::BranchLoader<'_>,
) -> IpcResponse {
    handle_ipc_with(
        request,
        bridge,
        policy,
        stopping,
        inspector_armed,
        load,
        native_bridge::default_native_popup_executor(),
    )
}

fn handle_ipc_with(
    request: IpcRequest,
    bridge: &UiSender,
    policy: &Mutex<MenuPolicy>,
    stopping: &AtomicBool,
    inspector_armed: &std::sync::atomic::AtomicU64,
    load: &mut arem_win::pipe::BranchLoader<'_>,
    native_popup_executor: native_bridge::NativePopupExecutor,
) -> IpcResponse {
    // A waiting popup must never hold the policy lock across UI dispatch.
    let policy = || policy.lock().unwrap_or_else(PoisonError::into_inner);
    match request {
        IpcRequest::MenuTimings => {
            let locale = policy().behavior.locale;
            IpcResponse::MenuTimings {
                rows: diagnostics::summary(locale),
            }
        }
        IpcRequest::Ping { popup } => {
            let active = policy();
            let lazy_submenus = active.lazy_submenus;
            let enabled =
                active.enabled && !stopping.load(Ordering::Acquire) && !diagnostics::cooling_down();
            let popup = popup.filter(|_| enabled);
            let prepare = popup.is_some();
            let native_trial = prepare
                && native_bridge::native_trial_config_eligible(
                    active.settings.as_ref(),
                    inspection::is_armed_flag(inspector_armed),
                );
            let reason = popup.and_then(|probe| {
                active.fallback(&MenuContext {
                    window_class: probe.window_class,
                    source_process: "explorer.exe".into(),
                    shift_down: probe.shift_down,
                    ctrl_down: probe.ctrl_down,
                    alt_down: probe.alt_down,
                    win_down: probe.win_down,
                    ..Default::default()
                })
            });
            let icon_skip = (enabled
                && reason.is_none()
                && prepare
                && !native_trial
                && !inspection::is_armed_flag(inspector_armed))
            .then(|| active.icon_skip.clone())
            .flatten();
            drop(active);
            if let Some(reason) = reason {
                diagnostics::record_bypass(reason);
            } else if prepare && !native_trial {
                // Let the main thread start GPUI while Explorer collects menu
                // rows. The pipe thread never waits for the GPU.
                bridge.prepare_graphics();
            }
            IpcResponse::Pong {
                lazy_submenus,
                version: env!("CARGO_PKG_VERSION").into(),
                enabled: enabled && reason.is_none(),
                icon_skip,
                file_policy: None,
            }
        }
        IpcRequest::OpenStudio => {
            bridge.send(UiEvent::OpenStudio);
            IpcResponse::Ack
        }
        IpcRequest::PreviewPopup => {
            bridge.send(UiEvent::Tray(TrayEvent::PreviewMenu));
            IpcResponse::Ack
        }
        IpcRequest::ReloadConfig => reload_through_ui(bridge, stopping),
        IpcRequest::ArmInspector | IpcRequest::CancelInspector => IpcResponse::Ack,
        IpcRequest::TakeInspectorSnapshot => IpcResponse::InspectorSnapshot { context: None },
        // An installer asks the resident process to exit gracefully. Reuse the
        // existing tray-exit path so tray, taskbar, popups and Studio all shut
        // down exactly as a user-initiated exit would.
        IpcRequest::StopResident => {
            if !bridge.send(UiEvent::Tray(TrayEvent::Exit)) {
                stopping.store(true, Ordering::Release);
            }
            IpcResponse::Ack
        }
        IpcRequest::ShowContextMenu {
            request_id,
            context,
        } => {
            let sample = diagnostics::Request::start(&context);
            let (fallback, settings, native_trial) = {
                let active = policy();
                (
                    active.fallback(&context).or_else(|| {
                        diagnostics::cooling_down().then_some(diagnostics::COOLDOWN_REASON)
                    }),
                    Arc::clone(&active.settings),
                    !active.settings.core.behavior.native_renderer.is_off(),
                )
            };
            if let Some(reason) = fallback {
                return sample.finish(
                    None,
                    IpcResponse::FallbackNative {
                        request_id,
                        reason: reason.into(),
                    },
                );
            }
            if native_trial {
                show_native_trial(
                    request_id,
                    context,
                    settings,
                    sample,
                    bridge,
                    stopping,
                    inspector_armed,
                    load,
                    native_popup_executor,
                )
            } else {
                show_gpui(request_id, context, sample, bridge, stopping, load)
            }
        }
    }
}

fn show_gpui(
    request_id: u64,
    context: MenuContext,
    sample: diagnostics::Request,
    bridge: &UiSender,
    stopping: &AtomicBool,
    load: &mut arem_win::pipe::BranchLoader<'_>,
) -> IpcResponse {
    let (reply, receiver) = PopupReply::new(request_id);
    show_gpui_reply(
        request_id, context, reply, receiver, sample, bridge, stopping, load,
    )
}

#[allow(clippy::too_many_arguments)]
fn show_gpui_reply(
    request_id: u64,
    context: MenuContext,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
    sample: diagnostics::Request,
    bridge: &UiSender,
    stopping: &AtomicBool,
    load: &mut arem_win::pipe::BranchLoader<'_>,
) -> IpcResponse {
    let ticket = reply.ticket.clone();
    if !bridge.send(UiEvent::Show(context, reply)) {
        return sample
            .with_renderer(diagnostics::RendererKind::Gpui)
            .finish(
                None,
                IpcResponse::FallbackNative {
                    request_id,
                    reason: "Arem UI is unavailable".into(),
                },
            );
    }
    let response = ticket.wait_with_submenus(&receiver, stopping, load);
    bridge.send(UiEvent::MenuClosed(Arc::downgrade(&ticket)));
    sample
        .with_renderer(diagnostics::RendererKind::Gpui)
        .with_build(ticket.build_time.get().copied())
        .finish(ticket.shown_at(), response)
}

#[allow(clippy::too_many_arguments)]
fn show_native_trial(
    request_id: u64,
    context: MenuContext,
    settings: Arc<Settings>,
    sample: diagnostics::Request,
    bridge: &UiSender,
    stopping: &AtomicBool,
    inspector_armed: &std::sync::atomic::AtomicU64,
    load: &mut arem_win::pipe::BranchLoader<'_>,
    executor: native_bridge::NativePopupExecutor,
) -> IpcResponse {
    let armed = inspection::is_armed_flag(inspector_armed);
    if let Err(reason) =
        native_bridge::check_native_trial_eligibility(settings.as_ref(), &context, armed)
    {
        diagnostics::record_native_fallback(reason.code());
        bridge.prepare_graphics();
        return show_gpui(request_id, context, sample, bridge, stopping, load);
    }

    let context = Arc::new(context);
    let mut native = native_bridge::NativeMenuBridge::new(
        request_id,
        Arc::clone(&settings),
        Arc::clone(&context),
        None,
    );
    if native.is_empty() {
        diagnostics::record_native_fallback(
            native_bridge::NativeTrialFallbackReason::EmptyMenu.code(),
        );
        return sample
            .with_renderer(diagnostics::RendererKind::Win32Native)
            .finish(
                None,
                IpcResponse::FallbackNative {
                    request_id,
                    reason: "Arem resolved an empty menu".into(),
                },
            );
    }

    let (reply, receiver) = PopupReply::new(request_id);
    match native_bridge::run_native_trial_popup(
        &mut native,
        &context,
        settings.as_ref(),
        reply,
        receiver,
        stopping,
        load,
        executor,
    ) {
        native_bridge::NativeTrialRun::Completed {
            outcome,
            shown_at,
            build,
        } => {
            let result = native.finish_to_ipc(outcome);
            tracing::debug!(activation = ?result.activation, "Native menu completed");
            dispatch_native_custom(bridge, result.custom_execution);
            sample
                .with_renderer(diagnostics::RendererKind::Win32Native)
                .with_build(build)
                .finish(shown_at, result.response)
        }
        native_bridge::NativeTrialRun::TryGpuiFallback {
            reason,
            context,
            reply,
            receiver,
        } => {
            diagnostics::record_native_fallback(reason.code());
            bridge.prepare_graphics();
            show_gpui_reply(
                request_id, context, reply, receiver, sample, bridge, stopping, load,
            )
        }
        native_bridge::NativeTrialRun::FallbackInstant { reason } => sample
            .with_renderer(diagnostics::RendererKind::Win32Native)
            .finish(
                None,
                IpcResponse::FallbackNative {
                    request_id,
                    reason: reason.into(),
                },
            ),
    }
}

fn dispatch_native_custom(bridge: &UiSender, pending: Option<native_bridge::PendingCustomAction>) {
    let Some(pending) = pending else {
        return;
    };
    let builtin = match &pending.action {
        ItemAction::Builtin { command } => Some(*command),
        _ => None,
    };
    match builtin {
        Some(BuiltinCommand::OpenStudio) => {
            let _ = bridge.send(UiEvent::OpenStudio);
        }
        Some(BuiltinCommand::ReloadConfig) => {
            let _ = bridge.send(UiEvent::Tray(TrayEvent::ReloadConfig));
        }
        _ => {
            let _ = std::thread::Builder::new()
                .name("arem-native-command".into())
                .spawn(move || {
                    if let Err(error) =
                        native_bridge::NativeMenuBridge::execute_custom_windows(&pending)
                    {
                        tracing::warn!(rule_id = %pending.rule_id, %error, "Native menu command failed");
                    }
                });
        }
    }
}

fn wait_for_ui(
    receiver: &mpsc::Receiver<IpcResponse>,
    deadline: Instant,
    stopping: &AtomicBool,
) -> Option<IpcResponse> {
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if stopping.load(Ordering::Acquire) {
            return None;
        }
        match receiver.recv_timeout(remaining.min(Duration::from_millis(50))) {
            Ok(reply) => return Some(reply),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn reload_through_ui(bridge: &UiSender, stopping: &AtomicBool) -> IpcResponse {
    let (sender, receiver) = mpsc::sync_channel(1);
    if bridge.send(UiEvent::Reload(sender)) {
        return wait_for_ui(&receiver, Instant::now() + Duration::from_secs(5), stopping)
            .unwrap_or(IpcResponse::ReloadResult {
                ok: false,
                error: Some("The Arem UI did not confirm the reload.".into()),
            });
    }
    IpcResponse::ReloadResult {
        ok: false,
        error: Some("The Arem UI is unavailable.".into()),
    }
}

fn handle_event(state: &Entity<AppState>, event: UiEvent, cx: &mut App) -> bool {
    match event {
        UiEvent::PrepareGraphics => popup::prepare(state, cx),
        UiEvent::OpenStudio | UiEvent::Tray(TrayEvent::OpenStudio) => open_studio(state, false, cx),
        UiEvent::Reload(sender) => {
            let response = match reload_config(state, cx) {
                Ok(()) => IpcResponse::ReloadResult {
                    ok: true,
                    error: None,
                },
                Err(error) => IpcResponse::ReloadResult {
                    ok: false,
                    error: Some(error),
                },
            };
            let _ = sender.send(response);
        }
        UiEvent::Tray(TrayEvent::ReloadConfig) => {
            let _ = reload_config(state, cx);
        }
        UiEvent::Show(context, reply) => {
            let current = state.read(cx);
            if !reply.pending() {
                return false;
            }
            if let Some(reason) = current.runtime_policy().fallback(&context) {
                reply.fallback(reason);
            } else if Instant::now() < reply.deadline() {
                let mut settings = current.applied.expanded().into_owned();
                settings.core.enabled = current.runtime_enabled;
                if tracing::enabled!(tracing::Level::DEBUG) {
                    let (total_items, with_icons) = count_native_icons(&context.native_items);
                    tracing::debug!(total_items, with_icons, "Showing Explorer context menu");
                }
                popup::open_live(state, settings, context, reply, cx);
                folders::refresh_if_due(state, cx);
            }
        }
        UiEvent::MenuClosed(ticket) => {
            if state.read(cx).inspection.finish(&ticket) {
                state.update(cx, |_, cx| cx.notify());
            }
        }
        UiEvent::Taskbar(context, at) => {
            let current = state.read(cx);
            if current.taskbar.is_some()
                && at.elapsed() < Duration::from_millis(500)
                && current.runtime_policy().fallback(&context).is_none()
            {
                let mut settings = current.applied.expanded().into_owned();
                settings.core.enabled = true;
                popup::open_taskbar(state, &settings, context, cx);
                folders::refresh_if_due(state, cx);
            }
        }
        UiEvent::Tray(TrayEvent::PreviewMenu) => sample_popup(state, cx),
        UiEvent::Tray(TrayEvent::ToggleEnabled) => state.update(cx, |state, cx| {
            state.set_enabled(!state.runtime_enabled, cx)
        }),
        UiEvent::Tray(TrayEvent::Exit) => {
            stop_services(state, cx);
            cx.quit();
            return true;
        }
    }
    false
}

fn count_native_icons(items: &[arem_core::NativeMenuItem]) -> (usize, usize) {
    let (mut total_items, mut with_icons) = (0, 0);
    for item in items {
        if !item.is_separator {
            total_items += 1;
            with_icons += usize::from(item.icon_rgba.is_some());
        }
        let (child_items, child_icons) = count_native_icons(&item.children);
        total_items += child_items;
        with_icons += child_icons;
    }
    (total_items, with_icons)
}

fn stop_services(state: &Entity<AppState>, cx: &mut App) {
    state.read(cx).stopping.store(true, Ordering::Release);
    state.update(cx, |data, _| data.taskbar = None);
    popup::shutdown(state, cx);
}

fn reload_config(state: &Entity<AppState>, cx: &mut App) -> Result<(), String> {
    state.update(cx, AppState::reload)
}

fn open_studio(state: &Entity<AppState>, preview_after_open: bool, cx: &mut App) {
    let existing = state.read(cx).studio;
    if let Some(window) = existing
        && let Ok(hwnd_raw) = window.update(cx, |_, window, _| {
            window.activate_window();
            popup::native_hwnd_raw(window)
        })
    {
        popup::request_foreground_deferred(hwnd_raw, cx);
        return;
    }
    if state.read(cx).opening_studio {
        return;
    }
    if let Err(err) = lifecycle::ensure_graphics(cx) {
        AppState::report(state, Text::OpenStudioFailed, err.to_string(), true, cx);
        return;
    }
    state.update(cx, |state, _| state.opening_studio = true);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1320.), px(840.)),
            cx,
        ))),
        window_min_size: Some(size(px(940.), px(620.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Arem Studio".into()),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    let data = state.clone();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| StudioView::new(data, window, cx))
    });
    let state = state.clone();
    let timer = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let opened = opening.await;
        let succeeded = opened.is_ok();
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                state.opening_studio = false;
                match opened {
                    Ok((window, _)) => {
                        state.studio = Some(window);
                        let raw = window
                            .update(cx, |_, win, _| popup::native_hwnd_raw(win))
                            .ok()
                            .flatten();
                        popup::request_foreground_deferred(raw, cx);
                    }
                    Err(err) => {
                        tracing::error!(%err, "Could not open Studio");
                        state.set_status(Text::OpenStudioFailed, err.to_string(), true, cx);
                    }
                }
            })
        });
        if succeeded && preview_after_open {
            timer.timer(Duration::from_millis(380)).await;
            cx.update(|cx| sample_popup(&state, cx));
        }
    })
    .detach();
}

fn sample_popup(state: &Entity<AppState>, cx: &mut App) {
    let settings = state.read(cx).draft.clone();
    let mut context = sample_context(studio::PreviewContext::File, settings.core.behavior.locale);
    (context.cursor_x, context.cursor_y) = arem_win::cursor_pos();
    let weak = state.downgrade();
    let sample = context.clone();
    popup::open_preview(
        state,
        &settings,
        &context,
        move |activation, cx| {
            if !matches!(activation, MenuActivation::Dismissed)
                && let Some(state) = weak.upgrade()
            {
                let description = describe_activation(&activation, &sample);
                AppState::report(&state, Text::PopOut, description, false, cx);
            }
        },
        cx,
    );
}

fn dispatch_action(
    state: &Entity<AppState>,
    action: ItemAction,
    context: MenuContext,
    cx: &mut App,
) -> Task<Result<(), String>> {
    match action {
        ItemAction::Builtin {
            command: BuiltinCommand::OpenStudio,
        } => {
            let state = state.clone();
            cx.defer(move |cx| open_studio(&state, false, cx));
            Task::ready(Ok(()))
        }
        ItemAction::Builtin {
            command: BuiltinCommand::ReloadConfig,
        } => Task::ready(state.update(cx, AppState::reload)),
        action => {
            let guard = state.read(cx).actions.clone();
            cx.background_executor().spawn(async move {
                let _running = guard;
                arem_win::execute_action_windows(&action, &context)
                    .map(|_| ())
                    .map_err(|err| err.to_string())
            })
        }
    }
}

/// The compatibility renderer only answers probes and live menus. It owns
/// `COMPAT_PIPE_NAME`, never the resident pipe, the tray, the taskbar listener
/// or the Studio window.
fn handle_compat_ipc(
    request: IpcRequest,
    bridge: &UiSender,
    policy: &Mutex<MenuPolicy>,
    stopping: &AtomicBool,
    inspector_armed: &std::sync::atomic::AtomicU64,
    load: &mut arem_win::pipe::BranchLoader<'_>,
) -> IpcResponse {
    let policy = || policy.lock().unwrap_or_else(PoisonError::into_inner);
    match request {
        IpcRequest::Ping { popup } => {
            let active = policy();
            let lazy_submenus = active.lazy_submenus;
            let enabled =
                active.enabled && !stopping.load(Ordering::Acquire) && !diagnostics::cooling_down();
            let popup = popup.filter(|_| enabled);
            let prepare = popup.is_some();
            let reason = popup.and_then(|probe| {
                active.fallback(&MenuContext {
                    window_class: probe.window_class,
                    source_process: "explorer.exe".into(),
                    shift_down: probe.shift_down,
                    ctrl_down: probe.ctrl_down,
                    alt_down: probe.alt_down,
                    win_down: probe.win_down,
                    ..Default::default()
                })
            });
            let icon_skip = (enabled
                && reason.is_none()
                && prepare
                && !inspection::is_armed_flag(inspector_armed))
            .then(|| active.icon_skip.clone())
            .flatten();
            drop(active);
            if let Some(reason) = reason {
                diagnostics::record_bypass(reason);
            } else if prepare {
                bridge.prepare_graphics();
            }
            IpcResponse::Pong {
                version: env!("CARGO_PKG_VERSION").into(),
                enabled: enabled && reason.is_none(),
                lazy_submenus,
                icon_skip,
                file_policy: None,
            }
        }
        IpcRequest::ShowContextMenu {
            request_id,
            context,
        } => {
            let sample = diagnostics::Request::start(&context);
            let fallback = {
                let active = policy();
                active
                    .fallback(&context)
                    .or_else(|| diagnostics::cooling_down().then_some(diagnostics::COOLDOWN_REASON))
            };
            if let Some(reason) = fallback {
                return sample.finish(
                    None,
                    IpcResponse::FallbackNative {
                        request_id,
                        reason: reason.into(),
                    },
                );
            }
            show_gpui(request_id, context, sample, bridge, stopping, load)
        }
        IpcRequest::ReloadConfig => reload_through_ui(bridge, stopping),
        // An installer asks the compatibility renderer to exit gracefully. The
        // UI thread owns teardown so the pipe is released only after the app quits.
        IpcRequest::StopResident => {
            stopping.store(true, Ordering::Release);
            bridge.send(UiEvent::Tray(TrayEvent::Exit));
            IpcResponse::Ack
        }
        // No tray, Studio or taskbar service in this process.
        _ => IpcResponse::Ack,
    }
}

fn start_compat_services(
    service: &mut AppState,
    listener: arem_win::pipe::PipeListener,
) -> Result<mpsc::Receiver<UiEvent>, arem_win::WinError> {
    service.owns_taskbar = false;
    let (sender, receiver) = mpsc::channel();
    let bridge = UiSender {
        graphics: Arc::default(),
        sender,
        waker: Arc::default(),
    };
    let pipe_bridge = bridge.clone();
    service.bridge = Some(bridge);
    let policy = service.policy.clone();
    let stopping = service.stopping.clone();
    let inspector_armed = service.inspection.armed_until_flag();
    let pipe = listener.serve_with_submenus(move |request, load| {
        handle_compat_ipc(
            request,
            &pipe_bridge,
            &policy,
            &stopping,
            &inspector_armed,
            load,
        )
    })?;
    service.pipe = Some(pipe);
    Ok(receiver)
}

/// Runs the on-demand GPUI compatibility renderer. The caller has already
/// claimed `COMPAT_PIPE_NAME`.
fn run_compat_server(listener: arem_win::pipe::PipeListener) {
    let settings = Settings::load().unwrap_or_else(|error| {
        tracing::warn!(?error, "Using defaults for the compatibility renderer");
        Settings::default()
    });
    let mut service = AppState::new(settings);
    let receiver = match start_compat_services(&mut service, listener) {
        Ok(receiver) => receiver,
        Err(error) => {
            tracing::error!(%error, "Could not serve the compatibility pipe");
            return;
        }
    };
    let application = gpui_kit::application()
        .with_assets(assets::AppAssets)
        .with_quit_mode(QuitMode::Explicit);
    application.run(move |cx| {
        gpui_kit::init(cx);
        sync_component_locale(service.applied.core.behavior.locale);
        theme::sync_gpui_theme(&service.applied.core.theme, cx);
        let state = cx.new(|_| service);
        start_dispatch(&state, receiver, Vec::new(), cx);
        state.update(cx, |state, cx| state.refresh_folders(false, cx));
        let timer = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            let mut idle_since = Instant::now();
            loop {
                timer.timer(Duration::from_secs(1)).await;
                let quit = cx.update(|cx| {
                    let data = state.read(cx);
                    let idle = cx.windows().is_empty()
                        && data.popup.idle()
                        && Arc::strong_count(&data.actions) == 1;
                    if idle {
                        idle_since.elapsed() >= Duration::from_secs(20)
                    } else {
                        idle_since = Instant::now();
                        false
                    }
                });
                if quit {
                    cx.update(|cx| {
                        stop_services(&state, cx);
                        cx.quit();
                    });
                    break;
                }
            }
        })
        .detach();
    });
}

/// Preserve the public `arem-app.exe --runtime` boot entry while letting a
/// configured, installed runtime take ownership of the resident service.
fn delegate_to_runtime() -> bool {
    let Ok(settings) = Settings::load() else {
        return false;
    };
    if settings.core.behavior.native_renderer.is_off() {
        return false;
    }
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    let runtime = executable.with_file_name("arem-runtime.exe");
    if !runtime.is_file() {
        return false;
    }
    match PipeServer::try_bind(PIPE_NAME) {
        Ok(Some(listener)) => drop(listener),
        // Another resident instance already owns the name and handles requests.
        Ok(None) | Err(_) => return false,
    }
    match std::process::Command::new(runtime)
        .arg("--runtime")
        .arg(format!("--after-pid={}", std::process::id()))
        .spawn()
    {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(%error, "Could not hand the resident service to arem-runtime.exe");
            false
        }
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
                .with_target("arem_app", tracing::Level::INFO)
        });
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .try_init();
}

fn main() {
    // Keep validation independent of the resident instance, tray and Explorer.
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--menu-timings")) {
        if args.next().is_some() {
            eprintln!("Usage: arem-app.exe --menu-timings");
            std::process::exit(2);
        }
        match arem_win::PipeClient::request(PIPE_NAME, &IpcRequest::MenuTimings, 1_500) {
            Ok(IpcResponse::MenuTimings { rows }) => {
                for row in rows {
                    println!("{row}");
                }
                return;
            }
            _ => {
                eprintln!("Menu timings unavailable. Check that an updated Arem is running.");
                std::process::exit(1);
            }
        }
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--check-integration")) {
        if args.next().is_some() {
            eprintln!("Usage: arem-app.exe --check-integration");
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
            eprintln!("Usage: arem-app.exe --check-config <config.toml>");
            std::process::exit(2);
        };
        match Settings::read_file(std::path::Path::new(&path), false) {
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
                eprintln!("{}", error.get(arem_core::UiLocale::EnUs));
                std::process::exit(1);
            }
        }
    }
    let mut daemon = false;
    let mut editor = false;
    let mut preview = false;
    let mut standalone_studio = false;
    let mut compat_server = false;
    let mut in_process = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--daemon" || arg == "--runtime" {
            daemon = true;
        }
        if arg == "--edit" {
            standalone_studio = true;
            editor = true;
        }
        if arg == "--preview-popup" {
            preview = true;
        }
        if arg == "--standalone-studio" {
            standalone_studio = true;
        }
        if arg == "--compat-server" {
            compat_server = true;
        }
        if arg == "--in-process" {
            in_process = true;
        }
    }
    init_tracing();
    if compat_server {
        // The compatibility renderer is a short-lived, pipe-only process. It
        // must never claim PIPE_NAME, create a tray, listen to the taskbar or
        // open Studio.
        match PipeServer::try_bind(COMPAT_PIPE_NAME) {
            Ok(Some(listener)) => run_compat_server(listener),
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "Could not claim the compatibility pipe"),
        }
        return;
    }
    if daemon && !editor && !preview && !standalone_studio && !in_process && delegate_to_runtime() {
        return;
    }
    if daemon && !lifecycle::wait_for_previous() {
        return;
    }
    // Reserve the service name before GPUI startup. A busy resident instance
    // can miss a short probe without authorizing a second tray or editor.
    let listener = if standalone_studio {
        None
    } else {
        Some(match PipeServer::try_bind(PIPE_NAME) {
            Ok(Some(listener)) => Ok(listener),
            Ok(None) => {
                if !daemon || preview {
                    let request = if preview {
                        IpcRequest::PreviewPopup
                    } else {
                        IpcRequest::OpenStudio
                    };
                    let _ = arem_win::PipeClient::request(PIPE_NAME, &request, 1_500);
                }
                return;
            }
            Err(error) => Err(error),
        })
    };

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = std::env::temp_dir().join("arem-panic.log");
        let backtrace = std::backtrace::Backtrace::force_capture();
        let _ = std::fs::write(&path, format!("{info}\n\n{backtrace}\n"));
        default_hook(info);
    }));

    let (settings, mut load_error): (Settings, Option<Message>) = match Settings::load() {
        Ok(settings) => (settings, None),
        Err(err) => (Settings::default(), Some(err.into())),
    };
    let mut service = AppState::new(settings);
    service.notify_resident = editor;
    let services = listener.map(|listener| start_services(&mut service, listener));
    // The tray, taskbar and pipe own their message loops. A tray-only launch
    // can answer probes and bypass requests without a GPU or a GPUI executor.
    // Keep the first event (including its original deadline) across startup.
    let first = if daemon
        && !preview
        && let Some((events, failures)) = &services
        && failures.is_empty()
    {
        let Some(event) = lifecycle::wait_for_graphics(&mut service, events, &mut load_error)
        else {
            return;
        };
        Some(event)
    } else {
        None
    };
    let start = Instant::now();
    let application = gpui_kit::application()
        .with_assets(assets::AppAssets)
        .with_quit_mode(if standalone_studio {
            QuitMode::LastWindowClosed
        } else {
            QuitMode::Explicit
        });
    let platform = start.elapsed();
    lifecycle::prepare_fonts(&application);
    application.run(move |cx| {
        let launched = start.elapsed();
        gpui_kit::init(cx);
        let locale = service.applied.core.behavior.locale;
        sync_component_locale(locale);
        theme::sync_gpui_theme(&service.applied.core.theme, cx);
        diagnostics::record_startup(platform, launched - platform, start.elapsed() - launched);
        let state = cx.new(|_| service);
        if let Some(err) = load_error {
            state.update(cx, |s, _| s.config_load_failed = true);
            tracing::warn!(error = %err.get(locale), "Using Nilesoft defaults");
            AppState::report(&state, Text::ReadConfigFailed, err, true, cx);
        }
        let first = first.map(|event| {
            // GPUI startup may have outlasted Explorer's whole menu scan.
            // Use its actual bounds for the first allocation in that case.
            if let Some((events, _)) = &services {
                lifecycle::prefer_queued(event, events)
            } else {
                event
            }
        });
        if let Some((events, failures)) = services {
            if !preview && failures.is_empty() {
                lifecycle::watch_idle(&state, cx);
            }
            start_dispatch(&state, events, failures, cx);
        }
        let quitting = state.clone();
        cx.on_app_quit(move |cx| {
            stop_services(&quitting, cx);
            async {}
        })
        .detach();
        if let Some(first) = first {
            if handle_event(&state, first, cx) {
                return;
            }
        } else if standalone_studio || !daemon || preview {
            open_studio(&state, preview, cx);
        }
        state.update(cx, |state, cx| state.refresh_folders(false, cx));
    });
}

#[cfg(test)]
mod tests {
    use super::{
        MenuPolicy, Settings, UiEvent, UiSender, handle_compat_ipc, handle_ipc, handle_ipc_with,
    };
    use arem_core::{
        EscapeKey, IpcRequest, IpcResponse, MenuContext, NativeRendererMode, TargetKind,
    };
    use arem_win::native_menu::{
        NativePopupOutcome, NativeRendererSupport, native_renderer_support,
    };
    use arem_win::{PipeClient, PipeServer, TrayEvent, WinError};
    use std::sync::{Arc, Mutex, atomic::AtomicBool, mpsc};
    use std::time::Duration;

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
            let UiEvent::Reload(reply) = events.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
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
            let UiEvent::Show(_, reply) = events.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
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
}
