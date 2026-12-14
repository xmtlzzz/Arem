//! GPUI-free async lazy-submenu session, single-shot dispatch guard, and Rename focus restoration.
//!
//! Coordinates non-blocking Explorer `IpcResponse::Expand` requests with strict request-generation
//! invalidation, cancellation on close/dismiss, per-session branch caching, at-most-once action
//! dispatch, and synchronous foreground restoration for inline Rename edits.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use arem_core::{MenuActionBinding, MenuCommandRef, NativeMenuItem, ResolvedEntry};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT,
    SendMessageTimeoutW, SetForegroundWindow, WM_NULL,
};

use crate::pipe::BranchLoader;
use crate::window::hide_window;

use super::state::{DeferredExpandRequest, StateOutcome};

/// Resolves raw Explorer `SubmenuReply` items for `deferred_index` into projected menu entries.
pub type BranchResolver =
    Box<dyn Fn(usize, Vec<NativeMenuItem>) -> Vec<ResolvedEntry> + Send + Sync>;

/// Notification invoked when a resolved branch update is queued for the UI thread.
pub type ReadyNotifier = Arc<dyn Fn() + Send + Sync>;

/// One generation-tagged lazy submenu fetch request destined for Explorer's named pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeBranchFetch {
    pub generation: u64,
    pub deferred_index: usize,
}

/// One resolved deferred branch ready to be applied to [`super::NativeMenuState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedBranchUpdate {
    pub generation: u64,
    pub deferred_index: usize,
    pub entries: Vec<ResolvedEntry>,
}

/// Immediate result of submitting a deferred submenu expansion to [`NativeBranchSession`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpandDispatch {
    /// Queued for asynchronous Explorer pipe fetch.
    Pending(NativeBranchFetch),
    /// Served directly from the session cache with zero pipe traffic.
    Cached(ResolvedBranchUpdate),
    /// Ignored because the session is already cancelled/closed.
    Cancelled,
}

/// Result of delivering a raw Explorer `SubmenuReply` into [`NativeBranchSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliverOutcome {
    /// Matched the active request generation, resolved, cached, and queued for UI delivery.
    Applied,
    /// Rejected because a newer request superseded it or the branch was abandoned.
    Stale {
        expected_generation: u64,
        got_generation: u64,
    },
    /// Rejected because the popup session was already cancelled/closed.
    Cancelled,
}

/// Diagnostic counters tracked by [`NativeBranchSession`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BranchSessionStats {
    pub requests_submitted: usize,
    pub cache_hits: usize,
    pub pipe_fetches: usize,
    pub applied: usize,
    pub stale_dropped: usize,
    pub cancelled_dropped: usize,
}

impl BranchSessionStats {
    /// Total rejected replies/fetches across both generation staleness and cancellation.
    pub fn total_dropped(self) -> usize {
        self.stale_dropped + self.cancelled_dropped
    }
}

#[derive(Default)]
struct SessionState {
    last_state_generation: u64,
    active_request: Option<NativeBranchFetch>,
    queued_fetch: Option<NativeBranchFetch>,
    resolved_cache: HashMap<usize, Vec<ResolvedEntry>>,
    ready_updates: VecDeque<ResolvedBranchUpdate>,
    stats: BranchSessionStats,
    notifier: Option<ReadyNotifier>,
}

struct SessionInner {
    cancelled: Arc<AtomicBool>,
    generation: AtomicU64,
    state: Mutex<SessionState>,
    wake: Condvar,
    resolver: BranchResolver,
}

/// Thread-safe, GPUI-free coordinator for lazy Win32 submenu expansion with generation tracking,
/// session-scoped caching, and immediate cancellation on menu close/dismiss.
#[derive(Clone)]
pub struct NativeBranchSession {
    inner: Arc<SessionInner>,
}

impl std::fmt::Debug for NativeBranchSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeBranchSession")
            .field("cancelled", &self.is_cancelled())
            .field("generation", &self.current_generation())
            .field("stats", &self.stats())
            .finish()
    }
}

impl NativeBranchSession {
    /// Creates a new lazy submenu session backed by `resolver`.
    pub fn new(
        resolver: impl Fn(usize, Vec<NativeMenuItem>) -> Vec<ResolvedEntry> + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(SessionInner {
                cancelled: Arc::new(AtomicBool::new(false)),
                generation: AtomicU64::new(0),
                state: Mutex::new(SessionState::default()),
                wake: Condvar::new(),
                resolver: Box::new(resolver),
            }),
        }
    }

    /// Returns the shared cancellation signal flipped when the popup closes or activates an item.
    pub fn cancellation_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.inner.cancelled)
    }

    /// Returns `true` once [`Self::cancel`] has been invoked.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Returns the current active generation number.
    pub fn current_generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Acquire)
    }

    /// Returns a snapshot of session counters for diagnostics and regression tests.
    pub fn stats(&self) -> BranchSessionStats {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.stats
    }

    /// Registers or clears the callback invoked whenever a resolved branch update becomes ready
    /// (typically posting `WM_APP_BRANCH_READY` to the popup `HWND`).
    pub fn set_notifier(&self, notifier: Option<ReadyNotifier>) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.notifier = notifier;
    }

    /// Returns whether `deferred_index` is already resolved and cached in this session.
    pub fn is_cached(&self, deferred_index: usize) -> bool {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.resolved_cache.contains_key(&deferred_index)
    }

    /// Requests expansion of `deferred_index` using an auto-incremented request generation.
    pub fn request_expand(&self, deferred_index: usize) -> ExpandDispatch {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self.is_cancelled() {
            state.stats.cancelled_dropped += 1;
            return ExpandDispatch::Cancelled;
        }
        let next_gen = self
            .inner
            .generation
            .load(Ordering::Acquire)
            .max(state.last_state_generation)
            .wrapping_add(1)
            .max(1);
        self.submit_locked(&mut state, next_gen, deferred_index)
    }

    /// Submits a [`DeferredExpandRequest`] emitted by [`super::NativeMenuState`], adopting its
    /// exact `generation` so state and session generation guards stay synchronized.
    pub fn submit_request(&self, req: &DeferredExpandRequest) -> ExpandDispatch {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self.is_cancelled() {
            state.stats.cancelled_dropped += 1;
            return ExpandDispatch::Cancelled;
        }
        if req.generation == 0 || req.generation <= state.last_state_generation {
            state.stats.stale_dropped += 1;
            return ExpandDispatch::Cancelled;
        }
        state.last_state_generation = req.generation;
        self.submit_locked(&mut state, req.generation, req.deferred_index)
    }

    fn submit_locked(
        &self,
        state: &mut SessionState,
        generation: u64,
        deferred_index: usize,
    ) -> ExpandDispatch {
        self.inner.generation.store(generation, Ordering::Release);
        state.stats.requests_submitted += 1;

        // Switching branches supersedes any unstarted queued fetch and unconsumed ready updates.
        if state.queued_fetch.take().is_some() {
            state.stats.stale_dropped += 1;
        }
        if !state.ready_updates.is_empty() {
            state.stats.stale_dropped += state.ready_updates.len();
            state.ready_updates.clear();
        }

        if let Some(cached) = state.resolved_cache.get(&deferred_index).cloned() {
            state.stats.cache_hits += 1;
            state.active_request = None;
            return ExpandDispatch::Cached(ResolvedBranchUpdate {
                generation,
                deferred_index,
                entries: cached,
            });
        }

        let fetch = NativeBranchFetch {
            generation,
            deferred_index,
        };
        state.active_request = Some(fetch);
        state.queued_fetch = Some(fetch);
        self.inner.wake.notify_all();
        ExpandDispatch::Pending(fetch)
    }

    /// Cancels the currently active submenu expansion (e.g., when ascending a submenu or hovering
    /// away from a deferred row) without permanently closing the session.
    pub fn cancel_active_expand(&self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let had_active = state.active_request.take().is_some();
        if state.queued_fetch.take().is_some() {
            state.stats.stale_dropped += 1;
        }
        if !state.ready_updates.is_empty() {
            state.stats.stale_dropped += state.ready_updates.len();
            state.ready_updates.clear();
        }
        if had_active {
            let next = self
                .inner
                .generation
                .load(Ordering::Acquire)
                .wrapping_add(1);
            self.inner.generation.store(next, Ordering::Release);
        }
    }

    /// Permanently cancels this session on popup close/dismiss/activation.
    ///
    /// Flips the shared `Arc<AtomicBool>` cancellation token, clears all queued fetches and
    /// pending UI updates, detaches the window notifier, and wakes any waiting pipe pump so
    /// ZERO further `IpcResponse::Expand` requests are sent to Explorer.
    pub fn cancel(&self) {
        let already = self.inner.cancelled.swap(true, Ordering::AcqRel);
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.active_request = None;
        if state.queued_fetch.take().is_some() {
            state.stats.cancelled_dropped += 1;
        }
        if !state.ready_updates.is_empty() {
            state.stats.cancelled_dropped += state.ready_updates.len();
            state.ready_updates.clear();
        }
        state.notifier = None;
        if !already {
            let next = self
                .inner
                .generation
                .load(Ordering::Acquire)
                .wrapping_add(1);
            self.inner.generation.store(next, Ordering::Release);
        }
        self.inner.wake.notify_all();
    }

    /// Non-blocking pop of the latest queued fetch for the pipe worker thread.
    pub fn take_next_fetch(&self) -> Option<NativeBranchFetch> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self.is_cancelled() {
            return None;
        }
        state.queued_fetch.take()
    }

    /// Blocks up to `timeout` waiting for the next queued fetch or session cancellation.
    pub fn wait_next_fetch(&self, timeout: Duration) -> Option<NativeBranchFetch> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self.is_cancelled() {
            return None;
        }
        if let Some(fetch) = state.queued_fetch.take() {
            return Some(fetch);
        }
        let (mut guard, _) = self
            .inner
            .wake
            .wait_timeout_while(state, timeout, |s| {
                !self.is_cancelled() && s.queued_fetch.is_none()
            })
            .unwrap_or_else(|err| err.into_inner());
        if self.is_cancelled() {
            return None;
        }
        guard.queued_fetch.take()
    }

    /// Delivers a raw Explorer `SubmenuReply` payload for `(generation, deferred_index)`.
    ///
    /// Any reply that arrives after session cancellation or whose generation no longer matches
    /// the active request is rejected and never overwrites the active branch.
    pub fn deliver_reply(
        &self,
        generation: u64,
        deferred_index: usize,
        raw_items: Vec<NativeMenuItem>,
    ) -> DeliverOutcome {
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if self.is_cancelled() {
                state.stats.cancelled_dropped += 1;
                return DeliverOutcome::Cancelled;
            }
            let expected = self.current_generation();
            let expected_fetch = NativeBranchFetch {
                generation,
                deferred_index,
            };
            if generation != expected || state.active_request != Some(expected_fetch) {
                state.stats.stale_dropped += 1;
                return DeliverOutcome::Stale {
                    expected_generation: expected,
                    got_generation: generation,
                };
            }
        }

        // Run rule/view resolution outside the session mutex so UI cancellation never blocks.
        let resolved = (self.inner.resolver)(deferred_index, raw_items);

        let notifier = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if self.is_cancelled() {
                state.stats.cancelled_dropped += 1;
                return DeliverOutcome::Cancelled;
            }
            let expected = self.current_generation();
            let expected_fetch = NativeBranchFetch {
                generation,
                deferred_index,
            };
            if generation != expected || state.active_request != Some(expected_fetch) {
                state.stats.stale_dropped += 1;
                return DeliverOutcome::Stale {
                    expected_generation: expected,
                    got_generation: generation,
                };
            }
            state.active_request = None;
            state
                .resolved_cache
                .insert(deferred_index, resolved.clone());
            state.ready_updates.push_back(ResolvedBranchUpdate {
                generation,
                deferred_index,
                entries: resolved,
            });
            state.stats.applied += 1;
            state.notifier.clone()
        };

        if let Some(notify) = notifier {
            notify();
        }
        DeliverOutcome::Applied
    }

    /// Drains ready branch updates matching the current active generation for the UI thread.
    pub fn take_ready_updates(&self) -> Vec<ResolvedBranchUpdate> {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self.is_cancelled() {
            if !state.ready_updates.is_empty() {
                state.stats.cancelled_dropped += state.ready_updates.len();
                state.ready_updates.clear();
            }
            return Vec::new();
        }
        let current = self.current_generation();
        let mut ready = Vec::new();
        while let Some(update) = state.ready_updates.pop_front() {
            if update.generation == current {
                ready.push(update);
            } else {
                state.stats.stale_dropped += 1;
            }
        }
        ready
    }

    /// Drives lazy submenu expansion synchronously on the `PipeServer::serve_with_submenus`
    /// worker thread until the session is cancelled or `should_stop()` returns `true`.
    ///
    /// Guarantees:
    /// - Zero `load()` calls after [`Self::cancel`] or `should_stop()`.
    /// - Superseded fetches are skipped before touching the Explorer pipe.
    /// - Each `deferred_index` hits `load()` at most once per pipe connection, matching
    ///   Explorer's single-expansion wire protocol.
    pub fn pump_with_loader(
        &self,
        load: &mut BranchLoader<'_>,
        poll_interval: Duration,
        mut should_stop: impl FnMut() -> bool,
    ) {
        let mut pipe_raw_cache: HashMap<usize, Vec<NativeMenuItem>> = HashMap::new();
        loop {
            if self.is_cancelled() || should_stop() {
                break;
            }
            let Some(fetch) = self.wait_next_fetch(poll_interval) else {
                continue;
            };
            if self.is_cancelled() || should_stop() {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                state.stats.cancelled_dropped += 1;
                break;
            }
            if self.current_generation() != fetch.generation {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                state.stats.stale_dropped += 1;
                continue;
            }
            let raw_items = if let Some(cached_raw) = pipe_raw_cache.get(&fetch.deferred_index) {
                cached_raw.clone()
            } else {
                {
                    let mut state = self
                        .inner
                        .state
                        .lock()
                        .unwrap_or_else(|err| err.into_inner());
                    if self.is_cancelled() || should_stop() {
                        state.stats.cancelled_dropped += 1;
                        break;
                    }
                    state.stats.pipe_fetches += 1;
                }
                let items = load(fetch.deferred_index);
                pipe_raw_cache.insert(fetch.deferred_index, items.clone());
                items
            };
            let _ = self.deliver_reply(fetch.generation, fetch.deferred_index, raw_items);
        }
    }
}

/// Terminal result of a native Win32 popup interaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativePopupOutcome {
    /// An enabled leaf or quick-bar action was chosen once.
    Activated(MenuActionBinding),
    /// User cancelled, clicked outside, or triggered only disabled/non-action items.
    Dismissed,
}

impl NativePopupOutcome {
    pub fn into_binding(self) -> Option<MenuActionBinding> {
        match self {
            Self::Activated(binding) => Some(binding),
            Self::Dismissed => None,
        }
    }

    pub fn is_activated(&self) -> bool {
        matches!(self, Self::Activated(_))
    }

    pub fn is_dismissed(&self) -> bool {
        matches!(self, Self::Dismissed)
    }

    /// Returns `true` when foreground focus should be synchronously restored to the origin
    /// Explorer window before emitting the response (native commands — critically `"rename"` —
    /// and dismissals).
    pub fn requires_origin_focus_restore(&self) -> bool {
        match self {
            Self::Dismissed => true,
            Self::Activated(binding) => matches!(binding.command, MenuCommandRef::Native { .. }),
        }
    }
}

/// Strictly single-shot execution guard enforcing at-most-once popup completion.
///
/// Once an activation or dismissal is accepted, every subsequent click, duplicate keypress,
/// late window deactivation message, or dismiss call is ignored (`execution_count() <= 1`).
#[derive(Default)]
pub struct NativeDispatchGuard {
    completed: AtomicBool,
    executions: AtomicUsize,
    outcome: Mutex<Option<NativePopupOutcome>>,
}

impl std::fmt::Debug for NativeDispatchGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeDispatchGuard")
            .field("completed", &self.is_completed())
            .field("executions", &self.execution_count())
            .finish()
    }
}

impl NativeDispatchGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Processes a [`StateOutcome`] from [`super::NativeMenuState`].
    ///
    /// Non-terminal outcomes (`None`, `Changed`, `RequestExpand`) return `None` and leave the
    /// guard open. The first terminal outcome (`Activated` or `Dismissed`) locks the guard and
    /// returns `Some(NativePopupOutcome)`. All subsequent terminal outcomes return `None`.
    pub fn accept_outcome(&self, outcome: StateOutcome) -> Option<NativePopupOutcome> {
        match outcome {
            StateOutcome::None | StateOutcome::Changed | StateOutcome::RequestExpand(_) => None,
            StateOutcome::Activated(binding) => self.accept_activation(binding),
            StateOutcome::Dismissed => self.accept_dismissal(),
        }
    }

    /// Attempts to lock in a single action activation. Returns `None` if already completed.
    pub fn accept_activation(&self, binding: MenuActionBinding) -> Option<NativePopupOutcome> {
        if self
            .completed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        self.executions.fetch_add(1, Ordering::AcqRel);
        let accepted = NativePopupOutcome::Activated(binding);
        *self.outcome.lock().unwrap_or_else(|err| err.into_inner()) = Some(accepted.clone());
        Some(accepted)
    }

    /// Attempts to lock in dismissal (`0` executions). Returns `None` if already completed.
    pub fn accept_dismissal(&self) -> Option<NativePopupOutcome> {
        if self
            .completed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let accepted = NativePopupOutcome::Dismissed;
        *self.outcome.lock().unwrap_or_else(|err| err.into_inner()) = Some(accepted.clone());
        Some(accepted)
    }

    pub fn is_completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }

    /// Number of accepted command activations (strictly `0` or `1`).
    pub fn execution_count(&self) -> usize {
        self.executions.load(Ordering::Acquire)
    }

    /// Returns the accepted outcome, defaulting to [`NativePopupOutcome::Dismissed`] if never
    /// finalized.
    pub fn outcome(&self) -> NativePopupOutcome {
        self.outcome
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
            .unwrap_or(NativePopupOutcome::Dismissed)
    }
}

/// Testable focus-restoration hook preserving Explorer's inline Rename edit mode.
pub trait FocusRestorer: Send + Sync {
    /// Captures the origin foreground `HWND` before showing the popup window.
    fn capture_origin(&self) -> isize;

    /// Hides the popup window before restoring focus and returning/emitting the command.
    fn hide_popup(&self, popup_hwnd: isize);

    /// Synchronously restores foreground focus to `origin_hwnd` when our process still owned
    /// focus and `origin_hwnd` remains a valid window.
    fn restore_origin_focus(&self, origin_hwnd: isize);
}

/// Production Win32 focus restorer matching `arem-app`'s `restore_menu_origin` semantics.
#[derive(Default)]
pub struct Win32FocusRestorer {
    had_foreground_before_hide: AtomicBool,
}

impl Win32FocusRestorer {
    pub fn new() -> Self {
        Self::default()
    }
}

impl FocusRestorer for Win32FocusRestorer {
    fn capture_origin(&self) -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }

    fn hide_popup(&self, popup_hwnd: isize) {
        let foreground = unsafe { GetForegroundWindow() };
        let ours = !foreground.is_invalid() && belongs_to_current_process(foreground);
        self.had_foreground_before_hide
            .store(ours, Ordering::Release);
        if popup_hwnd != 0 {
            hide_window(popup_hwnd);
        }
    }

    fn restore_origin_focus(&self, origin_hwnd: isize) {
        let had_fg = self
            .had_foreground_before_hide
            .swap(false, Ordering::AcqRel);
        let _ = restore_menu_origin_with_hint(origin_hwnd, had_fg);
    }
}

/// Synchronously restores foreground focus to `origin_hwnd` if the current foreground window
/// belongs to the current process and `origin_hwnd` is still a valid window.
///
/// Mirrors `crates/arem-app/src/popup.rs::restore_menu_origin`: calls `SetForegroundWindow` and
/// `SendMessageTimeoutW(..., WM_NULL, SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, 100, ...)` so Explorer
/// finishes processing activation before receiving `InvokeNative` (critical for inline Rename).
pub fn restore_menu_origin(origin_hwnd: isize) -> bool {
    restore_menu_origin_with_hint(origin_hwnd, false)
}

fn restore_menu_origin_with_hint(origin_hwnd: isize, had_foreground_before_hide: bool) -> bool {
    if origin_hwnd == 0 {
        return false;
    }
    let origin = HWND(origin_hwnd as _);
    let foreground = unsafe { GetForegroundWindow() };
    let ours_now = !foreground.is_invalid() && belongs_to_current_process(foreground);
    let allow_restore = ours_now
        || (had_foreground_before_hide && (foreground.is_invalid() || foreground == origin));
    if !allow_restore {
        // The user may already have switched to another application; never steal focus.
        return false;
    }
    unsafe {
        if !IsWindow(Some(origin)).as_bool() {
            return false;
        }
        let switched = if foreground == origin {
            true
        } else {
            SetForegroundWindow(origin).as_bool()
        };
        if switched {
            let _ = SendMessageTimeoutW(
                origin,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                100,
                None,
            );
        }
        switched
    }
}

fn belongs_to_current_process(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
}

/// Executes the strictly ordered single-shot popup shutdown sequence:
///
/// 1. Lock in at-most-once terminal outcome via [`NativeDispatchGuard`].
/// 2. Cancel [`NativeBranchSession`] so zero further `Expand` requests can be sent.
/// 3. Hide popup window via [`FocusRestorer::hide_popup`].
/// 4. For native commands (critically `"rename"`) and dismissals, synchronously restore
///    foreground focus via [`FocusRestorer::restore_origin_focus`].
/// 5. Invoke `emit` with the finalized [`NativePopupOutcome`].
pub fn finalize_popup_outcome<R>(
    guard: &NativeDispatchGuard,
    session: Option<&NativeBranchSession>,
    restorer: &dyn FocusRestorer,
    popup_hwnd: isize,
    origin_hwnd: isize,
    outcome: StateOutcome,
    emit: impl FnOnce(NativePopupOutcome) -> R,
) -> Option<R> {
    let accepted = guard.accept_outcome(outcome)?;
    if let Some(session) = session {
        session.cancel();
    }
    restorer.hide_popup(popup_hwnd);
    if accepted.requires_origin_focus_restore() {
        restorer.restore_origin_focus(origin_hwnd);
    }
    Some(emit(accepted))
}
