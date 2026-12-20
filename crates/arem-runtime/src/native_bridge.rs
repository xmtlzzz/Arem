//! Bridge between `arem_win::native_menu` and `arem-app`'s rule resolution, IPC responses,
//! inspection recording, and custom action execution (B-03/B-04 live opt-in wiring).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use arem_core::eval::Evaluation;
use arem_core::{
    ExecutionOutcome, IpcResponse, ItemAction, MenuActionBinding, MenuCommandRef, MenuContext,
    MenuEngine, MenuItemRule, MenuView, NativeItemRule, NativeOperation, NativeRendererMode,
    ResolvedAction, ResolvedEntry, ResolvedMenu, ResolvedOrigin, ResolvedSubMenu, RuleKind,
    TargetKind, ThemeConfig,
};
use arem_win::WinError;
use arem_win::native_menu::{
    NativeBranchSession, NativeDispatchGuard, NativePaletteOverrides, NativePopupCancelHandle,
    NativePopupOptions, NativePopupOutcome, NativePopupWindow, NativeRendererFallbackReason,
    NativeRendererSupport, Win32FocusRestorer, native_renderer_support,
    native_renderer_support_with,
};
use arem_win::pipe::BranchLoader;

use crate::diagnostics::BuildTime;
use crate::settings::Settings;
use crate::ticket::{MenuActivation, PopupReply, PopupTicket};

/// Thread-safe receiver for one-shot inspection snapshots.
///
/// Studio's local recorder and the runtime's [`crate::inspector::RuntimeInspectorSlot`]
/// are both adapted through this hook, so the bridge never owns `Rc` or
/// `RefCell` state and can run on the Win32 pipe thread.
pub type InspectorHook = Arc<dyn Fn(&MenuContext) + Send + Sync>;

impl crate::inspector::RuntimeInspectorSlot {
    /// Adapts the slot to the bridge hook. Recording the first menu clears the
    /// public arm flag; later refreshes only merge deferred branches.
    pub fn hook(&self) -> InspectorHook {
        let slot = self.clone();
        Arc::new(move |context: &MenuContext| {
            slot.record_if_armed(context);
            slot.refresh_if_active(context);
        })
    }
}

struct BridgeState {
    context: Arc<MenuContext>,
    resolved: ResolvedMenu,
    inspection_dirty: bool,
}

/// Custom action ready to execute via `arem_win::execute_action_windows` or `dispatch_action`.
#[derive(Clone, Debug)]
pub struct PendingCustomAction {
    pub rule_id: String,
    pub action: ItemAction,
    pub context: MenuContext,
}

/// Single-shot completion result produced by [`NativeMenuBridge::finish_to_ipc`].
pub struct NativeBridgeResult {
    pub response: IpcResponse,
    pub activation: MenuActivation,
    pub custom_execution: Option<PendingCustomAction>,
}

/// Stable, path-free reason codes for leaving the Win32 trial before display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeTrialFallbackReason {
    InspectorArmed,
    ScreenReader,
    IconPack,
    UnsupportedTheme,
    UnsupportedScene,
    EmptyMenu,
    WindowInitFailed,
}

impl NativeTrialFallbackReason {
    pub const fn code(self) -> &'static str {
        match self {
            Self::InspectorArmed => "inspector_armed",
            Self::ScreenReader => "screen_reader",
            Self::IconPack => "icon_pack",
            Self::UnsupportedTheme => "unsupported_theme",
            Self::UnsupportedScene => "unsupported_scene",
            Self::EmptyMenu => "empty_menu",
            Self::WindowInitFailed => "window_init_failed",
        }
    }
}

/// Win32 popup runner, injectable so integration tests never create a real
/// interactive window.
#[allow(clippy::type_complexity)]
pub type NativePopupExecutor = Box<
    dyn FnOnce(
            MenuView,
            ThemeConfig,
            (i32, i32),
            NativePopupOptions,
        ) -> Result<NativePopupOutcome, WinError>
        + Send,
>;

pub fn default_native_popup_executor() -> NativePopupExecutor {
    Box::new(|view, theme, cursor, options| {
        NativePopupWindow::show_with_options(view, &theme, cursor, options)
    })
}

/// Result of one native trial attempt. A displayed menu can never become a GPUI
/// fallback, even when the window later reports an error on shutdown.
pub enum NativeTrialRun {
    Completed {
        outcome: NativePopupOutcome,
        shown_at: Option<Instant>,
        build: Option<BuildTime>,
    },
    TryGpuiFallback {
        reason: NativeTrialFallbackReason,
        context: MenuContext,
        reply: PopupReply,
        receiver: mpsc::Receiver<IpcResponse>,
    },
    FallbackInstant {
        reason: &'static str,
    },
}

static NATIVE_TRIAL_DISPLAYED: AtomicBool = AtomicBool::new(false);

/// Deterministic eligibility gate for unit tests.
pub fn evaluate_native_trial_eligibility(
    settings: &Settings,
    context: &MenuContext,
    inspector_armed: bool,
    screen_reader_active: bool,
    high_contrast_active: bool,
) -> Result<(), NativeTrialFallbackReason> {
    if inspector_armed {
        return Err(NativeTrialFallbackReason::InspectorArmed);
    }
    match native_renderer_support_with(
        &settings.core.theme,
        screen_reader_active,
        high_contrast_active,
    ) {
        NativeRendererSupport::Supported { .. } => {}
        NativeRendererSupport::FallbackToGpui(NativeRendererFallbackReason::ScreenReaderActive) => {
            return Err(NativeTrialFallbackReason::ScreenReader);
        }
        NativeRendererSupport::FallbackToGpui(NativeRendererFallbackReason::UnsupportedTheme) => {
            return Err(NativeTrialFallbackReason::UnsupportedTheme);
        }
    }
    if !settings.appearance.icon_pack.trim().is_empty() {
        return Err(NativeTrialFallbackReason::IconPack);
    }
    if settings
        .appearance
        .opacity
        .is_some_and(|opacity| opacity < 0.999)
    {
        return Err(NativeTrialFallbackReason::UnsupportedTheme);
    }

    if context.virtual_context.is_some() {
        return Err(NativeTrialFallbackReason::UnsupportedScene);
    }
    let scene = match settings.core.behavior.native_renderer {
        NativeRendererMode::Off => false,
        NativeRendererMode::TrialLocalFiles => trial_scene_eligible(context),
        NativeRendererMode::Enabled => enabled_scene_eligible(context),
    };
    if scene {
        Ok(())
    } else {
        Err(NativeTrialFallbackReason::UnsupportedScene)
    }
}

/// The original, deliberately narrow trial: one local `.txt` file or one local
/// folder. Kept byte-for-byte compatible with D-01/D-02 acceptance.
fn trial_scene_eligible(context: &MenuContext) -> bool {
    if context.paths.len() != 1
        || context.targets.iter().any(|target| {
            matches!(
                target,
                TargetKind::Taskbar
                    | TargetKind::Multiple
                    | TargetKind::Background
                    | TargetKind::Desktop
                    | TargetKind::Drive
            )
        })
    {
        return false;
    }
    let path = &context.paths[0];
    if !is_local_drive_path(path) {
        return false;
    }
    let file = context.targets.contains(&TargetKind::File);
    let directory = context.targets.contains(&TargetKind::Directory);
    (file && !directory && has_txt_extension(path)) || (directory && !file)
}

/// `Enabled` covers every local filesystem scene: any single file extension,
/// single folder, local drive, blank folder/desktop space, and local
/// multi-selection. Blank folder and desktop captures carry no selected path,
/// so locality is proven by the owning folder instead.
fn enabled_scene_eligible(context: &MenuContext) -> bool {
    if context.virtual_context.is_some()
        || context.targets.is_empty()
        || context.targets.iter().any(|target| {
            !matches!(
                target,
                TargetKind::File
                    | TargetKind::Directory
                    | TargetKind::Multiple
                    | TargetKind::Drive
                    | TargetKind::Background
                    | TargetKind::Desktop
            )
        })
    {
        return false;
    }
    let blank = context
        .targets
        .iter()
        .any(|target| matches!(target, TargetKind::Background | TargetKind::Desktop));
    if context.paths.is_empty() {
        return blank
            && context
                .directory
                .as_deref()
                .is_some_and(is_local_drive_path);
    }
    // Every selected path must be on a local drive. UNC shares, device
    // namespaces and relative paths keep the GPUI renderer.
    context.paths.iter().all(|path| is_local_drive_path(path))
}

/// Live wrapper querying screen-reader and high-contrast system settings.
pub fn check_native_trial_eligibility(
    settings: &Settings,
    context: &MenuContext,
    inspector_armed: bool,
) -> Result<(), NativeTrialFallbackReason> {
    evaluate_native_trial_eligibility(
        settings,
        context,
        inspector_armed,
        arem_win::native_menu::is_screen_reader_active(),
        arem_win::native_menu::is_system_high_contrast(),
    )
}

/// Eligibility for the standalone Win32 runtime.
///
/// Unlike the in-process GPUI trial, an armed inspector must not force a GPUI
/// fallback: the runtime captures the menu it shows natively, including lazy
/// branches, and publishes the one-shot snapshot over IPC. Theme, scene,
/// accessibility and icon-pack gates still apply, and a rejection is forwarded
/// to the compatibility renderer after the root context has been recorded.
pub fn check_runtime_native_trial_eligibility(
    settings: &Settings,
    context: &MenuContext,
    _inspector_armed: bool,
) -> Result<(), NativeTrialFallbackReason> {
    check_native_trial_eligibility(settings, context, false)
}

/// Taskbar menus have no selection and no Explorer lazy branches, so the
/// local-file scene gate does not apply. Theme, accessibility and icon-pack
/// gates still decide whether Win32 can render the menu.
pub fn native_taskbar_eligible(settings: &Settings) -> bool {
    settings.core.behavior.native_renderer != NativeRendererMode::Off
        && matches!(
            native_renderer_support(&settings.core.theme),
            NativeRendererSupport::Supported { .. }
        )
        && settings.appearance.icon_pack.trim().is_empty()
        && !settings
            .appearance
            .opacity
            .is_some_and(|opacity| opacity < 0.999)
}

/// Configuration-only gate used by `Ping` to avoid prestarting GPUI at all.
pub fn native_trial_config_eligible(settings: &Settings, inspector_armed: bool) -> bool {
    native_trial_config_eligible_with(
        settings,
        inspector_armed,
        arem_win::native_menu::is_screen_reader_active(),
        arem_win::native_menu::is_system_high_contrast(),
    )
}

/// Deterministic variant of [`native_trial_config_eligible`] for unit tests.
pub fn native_trial_config_eligible_with(
    settings: &Settings,
    inspector_armed: bool,
    screen_reader_active: bool,
    high_contrast_active: bool,
) -> bool {
    !settings.core.behavior.native_renderer.is_off()
        && !inspector_armed
        && matches!(
            native_renderer_support_with(
                &settings.core.theme,
                screen_reader_active,
                high_contrast_active
            ),
            NativeRendererSupport::Supported { .. }
        )
        && settings.appearance.icon_pack.trim().is_empty()
        && !settings
            .appearance
            .opacity
            .is_some_and(|opacity| opacity < 0.999)
}

pub(crate) fn is_local_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn has_txt_extension(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
}

/// Coordinates a Win32 native menu popup with `arem-app`'s `Settings`, `MenuEngine`,
/// `NativeBranchSession`, a one-shot `InspectorHook`, and single-shot command dispatch.
pub struct NativeMenuBridge {
    request_id: u64,
    state: Arc<Mutex<BridgeState>>,
    session: NativeBranchSession,
    dispatch_guard: NativeDispatchGuard,
    inspector: Option<InspectorHook>,
    initial_view: MenuView,
    build_start: Instant,
    build_end: Instant,
}

impl NativeMenuBridge {
    /// Builds a bridge from a live Explorer `MenuContext` and current `Settings` using the exact
    /// same shell resolution pipeline as GPUI's `MenuModel::from_shell`.
    pub fn new(
        request_id: u64,
        settings: impl Into<Arc<Settings>>,
        context: impl Into<Arc<MenuContext>>,
        inspector: Option<InspectorHook>,
    ) -> Self {
        let build_start = Instant::now();
        let settings = settings.into();
        let context = context.into();
        let initial_resolved = resolve_shell_menu(&settings, &context);
        let initial_view = MenuView::from_resolved(&initial_resolved);
        let state = Arc::new(Mutex::new(BridgeState {
            context,
            resolved: initial_resolved,
            inspection_dirty: false,
        }));

        let resolver_state = Arc::clone(&state);
        let resolver_settings = settings;
        let resolver_inspector = inspector.clone();
        let session = NativeBranchSession::new(move |deferred_index, raw_items| {
            let mut guard = resolver_state.lock().unwrap_or_else(|err| err.into_inner());
            if !guard
                .context
                .native_items
                .get(deferred_index)
                .is_some_and(|slot| slot.deferred && slot.enabled)
            {
                return Vec::new();
            }
            // The original request remains available for GPUI fallback. Copy
            // the tree only if a deferred branch actually changes it.
            let slot = &mut Arc::make_mut(&mut guard.context).native_items[deferred_index];
            // Keep `slot.deferred = true` and root placement untouched so `MenuEngine::resolve`
            // preserves original `parent_path` and `NativeItemRule` (`Rename`/`MoveToSubmenu`)
            // semantics identically to GPUI's `Branches::merge`.
            slot.children = raw_items;
            guard.inspection_dirty = true;
            let resolved = resolve_shell_menu(&resolver_settings, &guard.context);
            let branch =
                find_deferred_children(&resolved.entries, deferred_index).unwrap_or_default();
            guard.resolved = resolved;
            // Publish the merged tree before the popup can close, so a one-shot
            // runtime inspector captures lazily loaded children exactly once.
            if let Some(hook) = &resolver_inspector {
                (hook.as_ref())(&guard.context);
            }
            branch
        });

        Self {
            request_id,
            state,
            session,
            dispatch_guard: NativeDispatchGuard::new(),
            inspector,
            initial_view,
            build_start,
            build_end: Instant::now(),
        }
    }

    /// Initial renderer-agnostic [`MenuView`] passed into `NativePopupWindow::show_with_session`.
    pub fn initial_view(&self) -> &MenuView {
        &self.initial_view
    }

    /// Cloned async submenu session handle passed to both `NativePopupWindow` and the pipe pump.
    pub fn session(&self) -> NativeBranchSession {
        self.session.clone()
    }

    /// Whether the initially resolved menu has no visible rows or enabled quick actions.
    pub fn is_empty(&self) -> bool {
        let guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        guard.resolved.entries.is_empty()
            && !guard
                .resolved
                .quick_actions
                .iter()
                .any(|action| action.enabled)
    }

    /// Snapshot of the latest active [`ResolvedMenu`], including all merged deferred branches.
    pub fn resolved_menu(&self) -> ResolvedMenu {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .resolved
            .clone()
    }

    /// Runs a short read-only check against the latest resolved menu without cloning it.
    pub(crate) fn with_resolved_menu<T>(&self, check: impl FnOnce(&ResolvedMenu) -> T) -> T {
        let guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        check(&guard.resolved)
    }

    /// Snapshot of the latest [`MenuContext`] with all merged deferred branch items.
    pub fn context_snapshot(&self) -> MenuContext {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .context
            .as_ref()
            .clone()
    }

    /// Number of accepted command executions (strictly `0` or `1`).
    #[cfg(test)]
    pub fn execution_count(&self) -> usize {
        self.dispatch_guard.execution_count()
    }

    /// Refreshes an active one-shot inspection capture with newly loaded branches.
    ///
    /// Safe to call repeatedly; no-op when no new branch has loaded or after the
    /// inspection recording finishes.
    pub fn sync_inspection(&self) {
        let Some(hook) = &self.inspector else {
            return;
        };
        let snapshot = {
            let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
            if !guard.inspection_dirty {
                return;
            }
            guard.inspection_dirty = false;
            guard.context.clone()
        };
        (hook.as_ref())(&snapshot);
    }

    /// Resolves a [`NativePopupOutcome`] into a validated single-shot [`MenuActivation`].
    ///
    /// - Cancels the submenu session immediately so zero further `Expand` frames can be sent.
    /// - Refreshes any active one-shot `inspection::Ticket`.
    /// - Validates every binding against the active [`ResolvedMenu`]; disabled, missing, or
    ///   disabled-parent items ALWAYS resolve to [`MenuActivation::Dismissed`] (zero execution).
    /// - Enforces strictly at-most-once activation across repeated calls.
    pub fn resolve_outcome(&self, outcome: NativePopupOutcome) -> MenuActivation {
        self.session.cancel();
        self.sync_inspection();
        match outcome {
            NativePopupOutcome::Dismissed => {
                let _ = self.dispatch_guard.accept_dismissal();
                MenuActivation::Dismissed
            }
            NativePopupOutcome::Activated(binding) => {
                let resolved_menu = self.resolved_menu();
                let activation = resolve_binding_in_menu(&resolved_menu, &binding);
                match activation {
                    MenuActivation::Dismissed => {
                        let _ = self.dispatch_guard.accept_dismissal();
                        MenuActivation::Dismissed
                    }
                    valid => {
                        if self.dispatch_guard.accept_activation(binding).is_some() {
                            valid
                        } else {
                            MenuActivation::Dismissed
                        }
                    }
                }
            }
        }
    }

    /// Converts a [`NativePopupOutcome`] into the exact single-shot [`IpcResponse`] and optional
    /// [`PendingCustomAction`] to execute on the existing app runner.
    pub fn finish_to_ipc(&self, outcome: NativePopupOutcome) -> NativeBridgeResult {
        let activation = self.resolve_outcome(outcome);
        match &activation {
            MenuActivation::Dismissed => NativeBridgeResult {
                response: IpcResponse::Dismissed {
                    request_id: self.request_id,
                },
                activation,
                custom_execution: None,
            },
            MenuActivation::Native { command_id, .. } => NativeBridgeResult {
                response: IpcResponse::InvokeNative {
                    request_id: self.request_id,
                    command_id: *command_id,
                },
                activation,
                custom_execution: None,
            },
            MenuActivation::Custom {
                rule_id, action, ..
            } => {
                // Custom actions need selection/view metadata without copying the HMENU tree.
                let mut action_context = self.context_snapshot();
                action_context.native_items.clear();
                NativeBridgeResult {
                    response: IpcResponse::ExecutedCustom {
                        request_id: self.request_id,
                        item_id: rule_id.clone(),
                    },
                    custom_execution: Some(PendingCustomAction {
                        rule_id: rule_id.clone(),
                        action: action.clone(),
                        context: action_context,
                    }),
                    activation,
                }
            }
        }
    }

    /// Executes a resolved custom action directly via `arem_win::execute_action_windows`.
    pub fn execute_custom_windows(
        pending: &PendingCustomAction,
    ) -> Result<ExecutionOutcome, WinError> {
        arem_win::execute_action_windows(&pending.action, &pending.context)
    }
}

impl Drop for NativeMenuBridge {
    fn drop(&mut self) {
        self.session.cancel();
        self.sync_inspection();
    }
}

type WarmPopupEnqueueResult = Result<
    mpsc::Receiver<Result<NativePopupOutcome, WinError>>,
    Box<(MenuView, ThemeConfig, NativePopupOptions)>,
>;

type WarmPopupEnqueuer = Box<
    dyn FnOnce(MenuView, ThemeConfig, (i32, i32), NativePopupOptions) -> WarmPopupEnqueueResult
        + Send,
>;

enum TrialPopupLaunch {
    Executor(NativePopupExecutor),
    Warm {
        enqueue: WarmPopupEnqueuer,
        fallback: NativePopupExecutor,
    },
}

type NativePopupThread = std::thread::JoinHandle<Result<NativePopupOutcome, WinError>>;

/// Outcome source for a launched popup: either the injected/default executor
/// thread or the asynchronous warm-host receiver.
enum NativePopupWait {
    Thread(NativePopupThread),
    Warm {
        receiver: mpsc::Receiver<Result<NativePopupOutcome, WinError>>,
        received: Option<Result<NativePopupOutcome, WinError>>,
    },
}

impl NativePopupWait {
    fn is_finished(&mut self) -> bool {
        match self {
            Self::Thread(popup) => popup.is_finished(),
            Self::Warm { receiver, received } => {
                if received.is_some() {
                    return true;
                }
                match receiver.try_recv() {
                    Ok(result) => {
                        *received = Some(result);
                        true
                    }
                    Err(mpsc::TryRecvError::Empty) => false,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        *received = Some(Err(WinError::Unavailable(
                            "warm native popup host disconnected",
                        )));
                        true
                    }
                }
            }
        }
    }

    fn join(self) -> Result<NativePopupOutcome, WinError> {
        match self {
            Self::Thread(popup) => popup
                .join()
                .unwrap_or_else(|_| Err(WinError::Unavailable("native popup worker panicked"))),
            Self::Warm { receiver, received } => received.unwrap_or_else(|| {
                receiver.recv().unwrap_or_else(|_| {
                    Err(WinError::Unavailable("warm native popup host disconnected"))
                })
            }),
        }
    }
}

fn spawn_native_popup_thread(
    executor: NativePopupExecutor,
    view: MenuView,
    theme: ThemeConfig,
    cursor: (i32, i32),
    options: NativePopupOptions,
) -> std::io::Result<NativePopupThread> {
    std::thread::Builder::new()
        .name("arem-native-popup".into())
        .spawn(move || executor(view, theme, cursor, options))
}

fn launch_native_popup_failed(
    ticket: &Arc<PopupTicket>,
    context: &MenuContext,
    stopping: &AtomicBool,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
) -> NativeTrialRun {
    if ticket.pending() && !stopping.load(Ordering::Acquire) {
        NativeTrialRun::TryGpuiFallback {
            reason: NativeTrialFallbackReason::WindowInitFailed,
            context: context.clone(),
            reply,
            receiver,
        }
    } else {
        NativeTrialRun::FallbackInstant {
            reason: "Arem menu did not appear in time",
        }
    }
}

fn finish_native_trial_popup(
    bridge: &NativeMenuBridge,
    context: &MenuContext,
    ticket: Arc<PopupTicket>,
    stopping: &AtomicBool,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
    joined: Result<NativePopupOutcome, WinError>,
) -> NativeTrialRun {
    if let Some(shown_at) = ticket.shown_at() {
        let outcome = match joined {
            Ok(outcome) => outcome,
            Err(_) => NativePopupOutcome::Dismissed,
        };
        let cold = !NATIVE_TRIAL_DISPLAYED.swap(true, Ordering::AcqRel);
        return NativeTrialRun::Completed {
            outcome,
            shown_at: Some(shown_at),
            build: Some(BuildTime {
                start: bridge.build_start,
                end: bridge.build_end,
                cold,
            }),
        };
    }

    if stopping.load(Ordering::Acquire) || ticket.cancelled() {
        return NativeTrialRun::Completed {
            outcome: NativePopupOutcome::Dismissed,
            shown_at: None,
            build: None,
        };
    }
    if !ticket.pending() {
        return NativeTrialRun::FallbackInstant {
            reason: "Arem menu did not appear in time",
        };
    }
    NativeTrialRun::TryGpuiFallback {
        reason: NativeTrialFallbackReason::WindowInitFailed,
        context: context.clone(),
        reply,
        receiver,
    }
}

/// Runs one native Win32 popup and pumps lazy Explorer branches on the calling
/// pipe thread until the popup closes or the shared request deadline expires.
///
/// The executor is injectable so integration tests can exercise timeout,
/// initialization failure, and post-show terminal paths without real windows.
#[allow(clippy::too_many_arguments)]
pub fn run_native_trial_popup(
    bridge: &mut NativeMenuBridge,
    context: &MenuContext,
    settings: &Settings,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
    stopping: &AtomicBool,
    load: &mut BranchLoader<'_>,
    executor: NativePopupExecutor,
) -> NativeTrialRun {
    run_native_trial_popup_with(
        bridge,
        context,
        settings,
        reply,
        receiver,
        stopping,
        load,
        TrialPopupLaunch::Executor(executor),
    )
}

/// Production entry point for the runtime pipe worker.
///
/// Every interactive default Win32 popup prefers the asynchronous warm host on
/// the calling worker and pumps the original lazy-branch session. If the warm
/// host cannot accept the popup, its returned inputs are run through the
/// ordinary executor thread instead.
#[allow(clippy::too_many_arguments)]
pub fn run_default_native_trial_popup(
    bridge: &mut NativeMenuBridge,
    context: &MenuContext,
    settings: &Settings,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
    stopping: &AtomicBool,
    load: &mut BranchLoader<'_>,
) -> NativeTrialRun {
    run_native_trial_popup_with(
        bridge,
        context,
        settings,
        reply,
        receiver,
        stopping,
        load,
        default_native_popup_launch(),
    )
}

fn default_native_popup_launch() -> TrialPopupLaunch {
    TrialPopupLaunch::Warm {
        enqueue: Box::new(|view, theme, cursor, options| {
            NativePopupWindow::try_enqueue_warm(view, theme, cursor, options)
        }),
        fallback: default_native_popup_executor(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_native_trial_popup_with(
    bridge: &mut NativeMenuBridge,
    context: &MenuContext,
    settings: &Settings,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
    stopping: &AtomicBool,
    load: &mut BranchLoader<'_>,
    launch: TrialPopupLaunch,
) -> NativeTrialRun {
    let ticket = Arc::clone(&reply.ticket);
    let cancel_handle = NativePopupCancelHandle::new();
    let session = bridge.session();
    // One bridge serves one popup. The command bindings remain in BridgeState,
    // so the popup thread can own the view without cloning rows and icons.
    let view = std::mem::take(&mut bridge.initial_view);
    let theme = settings.core.theme.clone();
    let cursor = (context.cursor_x, context.cursor_y);
    let palette_overrides = NativePaletteOverrides {
        item_height: Some(settings.appearance.effective_item_height()),
        max_width: Some(settings.appearance.menu_max_width),
        icon_size: Some(f32::from(settings.appearance.icon_size)),
        row_gap: Some(settings.appearance.effective_row_gap()),
    };
    let can_show_ticket = Arc::clone(&ticket);
    let on_shown_ticket = Arc::clone(&ticket);
    let options = NativePopupOptions {
        session: Some(session.clone()),
        restorer: Box::new(Win32FocusRestorer::new()),
        cancel_handle: Some(cancel_handle.clone()),
        palette_overrides,
        hover_expand_delay_ms: Some(settings.appearance.effective_submenu_delay_ms()),
        can_show: Some(Box::new(move || can_show_ticket.pending())),
        on_shown: Some(Box::new(move || on_shown_ticket.acknowledge())),
        offscreen: false,
    };

    let mut popup = match launch {
        TrialPopupLaunch::Executor(executor) => {
            match spawn_native_popup_thread(executor, view, theme, cursor, options) {
                Ok(popup) => NativePopupWait::Thread(popup),
                Err(_) => {
                    return launch_native_popup_failed(&ticket, context, stopping, reply, receiver);
                }
            }
        }
        TrialPopupLaunch::Warm { enqueue, fallback } => match enqueue(view, theme, cursor, options)
        {
            Ok(receiver) => NativePopupWait::Warm {
                receiver,
                received: None,
            },
            Err(inputs) => {
                let (view, theme, options) = *inputs;
                match spawn_native_popup_thread(fallback, view, theme, cursor, options) {
                    Ok(popup) => NativePopupWait::Thread(popup),
                    Err(_) => {
                        return launch_native_popup_failed(
                            &ticket, context, stopping, reply, receiver,
                        );
                    }
                }
            }
        },
    };

    let mut timed_out = false;
    {
        let stop_ticket = Arc::clone(&ticket);
        session.pump_with_loader(load, Duration::from_millis(5), || {
            if stopping.load(Ordering::Acquire) || stop_ticket.cancelled() {
                return true;
            }
            if stop_ticket.pending() {
                if Instant::now() >= stop_ticket.first_deadline() {
                    timed_out = true;
                    return true;
                }
            } else if stop_ticket.shown_at().is_some() {
                if Instant::now() >= stop_ticket.deadline() {
                    timed_out = true;
                    return true;
                }
            } else {
                timed_out = true;
                return true;
            }
            popup.is_finished()
        });
    }
    if timed_out || !popup.is_finished() {
        cancel_handle.cancel();
    }
    let joined = popup.join();
    finish_native_trial_popup(bridge, context, ticket, stopping, reply, receiver, joined)
}

/// Renderer-neutral shell resolution shared by the GPUI model and this bridge.
pub struct ShellResolution {
    pub menu: ResolvedMenu,
    pub custom_submenus: BTreeSet<String>,
    /// On-demand clipboard text, resolved once for both the menu and any
    /// `@clipboard` subtitle expansion.
    pub clipboard: Option<String>,
}

/// Resolves `Settings` + `MenuContext` through the exact same pipeline as
/// `MenuModel::from_shell` (`Settings::expanded`, taskbar scoping, on-demand
/// `@clipboard`, `MenuEngine::resolve_with`, and `folders::populate`) but
/// without the local Notepad++ fallback, which callers opt into explicitly.
pub fn resolve_shell(settings: &Settings, context: &MenuContext) -> ShellResolution {
    resolve_shell_inner(settings, context, ShellResolveMode::Full)
}

/// Full shell resolution including the local Notepad++ fallback used by live
/// Explorer menus and previews.
pub fn resolve_shell_menu(settings: &Settings, context: &MenuContext) -> ResolvedMenu {
    let mut resolution = resolve_shell_inner(settings, context, ShellResolveMode::NativeMenu);
    crate::notepad::resolve_editor(context, &mut resolution.menu);
    resolution.menu
}

/// Internal switch so the GPUI model keeps the complete [`ShellResolution`]
/// while the native bridge skips work that it never renders.
#[derive(Clone, Copy)]
enum ShellResolveMode {
    /// GPUI previews and models: collect custom submenu ids and keep every
    /// existing clipboard trigger.
    Full,
    /// Native popup: omit the unused submenu-id collection and, on the empty
    /// deferred root first frame, native-rule-only clipboard probes.
    NativeMenu,
}

fn collect_submenus(rules: &[MenuItemRule], out: &mut BTreeSet<String>) {
    for rule in rules {
        if rule.kind == RuleKind::SubMenu {
            out.insert(rule.id.clone());
        }
        collect_submenus(&rule.children, out);
    }
}

fn clipboard_in_rules(rules: &[MenuItemRule]) -> bool {
    rules.iter().any(|rule| {
        rule.title.contains("@clipboard")
            || rule
                .icon
                .as_deref()
                .is_some_and(|icon| icon.contains("@clipboard"))
            || clipboard_in_rules(&rule.children)
    })
}

fn native_rule_uses_clipboard(rule: &NativeItemRule) -> bool {
    match &rule.operation {
        NativeOperation::Rename {
            new_title,
            new_icon,
        } => {
            new_title.contains("@clipboard")
                || new_icon
                    .as_deref()
                    .is_some_and(|icon| icon.contains("@clipboard"))
        }
        NativeOperation::MoveToSubmenu {
            submenu_title,
            submenu_icon,
        } => {
            submenu_title.contains("@clipboard")
                || submenu_icon
                    .as_deref()
                    .is_some_and(|icon| icon.contains("@clipboard"))
        }
        _ => false,
    }
}

fn settings_use_clipboard(settings: &Settings, include_native_rules: bool) -> bool {
    clipboard_in_rules(&settings.core.items)
        || settings
            .subtitles
            .values()
            .any(|subtitle| subtitle.contains("@clipboard"))
        || settings.core.quick_actions.iter().any(|quick| {
            quick.title.contains("@clipboard")
                || quick
                    .icon
                    .as_deref()
                    .is_some_and(|icon| icon.contains("@clipboard"))
        })
        || (include_native_rules
            && settings
                .core
                .native_rules
                .iter()
                .any(native_rule_uses_clipboard))
}

/// Matches the empty deferred-root placeholder before any native children are
/// merged. Only then does the first frame contain no native commands or rules
/// that could expand a native operation's `@clipboard` template.
fn is_empty_deferred_root_placeholder(context: &MenuContext) -> bool {
    let Some(capture) = context.capture.as_deref() else {
        return false;
    };
    if !capture.deferred_root {
        return false;
    }
    let [item] = context.native_items.as_slice() else {
        return false;
    };
    item.deferred
        && item.enabled
        && item.command_id == 0
        && !item.is_separator
        && item.children.is_empty()
}

fn shell_needs_clipboard(
    settings: &Settings,
    context: &MenuContext,
    mode: ShellResolveMode,
) -> bool {
    let include_native_rules = match mode {
        ShellResolveMode::Full => true,
        ShellResolveMode::NativeMenu => !is_empty_deferred_root_placeholder(context),
    };
    settings_use_clipboard(settings, include_native_rules)
}

fn resolve_shell_inner(
    settings: &Settings,
    context: &MenuContext,
    mode: ShellResolveMode,
) -> ShellResolution {
    let expanded = settings.expanded();
    let settings = expanded.as_ref();
    let scoped;
    let settings = if context.targets == [TargetKind::Taskbar] {
        scoped = crate::taskbar::for_taskbar_context(settings, context);
        &scoped
    } else {
        settings
    };

    let uses_clipboard = shell_needs_clipboard(settings, context, mode);
    let clipboard = uses_clipboard.then(arem_win::get_clipboard_text).flatten();
    let evaluation = Evaluation::new(context);
    let mut menu = MenuEngine::resolve_with(&settings.core, &evaluation, clipboard.as_deref());
    let mut custom_submenus = match mode {
        ShellResolveMode::Full => {
            let mut submenus = BTreeSet::new();
            collect_submenus(&settings.core.items, &mut submenus);
            submenus
        }
        // `folders::populate` only inserts into this set and never reads its
        // existing contents, so the native menu can pass an empty scratch set.
        ShellResolveMode::NativeMenu => BTreeSet::new(),
    };
    crate::folders::populate(&mut menu.entries, settings, &mut custom_submenus);
    ShellResolution {
        menu,
        custom_submenus,
        clipboard,
    }
}

/// Locates the resolved children of the deferred root submenu `deferred_index` anywhere in
/// `entries` (including when wrapped inside a synthetic `MoveToSubmenu` group).
pub fn find_deferred_children(
    entries: &[ResolvedEntry],
    deferred_index: usize,
) -> Option<Vec<ResolvedEntry>> {
    for entry in entries {
        let ResolvedEntry::SubMenu(sub) = entry else {
            continue;
        };
        if !sub.enabled {
            continue;
        }
        if sub.deferred_index == Some(deferred_index) {
            return Some(sub.children.clone());
        }
        if let Some(found) = find_deferred_children(&sub.children, deferred_index) {
            return Some(found);
        }
    }
    None
}

/// Validates `binding` against `menu` (respecting enabled quick actions, enabled rows, and enabled
/// ancestor submenus) and returns the corresponding [`MenuActivation`].
///
/// Any unknown, disabled, zero-ID, or disabled-ancestor binding returns
/// [`MenuActivation::Dismissed`].
pub fn resolve_binding_in_menu(menu: &ResolvedMenu, binding: &MenuActionBinding) -> MenuActivation {
    match &binding.command {
        MenuCommandRef::Native { command_id, .. } => {
            if *command_id == 0 {
                return MenuActivation::Dismissed;
            }
            find_enabled_native(menu, *command_id, &binding.id)
                .map(|title| MenuActivation::Native {
                    command_id: *command_id,
                    title,
                })
                .unwrap_or(MenuActivation::Dismissed)
        }
        MenuCommandRef::Custom { rule_id } => find_enabled_custom(menu, rule_id)
            .map(|(title, action)| MenuActivation::Custom {
                rule_id: rule_id.clone(),
                title,
                action,
            })
            .unwrap_or(MenuActivation::Dismissed),
    }
}

fn find_enabled_native(menu: &ResolvedMenu, target_id: u32, binding_id: &str) -> Option<String> {
    let mut fallback: Option<String> = None;

    for quick in &menu.quick_actions {
        if quick.enabled
            && let Some(ResolvedOrigin::Native { command_id, .. }) = &quick.origin
            && *command_id == target_id
        {
            if quick.id == binding_id {
                return Some(quick.title.clone());
            }
            if fallback.is_none() {
                fallback = Some(quick.title.clone());
            }
        }
    }

    fn walk_entries(
        entries: &[ResolvedEntry],
        target_id: u32,
        binding_id: &str,
        fallback: &mut Option<String>,
    ) -> Option<String> {
        for entry in entries {
            match entry {
                ResolvedEntry::Separator => {}
                ResolvedEntry::Action(action) => {
                    if let Some(title) =
                        match_native_action(action, target_id, binding_id, fallback)
                    {
                        return Some(title);
                    }
                }
                ResolvedEntry::SubMenu(ResolvedSubMenu {
                    enabled: true,
                    children,
                    ..
                }) => {
                    if let Some(title) = walk_entries(children, target_id, binding_id, fallback) {
                        return Some(title);
                    }
                }
                ResolvedEntry::SubMenu(ResolvedSubMenu { enabled: false, .. }) => {}
            }
        }
        None
    }

    if let Some(exact) = walk_entries(&menu.entries, target_id, binding_id, &mut fallback) {
        return Some(exact);
    }
    for action in &menu.compacted_actions {
        if let Some(exact) = match_native_action(action, target_id, binding_id, &mut fallback) {
            return Some(exact);
        }
    }
    fallback
}

fn match_native_action(
    action: &ResolvedAction,
    target_id: u32,
    binding_id: &str,
    fallback: &mut Option<String>,
) -> Option<String> {
    if !action.enabled {
        return None;
    }
    let ResolvedOrigin::Native { command_id, .. } = &action.origin else {
        return None;
    };
    if *command_id != target_id {
        return None;
    }
    if action.id == binding_id {
        return Some(action.title.clone());
    }
    if fallback.is_none() {
        *fallback = Some(action.title.clone());
    }
    None
}

fn find_enabled_custom(menu: &ResolvedMenu, target_rule_id: &str) -> Option<(String, ItemAction)> {
    for quick in &menu.quick_actions {
        if quick.enabled
            && let Some(ResolvedOrigin::Custom { rule_id, action }) = &quick.origin
            && rule_id == target_rule_id
        {
            return Some((quick.title.clone(), action.clone()));
        }
    }

    fn walk_entries(
        entries: &[ResolvedEntry],
        target_rule_id: &str,
    ) -> Option<(String, ItemAction)> {
        for entry in entries {
            match entry {
                ResolvedEntry::Separator => {}
                ResolvedEntry::Action(action) if action.enabled => {
                    if let ResolvedOrigin::Custom {
                        rule_id,
                        action: act,
                    } = &action.origin
                        && rule_id == target_rule_id
                    {
                        return Some((action.title.clone(), act.clone()));
                    }
                }
                ResolvedEntry::Action(_) => {}
                ResolvedEntry::SubMenu(ResolvedSubMenu {
                    enabled: true,
                    children,
                    ..
                }) => {
                    if let Some(found) = walk_entries(children, target_rule_id) {
                        return Some(found);
                    }
                }
                ResolvedEntry::SubMenu(ResolvedSubMenu { enabled: false, .. }) => {}
            }
        }
        None
    }

    if let Some(found) = walk_entries(&menu.entries, target_rule_id) {
        return Some(found);
    }
    for action in &menu.compacted_actions {
        if action.enabled
            && let ResolvedOrigin::Custom {
                rule_id,
                action: act,
            } = &action.origin
            && rule_id == target_rule_id
        {
            return Some((action.title.clone(), act.clone()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use arem_core::{
        BackdropStyle, BuiltinCommand, IpcRequest, IpcResponse, ItemAction, MenuActionBinding,
        MenuCommandRef, MenuContext, MenuViewItem, NativeItemRule, NativeMenuItem, NativeOperation,
        TargetKind, ThemeConfig, UiLocale, VirtualContext, VirtualFolder,
        default_nilesoft_config_for,
    };
    use arem_win::native_menu::{
        ActiveSelection, DeliverOutcome, ExpandDispatch, MenuKey, NativeMenuPalette,
        NativeMenuState, NativePopupOutcome, StateOutcome,
    };
    use arem_win::pipe::{PipeClient, PipeServer, PopupCancellation};

    use super::*;

    fn sample_settings() -> Settings {
        Settings {
            core: default_nilesoft_config_for(UiLocale::ZhCn),
            ..Default::default()
        }
    }

    fn trial_settings() -> Settings {
        let mut settings = sample_settings();
        settings.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        settings
    }

    fn local_txt_context() -> MenuContext {
        let mut context = MenuContext::sample_file();
        context.paths = vec![r"C:\Users\Alex\Projects\Arem Studio\notes.txt".into()];
        context.targets = vec![TargetKind::File];
        context.virtual_context = None;
        context
    }

    fn local_folder_context() -> MenuContext {
        let mut context = MenuContext::sample_folder();
        context.paths = vec![r"D:\Work\Arem".into()];
        context.targets = vec![TargetKind::Directory];
        context.virtual_context = None;
        context
    }

    #[test]
    fn borrowed_resolved_menu_check_sees_nested_custom_action() {
        let bridge = NativeMenuBridge::new(9201, enabled_settings(), local_txt_context(), None);
        fn contains_action(entries: &[ResolvedEntry], target: &str) -> bool {
            entries.iter().any(|entry| match entry {
                ResolvedEntry::Action(action) => action.id == target,
                ResolvedEntry::SubMenu(submenu) => contains_action(&submenu.children, target),
                ResolvedEntry::Separator => false,
            })
        }
        assert!(bridge.with_resolved_menu(|menu| contains_action(&menu.entries, "copy-full-path")));
        assert_eq!(
            bridge.with_resolved_menu(|menu| menu.entries.len()),
            bridge.resolved_menu().entries.len()
        );
    }

    #[test]
    fn native_trial_eligibility_covers_scene_theme_accessibility_and_config_gate() {
        let settings = trial_settings();
        let txt = local_txt_context();
        let folder = local_folder_context();

        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &txt, false, false, false),
            Ok(())
        );
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &folder, false, false, false),
            Ok(())
        );
        let mut upper = txt.clone();
        upper.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\NOTES.TXT".into();
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &upper, false, false, false),
            Ok(())
        );

        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &txt, true, false, false),
            Err(NativeTrialFallbackReason::InspectorArmed)
        );
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &txt, false, true, false),
            Err(NativeTrialFallbackReason::ScreenReader)
        );

        let mut icon_pack = settings.clone();
        icon_pack.appearance.icon_pack = "Ocean".into();
        assert_eq!(
            evaluate_native_trial_eligibility(&icon_pack, &txt, false, false, false),
            Err(NativeTrialFallbackReason::IconPack)
        );

        let mut opacity = settings.clone();
        opacity.appearance.opacity = Some(0.75);
        assert_eq!(
            evaluate_native_trial_eligibility(&opacity, &txt, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedTheme)
        );

        let mut transparent_backdrop = settings.clone();
        transparent_backdrop.core.theme.backdrop = BackdropStyle::Transparent;
        assert_eq!(
            evaluate_native_trial_eligibility(&transparent_backdrop, &txt, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedTheme)
        );
        let mut alpha_background = settings.clone();
        alpha_background.core.theme.background = "#20202080".into();
        assert_eq!(
            evaluate_native_trial_eligibility(&alpha_background, &txt, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedTheme)
        );
        // System high contrast deliberately bypasses the transparency gate.
        assert_eq!(
            evaluate_native_trial_eligibility(&transparent_backdrop, &txt, false, false, true),
            Ok(())
        );

        let mut markdown = txt.clone();
        markdown.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\notes.md".into();
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &markdown, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );

        let mut multi = txt.clone();
        multi
            .paths
            .push(r"C:\Users\Alex\Projects\Arem Studio\other.txt".into());
        multi.targets.push(TargetKind::Multiple);
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &multi, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );

        for target in [
            TargetKind::Background,
            TargetKind::Taskbar,
            TargetKind::Desktop,
            TargetKind::Drive,
            TargetKind::Multiple,
        ] {
            let mut context = txt.clone();
            context.targets = vec![target];
            assert_eq!(
                evaluate_native_trial_eligibility(&settings, &context, false, false, false),
                Err(NativeTrialFallbackReason::UnsupportedScene)
            );
        }

        let mut unc = txt.clone();
        unc.paths[0] = r"\\server\share\notes.txt".into();
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &unc, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut virtual_folder = txt.clone();
        virtual_folder.virtual_context = Some(VirtualContext {
            id: VirtualFolder::ThisPc,
            count: 1,
        });
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &virtual_folder, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut background = MenuContext::sample_background();
        background.paths = vec![r"C:\Users\Alex\Projects".into()];
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &background, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );

        assert!(native_trial_config_eligible_with(
            &settings, false, false, false
        ));
        assert!(!native_trial_config_eligible_with(
            &settings, true, false, false
        ));
        assert!(!native_trial_config_eligible_with(
            &icon_pack, false, false, false
        ));
        assert!(!native_trial_config_eligible_with(
            &opacity, false, false, false
        ));
        assert!(!native_trial_config_eligible_with(
            &transparent_backdrop,
            false,
            false,
            false
        ));
        let mut off = settings.clone();
        off.core.behavior.native_renderer = NativeRendererMode::Off;
        assert!(!native_trial_config_eligible_with(
            &off, false, false, false
        ));
    }

    #[test]
    fn runtime_trial_allows_an_armed_inspector_and_taskbar_uses_the_renderer_gate() {
        let settings = trial_settings();
        let txt = local_txt_context();
        // The in-process GPUI trial still refuses to race a local inspector.
        assert_eq!(
            check_native_trial_eligibility(&settings, &txt, true),
            Err(NativeTrialFallbackReason::InspectorArmed)
        );
        // The standalone runtime captures natively while armed.
        assert_eq!(
            check_runtime_native_trial_eligibility(&settings, &txt, true),
            Ok(())
        );
        let mut markdown = txt.clone();
        markdown.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\notes.md".into();
        assert_eq!(
            check_runtime_native_trial_eligibility(&settings, &markdown, true),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );

        assert!(native_taskbar_eligible(&settings));
        let mut off = settings.clone();
        off.core.behavior.native_renderer = NativeRendererMode::Off;
        assert!(!native_taskbar_eligible(&off));
        let mut icon_pack = settings.clone();
        icon_pack.appearance.icon_pack = "Ocean".into();
        assert!(!native_taskbar_eligible(&icon_pack));
        let mut transparent = settings.clone();
        transparent.core.theme.backdrop = BackdropStyle::Transparent;
        assert!(!native_taskbar_eligible(&transparent));
    }

    fn enabled_settings() -> Settings {
        let mut settings = sample_settings();
        settings.core.behavior.native_renderer = NativeRendererMode::Enabled;
        settings
    }

    #[test]
    fn fresh_config_uses_native_with_default_theme_and_keeps_fallbacks() {
        let path = std::env::temp_dir().join(format!("arem-missing-{}.toml", std::process::id()));
        let settings = Settings::read_file(&path, true).unwrap();
        let mut ctx = local_txt_context();
        ctx.paths[0] = r"C:\Source\lib.rs".into();
        let check =
            |reader| evaluate_native_trial_eligibility(&settings, &ctx, false, reader, false);
        assert_eq!(check(false), Ok(()));
        assert_eq!(check(true), Err(NativeTrialFallbackReason::ScreenReader));
        ctx.paths[0] = r"\\server\share\lib.rs".into();
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &ctx, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
    }

    #[test]
    fn enabled_mode_covers_every_local_scene() {
        let settings = enabled_settings();
        let eligible = |context: &MenuContext| {
            evaluate_native_trial_eligibility(&settings, context, false, false, false)
        };
        let txt = local_txt_context();
        let folder = local_folder_context();
        assert_eq!(eligible(&txt), Ok(()));
        assert_eq!(eligible(&folder), Ok(()));

        // Any extension, not just `.txt`.
        for name in ["notes.md", "archive.zip", "script.ps1", "LICENSE"] {
            let mut context = txt.clone();
            context.paths[0] = format!(r"C:\Users\Alex\Projects\Arem Studio\{name}");
            assert_eq!(eligible(&context), Ok(()), "{name}");
        }

        // Local multi-selection: files, folders, and a mixture.
        let mut files = txt.clone();
        files
            .paths
            .push(r"C:\Users\Alex\Projects\Arem Studio\other.md".into());
        files.targets.push(TargetKind::Multiple);
        assert_eq!(eligible(&files), Ok(()));
        let mut mixed = files.clone();
        mixed.paths[1] = r"D:\Work\Arem".into();
        mixed.targets = vec![
            TargetKind::File,
            TargetKind::Directory,
            TargetKind::Multiple,
        ];
        assert_eq!(eligible(&mixed), Ok(()));

        // A local drive root.
        let mut drive = txt.clone();
        drive.paths[0] = r"C:\".into();
        drive.targets = vec![TargetKind::Drive];
        assert_eq!(eligible(&drive), Ok(()));

        // Blank folder and desktop space: no selection, local owning folder.
        let background = MenuContext::sample_background();
        assert!(background.paths.is_empty());
        assert_eq!(eligible(&background), Ok(()));
        let mut desktop = background.clone();
        desktop.targets = vec![TargetKind::Desktop];
        assert_eq!(eligible(&desktop), Ok(()));
        // A blank capture may also carry the folder as an explicit local path.
        let mut folder_background = background.clone();
        folder_background.paths = vec![r"C:\Users\Alex\Projects".into()];
        assert_eq!(eligible(&folder_background), Ok(()));
    }

    #[test]
    fn enabled_mode_keeps_every_display_time_safety_fallback() {
        let settings = enabled_settings();
        let txt = local_txt_context();
        let eligible = |settings: &Settings, context: &MenuContext| {
            evaluate_native_trial_eligibility(settings, context, false, false, false)
        };

        let mut taskbar = txt.clone();
        taskbar.targets = vec![TargetKind::Taskbar];
        assert_eq!(
            eligible(&settings, &taskbar),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut virtual_target = txt.clone();
        virtual_target.targets = vec![TargetKind::Virtual];
        assert_eq!(
            eligible(&settings, &virtual_target),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut virtual_folder = txt.clone();
        virtual_folder.virtual_context = Some(VirtualContext {
            id: VirtualFolder::ThisPc,
            count: 1,
        });
        assert_eq!(
            eligible(&settings, &virtual_folder),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut unc = txt.clone();
        unc.paths[0] = r"\\server\share\notes.txt".into();
        assert_eq!(
            eligible(&settings, &unc),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut unc_multi = txt.clone();
        unc_multi.paths = vec![
            r"C:\Users\Alex\Projects\Arem Studio\notes.txt".into(),
            r"\\server\share\other.txt".into(),
        ];
        unc_multi.targets = vec![TargetKind::File, TargetKind::Multiple];
        assert_eq!(
            eligible(&settings, &unc_multi),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut relative = txt.clone();
        relative.paths[0] = r"notes.txt".into();
        assert_eq!(
            eligible(&settings, &relative),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut empty = txt.clone();
        empty.paths.clear();
        assert_eq!(
            eligible(&settings, &empty),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut unc_background = MenuContext::sample_background();
        unc_background.directory = Some(r"\\server\share".into());
        assert_eq!(
            eligible(&settings, &unc_background),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
        let mut no_folder = MenuContext::sample_background();
        no_folder.directory = None;
        assert_eq!(
            eligible(&settings, &no_folder),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );

        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &txt, true, false, false),
            Err(NativeTrialFallbackReason::InspectorArmed)
        );
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &txt, false, true, false),
            Err(NativeTrialFallbackReason::ScreenReader)
        );
        let mut icon_pack = settings.clone();
        icon_pack.appearance.icon_pack = "Ocean".into();
        assert_eq!(
            eligible(&icon_pack, &txt),
            Err(NativeTrialFallbackReason::IconPack)
        );
        let mut opacity = settings.clone();
        opacity.appearance.opacity = Some(0.75);
        assert_eq!(
            eligible(&opacity, &txt),
            Err(NativeTrialFallbackReason::UnsupportedTheme)
        );
        let mut transparent = settings.clone();
        transparent.core.theme.backdrop = BackdropStyle::Transparent;
        assert_eq!(
            eligible(&transparent, &txt),
            Err(NativeTrialFallbackReason::UnsupportedTheme)
        );
        // System high contrast deliberately bypasses the transparency gate.
        assert_eq!(
            evaluate_native_trial_eligibility(&transparent, &txt, false, false, true),
            Ok(())
        );
        let mut off = settings.clone();
        off.core.behavior.native_renderer = NativeRendererMode::Off;
        assert_eq!(
            eligible(&off, &txt),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
    }

    #[test]
    fn enabled_mode_is_config_eligible_and_keeps_the_shared_gates() {
        let settings = enabled_settings();
        assert!(native_trial_config_eligible_with(
            &settings, false, false, false
        ));
        assert!(!native_trial_config_eligible_with(
            &settings, true, false, false
        ));
        assert!(!native_trial_config_eligible_with(
            &settings, false, true, false
        ));
        let mut icon_pack = settings.clone();
        icon_pack.appearance.icon_pack = "Ocean".into();
        assert!(!native_trial_config_eligible_with(
            &icon_pack, false, false, false
        ));
        let mut opacity = settings.clone();
        opacity.appearance.opacity = Some(0.5);
        assert!(!native_trial_config_eligible_with(
            &opacity, false, false, false
        ));
        let mut transparent = settings.clone();
        transparent.core.theme.backdrop = BackdropStyle::Transparent;
        assert!(!native_trial_config_eligible_with(
            &transparent,
            false,
            false,
            false
        ));
        let mut off = settings.clone();
        off.core.behavior.native_renderer = NativeRendererMode::Off;
        assert!(!native_trial_config_eligible_with(
            &off, false, false, false
        ));
        assert!(native_taskbar_eligible(&settings));
    }

    #[test]
    fn shared_shell_resolution_drops_third_party_disabled_placeholders_for_both_renderers() {
        let settings = sample_settings();
        let mut context = MenuContext::sample_file_for(UiLocale::ZhCn);
        context.native_items.push(NativeMenuItem {
            command_id: 42001,
            title: "7-Zip".into(),
            enabled: true,
            ..Default::default()
        });
        context.native_items.push(NativeMenuItem {
            command_id: 42002,
            title: "7-Zip".into(),
            enabled: false,
            ..Default::default()
        });
        let menu = resolve_shell_menu(&settings, &context);
        let rows = menu.filter_flat("7-Zip");
        assert_eq!(rows.len(), 1);
        assert!(rows[0].enabled);
        assert_eq!(
            rows[0].origin,
            ResolvedOrigin::Native {
                command_id: 42001,
                verb: None,
            }
        );
        // The same cleanup feeds `MenuView::from_resolved` for the GPUI renderer.
        let view = MenuView::from_resolved(&menu);
        fn count_rows(items: &[MenuViewItem]) -> usize {
            items
                .iter()
                .map(|item| match item {
                    MenuViewItem::Action(row) => usize::from(row.title.contains("7-Zip")),
                    MenuViewItem::SubMenu(row) => {
                        usize::from(row.title.contains("7-Zip")) + count_rows(&row.children)
                    }
                    MenuViewItem::Separator => 0,
                })
                .sum()
        }
        assert_eq!(count_rows(&view.items), 1);
    }

    #[test]
    fn resolves_native_lazy_child_custom_disabled_and_dismissed_with_single_shot_guard() {
        let settings = sample_settings();
        let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
        let deferred_idx = ctx.native_items.len();
        ctx.native_items.push(NativeMenuItem {
            deferred: true,
            title: "7-Zip".into(),
            raw_title: "7-Zip".into(),
            enabled: true,
            ..Default::default()
        });
        ctx.native_items.push(NativeMenuItem {
            command_id: 7777,
            title: "Disabled Native".into(),
            raw_title: "Disabled Native".into(),
            enabled: false,
            ..Default::default()
        });
        ctx.native_items.push(NativeMenuItem {
            title: "Disabled Group".into(),
            raw_title: "Disabled Group".into(),
            enabled: false,
            children: vec![NativeMenuItem {
                command_id: 7778,
                title: "Nested Under Disabled".into(),
                raw_title: "Nested Under Disabled".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        });

        // 1. Lazily expand deferred submenu and activate a native command inside it.
        let original = Arc::new(ctx.clone());
        let shared = Arc::new(settings.clone());
        let before = Instant::now();
        let bridge = NativeMenuBridge::new(1001, Arc::clone(&shared), Arc::clone(&original), None);
        assert!(before <= bridge.build_start && bridge.build_start <= bridge.build_end);
        assert!(bridge.build_end <= Instant::now());
        assert!(Arc::ptr_eq(
            &bridge.state.lock().unwrap().context,
            &original
        ));
        assert_eq!(Arc::strong_count(&shared), 2);
        let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
        let mut state = NativeMenuState::new(
            bridge.initial_view().clone(),
            palette,
            Some((1280.0, 720.0)),
        );

        let sub_pos = state
            .visible_items()
            .iter()
            .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.deferred_index == Some(deferred_idx)))
            .expect("deferred submenu row");
        state.set_selection(Some(ActiveSelection::Item(sub_pos)));
        let StateOutcome::RequestExpand(req) = state.on_key(MenuKey::Right) else {
            panic!("expected RequestExpand");
        };
        assert_eq!(req.deferred_index, deferred_idx);

        let session = bridge.session();
        assert!(matches!(
            session.submit_request(&req),
            ExpandDispatch::Pending(_)
        ));
        let fetch = session.take_next_fetch().expect("queued fetch");
        assert_eq!(fetch.deferred_index, deferred_idx);

        // Before expansion, command_id 9123 is unknown and MUST NOT dispatch!
        let premature_binding = MenuActionBinding {
            id: "native:9123".into(),
            title: "Extract Here".into(),
            command: MenuCommandRef::Native {
                command_id: 9123,
                verb: None,
            },
            from_quick_bar: false,
        };
        assert!(matches!(
            resolve_binding_in_menu(&bridge.resolved_menu(), &premature_binding),
            MenuActivation::Dismissed
        ));

        // Deliver lazy Explorer items -> resolves & projects into state!
        assert_eq!(
            session.deliver_reply(
                fetch.generation,
                fetch.deferred_index,
                vec![NativeMenuItem {
                    command_id: 9123,
                    title: "Extract Here".into(),
                    raw_title: "Extract Here".into(),
                    enabled: true,
                    ..Default::default()
                }],
            ),
            DeliverOutcome::Applied
        );
        assert!(original.native_items[deferred_idx].children.is_empty());
        assert!(!Arc::ptr_eq(
            &bridge.state.lock().unwrap().context,
            &original
        ));
        let updates = session.take_ready_updates();
        assert_eq!(updates.len(), 1);
        assert!(state.apply_deferred_branch(
            updates[0].generation,
            updates[0].deferred_index,
            &updates[0].entries
        ));
        let binding = state
            .on_key(MenuKey::Enter)
            .into_binding()
            .expect("lazy child binding");

        let result = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding.clone()));
        assert_eq!(
            result.response,
            IpcResponse::InvokeNative {
                request_id: 1001,
                command_id: 9123,
            }
        );
        assert!(matches!(
            result.activation,
            MenuActivation::Native {
                command_id: 9123,
                ref title
            } if title == "Extract Here"
        ));
        assert!(result.custom_execution.is_none());
        assert_eq!(bridge.execution_count(), 1);
        assert!(session.is_cancelled());

        // Single-shot guard: a second activation on the same bridge is ignored -> Dismissed!
        let duplicate = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding));
        assert_eq!(
            duplicate.response,
            IpcResponse::Dismissed { request_id: 1001 }
        );
        assert!(matches!(duplicate.activation, MenuActivation::Dismissed));
        assert_eq!(bridge.execution_count(), 1);

        // 2. Custom rule_id resolves to exact ItemAction + ExecutedCustom.
        let custom_bridge = NativeMenuBridge::new(1002, settings.clone(), ctx.clone(), None);
        let custom_binding = custom_bridge
            .initial_view()
            .find_by_action_id("copy-full-path")
            .expect("copy-full-path binding")
            .clone();
        let custom_result =
            custom_bridge.finish_to_ipc(NativePopupOutcome::Activated(custom_binding));
        assert_eq!(
            custom_result.response,
            IpcResponse::ExecutedCustom {
                request_id: 1002,
                item_id: "copy-full-path".into(),
            }
        );
        let pending_custom = custom_result
            .custom_execution
            .expect("pending custom execution");
        assert_eq!(pending_custom.rule_id, "copy-full-path");
        assert_eq!(
            pending_custom.action,
            ItemAction::Builtin {
                command: BuiltinCommand::CopyPaths
            }
        );
        assert!(pending_custom.context.native_items.is_empty());
        assert_eq!(custom_bridge.execution_count(), 1);

        // 3. Disabled item, disabled parent descendant, unknown command_id, and dismissal => Dismissed (0 executions).
        for (req_id, bad_outcome) in [
            (
                1003,
                NativePopupOutcome::Activated(MenuActionBinding {
                    id: "native:7777".into(),
                    title: "Disabled Native".into(),
                    command: MenuCommandRef::Native {
                        command_id: 7777,
                        verb: None,
                    },
                    from_quick_bar: false,
                }),
            ),
            (
                1004,
                NativePopupOutcome::Activated(MenuActionBinding {
                    id: "native:7778".into(),
                    title: "Nested Under Disabled".into(),
                    command: MenuCommandRef::Native {
                        command_id: 7778,
                        verb: None,
                    },
                    from_quick_bar: false,
                }),
            ),
            (
                1005,
                NativePopupOutcome::Activated(MenuActionBinding {
                    id: "native:99999".into(),
                    title: "Fabricated".into(),
                    command: MenuCommandRef::Native {
                        command_id: 99999,
                        verb: None,
                    },
                    from_quick_bar: false,
                }),
            ),
            (1006, NativePopupOutcome::Dismissed),
        ] {
            let b = NativeMenuBridge::new(req_id, settings.clone(), ctx.clone(), None);
            let res = b.finish_to_ipc(bad_outcome);
            assert_eq!(res.response, IpcResponse::Dismissed { request_id: req_id });
            assert!(matches!(res.activation, MenuActivation::Dismissed));
            assert!(res.custom_execution.is_none());
            assert_eq!(b.execution_count(), 0);
        }
    }

    #[test]
    fn named_pipe_e2e_bridge_expands_renamed_branch_and_invokes_native() {
        let pipe_name = format!(r"\\.\pipe\arem-b03-bridge-e2e-{}", std::process::id());
        let mut settings = Settings::default();
        settings.core.native_rules = vec![NativeItemRule {
            find: Vec::new(),
            id: "rename-extract".into(),
            enabled: true,
            title: Some("Extract Here".into()),
            verb: None,
            parent_path: Some(vec!["7-Zip".into()]),
            condition: Default::default(),
            operation: NativeOperation::Rename {
                new_title: "解压到当前文件夹".into(),
                new_icon: None,
            },
        }];

        let _server = PipeServer::try_bind(&pipe_name)
            .unwrap()
            .unwrap()
            .serve_with_submenus(move |req, load| {
                let IpcRequest::ShowContextMenu {
                    request_id,
                    context,
                } = req
                else {
                    return IpcResponse::Ack;
                };
                let cancel = PopupCancellation::open(request_id).unwrap();
                assert!(cancel.mark_shown());

                let bridge = NativeMenuBridge::new(request_id, settings.clone(), context, None);
                let session = bridge.session();
                let view = bridge.initial_view().clone();

                let (ready_tx, ready_rx) = mpsc::channel();
                session.set_notifier(Some(Arc::new(move || {
                    let _ = ready_tx.send(());
                })));

                let ui_session = session.clone();
                let outcome = thread::scope(|scope| {
                    let ui = scope.spawn(move || {
                        let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
                        let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
                        let idx = state
                            .visible_items()
                            .iter()
                            .position(|i| {
                                matches!(i, MenuViewItem::SubMenu(s) if s.deferred_index == Some(0))
                            })
                            .expect("7-Zip deferred row");
                        state.set_selection(Some(ActiveSelection::Item(idx)));
                        let StateOutcome::RequestExpand(expand) = state.on_key(MenuKey::Right)
                        else {
                            panic!("expected RequestExpand");
                        };
                        assert!(matches!(
                            ui_session.submit_request(&expand),
                            ExpandDispatch::Pending(_)
                        ));
                        ready_rx
                            .recv_timeout(Duration::from_secs(2))
                            .expect("branch ready notification");
                        let updates = ui_session.take_ready_updates();
                        assert_eq!(updates.len(), 1);
                        assert!(state.apply_deferred_branch(
                            updates[0].generation,
                            updates[0].deferred_index,
                            &updates[0].entries
                        ));
                        assert!(matches!(
                            state.visible_items().first(),
                            Some(MenuViewItem::Action(row)) if row.title == "解压到当前文件夹"
                        ));
                        let binding = state.on_key(MenuKey::Enter).into_binding().unwrap();
                        ui_session.cancel();
                        NativePopupOutcome::Activated(binding)
                    });
                    session
                        .pump_with_loader(load, Duration::from_millis(5), || cancel.is_cancelled());
                    ui.join().unwrap()
                });

                bridge.finish_to_ipc(outcome).response
            })
            .unwrap();

        let mut ctx = MenuContext::sample_file();
        ctx.native_items = vec![NativeMenuItem {
            deferred: true,
            title: "7-Zip".into(),
            raw_title: "7-Zip".into(),
            enabled: true,
            ..Default::default()
        }];
        let req = IpcRequest::ShowContextMenu {
            request_id: 4301,
            context: ctx,
        };
        let mut expand_calls = 0usize;
        let response = PipeClient::request_popup_with_submenus(
            &pipe_name,
            &req,
            500,
            1_500,
            5_000,
            Some(&mut |index| {
                expand_calls += 1;
                assert_eq!(index, 0);
                vec![NativeMenuItem {
                    command_id: 5050,
                    title: "Extract Here".into(),
                    raw_title: "Extract Here".into(),
                    enabled: true,
                    ..Default::default()
                }]
            }),
        )
        .unwrap();

        assert_eq!(expand_calls, 1);
        assert_eq!(
            response,
            IpcResponse::InvokeNative {
                request_id: 4301,
                command_id: 5050,
            }
        );
    }

    #[test]
    fn fast_deferred_root_expands_root_rule_and_dispatches_native_command() {
        let mut settings = sample_settings();
        settings.core.native_rules = vec![NativeItemRule {
            id: "rename-root-open".into(),
            enabled: true,
            verb: None,
            title: Some("Open".into()),
            find: Vec::new(),
            parent_path: None,
            condition: Default::default(),
            operation: NativeOperation::Rename {
                new_title: "Open (root rule)".into(),
                new_icon: None,
            },
        }];
        let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
        ctx.native_items = vec![NativeMenuItem {
            deferred: true,
            command_id: 0,
            title: "System menu".into(),
            enabled: true,
            ..Default::default()
        }];
        ctx.capture = Some(Box::new(arem_core::MenuCaptureStats {
            deferred_root: true,
            ..Default::default()
        }));
        let bridge = NativeMenuBridge::new(8101, settings, ctx, None);
        let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
        let mut state = NativeMenuState::new(
            bridge.initial_view().clone(),
            palette,
            Some((1280.0, 720.0)),
        );
        let initial = bridge.resolved_menu();
        assert_eq!(bridge.initial_view().deferred_submenus(), vec![0]);
        assert!(initial.entries.iter().all(|entry| match entry {
            ResolvedEntry::Action(action) => matches!(action.origin, ResolvedOrigin::Custom { .. }),
            ResolvedEntry::SubMenu(sub) =>
                sub.deferred_index.is_none()
                    || (sub.id == "arem.system-menu" && sub.enabled && sub.children.is_empty()),
            ResolvedEntry::Separator => true,
        }));
        assert!(matches!(
            initial.entries.last(),
            Some(ResolvedEntry::SubMenu(sub)) if sub.id == "arem.system-menu"
        ));
        assert!(
            initial
                .quick_actions
                .iter()
                .all(|q| !q.enabled && q.origin.is_none())
        );
        let premature = MenuActionBinding {
            id: "native:5101".into(),
            title: "Open".into(),
            from_quick_bar: false,
            command: MenuCommandRef::Native {
                command_id: 5101,
                verb: None,
            },
        };
        assert!(matches!(
            resolve_binding_in_menu(&initial, &premature),
            MenuActivation::Dismissed
        ));

        let row = state
            .visible_items()
            .iter()
            .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.id == "arem.system-menu"))
            .expect("System menu row");
        assert_eq!(row + 1, state.visible_items().len());
        assert_eq!(state.on_key(MenuKey::End), StateOutcome::Changed);
        let StateOutcome::RequestExpand(request) = state.on_key(MenuKey::Right) else {
            panic!("expected RequestExpand");
        };
        let session = bridge.session();
        assert!(matches!(
            session.submit_request(&request),
            ExpandDispatch::Pending(_)
        ));
        let fetch = session.take_next_fetch().expect("queued fetch");
        let native = |command_id, title: &str| NativeMenuItem {
            command_id,
            title: title.into(),
            ..Default::default()
        };
        assert_eq!(
            session.deliver_reply(
                fetch.generation,
                fetch.deferred_index,
                vec![native(5101, "Open"), native(5102, "Share")]
            ),
            DeliverOutcome::Applied
        );
        let updates = session.take_ready_updates();
        assert_eq!(updates.len(), 1);
        assert!(state.apply_deferred_branch(
            updates[0].generation,
            updates[0].deferred_index,
            &updates[0].entries
        ));
        assert!(matches!(state.visible_items().first(),
            Some(MenuViewItem::Action(row)) if row.title == "Open (root rule)"));
        let binding = state
            .on_key(MenuKey::Enter)
            .into_binding()
            .expect("expanded binding");
        let result = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding));
        assert_eq!(
            result.response,
            IpcResponse::InvokeNative {
                request_id: 8101,
                command_id: 5101
            }
        );
        assert!(result.custom_execution.is_none() && bridge.execution_count() == 1);
    }

    #[test]
    fn shell_needs_clipboard_skips_native_rules_only_on_empty_deferred_root() {
        let mut settings = sample_settings();
        settings.core.native_rules[0].operation = NativeOperation::Rename {
            new_title: "Open @clipboard".into(),
            new_icon: None,
        };
        assert!(!settings_use_clipboard(&settings, false));
        assert!(settings_use_clipboard(&settings, true));

        let mut empty = MenuContext::sample_file_for(UiLocale::ZhCn);
        empty.native_items = vec![NativeMenuItem {
            deferred: true,
            enabled: true,
            command_id: 0,
            title: "System menu".into(),
            ..Default::default()
        }];
        empty.capture = Some(Box::new(arem_core::MenuCaptureStats {
            deferred_root: true,
            ..Default::default()
        }));
        assert!(!shell_needs_clipboard(
            &settings,
            &empty,
            ShellResolveMode::NativeMenu
        ));
        assert!(shell_needs_clipboard(
            &settings,
            &empty,
            ShellResolveMode::Full
        ));

        let mut expanded = empty.clone();
        expanded.native_items[0].children = vec![NativeMenuItem {
            command_id: 5101,
            ..Default::default()
        }];
        assert!(shell_needs_clipboard(
            &settings,
            &expanded,
            ShellResolveMode::NativeMenu
        ));

        let mut custom_title = settings.clone();
        custom_title.core.items[0].title = "Open @clipboard".into();
        assert!(shell_needs_clipboard(
            &custom_title,
            &empty,
            ShellResolveMode::NativeMenu
        ));
    }

    #[test]
    fn warm_popup_wait_handles_completion_and_receiver_disconnect() {
        let (sender, receiver) = mpsc::channel();
        let mut wait = NativePopupWait::Warm {
            receiver,
            received: None,
        };
        assert!(!wait.is_finished());
        sender.send(Ok(NativePopupOutcome::Dismissed)).unwrap();
        assert!(wait.is_finished());
        assert_eq!(wait.join().unwrap(), NativePopupOutcome::Dismissed);

        let (sender, receiver) = mpsc::channel::<Result<NativePopupOutcome, WinError>>();
        let mut wait = NativePopupWait::Warm {
            receiver,
            received: None,
        };
        drop(sender);
        assert!(wait.is_finished());
        assert!(matches!(wait.join(), Err(WinError::Unavailable(_))));
    }

    #[test]
    fn shown_warm_disconnect_is_terminal_dismissed_without_replay() {
        let settings = trial_settings();
        let context = local_txt_context();
        let bridge = NativeMenuBridge::new(9601, settings, context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9601, Duration::from_secs(30));
        let ticket = Arc::clone(&reply.ticket);
        assert!(ticket.acknowledge());
        assert!(ticket.shown_at().is_some());

        let run = finish_native_trial_popup(
            &bridge,
            &context,
            ticket,
            &AtomicBool::new(false),
            reply,
            receiver,
            Err(WinError::Unavailable("warm native popup host disconnected")),
        );
        match run {
            NativeTrialRun::Completed {
                outcome,
                shown_at,
                build,
            } => {
                assert_eq!(outcome, NativePopupOutcome::Dismissed);
                assert!(shown_at.is_some());
                assert!(build.is_some());
            }
            _ => panic!("a shown menu must never fall back or replay"),
        }
    }

    #[test]
    fn pre_display_warm_disconnect_keeps_fallback_contract() {
        let settings = trial_settings();
        let context = local_txt_context();
        let bridge = NativeMenuBridge::new(9602, settings, context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9602, Duration::from_secs(30));
        let ticket = Arc::clone(&reply.ticket);

        let run = finish_native_trial_popup(
            &bridge,
            &context,
            ticket,
            &AtomicBool::new(false),
            reply,
            receiver,
            Err(WinError::Unavailable("warm native popup host disconnected")),
        );
        match run {
            NativeTrialRun::TryGpuiFallback {
                reason,
                context: returned_context,
                reply,
                receiver: _,
            } => {
                assert_eq!(reason, NativeTrialFallbackReason::WindowInitFailed);
                assert_eq!(returned_context.paths, context.paths);
                assert!(reply.ticket.pending());
            }
            _ => panic!("a disconnected pre-display popup must offer GPUI fallback"),
        }
    }

    #[test]
    fn native_trial_timeout_cancels_and_joins_worker_before_fallback() {
        let settings = trial_settings();
        let context = local_txt_context();
        let mut bridge = NativeMenuBridge::new(9603, settings.clone(), context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9603, Duration::from_millis(40));
        let stopping = AtomicBool::new(false);
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_cancel_worker = Arc::clone(&saw_cancel);
        let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
        let run = run_native_trial_popup(
            &mut bridge,
            &context,
            &settings,
            reply,
            receiver,
            &stopping,
            &mut load,
            Box::new(move |_view, _theme, _cursor, options| {
                let cancel = options.cancel_handle.expect("cancel handle");
                let deadline = std::time::Instant::now() + Duration::from_secs(1);
                while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                saw_cancel_worker.store(cancel.is_cancelled(), Ordering::Release);
                Ok(NativePopupOutcome::Dismissed)
            }),
        );
        assert!(
            saw_cancel.load(Ordering::Acquire),
            "timeout must cancel the popup handle"
        );
        match run {
            NativeTrialRun::FallbackInstant { reason } => {
                assert_eq!(reason, "Arem menu did not appear in time");
            }
            _ => panic!("a timed-out pre-display popup must not fall back to GPUI"),
        }
    }

    #[test]
    fn native_trial_stop_cancels_and_joins_as_terminal_dismissal() {
        let settings = trial_settings();
        let context = local_txt_context();
        let mut bridge = NativeMenuBridge::new(9604, settings.clone(), context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9604, Duration::from_secs(30));
        let stopping = AtomicBool::new(true);
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_cancel_worker = Arc::clone(&saw_cancel);
        let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
        let run = run_native_trial_popup(
            &mut bridge,
            &context,
            &settings,
            reply,
            receiver,
            &stopping,
            &mut load,
            Box::new(move |_view, _theme, _cursor, options| {
                let cancel = options.cancel_handle.expect("cancel handle");
                let deadline = std::time::Instant::now() + Duration::from_secs(1);
                while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                saw_cancel_worker.store(cancel.is_cancelled(), Ordering::Release);
                Ok(NativePopupOutcome::Dismissed)
            }),
        );
        assert!(
            saw_cancel.load(Ordering::Acquire),
            "stopping must cancel the popup handle"
        );
        match run {
            NativeTrialRun::Completed {
                outcome,
                shown_at,
                build,
            } => {
                assert_eq!(outcome, NativePopupOutcome::Dismissed);
                assert!(shown_at.is_none());
                assert!(build.is_none());
            }
            _ => panic!("a stopped pre-display popup must be terminal"),
        }
    }

    #[test]
    fn native_trial_post_show_panic_is_terminal_without_replay() {
        let settings = trial_settings();
        let context = local_txt_context();
        let mut bridge = NativeMenuBridge::new(9605, settings.clone(), context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9605, Duration::from_secs(30));
        let stopping = AtomicBool::new(false);
        let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
        let run = run_native_trial_popup(
            &mut bridge,
            &context,
            &settings,
            reply,
            receiver,
            &stopping,
            &mut load,
            Box::new(
                |_view, _theme, _cursor, mut options| -> Result<NativePopupOutcome, WinError> {
                    assert!((options.can_show.take().expect("can_show"))());
                    assert!((options.on_shown.take().expect("on_shown"))());
                    panic!("injected post-show panic");
                },
            ),
        );
        match run {
            NativeTrialRun::Completed {
                outcome,
                shown_at,
                build,
            } => {
                assert_eq!(outcome, NativePopupOutcome::Dismissed);
                assert!(shown_at.is_some());
                assert!(build.is_some());
            }
            _ => panic!("a shown menu must never fall back or replay after panic"),
        }
    }

    #[test]
    fn default_native_popup_launch_always_prefers_the_warm_host() {
        assert!(matches!(
            default_native_popup_launch(),
            TrialPopupLaunch::Warm { .. }
        ));
    }

    #[test]
    fn warm_enqueue_failure_falls_back_to_the_executor_thread_without_replay() {
        let settings = trial_settings();
        let context = local_txt_context();
        let mut bridge = NativeMenuBridge::new(9701, settings.clone(), context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9701, Duration::from_secs(30));
        let stopping = AtomicBool::new(false);
        let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
        let executed = Arc::new(AtomicBool::new(false));
        let worker_executed = Arc::clone(&executed);
        let run = run_native_trial_popup_with(
            &mut bridge,
            &context,
            &settings,
            reply,
            receiver,
            &stopping,
            &mut load,
            TrialPopupLaunch::Warm {
                enqueue: Box::new(|view, theme, _cursor, options| {
                    assert!(!view.items.is_empty());
                    Err(Box::new((view, theme, options)))
                }),
                fallback: Box::new(move |view, _theme, _cursor, mut options| {
                    assert!(view.find_by_action_id("open-studio").is_some());
                    assert!((options.can_show.take().expect("can_show"))());
                    assert!((options.on_shown.take().expect("on_shown"))());
                    worker_executed.store(true, Ordering::Release);
                    Ok(NativePopupOutcome::Dismissed)
                }),
            },
        );
        assert!(executed.load(Ordering::Acquire));
        match run {
            NativeTrialRun::Completed {
                outcome,
                shown_at,
                build,
            } => {
                assert_eq!(outcome, NativePopupOutcome::Dismissed);
                assert!(shown_at.is_some());
                assert!(build.is_some());
            }
            _ => panic!("the fallback executor must complete the popup"),
        }
    }

    #[test]
    fn warm_popup_path_keeps_the_lazy_submenu_pump() {
        let settings = sample_settings();
        let mut context = local_txt_context();
        context.native_items = vec![NativeMenuItem {
            deferred: true,
            title: "7-Zip".into(),
            raw_title: "7-Zip".into(),
            enabled: true,
            ..Default::default()
        }];
        let mut bridge = NativeMenuBridge::new(9702, settings.clone(), context.clone(), None);
        let session = bridge.session();
        let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
        let mut state = NativeMenuState::new(
            bridge.initial_view().clone(),
            palette,
            Some((1280.0, 720.0)),
        );
        let deferred_index = state
            .visible_items()
            .iter()
            .position(
                |item| matches!(item, MenuViewItem::SubMenu(sub) if sub.deferred_index == Some(0)),
            )
            .expect("deferred submenu row");
        state.set_selection(Some(ActiveSelection::Item(deferred_index)));
        let StateOutcome::RequestExpand(request) = state.on_key(MenuKey::Right) else {
            panic!("expected RequestExpand");
        };
        assert!(matches!(
            session.submit_request(&request),
            ExpandDispatch::Pending(_)
        ));

        let (reply, receiver) = PopupReply::with_timeout(9702, Duration::from_secs(30));
        let stopping = AtomicBool::new(false);
        let loaded = Arc::new(AtomicBool::new(false));
        let load_loaded = Arc::clone(&loaded);
        let worker_loaded = Arc::clone(&loaded);
        let mut load = |index: usize| -> Vec<NativeMenuItem> {
            assert_eq!(index, 0);
            load_loaded.store(true, Ordering::Release);
            vec![NativeMenuItem {
                command_id: 9123,
                title: "Lazy Child".into(),
                raw_title: "Lazy Child".into(),
                enabled: true,
                ..Default::default()
            }]
        };
        let run = run_native_trial_popup_with(
            &mut bridge,
            &context,
            &settings,
            reply,
            receiver,
            &stopping,
            &mut load,
            TrialPopupLaunch::Warm {
                enqueue: Box::new(move |_view, _theme, _cursor, mut options| {
                    assert!((options.can_show.take().expect("can_show"))());
                    assert!((options.on_shown.take().expect("on_shown"))());
                    let (sender, receiver) = mpsc::channel();
                    thread::spawn(move || {
                        let deadline = std::time::Instant::now() + Duration::from_secs(5);
                        while !worker_loaded.load(Ordering::Acquire)
                            && std::time::Instant::now() < deadline
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        let _ = sender.send(Ok(NativePopupOutcome::Dismissed));
                    });
                    Ok(receiver)
                }),
                fallback: Box::new(|_, _, _, _| {
                    panic!("fallback must not run after warm enqueue succeeds")
                }),
            },
        );
        assert!(
            loaded.load(Ordering::Acquire),
            "the warm path must pump lazy branches through the loader"
        );
        assert!(matches!(
            run,
            NativeTrialRun::Completed {
                outcome: NativePopupOutcome::Dismissed,
                ..
            }
        ));
    }

    #[test]
    fn warm_popup_path_cancels_on_timeout_without_gpui_fallback() {
        let settings = trial_settings();
        let context = local_txt_context();
        let mut bridge = NativeMenuBridge::new(9703, settings.clone(), context.clone(), None);
        let (reply, receiver) = PopupReply::with_timeout(9703, Duration::from_millis(40));
        let stopping = AtomicBool::new(false);
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let worker_saw_cancel = Arc::clone(&saw_cancel);
        let mut load = |_index: usize| -> Vec<NativeMenuItem> { Vec::new() };
        let run = run_native_trial_popup_with(
            &mut bridge,
            &context,
            &settings,
            reply,
            receiver,
            &stopping,
            &mut load,
            TrialPopupLaunch::Warm {
                enqueue: Box::new(move |_view, _theme, _cursor, options| {
                    let cancel = options.cancel_handle.expect("cancel handle");
                    let (sender, receiver) = mpsc::channel();
                    thread::spawn(move || {
                        let deadline = std::time::Instant::now() + Duration::from_secs(1);
                        while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                            thread::sleep(Duration::from_millis(5));
                        }
                        worker_saw_cancel.store(cancel.is_cancelled(), Ordering::Release);
                        let _ = sender.send(Ok(NativePopupOutcome::Dismissed));
                    });
                    Ok(receiver)
                }),
                fallback: Box::new(|_, _, _, _| {
                    panic!("a timed-out warm popup must not fall back to GPUI")
                }),
            },
        );
        assert!(
            saw_cancel.load(Ordering::Acquire),
            "timeout must cancel the warm popup handle"
        );
        match run {
            NativeTrialRun::FallbackInstant { reason } => {
                assert_eq!(reason, "Arem menu did not appear in time");
            }
            _ => panic!("a timed-out pre-display popup must not fall back to GPUI"),
        }
    }
}
