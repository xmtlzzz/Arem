//! Renderer-neutral request dispatch for the lightweight resident runtime.
//!
//! The service owns no tray, window or pipe. All side effects go through
//! [`RuntimeHost`], so every decision (native trial, compatibility delegation,
//! reload rollback, one-shot inspector state and launcher hand-off) is
//! exercisable without Explorer, GPUI or a real foreground menu.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use arem_core::{
    BehaviorConfig, BuiltinCommand, IpcRequest, IpcResponse, ItemAction, MatchCondition,
    MenuContext, MenuItemRule, MenuPosition, MenuScene, NativeRendererMode, QuickActionTarget,
    ResolvedEntry, ResolvedMenu, ResolvedOrigin, RuleKind, TargetKind, UiLocale, ipc::PopupProbe,
};
use arem_win::TrayEvent;
use arem_win::native_menu::NativePopupOutcome;
use arem_win::pipe::BranchLoader;

use crate::diagnostics::{self, RendererKind};
use crate::folders;
use crate::inspector::{RuntimeInspectorCapture, RuntimeInspectorSlot};
use crate::native_bridge::{
    self, NativeBridgeResult, NativeMenuBridge, NativeTrialFallbackReason, NativeTrialRun,
    PendingCustomAction,
};
use crate::policy::MenuPolicy;
use crate::settings::Settings;
use crate::ticket::{FIRST_SHOW, MenuActivation, PopupReply};

/// Loads settings for a reload. Injectable so a failed reload is deterministic.
pub type SettingsLoader = Arc<dyn Fn() -> Result<Settings, String> + Send + Sync>;
/// Refreshes the folder index from an immutable settings snapshot.
pub type FolderScanner = Arc<dyn Fn(&Settings) -> folders::Index + Send + Sync>;

/// Side effects that belong to the host process: launchers, the on-demand GPUI
/// compatibility server, Win32 popups, tray/taskbar lifetime and custom commands.
pub trait RuntimeHost: Send + Sync {
    fn launch_studio(&self);
    fn launch_preview(&self);
    fn show_compat(
        &self,
        request_id: u64,
        context: &MenuContext,
        first_show: Duration,
        load: &mut BranchLoader<'_>,
    ) -> Result<IpcResponse, String>;
    #[allow(clippy::too_many_arguments)]
    fn native_popup(
        &self,
        bridge: &mut NativeMenuBridge,
        context: &MenuContext,
        settings: &Settings,
        reply: PopupReply,
        receiver: mpsc::Receiver<IpcResponse>,
        stopping: &AtomicBool,
        load: &mut BranchLoader<'_>,
    ) -> NativeTrialRun;
    /// Starts the reusable Win32 popup host ahead of the first context menu.
    fn prewarm_native_popup(&self);
    fn execute_custom(&self, pending: PendingCustomAction);
    /// Applies a validated settings snapshot to the tray, taskbar listener and
    /// language/enablement state. Never called for a failed reload.
    fn apply_settings(&self, settings: &Settings, enabled: bool);
    /// Wakes the resident host loop after `StopResident` was acknowledged so the
    /// process can exit without periodic polling. Default no-op keeps test hosts simple.
    fn request_exit(&self) {}
    /// Best-effort notification that a reload succeeded, so an on-demand
    /// compatibility renderer can refresh its own policy. Must not block reload.
    fn notify_compat_reload(&self) {}
    fn shutdown(&self);
}

struct RuntimeState {
    enabled: bool,
    policy: MenuPolicy,
    generation: u64,
    capture: Option<RuntimeInspectorCapture>,
    prewarm_attempted: bool,
    slow_extensions: Vec<String>,
}

/// Shared resident dispatch state. Cloning shares the same live settings and
/// one-shot inspector slot.
#[derive(Clone)]
pub struct RuntimeService {
    state: Arc<Mutex<RuntimeState>>,
    // Shared across clones so settings publication and shutdown serialize together.
    publish: Arc<Mutex<()>>,
    host: Arc<dyn RuntimeHost>,
    inspector: RuntimeInspectorSlot,
    stopping: Arc<AtomicBool>,
    exit_requested: Arc<AtomicBool>,
    loader: SettingsLoader,
    scanner: FolderScanner,
    next_taskbar_id: Arc<AtomicU64>,
}

impl RuntimeService {
    pub fn new(settings: Settings, host: Arc<dyn RuntimeHost>) -> Self {
        Self::with_parts(
            settings,
            host,
            Arc::new(|| Settings::load().map_err(|error| error.get(UiLocale::EnUs).to_owned())),
            Arc::new(|settings| folders::scan_settings(settings, None)),
        )
    }

    pub fn with_parts(
        settings: Settings,
        host: Arc<dyn RuntimeHost>,
        loader: SettingsLoader,
        scanner: FolderScanner,
    ) -> Self {
        let enabled = settings.core.enabled;
        let policy = MenuPolicy::from_shared(Arc::new(settings), 1);
        Self {
            state: Arc::new(Mutex::new(RuntimeState {
                enabled,
                policy,
                generation: 1,
                capture: None,
                prewarm_attempted: false,
                slow_extensions: Vec::new(),
            })),
            publish: Arc::new(Mutex::new(())),
            host,
            inspector: RuntimeInspectorSlot::new(),
            stopping: Arc::new(AtomicBool::new(false)),
            exit_requested: Arc::new(AtomicBool::new(false)),
            loader,
            scanner,
            next_taskbar_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Publishes the initial tray/taskbar state and starts the one background
    /// folder scan. There is no polling loop and no background update service.
    pub fn start(&self) {
        let generation = {
            let _publish = self.lock_publish();
            if self.stopping.load(Ordering::Acquire) {
                return;
            }
            let (settings, enabled, generation) = {
                let state = self.lock();
                (Self::host_settings(&state), state.enabled, state.generation)
            };
            self.host.apply_settings(&settings, enabled);
            generation
        };
        self.spawn_folder_scan(generation);
    }

    pub fn handle(&self, request: IpcRequest, load: &mut BranchLoader<'_>) -> IpcResponse {
        match request {
            IpcRequest::MenuTimings => {
                let locale = self.lock().policy.behavior.locale;
                IpcResponse::MenuTimings {
                    rows: diagnostics::ipc_summary(locale),
                }
            }
            IpcRequest::Ping { popup } => self.ping(popup),
            IpcRequest::OpenStudio => {
                self.host.launch_studio();
                IpcResponse::Ack
            }
            IpcRequest::PreviewPopup => {
                self.host.launch_preview();
                IpcResponse::Ack
            }
            IpcRequest::ReloadConfig => self.reload(),
            IpcRequest::ArmInspector => {
                self.arm_inspector();
                IpcResponse::Ack
            }
            IpcRequest::TakeInspectorSnapshot => {
                let context = self.inspector.take_snapshot();
                self.lock().capture = None;
                IpcResponse::InspectorSnapshot { context }
            }
            IpcRequest::CancelInspector => {
                self.cancel_inspector();
                IpcResponse::Ack
            }
            // Additive 0.2.3 request: legacy hooks never send it, and older
            // clients only ever see the requests they already understand.
            IpcRequest::StopResident => {
                self.exit_requested.store(true, Ordering::Release);
                self.host.request_exit();
                IpcResponse::Ack
            }
            IpcRequest::ShowContextMenu {
                request_id,
                context,
            } => self.show_context_menu(request_id, context, load),
        }
    }

    /// Handles one tray event. Returns `true` when the resident host must exit.
    pub fn handle_tray(&self, event: TrayEvent) -> bool {
        match event {
            TrayEvent::OpenStudio => self.host.launch_studio(),
            TrayEvent::PreviewMenu => self.host.launch_preview(),
            TrayEvent::ReloadConfig => {
                let _ = self.reload();
            }
            TrayEvent::ToggleEnabled => self.toggle_enabled(),
            TrayEvent::Exit => {
                self.exit_requested.store(true, Ordering::Release);
                self.shutdown();
                return true;
            }
        }
        false
    }

    /// Replaces the active settings only after a complete load succeeds.
    pub fn reload(&self) -> IpcResponse {
        let loaded = match (self.loader)() {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "Keeping the previous valid runtime settings");
                return IpcResponse::ReloadResult {
                    ok: false,
                    error: Some(error),
                };
            }
        };
        let generation = {
            let _publish = self.lock_publish();
            if self.stopping.load(Ordering::Acquire) {
                return IpcResponse::ReloadResult {
                    ok: false,
                    error: Some("runtime is shutting down".into()),
                };
            }
            let (settings, enabled, generation) = {
                let mut state = self.lock();
                let mut settings = loaded;
                // Keep the previous index until the new background scan completes.
                settings.folders = Arc::clone(&state.policy.settings.folders);
                state.generation = state.generation.wrapping_add(1).max(1);
                let generation = state.generation;
                let settings = Arc::new(settings);
                state.enabled = settings.core.enabled;
                state.policy = MenuPolicy::from_shared(Arc::clone(&settings), generation);
                state.slow_extensions.clear();
                (settings, state.enabled, generation)
            };
            self.host.apply_settings(&settings, enabled);
            generation
        };
        self.spawn_folder_scan(generation);
        self.host.notify_compat_reload();
        IpcResponse::ReloadResult {
            ok: true,
            error: None,
        }
    }

    pub fn settings(&self) -> Settings {
        self.lock().policy.settings.as_ref().clone()
    }

    pub fn enabled(&self) -> bool {
        self.lock().enabled
    }

    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        let publish = self.lock_publish();
        self.cancel_inspector();
        drop(publish);
        self.host.shutdown();
    }

    /// One-shot early prewarm requested by the popup hint. Shares
    /// `prewarm_attempted` with the first eligible Ping so only one runs.
    pub fn try_early_prewarm(&self) {
        let settings = {
            let mut state = self.lock();
            let behavior = &state.policy.settings.core.behavior;
            if state.prewarm_attempted
                || !state.enabled
                || !state.policy.enabled
                || self.stopping.load(Ordering::Acquire)
                || diagnostics::cooling_down()
                || self.inspector.is_armed()
                || behavior.native_renderer != NativeRendererMode::Enabled
                || !behavior.excluded_window_classes.is_empty()
                || behavior
                    .excluded_processes
                    .iter()
                    .any(|name| name.trim().eq_ignore_ascii_case("explorer.exe"))
            {
                return;
            }
            state.prewarm_attempted = true;
            Arc::clone(&state.policy.settings)
        };
        if !self.stopping.load(Ordering::Acquire)
            && !diagnostics::cooling_down()
            && !self.inspector.is_armed()
            && popup_prewarm_config_eligible(&settings, false)
        {
            self.host.prewarm_native_popup();
        }
    }

    pub fn prewarm_attempted(&self) -> bool {
        self.lock().prewarm_attempted
    }

    /// Whether a `StopResident` request asked the host process to exit. The
    /// host loop owns teardown so the acknowledgement is flushed first.
    pub fn exit_requested(&self) -> bool {
        self.exit_requested.load(Ordering::Acquire)
    }

    fn ping(&self, popup: Option<PopupProbe>) -> IpcResponse {
        let mut state = self.lock();
        let armed = self.inspector.is_armed();
        let enabled =
            state.enabled && !self.stopping.load(Ordering::Acquire) && !diagnostics::cooling_down();
        // An armed one-shot inspector needs the complete icon set.
        let icon_skip = (enabled && !armed)
            .then(|| state.policy.icon_skip.clone())
            .flatten();
        let eligible_probe = if enabled && !armed {
            popup.as_ref()
        } else {
            None
        };
        let wants_file_policy = eligible_probe.is_some_and(|probe| {
            state.policy.file_policy.is_some()
                && !probe.shift_down
                && !probe.ctrl_down
                && !probe.alt_down
                && !probe.win_down
        });
        let wants_prewarm = eligible_probe.is_some()
            && !state.prewarm_attempted
            && state.policy.settings.core.behavior.native_renderer == NativeRendererMode::Enabled;
        // Lazily evaluate the probe fallback once and share it between the
        // file-policy response and the one-shot prewarm.
        let popup_allowed = if wants_file_policy || wants_prewarm {
            eligible_probe
                .is_some_and(|probe| state.policy.fallback(&popup_probe_context(probe)).is_none())
        } else {
            false
        };
        let file_policy = if wants_file_policy && popup_allowed {
            state.policy.file_policy.clone()
        } else {
            None
        };
        let response = IpcResponse::Pong {
            version: env!("CARGO_PKG_VERSION").into(),
            enabled,
            lazy_submenus: state.policy.lazy_submenus,
            icon_skip,
            file_policy,
        };
        let prewarm_settings = if wants_prewarm && popup_allowed {
            state.prewarm_attempted = true;
            Some(Arc::clone(&state.policy.settings))
        } else {
            None
        };
        drop(state);
        // The first eligible probe owns the one-shot attempt; repeated probes
        // skip the system eligibility query and host call entirely.
        if let Some(settings) = prewarm_settings
            && !self.stopping.load(Ordering::Acquire)
            && popup_prewarm_config_eligible(&settings, false)
            && !self.stopping.load(Ordering::Acquire)
        {
            self.host.prewarm_native_popup();
        }
        response
    }

    fn arm_inspector(&self) {
        // Retire the previous guard before arming again. Dropping an armed
        // guard would otherwise disarm the freshly created capture.
        let previous = self.lock().capture.take();
        drop(previous);
        self.inspector.cancel();
        let capture = self.inspector.arm();
        self.lock().capture = Some(capture);
    }

    fn cancel_inspector(&self) {
        self.inspector.cancel();
        self.lock().capture = None;
    }

    fn toggle_enabled(&self) {
        let _publish = self.lock_publish();
        if self.stopping.load(Ordering::Acquire) {
            return;
        }
        let (settings, enabled) = {
            let mut state = self.lock();
            state.enabled = !state.enabled;
            state.policy.enabled = state.enabled;
            (Self::host_settings(&state), state.enabled)
        };
        // Reapply the full snapshot so the tray check mark and taskbar listener
        // follow the pause/resume state immediately.
        self.host.apply_settings(&settings, enabled);
    }

    #[allow(clippy::too_many_arguments)]
    fn show_context_menu(
        &self,
        request_id: u64,
        context: MenuContext,
        load: &mut BranchLoader<'_>,
    ) -> IpcResponse {
        let first_deadline = Instant::now() + FIRST_SHOW;
        let sample = diagnostics::Request::start(&context);
        let (fallback, settings, native_mode, generation) = {
            let state = self.lock();
            (
                state.policy.fallback(&context).or_else(|| {
                    diagnostics::cooling_down().then_some(diagnostics::COOLDOWN_REASON)
                }),
                Arc::clone(&state.policy.settings),
                state.policy.settings.core.behavior.native_renderer,
                state.generation,
            )
        };
        if let Some(reason) = fallback {
            diagnostics::record_bypass(reason);
            return sample.finish(
                None,
                IpcResponse::FallbackNative {
                    request_id,
                    reason: reason.into(),
                },
            );
        }

        let armed = self.inspector.is_armed();
        if armed {
            // Capture the root menu even when the Win32 gate rejects this scene
            // and the compatibility renderer shows it instead.
            self.inspector.record_if_armed(&context);
        }

        if native_mode.is_off() {
            diagnostics::record_native_fallback("native_off");
            return self.compat(
                request_id,
                &context,
                first_deadline,
                load,
                sample,
                "native_off",
            );
        }
        match native_bridge::check_runtime_native_trial_eligibility(
            settings.as_ref(),
            &context,
            armed,
        ) {
            Ok(()) => {
                let context = Arc::new(context);
                let mut bridge = NativeMenuBridge::new(
                    request_id,
                    Arc::clone(&settings),
                    Arc::clone(&context),
                    armed.then(|| self.inspector.hook()),
                );
                if bridge.is_empty() {
                    diagnostics::record_native_fallback(
                        NativeTrialFallbackReason::EmptyMenu.code(),
                    );
                    return sample.with_renderer(RendererKind::Win32Native).finish(
                        None,
                        IpcResponse::FallbackNative {
                            request_id,
                            reason: "Arem resolved an empty menu".into(),
                        },
                    );
                }
                let remaining = first_deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return sample.finish(
                        None,
                        IpcResponse::FallbackNative {
                            request_id,
                            reason: "Arem menu did not appear in time".into(),
                        },
                    );
                }
                let (reply, receiver) = PopupReply::with_timeout(request_id, remaining);
                match self.host.native_popup(
                    &mut bridge,
                    &context,
                    settings.as_ref(),
                    reply,
                    receiver,
                    &self.stopping,
                    load,
                ) {
                    NativeTrialRun::Completed {
                        outcome,
                        shown_at,
                        build,
                    } => {
                        let result = bridge.finish_to_ipc(outcome);
                        tracing::debug!(activation = ?result.activation, "Runtime native menu completed");
                        self.dispatch_custom(result.custom_execution);
                        let shown = shown_at.is_some();
                        let response = sample
                            .with_renderer(RendererKind::Win32Native)
                            .with_build(build)
                            .finish(shown_at, result.response);
                        if slow_adaptation_enabled(&settings) {
                            self.observe_slow_extension(&context, shown, armed, generation);
                        }
                        response
                    }
                    NativeTrialRun::TryGpuiFallback {
                        reason,
                        reply,
                        receiver,
                        ..
                    } => {
                        drop(reply);
                        drop(receiver);
                        diagnostics::record_native_fallback(reason.code());
                        self.compat(
                            request_id,
                            &context,
                            first_deadline,
                            load,
                            sample,
                            reason.code(),
                        )
                    }
                    NativeTrialRun::FallbackInstant { reason } => {
                        sample.with_renderer(RendererKind::Win32Native).finish(
                            None,
                            IpcResponse::FallbackNative {
                                request_id,
                                reason: reason.into(),
                            },
                        )
                    }
                }
            }
            Err(reason) => {
                diagnostics::record_native_fallback(reason.code());
                self.compat(
                    request_id,
                    &context,
                    first_deadline,
                    load,
                    sample,
                    reason.code(),
                )
            }
        }
    }

    fn compat(
        &self,
        request_id: u64,
        context: &MenuContext,
        first_deadline: Instant,
        load: &mut BranchLoader<'_>,
        sample: diagnostics::Request,
        reason: &'static str,
    ) -> IpcResponse {
        let remaining = first_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return sample.finish(
                None,
                IpcResponse::FallbackNative {
                    request_id,
                    reason: "Arem menu did not appear in time".into(),
                },
            );
        }
        match self.host.show_compat(request_id, context, remaining, load) {
            Ok(response) => {
                tracing::debug!(reason, "Delegated menu to the compatibility renderer");
                sample
                    .with_renderer(RendererKind::Gpui)
                    .finish(None, response)
            }
            Err(error) => {
                tracing::warn!(reason, %error, "Compatibility renderer unavailable");
                diagnostics::record_native_fallback("compat_unavailable");
                sample.finish(
                    None,
                    IpcResponse::FallbackNative {
                        request_id,
                        reason: "Arem compatibility renderer is unavailable".into(),
                    },
                )
            }
        }
    }

    /// Taskbar menus prefer Win32 and only use the compatibility server when the
    /// theme/accessibility gate rejects the native renderer.
    pub fn show_taskbar(&self, context: &MenuContext) {
        let settings = {
            let state = self.lock();
            if !state.enabled || state.policy.fallback(context).is_some() {
                return;
            }
            Arc::clone(&state.policy.settings)
        };
        if self.stopping.load(Ordering::Acquire) || diagnostics::cooling_down() {
            return;
        }
        let request_id = self.next_taskbar_id.fetch_add(1, Ordering::Relaxed);
        let first_deadline = Instant::now() + FIRST_SHOW;
        let mut load = |_: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
        if native_bridge::native_taskbar_eligible(&settings) {
            let armed = self.inspector.is_armed();
            if armed {
                self.inspector.record_if_armed(context);
            }
            let mut bridge = NativeMenuBridge::new(
                request_id,
                Arc::clone(&settings),
                context.clone(),
                armed.then(|| self.inspector.hook()),
            );
            let (reply, receiver) = PopupReply::with_timeout(request_id, FIRST_SHOW);
            match self.host.native_popup(
                &mut bridge,
                context,
                &settings,
                reply,
                receiver,
                &self.stopping,
                &mut load,
            ) {
                NativeTrialRun::Completed {
                    outcome,
                    shown_at,
                    build,
                } => {
                    let result = bridge.finish_to_ipc(outcome);
                    self.dispatch_custom(result.custom_execution);
                    let _ = diagnostics::Request::start(context)
                        .with_renderer(RendererKind::Win32Native)
                        .with_build(build)
                        .finish(shown_at, result.response);
                    return;
                }
                NativeTrialRun::TryGpuiFallback { reason, .. } => {
                    diagnostics::record_native_fallback(reason.code());
                }
                NativeTrialRun::FallbackInstant { .. } => return,
            }
        }
        let sample = diagnostics::Request::start(context);
        diagnostics::record_native_fallback("taskbar");
        let _ = self.compat(
            request_id,
            context,
            first_deadline,
            &mut load,
            sample,
            "taskbar",
        );
    }

    /// Shows a custom-first menu for a single local file, or for a single
    /// regular local folder when `:folders` is explicitly configured. Returns
    /// `true` when the gesture was handled (cancelled or a custom action was
    /// selected) and `false` when the caller should continue with the existing
    /// native flow.
    pub fn show_custom_first(&self, context: &MenuContext) -> bool {
        let Some(target) = custom_first_target(context) else {
            return false;
        };
        if self.inspector.is_armed()
            || self.stopping.load(Ordering::Acquire)
            || diagnostics::cooling_down()
        {
            return false;
        }
        let settings = {
            let state = self.lock();
            if !state.enabled || state.capture.is_some() || state.policy.fallback(context).is_some()
            {
                return false;
            }
            let path = std::path::Path::new(&context.paths[0]);
            let behavior = &state.policy.settings.core.behavior;
            let configured = match target {
                CustomFirstTarget::File => behavior.custom_first_matches(path),
                CustomFirstTarget::Folder => custom_first_folders_enabled(behavior),
            };
            let adapted = target == CustomFirstTarget::File
                && !configured
                && slow_adaptation_enabled(&state.policy.settings)
                && is_explorer_process(&context.source_process)
                && state
                    .slow_extensions
                    .iter()
                    .any(|extension| path_matches_extension(path, extension));
            if (!configured && !adapted) || (adapted && self.inspector.is_armed()) {
                return false;
            }
            Arc::clone(&state.policy.settings)
        };
        if !native_bridge::native_taskbar_eligible(&settings)
            || settings.core.behavior.native_renderer != NativeRendererMode::Enabled
            || !settings.core.behavior.show_native_items
        {
            return false;
        }
        let Some(derived) = custom_first_menu_settings(&settings) else {
            return false;
        };
        let derived = Arc::new(derived);
        let request_id = self.next_taskbar_id.fetch_add(1, Ordering::Relaxed);
        let mut bridge =
            NativeMenuBridge::new(request_id, Arc::clone(&derived), context.clone(), None);
        if !bridge.with_resolved_menu(custom_first_has_actions) {
            return false;
        }
        let (reply, receiver) = PopupReply::with_timeout(request_id, FIRST_SHOW);
        let mut load = |_: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
        match self.host.native_popup(
            &mut bridge,
            context,
            &derived,
            reply,
            receiver,
            &self.stopping,
            &mut load,
        ) {
            NativeTrialRun::Completed { outcome, .. } => {
                if matches!(&outcome, NativePopupOutcome::Dismissed) {
                    let _ = bridge.finish_to_ipc(outcome);
                    return true;
                }
                let NativeBridgeResult {
                    activation,
                    custom_execution,
                    ..
                } = bridge.finish_to_ipc(outcome);
                match activation {
                    MenuActivation::Custom { rule_id, .. }
                        if rule_id == CUSTOM_FIRST_FULL_MENU_ID =>
                    {
                        false
                    }
                    MenuActivation::Custom { .. } => {
                        let Some(pending) = custom_execution else {
                            return false;
                        };
                        self.dispatch_custom(Some(pending));
                        true
                    }
                    _ => false,
                }
            }
            NativeTrialRun::TryGpuiFallback { .. } | NativeTrialRun::FallbackInstant { .. } => {
                false
            }
        }
    }

    /// Session-only adaptive opt-in: after an ordinary Explorer menu has been
    /// successfully shown and closed, remember slow extensions when
    /// `custom_first_extensions` explicitly contains `:slow`. The real
    /// settings snapshot stays untouched; only a temporary host copy is built.
    fn observe_slow_extension(
        &self,
        context: &MenuContext,
        shown: bool,
        inspector_armed: bool,
        generation: u64,
    ) {
        if !shown
            || inspector_armed
            || self.stopping.load(Ordering::Acquire)
            || self.inspector.is_armed()
            || custom_first_target(context) != Some(CustomFirstTarget::File)
            || !is_explorer_process(&context.source_process)
        {
            return;
        }
        let Some(phases) = context
            .capture
            .as_deref()
            .and_then(|capture| capture.shell_phases_us)
        else {
            return;
        };
        if phases[3] < SLOW_MENU_PHASE_US {
            return;
        }
        let path = std::path::Path::new(&context.paths[0]);
        let _publish = self.lock_publish();
        if self.stopping.load(Ordering::Acquire) {
            return;
        }
        let (settings, enabled) = {
            let mut state = self.lock();
            if state.generation != generation
                || !state.enabled
                || state.capture.is_some()
                || self.inspector.is_armed()
                || state.policy.fallback(context).is_some()
                || state.policy.settings.core.behavior.native_renderer
                    != NativeRendererMode::Enabled
                || !state.policy.settings.core.behavior.show_native_items
                || !slow_adaptation_enabled(&state.policy.settings)
                || !native_bridge::native_taskbar_eligible(&state.policy.settings)
                || state
                    .policy
                    .settings
                    .core
                    .behavior
                    .custom_first_matches(path)
            {
                return;
            }
            let Some(extension) = safe_slow_extension(path) else {
                return;
            };
            if state.slow_extensions.len() >= MAX_SLOW_EXTENSIONS
                || state
                    .slow_extensions
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&extension))
            {
                return;
            }
            state.slow_extensions.push(extension);
            (Self::host_settings(&state), state.enabled)
        };
        self.host.apply_settings(&settings, enabled);
    }

    fn dispatch_custom(&self, pending: Option<PendingCustomAction>) {
        let Some(pending) = pending else {
            return;
        };
        let builtin = match &pending.action {
            ItemAction::Builtin { command } => Some(*command),
            _ => None,
        };
        match builtin {
            Some(BuiltinCommand::OpenStudio) => self.host.launch_studio(),
            Some(BuiltinCommand::ReloadConfig) => {
                let _ = self.reload();
            }
            _ => self.host.execute_custom(pending),
        }
    }

    fn spawn_folder_scan(&self, generation: u64) {
        let settings = Arc::clone(&self.lock().policy.settings);
        let state = Arc::clone(&self.state);
        let scanner = Arc::clone(&self.scanner);
        let spawned = std::thread::Builder::new()
            .name("arem-runtime-folders".into())
            .spawn(move || {
                let index = scanner(&settings);
                let mut state = state.lock().unwrap_or_else(|err| err.into_inner());
                if state.generation != generation {
                    return;
                }
                // Folder contents do not change filtering or icon policy. Keep
                // in-flight menus on their snapshot and preserve tray pauses.
                drop(settings);
                Arc::make_mut(&mut state.policy.settings).folders = Arc::new(index);
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "Could not start the folder index refresh");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RuntimeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_publish(&self) -> std::sync::MutexGuard<'_, ()> {
        self.publish.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn host_settings(state: &RuntimeState) -> Arc<Settings> {
        if state.slow_extensions.is_empty() || !slow_adaptation_enabled(&state.policy.settings) {
            return Arc::clone(&state.policy.settings);
        }
        let mut settings = state.policy.settings.as_ref().clone();
        settings
            .core
            .behavior
            .custom_first_extensions
            .extend(state.slow_extensions.iter().cloned());
        Arc::new(settings)
    }
}

pub(crate) const CUSTOM_FIRST_FULL_MENU_ID: &str = "arem.custom-first.full-menu";
const CUSTOM_FIRST_SLOW_TOKEN: &str = ":slow";
const SLOW_MENU_PHASE_US: u64 = 200_000;
const MAX_SLOW_EXTENSIONS: usize = 16;
const MAX_SLOW_EXTENSION_BYTES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CustomFirstTarget {
    File,
    Folder,
}

fn custom_first_folders_enabled(behavior: &BehaviorConfig) -> bool {
    behavior
        .custom_first_extensions
        .iter()
        .any(|configured| configured.trim().eq_ignore_ascii_case(":folders"))
}

fn slow_adaptation_enabled(settings: &Settings) -> bool {
    settings
        .core
        .behavior
        .custom_first_extensions
        .iter()
        .any(|configured| {
            configured
                .trim()
                .eq_ignore_ascii_case(CUSTOM_FIRST_SLOW_TOKEN)
        })
}

fn is_explorer_process(source_process: &str) -> bool {
    source_process
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("explorer.exe")
}

fn path_matches_extension(path: &std::path::Path, extension: &str) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|actual| actual.eq_ignore_ascii_case(extension))
}

fn safe_slow_extension(path: &std::path::Path) -> Option<String> {
    let extension = path.extension()?.to_str()?;
    if extension.is_empty()
        || extension.len() > MAX_SLOW_EXTENSION_BYTES
        || !extension
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return None;
    }
    Some(extension.to_ascii_lowercase())
}

fn custom_first_has_reserved_id(settings: &Settings) -> bool {
    menu_items_have_reserved_id(&settings.core.items)
}

fn menu_items_have_reserved_id(items: &[MenuItemRule]) -> bool {
    items.iter().any(|item| {
        item.id == CUSTOM_FIRST_FULL_MENU_ID || menu_items_have_reserved_id(&item.children)
    })
}

fn custom_first_target(context: &MenuContext) -> Option<CustomFirstTarget> {
    let target = match context.targets.as_slice() {
        [TargetKind::File] => CustomFirstTarget::File,
        [TargetKind::Directory] => CustomFirstTarget::Folder,
        _ => return None,
    };
    if context.paths.len() != 1
        || context.virtual_context.is_some()
        || context.shift_down
        || context.ctrl_down
        || context.alt_down
        || context.win_down
        || (target == CustomFirstTarget::Folder && !is_explorer_process(&context.source_process))
    {
        return None;
    }
    let local = match target {
        CustomFirstTarget::File => native_bridge::is_local_drive_path(&context.paths[0]),
        CustomFirstTarget::Folder => is_local_folder_path(&context.paths[0]),
    };
    local.then_some(target)
}

fn is_local_folder_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() <= 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
        || path.ends_with(['\\', '/'])
        || path[3..].contains(':')
        || std::path::Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                ["lnk", "url", "pif"]
                    .iter()
                    .any(|shortcut| extension.eq_ignore_ascii_case(shortcut))
            })
    {
        return false;
    }
    path[3..].split(['\\', '/']).all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && arem_core::create::validate_leaf(part).is_ok()
    })
}

fn custom_first_menu_settings(settings: &Settings) -> Option<Settings> {
    if custom_first_has_reserved_id(settings) {
        return None;
    }
    // Derive the host menu directly from the reviewed in-memory module payload.
    // Showing a popup never opens module files, and native-only modules are
    // discarded by this host anyway.
    let mut imported_item_count = 0usize;
    let mut has_loaded_module = false;
    for module in &settings.imports {
        let Some(loaded_items) = module.loaded_items() else {
            continue;
        };
        has_loaded_module = true;
        if menu_items_have_reserved_id(loaded_items) {
            return None;
        }
        imported_item_count += loaded_items.len();
    }
    let mut items = Vec::with_capacity(settings.core.items.len() + imported_item_count + 1);
    items.extend(settings.core.items.iter().cloned());
    for module in &settings.imports {
        if let Some(loaded_items) = module.loaded_items() {
            items.extend(loaded_items.iter().cloned());
        }
    }
    let title = match settings.core.behavior.locale {
        UiLocale::ZhCn => "完整菜单",
        UiLocale::EnUs => "Full menu",
    };
    items.push(MenuItemRule {
        id: CUSTOM_FIRST_FULL_MENU_ID.into(),
        title: title.into(),
        icon: Some("ellipsis".into()),
        enabled: true,
        kind: RuleKind::Item,
        position: MenuPosition::Bottom,
        condition: MatchCondition::default(),
        action: Some(ItemAction::Builtin {
            command: BuiltinCommand::ReloadConfig,
        }),
        children: Vec::new(),
    });
    let quick_actions: Vec<_> = settings
        .core
        .quick_actions
        .iter()
        .filter(|quick| matches!(&quick.target, QuickActionTarget::Custom(_)))
        .cloned()
        .collect();
    let mut behavior = settings.core.behavior.clone();
    behavior.show_quick_actions = !quick_actions.is_empty();
    behavior.compact_quick_actions = false;
    behavior.show_native_items = false;
    behavior.menu_scene = MenuScene::Off;
    behavior.enable_search = false;
    Some(Settings {
        folders: Arc::clone(&settings.folders),
        // Materialized modules must not expand again when the host resolves it.
        imports: if has_loaded_module {
            Vec::new()
        } else {
            settings.imports.clone()
        },
        core: arem_core::AremConfig {
            enabled: true,
            behavior,
            theme: settings.core.theme.clone(),
            quick_actions,
            items,
            native_rules: Vec::new(),
        },
        appearance: settings.appearance.clone(),
        subtitles: settings.subtitles.clone(),
    })
}

fn custom_first_has_actions(menu: &ResolvedMenu) -> bool {
    fn has_actions(entries: &[ResolvedEntry]) -> bool {
        entries.iter().any(|entry| match entry {
            ResolvedEntry::Action(action) => {
                action.enabled && action.id != CUSTOM_FIRST_FULL_MENU_ID
            }
            ResolvedEntry::SubMenu(submenu) => submenu.enabled && has_actions(&submenu.children),
            ResolvedEntry::Separator => false,
        })
    }
    menu.quick_actions
        .iter()
        .any(|quick| quick.enabled && matches!(&quick.origin, Some(ResolvedOrigin::Custom { .. })))
        || has_actions(&menu.entries)
}

fn popup_probe_context(probe: &PopupProbe) -> MenuContext {
    MenuContext {
        window_class: probe.window_class.clone(),
        source_process: "explorer.exe".into(),
        shift_down: probe.shift_down,
        ctrl_down: probe.ctrl_down,
        alt_down: probe.alt_down,
        win_down: probe.win_down,
        ..Default::default()
    }
}

#[cfg(not(test))]
fn popup_prewarm_config_eligible(settings: &Settings, inspector_armed: bool) -> bool {
    native_bridge::native_trial_config_eligible(settings, inspector_armed)
}

#[cfg(test)]
fn popup_prewarm_config_eligible(settings: &Settings, inspector_armed: bool) -> bool {
    // Unit tests must not depend on the machine's accessibility settings.
    native_bridge::native_trial_config_eligible_with(settings, inspector_armed, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use arem_core::{
        EscapeKey, IpcResponse, ItemAction, MatchCondition, MenuCommandRef, MenuItemRule,
        NativeMenuItem, NativeRendererMode, QuickAction, QuickActionTarget, ResolvedAction,
        ResolvedQuickAction, ResolvedSubMenu, RuleKind, TargetKind, UiLocale, VirtualContext,
        VirtualFolder, ipc::PopupFilePolicy,
    };
    use arem_win::native_menu::{ExpandDispatch, NativePopupOutcome};
    use arem_win::pipe::{BranchLoader, PipeServer};

    type NativeFn = Arc<
        dyn Fn(
                &NativeMenuBridge,
                &MenuContext,
                PopupReply,
                mpsc::Receiver<IpcResponse>,
            ) -> NativeTrialRun
            + Send
            + Sync,
    >;

    #[derive(Default)]
    struct Counts {
        studio: AtomicUsize,
        preview: AtomicUsize,
        compat: AtomicUsize,
        native: AtomicUsize,
        custom: AtomicUsize,
        applied: AtomicUsize,
        applied_settings: Mutex<Vec<(Settings, bool)>>,
        shutdown: AtomicUsize,
        prewarm: AtomicUsize,
        exit_requests: AtomicUsize,
        compat_reloads: AtomicUsize,
    }

    struct FakeHost {
        counts: Arc<Counts>,
        native: NativeFn,
    }

    impl FakeHost {
        fn new(native: NativeFn) -> (Arc<Self>, Arc<Counts>) {
            let counts = Arc::new(Counts::default());
            (
                Arc::new(Self {
                    counts: Arc::clone(&counts),
                    native,
                }),
                counts,
            )
        }
    }

    impl RuntimeHost for FakeHost {
        fn launch_studio(&self) {
            self.counts.studio.fetch_add(1, Ordering::Relaxed);
        }

        fn launch_preview(&self) {
            self.counts.preview.fetch_add(1, Ordering::Relaxed);
        }

        fn show_compat(
            &self,
            request_id: u64,
            context: &MenuContext,
            _first_show: Duration,
            load: &mut BranchLoader<'_>,
        ) -> Result<IpcResponse, String> {
            self.counts.compat.fetch_add(1, Ordering::Relaxed);
            let command_id = if context
                .native_items
                .first()
                .is_some_and(|item| item.deferred)
            {
                load(0).first().map_or(77, |item| item.command_id)
            } else {
                77
            };
            Ok(IpcResponse::InvokeNative {
                request_id,
                command_id,
            })
        }

        fn native_popup(
            &self,
            bridge: &mut NativeMenuBridge,
            context: &MenuContext,
            _settings: &Settings,
            reply: PopupReply,
            receiver: mpsc::Receiver<IpcResponse>,
            _stopping: &AtomicBool,
            _load: &mut BranchLoader<'_>,
        ) -> NativeTrialRun {
            self.counts.native.fetch_add(1, Ordering::Relaxed);
            (self.native)(bridge, context, reply, receiver)
        }

        fn prewarm_native_popup(&self) {
            self.counts.prewarm.fetch_add(1, Ordering::Relaxed);
        }

        fn execute_custom(&self, _pending: PendingCustomAction) {
            self.counts.custom.fetch_add(1, Ordering::Relaxed);
        }

        fn apply_settings(&self, settings: &Settings, enabled: bool) {
            self.counts.applied.fetch_add(1, Ordering::Relaxed);
            self.counts
                .applied_settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((settings.clone(), enabled));
        }

        fn request_exit(&self) {
            self.counts.exit_requests.fetch_add(1, Ordering::Relaxed);
        }

        fn notify_compat_reload(&self) {
            self.counts.compat_reloads.fetch_add(1, Ordering::Relaxed);
        }

        fn shutdown(&self) {
            self.counts.shutdown.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn dismiss(
        _bridge: &NativeMenuBridge,
        _context: &MenuContext,
        _reply: PopupReply,
        _receiver: mpsc::Receiver<IpcResponse>,
    ) -> NativeTrialRun {
        NativeTrialRun::Completed {
            outcome: NativePopupOutcome::Dismissed,
            shown_at: Some(Instant::now()),
            build: None,
        }
    }

    fn lazy_capture(
        bridge: &NativeMenuBridge,
        _context: &MenuContext,
        _reply: PopupReply,
        _receiver: mpsc::Receiver<IpcResponse>,
    ) -> NativeTrialRun {
        if let ExpandDispatch::Pending(_) = bridge.session().request_expand(0)
            && let Some(fetch) = bridge.session().take_next_fetch()
        {
            let _ = bridge.session().deliver_reply(
                fetch.generation,
                fetch.deferred_index,
                vec![NativeMenuItem {
                    command_id: 9123,
                    title: "Lazy Child".into(),
                    raw_title: "Lazy Child".into(),
                    enabled: true,
                    ..Default::default()
                }],
            );
        }
        dismiss(bridge, _context, _reply, _receiver)
    }

    fn native_failure(
        _bridge: &NativeMenuBridge,
        context: &MenuContext,
        reply: PopupReply,
        receiver: mpsc::Receiver<IpcResponse>,
    ) -> NativeTrialRun {
        NativeTrialRun::TryGpuiFallback {
            reason: NativeTrialFallbackReason::WindowInitFailed,
            context: context.clone(),
            reply,
            receiver,
        }
    }

    fn trial_settings() -> Settings {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        settings
    }

    fn enabled_settings() -> Settings {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = NativeRendererMode::Enabled;
        settings
    }

    fn txt_context() -> MenuContext {
        let mut context = MenuContext::sample_file();
        context.paths = vec![r"C:\Users\Alex\Projects\Arem Studio\notes.txt".into()];
        context.targets = vec![TargetKind::File];
        context.virtual_context = None;
        context
    }

    fn slow_context(path: &str, phase_us: u64) -> MenuContext {
        let mut context = txt_context();
        context.paths = vec![path.into()];
        context.capture = Some(Box::new(arem_core::MenuCaptureStats {
            shell_phases_us: Some([0, 0, 0, phase_us]),
            ..Default::default()
        }));
        context
    }

    fn slow_enabled_settings() -> Settings {
        let mut settings = custom_first_settings(UiLocale::EnUs);
        settings.core.behavior.custom_first_extensions = vec![CUSTOM_FIRST_SLOW_TOKEN.into()];
        settings
    }

    fn open_native(service: &RuntimeService, request_id: u64, context: MenuContext) -> IpcResponse {
        let mut loader = |_| vec![];
        service.handle(
            IpcRequest::ShowContextMenu {
                request_id,
                context,
            },
            &mut loader,
        )
    }

    fn run_slow_menu(
        settings: Settings,
        context: MenuContext,
        arm_inspector: bool,
    ) -> (RuntimeService, Arc<Counts>) {
        let (service, counts) = self::service(settings, Arc::new(dismiss));
        if arm_inspector {
            let mut loader = |_| vec![];
            assert_eq!(
                service.handle(IpcRequest::ArmInspector, &mut loader),
                IpcResponse::Ack
            );
        }
        let _ = open_native(&service, 900, context);
        (service, counts)
    }

    fn deferred_txt_context() -> MenuContext {
        let mut context = txt_context();
        context.native_items = vec![NativeMenuItem {
            deferred: true,
            title: "7-Zip".into(),
            raw_title: "7-Zip".into(),
            enabled: true,
            ..Default::default()
        }];
        context
    }

    fn service(settings: Settings, native: NativeFn) -> (RuntimeService, Arc<Counts>) {
        let (host, counts) = FakeHost::new(native);
        let service = RuntimeService::with_parts(
            settings,
            host,
            Arc::new(|| Ok(trial_settings())),
            Arc::new(|_| folders::Index::default()),
        );
        (service, counts)
    }

    fn pong_file_policy(response: IpcResponse) -> Option<PopupFilePolicy> {
        match response {
            IpcResponse::Pong { file_policy, .. } => file_policy,
            other => panic!("expected a pong response, got {other:?}"),
        }
    }

    fn custom_first_settings(locale: UiLocale) -> Settings {
        let mut settings = enabled_settings();
        settings.core.behavior.locale = locale;
        settings.core.behavior.custom_first_extensions =
            vec![".TXT".into(), "md".into(), "*.pdf".into()];
        settings.core.behavior.show_quick_actions = true;
        settings.core.behavior.show_native_items = true;
        let rule = |id: &str, title: &str, condition: MatchCondition| MenuItemRule {
            id: id.into(),
            title: title.into(),
            icon: None,
            enabled: true,
            kind: RuleKind::Item,
            position: arem_core::MenuPosition::Middle,
            condition,
            action: Some(ItemAction::CopyText {
                template: "@sel.paths".into(),
            }),
            children: Vec::new(),
        };
        let file = MatchCondition {
            targets: vec![TargetKind::File],
            ..Default::default()
        };
        settings.core.items = vec![
            rule(
                "custom-txt",
                "Custom TXT",
                MatchCondition {
                    extensions: vec!["txt".into()],
                    ..file.clone()
                },
            ),
            MenuItemRule {
                enabled: false,
                ..rule("disabled", "Disabled", file.clone())
            },
            rule(
                "pdf-only",
                "PDF only",
                MatchCondition {
                    extensions: vec!["pdf".into()],
                    ..file
                },
            ),
        ];
        settings
    }

    fn attach_imported_modules(settings: Settings, modules: &[(&str, &str)]) -> Settings {
        static NEXT_IMPORT_DIR: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "arem-service-custom-first-{}-{}",
            std::process::id(),
            NEXT_IMPORT_DIR.fetch_add(1, Ordering::Relaxed),
        ));
        let imports_dir = root.join("imports");
        std::fs::create_dir_all(&imports_dir).unwrap();
        for &(file, contents) in modules {
            std::fs::write(imports_dir.join(file), contents).unwrap();
        }
        let manifest = modules
            .iter()
            .map(|(file, _)| format!("[[imports]]\nfile = \"{file}\"\n"))
            .collect::<String>();
        let preview = settings
            .preview_import_toml_in(&manifest, &root)
            .expect("preview imported modules");
        let selected = modules
            .iter()
            .map(|(file, _)| (*file).to_owned())
            .collect::<std::collections::HashSet<_>>();
        let result = settings.apply_import_selection_in(
            &preview,
            &std::collections::HashSet::new(),
            &std::collections::HashSet::new(),
            &selected,
            &root,
        );
        assert!(
            result.skipped_conflicts.is_empty(),
            "{:?}",
            result.skipped_conflicts
        );
        assert_eq!(result.added_modules, modules.len());
        let next = result.next;
        let _ = std::fs::remove_dir_all(&root);
        next
    }

    fn mixed_imported_settings() -> Settings {
        let mut settings = custom_first_settings(UiLocale::EnUs);
        settings.core.enabled = false;
        settings.core.behavior.compact_quick_actions = true;
        settings.core.behavior.menu_scene = MenuScene::Development;
        settings.core.behavior.enable_search = true;
        settings.core.native_rules = vec![arem_core::NativeItemRule {
            id: "local-rename".into(),
            enabled: true,
            verb: Some("open".into()),
            title: None,
            find: Vec::new(),
            parent_path: None,
            condition: MatchCondition::default(),
            operation: arem_core::NativeOperation::Rename {
                new_title: "Opened".into(),
                new_icon: None,
            },
        }];
        let custom_quick = |id: &str, enabled: bool| QuickAction {
            id: id.into(),
            title: format!("{id} title"),
            icon: None,
            enabled,
            condition: MatchCondition::default(),
            target: QuickActionTarget::Custom(ItemAction::CopyText {
                template: "@sel.paths".into(),
            }),
        };
        settings.core.quick_actions = vec![
            QuickAction {
                id: "native-open".into(),
                title: "Open".into(),
                icon: None,
                enabled: true,
                condition: MatchCondition::default(),
                target: QuickActionTarget::NativeVerb("open".into()),
            },
            custom_quick("custom-quick", true),
            custom_quick("custom-quick-disabled", false),
        ];
        settings.appearance.opacity = Some(0.82);
        settings.appearance.item_height = 36.0;
        settings.core.theme.background = "#123456".into();
        settings.core.theme.font_size = 15.0;
        settings
            .subtitles
            .insert("local-first".into(), "Local subtitle".into());
        settings.folders = Arc::new(folders::Index::from([(
            r"C:\Tools".to_owned(),
            vec!["Arem".to_owned()],
        )]));
        attach_imported_modules(
            settings,
            &[
                (
                    "first.toml",
                    r#"
[[items]]
id = "imported-first"
title = "Imported first"
condition = { targets = ["file"] }
action = { type = "copy_text", template = "first" }

[[native_rules]]
id = "imported-native"
title = "Imported native"
operation = { type = "hide" }
"#,
                ),
                (
                    "second.toml",
                    r#"
[[items]]
id = "imported-second"
title = "Imported second"
condition = { targets = ["file"] }
action = { type = "copy_text", template = "second" }
"#,
                ),
            ],
        )
    }

    fn reference_custom_first_menu_settings(settings: &Settings) -> Option<Settings> {
        let expanded = settings.expanded();
        if custom_first_has_reserved_id(&expanded) {
            return None;
        }
        let mut derived = expanded.into_owned();
        derived.core.enabled = true;
        derived
            .core
            .quick_actions
            .retain(|quick| matches!(&quick.target, QuickActionTarget::Custom(_)));
        derived.core.native_rules.clear();
        derived.core.behavior.show_quick_actions = !derived.core.quick_actions.is_empty();
        derived.core.behavior.compact_quick_actions = false;
        derived.core.behavior.show_native_items = false;
        derived.core.behavior.menu_scene = MenuScene::Off;
        derived.core.behavior.enable_search = false;
        let title = match derived.core.behavior.locale {
            UiLocale::ZhCn => "完整菜单",
            UiLocale::EnUs => "Full menu",
        };
        derived.core.items.push(MenuItemRule {
            id: CUSTOM_FIRST_FULL_MENU_ID.into(),
            title: title.into(),
            icon: Some("ellipsis".into()),
            enabled: true,
            kind: RuleKind::Item,
            position: MenuPosition::Bottom,
            condition: MatchCondition::default(),
            action: Some(ItemAction::Builtin {
                command: BuiltinCommand::ReloadConfig,
            }),
            children: Vec::new(),
        });
        Some(derived)
    }

    fn add_folder_rule(settings: &mut Settings) {
        settings.core.items.push(MenuItemRule {
            id: "custom-folder".into(),
            title: "Custom Folder".into(),
            icon: None,
            enabled: true,
            kind: RuleKind::Item,
            position: arem_core::MenuPosition::Middle,
            condition: MatchCondition {
                targets: vec![TargetKind::Directory],
                ..Default::default()
            },
            action: Some(ItemAction::CopyText {
                template: "@sel.paths".into(),
            }),
            children: Vec::new(),
        });
    }

    fn folder_context() -> MenuContext {
        let mut context = MenuContext::sample_folder();
        context.paths = vec![r"C:\Users\Alex\Projects\Arem Studio".into()];
        context.targets = vec![TargetKind::Directory];
        context.virtual_context = None;
        context.window_class = "CabinetWClass".into();
        context
    }

    fn folder_custom_first_settings(locale: UiLocale) -> Settings {
        let mut settings = custom_first_settings(locale);
        settings.core.behavior.custom_first_extensions = vec![":folders".into()];
        add_folder_rule(&mut settings);
        settings
    }

    fn custom_entry(id: &str, enabled: bool) -> ResolvedEntry {
        ResolvedEntry::Action(ResolvedAction {
            id: id.into(),
            title: id.into(),
            icon: None,
            native_icon: None,
            enabled,
            checked: false,
            origin: ResolvedOrigin::Custom {
                rule_id: id.into(),
                action: ItemAction::CopyText {
                    template: "@sel.paths".into(),
                },
            },
            breadcrumb: Vec::new(),
        })
    }

    fn custom_submenu(enabled: bool, children: Vec<ResolvedEntry>) -> ResolvedEntry {
        ResolvedEntry::SubMenu(ResolvedSubMenu {
            deferred_index: None,
            id: "group".into(),
            title: "Group".into(),
            icon: None,
            native_icon: None,
            enabled,
            children,
        })
    }

    fn menu_with(
        quick_actions: Vec<ResolvedQuickAction>,
        entries: Vec<ResolvedEntry>,
    ) -> ResolvedMenu {
        ResolvedMenu {
            quick_actions,
            entries,
            compacted_actions: Vec::new(),
            search_enabled: false,
        }
    }

    #[test]
    fn custom_first_action_scan_keeps_nested_disabled_quick_and_reserved_rules() {
        assert!(!custom_first_has_actions(&menu_with(
            Vec::new(),
            vec![
                ResolvedEntry::Separator,
                custom_entry(CUSTOM_FIRST_FULL_MENU_ID, true),
                custom_entry("disabled", false),
                custom_submenu(false, vec![custom_entry("hidden-child", true)]),
            ],
        )));
        assert!(custom_first_has_actions(&menu_with(
            Vec::new(),
            vec![custom_submenu(
                true,
                vec![ResolvedEntry::Separator, custom_entry("nested", true),],
            )],
        )));
        let quick = |enabled, origin| ResolvedQuickAction {
            id: "quick".into(),
            title: "Quick".into(),
            icon: None,
            enabled,
            origin,
        };
        let custom_origin = || {
            Some(ResolvedOrigin::Custom {
                rule_id: "quick".into(),
                action: ItemAction::CopyText {
                    template: "@sel.paths".into(),
                },
            })
        };
        assert!(!custom_first_has_actions(&menu_with(
            vec![quick(false, custom_origin())],
            Vec::new(),
        )));
        assert!(!custom_first_has_actions(&menu_with(
            vec![quick(
                true,
                Some(ResolvedOrigin::Native {
                    command_id: 1,
                    verb: None,
                }),
            )],
            Vec::new(),
        )));
        assert!(custom_first_has_actions(&menu_with(
            vec![quick(true, custom_origin())],
            Vec::new(),
        )));
    }

    fn inspect_custom_first_menu(locale: UiLocale, full_menu_title: &'static str) {
        let native: NativeFn = Arc::new(move |bridge, context, reply, receiver| {
            let view = bridge.initial_view();
            assert!(view.quick_actions.is_empty());
            assert!(!view.search_enabled);
            assert_eq!(view.actions.len(), 2);
            assert!(
                view.actions
                    .iter()
                    .all(|action| matches!(action.command, MenuCommandRef::Custom { .. }))
            );
            assert!(view.find_by_action_id("custom-txt").is_some());
            assert!(view.find_by_action_id("disabled").is_none());
            assert!(view.find_by_action_id("pdf-only").is_none());
            assert!(
                !view
                    .actions
                    .iter()
                    .any(|action| action.id.starts_with("native"))
            );
            let full = view
                .find_by_action_id(CUSTOM_FIRST_FULL_MENU_ID)
                .expect("full menu entry");
            assert_eq!(full.title, full_menu_title);
            dismiss(bridge, context, reply, receiver)
        });
        let (service, counts) = service(custom_first_settings(locale), native);
        assert!(service.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(counts.preview.load(Ordering::Relaxed), 0);
        assert_eq!(counts.studio.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_menu_only_shows_custom_actions_and_localized_full_menu() {
        inspect_custom_first_menu(UiLocale::EnUs, "Full menu");
        inspect_custom_first_menu(UiLocale::ZhCn, "完整菜单");
    }

    #[test]
    fn custom_first_executes_selected_action_and_full_menu_restores_native_flow() {
        let select_txt: NativeFn = Arc::new(|bridge, _context, _reply, _receiver| {
            let binding = bridge
                .initial_view()
                .find_by_action_id("custom-txt")
                .cloned()
                .expect("custom action");
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Activated(binding),
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let settings = custom_first_settings(UiLocale::EnUs);
        let (service, counts) = service(settings.clone(), select_txt);
        assert!(service.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 1);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(counts.studio.load(Ordering::Relaxed), 0);
        assert_eq!(service.settings().core, settings.core);

        let select_full: NativeFn = Arc::new(|bridge, _context, _reply, _receiver| {
            let binding = bridge
                .initial_view()
                .find_by_action_id(CUSTOM_FIRST_FULL_MENU_ID)
                .cloned()
                .expect("full menu action");
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Activated(binding),
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let (full, full_counts) = self::service(settings, select_full);
        assert!(!full.show_custom_first(&txt_context()));
        assert_eq!(full_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(full_counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(full_counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(full_counts.studio.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_falls_back_when_user_action_uses_reserved_full_menu_id() {
        let native: NativeFn = Arc::new(dismiss);
        let mut direct = custom_first_settings(UiLocale::EnUs);
        let mut reserved = direct.core.items[0].clone();
        reserved.id = CUSTOM_FIRST_FULL_MENU_ID.into();
        reserved.title = "User full menu".into();
        direct.core.items.push(reserved.clone());
        let mut nested = custom_first_settings(UiLocale::EnUs);
        nested.core.items.push(MenuItemRule {
            id: "user-group".into(),
            title: "User group".into(),
            icon: None,
            enabled: true,
            kind: RuleKind::SubMenu,
            position: arem_core::MenuPosition::Middle,
            condition: MatchCondition::default(),
            action: None,
            children: vec![reserved],
        });
        for settings in [direct, nested] {
            let (service, counts) = self::service(settings, Arc::clone(&native));
            assert!(!service.show_custom_first(&txt_context()));
            assert_eq!(counts.native.load(Ordering::Relaxed), 0);
            assert_eq!(counts.custom.load(Ordering::Relaxed), 0);
            assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn custom_first_menu_settings_matches_expanded_reference_with_mixed_imports() {
        let settings = mixed_imported_settings();
        let original = settings.clone();
        let derived = custom_first_menu_settings(&settings).expect("derived settings");
        let expected = reference_custom_first_menu_settings(&settings).expect("reference");
        assert_eq!(derived, expected);
        assert!(Arc::ptr_eq(&derived.folders, &settings.folders));
        assert_eq!(derived.subtitles, settings.subtitles);
        assert_eq!(derived.appearance, settings.appearance);
        assert_eq!(derived.core.theme, settings.core.theme);
        assert!(derived.core.enabled);
        assert!(derived.imports.is_empty());
        assert_eq!(
            derived
                .core
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            [
                "custom-txt",
                "disabled",
                "pdf-only",
                "imported-first",
                "imported-second",
                CUSTOM_FIRST_FULL_MENU_ID,
            ]
        );
        let full = derived.core.items.last().unwrap();
        assert_eq!(full.title, "Full menu");
        assert_eq!(full.position, MenuPosition::Bottom);
        assert_eq!(
            full.action,
            Some(ItemAction::Builtin {
                command: BuiltinCommand::ReloadConfig,
            })
        );
        assert!(derived.core.native_rules.is_empty());
        assert_eq!(
            derived
                .core
                .quick_actions
                .iter()
                .map(|quick| quick.id.as_str())
                .collect::<Vec<_>>(),
            ["custom-quick", "custom-quick-disabled"]
        );
        let behavior = &derived.core.behavior;
        assert!(behavior.show_quick_actions);
        assert!(!behavior.compact_quick_actions);
        assert!(!behavior.show_native_items);
        assert_eq!(behavior.menu_scene, MenuScene::Off);
        assert!(!behavior.enable_search);
        assert_eq!(behavior.locale, UiLocale::EnUs);
        assert_eq!(
            behavior.custom_first_extensions,
            settings.core.behavior.custom_first_extensions
        );
        assert_eq!(settings, original);
    }

    #[test]
    fn custom_first_menu_settings_native_only_module_and_chinese_title_match_reference() {
        let mut settings = custom_first_settings(UiLocale::ZhCn);
        settings.core.quick_actions = vec![QuickAction {
            id: "native-only".into(),
            title: "Native".into(),
            icon: None,
            enabled: true,
            condition: MatchCondition::default(),
            target: QuickActionTarget::NativeVerb("open".into()),
        }];
        settings = attach_imported_modules(
            settings,
            &[(
                "native-only.toml",
                r#"
[[native_rules]]
id = "imported-native-only"
title = "Imported native only"
operation = { type = "hide" }
"#,
            )],
        );
        let derived = custom_first_menu_settings(&settings).expect("derived settings");
        let expected = reference_custom_first_menu_settings(&settings).expect("reference");
        assert_eq!(derived, expected);
        assert!(derived.imports.is_empty());
        assert!(derived.core.quick_actions.is_empty());
        assert!(!derived.core.behavior.show_quick_actions);
        assert!(derived.core.native_rules.is_empty());
        assert_eq!(derived.core.items.len(), settings.core.items.len() + 1);
        assert_eq!(derived.core.items.last().unwrap().title, "完整菜单");
    }

    #[test]
    fn custom_first_imported_action_executes_and_full_menu_falls_back() {
        let mut settings = mixed_imported_settings();
        settings.core.enabled = true;
        // The fixture's 0.82 opacity disallows native_taskbar_eligible.
        settings.appearance.opacity = None;
        let original = settings.clone();
        let execute_imported: NativeFn = Arc::new(|bridge, _context, _reply, _receiver| {
            let view = bridge.initial_view();
            let ids = view
                .actions
                .iter()
                .map(|action| action.id.as_str())
                .collect::<Vec<_>>();
            assert_eq!(ids.iter().filter(|id| **id == "imported-first").count(), 1);
            assert_eq!(ids.iter().filter(|id| **id == "imported-second").count(), 1);
            let second = ids
                .iter()
                .position(|id| *id == "imported-second")
                .expect("imported second item");
            let full = ids
                .iter()
                .position(|id| *id == CUSTOM_FIRST_FULL_MENU_ID)
                .expect("full menu item");
            assert!(second < full);
            let binding = view
                .find_by_action_id("imported-second")
                .cloned()
                .expect("imported action binding");
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Activated(binding),
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let (service, counts) = self::service(settings.clone(), execute_imported);
        assert!(service.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 1);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(service.settings().core, original.core);
        assert_eq!(service.settings().imports, original.imports);

        let select_full: NativeFn = Arc::new(|bridge, _context, _reply, _receiver| {
            let binding = bridge
                .initial_view()
                .find_by_action_id(CUSTOM_FIRST_FULL_MENU_ID)
                .cloned()
                .expect("full menu binding");
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Activated(binding),
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let (full, full_counts) = self::service(settings, select_full);
        assert!(!full.show_custom_first(&txt_context()));
        assert_eq!(full_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(full_counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(full_counts.compat.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_accepts_enabled_custom_quick_action_and_rejects_disabled_one() {
        let custom_quick = |enabled| QuickAction {
            id: "quick-custom".into(),
            title: "Quick Custom".into(),
            icon: None,
            enabled,
            condition: MatchCondition::default(),
            target: QuickActionTarget::Custom(ItemAction::CopyText {
                template: "@sel.paths".into(),
            }),
        };
        let mut with_quick = custom_first_settings(UiLocale::EnUs);
        with_quick.core.items.clear();
        with_quick.core.quick_actions = vec![custom_quick(true)];
        let (service, counts) = self::service(with_quick, Arc::new(dismiss));
        assert!(service.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);

        let mut disabled_quick = custom_first_settings(UiLocale::EnUs);
        disabled_quick.core.items.clear();
        disabled_quick.core.quick_actions = vec![custom_quick(false)];
        let (service, counts) = self::service(disabled_quick, Arc::new(dismiss));
        assert!(!service.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 0);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_requires_eligible_single_file_and_available_actions() {
        let native: NativeFn = Arc::new(dismiss);
        let mut no_extensions = custom_first_settings(UiLocale::EnUs);
        no_extensions.core.behavior.custom_first_extensions.clear();
        let mut no_actions = custom_first_settings(UiLocale::EnUs);
        no_actions.core.items.retain(|item| item.id == "pdf-only");
        let mut disabled_only = custom_first_settings(UiLocale::EnUs);
        for item in &mut disabled_only.core.items {
            item.enabled = false;
        }
        let mut no_action = custom_first_settings(UiLocale::EnUs);
        no_action.core.items = vec![MenuItemRule {
            id: "no-action".into(),
            title: "No action".into(),
            icon: None,
            enabled: true,
            kind: RuleKind::Item,
            position: arem_core::MenuPosition::Middle,
            condition: MatchCondition {
                targets: vec![TargetKind::File],
                ..Default::default()
            },
            action: None,
            children: Vec::new(),
        }];
        let mut wrong_extension = custom_first_settings(UiLocale::EnUs);
        wrong_extension.core.behavior.custom_first_extensions = vec!["pdf".into()];
        let mut disabled = custom_first_settings(UiLocale::EnUs);
        disabled.core.enabled = false;
        let mut excluded = custom_first_settings(UiLocale::EnUs);
        excluded
            .core
            .behavior
            .excluded_processes
            .push("explorer.exe".into());
        let mut native_off = custom_first_settings(UiLocale::EnUs);
        native_off.core.behavior.native_renderer = NativeRendererMode::Off;
        let mut trial = custom_first_settings(UiLocale::EnUs);
        trial.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        let mut native_hidden = custom_first_settings(UiLocale::EnUs);
        native_hidden.core.behavior.show_native_items = false;
        for settings in [
            no_extensions,
            no_actions,
            disabled_only,
            no_action,
            wrong_extension,
            disabled,
            excluded,
            native_off,
            trial,
            native_hidden,
        ] {
            let (service, counts) = self::service(settings, Arc::clone(&native));
            assert!(!service.show_custom_first(&txt_context()));
            assert_eq!(counts.native.load(Ordering::Relaxed), 0);
            assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        }

        let (service, counts) =
            self::service(custom_first_settings(UiLocale::EnUs), Arc::clone(&native));
        let mut folder = txt_context();
        folder.targets = vec![TargetKind::Directory];
        let mut multi = txt_context();
        multi
            .paths
            .push(r"C:\Users\Alex\Projects\Arem Studio\other.txt".into());
        multi.targets.push(TargetKind::Multiple);
        let mut unc = txt_context();
        unc.paths[0] = r"\\server\share\notes.txt".into();
        let mut virtual_ctx = txt_context();
        virtual_ctx.virtual_context = Some(VirtualContext {
            id: VirtualFolder::ThisPc,
            count: 1,
        });
        let mut shift = txt_context();
        shift.shift_down = true;
        let mut ctrl = txt_context();
        ctrl.ctrl_down = true;
        let mut alt = txt_context();
        alt.alt_down = true;
        let mut win = txt_context();
        win.win_down = true;
        for ctx in [folder, multi, unc, virtual_ctx, shift, ctrl, alt, win] {
            assert!(!service.show_custom_first(&ctx));
        }
        assert_eq!(counts.native.load(Ordering::Relaxed), 0);

        let mut loader = |_| vec![];
        assert_eq!(
            service.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        assert!(!service.show_custom_first(&txt_context()));
        let _ = service.handle(IpcRequest::CancelInspector, &mut loader);
        service.shutdown();
        assert!(!service.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 0);
    }

    fn inspect_custom_first_folder_menu(locale: UiLocale, full_menu_title: &'static str) {
        let native: NativeFn = Arc::new(move |bridge, context, reply, receiver| {
            assert_eq!(context.targets, [TargetKind::Directory]);
            let view = bridge.initial_view();
            assert!(view.quick_actions.is_empty());
            assert!(!view.search_enabled);
            assert_eq!(view.actions.len(), 2);
            assert!(
                view.actions
                    .iter()
                    .all(|action| matches!(action.command, MenuCommandRef::Custom { .. }))
            );
            assert!(view.find_by_action_id("custom-folder").is_some());
            assert!(view.find_by_action_id("custom-txt").is_none());
            assert!(view.find_by_action_id("pdf-only").is_none());
            assert!(
                !view
                    .actions
                    .iter()
                    .any(|action| action.id.starts_with("native"))
            );
            let full = view
                .find_by_action_id(CUSTOM_FIRST_FULL_MENU_ID)
                .expect("full menu entry");
            assert_eq!(full.title, full_menu_title);
            dismiss(bridge, context, reply, receiver)
        });
        let (service, counts) = service(folder_custom_first_settings(locale), native);
        assert!(service.show_custom_first(&folder_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(counts.preview.load(Ordering::Relaxed), 0);
        assert_eq!(counts.studio.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_folder_menu_defers_native_commands_and_localizes_full_menu() {
        inspect_custom_first_folder_menu(UiLocale::EnUs, "Full menu");
        inspect_custom_first_folder_menu(UiLocale::ZhCn, "完整菜单");
    }

    #[test]
    fn custom_first_folder_executes_action_and_full_menu_restores_native_flow() {
        let select_folder: NativeFn = Arc::new(|bridge, _context, _reply, _receiver| {
            let binding = bridge
                .initial_view()
                .find_by_action_id("custom-folder")
                .cloned()
                .expect("custom folder action");
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Activated(binding),
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let settings = folder_custom_first_settings(UiLocale::EnUs);
        let (service, counts) = self::service(settings.clone(), select_folder);
        assert!(service.show_custom_first(&folder_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 1);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(service.settings().core, settings.core);

        let select_full: NativeFn = Arc::new(|bridge, _context, _reply, _receiver| {
            let binding = bridge
                .initial_view()
                .find_by_action_id(CUSTOM_FIRST_FULL_MENU_ID)
                .cloned()
                .expect("full menu action");
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Activated(binding),
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let (full, full_counts) = self::service(settings, select_full);
        assert!(!full.show_custom_first(&folder_context()));
        assert_eq!(full_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(full_counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(full_counts.compat.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_folders_never_cross_match_files_or_file_extension_groups() {
        let cfg = folder_custom_first_settings(UiLocale::EnUs);
        let (folders, counts) = self::service(cfg, Arc::new(dismiss));
        assert!(!folders.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 0);
        assert_eq!(counts.custom.load(Ordering::Relaxed), 0);
        assert_eq!(counts.compat.load(Ordering::Relaxed), 0);

        let mut file_extensions = custom_first_settings(UiLocale::EnUs);
        file_extensions.core.behavior.custom_first_extensions =
            vec![".txt".into(), ":archives".into()];
        add_folder_rule(&mut file_extensions);
        let (file_extensions, ext_counts) = self::service(file_extensions, Arc::new(dismiss));
        for path in [r"C:\Projects\notes.txt", r"C:\Projects\bundle.zip"] {
            let mut context = folder_context();
            context.paths = vec![path.into()];
            assert!(!file_extensions.show_custom_first(&context), "{path}");
        }
        assert_eq!(ext_counts.native.load(Ordering::Relaxed), 0);

        let mut upper = folder_custom_first_settings(UiLocale::EnUs);
        upper.core.behavior.custom_first_extensions = vec![" \t:FoLdErS ".into()];
        let (upper, upper_counts) = self::service(upper, Arc::new(dismiss));
        assert!(upper.show_custom_first(&folder_context()));
        assert_eq!(upper_counts.native.load(Ordering::Relaxed), 1);

        let mut no_folder_action = custom_first_settings(UiLocale::EnUs);
        no_folder_action.core.behavior.custom_first_extensions = vec![":folders".into()];
        let (no_folder_action, no_counts) = self::service(no_folder_action, Arc::new(dismiss));
        assert!(!no_folder_action.show_custom_first(&folder_context()));
        assert_eq!(no_counts.native.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_folder_rejects_blank_mixed_multi_modifier_unc_virtual_and_bad_paths() {
        let (service, counts) = self::service(
            folder_custom_first_settings(UiLocale::EnUs),
            Arc::new(dismiss),
        );
        let mut multi_path = folder_context();
        multi_path
            .paths
            .push(r"C:\Users\Alex\Projects\Other".into());
        multi_path.targets.push(TargetKind::Multiple);
        let mut mixed = folder_context();
        mixed.targets = vec![TargetKind::File, TargetKind::Directory];
        let mut file_target = folder_context();
        file_target.targets = vec![TargetKind::File];
        let mut duplicate_targets = folder_context();
        duplicate_targets.targets = vec![TargetKind::Directory, TargetKind::Directory];
        let mut unc = folder_context();
        unc.paths = vec![r"\\server\share\Projects".into()];
        let mut virtual_context = folder_context();
        virtual_context.virtual_context = Some(VirtualContext {
            id: VirtualFolder::ThisPc,
            count: 1,
        });
        let background = MenuContext::sample_background();
        let mut desktop = folder_context();
        desktop.targets = vec![TargetKind::Desktop];
        let mut cases = vec![
            ("multi-path", multi_path),
            ("mixed-targets", mixed),
            ("file-target", file_target),
            ("duplicate-targets", duplicate_targets),
            ("unc", unc),
            ("virtual", virtual_context),
            ("background", background),
            ("desktop", desktop),
        ];
        for (name, path) in [
            ("drive-root", r"C:\"),
            ("relative", r"C:Projects"),
            ("traversal", r"C:\Projects\..\Windows"),
            ("trailing-slash", r"C:\Projects\"),
            ("bad-colon", r"C:\Projects\bad:name"),
            ("shortcut-lnk", r"C:\Projects\folder.lnk"),
            ("shortcut-url", r"C:\Projects\folder.url"),
            ("shortcut-pif", r"C:\Projects\folder.pif"),
        ] {
            let mut context = folder_context();
            context.paths = vec![path.into()];
            cases.push((name, context));
        }
        let mut shift = folder_context();
        shift.shift_down = true;
        cases.push(("shift", shift));
        let mut ctrl = folder_context();
        ctrl.ctrl_down = true;
        cases.push(("ctrl", ctrl));
        let mut alt = folder_context();
        alt.alt_down = true;
        cases.push(("alt", alt));
        let mut win = folder_context();
        win.win_down = true;
        cases.push(("win", win));
        let mut other_process = folder_context();
        other_process.source_process = "notepad.exe".into();
        cases.push(("other-process", other_process));
        for (name, context) in cases {
            assert!(!service.show_custom_first(&context), "{name}");
        }
        assert_eq!(counts.native.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_folder_display_failures_return_false_without_gpui_fallback() {
        let (failed, failed_counts) = self::service(
            folder_custom_first_settings(UiLocale::EnUs),
            Arc::new(native_failure),
        );
        assert!(!failed.show_custom_first(&folder_context()));
        assert_eq!(failed_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(failed_counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(failed_counts.custom.load(Ordering::Relaxed), 0);

        let instant: NativeFn =
            Arc::new(|_, _, _, _| NativeTrialRun::FallbackInstant { reason: "timeout" });
        let (instant, instant_counts) =
            self::service(folder_custom_first_settings(UiLocale::EnUs), instant);
        assert!(!instant.show_custom_first(&folder_context()));
        assert_eq!(instant_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(instant_counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(instant_counts.custom.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn custom_first_folder_preserves_settings_and_inspector_guards() {
        let base = folder_custom_first_settings(UiLocale::EnUs);
        let native: NativeFn = Arc::new(dismiss);
        let mut disabled = base.clone();
        disabled.core.enabled = false;
        let mut excluded_process = base.clone();
        excluded_process
            .core
            .behavior
            .excluded_processes
            .push("explorer.exe".into());
        let mut excluded_window = base.clone();
        excluded_window
            .core
            .behavior
            .excluded_window_classes
            .push("CabinetWClass".into());
        let mut native_off = base.clone();
        native_off.core.behavior.native_renderer = NativeRendererMode::Off;
        let mut trial = base.clone();
        trial.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        let mut native_hidden = base.clone();
        native_hidden.core.behavior.show_native_items = false;
        let mut reserved = base.clone();
        reserved.core.items.push(MenuItemRule {
            id: CUSTOM_FIRST_FULL_MENU_ID.into(),
            title: "Reserved".into(),
            icon: None,
            enabled: true,
            kind: RuleKind::Item,
            position: arem_core::MenuPosition::Bottom,
            condition: MatchCondition::default(),
            action: Some(ItemAction::CopyText {
                template: "@sel.paths".into(),
            }),
            children: Vec::new(),
        });
        for settings in [
            disabled,
            excluded_process,
            excluded_window,
            native_off,
            trial,
            native_hidden,
            reserved,
        ] {
            let (service, counts) = self::service(settings, Arc::clone(&native));
            assert!(!service.show_custom_first(&folder_context()));
            assert_eq!(counts.native.load(Ordering::Relaxed), 0);
            assert_eq!(counts.compat.load(Ordering::Relaxed), 0);
        }

        let (inspected, counts) = self::service(base, Arc::clone(&native));
        let mut loader = |_| vec![];
        assert_eq!(
            inspected.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        assert!(!inspected.show_custom_first(&folder_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 0);
        let _ = inspected.handle(IpcRequest::CancelInspector, &mut loader);
        assert!(inspected.show_custom_first(&folder_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn slow_learning_never_learns_folders_even_with_folders_opt_in() {
        fn folder_slow_context(path: &str) -> MenuContext {
            let mut context = slow_context(path, 500_000);
            context.targets = vec![TargetKind::Directory];
            context
        }
        let mut with_folders = slow_enabled_settings();
        with_folders.core.behavior.custom_first_extensions =
            vec![CUSTOM_FIRST_SLOW_TOKEN.into(), ":folders".into()];
        add_folder_rule(&mut with_folders);
        let (service, counts) = self::service(with_folders, Arc::new(dismiss));
        let _ = open_native(&service, 1401, folder_slow_context(r"C:\Notes\folder.txt"));
        assert!(service.lock().slow_extensions.is_empty());
        assert_eq!(counts.applied.load(Ordering::Relaxed), 0);
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);

        let mut slow_only = slow_enabled_settings();
        add_folder_rule(&mut slow_only);
        let (slow_only, slow_counts) = self::service(slow_only, Arc::new(dismiss));
        let _ = open_native(
            &slow_only,
            1402,
            folder_slow_context(r"C:\Notes\folder.txt"),
        );
        assert!(slow_only.lock().slow_extensions.is_empty());
        assert_eq!(slow_counts.applied.load(Ordering::Relaxed), 0);
        assert!(!slow_only.show_custom_first(&folder_context()));
        assert_eq!(slow_counts.native.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn custom_first_display_failures_return_false_without_gpui_fallback() {
        let (failed, failed_counts) = self::service(
            custom_first_settings(UiLocale::EnUs),
            Arc::new(native_failure),
        );
        assert!(!failed.show_custom_first(&txt_context()));
        assert_eq!(failed_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(failed_counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(failed_counts.custom.load(Ordering::Relaxed), 0);

        let instant: NativeFn =
            Arc::new(|_, _, _, _| NativeTrialRun::FallbackInstant { reason: "timeout" });
        let (instant, instant_counts) =
            self::service(custom_first_settings(UiLocale::EnUs), instant);
        assert!(!instant.show_custom_first(&txt_context()));
        assert_eq!(instant_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(instant_counts.compat.load(Ordering::Relaxed), 0);
        assert_eq!(instant_counts.custom.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn slow_native_menu_learns_only_after_opt_in_and_threshold() {
        let mut plain_settings = custom_first_settings(UiLocale::EnUs);
        plain_settings.core.behavior.custom_first_extensions.clear();
        let (plain, plain_counts) = service(plain_settings, Arc::new(dismiss));
        let _ = open_native(&plain, 801, slow_context(r"C:\Notes\report.log", 500_000));
        assert!(plain.lock().slow_extensions.is_empty());
        assert_eq!(plain_counts.applied.load(Ordering::Relaxed), 0);
        assert!(!plain.show_custom_first(&txt_context()));

        let (slow, counts) = service(slow_enabled_settings(), Arc::new(dismiss));
        let response = open_native(&slow, 802, slow_context(r"C:\Notes\report.TXT", 199_999));
        assert_eq!(response, IpcResponse::Dismissed { request_id: 802 });
        assert!(slow.lock().slow_extensions.is_empty());
        assert_eq!(counts.applied.load(Ordering::Relaxed), 0);

        let response = open_native(&slow, 803, slow_context(r"C:\Notes\report.TXT", 200_000));
        assert_eq!(response, IpcResponse::Dismissed { request_id: 803 });
        assert_eq!(slow.lock().slow_extensions, ["txt"]);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 1);
        {
            let applied = counts
                .applied_settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert_eq!(
                applied[0].0.core.behavior.custom_first_extensions,
                [CUSTOM_FIRST_SLOW_TOKEN, "txt"]
            );
            assert!(applied[0].1);
        }
        assert_eq!(
            slow.settings().core.behavior.custom_first_extensions,
            [CUSTOM_FIRST_SLOW_TOKEN]
        );
        assert!(slow.show_custom_first(&txt_context()));
        assert_eq!(counts.native.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn slow_learning_rejects_ineligible_contexts_and_unsafe_extensions() {
        let base = slow_enabled_settings();
        let file = r"C:\Notes\report.txt";
        let mut modifier = slow_context(file, 500_000);
        modifier.ctrl_down = true;
        let mut other_process = slow_context(file, 500_000);
        other_process.source_process = "notepad.exe".into();
        let mut folder = slow_context(file, 500_000);
        folder.targets = vec![TargetKind::Directory];
        let mut unc = slow_context(r"\\server\share\report.txt", 500_000);
        unc.source_process = "explorer.exe".into();
        let mut virtual_context = slow_context(file, 500_000);
        virtual_context.virtual_context = Some(VirtualContext {
            id: VirtualFolder::ThisPc,
            count: 1,
        });
        let cases = [
            ("modifier", modifier),
            ("process", other_process),
            ("folder", folder),
            ("unc", unc),
            ("virtual", virtual_context),
            ("no-extension", slow_context(r"C:\Notes\README", 500_000)),
            (
                "long",
                slow_context(&format!(r"C:\Notes\file.{}", "x".repeat(17)), 500_000),
            ),
            ("non-ascii", slow_context(r"C:\Notes\file.é", 500_000)),
            ("unsafe", slow_context(r"C:\Notes\file.a?b", 500_000)),
        ];
        for (name, context) in cases {
            let (service, counts) = run_slow_menu(base.clone(), context, false);
            assert!(service.lock().slow_extensions.is_empty(), "{name}");
            assert_eq!(counts.applied.load(Ordering::Relaxed), 0, "{name}");
        }

        let mut excluded_process = base.clone();
        excluded_process
            .core
            .behavior
            .excluded_processes
            .push("explorer.exe".into());
        let mut excluded_window = base.clone();
        excluded_window
            .core
            .behavior
            .excluded_window_classes
            .push("WorkerW".into());
        let mut excluded_context = slow_context(file, 500_000);
        excluded_context.window_class = "WorkerW".into();
        let mut disabled = base.clone();
        disabled.core.enabled = false;
        let mut trial = base.clone();
        trial.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        let mut hidden = base.clone();
        hidden.core.behavior.show_native_items = false;
        for (name, settings, context, armed) in [
            (
                "excluded-process",
                excluded_process,
                slow_context(file, 500_000),
                false,
            ),
            ("excluded-window", excluded_window, excluded_context, false),
            ("disabled", disabled, slow_context(file, 500_000), false),
            ("trial", trial, slow_context(file, 500_000), false),
            ("hidden", hidden, slow_context(file, 500_000), false),
            ("inspector", base, slow_context(file, 500_000), true),
        ] {
            let (service, counts) = run_slow_menu(settings, context, armed);
            assert!(service.lock().slow_extensions.is_empty(), "{name}");
            assert_eq!(counts.applied.load(Ordering::Relaxed), 0, "{name}");
        }
    }

    #[test]
    fn slow_learning_caps_extensions_and_skips_repeat_applies() {
        let (service, counts) = self::service(slow_enabled_settings(), Arc::new(dismiss));
        for index in 0..17 {
            let path = format!(r"C:\Notes\file.e{index}");
            let _ = open_native(&service, 1000 + index, slow_context(&path, 200_000));
        }
        let learned = service.lock().slow_extensions.clone();
        assert_eq!(learned.len(), MAX_SLOW_EXTENSIONS);
        assert!(learned.iter().all(|extension| extension.as_str() != "e16"));
        assert_eq!(counts.applied.load(Ordering::Relaxed), 16);
        assert_eq!(
            counts
                .applied_settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
            16
        );

        let _ = open_native(&service, 1100, slow_context(r"C:\Notes\file.E0", 500_000));
        assert_eq!(service.lock().slow_extensions.len(), MAX_SLOW_EXTENSIONS);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 16);
    }

    #[test]
    fn adapted_extension_rechecks_state_and_clears_on_reload() {
        let loaded = Arc::new(Mutex::new(Ok(slow_enabled_settings())));
        let loader_state = Arc::clone(&loaded);
        let (host, counts) = FakeHost::new(Arc::new(dismiss));
        let service = RuntimeService::with_parts(
            slow_enabled_settings(),
            host,
            Arc::new(move || {
                loader_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            }),
            Arc::new(|_| folders::Index::default()),
        );
        let _ = open_native(
            &service,
            1201,
            slow_context(r"C:\Notes\report.txt", 200_000),
        );
        assert_eq!(service.lock().slow_extensions, ["txt"]);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 1);

        let mut shifted = txt_context();
        shifted.shift_down = true;
        assert!(!service.show_custom_first(&shifted));
        let mut other_process = txt_context();
        other_process.source_process = "notepad.exe".into();
        assert!(!service.show_custom_first(&other_process));
        let mut loader = |_| vec![];
        assert_eq!(
            service.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        assert!(!service.show_custom_first(&txt_context()));
        let _ = service.handle(IpcRequest::CancelInspector, &mut loader);
        assert!(service.show_custom_first(&txt_context()));

        assert!(!service.handle_tray(TrayEvent::ToggleEnabled));
        assert_eq!(counts.applied.load(Ordering::Relaxed), 2);
        assert_eq!(
            counts
                .applied_settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)[1]
                .0
                .core
                .behavior
                .custom_first_extensions,
            [CUSTOM_FIRST_SLOW_TOKEN, "txt"]
        );
        assert!(!service.show_custom_first(&txt_context()));
        assert!(!service.handle_tray(TrayEvent::ToggleEnabled));
        assert_eq!(counts.applied.load(Ordering::Relaxed), 3);
        assert_eq!(
            counts
                .applied_settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)[2]
                .0
                .core
                .behavior
                .custom_first_extensions,
            [CUSTOM_FIRST_SLOW_TOKEN, "txt"]
        );
        assert!(service.show_custom_first(&txt_context()));

        *loaded.lock().unwrap_or_else(PoisonError::into_inner) = Ok(slow_enabled_settings());
        assert_eq!(
            service.reload(),
            IpcResponse::ReloadResult {
                ok: true,
                error: None
            }
        );
        assert!(service.lock().slow_extensions.is_empty());
        assert_eq!(counts.applied.load(Ordering::Relaxed), 4);
        assert_eq!(
            counts
                .applied_settings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)[3]
                .0
                .core
                .behavior
                .custom_first_extensions,
            [CUSTOM_FIRST_SLOW_TOKEN]
        );
        assert!(!service.show_custom_first(&txt_context()));

        let _ = open_native(
            &service,
            1202,
            slow_context(r"C:\Notes\report.txt", 200_000),
        );
        assert_eq!(service.lock().slow_extensions, ["txt"]);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 5);
        *loaded.lock().unwrap_or_else(PoisonError::into_inner) = Err("broken".into());
        assert!(matches!(
            service.reload(),
            IpcResponse::ReloadResult { ok: false, .. }
        ));
        assert_eq!(service.lock().slow_extensions, ["txt"]);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 5);
        assert!(service.show_custom_first(&txt_context()));
    }

    #[test]
    fn concurrent_reload_during_popup_prevents_stale_learning() {
        let service_slot: Arc<Mutex<Option<std::sync::Weak<RuntimeService>>>> =
            Arc::new(Mutex::new(None));
        let reload_slot = Arc::clone(&service_slot);
        let native: NativeFn = Arc::new(move |_, _, _, _| {
            let service = reload_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .and_then(|service| service.upgrade());
            if let Some(service) = service {
                let _ = service.reload();
            }
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Dismissed,
                shown_at: Some(Instant::now()),
                build: None,
            }
        });
        let loaded = Arc::new(Mutex::new(Ok(slow_enabled_settings())));
        let loader_state = Arc::clone(&loaded);
        let (host, counts) = FakeHost::new(native);
        let service = Arc::new(RuntimeService::with_parts(
            slow_enabled_settings(),
            host,
            Arc::new(move || {
                loader_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            }),
            Arc::new(|_| folders::Index::default()),
        ));
        *service_slot.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Arc::downgrade(&service));
        let _ = open_native(
            &service,
            1301,
            slow_context(r"C:\Notes\report.txt", 200_000),
        );
        assert!(service.lock().slow_extensions.is_empty());
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 1);
        assert!(!service.show_custom_first(&txt_context()));
    }

    fn cabinet_probe() -> IpcRequest {
        IpcRequest::Ping {
            popup: Some(PopupProbe {
                window_class: "CabinetWClass".into(),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn ping_negotiates_sanitized_file_policy_only_for_eligible_popups() {
        let mut settings = enabled_settings();
        settings.core.behavior.fast_menu_extensions = vec![
            ".TXT".into(),
            "txt".into(),
            " md ".into(),
            "*.exe".into(),
            "t?t".into(),
            "..rs".into(),
            "tar.gz".into(),
            "a/b".into(),
            "é".into(),
            String::new(),
            ".".into(),
            "x".repeat(17),
            "1234567890123456".into(),
        ];
        settings.core.behavior.light_icon_extensions = vec![
            "PDF".into(),
            ".pdf".into(),
            "jpeg".into(),
            "bad ext".into(),
            "*.png".into(),
        ];
        let expected = PopupFilePolicy {
            fast_menu_extensions: vec!["txt".into(), "md".into(), "1234567890123456".into()],
            light_icon_extensions: vec!["pdf".into(), "jpeg".into()],
        };
        let (service, _) = self::service(settings.clone(), Arc::new(dismiss));
        let mut loader = |_| vec![];
        assert_eq!(
            pong_file_policy(service.handle(cabinet_probe(), &mut loader)),
            Some(expected)
        );
        assert_eq!(
            pong_file_policy(service.handle(IpcRequest::Ping { popup: None }, &mut loader)),
            None
        );

        let mut disabled = settings.clone();
        disabled.core.enabled = false;
        let (disabled_service, _) = self::service(disabled, Arc::new(dismiss));
        assert_eq!(
            pong_file_policy(disabled_service.handle(cabinet_probe(), &mut loader)),
            None
        );

        for mode in [NativeRendererMode::Off, NativeRendererMode::TrialLocalFiles] {
            let mut other = settings.clone();
            other.core.behavior.native_renderer = mode;
            let (other_service, _) = self::service(other, Arc::new(dismiss));
            assert_eq!(
                pong_file_policy(other_service.handle(cabinet_probe(), &mut loader)),
                None,
                "{mode:?}"
            );
        }

        let mut hidden = settings.clone();
        hidden.core.behavior.show_native_items = false;
        let (hidden_service, _) = self::service(hidden, Arc::new(dismiss));
        assert_eq!(
            pong_file_policy(hidden_service.handle(cabinet_probe(), &mut loader)),
            None
        );

        let (inspected, _) = self::service(settings.clone(), Arc::new(dismiss));
        assert_eq!(
            inspected.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        assert_eq!(
            pong_file_policy(inspected.handle(cabinet_probe(), &mut loader)),
            None
        );

        let mut excluded = settings;
        excluded
            .core
            .behavior
            .excluded_window_classes
            .push("WorkerW".into());
        let (excluded_service, _) = self::service(excluded, Arc::new(dismiss));
        let excluded_probe = IpcRequest::Ping {
            popup: Some(PopupProbe {
                window_class: "WorkerW".into(),
                ..Default::default()
            }),
        };
        assert_eq!(
            pong_file_policy(excluded_service.handle(excluded_probe, &mut loader)),
            None
        );
    }

    #[test]
    fn ping_file_policy_is_disabled_by_any_modifier_even_without_a_bypass_key() {
        let mut settings = enabled_settings();
        settings.core.behavior.escape_key = EscapeKey::None;
        settings.core.behavior.fast_menu_extensions = vec!["txt".into()];
        let (service, counts) = self::service(settings, Arc::new(dismiss));
        let mut loader = |_| vec![];
        for (name, probe) in [
            (
                "shift",
                PopupProbe {
                    shift_down: true,
                    ..Default::default()
                },
            ),
            (
                "ctrl",
                PopupProbe {
                    ctrl_down: true,
                    ..Default::default()
                },
            ),
            (
                "alt",
                PopupProbe {
                    alt_down: true,
                    ..Default::default()
                },
            ),
            (
                "win",
                PopupProbe {
                    win_down: true,
                    ..Default::default()
                },
            ),
        ] {
            let request = IpcRequest::Ping {
                popup: Some(PopupProbe {
                    window_class: "CabinetWClass".into(),
                    ..probe
                }),
            };
            assert_eq!(
                pong_file_policy(service.handle(request, &mut loader)),
                None,
                "{name}"
            );
        }
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);
        assert!(pong_file_policy(service.handle(cabinet_probe(), &mut loader)).is_some());
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn ping_file_policy_requires_enabled_custom_items_for_fast_and_limits_lists() {
        let mut no_items = enabled_settings();
        no_items.core.behavior.fast_menu_extensions = vec!["txt".into()];
        no_items.core.behavior.light_icon_extensions = vec!["pdf".into()];
        no_items.core.items.clear();
        let (service, _) = self::service(no_items, Arc::new(dismiss));
        let mut loader = |_| vec![];
        let policy = pong_file_policy(service.handle(cabinet_probe(), &mut loader)).unwrap();
        assert!(policy.fast_menu_extensions.is_empty());
        assert_eq!(policy.light_icon_extensions, ["pdf"]);

        let mut disabled_items = enabled_settings();
        disabled_items.core.behavior.fast_menu_extensions = vec!["txt".into()];
        for item in &mut disabled_items.core.items {
            item.enabled = false;
        }
        let (disabled_service, _) = self::service(disabled_items, Arc::new(dismiss));
        assert_eq!(
            pong_file_policy(disabled_service.handle(cabinet_probe(), &mut loader)),
            None
        );

        let mut many = enabled_settings();
        many.core.behavior.fast_menu_extensions = (0..40).map(|i| format!("F{i}")).collect();
        many.core.behavior.light_icon_extensions = (0..40).map(|i| format!(".L{i}")).collect();
        let (many_service, _) = self::service(many, Arc::new(dismiss));
        let policy = pong_file_policy(many_service.handle(cabinet_probe(), &mut loader)).unwrap();
        assert_eq!(
            policy.fast_menu_extensions,
            (0..32).map(|i| format!("f{i}")).collect::<Vec<_>>()
        );
        assert_eq!(
            policy.light_icon_extensions,
            (0..32).map(|i| format!("l{i}")).collect::<Vec<_>>()
        );

        let mut invalid = enabled_settings();
        invalid.core.behavior.fast_menu_extensions =
            vec!["*.txt".into(), "a/b".into(), "x".repeat(17)];
        invalid.core.behavior.light_icon_extensions = vec![String::new(), "?".into()];
        let (invalid_service, _) = self::service(invalid, Arc::new(dismiss));
        assert_eq!(
            pong_file_policy(invalid_service.handle(cabinet_probe(), &mut loader)),
            None
        );
    }

    #[test]
    fn popup_ping_prewarms_the_native_host_once() {
        let (service, counts) = service(enabled_settings(), Arc::new(dismiss));
        let mut loader = |_| vec![];
        for _ in 0..2 {
            assert!(matches!(
                service.handle(IpcRequest::Ping { popup: None }, &mut loader),
                IpcResponse::Pong { enabled: true, .. }
            ));
        }
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);

        for _ in 0..3 {
            assert!(matches!(
                service.handle(
                    IpcRequest::Ping {
                        popup: Some(Default::default()),
                    },
                    &mut loader,
                ),
                IpcResponse::Pong { enabled: true, .. }
            ));
        }
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn early_prewarm_is_one_shot_and_races_ping_only_once() {
        let mut configured = enabled_settings();
        configured.core.behavior.light_icon_extensions = vec!["txt".into()];
        let (service, counts) = self::service(configured, Arc::new(dismiss));
        service.try_early_prewarm();
        service.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);
        let mut loader = |_| vec![];
        assert!(matches!(
            service.handle(cabinet_probe(), &mut loader),
            IpcResponse::Pong {
                file_policy: Some(_),
                ..
            }
        ));
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);

        let (ping_first, counts) = self::service(enabled_settings(), Arc::new(dismiss));
        let _ = ping_first.handle(cabinet_probe(), &mut loader);
        ping_first.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);

        let (racing, counts) = self::service(enabled_settings(), Arc::new(dismiss));
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                racing.try_early_prewarm();
            });
            scope.spawn(|| {
                barrier.wait();
                let mut loader = |_| vec![];
                let _ = racing.handle(cabinet_probe(), &mut loader);
            });
        });
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn early_prewarm_skips_disabled_excluded_inspected_and_unsupported() {
        let mut disabled = enabled_settings();
        disabled.core.enabled = false;
        let (service, counts) = self::service(disabled, Arc::new(dismiss));
        service.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
        service.toggle_enabled();
        service.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);

        let mut excluded_class = enabled_settings();
        excluded_class
            .core
            .behavior
            .excluded_window_classes
            .push("WorkerW".into());
        let mut excluded_process = enabled_settings();
        excluded_process
            .core
            .behavior
            .excluded_processes
            .push("EXPLORER.EXE".into());
        for settings in [excluded_class, excluded_process, trial_settings()] {
            let (service, counts) = self::service(settings, Arc::new(dismiss));
            service.try_early_prewarm();
            assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
        }

        let (inspected, counts) = self::service(enabled_settings(), Arc::new(dismiss));
        let mut loader = |_| vec![];
        let _ = inspected.handle(IpcRequest::ArmInspector, &mut loader);
        inspected.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
        let _ = inspected.handle(IpcRequest::CancelInspector, &mut loader);
        inspected.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);

        let (stopped, counts) = self::service(enabled_settings(), Arc::new(dismiss));
        stopped.shutdown();
        stopped.try_early_prewarm();
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn popup_ping_does_not_prewarm_when_unavailable() {
        let mut off = enabled_settings();
        off.core.behavior.native_renderer = NativeRendererMode::Off;
        let mut trial = enabled_settings();
        trial.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        let mut disabled = enabled_settings();
        disabled.core.enabled = false;
        let mut unsupported = enabled_settings();
        unsupported.appearance.icon_pack = "Ocean".into();
        for settings in [off, trial, disabled, unsupported] {
            let (service, counts) = service(settings, Arc::new(dismiss));
            let mut loader = |_| vec![];
            let _ = service.handle(
                IpcRequest::Ping {
                    popup: Some(Default::default()),
                },
                &mut loader,
            );
            assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
        }

        let (armed, counts) = service(enabled_settings(), Arc::new(dismiss));
        let mut loader = |_| vec![];
        assert_eq!(
            armed.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        let _ = armed.handle(
            IpcRequest::Ping {
                popup: Some(Default::default()),
            },
            &mut loader,
        );
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);

        let (stopped, counts) = service(enabled_settings(), Arc::new(dismiss));
        stopped.shutdown();
        let _ = stopped.handle(
            IpcRequest::Ping {
                popup: Some(Default::default()),
            },
            &mut loader,
        );
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn bypass_or_excluded_popup_does_not_consume_prewarm() {
        let mut settings = enabled_settings();
        settings.core.behavior.escape_key = EscapeKey::Win;
        settings.core.behavior.fast_menu_extensions = vec!["txt".into()];
        settings
            .core
            .behavior
            .excluded_window_classes
            .push("WorkerW".into());
        let (service, counts) = service(settings, Arc::new(dismiss));
        let mut loader = |_| vec![];
        let excluded = IpcRequest::Ping {
            popup: Some(arem_core::ipc::PopupProbe {
                window_class: "WorkerW".into(),
                ..Default::default()
            }),
        };
        let bypass = IpcRequest::Ping {
            popup: Some(arem_core::ipc::PopupProbe {
                win_down: true,
                ..Default::default()
            }),
        };
        for request in [excluded, bypass] {
            assert!(matches!(
                service.handle(request, &mut loader),
                IpcResponse::Pong {
                    enabled: true,
                    file_policy: None,
                    ..
                }
            ));
            assert_eq!(counts.prewarm.load(Ordering::Relaxed), 0);
        }
        assert!(matches!(
            service.handle(
                IpcRequest::Ping {
                    popup: Some(Default::default()),
                },
                &mut loader,
            ),
            IpcResponse::Pong {
                enabled: true,
                file_policy: Some(_),
                ..
            }
        ));
        assert_eq!(counts.prewarm.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn folder_refresh_keeps_pause_and_existing_menu_snapshot() {
        let (service, _) = service(trial_settings(), Arc::new(dismiss));
        let before = Arc::clone(&service.lock().policy.settings);
        service.toggle_enabled();
        service.start();

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let state = service.lock();
            if !Arc::ptr_eq(&before.folders, &state.policy.settings.folders) {
                assert!(!state.enabled);
                assert!(!state.policy.enabled);
                assert_eq!(before.core, state.policy.settings.core);
                break;
            }
            drop(state);
            assert!(Instant::now() < deadline, "folder index was not published");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn reload_switches_atomically_and_a_broken_file_keeps_the_last_valid_settings() {
        let native: NativeFn = Arc::new(dismiss);
        let (host, counts) = FakeHost::new(native);
        let mut replacement = trial_settings();
        replacement.core.items[0].title = "Reloaded title".into();
        replacement.core.behavior.locale = UiLocale::EnUs;
        let loaded = Arc::new(Mutex::new(Ok(replacement)));
        let loader_state = Arc::clone(&loaded);
        let service = RuntimeService::with_parts(
            trial_settings(),
            host,
            Arc::new(move || {
                loader_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            }),
            Arc::new(|_| folders::Index::default()),
        );
        service.start();
        assert_eq!(counts.applied.load(Ordering::Relaxed), 1);
        let response = service.reload();
        assert_eq!(
            response,
            IpcResponse::ReloadResult {
                ok: true,
                error: None
            }
        );
        assert_eq!(service.settings().core.items[0].title, "Reloaded title");
        assert_eq!(service.settings().core.behavior.locale, UiLocale::EnUs);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 2);
        assert_eq!(counts.compat_reloads.load(Ordering::Relaxed), 1);

        let before = service.settings();
        *loaded.lock().unwrap_or_else(PoisonError::into_inner) = Err("line 4: unknown key".into());
        let response = service.reload();
        let IpcResponse::ReloadResult {
            ok: false,
            error: Some(error),
        } = response
        else {
            panic!("expected a failed ReloadResult");
        };
        assert!(error.contains("line 4"));
        assert_eq!(service.settings(), before);
        assert_eq!(counts.applied.load(Ordering::Relaxed), 2);
        assert_eq!(counts.compat_reloads.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn inspector_captures_lazy_branches_once_and_cancel_discards_the_runtime_copy() {
        let native: NativeFn = Arc::new(lazy_capture);
        let (service, _counts) = service(trial_settings(), native);
        let mut loader = |_| vec![];
        assert_eq!(
            service.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        // Re-arming must not let the previous guard disarm the new capture.
        assert_eq!(
            service.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        let response = service.handle(
            IpcRequest::ShowContextMenu {
                request_id: 501,
                context: deferred_txt_context(),
            },
            &mut loader,
        );
        assert_eq!(response, IpcResponse::Dismissed { request_id: 501 });
        let IpcResponse::InspectorSnapshot {
            context: Some(snapshot),
        } = service.handle(IpcRequest::TakeInspectorSnapshot, &mut loader)
        else {
            panic!("expected a captured snapshot");
        };
        assert_eq!(snapshot.native_items[0].children[0].title, "Lazy Child");
        assert_eq!(
            service.handle(IpcRequest::TakeInspectorSnapshot, &mut loader),
            IpcResponse::InspectorSnapshot { context: None }
        );

        assert_eq!(
            service.handle(IpcRequest::ArmInspector, &mut loader),
            IpcResponse::Ack
        );
        let _ = service.handle(
            IpcRequest::ShowContextMenu {
                request_id: 502,
                context: txt_context(),
            },
            &mut loader,
        );
        assert_eq!(
            service.handle(IpcRequest::CancelInspector, &mut loader),
            IpcResponse::Ack
        );
        assert_eq!(
            service.handle(IpcRequest::TakeInspectorSnapshot, &mut loader),
            IpcResponse::InspectorSnapshot { context: None }
        );
    }

    #[test]
    fn eligible_txt_stays_native_and_ineligible_scenes_or_init_failures_delegate() {
        let native_fn: NativeFn = Arc::new(dismiss);
        let (native, native_counts) = service(trial_settings(), native_fn);
        let mut loader = |_| vec![];
        assert_eq!(
            native.handle(
                IpcRequest::ShowContextMenu {
                    request_id: 601,
                    context: txt_context(),
                },
                &mut loader,
            ),
            IpcResponse::Dismissed { request_id: 601 }
        );
        let mut folder = MenuContext::sample_folder();
        folder.paths = vec![r"D:\Work\Arem".into()];
        folder.targets = vec![TargetKind::Directory];
        folder.virtual_context = None;
        assert_eq!(
            native.handle(
                IpcRequest::ShowContextMenu {
                    request_id: 604,
                    context: folder,
                },
                &mut loader,
            ),
            IpcResponse::Dismissed { request_id: 604 }
        );
        assert_eq!(native_counts.native.load(Ordering::Relaxed), 2);
        assert_eq!(native_counts.compat.load(Ordering::Relaxed), 0);

        let compat_fn: NativeFn = Arc::new(dismiss);
        let (compat, compat_counts) = service(trial_settings(), compat_fn);
        let mut context = deferred_txt_context();
        context.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\notes.md".into();
        let response = compat.handle(
            IpcRequest::ShowContextMenu {
                request_id: 602,
                context,
            },
            &mut |_| {
                vec![NativeMenuItem {
                    command_id: 8123,
                    ..Default::default()
                }]
            },
        );
        assert_eq!(
            response,
            IpcResponse::InvokeNative {
                request_id: 602,
                command_id: 8123
            }
        );
        assert_eq!(compat_counts.native.load(Ordering::Relaxed), 0);
        assert_eq!(compat_counts.compat.load(Ordering::Relaxed), 1);

        let failed_fn: NativeFn = Arc::new(native_failure);
        let (failed, failed_counts) = service(trial_settings(), failed_fn);
        let response = failed.handle(
            IpcRequest::ShowContextMenu {
                request_id: 603,
                context: txt_context(),
            },
            &mut |_| vec![],
        );
        assert_eq!(
            response,
            IpcResponse::InvokeNative {
                request_id: 603,
                command_id: 77
            }
        );
        assert_eq!(failed_counts.native.load(Ordering::Relaxed), 1);
        assert_eq!(failed_counts.compat.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn stop_resident_acknowledges_and_requests_a_graceful_exit() {
        let native: NativeFn = Arc::new(dismiss);
        let (service, counts) = service(trial_settings(), native);
        let mut loader = |_| vec![];
        assert!(!service.exit_requested());
        assert_eq!(counts.exit_requests.load(Ordering::Relaxed), 0);
        assert_eq!(
            service.handle(IpcRequest::StopResident, &mut loader),
            IpcResponse::Ack
        );
        assert!(service.exit_requested());
        assert_eq!(
            counts.exit_requests.load(Ordering::Relaxed),
            1,
            "StopResident must wake the host immediately through request_exit"
        );
        // The acknowledgement was already produced; the host still answers
        // control traffic once more before tearing down.
        assert!(matches!(
            service.handle(IpcRequest::Ping { popup: None }, &mut loader),
            IpcResponse::Pong { .. }
        ));
        assert!(service.exit_requested());
    }

    #[test]
    fn launcher_requests_and_tray_events_do_not_create_a_second_runtime() {
        let native: NativeFn = Arc::new(dismiss);
        let (service, counts) = service(trial_settings(), native);
        let mut loader = |_| vec![];
        assert_eq!(
            service.handle(IpcRequest::OpenStudio, &mut loader),
            IpcResponse::Ack
        );
        assert_eq!(
            service.handle(IpcRequest::PreviewPopup, &mut loader),
            IpcResponse::Ack
        );
        assert_eq!(counts.studio.load(Ordering::Relaxed), 1);
        assert_eq!(counts.preview.load(Ordering::Relaxed), 1);
        assert!(!service.handle_tray(TrayEvent::ToggleEnabled));
        assert_eq!(counts.applied.load(Ordering::Relaxed), 1);
        assert!(service.handle_tray(TrayEvent::Exit));
        assert_eq!(counts.shutdown.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn named_pipe_round_trip_arm_show_take_and_ping() {
        let native: NativeFn = Arc::new(dismiss);
        let (service, counts) = service(trial_settings(), native);
        let service = Arc::new(service);
        let name = format!(
            r"\\.\pipe\arem-service-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let server = PipeServer::try_bind(&name)
            .unwrap()
            .unwrap()
            .serve_with_submenus({
                let service = Arc::clone(&service);
                move |request, load| service.handle(request, load)
            })
            .unwrap();
        assert!(matches!(
            arem_win::PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 1_000).unwrap(),
            IpcResponse::Pong { enabled: true, .. }
        ));
        assert_eq!(
            arem_win::PipeClient::request(&name, &IpcRequest::ArmInspector, 1_000).unwrap(),
            IpcResponse::Ack
        );
        assert_eq!(
            arem_win::PipeClient::request(
                &name,
                &IpcRequest::ShowContextMenu {
                    request_id: 701,
                    context: txt_context(),
                },
                2_000,
            )
            .unwrap(),
            IpcResponse::Dismissed { request_id: 701 }
        );
        let IpcResponse::InspectorSnapshot {
            context: Some(snapshot),
        } = arem_win::PipeClient::request(&name, &IpcRequest::TakeInspectorSnapshot, 1_000)
            .unwrap()
        else {
            panic!("expected the one-shot snapshot over the pipe");
        };
        assert_eq!(snapshot.paths, txt_context().paths);
        assert!(matches!(
            arem_win::PipeClient::request(&name, &IpcRequest::TakeInspectorSnapshot, 1_000)
                .unwrap(),
            IpcResponse::InspectorSnapshot { context: None }
        ));
        assert_eq!(counts.native.load(Ordering::Relaxed), 1);

        // The additive graceful-exit request is answered over the same pipe.
        assert!(!service.exit_requested());
        assert_eq!(
            arem_win::PipeClient::request(&name, &IpcRequest::StopResident, 1_000).unwrap(),
            IpcResponse::Ack
        );
        assert!(service.exit_requested());
        drop(server);
    }
}
