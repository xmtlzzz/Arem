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
    fn prewarm_native_popup(&self, theme: &arem_core::ThemeConfig);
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
            self.host.prewarm_native_popup(&settings.core.theme);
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
            self.host.prewarm_native_popup(&settings.core.theme);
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

    /// Shows a custom-first menu for a single local file, a single regular
    /// local folder when `:folders` is explicitly configured, or a verified
    /// local multi-selection when `:multi` is explicitly configured. Returns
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
                CustomFirstTarget::Multi => behavior.custom_first_multi_enabled(),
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
    Multi,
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
    if context.paths.is_empty()
        || context.virtual_context.is_some()
        || context.shift_down
        || context.ctrl_down
        || context.alt_down
        || context.win_down
    {
        return None;
    }
    let target = match context.targets.as_slice() {
        [TargetKind::File] => CustomFirstTarget::File,
        [TargetKind::Directory] => CustomFirstTarget::Folder,
        targets if multi_first_targets_valid(targets) => CustomFirstTarget::Multi,
        _ => return None,
    };
    match target {
        CustomFirstTarget::File | CustomFirstTarget::Folder => {
            if context.paths.len() != 1
                || (target == CustomFirstTarget::Folder
                    && !is_explorer_process(&context.source_process))
            {
                return None;
            }
            let local = match target {
                CustomFirstTarget::File => native_bridge::is_local_drive_path(&context.paths[0]),
                CustomFirstTarget::Folder => is_local_folder_path(&context.paths[0]),
                CustomFirstTarget::Multi => unreachable!(),
            };
            local.then_some(target)
        }
        CustomFirstTarget::Multi => {
            if !(2..=64).contains(&context.paths.len())
                || !is_explorer_process(&context.source_process)
                || context.paths.iter().any(|path| !is_local_folder_path(path))
                || context.paths.iter().enumerate().any(|(index, path)| {
                    context.paths[..index]
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(path))
                })
                || arem_core::eval::common_directory(&context.paths).is_none()
            {
                return None;
            }
            Some(CustomFirstTarget::Multi)
        }
    }
}

fn multi_first_targets_valid(targets: &[TargetKind]) -> bool {
    targets.contains(&TargetKind::Multiple)
        && targets
            .iter()
            .any(|target| matches!(target, TargetKind::File | TargetKind::Directory))
        && targets.iter().all(|target| {
            matches!(
                target,
                TargetKind::File | TargetKind::Directory | TargetKind::Multiple
            )
        })
        && targets
            .iter()
            .enumerate()
            .all(|(index, target)| !targets[..index].contains(target))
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
#[path = "service_tests.rs"]
mod tests;
