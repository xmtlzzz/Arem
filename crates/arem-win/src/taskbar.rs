//! Optional taskbar integration. Only the UI Automation worker queries Explorer.
//! The input thread never calls COM, opens a pipe, or waits for a UI response.
mod commands;
mod explorer;
pub(crate) use commands::WindowCommand;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, UIA_AutomationIdPropertyId,
    UIA_CONTROLTYPE_ID, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
    UIA_ProcessIdPropertyId,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_PARENT, GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, GetShellWindow,
    GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint,
};

// UIA and low-level mouse events use physical coordinates. Keep the window
// and work-area queries on both taskbar threads in the same coordinate space.
struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

/// Selects the worker's COM apartment model. Custom-first Explorer detection
/// calls `IShellView::GetWindow()` (inherited from `IOleWindow`), which is
/// `[input_sync]` in the COM IDL. Calling it cross-apartment from an MTA into
/// Explorer's STA fails with `RPC_E_CANTCALLOUT_ININPUTSYNCCALL`, so
/// custom-first requires an STA; taskbar-only UIA keeps the existing MTA.
fn apartment_flags(custom_enabled: bool) -> COINIT {
    if custom_enabled {
        COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE
    } else {
        COINIT_MULTITHREADED
    }
}

struct Apartment;

impl Apartment {
    /// Initializes COM on the calling worker thread. Custom-first probing
    /// needs an STA because `IOleWindow::GetWindow()` is `[input_sync]` and
    /// fails with `RPC_E_CANTCALLOUT_ININPUTSYNCCALL` when called
    /// cross-apartment from an MTA into Explorer's STA.
    fn start_for(custom_enabled: bool) -> windows_core::Result<Self> {
        unsafe { CoInitializeEx(None, apartment_flags(custom_enabled)) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Client {
    automation: IUIAutomation,
    properties: IUIAutomationCacheRequest,
}

fn client() -> windows_core::Result<Client> {
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }?;
    let properties = unsafe { automation.CreateCacheRequest() }?;
    for id in [
        UIA_ControlTypePropertyId,
        UIA_ClassNamePropertyId,
        UIA_AutomationIdPropertyId,
        UIA_ProcessIdPropertyId,
    ] {
        unsafe { properties.AddProperty(id) }?;
    }
    Ok(Client {
        automation,
        properties,
    })
}

fn class(hwnd: HWND) -> String {
    let mut buf = [0u16; 100];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..len])
}

fn process(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn foreground_root() -> Option<HWND> {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_invalid() {
        return None;
    }
    let root = unsafe { GetAncestor(foreground, GA_ROOT) };
    (!root.is_invalid()).then_some(root)
}

#[derive(Debug)]
struct Surface {
    root: &'static str,
    window: isize,
    pid: u32,
}

fn surface(point: POINT) -> Option<Surface> {
    let window = unsafe { WindowFromPoint(point) };
    if window.is_invalid() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    if root.is_invalid() {
        return None;
    }
    let name = match class(root).as_str() {
        "Shell_TrayWnd" => "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd" => "Shell_SecondaryTrayWnd",
        _ => return None,
    };
    let pid = process(root);
    (pid != 0 && pid == process(unsafe { GetShellWindow() }) && pid == process(window)).then_some(
        Surface {
            root: name,
            window: window.0 as isize,
            pid,
        },
    )
}

#[derive(Debug)]
struct Element {
    kind: UIA_CONTROLTYPE_ID,
    class: String,
    id: String,
    pid: u32,
}

fn element(client: &Client, point: POINT) -> windows_core::Result<Element> {
    unsafe {
        // Batch the four property reads into a single UIA request. Only the
        // request is reused, never the element or a previous probe's values.
        let el = client
            .automation
            .ElementFromPointBuildCache(point, &client.properties)?;
        Ok(Element {
            kind: el.CachedControlType()?,
            class: el.CachedClassName()?.to_string(),
            id: el.CachedAutomationId()?.to_string(),
            pid: el.CachedProcessId()? as u32,
        })
    }
}

use crate::{ModifierState, WinError, modifier_key_state};
use arem_core::{BehaviorConfig, EscapeKey, MenuContext, TargetKind, TaskbarMode};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::UIA_PaneControlTypeId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetMessageW, HHOOK, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE,
    PeekMessageW, PostMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_APP, WM_CONTEXTMENU, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

const UPDATE: u32 = WM_APP + 1;
const INTERVAL: Duration = Duration::from_millis(65);
const FAST_INTERVAL: Duration = Duration::from_millis(12);
const MOVING_INTERVAL: Duration = Duration::from_millis(8);
const MAX_AGE: Duration = Duration::from_millis(165);
// Keep continuous pointer movement from re-running Explorer COM probes too often.
const EXPLORER_PROBE_GAP: Duration = Duration::from_millis(50);
// Once the pointer settles, probe Explorer once and retry a single miss.
const EXPLORER_RETRY: Duration = Duration::from_millis(180);
const EXPLORER_ATTEMPTS: u8 = 2;
// Release cached Explorer COM resources and the probe apartment after the
// foreground has stayed away from Explorer and taskbar hits.
const EXPLORER_IDLE_RELEASE_GRACE: Duration = Duration::from_secs(5);
// Poll slowly while no Explorer foreground needs custom-first probing.
const AWAY_INTERVAL: Duration = Duration::from_millis(250);
// Throttle empty disarm updates while a press may still be held.
const DISARM_INTERVAL: Duration = Duration::from_millis(250);
const DISARM_GRACE: Duration = Duration::from_secs(3);
// Match the pointer jitter tolerance used to pair presses with releases.
const POINTER_JITTER: i64 = 4;

#[derive(Clone, Copy)]
struct Hit {
    point: POINT,
    root: &'static str,
    window: isize,
    at: Instant,
}

impl Hit {
    fn current(&self, point: POINT, now: Instant) -> bool {
        self.point == point && now.saturating_duration_since(self.at) <= MAX_AGE
    }
}

fn blank(surface: &Surface, el: &Element) -> bool {
    surface.pid != 0
        && surface.pid == el.pid
        && el.kind == UIA_PaneControlTypeId
        && el.class == "Taskbar.TaskbarFrameAutomationPeer"
        && el.id == "TaskbarFrame"
}

fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some(point)
}

fn probe_at(client: &Client, behavior: &BehaviorConfig, point: POINT) -> Option<Hit> {
    if behavior.taskbar_menu == TaskbarMode::Off {
        return None;
    }
    let at = Instant::now();
    // Ordinary application windows are inside the work area. Do not ask their
    // accessibility providers for anything. Auto-hidden bars fail open.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if monitor.is_invalid() || !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let area = info.rcWork;
    if (area.left..area.right).contains(&point.x) && (area.top..area.bottom).contains(&point.y) {
        return None;
    }
    let surface = surface(point)?;
    if behavior.excludes(&MenuContext {
        source_process: "explorer.exe".into(),
        window_class: surface.root.into(),
        ..Default::default()
    }) || !blank(&surface, &element(client, point).ok()?)
        || at.elapsed() > MAX_AGE
    {
        return None;
    }
    Some(Hit {
        point,
        root: surface.root,
        window: surface.window,
        at,
    })
}

fn custom_first_enabled(behavior: &BehaviorConfig, has_custom: bool) -> bool {
    has_custom && !behavior.custom_first_extensions.is_empty()
}

fn taskbar_enabled(behavior: &BehaviorConfig) -> bool {
    behavior.taskbar_menu != TaskbarMode::Off
}

/// Initializes the worker's COM apartment before maintaining a non-empty
/// Explorer view, since maintenance may query Shell windows. An existing
/// (eager taskbar) apartment is reused, and failed initialization fails closed
/// without calling the maintainer.
fn maintain_view<T>(
    view: Option<ExplorerView>,
    com: &mut Option<T>,
    start: impl FnOnce() -> Option<T>,
    maintain: impl FnOnce(Option<HWND>),
) -> bool {
    if view.is_some() && com.is_none() {
        let Some(apartment) = start() else {
            return false;
        };
        *com = Some(apartment);
    }
    maintain(view.map(|view| view.view));
    true
}

fn cursor_moved(previous: Option<POINT>, current: Option<POINT>) -> bool {
    previous != current
}

// Keep waits below a 16 ms Windows timer tick where possible. Only the
// opted-in custom-first foreground Explorer view gets fast polling, and only
// actual pointer movement gets the shortest wait. A stationary pointer backs
// off to INTERVAL once the current target has finished probing. Without
// taskbar hit testing to service, time away from Explorer backs off further.
fn wake_interval(
    custom_first: bool,
    taskbar_on: bool,
    foreground_explorer: bool,
    view_present: bool,
    moving: bool,
    probe_pending: bool,
) -> Duration {
    if custom_first && view_present {
        if moving {
            MOVING_INTERVAL
        } else if probe_pending {
            FAST_INTERVAL
        } else {
            INTERVAL
        }
    } else if custom_first && !taskbar_on && !foreground_explorer && !view_present {
        AWAY_INTERVAL
    } else {
        INTERVAL
    }
}

#[derive(Debug, Default)]
struct IdleProbePolicy {
    last_active: Option<Instant>,
    released: bool,
}

impl IdleProbePolicy {
    /// Records activity and reports once when an idle stretch exceeds the
    /// release grace period.
    fn observe(&mut self, active: bool, now: Instant) -> bool {
        if active {
            self.last_active = Some(now);
            self.released = false;
            return false;
        }
        if self.released || !should_release_idle_com(self.last_active, now) {
            return false;
        }
        self.released = true;
        true
    }
}

fn should_release_idle_com(last_active: Option<Instant>, now: Instant) -> bool {
    last_active.is_some_and(|at| now.saturating_duration_since(at) > EXPLORER_IDLE_RELEASE_GRACE)
}

/// Releases the probe's COM references before dropping the shared apartment.
/// When taskbar hit testing is enabled, its UIA client keeps the apartment
/// alive and only the Explorer probe caches are released.
fn release_idle_com<T>(taskbar_on: bool, com: &mut Option<T>, release_probe: impl FnOnce()) {
    release_probe();
    if !taskbar_on {
        *com = None;
    }
}

/// Ensures the worker COM apartment is live before handling a queued
/// custom-first open request and re-arms the idle release timer.
fn ensure_com_for_custom_open<T>(
    com: &mut Option<T>,
    idle_policy: &mut IdleProbePolicy,
    now: Instant,
    start: impl FnOnce() -> Option<T>,
) -> bool {
    if com.is_none() {
        let Some(apartment) = start() else {
            return false;
        };
        *com = Some(apartment);
    }
    idle_policy.observe(true, now);
    true
}

fn disarm_post_due(
    last_active: Option<Instant>,
    last_posted: Option<Instant>,
    now: Instant,
) -> bool {
    let Some(last_active) = last_active else {
        return false;
    };
    if now.saturating_duration_since(last_active) > DISARM_GRACE {
        return true;
    }
    last_posted.is_none_or(|at| now.saturating_duration_since(at) >= DISARM_INTERVAL)
}

#[derive(Clone, Copy)]
struct ExplorerView {
    view: HWND,
    root: HWND,
    window: HWND,
    pid: u32,
}

fn explorer_view(point: POINT) -> Option<ExplorerView> {
    let window = unsafe { WindowFromPoint(point) };
    if window.is_invalid() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    if root.is_invalid() || foreground_root() != Some(root) {
        return None;
    }
    let pid = process(root);
    if pid == 0 || !class(root).eq_ignore_ascii_case("CabinetWClass") {
        return None;
    }
    let mut child = window;
    for _ in 0..24 {
        if child.is_invalid() || child == root {
            break;
        }
        if class(child) == "SHELLDLL_DefView" {
            if !unsafe { IsWindowVisible(child) }.as_bool() || process(child) != pid {
                return None;
            }
            return Some(ExplorerView {
                view: child,
                root,
                window,
                pid,
            });
        }
        child = unsafe { GetAncestor(child, GA_PARENT) };
    }
    None
}

#[derive(Default)]
struct ViewCache {
    target: Option<(isize, isize, isize)>,
    view: Option<ExplorerView>,
}

impl ViewCache {
    fn update(
        &mut self,
        point: Option<POINT>,
        target: Option<(isize, isize, isize)>,
    ) -> Option<ExplorerView> {
        match (point, target) {
            (Some(point), Some(target)) => {
                if self.target != Some(target) {
                    self.target = Some(target);
                    self.view = explorer_view(point);
                }
            }
            _ => {
                self.target = None;
                self.view = None;
            }
        }
        self.view
    }
}

fn target_identity(point: POINT) -> Option<(isize, isize, isize)> {
    let window = unsafe { WindowFromPoint(point) };
    if window.is_invalid() {
        return None;
    }
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    if root.is_invalid() {
        return None;
    }
    let foreground = foreground_root()?;
    Some((window.0 as isize, root.0 as isize, foreground.0 as isize))
}

/// Schedules Explorer probes for the current cursor point. A new point is due
/// immediately, continuous movement is rate-limited, and a stationary point
/// gets at most two attempts.
#[derive(Default)]
struct ExplorerSchedule {
    point: Option<POINT>,
    target: Option<(isize, isize, isize)>,
    attempts: u8,
    retry_at: Option<Instant>,
    last_probe: Option<(Instant, (isize, isize))>,
    resolved: bool,
}

impl ExplorerSchedule {
    fn scope(target: Option<(isize, isize, isize)>) -> Option<(isize, isize)> {
        target.map(|(_, root, foreground)| (root, foreground))
    }

    fn observe(&mut self, point: Option<POINT>, target: Option<(isize, isize, isize)>) -> bool {
        if self.point == point && self.target == target {
            return false;
        }
        self.point = point;
        self.target = target;
        self.attempts = 0;
        self.retry_at = None;
        self.resolved = false;
        true
    }

    fn wants_probe(&self, now: Instant) -> bool {
        if self.resolved || self.point.is_none() || self.attempts >= EXPLORER_ATTEMPTS {
            return false;
        }
        match self.attempts {
            0 => true,
            1 => self.retry_at.is_some_and(|at| now >= at),
            _ => false,
        }
    }

    fn probe_pending(&self) -> bool {
        self.point.is_some() && !self.resolved && self.attempts < EXPLORER_ATTEMPTS
    }

    fn probe_allowed(&self, now: Instant) -> bool {
        let Some((at, scope)) = self.last_probe else {
            return true;
        };
        if Self::scope(self.target) != Some(scope) {
            return true;
        }
        now.saturating_duration_since(at) >= EXPLORER_PROBE_GAP
    }

    fn begin(&mut self, now: Instant) {
        self.retry_at = None;
        self.attempts = self.attempts.saturating_add(1);
        self.last_probe = Self::scope(self.target).map(|scope| (now, scope));
    }

    fn finish(&mut self, now: Instant, found: bool) {
        if found {
            self.resolved = true;
            self.retry_at = None;
        } else if self.attempts == 1 {
            self.retry_at = Some(now + EXPLORER_RETRY);
        }
    }
}

#[derive(Clone)]
struct CustomHit {
    point: POINT,
    window: isize,
    view: isize,
    root: isize,
    pid: u32,
    context: MenuContext,
}

impl CustomHit {
    fn new(
        behavior: &BehaviorConfig,
        point: POINT,
        view: ExplorerView,
        context: MenuContext,
    ) -> Option<Self> {
        if context.paths.is_empty() || context.paths.iter().any(|path| path.trim().is_empty()) {
            return None;
        }
        let configured = if context.paths.len() == 1 {
            match context.targets.as_slice() {
                [TargetKind::File] => {
                    behavior.custom_first_matches(std::path::Path::new(&context.paths[0]))
                }
                [TargetKind::Directory] => explorer::custom_first_folders_enabled(behavior),
                _ => false,
            }
        } else if (explorer::MIN_MULTI_SELECTION..=explorer::MAX_MULTI_SELECTION)
            .contains(&context.paths.len())
        {
            behavior.custom_first_multi_enabled()
                && context.targets.contains(&TargetKind::Multiple)
                && context
                    .targets
                    .iter()
                    .any(|target| matches!(target, TargetKind::File | TargetKind::Directory))
                && context.targets.iter().all(|target| {
                    matches!(
                        target,
                        TargetKind::File | TargetKind::Directory | TargetKind::Multiple
                    )
                })
                && arem_core::eval::common_directory(&context.paths).is_some()
                && context.paths.iter().enumerate().all(|(index, path)| {
                    !context.paths[..index]
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(path))
                })
        } else {
            false
        };
        if !configured {
            return None;
        }
        if context
            .capture
            .as_ref()
            .map(|capture| capture.explorer_view)
            .is_some_and(|raw| raw != 0 && raw != view.view.0 as usize as u64)
        {
            return None;
        }
        Some(Self {
            point,
            window: view.window.0 as isize,
            view: view.view.0 as isize,
            root: view.root.0 as isize,
            pid: view.pid,
            context,
        })
    }

    fn current(&self, point: POINT) -> bool {
        within_jitter(self.point, point)
    }

    fn matches_view(&self, view: ExplorerView) -> bool {
        view.window.0 as isize == self.window
            && view.view.0 as isize == self.view
            && view.root.0 as isize == self.root
            && view.pid == self.pid
            && (self.context.window_class.is_empty()
                || class(view.root).eq_ignore_ascii_case(&self.context.window_class))
    }
}

#[derive(Clone, Default)]
struct Hits {
    taskbar: Option<Hit>,
    custom: Option<CustomHit>,
}

struct CustomRequest {
    hit: Box<CustomHit>,
    release: POINT,
}

const CUSTOM_QUEUE_CAPACITY: usize = 2;

enum CustomMessage {
    Prepare,
    Open(CustomRequest),
}

struct CustomQueue {
    sender: mpsc::SyncSender<CustomMessage>,
    prepare_sent: bool,
}

impl CustomQueue {
    fn new(sender: mpsc::SyncSender<CustomMessage>) -> Self {
        Self {
            sender,
            prepare_sent: false,
        }
    }

    fn prepare(&mut self) {
        if self.prepare_sent {
            return;
        }
        match self.sender.try_send(CustomMessage::Prepare) {
            Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => self.prepare_sent = true,
            Err(mpsc::TrySendError::Full(_)) => {}
        }
    }

    fn open(&self, request: CustomRequest) -> Result<(), CustomRequest> {
        let message = match self.sender.try_send(CustomMessage::Open(request)) {
            Ok(()) => return Ok(()),
            Err(mpsc::TrySendError::Full(message))
            | Err(mpsc::TrySendError::Disconnected(message)) => message,
        };
        match message {
            CustomMessage::Open(request) => Err(request),
            CustomMessage::Prepare => Ok(()),
        }
    }
}

fn within_jitter(origin: POINT, point: POINT) -> bool {
    (i64::from(point.x) - i64::from(origin.x)).abs() <= POINTER_JITTER
        && (i64::from(point.y) - i64::from(origin.y)).abs() <= POINTER_JITTER
}

fn within_pair(hit_point: POINT, at: Instant, point: POINT, now: Instant) -> bool {
    within_jitter(hit_point, point) && now.saturating_duration_since(at) < Duration::from_secs(3)
}

fn custom_release(
    hit: Box<CustomHit>,
    pressed_at: Instant,
    point: POINT,
    window: isize,
    now: Instant,
) -> Option<CustomRequest> {
    if within_pair(hit.point, pressed_at, point, now) && window == hit.window {
        Some(CustomRequest {
            hit,
            release: point,
        })
    } else {
        None
    }
}

fn same_selection(expected: &MenuContext, actual: &MenuContext) -> bool {
    expected.source_process.eq_ignore_ascii_case("explorer.exe")
        && actual.source_process.eq_ignore_ascii_case("explorer.exe")
        && !expected.paths.is_empty()
        && expected.paths.len() == actual.paths.len()
        && expected.paths.iter().all(|path| {
            !path.trim().is_empty()
                && actual
                    .paths
                    .iter()
                    .any(|candidate| path.eq_ignore_ascii_case(candidate))
        })
        && actual.paths.iter().all(|path| {
            !path.trim().is_empty()
                && expected
                    .paths
                    .iter()
                    .any(|candidate| path.eq_ignore_ascii_case(candidate))
        })
        && expected.targets == actual.targets
        && match (&expected.directory, &actual.directory) {
            (Some(expected), Some(actual)) => expected.eq_ignore_ascii_case(actual),
            _ => true,
        }
        && (expected.window_class.is_empty()
            || expected
                .window_class
                .eq_ignore_ascii_case(&actual.window_class))
        && match (
            expected
                .capture
                .as_ref()
                .map(|capture| capture.explorer_view),
            actual.capture.as_ref().map(|capture| capture.explorer_view),
        ) {
            (Some(a), Some(b)) if a != 0 && b != 0 => a == b,
            _ => true,
        }
}

fn context_menu_lparam(point: POINT) -> LPARAM {
    let x = point.x as u16 as usize;
    let y = point.y as u16 as usize;
    LPARAM(((y << 16) | x) as isize)
}

fn fallback_to_view(hit: &CustomHit, point: POINT) -> bool {
    let Some(view) = explorer_view(point) else {
        return false;
    };
    if !hit.matches_view(view) {
        return false;
    }
    unsafe {
        PostMessageW(
            Some(view.view),
            WM_CONTEXTMENU,
            WPARAM(view.view.0 as usize),
            context_menu_lparam(point),
        )
    }
    .is_ok()
}

fn custom_target_current(hit: &CustomHit, point: POINT) -> bool {
    explorer_view(point).is_some_and(|view| hit.matches_view(view))
}

fn handle_custom(
    behavior: &BehaviorConfig,
    custom: &(dyn Fn(MenuContext) -> bool + Send),
    request: CustomRequest,
    probe: &mut explorer::ExplorerProbe,
) {
    let CustomRequest { hit, release } = request;
    let Some(view) = explorer_view(release) else {
        return;
    };
    if !hit.matches_view(view) {
        return;
    }
    if !accepts_custom(modifier_key_state()) {
        fallback_to_view(&hit, release);
        return;
    }
    probe.maintain(Some(view.view));
    let consumed = probe
        .probe_release(release, behavior)
        .filter(|context| same_selection(&hit.context, context))
        .filter(|_| custom_target_current(&hit, release))
        .is_some_and(|context| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| custom(context)))
                .unwrap_or_else(|_| {
                    tracing::warn!("Custom-first callback panicked");
                    false
                })
        });
    if !consumed {
        fallback_to_view(&hit, release);
    }
}

fn accepts(behavior: &BehaviorConfig, keys: ModifierState) -> bool {
    if keys.win
        || (keys.ctrl && keys.shift)
        || (behavior.escape_key == EscapeKey::Shift && keys.shift)
        || (behavior.escape_key == EscapeKey::Alt && keys.alt)
    {
        return false;
    }
    match behavior.taskbar_menu {
        TaskbarMode::Off => false,
        TaskbarMode::CtrlRightClick => keys.ctrl,
        TaskbarMode::RightClick => true,
    }
}

fn accepts_custom(keys: ModifierState) -> bool {
    !(keys.win || keys.ctrl || keys.shift || keys.alt)
}

enum Pressed {
    Taskbar(Hit, ModifierState),
    Custom(Box<CustomHit>, Instant),
}

impl Pressed {
    fn at(&self) -> Instant {
        match self {
            Self::Taskbar(hit, _) => hit.at,
            Self::Custom(_, at) => *at,
        }
    }
}

struct Input {
    behavior: BehaviorConfig,
    hit: Option<Hit>,
    custom: Option<CustomHit>,
    pressed: Option<Pressed>,
    prepare: PrepareCallback,
    send: Box<dyn Fn(MenuContext)>,
    custom_queue: Option<CustomQueue>,
    stopped: Arc<AtomicBool>,
}

type PrepareCallback = Box<dyn Fn() + Send + 'static>;

impl Input {
    fn button(&mut self, message: u32, point: POINT) -> bool {
        if self.stopped.load(Ordering::Acquire) {
            return false;
        }
        let now = Instant::now();
        if message == WM_RBUTTONDOWN {
            self.pressed = None;
            let keys = modifier_key_state();
            let window_handle = unsafe { WindowFromPoint(point) };
            let window = window_handle.0 as isize;
            let root = (unsafe { GetAncestor(window_handle, GA_ROOT) }).0 as isize;
            let foreground = foreground_root().map_or(0, |root| root.0 as isize);
            if self.custom_queue.is_some()
                && accepts_custom(keys)
                && let Some(hit) = self
                    .custom
                    .as_ref()
                    .filter(|hit| {
                        hit.current(point)
                            && hit.window == window
                            && hit.root == root
                            && hit.root == foreground
                    })
                    .cloned()
            {
                self.pressed = Some(Pressed::Custom(Box::new(hit), now));
                if let Some(queue) = self.custom_queue.as_mut() {
                    queue.prepare();
                }
                return true;
            }
            let Some(hit) = self.hit.filter(|hit| hit.current(point, now)) else {
                return false;
            };
            if !accepts(&self.behavior, keys) || window != hit.window {
                return false;
            }
            self.pressed = Some(Pressed::Taskbar(hit, keys));
            // Only hint for a press we already accepted. A drag may cancel it.
            (self.prepare)();
            return true;
        }
        let Some(pressed) = self.pressed.take() else {
            return false;
        };
        // Pair only our own press and release. A drag or shell restart
        // cancels the request without executing anything.
        let window = unsafe { WindowFromPoint(point) }.0 as isize;
        match pressed {
            Pressed::Taskbar(hit, keys) => {
                if within_pair(hit.point, hit.at, point, now) && window == hit.window {
                    (self.send)(MenuContext {
                        targets: vec![TargetKind::Taskbar],
                        source_process: "explorer.exe".into(),
                        window_class: hit.root.into(),
                        cursor_x: point.x,
                        cursor_y: point.y,
                        ctrl_down: keys.ctrl,
                        shift_down: keys.shift,
                        alt_down: keys.alt,
                        ..Default::default()
                    });
                }
            }
            Pressed::Custom(hit, pressed_at) => {
                if let Some(request) = custom_release(hit, pressed_at, point, window, now) {
                    if let Some(queue) = &self.custom_queue {
                        if let Err(request) = queue.open(request) {
                            fallback_to_view(&request.hit, request.release);
                        }
                    } else {
                        fallback_to_view(&request.hit, request.release);
                    }
                }
            }
        }
        true
    }
}

thread_local! {
    static INPUT: RefCell<Option<Input>> = const { RefCell::new(None) };
}

unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0 && matches!(w.0 as u32, WM_RBUTTONDOWN | WM_RBUTTONUP) && l.0 != 0 {
        // Windows owns the event data until this callback returns.
        let pt = unsafe { (*(l.0 as *const MSLLHOOKSTRUCT)).pt };
        if std::panic::catch_unwind(|| {
            INPUT.with(|input| {
                input
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut input| input.as_mut().map(|s| s.button(w.0 as u32, pt)))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
        {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

struct Listener(HHOOK);

impl Listener {
    fn arm() -> windows_core::Result<Self> {
        let app = unsafe { GetModuleHandleW(None) }?;
        unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), Some(HINSTANCE(app.0)), 0) }
            .map(Self)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

pub struct TaskbarListener {
    stopped: Arc<AtomicBool>,
    id: u32,
}

impl TaskbarListener {
    pub fn start(
        behavior: BehaviorConfig,
        send: impl Fn(MenuContext) + Send + 'static,
    ) -> Result<Self, WinError> {
        Self::start_with_prepare(behavior, || {}, send)
    }

    /// Both callbacks run on the input thread. Only enqueue work here.
    pub fn start_with_prepare(
        behavior: BehaviorConfig,
        prepare: impl Fn() + Send + 'static,
        send: impl Fn(MenuContext) + Send + 'static,
    ) -> Result<Self, WinError> {
        Self::start_inner(behavior, prepare, send, None)
    }

    pub fn start_with_custom_first(
        behavior: BehaviorConfig,
        send: impl Fn(MenuContext) + Send + 'static,
        custom: impl Fn(MenuContext) -> bool + Send + 'static,
    ) -> Result<Self, WinError> {
        Self::start_with_custom_first_and_prepare(behavior, || {}, send, custom)
    }

    /// The custom-first prepare callback runs asynchronously on the worker
    /// thread after a matching press, never on the input thread.
    pub fn start_with_custom_first_and_prepare(
        behavior: BehaviorConfig,
        prepare: impl Fn() + Send + 'static,
        send: impl Fn(MenuContext) + Send + 'static,
        custom: impl Fn(MenuContext) -> bool + Send + 'static,
    ) -> Result<Self, WinError> {
        let custom: Box<dyn Fn(MenuContext) -> bool + Send + 'static> = Box::new(custom);
        Self::start_inner(behavior, prepare, send, Some(custom))
    }

    fn start_inner(
        behavior: BehaviorConfig,
        prepare: impl Fn() + Send + 'static,
        send: impl Fn(MenuContext) + Send + 'static,
        custom: Option<Box<dyn Fn(MenuContext) -> bool + Send + 'static>>,
    ) -> Result<Self, WinError> {
        let stopped = Arc::new(AtomicBool::new(false));
        let stopping = stopped.clone();
        let (ready, start) = mpsc::sync_channel(1);
        let custom_requested = custom.is_some();
        let custom_enabled = custom_first_enabled(&behavior, custom_requested);
        let custom = if custom_enabled { custom } else { None };
        let (custom_prepare, input_prepare): (Option<PrepareCallback>, PrepareCallback) =
            if custom_requested {
                let prepare: PrepareCallback = Box::new(prepare);
                let empty: PrepareCallback = Box::new(|| {});
                (custom_enabled.then_some(prepare), empty)
            } else {
                let prepare: PrepareCallback = Box::new(prepare);
                (None, prepare)
            };
        let (request_tx, request_rx) = mpsc::sync_channel::<CustomMessage>(CUSTOM_QUEUE_CAPACITY);
        let custom_tx = custom_enabled.then(|| CustomQueue::new(request_tx));
        thread::Builder::new()
            .name("arem-taskbar-input".into())
            .spawn(move || {
                let _pixels = PhysicalPixels::enter();
                let id = unsafe { GetCurrentThreadId() };
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                let latest = Arc::new(Mutex::new(Hits::default()));
                let found = latest.clone();
                let closed = stopping.clone();
                let config = behavior.clone();
                let taskbar_on = taskbar_enabled(&config);
                let worker = thread::Builder::new()
                    .name("arem-taskbar-hit-test".into())
                    .spawn(move || {
                        if !taskbar_on && !custom_enabled {
                            return;
                        }
                        let _pixels = PhysicalPixels::enter();
                        let mut com: Option<Apartment> = if taskbar_on {
                            match Apartment::start_for(custom_enabled) {
                                Ok(apartment) => Some(apartment),
                                Err(_) => {
                                    tracing::warn!("Cannot initialize taskbar COM worker");
                                    return;
                                }
                            }
                        } else {
                            None
                        };
                        let mut probe = explorer::ExplorerProbe::default();
                        let client = if taskbar_on {
                            match client() {
                                Ok(client) => Some(client),
                                Err(_) => {
                                    tracing::warn!("Taskbar hit testing unavailable");
                                    if !custom_enabled {
                                        return;
                                    }
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        let mut view_cache = ViewCache::default();
                        let mut last_point = None;
                        let mut last_active = None;
                        let mut idle_policy = IdleProbePolicy::default();
                        let mut schedule = ExplorerSchedule::default();
                        let mut explorer_hit: Option<CustomHit> = None;
                        let mut custom_rev = 0u64;
                        let mut sent_custom_rev = 0u64;
                        let mut sent_taskbar = false;
                        let mut last_posted = None;
                        let mut custom_prepare = custom_prepare;
                        while !closed.load(Ordering::Acquire) {
                            let now = Instant::now();
                            let point = cursor();
                            let taskbar = if taskbar_on {
                                match (client.as_ref(), point) {
                                    (Some(client), Some(point)) => probe_at(client, &config, point),
                                    _ => None,
                                }
                            } else {
                                None
                            };
                            let mut view: Option<ExplorerView> = None;
                            let mut moving = false;
                            let mut explorer_foreground = false;
                            if custom_enabled {
                                explorer_foreground = explorer::foreground_is_explorer();
                                let target = if explorer_foreground {
                                    point.and_then(target_identity)
                                } else {
                                    None
                                };
                                view = if explorer_foreground {
                                    view_cache.update(point, target)
                                } else {
                                    view_cache.update(None, None)
                                };
                                moving = cursor_moved(last_point, point);
                                last_point = point;
                                if explorer_foreground
                                    && !maintain_view(
                                        view,
                                        &mut com,
                                        || match Apartment::start_for(custom_enabled) {
                                            Ok(apartment) => Some(apartment),
                                            Err(_) => {
                                                tracing::warn!(
                                                    "Cannot initialize taskbar COM worker"
                                                );
                                                None
                                            }
                                        },
                                        |view| probe.maintain(view),
                                    )
                                {
                                    return;
                                }
                                let moved = schedule.observe(
                                    if explorer_foreground { point } else { None },
                                    target,
                                );
                                if moved && explorer_hit.take().is_some() {
                                    custom_rev = custom_rev.wrapping_add(1);
                                }
                                if let Some(point) = point
                                    && schedule.wants_probe(now)
                                    && schedule.probe_allowed(now)
                                    && let Some(view) = view
                                {
                                    let started = Instant::now();
                                    schedule.begin(started);
                                    let hit = probe.probe(point, &config).and_then(|context| {
                                        CustomHit::new(&config, point, view, context)
                                    });
                                    let found = hit.is_some();
                                    if let Some(hit) = hit {
                                        explorer_hit = Some(hit);
                                        custom_rev = custom_rev.wrapping_add(1);
                                    }
                                    schedule.finish(Instant::now(), found);
                                }
                            }
                            if custom_enabled {
                                let active = view.is_some()
                                    || explorer_hit.is_some()
                                    || taskbar.is_some()
                                    || explorer_foreground;
                                if idle_policy.observe(active, now) {
                                    release_idle_com(taskbar_on, &mut com, || {
                                        probe.release_idle_resources()
                                    });
                                }
                            }
                            let active = taskbar.is_some() || explorer_hit.is_some();
                            // Keep throttled disarm messages while a press might still
                            // be held. The callback must remain available for its release.
                            if active {
                                last_active = Some(now);
                            }
                            // Active taskbar hits refresh their freshness stamp;
                            // an empty state is posted once when a hit clears.
                            let taskbar_changed = taskbar.is_some() || sent_taskbar;
                            let custom_changed = sent_custom_rev != custom_rev;
                            let disarm_due =
                                !active && disarm_post_due(last_active, last_posted, now);
                            if (taskbar_changed || custom_changed || disarm_due)
                                && !closed.load(Ordering::Acquire)
                            {
                                *found.lock().unwrap_or_else(PoisonError::into_inner) = Hits {
                                    taskbar,
                                    custom: explorer_hit.clone(),
                                };
                                if unsafe { PostThreadMessageW(id, UPDATE, WPARAM(0), LPARAM(0)) }
                                    .is_err()
                                {
                                    break;
                                }
                                sent_taskbar = taskbar.is_some();
                                sent_custom_rev = custom_rev;
                                last_posted = Some(now);
                                if last_active.is_some_and(|at| {
                                    now.saturating_duration_since(at) > DISARM_GRACE
                                }) {
                                    last_active = None;
                                }
                            }
                            let interval = wake_interval(
                                custom_enabled,
                                taskbar_on,
                                explorer_foreground,
                                view.is_some(),
                                moving,
                                schedule.probe_pending(),
                            );
                            if let Some(callback) = custom.as_ref() {
                                match request_rx.recv_timeout(interval) {
                                    Ok(CustomMessage::Prepare) => {
                                        if closed.load(Ordering::Acquire) {
                                            break;
                                        }
                                        if let Some(prepare) = custom_prepare.take() {
                                            let _ = std::panic::catch_unwind(
                                                std::panic::AssertUnwindSafe(prepare),
                                            );
                                        }
                                    }
                                    Ok(CustomMessage::Open(request)) => {
                                        if closed.load(Ordering::Acquire) {
                                            break;
                                        }
                                        if !ensure_com_for_custom_open(
                                            &mut com,
                                            &mut idle_policy,
                                            Instant::now(),
                                            || match Apartment::start_for(custom_enabled) {
                                                Ok(apartment) => Some(apartment),
                                                Err(_) => {
                                                    tracing::warn!(
                                                        "Cannot initialize taskbar COM worker"
                                                    );
                                                    None
                                                }
                                            },
                                        ) {
                                            fallback_to_view(&request.hit, request.release);
                                            break;
                                        }
                                        handle_custom(&config, callback, request, &mut probe);
                                        if closed.load(Ordering::Acquire) {
                                            break;
                                        }
                                    }
                                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                                }
                            } else {
                                thread::sleep(interval);
                            }
                        }
                    });
                if let Err(err) = worker {
                    let _ = ready.send(Err(err));
                    return;
                }
                if ready.send(Ok(id)).is_err() {
                    stopping.store(true, Ordering::Release);
                    return;
                }
                INPUT.with(|cell| {
                    cell.replace(Some(Input {
                        behavior,
                        hit: None,
                        custom: None,
                        pressed: None,
                        prepare: input_prepare,
                        send: Box::new(send),
                        custom_queue: custom_tx,
                        stopped: stopping.clone(),
                    }))
                });
                let mut listener = None;
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                    if msg.message != UPDATE {
                        continue;
                    }
                    let hits = latest
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    let armed =
                        INPUT.with(|cell| {
                            let mut borrow = cell.borrow_mut();
                            let input = borrow.as_mut().unwrap();
                            input.hit = hits.taskbar;
                            input.custom = hits.custom;
                            if input.pressed.as_ref().is_some_and(|pressed| {
                                pressed.at().elapsed() > Duration::from_secs(3)
                            }) {
                                input.pressed = None;
                            }
                            input.hit.is_some() || input.custom.is_some() || input.pressed.is_some()
                        });
                    if armed && listener.is_none() {
                        // Register only while a recent hit is available.
                        listener = Listener::arm()
                            .inspect_err(
                                |err| tracing::warn!(%err, "Cannot listen for taskbar clicks"),
                            )
                            .ok();
                    } else if !armed {
                        listener = None;
                    }
                }
                stopping.store(true, Ordering::Release);
                drop(listener);
                INPUT.with(|cell| cell.take());
            })?;
        let id = start
            .recv()
            .map_err(|_| WinError::Unavailable("taskbar listener unavailable"))??;
        Ok(Self { stopped, id })
    }
}

impl Drop for TaskbarListener {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}
