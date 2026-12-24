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

use std::collections::VecDeque;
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

const NO_DELEGATE_FLAG: &str = "--no-delegate";
const RUNTIME_BOOT_TIMEOUT: Duration = Duration::from_secs(2);
const RUNTIME_BOOT_POLL: Duration = Duration::from_millis(30);
const RUNTIME_PING_TIMEOUT_MS: u32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone)]
pub(crate) struct Notice {
    pub id: u64,
    pub title: Text,
    pub text: Message,
    pub level: NoticeLevel,
}

const MAX_PENDING_NOTICES: usize = 16;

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
    next_notice_id: u64,
    pending_notices: VecDeque<Notice>,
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
            next_notice_id: 0,
            pending_notices: VecDeque::new(),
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
            self.notify(
                NoticeLevel::Info,
                Text::ConfigHistory,
                Text::ReviewAndSave,
                cx,
            );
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
        theme::sync_gpui_theme(&self.draft.core.theme, locale, cx);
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

    fn report_notice(
        state: &Entity<Self>,
        level: NoticeLevel,
        title: Text,
        text: impl Into<Message>,
        cx: &mut App,
    ) {
        state.update(cx, |state, cx| state.notify(level, title, text, cx));
    }

    fn push_notice(&mut self, level: NoticeLevel, title: Text, text: Message) -> u64 {
        self.next_notice_id = self.next_notice_id.wrapping_add(1);
        let id = self.next_notice_id;
        self.pending_notices.push_back(Notice {
            id,
            title,
            text,
            level,
        });
        while self.pending_notices.len() > MAX_PENDING_NOTICES {
            self.pending_notices.pop_front();
        }
        id
    }

    fn push_status(&mut self, title: Text, text: Message, error: bool) -> u64 {
        let level = if error {
            NoticeLevel::Error
        } else {
            NoticeLevel::Success
        };
        self.push_notice(level, title, text)
    }

    pub(crate) fn notify(
        &mut self,
        level: NoticeLevel,
        title: Text,
        text: impl Into<Message>,
        cx: &mut Context<Self>,
    ) {
        self.push_notice(level, title, text.into());
        cx.notify();
    }

    fn set_status(
        &mut self,
        title: Text,
        text: impl Into<Message>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        self.push_status(title, text.into(), error);
        cx.notify();
    }

    pub(crate) fn has_pending_notices(&self) -> bool {
        !self.pending_notices.is_empty()
    }

    pub(crate) fn take_notices(&mut self) -> Vec<Notice> {
        self.pending_notices.drain(..).collect()
    }

    fn save_blocked_notice(&self) -> Option<Notice> {
        (self.config_load_failed && !self.history.is_recovery(&self.draft)).then_some(Notice {
            id: 0,
            title: Text::SaveFailed,
            text: Text::FixConfigBeforeSave.into(),
            level: NoticeLevel::Error,
        })
    }

    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(notice) = self.save_blocked_notice() {
            self.notify(notice.level, notice.title, notice.text, cx);
            return false;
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
                    self.notify(NoticeLevel::Warning, Text::BackupFailed, error, cx);
                } else {
                    self.set_status(Text::Saved, Text::Applied, false, cx);
                }
                true
            }
            Err(err) => {
                self.set_status(Text::SaveFailed, err, true, cx);
                false
            }
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let loaded = match Settings::load() {
            Ok(loaded) => loaded,
            Err(message) => {
                let err = message.get(self.draft.core.behavior.locale).to_string();
                self.notify(NoticeLevel::Error, Text::ReloadFailed, message, cx);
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
        self.notify(
            NoticeLevel::Success,
            Text::Reloaded,
            if dirty {
                Text::DraftKept
            } else {
                Text::ExplorerMenuUpdated
            },
            cx,
        );
        Ok(())
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.runtime_enabled = enabled;
        self.edit(|draft| draft.core.enabled = enabled, cx);
        self.publish_enablement();
        let (level, title) = if enabled {
            (NoticeLevel::Success, Text::AremEnabled)
        } else {
            (NoticeLevel::Info, Text::AremPaused)
        };
        self.notify(level, title, Text::EnablementHint, cx);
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
            state.notify(NoticeLevel::Error, Text::ServicesUnavailable, message, cx);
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
        AppState::report_notice(
            state,
            NoticeLevel::Error,
            Text::OpenStudioFailed,
            err.to_string(),
            cx,
        );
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
                        state.notify(
                            NoticeLevel::Error,
                            Text::OpenStudioFailed,
                            err.to_string(),
                            cx,
                        );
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
        popup::PreviewRenderer::Auto,
        move |activation, cx| {
            if !matches!(activation, MenuActivation::Dismissed)
                && let Some(state) = weak.upgrade()
            {
                let description = describe_activation(&activation, &sample);
                AppState::report_notice(&state, NoticeLevel::Info, Text::PopOut, description, cx);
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
        theme::sync_gpui_theme(
            &service.applied.core.theme,
            service.applied.core.behavior.locale,
            cx,
        );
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

/// Resident-mode flags. `--no-delegate` is the cross-binary anti-loop guard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ResidentFlags {
    daemon: bool,
    editor: bool,
    preview: bool,
    standalone_studio: bool,
    compat_server: bool,
    in_process: bool,
    no_delegate: bool,
}

fn parse_resident_flags(args: &[std::ffi::OsString]) -> ResidentFlags {
    let mut flags = ResidentFlags::default();
    for arg in args {
        if arg == "--daemon" || arg == "--runtime" {
            flags.daemon = true;
        } else if arg == "--edit" {
            flags.standalone_studio = true;
            flags.editor = true;
        } else if arg == "--preview-popup" {
            flags.preview = true;
        } else if arg == "--standalone-studio" {
            flags.standalone_studio = true;
        } else if arg == "--compat-server" {
            flags.compat_server = true;
        } else if arg == "--in-process" {
            flags.in_process = true;
        } else if arg == NO_DELEGATE_FLAG {
            flags.no_delegate = true;
        }
    }
    flags
}

#[derive(Debug, PartialEq, Eq)]
enum ConvertNssCliError {
    Usage(String),
    TooLarge(String),
    Failure(String),
}

impl ConvertNssCliError {
    fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) | Self::TooLarge(_) => 2,
            Self::Failure(_) => 1,
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::Usage(message) | Self::TooLarge(message) | Self::Failure(message) => message,
        }
    }
}

fn parse_convert_nss_args(args: &[std::ffi::OsString]) -> Result<std::path::PathBuf, String> {
    if args.len() != 1 {
        return Err("Usage: arem-app.exe --convert-nss <file.nss>".into());
    }
    if args[0].is_empty() {
        return Err("Usage: arem-app.exe --convert-nss <file.nss>".into());
    }
    Ok(std::path::PathBuf::from(&args[0]))
}

fn run_convert_nss(path: &std::path::Path) -> Result<arem_core::NssConversion, ConvertNssCliError> {
    use std::io::Read;

    let limit = arem_core::nss::MAX_INPUT_BYTES;
    let metadata = std::fs::metadata(path)
        .map_err(|error| ConvertNssCliError::Failure(format!("{}: {error}", path.display())))?;
    if !metadata.is_file() {
        return Err(ConvertNssCliError::Failure(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if metadata.len() > limit as u64 {
        return Err(ConvertNssCliError::TooLarge(format!(
            "{} exceeds the {} byte .nss input limit",
            path.display(),
            limit
        )));
    }
    let file = std::fs::File::open(path)
        .map_err(|error| ConvertNssCliError::Failure(format!("{}: {error}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ConvertNssCliError::Failure(format!("{}: {error}", path.display())))?;
    if bytes.len() > limit {
        return Err(ConvertNssCliError::TooLarge(format!(
            "{} exceeds the {} byte .nss input limit",
            path.display(),
            limit
        )));
    }
    let source = String::from_utf8(bytes).map_err(|_| {
        ConvertNssCliError::Failure(format!("{} is not valid UTF-8", path.display()))
    })?;
    arem_core::nss::convert_nss_to_toml(&source).map_err(|error| match error {
        arem_core::nss::NssConvertError::TooLarge { .. } => {
            ConvertNssCliError::TooLarge(error.to_string())
        }
        other => ConvertNssCliError::Failure(other.to_string()),
    })
}

fn nss_cli_summary(conversion: &arem_core::NssConversion) -> String {
    format!(
        "Converted .nss -> Arem TOML: {} custom item(s), {} native rule(s), {} warning(s).",
        conversion.item_count(),
        conversion.native_rules.len(),
        conversion.warnings.len()
    )
}

/// Pure handoff policy for the public `arem-app.exe --runtime` entry point.
/// Only a non-GPUI renderer mode hands off to the lightweight runtime; corrupt
/// settings, a missing sibling, or the anti-loop guard keep GPUI resident.
fn app_should_delegate_to_runtime(
    settings: Option<&Settings>,
    no_delegate: bool,
    runtime_exists: bool,
) -> bool {
    !no_delegate
        && runtime_exists
        && settings.is_some_and(|settings| !settings.core.behavior.native_renderer.is_off())
}

/// Interactive launches bootstrap the lightweight resident runtime so opening
/// or closing Arem Studio never owns `PIPE_NAME` or the Explorer menu service.
fn app_should_bootstrap_runtime(
    flags: ResidentFlags,
    settings: Option<&Settings>,
    runtime_exists: bool,
) -> bool {
    !flags.daemon
        && !flags.editor
        && !flags.standalone_studio
        && !flags.compat_server
        && !flags.in_process
        && !flags.no_delegate
        && runtime_exists
        && settings.is_some_and(|settings| !settings.core.behavior.native_renderer.is_off())
}

fn wait_for_runtime_ready(pipe_name: &str, timeout: Duration, poll_interval: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if matches!(
            arem_win::PipeClient::request(
                pipe_name,
                &IpcRequest::Ping { popup: None },
                RUNTIME_PING_TIMEOUT_MS,
            ),
            Ok(IpcResponse::Pong { .. })
        ) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(poll_interval.min(deadline.saturating_duration_since(now)));
    }
}

fn spawn_bootstrap_runtime(runtime: &std::path::Path) -> bool {
    match std::process::Command::new(runtime)
        .args(["--runtime", NO_DELEGATE_FLAG])
        .spawn()
    {
        Ok(_) => {
            if wait_for_runtime_ready(PIPE_NAME, RUNTIME_BOOT_TIMEOUT, RUNTIME_BOOT_POLL) {
                true
            } else {
                tracing::warn!(
                    "arem-runtime.exe did not answer in time; serving the resident in-process"
                );
                false
            }
        }
        Err(error) => {
            tracing::warn!(%error, "Could not start arem-runtime.exe; serving the resident in-process");
            false
        }
    }
}

fn runtime_delegation_args(pid: u32) -> [String; 3] {
    [
        "--runtime".into(),
        format!("--after-pid={pid}"),
        NO_DELEGATE_FLAG.into(),
    ]
}

/// Preserve the public `arem-app.exe --runtime` boot entry while letting a
/// configured, installed runtime take ownership of the resident service.
fn delegate_to_runtime(no_delegate: bool) -> bool {
    let settings = Settings::load().ok();
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    let runtime = executable.with_file_name("arem-runtime.exe");
    if !app_should_delegate_to_runtime(settings.as_ref(), no_delegate, runtime.is_file()) {
        return false;
    }
    match PipeServer::try_bind(PIPE_NAME) {
        Ok(Some(listener)) => drop(listener),
        // Another resident instance already owns the name and handles requests.
        Ok(None) | Err(_) => return false,
    }
    let mut command = std::process::Command::new(runtime);
    command.args(runtime_delegation_args(std::process::id()));
    match command.spawn() {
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
    if first.as_deref() == Some(std::ffi::OsStr::new("--convert-nss")) {
        let rest: Vec<std::ffi::OsString> = args.collect();
        let path = match parse_convert_nss_args(&rest) {
            Ok(path) => path,
            Err(usage) => {
                let error = ConvertNssCliError::Usage(usage);
                eprintln!("{}", error.message());
                std::process::exit(error.exit_code());
            }
        };
        match run_convert_nss(&path) {
            Ok(conversion) => {
                print!("{}", conversion.toml);
                if !conversion.toml.ends_with('\n') {
                    println!();
                }
                eprintln!("{}", nss_cli_summary(&conversion));
                for warning in &conversion.warnings {
                    eprintln!(
                        "warning: line {} [{}]: {}",
                        warning.line, warning.code, warning.message
                    );
                }
                return;
            }
            Err(error) => {
                eprintln!("{}", error.message());
                std::process::exit(error.exit_code());
            }
        }
    }
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let resident = parse_resident_flags(&raw_args);
    let daemon = resident.daemon;
    let editor = resident.editor;
    let preview = resident.preview;
    let mut standalone_studio = resident.standalone_studio;
    let compat_server = resident.compat_server;
    let in_process = resident.in_process;
    let no_delegate = resident.no_delegate;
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
    if daemon && !lifecycle::wait_for_previous() {
        return;
    }
    if daemon
        && !editor
        && !preview
        && !standalone_studio
        && !in_process
        && delegate_to_runtime(no_delegate)
    {
        return;
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = std::env::temp_dir().join("arem-panic.log");
        let backtrace = std::backtrace::Backtrace::force_capture();
        let _ = std::fs::write(&path, format!("{info}\n\n{backtrace}\n"));
        default_hook(info);
    }));

    let runtime_path = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("arem-runtime.exe"));
    let runtime_exists = runtime_path.as_ref().is_some_and(|path| path.is_file());
    let loaded = Settings::load();
    let should_bootstrap =
        app_should_bootstrap_runtime(resident, loaded.as_ref().ok(), runtime_exists);
    let (settings, mut load_error): (Settings, Option<Message>) = match loaded {
        Ok(settings) => (settings, None),
        Err(err) => (Settings::default(), Some(err.into())),
    };
    let mut notify_resident = editor;
    if should_bootstrap {
        match PipeServer::try_bind(PIPE_NAME) {
            Ok(Some(probe)) => {
                drop(probe);
                if let Some(runtime) = runtime_path.as_deref()
                    && spawn_bootstrap_runtime(runtime)
                {
                    standalone_studio = true;
                    notify_resident = true;
                }
            }
            // Another resident already owns the pipe: forward to it below.
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "Could not probe the resident pipe; serving in-process");
            }
        }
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
    let mut service = AppState::new(settings);
    service.notify_resident = notify_resident;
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
        theme::sync_gpui_theme(&service.applied.core.theme, locale, cx);
        diagnostics::record_startup(platform, launched - platform, start.elapsed() - launched);
        let state = cx.new(|_| service);
        if let Some(err) = load_error {
            state.update(cx, |s, _| s.config_load_failed = true);
            tracing::warn!(error = %err.get(locale), "Using Nilesoft defaults");
            AppState::report_notice(&state, NoticeLevel::Error, Text::ReadConfigFailed, err, cx);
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
#[path = "main_tests.rs"]
mod tests;
