use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use arem_core::{BackdropStyle, IpcResponse, MenuContext, UiLocale};
use arem_win::pipe::PopupCancellation;
use arem_win::{
    PopupPlacement, PopupWindowAppearance, apply_popup_window_appearance, clamp_popup_rect,
    hide_window, move_and_show_popup,
};
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, RDW_INVALIDATE,
    RDW_NOERASE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST,
    IsWindow, IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageTimeoutW, SetForegroundWindow, SetWindowPos,
    WM_NULL,
};

use crate::i18n::{Message, Text};
use crate::menu_view::{
    ContextMenuSurface, MenuActivation, MenuModel, SubmenuEvent, SubmenuRequest, SurfaceMode,
};
use crate::settings::Settings;
use crate::theme::ParsedTheme;
use crate::{AppState, dispatch_action};

// Leave time for the reply to reach the Explorer hook before its two-minute deadline.
pub(crate) const REQUEST_LIFETIME: Duration = Duration::from_secs(110);
// Cold windows have a separate budget. Leave time for transport before the
// Explorer watchdog fires, even when the GPUI executor never polls the event.
const FIRST_SHOW: Duration = Duration::from_millis(1_200);
const SUBMENU_GAP: i32 = 4;

#[derive(Clone, Copy)]
enum Presentation {
    Visible(Instant),
    Expired,
    Cancelled,
}

pub(crate) struct PopupTicket {
    request_id: u64,
    cancel: Option<PopupCancellation>,
    first_deadline: Instant,
    deadline: Instant,
    // The UI and the pipe worker must agree which side won the first-show race.
    presentation: OnceLock<Presentation>,
    pub(crate) build_time: OnceLock<crate::diagnostics::BuildTime>,
    branches: OnceLock<Mutex<mpsc::Receiver<crate::branches::Fetch>>>,
}

impl PopupTicket {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(PopupCancellation::is_cancelled)
    }

    pub(crate) fn acknowledge(&self) -> bool {
        matches!(
            self.presentation.get_or_init(|| {
                if Instant::now() >= self.first_deadline {
                    Presentation::Expired
                } else if self
                    .cancel
                    .as_ref()
                    .is_some_and(|owner| !owner.mark_shown())
                {
                    Presentation::Cancelled
                } else {
                    Presentation::Visible(Instant::now())
                }
            }),
            Presentation::Visible(_)
        )
    }

    pub fn shown_at(&self) -> Option<Instant> {
        match self.presentation.get() {
            Some(Presentation::Visible(at)) => Some(*at),
            _ => None,
        }
    }

    pub(crate) fn pending(&self) -> bool {
        if self.presentation.get().is_none()
            && (Instant::now() >= self.first_deadline || self.cancelled())
        {
            self.expire();
        }
        self.presentation.get().is_none()
    }

    pub(crate) fn expire(&self) {
        let _ = self.presentation.get_or_init(|| {
            if self.cancelled() {
                Presentation::Cancelled
            } else {
                Presentation::Expired
            }
        });
    }

    pub(crate) fn closed(&self) -> IpcResponse {
        let request_id = self.request_id;
        if matches!(self.presentation.get(), Some(Presentation::Expired)) && !self.cancelled() {
            IpcResponse::FallbackNative {
                request_id,
                reason: "Arem menu did not appear in time".into(),
            }
        } else {
            IpcResponse::Dismissed { request_id }
        }
    }

    pub(crate) fn first_deadline(&self) -> Instant {
        self.first_deadline
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    #[cfg(test)]
    fn wait(&self, receiver: &mpsc::Receiver<IpcResponse>, stopping: &AtomicBool) -> IpcResponse {
        self.wait_with_submenus(receiver, stopping, &mut |_| vec![])
    }

    pub fn wait_with_submenus(
        &self,
        receiver: &mpsc::Receiver<IpcResponse>,
        stopping: &AtomicBool,
        load: &mut arem_win::pipe::BranchLoader<'_>,
    ) -> IpcResponse {
        loop {
            if stopping.load(Ordering::Acquire) || Instant::now() >= self.deadline {
                self.expire();
                return self.closed();
            }
            let deadline = if self.pending() {
                self.first_deadline
            } else if self.shown_at().is_some() {
                self.deadline
            } else {
                return self.closed();
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if self.shown_at().is_some()
                && !self.cancelled()
                && let Some(requests) = self.branches.get()
                && let Ok(fetch) = requests
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .try_recv()
            {
                if let Ok(response) = receiver.try_recv() {
                    return response;
                }
                let _ = fetch.reply.try_send(load(fetch.index));
                continue;
            }
            let interval = if self.branches.get().is_some() {
                16
            } else {
                50
            };
            match receiver.recv_timeout(remaining.min(Duration::from_millis(interval))) {
                Ok(response) => return response,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return self.closed(),
            }
        }
    }
}

pub(crate) struct PopupReply {
    pub ticket: Arc<PopupTicket>,
    sender: Option<mpsc::SyncSender<IpcResponse>>,
}

impl PopupReply {
    pub fn new(request_id: u64) -> (Self, mpsc::Receiver<IpcResponse>) {
        Self::with_timeout(request_id, FIRST_SHOW)
    }

    fn with_timeout(request_id: u64, first_show: Duration) -> (Self, mpsc::Receiver<IpcResponse>) {
        let now = Instant::now();
        let (sender, receiver) = mpsc::sync_channel(1);
        (
            Self {
                ticket: Arc::new(PopupTicket {
                    request_id,
                    cancel: PopupCancellation::open(request_id),
                    first_deadline: now + first_show,
                    deadline: now + REQUEST_LIFETIME,
                    presentation: OnceLock::new(),
                    build_time: OnceLock::new(),
                    branches: OnceLock::new(),
                }),
                sender: Some(sender),
            },
            receiver,
        )
    }

    pub fn deadline(&self) -> Instant {
        self.ticket.deadline
    }

    pub fn pending(&self) -> bool {
        self.ticket.pending()
    }

    pub fn fallback(self, reason: impl Into<String>) {
        self.finish(|request_id| IpcResponse::FallbackNative {
            request_id,
            reason: reason.into(),
        });
    }

    fn finish(mut self, response: impl FnOnce(u64) -> IpcResponse) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(response(self.ticket.request_id));
        }
    }
}

impl Drop for PopupReply {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(self.ticket.closed());
        }
    }
}

type ActivationCallback = Box<dyn FnOnce(MenuActivation, Option<PopupReply>, &mut App)>;

struct PopupCompletion {
    reply: Option<PopupReply>,
    on_activation: ActivationCallback,
}

struct PopupRequest {
    model: MenuModel,
    cursor: (i32, i32),
    completion: PopupCompletion,
    deadline: Instant,
}

#[derive(Default)]
pub(crate) struct PopupWindows {
    warm: Option<WarmPopup>,
    pending: Option<PopupRequest>,
    opening: bool,
    cleanup: Option<Task<()>>,
    last_request: Option<Instant>,
    frequent: bool,
}

impl PopupWindows {
    pub fn idle(&self) -> bool {
        self.warm.is_none() && self.pending.is_none() && !self.opening
    }

    pub fn frequent(&self) -> bool {
        self.frequent
    }

    fn retention(&mut self, now: Instant, probe: bool) -> Duration {
        if probe {
            self.frequent = false;
            return PROBE_TIME;
        }
        self.frequent = self
            .last_request
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) <= BURST_TIME);
        if self.frequent {
            BURST_TIME
        } else {
            SINGLE_TIME
        }
    }
}

#[derive(Clone)]
struct WarmPopup {
    root: WarmWindow,
    // The second surface is only needed when a branch actually opens.
    submenu: Rc<OnceCell<WarmWindow>>,
    session: Rc<RefCell<Option<Rc<PopupSession>>>>,
}

#[derive(Clone)]
struct WarmWindow {
    handle: AnyWindowHandle,
    surface: WeakEntity<ContextMenuSurface>,
    native: Rc<NativePopup>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visibility {
    Hidden,
    Showing,
    Removed,
}

struct NativePopup {
    hwnd_raw: isize,
    backdrop: BackdropStyle,
    appearance: Cell<PopupWindowAppearance>,
    visibility: Cell<Visibility>,
}

impl NativePopup {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd_raw as _)
    }

    fn exists(&self) -> bool {
        self.visibility.get() != Visibility::Removed && self.is_window()
    }

    fn is_window(&self) -> bool {
        unsafe { IsWindow(Some(self.hwnd())) }.as_bool()
    }

    // Call from deferred tasks. Style changes can synchronously dispatch window messages.
    fn apply_style(&self, appearance: PopupWindowAppearance) {
        if let Err(err) = apply_popup_window_appearance(self.hwnd_raw, appearance) {
            tracing::debug!(%err, "Some Windows popup styles are unavailable");
        }
        self.appearance.set(appearance);
    }
}

struct PopupSession {
    completion: RefCell<Option<PopupCompletion>>,
    branches: Weak<crate::branches::Branches>,
    origin: Cell<HWND>,
    root: Rc<NativePopup>,
    submenu: Rc<OnceCell<WarmWindow>>,
    submenu_generation: Cell<u64>,
    deadline: Instant,
}

impl PopupSession {
    fn child(&self) -> Option<&Rc<NativePopup>> {
        self.submenu.get().map(|window| &window.native)
    }

    fn is_open(&self) -> bool {
        self.completion.borrow().is_some()
    }

    fn cancelled_by_owner(&self) -> bool {
        self.completion
            .borrow()
            .as_ref()
            .and_then(|c| c.reply.as_ref())
            .is_some_and(|reply| reply.ticket.cancelled())
    }

    fn can_present(&self) -> bool {
        self.completion
            .borrow()
            .as_ref()
            .is_some_and(|completion| completion.reply.as_ref().is_none_or(PopupReply::pending))
    }

    fn acknowledge(&self) -> bool {
        self.completion.borrow().as_ref().is_some_and(|completion| {
            completion
                .reply
                .as_ref()
                .is_none_or(|reply| reply.ticket.acknowledge())
        })
    }

    fn discard(&self) {
        if let Some(branches) = self.branches.upgrade() {
            branches.close();
        }
        drop(self.completion.take());
    }

    fn dismiss(&self, cx: &mut App) {
        if let Some(completion) = self.completion.take() {
            drop(completion);
            self.hide_deferred(cx, None);
        }
    }

    fn activate(&self, activation: MenuActivation, cx: &mut App) {
        if self.cancelled_by_owner() || Instant::now() >= self.deadline {
            self.dismiss(cx);
            return;
        }
        if let Some(completion) = self.completion.take() {
            self.hide_deferred(cx, Some((activation, completion)));
        }
    }

    fn hide_deferred(&self, cx: &App, pending: Option<(MenuActivation, PopupCompletion)>) {
        if let Some(branches) = self.branches.upgrade() {
            branches.close();
        }
        let origin = self.origin.get();
        let windows = [self.child().cloned(), Some(self.root.clone())];
        for native in windows.iter().flatten() {
            native.visibility.set(Visibility::Hidden);
        }
        cx.spawn(async move |cx| {
            // Explorer can start editing a filename as soon as it receives
            // InvokeNative. Hiding an active popup afterwards cancels that edit.
            if let Some((MenuActivation::Native { .. }, completion)) = &pending
                && completion.reply.is_some()
                && windows
                    .iter()
                    .flatten()
                    .all(|w| w.visibility.get() == Visibility::Hidden)
            {
                restore_menu_origin(origin);
            }
            for native in windows.into_iter().flatten() {
                // A newer session may already be using one of these HWNDs.
                if native.visibility.get() == Visibility::Hidden && native.exists() {
                    hide_window(native.hwnd_raw);
                }
            }
            if let Some((activation, completion)) = pending {
                cx.update(|cx| (completion.on_activation)(activation, completion.reply, cx));
            }
        })
        .detach();
    }

    fn submenu_is_current(&self, generation: u64) -> bool {
        self.is_open() && self.submenu_generation.get() == generation
    }

    // Called from a deferred task when only the submenu is closing.
    fn hide_submenu(&self) {
        let Some(child) = self.child() else { return };
        if child.visibility.get() != Visibility::Showing || !child.exists() {
            return;
        }
        let hwnd = child.hwnd();
        if unsafe { GetForegroundWindow() } == hwnd && self.root.exists() {
            let _ = unsafe { SetForegroundWindow(self.root.hwnd()) };
        }
        child.visibility.set(Visibility::Hidden);
        hide_window(child.hwnd_raw);
    }
}

// Activation of a window on another input queue is asynchronous. Let
// Explorer acknowledge the switch while its menu wait still handles sends.
fn restore_menu_origin(origin: HWND) {
    let foreground = unsafe { GetForegroundWindow() };
    if !belongs_to_arem(foreground) || origin.is_invalid() || foreground == origin {
        return; // The user may already have switched to another application.
    }
    unsafe {
        if IsWindow(Some(origin)).as_bool() && SetForegroundWindow(origin).as_bool() {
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
    }
}

fn belongs_to_arem(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
}

impl WarmWindow {
    fn update<R>(
        &self,
        cx: &mut App,
        update: impl FnOnce(&mut ContextMenuSurface, &mut Window, &mut Context<ContextMenuSurface>) -> R,
    ) -> Option<R> {
        self.handle
            .update(cx, |_, window, cx| {
                self.surface
                    .update(cx, |surface, cx| update(surface, window, cx))
            })
            .ok()?
            .ok()
    }

    fn destroy(self, cx: &App) {
        self.native.visibility.set(Visibility::Removed);
        cx.spawn(async move |cx| {
            if self.native.is_window() {
                hide_window(self.native.hwnd_raw);
            }
            cx.update(|cx| {
                let _ = self
                    .handle
                    .update(cx, |_, window, _| window.remove_window());
            });
        })
        .detach();
    }
}

impl WarmPopup {
    async fn child_window(
        &self,
        session: &PopupSession,
        generation: u64,
        layout: PopupLayout,
        model: &MenuModel,
        cx: &AsyncApp,
    ) -> Option<&WarmWindow> {
        if !session.submenu_is_current(generation) {
            return None;
        }
        if let Some(child) = self.submenu.get() {
            return Some(child);
        }
        let opening = cx.update(|cx| create_warm_window(layout, model.theme, model.locale, cx));
        match opening.await {
            Ok(child) => {
                // A new mouse hit or a root dismissal can supersede this request
                // while GPUI builds the HWND. Never show the stale window.
                if !session.submenu_is_current(generation) || !self.root.native.exists() {
                    cx.update(|cx| child.destroy(cx));
                    return None;
                }
                if let Err(extra) = self.submenu.set(child) {
                    cx.update(|cx| extra.destroy(cx));
                }
                self.submenu.get()
            }
            Err(error) => {
                if session.submenu_is_current(generation) {
                    tracing::warn!(error = %error.get(model.locale), "Cannot open submenu");
                    cx.update(|cx| close_submenu(&self.root, cx));
                }
                None
            }
        }
    }

    // Return the request if this window cannot be reused for it.
    fn try_present(&self, request: PopupRequest, cx: &mut App) -> Option<PopupRequest> {
        let theme = request.model.theme;
        if self.root.native.backdrop != theme.popup_backdrop()
            || !self.root.native.exists()
            || self
                .submenu
                .get()
                .is_some_and(|child| !child.native.exists())
        {
            return Some(request);
        }
        let layout = PopupLayout::new(&request.model, request.cursor);
        // Keep ownership of the request if GPUI can no longer update this handle.
        let mut request = Some(request);
        let mounted = self.root.update(cx, |surface, window, cx| {
            let PopupRequest {
                mut model,
                completion,
                deadline,
                ..
            } = request.take().expect("popup request is mounted once");
            self.root.native.visibility.set(Visibility::Showing);
            if let Some(child) = self.submenu.get() {
                child.native.visibility.set(Visibility::Hidden);
            }
            let session = Rc::new(PopupSession {
                completion: RefCell::new(Some(completion)),
                branches: model
                    .branches
                    .as_ref()
                    .map(Rc::downgrade)
                    .unwrap_or_default(),
                origin: Cell::new(HWND::default()),
                root: self.root.native.clone(),
                submenu: self.submenu.clone(),
                submenu_generation: Cell::new(0),
                deadline,
            });
            let mode = SurfaceMode::Popup(Rc::new({
                let session = session.clone();
                let popup = self.clone();
                move |request, cx| popup.change_submenu(&session, layout, request, cx)
            }));
            model.work_size = Some(layout.work_size);
            surface.reset_popup(
                model,
                mode,
                {
                    let session = session.clone();
                    move |activation, _, cx| session.activate(activation, cx)
                },
                window,
                cx,
            );
            session
        });
        if let Some(session) = mounted {
            if let Some(old) = self.session.replace(Some(session.clone())) {
                old.discard();
            }
            show_popup(session, layout.base, popup_appearance(theme), cx);
        }
        request
    }

    fn change_submenu(
        &self,
        session: &Rc<PopupSession>,
        layout: PopupLayout,
        request: Option<SubmenuRequest>,
        cx: &App,
    ) {
        let generation = session.submenu_generation.get().wrapping_add(1);
        session.submenu_generation.set(generation);
        let session = session.clone();
        let popup = self.clone();
        cx.spawn(async move |cx| {
            if !session.submenu_is_current(generation) {
                return;
            }
            let Some(request) = request else {
                session.hide_submenu();
                return;
            };
            let Some(child) = popup
                .child_window(&session, generation, layout, &request.model, cx)
                .await
            else {
                return;
            };
            let focus = request.focus;
            let anchor = SubmenuAnchor::new(layout, request.row_y, request.column);
            let on_event = Rc::new({
                let session = session.clone();
                let root = popup.root.clone();
                move |event, cx: &mut App| {
                    let session = session.clone();
                    let root = root.clone();
                    cx.spawn(async move |cx| {
                        if !session.submenu_is_current(generation) {
                            return;
                        }
                        match event {
                            SubmenuEvent::Back => cx.update(|cx| close_submenu(&root, cx)),
                            SubmenuEvent::Resize(size) => {
                                if !show_submenu(
                                    &session,
                                    generation,
                                    anchor.placement(size),
                                    false,
                                ) && session.submenu_is_current(generation)
                                {
                                    cx.update(|cx| close_submenu(&root, cx));
                                }
                            }
                        }
                    })
                    .detach();
                }
            });
            let size = cx.update(|cx| {
                child.update(cx, |surface, window, cx| {
                    surface.reset_submenu(
                        request,
                        anchor.side_width(),
                        on_event,
                        {
                            let session = session.clone();
                            move |activation, _, cx| {
                                if session.submenu_is_current(generation) {
                                    session.activate(activation, cx);
                                }
                            }
                        },
                        window,
                        cx,
                    )
                })
            });
            if !size.is_some_and(|size| {
                show_submenu(&session, generation, anchor.placement(size), focus)
            }) && session.submenu_is_current(generation)
            {
                cx.update(|cx| close_submenu(&popup.root, cx));
            }
        })
        .detach();
    }

    fn destroy(self, cx: &App) {
        if let Some(session) = self.session.take() {
            session.discard();
        }
        if let Some(child) = self.submenu.get() {
            child.clone().destroy(cx);
        }
        self.root.destroy(cx);
    }
}

fn close_submenu(root: &WarmWindow, cx: &mut App) {
    root.update(cx, |surface, window, cx| {
        surface.close_submenu(cx);
        surface.focus(window, cx);
    });
}

// Create GPU surfaces only on demand. One cancellable timer per root
// keeps consecutive opens fast and releases both windows after inactivity.
const PROBE_TIME: Duration = Duration::from_secs(4);
const SINGLE_TIME: Duration = Duration::from_secs(12);
const BURST_TIME: Duration = Duration::from_secs(30);

fn schedule_cleanup(state: &Entity<AppState>, cx: &mut App) {
    let retention = state.update(cx, |s, _| {
        s.popup.retention(Instant::now(), s.popup.pending.is_none())
    });
    let weak = state.downgrade();
    let executor = cx.background_executor().clone();
    let cleanup = cx.spawn(async move |cx| {
        loop {
            executor.timer(retention).await;
            let Some(state) = weak.upgrade() else { return };
            let done = cx.update(|cx| {
                let popup = &state.read(cx).popup;
                let Some(warm) = popup.warm.as_ref() else {
                    return !popup.opening;
                };
                if popup.opening
                    || popup.pending.is_some()
                    || warm.root.native.visibility.get() != Visibility::Hidden
                    || warm
                        .submenu
                        .get()
                        .is_some_and(|child| child.native.visibility.get() != Visibility::Hidden)
                    || warm.session.borrow().as_ref().is_some_and(|s| s.is_open())
                {
                    return false;
                }
                if let Some(pair) = state.update(cx, |s, _| s.popup.warm.take()) {
                    pair.destroy(cx);
                }
                if let Some(bridge) = &state.read(cx).bridge {
                    bridge.graphics.store(false, Ordering::Release);
                }
                crate::icon_cache::release_native_icons(cx);
                true
            });
            if done {
                break;
            }
        }
    });
    state.update(cx, |s, _| s.popup.cleanup = Some(cleanup));
}

pub(crate) fn shutdown(state: &Entity<AppState>, cx: &mut App) {
    let warm = state.update(cx, |state, _| {
        state.popup.cleanup = None;
        drop(state.popup.pending.take());
        state.popup.warm.take()
    });
    if let Some(warm) = warm {
        warm.destroy(cx);
    }
}

// A single eligible Explorer probe may race the complete menu. Start only
// hidden surfaces here. The real request owns placement, visibility and focus.
pub(crate) fn prepare(state: &Entity<AppState>, cx: &mut App) {
    let current = state.read(cx);
    if !current.popup.idle() || !current.runtime_enabled || current.stopping.load(Ordering::Acquire)
    {
        return;
    }
    if let Err(error) = crate::lifecycle::ensure_graphics(cx) {
        if let Some(bridge) = &current.bridge {
            bridge.graphics.store(false, Ordering::Release);
        }
        tracing::debug!(%error, "Could not prepare graphics");
        return;
    }
    let settings = &current.applied;
    let model = MenuModel::empty(
        ParsedTheme::new(&settings.core.theme, &settings.appearance),
        settings.core.behavior.locale,
    );
    schedule_cleanup(state, cx);
    create_root_window(state, &model, arem_win::cursor_pos(), cx);
}

pub(crate) fn open_live(
    state: &Entity<AppState>,
    settings: Settings,
    mut context: MenuContext,
    reply: PopupReply,
    cx: &mut App,
) {
    let weak = state.downgrade();
    let start = Instant::now();
    let mut model = MenuModel::from_shell(&settings, &context);
    let _ = reply.ticket.build_time.set(crate::diagnostics::BuildTime {
        start,
        end: Instant::now(),
        cold: state
            .read(cx)
            .popup
            .warm
            .as_ref()
            .is_none_or(|pair| pair.session.borrow().is_none()),
    });
    let recording = state
        .read(cx)
        .inspection
        .begin(Arc::downgrade(&reply.ticket), &context);
    // Custom actions need the selection and view, never a second copy of
    // the HMENU tree. Move the original tree into the lazy resolver.
    let native_items = std::mem::take(&mut context.native_items);
    if native_items.iter().any(|item| item.deferred) {
        let (send, receive) = mpsc::channel();
        let _ = reply.ticket.branches.set(Mutex::new(receive));
        model.branches = Some(Rc::new(crate::branches::Branches::new(
            settings,
            MenuContext {
                native_items,
                ..context.clone()
            },
            send,
            recording,
        )));
    }
    if model.menu.entries.is_empty()
        && !model.menu.quick_actions.iter().any(|action| action.enabled)
    {
        reply.fallback("Arem resolved an empty menu");
        return;
    }
    let cursor = (context.cursor_x, context.cursor_y);
    open(
        state,
        model,
        cursor,
        Some(reply),
        move |activation, reply, cx| {
            let Some(reply) = reply else { return };
            if reply.ticket.shown_at().is_none()
                || reply.ticket.cancelled()
                || Instant::now() >= reply.deadline()
            {
                return;
            }
            match activation {
                MenuActivation::Dismissed => drop(reply),
                MenuActivation::Native { command_id, .. } => {
                    reply.finish(|request_id| IpcResponse::InvokeNative {
                        request_id,
                        command_id,
                    });
                }
                MenuActivation::Custom {
                    rule_id,
                    title,
                    action,
                } => {
                    let Some(state) = weak.upgrade() else { return };
                    // The hook can close its request as soon as Studio accepts the click.
                    reply.finish(|request_id| IpcResponse::ExecutedCustom {
                        request_id,
                        item_id: rule_id,
                    });
                    let task = dispatch_action(&state, action, context, cx);
                    cx.spawn(async move |cx| {
                        if let Err(err) = task.await {
                            tracing::warn!(%title, %err, "Could not run the menu action");
                            cx.update(|cx| {
                                AppState::report(&state, Text::CommandFailed, err, true, cx)
                            });
                        }
                    })
                    .detach();
                }
            }
        },
        cx,
    );
}

pub(crate) fn open_taskbar(
    state: &Entity<AppState>,
    settings: &Settings,
    context: MenuContext,
    cx: &mut App,
) {
    let weak = state.downgrade();
    let model = MenuModel::new(settings, &context);
    open(
        state,
        model,
        (context.cursor_x, context.cursor_y),
        None,
        move |activation, _, cx| {
            let MenuActivation::Custom { action, .. } = activation else {
                return;
            };
            let Some(state) = weak.upgrade() else { return };
            if state.read(cx).taskbar.is_none() {
                return;
            }
            let task = dispatch_action(&state, action, context, cx);
            cx.spawn(async move |cx| {
                if let Err(err) = task.await {
                    cx.update(|cx| AppState::report(&state, Text::CommandFailed, err, true, cx));
                }
            })
            .detach();
        },
        cx,
    );
}

pub(crate) fn open_preview(
    state: &Entity<AppState>,
    settings: &Settings,
    context: &MenuContext,
    feedback: impl FnOnce(MenuActivation, &mut App) + 'static,
    cx: &mut App,
) {
    open(
        state,
        MenuModel::new(settings, context),
        (context.cursor_x, context.cursor_y),
        None,
        move |activation, _, cx| feedback(activation, cx),
        cx,
    );
}

fn open(
    state: &Entity<AppState>,
    model: MenuModel,
    cursor: (i32, i32),
    reply: Option<PopupReply>,
    on_activation: impl FnOnce(MenuActivation, Option<PopupReply>, &mut App) + 'static,
    cx: &mut App,
) {
    if state.read(cx).stopping.load(Ordering::Acquire) {
        return;
    }
    if let Err(error) = crate::lifecycle::ensure_graphics(cx) {
        if let Some(reply) = reply {
            reply.fallback("Arem graphics unavailable");
        }
        AppState::report(state, Text::PopupFailed, error.to_string(), true, cx);
        return;
    }
    let deadline = reply
        .as_ref()
        .map_or_else(|| Instant::now() + REQUEST_LIFETIME, PopupReply::deadline);
    state.update(cx, |state, _| {
        state.popup.pending = Some(PopupRequest {
            model,
            cursor,
            completion: PopupCompletion {
                reply,
                on_activation: Box::new(on_activation),
            },
            deadline,
        });
    });
    schedule_cleanup(state, cx);
    present_pending(state, cx);
}

fn present_pending(state: &Entity<AppState>, cx: &mut App) {
    if state.read(cx).popup.opening {
        return;
    }
    let Some(mut request) = state.update(cx, |state, _| state.popup.pending.take()) else {
        return;
    };
    if Instant::now() >= request.deadline
        || request
            .completion
            .reply
            .as_ref()
            .is_some_and(|reply| !reply.pending())
    {
        return;
    }

    let warm = state.read(cx).popup.warm.clone();
    if let Some(warm) = warm {
        let Some(unused) = warm.try_present(request, cx) else {
            return;
        };
        request = unused;
        state.update(cx, |state, _| state.popup.warm = None);
        warm.destroy(cx);
    }
    create_root_window(state, &request.model, request.cursor, cx);
    state.update(cx, |state, _| state.popup.pending = Some(request));
}

fn create_root_window(
    state: &Entity<AppState>,
    model: &MenuModel,
    cursor: (i32, i32),
    cx: &mut App,
) {
    let theme = model.theme;
    let layout = PopupLayout::new(model, cursor);
    state.update(cx, |state, _| state.popup.opening = true);
    let root = create_warm_window(layout, theme, model.locale, cx);
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        let root = root.await;
        cx.update(|cx| {
            let result = root.map(|root| WarmPopup {
                root,
                submenu: Rc::default(),
                session: Rc::default(),
            });
            finish_root_window(weak, result, cx);
        });
    })
    .detach();
}

fn open_transparent_popup_window(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<ContextMenuSurface> + 'static,
) -> Task<Result<WindowHandle<gpui_kit::base::Root>>> {
    cx.open_window(options, |window, cx| {
        window.set_window_title("Arem Menu");
        let view = build(window, cx);
        cx.new(|cx| gpui_kit::base::Root::new(view, window, cx).bg(transparent_black()))
    })
}

fn create_warm_window(
    layout: PopupLayout,
    theme: ParsedTheme,
    locale: UiLocale,
    cx: &mut App,
) -> Task<Result<WarmWindow, Message>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(logical_bounds(layout.base))),
        display_id: layout.display_id,
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        focus: false,
        show: false,
        window_background: background(theme.popup_backdrop()),
        ..WindowOptions::default()
    };
    let built = Rc::new(RefCell::new(None));
    let opening = open_transparent_popup_window(options, cx, {
        let built = built.clone();
        move |window, cx| {
            let surface = cx.new(|cx| {
                ContextMenuSurface::new(
                    MenuModel::empty(theme, locale),
                    SurfaceMode::Popup(Rc::new(|_, _| {})),
                    |_, _, _| {},
                    window,
                    cx,
                )
            });
            built.replace(native_hwnd_raw(window).map(|hwnd| (hwnd, surface.downgrade())));
            surface
        }
    });

    cx.spawn(async move |cx| {
        let handle = opening
            .await
            .map_err(|err| Message::from(err.to_string()))?;
        let Some((hwnd_raw, surface)) = built.take() else {
            cx.update(|cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
            return Err(Text::MissingPopupHandle.into());
        };
        let appearance = popup_appearance(theme);
        let native = Rc::new(NativePopup {
            hwnd_raw,
            backdrop: appearance.backdrop,
            appearance: Cell::new(appearance),
            visibility: Cell::new(Visibility::Hidden),
        });
        native.apply_style(appearance);
        Ok(WarmWindow {
            handle: handle.into(),
            surface,
            native,
        })
    })
}

fn finish_root_window(
    state: WeakEntity<AppState>,
    result: Result<WarmPopup, Message>,
    cx: &mut App,
) {
    let Some(state) = state.upgrade() else {
        if let Ok(warm) = result {
            warm.destroy(cx);
        }
        return;
    };
    state.update(cx, |state, _| state.popup.opening = false);
    if state.read(cx).stopping.load(Ordering::Acquire) {
        if let Ok(warm) = result {
            warm.destroy(cx);
        }
        return;
    }
    match result {
        Ok(warm) => {
            state.update(cx, |state, _| state.popup.warm = Some(warm));
            present_pending(&state, cx);
        }
        Err(err) => {
            let locale = state.read(cx).applied.core.behavior.locale;
            let pending = state.update(cx, |state, _| state.popup.pending.take());
            if let Some(pending) = pending {
                if let Some(reply) = pending.completion.reply {
                    reply.fallback(format!(
                        "{} · {}",
                        Text::PopupFailed.get(locale),
                        err.get(locale)
                    ));
                }
                tracing::warn!(error = %err.get(locale), "Could not open the popup");
                AppState::report(&state, Text::PopupFailed, err, true, cx);
            } else {
                tracing::debug!(error = %err.get(locale), "Could not prewarm the popup");
            }
        }
    }
}

#[derive(Clone, Copy)]
struct PopupLayout {
    base: PopupPlacement,
    work_area: RECT,
    work_size: (f32, f32),
    display_id: Option<DisplayId>,
}

impl PopupLayout {
    fn new(model: &MenuModel, (x, y): (i32, i32)) -> Self {
        let scale = clamp_popup_rect(x, y, 1., 1.).scale_factor;
        let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work_area = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool()
            && info.rcWork.right > info.rcWork.left
            && info.rcWork.bottom > info.rcWork.top
        {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1),
                bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1),
            }
        };
        let work_size = (
            (work_area.right - work_area.left) as f32 / scale,
            (work_area.bottom - work_area.top) as f32 / scale,
        );
        let (width, height) = model.root_layout(Some(work_size)).size;
        let base = clamp_popup_rect(x, y, width, height);
        Self {
            base,
            work_area,
            work_size,
            display_id: (!monitor.is_invalid()).then(|| DisplayId::new(monitor.0 as u64)),
        }
    }
}

#[derive(Clone, Copy)]
struct SubmenuAnchor {
    layout: PopupLayout,
    row_y: f32,
}

impl SubmenuAnchor {
    fn new(mut layout: PopupLayout, row_y: f32, column: Option<(f32, f32)>) -> Self {
        // A submenu at the outer edge of the whole window would require
        // crossing other hover targets. Anchor to the active column instead.
        if let Some((left, right)) = column {
            let base = &mut layout.base;
            let physical = |x: f32| (x * base.scale_factor).round() as i32;
            let left = physical(left).clamp(0, base.width - 1);
            let right = physical(right).clamp(left + 1, base.width);
            base.x += left;
            base.width = right - left;
        }
        Self { layout, row_y }
    }

    fn side_width(self) -> f32 {
        let root = self.layout.base;
        let work = self.layout.work_area;
        let side = (root.x - work.left).max(work.right - root.x - root.width);
        (side - SUBMENU_GAP).max(0) as f32 / root.scale_factor
    }

    fn placement(self, size: (f32, f32)) -> PopupPlacement {
        submenu_placement(self.layout.base, self.layout.work_area, self.row_y, size)
    }
}

fn needs_placement(showing: bool, rect: Option<RECT>, placement: PopupPlacement) -> bool {
    !showing
        || rect.is_none_or(|r| {
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
                != (placement.x, placement.y, placement.width, placement.height)
        })
}

// Call from deferred tasks after updating the GPUI surface.
fn show_submenu(
    session: &PopupSession,
    generation: u64,
    placement: PopupPlacement,
    focus: bool,
) -> bool {
    let Some(native) = session.child() else {
        return false;
    };
    if !session.submenu_is_current(generation) || !native.exists() {
        return false;
    }
    let hwnd = native.hwnd();
    let mut rect = RECT::default();
    let showing = native.visibility.get() == Visibility::Showing
        && unsafe { IsWindowVisible(hwnd) }.as_bool();
    let current = unsafe { GetWindowRect(hwnd, &mut rect) }.ok().map(|_| rect);
    if needs_placement(showing, current, placement)
        && let Err(err) = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
    {
        tracing::warn!(%err, "Could not position the submenu");
        return false;
    }
    // A resize replaces the swap-chain buffers. Ask GPUI to paint the new
    // content now, without clearing to a class brush or waiting for vsync.
    // Both positioning and painting can synchronously dispatch GPUI events.
    if !session.submenu_is_current(generation) {
        return false;
    }
    native.visibility.set(Visibility::Showing);
    let _ = unsafe {
        RedrawWindow(
            Some(hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_NOERASE,
        )
    };
    if focus
        && session.submenu_is_current(generation)
        && unsafe { GetForegroundWindow() } == session.root.hwnd()
    {
        let _ = unsafe { SetForegroundWindow(hwnd) };
    }
    true
}

fn show_popup(
    session: Rc<PopupSession>,
    placement: PopupPlacement,
    appearance: PopupWindowAppearance,
    cx: &App,
) {
    let timer = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        if !session.is_open() {
            return;
        }
        if Instant::now() >= session.deadline || !session.can_present() {
            cx.update(|cx| session.dismiss(cx));
            return;
        }
        for native in std::iter::once(&session.root).chain(session.child()) {
            if native.appearance.get() != appearance && native.exists() {
                native.apply_style(appearance);
            }
        }
        if !session.can_present() {
            cx.update(|cx| session.dismiss(cx));
            return;
        }
        let origin = unsafe { GetForegroundWindow() };
        session.origin.set(origin);
        let buttons = popup_buttons();
        // These Win32 calls can synchronously run GPUI handlers. No App borrow is held here.
        if let Err(err) = move_and_show_popup(
            session.root.hwnd_raw,
            placement.x,
            placement.y,
            placement.width,
            placement.height,
        ) {
            tracing::warn!(%err, "Could not position the popup");
            if let Some(completion) = session.completion.take() {
                if let Some(reply) = completion.reply {
                    reply.fallback(format!("Popup placement failed: {err}"));
                }
                cx.update(|cx| session.hide_deferred(cx, None));
            }
            return;
        }
        if !unsafe { IsWindowVisible(session.root.hwnd()) }.as_bool() {
            if let Some(completion) = session.completion.take() {
                if let Some(reply) = completion.reply {
                    reply.fallback("Arem menu window is hidden");
                }
                cx.update(|cx| session.hide_deferred(cx, None));
            }
            return;
        }
        if !session.acknowledge() {
            // A timed-out request must never take focus from the fallback menu.
            cx.update(|cx| session.dismiss(cx));
            return;
        }
        let _ = unsafe { SetForegroundWindow(session.root.hwnd()) };
        // The child HWND may still be visible from the previous request.
        if let Some(child) = session.child()
            && child.visibility.get() == Visibility::Hidden
            && child.exists()
        {
            hide_window(child.hwnd_raw);
        }
        watch_popup(&session, origin, buttons, &timer, cx).await;
    })
    .detach();
}

async fn watch_popup(
    session: &PopupSession,
    origin: HWND,
    mut buttons: [i16; 4],
    timer: &BackgroundExecutor,
    cx: &AsyncApp,
) {
    let root_hwnd = session.root.hwnd();
    let mut was_foreground = unsafe { GetForegroundWindow() } == root_hwnd;
    let mut internal_switch = None;
    while session.is_open() {
        timer.timer(Duration::from_millis(32)).await;
        if !session.is_open() {
            break;
        }
        let submenu_hwnd = session
            .child()
            .filter(|child| child.visibility.get() == Visibility::Showing)
            .map(|child| child.hwnd());
        let foreground = unsafe { GetForegroundWindow() };
        let active = foreground == root_hwnd || submenu_hwnd == Some(foreground);
        was_foreground |= active;
        let next = popup_buttons();
        let [left, right, middle, escape] = button_presses(buttons, next);
        let clicked_outside = (left || right || middle) && {
            let cursor = arem_win::cursor_pos();
            let cursor_inside_any = cursor_inside(root_hwnd, cursor)
                || submenu_hwnd.is_some_and(|hwnd| cursor_inside(hwnd, cursor));
            !cursor_inside_any
        };
        let lost_foreground = !active
            && !foreground.is_invalid()
            && (was_foreground || !origin.is_invalid() && foreground != origin);
        // During a click on a tool window Windows may briefly activate the
        // other GPUI window first. Allow the popup to finish that transition.
        // Outside clicks, Escape and switching to another app still win immediately.
        let dismiss_for_focus = should_dismiss_for_focus(
            lost_foreground,
            lost_foreground && belongs_to_arem(foreground),
            &mut internal_switch,
            Instant::now(),
        );
        if !session.root.exists()
            || Instant::now() >= session.deadline
            || session.cancelled_by_owner()
            || dismiss_for_focus
            || clicked_outside
            // A focused menu handles Esc one level at a time in GPUI.
            || (escape && !active)
        {
            cx.update(|cx| session.dismiss(cx));
            break;
        }
        buttons = next;
    }
}

fn should_dismiss_for_focus(
    lost_foreground: bool,
    internal: bool,
    since: &mut Option<Instant>,
    now: Instant,
) -> bool {
    if !lost_foreground {
        *since = None;
        return false;
    }
    !internal || now.duration_since(*since.get_or_insert(now)) >= Duration::from_millis(150)
}

fn popup_buttons() -> [i16; 4] {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_ESCAPE]
        .map(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) })
}

fn button_presses(previous: [i16; 4], next: [i16; 4]) -> [bool; 4] {
    // A whole click can fall between samples. The low bit is only a hint
    // (another process can consume it), in addition to focus and down edges.
    // Ignore a button already held when the popup opened and its release.
    std::array::from_fn(|i| previous[i] >= 0 && (next[i] < 0 || next[i] & 1 != 0))
}

fn cursor_inside(hwnd: HWND, (x, y): (i32, i32)) -> bool {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && (rect.left..rect.right).contains(&x)
        && (rect.top..rect.bottom).contains(&y)
}

fn native_handle(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as _)),
        _ => None,
    }
}

pub(crate) fn native_hwnd_raw(window: &Window) -> Option<isize> {
    native_handle(window).map(|hwnd| hwnd.0 as isize)
}

pub(crate) fn request_foreground_deferred(hwnd_raw: Option<isize>, cx: &mut App) {
    let Some(hwnd_raw) = hwnd_raw else { return };
    cx.spawn(async move |_| {
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, SW_RESTORE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, ShowWindow,
        };
        let hwnd = HWND(hwnd_raw as _);
        if !belongs_to_arem(hwnd) {
            return;
        }
        // A launcher can pass SW_HIDE to the daemon. A subsequent explicit
        // Studio request must show the window, even on the first activation.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
            }
            let _ = SetForegroundWindow(hwnd);
        }
    })
    .detach();
}

fn logical_bounds(placement: PopupPlacement) -> Bounds<Pixels> {
    let logical = |value: i32| px(value as f32 / placement.scale_factor);
    Bounds::new(
        point(logical(placement.x), logical(placement.y)),
        size(logical(placement.width), logical(placement.height)),
    )
}

fn submenu_placement(
    root: PopupPlacement,
    work_area: RECT,
    row_y: f32,
    (width, height): (f32, f32),
) -> PopupPlacement {
    let physical = |logical: f32| (logical * root.scale_factor).round() as i32;
    let width = physical(width).clamp(1, work_area.right - work_area.left);
    let height = physical(height).clamp(1, work_area.bottom - work_area.top);
    let right = root.x + root.width + SUBMENU_GAP;
    let left = root.x - width - SUBMENU_GAP;
    let max_x = work_area.right - width;
    let x = if right <= max_x || (left < work_area.left && max_x - right > left - work_area.left) {
        right
    } else {
        left
    };
    PopupPlacement {
        x: x.clamp(work_area.left, max_x),
        y: (root.y + physical(row_y)).clamp(work_area.top, work_area.bottom - height),
        width,
        height,
        scale_factor: root.scale_factor,
    }
}

fn popup_appearance(theme: ParsedTheme) -> PopupWindowAppearance {
    PopupWindowAppearance {
        backdrop: theme.popup_backdrop(),
        rounded: theme.corner_radius > 0.0,
        dark_mode: theme.is_dark(),
        border_rgb: Some(theme.dwm_border_rgb()),
    }
}

fn background(backdrop: BackdropStyle) -> WindowBackgroundAppearance {
    match backdrop {
        // The native popup code owns the DWM material. GPUI only needs to
        // allocate an alpha-capable surface, not install a second blur policy.
        BackdropStyle::Acrylic | BackdropStyle::Mica | BackdropStyle::Transparent => {
            WindowBackgroundAppearance::Transparent
        }
        BackdropStyle::Solid => WindowBackgroundAppearance::Opaque,
    }
}

#[cfg(test)]
mod hidden_tests;

#[cfg(test)]
mod tests {
    use super::{
        NativePopup, PopupCompletion, PopupLayout, PopupReply, PopupSession, SubmenuAnchor,
        Visibility, logical_bounds, submenu_placement,
    };
    use arem_core::{BackdropStyle, IpcResponse};
    use arem_win::{PopupPlacement, PopupWindowAppearance};
    use gpui_kit::{point, px, size};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc;
    use windows::Win32::Foundation::RECT;

    #[test]
    fn retention_counts_real_requests_only_and_cools_after_a_gap() {
        use super::{BURST_TIME, PROBE_TIME, PopupWindows, SINGLE_TIME};
        let mut popup = PopupWindows::default();
        let now = std::time::Instant::now();
        assert_eq!(popup.retention(now, true), PROBE_TIME);
        assert_eq!(popup.retention(now, false), SINGLE_TIME);
        assert!(!popup.frequent());
        assert_eq!(popup.retention(now + SINGLE_TIME, false), BURST_TIME);
        assert!(popup.frequent());
        assert_eq!(popup.retention(now + BURST_TIME * 2, false), SINGLE_TIME);
        assert!(!popup.frequent());
    }

    #[test]
    fn a_visible_submenu_in_place_does_not_need_another_native_show() {
        let frame = RECT {
            left: -320,
            top: 50,
            right: -90,
            bottom: 350,
        };
        let target = PopupPlacement {
            x: -320,
            y: 50,
            width: 230,
            height: 300,
            scale_factor: 1.25,
        };
        assert!(!super::needs_placement(true, Some(frame), target));
        assert!(super::needs_placement(false, Some(frame), target));
        assert!(super::needs_placement(true, None, target));
        assert!(super::needs_placement(
            true,
            Some(frame),
            PopupPlacement { y: 90, ..target }
        ));
        assert!(super::needs_placement(
            true,
            Some(frame),
            PopupPlacement {
                height: 301,
                ..target
            }
        ));
    }

    #[test]
    fn converts_negative_physical_origins_at_monitor_scale() {
        let physical = PopupPlacement {
            x: -1800,
            y: 300,
            width: 450,
            height: 600,
            scale_factor: 1.5,
        };
        let bounds = logical_bounds(physical);
        assert_eq!(bounds.origin, point(px(-1200.0), px(200.0)));
        assert_eq!(bounds.size, size(px(300.0), px(400.0)));
    }

    #[test]
    fn middle_column_is_a_scaled_anchor_on_a_negative_monitor() {
        let layout = PopupLayout {
            base: PopupPlacement {
                x: -1800,
                y: 200,
                width: 1200,
                height: 600,
                scale_factor: 1.5,
            },
            work_area: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1040,
            },
            work_size: (1280., 693.),
            display_id: None,
        };
        let anchor = SubmenuAnchor::new(layout, 54., Some((270., 530.)));
        let child = anchor.placement((220., 194.));
        assert_eq!((child.x, child.y), (-1001, 281));
    }

    #[test]
    fn places_the_submenu_beside_the_trigger_row_at_monitor_scale() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let root = PopupPlacement {
            x: -1800,
            y: 200,
            width: 390,
            height: 480,
            scale_factor: 1.5,
        };
        let child = submenu_placement(root, work, 54.0, (220.0, 194.0));
        assert_eq!(child.x, root.x + root.width + 4);
        assert_eq!(child.y, root.y + 81);
        assert_eq!(child.width, 330);
        assert_eq!(child.height, 291);
        assert!(child.height < root.height);
    }

    #[test]
    fn flips_left_and_clamps_to_the_work_area_bottom_without_stretching() {
        let work = RECT {
            left: -1920,
            top: 24,
            right: 0,
            bottom: 1040,
        };
        let root = PopupPlacement {
            x: -370,
            y: 480,
            width: 360,
            height: 560,
            scale_factor: 1.0,
        };
        let child = submenu_placement(root, work, 450.0, (260.0, 194.0));
        assert_eq!(child.x + child.width + 4, root.x);
        assert_eq!(child.y + child.height, work.bottom);
        assert_eq!((child.width, child.height), (260, 194));
    }

    #[test]
    fn keeps_the_submenu_accessible_when_neither_side_fits() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 480,
            bottom: 300,
        };
        let root = PopupPlacement {
            x: 120,
            y: 60,
            width: 240,
            height: 240,
            scale_factor: 1.0,
        };
        let child = submenu_placement(root, work, 210.0, (260.0, 340.0));
        assert_eq!(child.x, 0);
        assert_eq!(child.y, 0);
        assert_eq!((child.width, child.height), (260, 300));
    }

    #[test]
    fn popup_ignores_the_opening_gesture_and_detects_short_clicks() {
        use super::button_presses;
        let held = i16::MIN;
        let opening = [0, held | 1, 0, 0];
        assert_eq!(button_presses(opening, [0, held, 0, 0]), [false; 4]);
        assert_eq!(button_presses(opening, [0; 4]), [false; 4]);
        let quick = [1, 0, held, 1];
        assert_eq!(button_presses([0; 4], quick), [true, false, true, true]);
        assert_eq!(button_presses(quick, [0; 4]), [false; 4]);
        assert_eq!(
            button_presses([0; 4], [0, 1, 0, 0]),
            [false, true, false, false]
        );
    }

    #[test]
    fn transient_internal_focus_changes_do_not_cancel_a_menu_click() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut since = None;
        let mut dismiss = |lost, internal, ms| {
            super::should_dismiss_for_focus(
                lost,
                internal,
                &mut since,
                start + Duration::from_millis(ms),
            )
        };
        assert!(!dismiss(true, true, 0));
        assert!(!dismiss(true, true, 32));
        assert!(!dismiss(false, false, 64));
        assert!(!dismiss(true, true, 200));
        assert!(dismiss(true, false, 201));
        assert!(dismiss(true, true, 360));
    }

    #[test]
    fn a_stalled_ui_returns_native_and_rejects_late_placement() {
        use std::sync::atomic::AtomicBool;
        use std::time::Duration;
        let (reply, receiver) = PopupReply::with_timeout(103, Duration::from_millis(5));
        let ticket = reply.ticket.clone();
        let response = ticket.wait(&receiver, &AtomicBool::new(false));
        assert!(matches!(
            response,
            IpcResponse::FallbackNative {
                request_id: 103,
                ..
            }
        ));
        assert!(!reply.pending());
        assert!(!ticket.acknowledge());
        assert_eq!(ticket.shown_at(), None);
    }

    #[test]
    fn first_show_cutoff_cannot_reopen_a_visible_or_cancelled_menu() {
        use std::sync::atomic::AtomicBool;
        let (reply, receiver) = PopupReply::new(104);
        let ticket = reply.ticket.clone();
        assert!(ticket.acknowledge());
        ticket.expire();
        assert!(ticket.shown_at().is_some());
        drop(reply);
        assert_eq!(
            ticket.wait(&receiver, &AtomicBool::new(false)),
            IpcResponse::Dismissed { request_id: 104 }
        );
    }

    #[test]
    fn shutdown_falls_back_before_presentation_only() {
        use std::sync::atomic::AtomicBool;
        let (reply, receiver) = PopupReply::new(105);
        assert!(matches!(
            reply.ticket.wait(&receiver, &AtomicBool::new(true)),
            IpcResponse::FallbackNative { .. }
        ));
        assert!(!reply.ticket.acknowledge());
        let (reply, receiver) = PopupReply::new(106);
        assert!(reply.ticket.acknowledge());
        assert_eq!(
            reply.ticket.wait(&receiver, &AtomicBool::new(true)),
            IpcResponse::Dismissed { request_id: 106 }
        );
    }

    #[test]
    fn completes_and_dismisses_exactly_once() {
        let (reply, receiver) = PopupReply::new(41);
        drop(reply);
        assert_eq!(
            receiver.recv().unwrap(),
            IpcResponse::Dismissed { request_id: 41 }
        );
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        let (reply, receiver) = PopupReply::new(42);
        reply.finish(|request_id| IpcResponse::InvokeNative {
            request_id,
            command_id: 8,
        });
        assert_eq!(
            receiver.recv().unwrap(),
            IpcResponse::InvokeNative {
                request_id: 42,
                command_id: 8
            }
        );
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn discarding_a_superseded_session_replies_without_hiding_the_reused_window() {
        let (reply, receiver) = PopupReply::new(43);
        let appearance = PopupWindowAppearance {
            backdrop: BackdropStyle::Acrylic,
            rounded: true,
            dark_mode: true,
            border_rgb: None,
        };
        let native = |visibility| {
            Rc::new(NativePopup {
                hwnd_raw: 0,
                backdrop: appearance.backdrop,
                appearance: Cell::new(appearance),
                visibility: Cell::new(visibility),
            })
        };
        let session = PopupSession {
            branches: Default::default(),
            origin: Cell::default(),
            deadline: reply.deadline(),
            completion: RefCell::new(Some(PopupCompletion {
                reply: Some(reply),
                on_activation: Box::new(|_, _, _| panic!("superseded session cannot activate")),
            })),
            root: native(Visibility::Showing),
            submenu: Rc::default(),
            submenu_generation: Cell::new(0),
        };
        session.discard();
        session.discard();
        assert!(!session.is_open());
        assert!(session.root.visibility.get() == Visibility::Showing);
        assert_eq!(
            receiver.recv().unwrap(),
            IpcResponse::Dismissed { request_id: 43 }
        );
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
