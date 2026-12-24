//! Secondary, non-activating native menu. The root owns the only modal loop,
//! Explorer session and action dispatcher.
use super::super::state::HitTarget;
use super::wndproc::{WM_MOUSELEAVE, cursor_inside_window, unpack_logical_pos};
use super::*;
use crate::OwnedWindow;
use crate::window::cascade_position as position;
use arem_core::MenuViewItem;
use std::{cell::RefCell, rc::Rc};
use windows::Win32::Foundation::LRESULT;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowLongPtrW, MA_NOACTIVATE, SWP_SHOWWINDOW, WM_ERASEBKGND, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WS_EX_NOACTIVATE,
};
use windows_core::PCWSTR;

pub(super) const CLASS: PCWSTR = w!("AremNativeMenuFlyout");

pub(super) struct Flyout {
    pub(super) index: usize,
    pub(super) window: OwnedWindow,
    pub(super) state: NativeMenuState,
    renderer: Rc<RefCell<NativeMenuRenderer>>,
    close_at: Option<Instant>,
}

pub(super) unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = unsafe { BeginPaint(hwnd, &mut ps) };
            // The HWND is dropped before its renderer. A synchronous paint during
            // rendering must not borrow the DIB while it is being written.
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }
                as *const RefCell<NativeMenuRenderer>;
            if !dc.is_invalid()
                && let Some(cell) = unsafe { ptr.as_ref() }
                && let Ok(renderer) = cell.try_borrow()
                && let Some(surface) = renderer.surface()
            {
                let _ = surface.blit_to(dc);
            }
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

impl NativePopupWindow {
    pub(super) fn panel(&self, depth: usize) -> &NativeMenuState {
        if depth == 0 {
            &self.state
        } else {
            &self.flyouts[depth - 1].state
        }
    }

    pub(super) fn panel_mut(&mut self, depth: usize) -> &mut NativeMenuState {
        if depth == 0 {
            &mut self.state
        } else {
            &mut self.flyouts[depth - 1].state
        }
    }

    pub(super) fn repaint_panel(&mut self, hwnd: HWND, depth: usize) {
        if depth == 0 {
            let _ = self.render_frame();
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        } else {
            self.flyouts[depth - 1].repaint(self.dpi);
        }
    }

    pub(super) fn close_from(&mut self, depth: usize) {
        while self.flyouts.len() > depth {
            let f = self.flyouts.pop().unwrap();
            let _ = unsafe { ShowWindow(f.window.0, SW_HIDE) };
            // Bound retained DIBs to two hidden windows, scoped to one popup session.
            if self.spare_flyouts.len() < 2 {
                self.spare_flyouts.push(f);
            }
        }
        self.keyboard_depth = self.keyboard_depth.min(depth);
        self.hover_depth = self.hover_depth.min(depth);
    }

    fn switch_panel(&mut self, hwnd: HWND, depth: usize) {
        self.keyboard_depth = depth;
        if self.hover_depth != depth {
            self.stop_hover_and_edge_timers(hwnd);
            self.cancel_hover_request();
            self.hover_depth = depth;
        }
        // Restore any row crossed diagonally on the way to a deeper child.
        for d in 0..depth {
            let f = &mut self.flyouts[d];
            if f.close_at.take().is_some() {
                let index = f.index;
                self.panel_mut(d)
                    .set_selection(Some(ActiveSelection::Item(index)));
                self.repaint_panel(hwnd, d);
            }
        }
    }

    pub(super) fn pointer_move(&mut self, hwnd: HWND, depth: usize, x: f32, y: f32) {
        self.switch_panel(hwnd, depth);
        let hover = self.panel_mut(depth).on_mouse_move_with_hover(x, y);
        if hover.cancelled_expand {
            self.sync_session_cancellation();
        }
        let selection = self.panel(depth).selection();
        if let Some(f) = self.flyouts.get_mut(depth) {
            if selection == Some(ActiveSelection::Item(f.index)) {
                f.close_at = None;
            } else {
                f.close_at
                    .get_or_insert_with(|| Instant::now() + Duration::from_millis(110));
            }
        }
        if self.panel(depth).edge_scroll_target(y).is_some() {
            if !self.edge_timer_active {
                let _ = unsafe {
                    SetTimer(
                        Some(hwnd),
                        EDGE_SCROLL_TIMER_ID,
                        EDGE_SCROLL_INTERVAL_MS,
                        None,
                    )
                };
                self.edge_timer_active = true;
            }
        } else if self.edge_timer_active {
            let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
            self.edge_timer_active = false;
        }
        self.update_hover_target(hwnd, hover.hovered_submenu);
        if hover.repainted {
            self.repaint_panel(hwnd, depth);
        }
    }

    pub(super) fn expire_flyout(&mut self, now: Instant) {
        if let Some(d) = self
            .flyouts
            .iter()
            .position(|f| f.close_at.is_some_and(|at| now >= at))
        {
            self.close_from(d);
        }
    }

    pub(super) fn expand_hover(&mut self, hwnd: HWND) {
        let Some(index) = self.hover_target else {
            return;
        };
        let depth = self.hover_depth;
        let parent = self.panel(depth);
        if parent.selection() != Some(ActiveSelection::Item(index)) {
            return;
        }
        if let Some(MenuViewItem::SubMenu(sub)) = parent.visible_items().get(index)
            && sub.children.is_empty()
            && let Some(deferred) = sub.deferred_index
        {
            let path = parent
                .submenu_stack()
                .iter()
                .map(|l| l.parent_index)
                .chain([index])
                .collect();
            let outcome = self.state.request_flyout(deferred, path);
            self.apply_outcome(hwnd, outcome);
        } else {
            self.open_ready_flyout(hwnd);
        }
    }

    pub(super) fn open_ready_flyout(&mut self, hwnd: HWND) {
        let Some(index) = self.hover_target else {
            return;
        };
        let depth = self.hover_depth;
        let parent = self.panel(depth);
        if self.hover_timer_active
            || parent.filtering()
            || parent.selection() != Some(ActiveSelection::Item(index))
            || !matches!(parent.visible_items().get(index), Some(MenuViewItem::SubMenu(s)) if s.enabled && !s.children.is_empty())
        {
            return;
        }
        if let Err(err) = self.show_flyout(hwnd, depth, index) {
            tracing::debug!(%err, "Could not show native submenu");
            // Preserve in-place navigation when an owned HWND cannot be created.
            if self.focus_on_open {
                self.state = self.panel(depth).clone();
                self.cancel_hover(hwnd);
                let outcome = self.state.on_key(MenuKey::Right);
                self.apply_outcome(hwnd, outcome);
            }
        }
    }

    fn show_flyout(&mut self, hwnd: HWND, depth: usize, index: usize) -> Result<(), WinError> {
        let parent_hwnd = if depth == 0 {
            hwnd
        } else {
            self.flyouts[depth - 1].window.0
        };
        let mut root = RECT::default();
        unsafe { GetWindowRect(parent_hwnd, &mut root)? };
        let (work, _) = monitor_work_area(self.anchor);
        let parent = self.panel(depth);
        let layout = parent.layout();
        let row_y = layout.content_rect.y + layout.item_y(parent.visible_items(), index)
            - parent.scroll_offset();
        let mut state = parent.clone();
        if state.on_key(MenuKey::Right) != StateOutcome::Changed {
            return Ok(());
        }
        if !self.focus_on_open {
            state.set_selection(None);
        }
        let (lw, lh) = state.layout().size;
        let (width, height) = (scale_px(lw, self.dpi), scale_px(lh, self.dpi));
        let mut left = false;
        if depth > 0 && !self.offscreen {
            let mut previous = RECT::default();
            let prev_hwnd = if depth == 1 {
                hwnd
            } else {
                self.flyouts[depth - 2].window.0
            };
            unsafe { GetWindowRect(prev_hwnd, &mut previous)? };
            left = root.left < previous.left;
        }
        let (x, y) = if self.offscreen {
            (-32000, -32000)
        } else {
            position(
                root,
                work,
                scale_px(row_y, self.dpi),
                width,
                height,
                scale_px(4., self.dpi),
                left,
            )
        };
        self.close_from(depth + 1);
        let cached = if self.flyouts.len() > depth {
            self.flyouts.pop()
        } else {
            self.spare_flyouts.pop()
        };
        let f = if let Some(mut cached) = cached {
            cached.index = index;
            cached.state = state;
            cached.close_at = None;
            cached
        } else {
            let mut renderer = NativeMenuRenderer::with_shared_icons();
            renderer.set_icon_pack(self.icon_pack.clone());
            let renderer = Rc::new(RefCell::new(renderer));
            let window = OwnedWindow(unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    CLASS,
                    w!("Arem Submenu"),
                    WS_POPUP,
                    x,
                    y,
                    width,
                    height,
                    Some(hwnd),
                    None,
                    Some(GetModuleHandleW(None)?.into()),
                    None,
                )?
            });
            apply_popup_window_appearance(window.0.0 as isize, state.palette().popup_appearance())?;
            unsafe {
                SetWindowLongPtrW(window.0, GWLP_USERDATA, Rc::as_ptr(&renderer) as isize);
            }
            Flyout {
                index,
                window,
                state,
                renderer,
                close_at: None,
            }
        };
        f.renderer.borrow_mut().render(&f.state, self.dpi)?;
        let child = f.window.0;
        unsafe {
            SetWindowPos(
                child,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            f.state
                .palette()
                .popup_appearance()
                .clip_shadowless(child.0 as isize);
            let _ = InvalidateRect(Some(child), None, false);
            let _ = UpdateWindow(child);
        }
        self.flyouts.push(f);
        if self.focus_on_open {
            self.keyboard_depth = depth + 1;
            self.focus_on_open = false;
        }
        Ok(())
    }

    pub(super) fn cancel_hover(&mut self, hwnd: HWND) {
        self.stop_hover_and_edge_timers(hwnd);
        self.close_from(0);
        self.hover_depth = 0;
        self.cancel_hover_request();
    }

    pub(super) fn cancel_hover_request(&mut self) {
        if self.state.on_mouse_leave_with_hover().cancelled_expand {
            self.sync_session_cancellation();
        }
    }

    fn enter_branch(&mut self, hwnd: HWND, depth: usize, index: usize) -> bool {
        let parent = self.panel(depth);
        if parent.filtering()
            || !matches!(parent.visible_items().get(index),Some(MenuViewItem::SubMenu(s)) if s.is_expandable())
        {
            return false;
        }
        self.switch_panel(hwnd, depth);
        self.stop_hover_and_edge_timers(hwnd);
        self.panel_mut(depth)
            .set_selection(Some(ActiveSelection::Item(index)));
        self.repaint_panel(hwnd, depth);
        if self
            .state
            .pending_expand()
            .is_some_and(|req| req.submenu_path.last() != Some(&index))
        {
            self.cancel_hover_request();
        }
        self.hover_target = Some(index);
        self.focus_on_open = true;
        self.expand_hover(hwnd);
        true
    }

    pub(super) fn click_panel(&mut self, hwnd: HWND, depth: usize, x: f32, y: f32) {
        self.switch_panel(hwnd, depth);
        if let HitTarget::Item(index) = self.panel(depth).hit_test(x, y)
            && self.enter_branch(hwnd, depth, index)
        {
            return;
        }
        self.stop_hover_and_edge_timers(hwnd);
        self.cancel_hover_request();
        self.close_from(depth);
        if depth > 0 && self.panel(depth).hit_test(x, y) == HitTarget::BreadcrumbBack {
            self.close_from(depth - 1);
            return;
        }
        let outcome = self.panel_mut(depth).on_click(x, y);
        self.apply_outcome(hwnd, outcome);
    }

    pub(super) fn handle_flyout_input(&mut self, hwnd: HWND, msg: &MSG) -> bool {
        let Some(i) = self.flyouts.iter().rposition(|f| {
            msg.hwnd == f.window.0
                || (msg.message == WM_MOUSEWHEEL
                    && msg.hwnd == hwnd
                    && cursor_inside_window(f.window.0))
        }) else {
            return false;
        };
        let depth = i + 1;
        let (x, y) = unpack_logical_pos(msg.lParam, self.dpi);
        match msg.message {
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: msg.hwnd,
                    ..Default::default()
                };
                let _ = unsafe { TrackMouseEvent(&mut tme) };
                self.pointer_move(hwnd, depth, x, y);
            }
            WM_MOUSELEAVE => {
                if self.hover_depth == depth && !self.focus_on_open {
                    self.stop_hover_and_edge_timers(hwnd);
                    self.cancel_hover_request();
                }
            }
            WM_MOUSEWHEEL => {
                self.switch_panel(hwnd, depth);
                self.stop_hover_and_edge_timers(hwnd);
                self.cancel_hover_request();
                self.close_from(depth);
                let delta = (msg.wParam.0 >> 16) as i16;
                if self.flyouts[i].state.on_wheel(f32::from(delta) / 120.) {
                    self.flyouts[i].repaint(self.dpi);
                }
            }
            WM_LBUTTONUP => self.click_panel(hwnd, depth, x, y),
            WM_RBUTTONUP => self.finish(hwnd, StateOutcome::Dismissed),
            _ => return false,
        }
        true
    }

    pub(super) fn panel_key(&mut self, hwnd: HWND, key: MenuKey) {
        if !self.flyouts.is_empty()
            && matches!(key, MenuKey::Left | MenuKey::Escape | MenuKey::Backspace)
        {
            self.stop_hover_and_edge_timers(hwnd);
            self.cancel_hover_request();
            self.close_from(self.flyouts.len() - 1);
            self.keyboard_depth = self.flyouts.len();
            return;
        }
        let depth = self.keyboard_depth;
        if matches!(key, MenuKey::Right | MenuKey::Enter)
            && let Some(ActiveSelection::Item(index)) = self.panel(depth).selection()
            && self.enter_branch(hwnd, depth, index)
        {
            return;
        }
        self.stop_hover_and_edge_timers(hwnd);
        self.cancel_hover_request();
        self.close_from(depth);
        let outcome = self.panel_mut(depth).on_key(key);
        if depth > 0 && outcome == StateOutcome::Changed {
            self.repaint_panel(hwnd, depth);
        } else {
            self.apply_outcome(hwnd, outcome);
        }
    }
}

impl Flyout {
    fn repaint(&mut self, dpi: u32) {
        if self.renderer.borrow_mut().render(&self.state, dpi).is_ok() {
            let _ = unsafe { InvalidateRect(Some(self.window.0), None, false) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{
        MenuActionRow, MenuCommandRef, MenuIconRef, MenuSubMenuRow, ResolvedAction, ResolvedEntry,
        ResolvedOrigin,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_RIGHT};
    use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_TIMER};

    fn popup(delay: u32, session: Option<NativeBranchSession>) -> (OwnedWindow, NativePopupWindow) {
        let instance = unsafe { GetModuleHandleW(None).unwrap() };
        ensure_popup_window_class(instance).unwrap();
        let root = OwnedWindow(unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("AremNativePopupWindow"),
                w!("Hover test"),
                WS_POPUP,
                -32000,
                -32000,
                256,
                300,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .unwrap()
        });
        let command = MenuCommandRef::Custom {
            rule_id: "copy".into(),
        };
        let action = MenuViewItem::Action(MenuActionRow {
            id: "copy".into(),
            title: "Copy".into(),
            enabled: true,
            checked: false,
            icon: MenuIconRef::default(),
            binding_index: Some(0),
            command: command.clone(),
        });
        let branch = |enabled, children, deferred_index| {
            MenuViewItem::SubMenu(MenuSubMenuRow {
                id: "tools".into(),
                title: "Tools".into(),
                enabled,
                children,
                deferred_index,
                icon: MenuIconRef::default(),
            })
        };
        let view = MenuView {
            items: vec![
                branch(true, vec![action.clone(); 9], None),
                branch(false, vec![action.clone()], None),
                branch(true, vec![], Some(7)),
                action.clone(),
                branch(
                    true,
                    vec![
                        branch(true, vec![action.clone()], None),
                        branch(true, vec![], Some(8)),
                    ],
                    None,
                ),
                branch(true, vec![action; 9], None),
            ],
            actions: vec![MenuActionBinding {
                id: "copy".into(),
                title: "Copy".into(),
                command,
                from_quick_bar: false,
            }],
            search_enabled: true,
            ..Default::default()
        };
        let mut popup = NativePopupWindow::new(
            view,
            &ThemeConfig::from_preset(ThemePreset::NilesoftDark),
            (0, 0),
            NativePopupOptions {
                offscreen: true,
                hover_expand_delay_ms: Some(delay),
                session,
                ..Default::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        popup.dpi = 144;
        (root, popup)
    }

    fn row(state: &NativeMenuState, index: usize) -> LPARAM {
        let layout = state.layout();
        let y =
            layout.content_rect.y + layout.item_y(state.visible_items(), index) + layout.row / 2.;
        LPARAM((scale_px(y, 144) as isize) << 16 | 60)
    }

    fn hover(p: &mut NativePopupWindow, hwnd: HWND, index: usize) {
        p.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(0), row(&p.state, index));
    }

    #[test]
    fn populated_hover_opens_without_session_and_child_click_dispatches_once() {
        let (root, mut p) = popup(150, None);
        let hwnd = root.0;
        let timer = |p: &mut NativePopupWindow| {
            p.handle_message(hwnd, WM_TIMER, WPARAM(HOVER_EXPAND_TIMER_ID), LPARAM(0));
        };
        hover(&mut p, hwnd, 0);
        assert!(p.hover_timer_active && p.flyouts.is_empty());
        hover(&mut p, hwnd, 1);
        timer(&mut p);
        assert!(p.flyouts.is_empty());
        hover(&mut p, hwnd, 0);
        // Pump only the real timer for this offscreen window. The desktop
        // pointer is deliberately elsewhere during automated tests.
        let start = Instant::now();
        let mut msg = MSG::default();
        while !unsafe { PeekMessageW(&mut msg, Some(hwnd), WM_TIMER, WM_TIMER, PM_REMOVE) }
            .as_bool()
        {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "hover timer never fired"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(msg.wParam.0, HOVER_EXPAND_TIMER_ID);
        p.handle_message(hwnd, msg.message, msg.wParam, msg.lParam);
        assert!(p.state.submenu_stack().is_empty());
        assert_eq!(p.state.selection(), Some(ActiveSelection::Item(0)));
        hover(&mut p, hwnd, 1); // Cross a disabled row on the way to the child.
        p.handle_message(hwnd, WM_MOUSELEAVE, WPARAM(0), LPARAM(0)); // WM_MOUSELEAVE crossing into child
        let f = p.flyouts.first().unwrap();
        let child = f.window.0;
        assert!(unsafe { IsWindowVisible(child) }.as_bool());
        let mut msg = MSG {
            hwnd: child,
            message: WM_MOUSEMOVE,
            lParam: row(&f.state, 0),
            ..Default::default()
        };
        assert!(p.handle_flyout_input(hwnd, &msg));
        p.expire_flyout(Instant::now() + Duration::from_secs(1));
        assert_eq!(p.state.selection(), Some(ActiveSelection::Item(0)));
        msg.message = WM_LBUTTONUP;
        assert!(p.handle_flyout_input(hwnd, &msg));
        assert!(!p.handle_flyout_input(hwnd, &msg));
        assert_eq!(p.guard.execution_count(), 1);
        assert_eq!(p.guard.outcome().into_binding().unwrap().id, "copy");
        assert!(!unsafe { IsWindow(Some(child)) }.as_bool());
    }

    #[test]
    fn zero_delay_switch_and_keyboard_return_keep_parent_open() {
        let (root, mut p) = popup(0, None);
        let hwnd = root.0;
        hover(&mut p, hwnd, 0);
        assert!(!p.flyouts.is_empty());
        hover(&mut p, hwnd, 3);
        assert!(!p.flyouts.is_empty());
        p.expire_flyout(Instant::now() + Duration::from_millis(120));
        assert!(p.flyouts.is_empty());
        hover(&mut p, hwnd, 0);
        p.handle_message(hwnd, WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
        assert!(p.flyouts.is_empty() && !p.guard.is_completed());
        hover(&mut p, hwnd, 0);
        for key in [VK_RIGHT, VK_RETURN] {
            p.handle_message(hwnd, WM_KEYDOWN, WPARAM(key.0 as usize), LPARAM(0));
        }
        assert_eq!(p.guard.outcome().into_binding().unwrap().id, "copy");
    }

    #[test]
    fn only_current_deferred_reply_opens_a_flyout() {
        let session = NativeBranchSession::new(|_, _| {
            vec![ResolvedEntry::Action(ResolvedAction {
                id: "shell".into(),
                title: "Shell".into(),
                icon: None,
                native_icon: None,
                enabled: true,
                checked: false,
                origin: ResolvedOrigin::Native {
                    command_id: 55,
                    verb: None,
                },
                breadcrumb: vec![],
            })]
        });
        let (root, mut p) = popup(0, Some(session.clone()));
        let hwnd = root.0;
        hover(&mut p, hwnd, 2);
        assert!(p.flyouts.is_empty());
        let first = session.take_next_fetch().unwrap();
        hover(&mut p, hwnd, 3);
        session.deliver_reply(first.generation, 7, vec![]);
        p.drain_branch_updates(hwnd);
        assert!(p.flyouts.is_empty());
        hover(&mut p, hwnd, 2);
        let next = session.take_next_fetch().unwrap();
        session.deliver_reply(next.generation, 7, vec![]);
        p.drain_branch_updates(hwnd);
        let f = p.flyouts.first().unwrap();
        assert_eq!(f.index, 2);
        assert_eq!(f.state.visible_items().len(), 1);
        hover(&mut p, hwnd, 0);
        assert_eq!(p.flyouts.first().unwrap().index, 0);
        hover(&mut p, hwnd, 2);
        assert_eq!(p.flyouts.first().unwrap().index, 2);
        assert_eq!(session.stats().requests_submitted, 2);
    }

    #[test]
    fn click_hover_and_keys_keep_all_ancestors_and_reuse_the_child() {
        let (root, mut p) = popup(0, None);
        let hwnd = root.0;
        p.handle_message(hwnd, WM_LBUTTONUP, WPARAM(0), row(&p.state, 4));
        let child = p.flyouts[0].window.0;
        let msg = MSG {
            hwnd: child,
            message: WM_MOUSEMOVE,
            lParam: row(p.panel(1), 0),
            ..Default::default()
        };
        assert!(p.handle_flyout_input(hwnd, &msg));
        assert_eq!(p.flyouts.len(), 2);
        assert_eq!(p.panel(2).submenu_stack().len(), 2);
        assert!(p.state.submenu_stack().is_empty());
        let grandchild = p.flyouts[1].window.0;
        p.panel_key(hwnd, MenuKey::Left);
        assert_eq!(p.flyouts.len(), 1);
        assert!(!unsafe { IsWindowVisible(grandchild) }.as_bool());
        p.panel_key(hwnd, MenuKey::Right);
        assert_eq!(p.flyouts[1].window.0, grandchild);
        p.panel_key(hwnd, MenuKey::Escape);
        p.panel_key(hwnd, MenuKey::Escape);
        assert!(!p.guard.is_completed() && p.flyouts.is_empty());
        p.panel_key(hwnd, MenuKey::Right);
        assert_eq!(p.flyouts[0].window.0, child);
        p.panel_key(hwnd, MenuKey::Right);
        p.panel_key(hwnd, MenuKey::Enter);
        assert_eq!(p.guard.execution_count(), 1);
        assert!(!unsafe { IsWindow(Some(grandchild)) }.as_bool());
    }

    #[test]
    fn search_closes_all_panels_and_escape_returns_to_the_root() {
        use windows::Win32::UI::WindowsAndMessaging::WM_CHAR;
        let (root, mut p) = popup(0, None);
        hover(&mut p, root.0, 4);
        p.panel_key(root.0, MenuKey::Right);
        p.panel_key(root.0, MenuKey::Right);
        assert_eq!(p.flyouts.len(), 2);
        p.handle_message(root.0, WM_CHAR, WPARAM('C' as usize), LPARAM(0));
        assert!(p.flyouts.is_empty());
        assert!(p.state.filtering());
        assert!(!p.hover_timer_active);
        p.panel_key(root.0, MenuKey::Escape);
        assert!(!p.state.filtering() && !p.guard.is_completed());
    }

    #[test]
    fn nested_deferred_reply_uses_the_same_action_table_as_the_root() {
        let session = NativeBranchSession::new(|_, _| {
            vec![ResolvedEntry::Action(ResolvedAction {
                id: "deep".into(),
                title: "Deep".into(),
                icon: None,
                native_icon: None,
                enabled: true,
                checked: false,
                origin: ResolvedOrigin::Native {
                    command_id: 88,
                    verb: None,
                },
                breadcrumb: vec![],
            })]
        });
        let (root, mut p) = popup(0, Some(session.clone()));
        let hwnd = root.0;
        hover(&mut p, hwnd, 4);
        let msg = MSG {
            hwnd: p.flyouts[0].window.0,
            message: WM_MOUSEMOVE,
            lParam: row(p.panel(1), 1),
            ..Default::default()
        };
        p.handle_flyout_input(hwnd, &msg);
        let request = session.take_next_fetch().unwrap();
        assert_eq!(p.state.pending_expand().unwrap().submenu_path, vec![4, 1]);
        p.panel_key(hwnd, MenuKey::Right);
        session.deliver_reply(request.generation, 8, vec![]);
        p.drain_branch_updates(hwnd);
        assert_eq!(session.stats().requests_submitted, 1);
        assert_eq!(p.flyouts.len(), 2);
        p.panel_key(hwnd, MenuKey::Enter);
        assert_eq!(p.guard.outcome().into_binding().unwrap().id, "deep");
    }

    #[test]
    #[ignore = "process-wide GDI/USER metrics, run separately in release mode"]
    fn measure_flyout_reuse() {
        use windows::Win32::System::Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
        };
        let resources = || unsafe {
            let process = GetCurrentProcess();
            (
                GetGuiResources(process, GR_GDIOBJECTS),
                GetGuiResources(process, GR_USEROBJECTS),
            )
        };
        let (root, mut p) = popup(0, None);
        let hwnd = root.0;
        hover(&mut p, hwnd, 0);
        let handles = |p: &NativePopupWindow| {
            let f = &p.flyouts[0];
            (f.window.0, f.renderer.borrow().surface().unwrap().dc())
        };
        let original = handles(&p);
        p.cancel_hover(hwnd);
        let before = resources();
        let mut times = Vec::with_capacity(1000);
        for i in 0..1000 {
            let start = Instant::now();
            hover(&mut p, hwnd, if i % 2 == 0 { 5 } else { 0 });
            times.push(start.elapsed());
            assert_eq!(handles(&p), original);
            p.cancel_hover(hwnd);
        }
        let after = resources();
        times.sort_unstable();
        eprintln!(
            "1000 warm flyout opens p50={:?} p95={:?} max={:?} GDI/USER {:?} -> {:?}",
            times[499], times[949], times[999], before, after
        );
        assert_eq!(before, after);
        p.finish(hwnd, StateOutcome::Dismissed);
        assert!(!unsafe { IsWindow(Some(original.0)) }.as_bool());
    }

    #[test]
    fn flyout_fits_left_or_right_on_negative_coordinate_monitors() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let root = RECT {
            left: -520,
            top: 100,
            right: -120,
            bottom: 1070,
        };
        assert_eq!(position(root, work, 800, 360, 500, 6, false), (-886, 580));
        let next = RECT {
            left: -886,
            right: -526,
            ..root
        };
        assert_eq!(position(next, work, 20, 360, 500, 6, true), (-1252, 120));
        let root = RECT {
            left: -1900,
            right: -1500,
            ..root
        };
        assert_eq!(position(root, work, 50, 360, 500, 6, false), (-1494, 150));
    }
}
