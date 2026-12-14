//! Bridge between `arem_win::native_menu` and `arem-app`'s rule resolution, IPC responses,
//! inspection recording, and custom action execution (B-03/B-04 live opt-in wiring).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use arem_core::eval::Evaluation;
use arem_core::{
    ExecutionOutcome, IpcResponse, ItemAction, MenuActionBinding, MenuCommandRef, MenuContext,
    MenuEngine, MenuItemRule, MenuView, NativeOperation, NativeRendererMode, ResolvedAction,
    ResolvedEntry, ResolvedMenu, ResolvedOrigin, ResolvedSubMenu, RuleKind, TargetKind,
    ThemeConfig,
};
use arem_win::WinError;
use arem_win::native_menu::{
    NativeBranchSession, NativeDispatchGuard, NativePaletteOverrides, NativePopupCancelHandle,
    NativePopupOptions, NativePopupOutcome, NativePopupWindow, NativeRendererFallbackReason,
    NativeRendererSupport, Win32FocusRestorer, native_renderer_support_with,
};
use arem_win::pipe::BranchLoader;

use crate::diagnostics::BuildTime;
use crate::inspection::Ticket;
use crate::menu_view::MenuActivation;
use crate::popup::PopupReply;
use crate::settings::Settings;

struct BridgeState {
    context: MenuContext,
    resolved: ResolvedMenu,
    inspection_dirty: bool,
}

/// Custom action ready to execute via `arem_win::execute_action_windows` or `dispatch_action`.
#[derive(Clone, Debug)]
pub(crate) struct PendingCustomAction {
    pub rule_id: String,
    pub action: ItemAction,
    pub context: MenuContext,
}

/// Single-shot completion result produced by [`NativeMenuBridge::finish_to_ipc`].
pub(crate) struct NativeBridgeResult {
    pub response: IpcResponse,
    pub activation: MenuActivation,
    pub custom_execution: Option<PendingCustomAction>,
}

/// Stable, path-free reason codes for leaving the Win32 trial before display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeTrialFallbackReason {
    InspectorArmed,
    ScreenReader,
    IconPack,
    UnsupportedTheme,
    UnsupportedScene,
    EmptyMenu,
    WindowInitFailed,
}

impl NativeTrialFallbackReason {
    pub(crate) const fn code(self) -> &'static str {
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
pub(crate) type NativePopupExecutor = Box<
    dyn FnOnce(
            MenuView,
            ThemeConfig,
            (i32, i32),
            NativePopupOptions,
        ) -> Result<NativePopupOutcome, WinError>
        + Send,
>;

pub(crate) fn default_native_popup_executor() -> NativePopupExecutor {
    Box::new(|view, theme, cursor, options| {
        NativePopupWindow::show_with_options(view, &theme, cursor, options)
    })
}

/// Result of one native trial attempt. A displayed menu can never become a GPUI
/// fallback, even when the window later reports an error on shutdown.
pub(crate) enum NativeTrialRun {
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
pub(crate) fn evaluate_native_trial_eligibility(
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

    if context.virtual_context.is_some() || context.paths.len() != 1 {
        return Err(NativeTrialFallbackReason::UnsupportedScene);
    }
    if context.targets.iter().any(|target| {
        matches!(
            target,
            TargetKind::Taskbar
                | TargetKind::Multiple
                | TargetKind::Background
                | TargetKind::Desktop
                | TargetKind::Drive
        )
    }) {
        return Err(NativeTrialFallbackReason::UnsupportedScene);
    }
    let path = &context.paths[0];
    if !is_local_drive_path(path) {
        return Err(NativeTrialFallbackReason::UnsupportedScene);
    }
    let file = context.targets.contains(&TargetKind::File);
    let directory = context.targets.contains(&TargetKind::Directory);
    if file && !directory && has_txt_extension(path) {
        return Ok(());
    }
    if directory && !file {
        return Ok(());
    }
    Err(NativeTrialFallbackReason::UnsupportedScene)
}

/// Live wrapper querying screen-reader and high-contrast system settings.
pub(crate) fn check_native_trial_eligibility(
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

/// Configuration-only gate used by `Ping` to avoid prestarting GPUI at all.
pub(crate) fn native_trial_config_eligible(settings: &Settings, inspector_armed: bool) -> bool {
    native_trial_config_eligible_with(
        settings,
        inspector_armed,
        arem_win::native_menu::is_screen_reader_active(),
        arem_win::native_menu::is_system_high_contrast(),
    )
}

/// Deterministic variant of [`native_trial_config_eligible`] for unit tests.
pub(crate) fn native_trial_config_eligible_with(
    settings: &Settings,
    inspector_armed: bool,
    screen_reader_active: bool,
    high_contrast_active: bool,
) -> bool {
    settings.core.behavior.native_renderer == NativeRendererMode::TrialLocalFiles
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

fn is_local_drive_path(path: &str) -> bool {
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
/// `NativeBranchSession`, one-shot `inspection::Ticket`, and single-shot command dispatch.
pub(crate) struct NativeMenuBridge {
    request_id: u64,
    state: Arc<Mutex<BridgeState>>,
    session: NativeBranchSession,
    dispatch_guard: NativeDispatchGuard,
    ticket: Option<Ticket>,
    initial_view: MenuView,
}

impl NativeMenuBridge {
    /// Builds a bridge from a live Explorer `MenuContext` and current `Settings` using the exact
    /// same shell resolution pipeline as GPUI's `MenuModel::from_shell`.
    pub(crate) fn new(
        request_id: u64,
        settings: Settings,
        context: MenuContext,
        ticket: Option<Ticket>,
    ) -> Self {
        let initial_resolved = resolve_shell_menu(&settings, &context);
        let initial_view = MenuView::from_resolved(&initial_resolved);
        let state = Arc::new(Mutex::new(BridgeState {
            context,
            resolved: initial_resolved,
            inspection_dirty: false,
        }));

        let resolver_state = Arc::clone(&state);
        let resolver_settings = settings;
        let session = NativeBranchSession::new(move |deferred_index, raw_items| {
            let mut guard = resolver_state.lock().unwrap_or_else(|err| err.into_inner());
            let Some(slot) = guard.context.native_items.get_mut(deferred_index) else {
                return Vec::new();
            };
            if !slot.deferred || !slot.enabled {
                return Vec::new();
            }
            // Keep `slot.deferred = true` and root placement untouched so `MenuEngine::resolve`
            // preserves original `parent_path` and `NativeItemRule` (`Rename`/`MoveToSubmenu`)
            // semantics identically to GPUI's `Branches::merge`.
            slot.children = raw_items;
            guard.inspection_dirty = true;
            let resolved = resolve_shell_menu(&resolver_settings, &guard.context);
            let branch =
                find_deferred_children(&resolved.entries, deferred_index).unwrap_or_default();
            guard.resolved = resolved;
            branch
        });

        Self {
            request_id,
            state,
            session,
            dispatch_guard: NativeDispatchGuard::new(),
            ticket,
            initial_view,
        }
    }

    /// Initial renderer-agnostic [`MenuView`] passed into `NativePopupWindow::show_with_session`.
    pub(crate) fn initial_view(&self) -> &MenuView {
        &self.initial_view
    }

    /// Cloned async submenu session handle passed to both `NativePopupWindow` and the pipe pump.
    pub(crate) fn session(&self) -> NativeBranchSession {
        self.session.clone()
    }

    /// Whether the initially resolved menu has no visible rows or enabled quick actions.
    pub(crate) fn is_empty(&self) -> bool {
        let guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        guard.resolved.entries.is_empty()
            && !guard
                .resolved
                .quick_actions
                .iter()
                .any(|action| action.enabled)
    }

    /// Snapshot of the latest active [`ResolvedMenu`], including all merged deferred branches.
    pub(crate) fn resolved_menu(&self) -> ResolvedMenu {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .resolved
            .clone()
    }

    /// Snapshot of the latest [`MenuContext`] with all merged deferred branch items.
    pub(crate) fn context_snapshot(&self) -> MenuContext {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .context
            .clone()
    }

    /// Number of accepted command executions (strictly `0` or `1`).
    #[cfg(test)]
    pub(crate) fn execution_count(&self) -> usize {
        self.dispatch_guard.execution_count()
    }

    /// Refreshes an active one-shot Studio inspection capture with newly loaded branches.
    ///
    /// Must be called on the UI thread that owns `Ticket` (safe to call repeatedly; no-op when
    /// no new branch has loaded or after the inspection recording finishes).
    pub(crate) fn sync_inspection(&self) {
        let Some(ticket) = &self.ticket else {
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
        ticket.refresh(&snapshot);
    }

    /// Resolves a [`NativePopupOutcome`] into a validated single-shot [`MenuActivation`].
    ///
    /// - Cancels the submenu session immediately so zero further `Expand` frames can be sent.
    /// - Refreshes any active one-shot `inspection::Ticket`.
    /// - Validates every binding against the active [`ResolvedMenu`]; disabled, missing, or
    ///   disabled-parent items ALWAYS resolve to [`MenuActivation::Dismissed`] (zero execution).
    /// - Enforces strictly at-most-once activation across repeated calls.
    pub(crate) fn resolve_outcome(&self, outcome: NativePopupOutcome) -> MenuActivation {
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
    pub(crate) fn finish_to_ipc(&self, outcome: NativePopupOutcome) -> NativeBridgeResult {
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
    pub(crate) fn execute_custom_windows(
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

/// Runs one native Win32 popup and pumps lazy Explorer branches on the calling
/// pipe thread until the popup closes or the shared request deadline expires.
///
/// The executor is injectable so integration tests can exercise timeout,
/// initialization failure, and post-show terminal paths without real windows.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_native_trial_popup(
    bridge: &NativeMenuBridge,
    context: &MenuContext,
    settings: &Settings,
    build_start: Instant,
    build_end: Instant,
    reply: PopupReply,
    receiver: mpsc::Receiver<IpcResponse>,
    stopping: &AtomicBool,
    load: &mut BranchLoader<'_>,
    executor: NativePopupExecutor,
) -> NativeTrialRun {
    let ticket = Arc::clone(&reply.ticket);
    let cancel_handle = NativePopupCancelHandle::new();
    let session = bridge.session();
    let view = bridge.initial_view().clone();
    let theme = settings.core.theme.clone();
    let cursor = (context.cursor_x, context.cursor_y);
    let palette_overrides = NativePaletteOverrides {
        item_height: Some(settings.appearance.item_height),
        max_width: Some(settings.appearance.menu_max_width),
        icon_size: Some(f32::from(settings.appearance.icon_size)),
    };
    let can_show_ticket = Arc::clone(&ticket);
    let on_shown_ticket = Arc::clone(&ticket);
    let options = NativePopupOptions {
        session: Some(session.clone()),
        restorer: Box::new(Win32FocusRestorer::new()),
        cancel_handle: Some(cancel_handle.clone()),
        palette_overrides,
        can_show: Some(Box::new(move || can_show_ticket.pending())),
        on_shown: Some(Box::new(move || on_shown_ticket.acknowledge())),
        offscreen: false,
    };

    let popup = match std::thread::Builder::new()
        .name("arem-native-popup".into())
        .spawn(move || executor(view, theme, cursor, options))
    {
        Ok(popup) => popup,
        Err(_) => {
            return if ticket.pending() && !stopping.load(Ordering::Acquire) {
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
            };
        }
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
    if let Some(shown_at) = ticket.shown_at() {
        let outcome = match joined {
            Ok(Ok(outcome)) => outcome,
            _ => NativePopupOutcome::Dismissed,
        };
        let cold = !NATIVE_TRIAL_DISPLAYED.swap(true, Ordering::AcqRel);
        return NativeTrialRun::Completed {
            outcome,
            shown_at: Some(shown_at),
            build: Some(BuildTime {
                start: build_start,
                end: build_end,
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

/// Resolves `Settings` + `MenuContext` through the exact same pipeline as `MenuModel::from_shell`
/// (`Settings::expanded`, taskbar scoping, on-demand `@clipboard`, `MenuEngine::resolve_with`,
/// `folders::populate`, and `notepad::resolve_editor`).
pub(crate) fn resolve_shell_menu(settings: &Settings, context: &MenuContext) -> ResolvedMenu {
    let expanded = settings.expanded();
    let settings = expanded.as_ref();
    let scoped;
    let settings = if context.targets == [TargetKind::Taskbar] {
        scoped = crate::taskbar::for_taskbar(settings);
        &scoped
    } else {
        settings
    };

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

    let uses_clipboard = clipboard_in_rules(&settings.core.items)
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
        || settings
            .core
            .native_rules
            .iter()
            .any(|rule| match &rule.operation {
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
            });
    let clipboard = uses_clipboard.then(arem_win::get_clipboard_text).flatten();
    let evaluation = Evaluation::new(context);
    let mut menu = MenuEngine::resolve_with(&settings.core, &evaluation, clipboard.as_deref());
    let mut custom_submenus = BTreeSet::new();
    collect_submenus(&settings.core.items, &mut custom_submenus);
    crate::folders::populate(&mut menu.entries, settings, &mut custom_submenus);
    crate::notepad::resolve_editor(context, &mut menu);
    menu
}

/// Locates the resolved children of the deferred root submenu `deferred_index` anywhere in
/// `entries` (including when wrapped inside a synthetic `MoveToSubmenu` group).
pub(crate) fn find_deferred_children(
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
pub(crate) fn resolve_binding_in_menu(
    menu: &ResolvedMenu,
    binding: &MenuActionBinding,
) -> MenuActivation {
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
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use arem_core::{
        BackdropStyle, BuiltinCommand, IpcRequest, IpcResponse, ItemAction, MenuActionBinding,
        MenuCommandRef, MenuContext, MenuViewItem, NativeItemRule, NativeMenuItem, NativeOperation,
        ResolvedEntry, TargetKind, ThemeConfig, UiLocale, VirtualContext, VirtualFolder,
        default_nilesoft_config_for,
    };
    use arem_win::native_menu::{
        ActiveSelection, DeliverOutcome, ExpandDispatch, MenuKey, NativeMenuPalette,
        NativeMenuState, NativePopupOutcome, StateOutcome,
    };
    use arem_win::pipe::{PipeClient, PipeServer, PopupCancellation};

    use super::*;
    use crate::branches::{Branches, collect};
    use crate::inspection::Recorder;
    use crate::menu_view::MenuModel;
    use crate::popup::PopupReply;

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
        let bridge = NativeMenuBridge::new(1001, settings.clone(), ctx.clone(), None);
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
    fn lazy_branch_rules_and_inspection_capture_match_gpui_branches_parity() {
        let mut settings = Settings::default();
        settings.core.native_rules = vec![
            NativeItemRule {
                find: Vec::new(),
                id: "group".into(),
                enabled: true,
                title: Some("Tools".into()),
                verb: None,
                parent_path: Some(vec![]),
                condition: Default::default(),
                operation: NativeOperation::MoveToSubmenu {
                    submenu_title: "Extras".into(),
                    submenu_icon: None,
                },
            },
            NativeItemRule {
                find: Vec::new(),
                id: "rename-child".into(),
                enabled: true,
                title: Some("Test entry".into()),
                verb: None,
                parent_path: Some(vec!["Tools".into()]),
                condition: Default::default(),
                operation: NativeOperation::Rename {
                    new_title: "Renamed child".into(),
                    new_icon: None,
                },
            },
        ];
        let mut ctx = MenuContext::sample_file();
        ctx.native_items = vec![NativeMenuItem {
            title: "Tools".into(),
            deferred: true,
            ..Default::default()
        }];
        let raw_reply = vec![NativeMenuItem {
            title: "Test entry".into(),
            command_id: 42,
            ..Default::default()
        }];

        // Reference GPUI `Branches` resolution.
        let (send, receive) = mpsc::channel();
        let gpui_root = MenuModel::from_shell(&settings, &ctx);
        let gpui_branches = Branches::new(settings.clone(), ctx.clone(), send, None);
        let mut indices = Vec::new();
        for entry in &gpui_root.menu.entries {
            if let ResolvedEntry::SubMenu(sub) = entry {
                collect(sub, &mut indices);
            }
        }
        assert_eq!(indices, [0]);
        assert!(gpui_branches.plan(indices));
        let (_, pending) = gpui_branches.next().unwrap();
        receive
            .recv()
            .unwrap()
            .reply
            .try_send(raw_reply.clone())
            .unwrap();
        assert!(gpui_branches.merge(0, pending.try_recv().unwrap()));
        let gpui_merged = gpui_branches.resolve_changes().unwrap();

        // Native bridge resolution + one-shot inspection capture.
        let recorder = Recorder::default();
        let (reply, _rx) = PopupReply::new(922);
        let request = Arc::downgrade(&reply.ticket);
        let capture = recorder.arm();
        let capture_ticket = recorder.begin(request.clone(), &ctx);

        let bridge = NativeMenuBridge::new(922, settings, ctx, capture_ticket);
        let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
        let mut state = NativeMenuState::new(
            bridge.initial_view().clone(),
            palette,
            Some((1280.0, 720.0)),
        );

        // Navigate Extras -> Tools (deferred_index == Some(0)).
        let extras_idx = state
            .visible_items()
            .iter()
            .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.title == "Extras"))
            .expect("Extras group");
        state.set_selection(Some(ActiveSelection::Item(extras_idx)));
        assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);

        let tools_idx = state
            .visible_items()
            .iter()
            .position(
                |item| matches!(item, MenuViewItem::SubMenu(s) if s.deferred_index == Some(0)),
            )
            .expect("Tools deferred submenu inside Extras");
        state.set_selection(Some(ActiveSelection::Item(tools_idx)));
        let StateOutcome::RequestExpand(req) = state.on_key(MenuKey::Right) else {
            panic!("expected RequestExpand for Tools");
        };

        let session = bridge.session();
        assert!(matches!(
            session.submit_request(&req),
            ExpandDispatch::Pending(_)
        ));
        let fetch = session.take_next_fetch().unwrap();
        assert_eq!(
            session.deliver_reply(fetch.generation, fetch.deferred_index, raw_reply),
            DeliverOutcome::Applied
        );
        bridge.sync_inspection();
        let updates = session.take_ready_updates();
        assert!(state.apply_deferred_branch(
            updates[0].generation,
            updates[0].deferred_index,
            &updates[0].entries
        ));

        // ResolvedMenu matches GPUI `Branches` identically!
        assert_eq!(bridge.resolved_menu(), gpui_merged.menu);

        // Searching "renamed child" inside NativeMenuState finds the renamed child with breadcrumb ["Extras", "Tools"]!
        assert!(state.push_str("renamed child"));
        assert_eq!(state.visible_items().len(), 1);
        assert_eq!(
            state.filtered_breadcrumb(0),
            Some(&["Extras".to_owned(), "Tools".to_owned()][..])
        );
        let binding = state.on_key(MenuKey::Enter).into_binding().unwrap();
        let res = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding));
        assert_eq!(
            res.response,
            IpcResponse::InvokeNative {
                request_id: 922,
                command_id: 42,
            }
        );

        // One-shot inspection capture captured the expanded branch cleanly!
        assert!(recorder.finish(&request));
        let recorded = capture.take().expect("inspection snapshot");
        assert_eq!(recorded.native_items[0].children[0].title, "Test entry");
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
}
