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
    NativeBranchSession, NativeDispatchGuard, NativeIconPack, NativeMenuPalette,
    NativePaletteOverrides, NativePopupCancelHandle, NativePopupOptions, NativePopupOutcome,
    NativePopupWindow, NativeRendererFallbackReason, NativeRendererSupport, Win32FocusRestorer,
    native_renderer_support, native_renderer_support_with,
};
use arem_win::pipe::BranchLoader;

use crate::diagnostics::BuildTime;
use crate::settings::{IconVariant, Settings};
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
    if settings
        .appearance
        .opacity
        .is_some_and(|opacity| opacity < 0.999)
    {
        return Err(NativeTrialFallbackReason::UnsupportedTheme);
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
    if context.virtual_context.is_some()
        || context.paths.len() != 1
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
/// multi-selection, plus virtual folder contexts and lexically validated UNC
/// network paths. Blank folder and desktop captures carry no selected path, so
/// locality is proven by the owning folder instead.
fn enabled_scene_eligible(context: &MenuContext) -> bool {
    if context
        .targets
        .iter()
        .any(|target| matches!(target, TargetKind::Taskbar))
    {
        return false;
    }
    if context.virtual_context.is_some() {
        return true;
    }
    if context.targets.is_empty()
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
                .is_some_and(is_enabled_scene_path);
    }
    // Every selected path must be a local drive path or a well-formed UNC
    // share path. Device namespaces, relative and malformed paths keep GPUI.
    context.paths.iter().all(|path| is_enabled_scene_path(path))
}

fn is_enabled_scene_path(path: &str) -> bool {
    if is_local_drive_path(path) {
        return true;
    }
    if path.contains('\0') {
        return false;
    }
    let Some(root) = arem_core::eval::unc_root(path) else {
        return false;
    };
    // Reject traversal segments, alternate data streams, and malformed tails
    // without ever touching the network.
    let Some(tail) = path.get(root.len()..) else {
        return false;
    };
    if tail.is_empty() {
        return true;
    }
    let Some(rest) = tail.strip_prefix(['\\', '/']) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let rest = rest.strip_suffix(['\\', '/']).unwrap_or(rest);
    !rest.is_empty()
        && rest
            .split(['\\', '/'])
            .all(|part| !part.is_empty() && !matches!(part, "." | "..") && !part.contains(':'))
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
/// accessibility, opacity, and scene gates still apply, and a rejection is forwarded
/// to the compatibility renderer after the root context has been recorded.
pub fn check_runtime_native_trial_eligibility(
    settings: &Settings,
    context: &MenuContext,
    _inspector_armed: bool,
) -> Result<(), NativeTrialFallbackReason> {
    check_native_trial_eligibility(settings, context, false)
}

/// Taskbar menus have no selection and no Explorer lazy branches, so the
/// local-file scene gate does not apply. Theme, accessibility, opacity, and
/// renderer-mode gates still decide whether Win32 can render the menu.
pub fn native_taskbar_eligible(settings: &Settings) -> bool {
    settings.core.behavior.native_renderer != NativeRendererMode::Off
        && matches!(
            native_renderer_support(&settings.core.theme),
            NativeRendererSupport::Supported { .. }
        )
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

/// Resolves the active local icon pack configuration for Win32 native rendering.
///
/// Dark/light selection mirrors GPUI's `ParsedTheme::dark_icons`, and the icon
/// size is clamped to the 12..=20 range used by both renderers.
pub fn native_icon_pack_config(settings: &Settings) -> NativeIconPack {
    let appearance = &settings.appearance;
    let dark = match appearance.icon_variant {
        IconVariant::Auto => NativeMenuPalette::from_theme(&settings.core.theme).is_dark,
        IconVariant::Dark => true,
        IconVariant::Light => false,
    };
    NativeIconPack {
        name: appearance.icon_pack.trim().to_owned(),
        dark,
        icon_size: appearance.icon_size.clamp(12, 20),
    }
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
    icon_pack: NativeIconPack,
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
        let icon_pack = native_icon_pack_config(&settings);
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
            icon_pack,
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

    /// Active local icon pack configuration captured from the bridge's settings.
    pub fn icon_pack_config(&self) -> &NativeIconPack {
        &self.icon_pack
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
    let icon_pack = native_icon_pack_config(settings);
    let palette_overrides = NativePaletteOverrides {
        item_height: Some(settings.appearance.effective_item_height()),
        max_width: Some(settings.appearance.menu_max_width),
        icon_size: Some(f32::from(icon_pack.icon_size)),
        row_gap: Some(settings.appearance.effective_row_gap()),
    };
    let can_show_ticket = Arc::clone(&ticket);
    let on_shown_ticket = Arc::clone(&ticket);
    let options = NativePopupOptions {
        session: Some(session.clone()),
        restorer: Box::new(Win32FocusRestorer::new()),
        cancel_handle: Some(cancel_handle.clone()),
        palette_overrides,
        icon_pack,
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
#[path = "native_bridge_tests.rs"]
mod tests;
