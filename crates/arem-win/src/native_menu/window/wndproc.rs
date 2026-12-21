//! Win32 popup window procedure and message handling for the native popup window.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_DOWN,
    VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, HWND_TOPMOST, KillTimer, SWP_NOACTIVATE, SWP_NOZORDER, SetTimer,
    SetWindowLongPtrW, SetWindowPos, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_DPICHANGED,
    WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN,
    WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER,
};
use windows_core::BOOL;

use crate::window::monitor_work_area;

use super::super::layout::{dpi_scale, scale_px};
use super::super::render::{
    invalidate_system_menu_font_cache, should_refresh_menu_font_on_setting_change,
};
use super::super::state::{MenuKey, StateOutcome};
use super::{
    EDGE_SCROLL_INTERVAL_MS, EDGE_SCROLL_TIMER_ID, HOVER_EXPAND_TIMER_ID, Himc, NativePopupWindow,
    WATCH_TIMER_ID, WM_APP_BRANCH_READY, popup_button_presses, popup_buttons,
    should_dismiss_popup_watch,
};

#[cfg(test)]
use super::super::render::NativeMenuRenderer;
#[cfg(test)]
use super::super::session::NativeBranchSession;
#[cfg(test)]
use super::{HoverExpandSimulation, NativePopupOptions, NoopFocusRestorer};
#[cfg(test)]
use arem_core::{MenuView, ThemeConfig, ThemePreset};
#[cfg(test)]
use std::time::{Duration, Instant};

const WM_MOUSELEAVE: u32 = 0x02A3;
const GCS_COMPSTR: u32 = 0x0008;
const GCS_RESULTSTR: u32 = 0x0800;

windows_core::link!("imm32.dll" "system" fn ImmGetContext(hwnd: HWND) -> Himc);
windows_core::link!("imm32.dll" "system" fn ImmReleaseContext(hwnd: HWND, himc: Himc) -> BOOL);
windows_core::link!("imm32.dll" "system" fn ImmGetCompositionStringW(
    himc: Himc,
    index: u32,
    buf: *mut core::ffi::c_void,
    buf_len: u32,
) -> i32);

impl NativePopupWindow {
    #[cfg(test)]
    pub(in crate::native_menu) fn simulate_focus_loss_grace() -> (bool, bool, bool) {
        let make = |shown_at| {
            let mut popup = Self::new(
                MenuView::default(),
                &ThemeConfig::from_preset(ThemePreset::DarkFluent),
                (0, 0),
                NativePopupOptions {
                    restorer: Box::new(NoopFocusRestorer),
                    offscreen: true,
                    ..NativePopupOptions::default()
                },
                NativeMenuRenderer::new(),
                0,
            );
            popup.shown_at = shown_at;
            popup
        };
        let mut before_show = make(None);
        let _ = before_show.handle_message(HWND::default(), WM_KILLFOCUS, WPARAM(0), LPARAM(0));
        let mut within_grace = make(Some(Instant::now()));
        let _ = within_grace.handle_message(
            HWND::default(),
            WM_ACTIVATE,
            WPARAM(WA_INACTIVE as usize),
            LPARAM(0),
        );
        let mut after_grace = make(Instant::now().checked_sub(Duration::from_millis(120)));
        let _ = after_grace.handle_message(
            HWND::default(),
            WM_ACTIVATE,
            WPARAM(WA_INACTIVE as usize),
            LPARAM(0),
        );
        (
            before_show.guard.is_completed(),
            within_grace.guard.is_completed(),
            after_grace.guard.is_completed(),
        )
    }

    #[cfg(test)]
    pub(in crate::native_menu) fn simulate_mouse_leave_preserves_watch_timer() -> (bool, bool, bool)
    {
        let view = MenuView::default();
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = Self::new(
            view,
            &theme,
            (0, 0),
            NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        popup.tracking_mouse = true;
        popup.edge_timer_active = true;
        popup.hover_timer_active = true;
        popup.watch_timer_active = true;
        let _ = popup.handle_message(HWND::default(), WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        (
            popup.edge_timer_active,
            popup.hover_timer_active,
            popup.watch_timer_active,
        )
    }

    /// Deterministic hover-expand deferral simulation for tests.
    ///
    /// Drives the real `WM_MOUSEMOVE` / `WM_MOUSELEAVE` paths over a caller-supplied deferred
    /// view, so timer arming, hover-target tracking, move-away cancellation, and leave
    /// cancellation are verified without an interactive window or a message pump.
    #[cfg(test)]
    pub(in crate::native_menu) fn simulate_hover_expand_deferral(
        view: MenuView,
        delay: Option<u32>,
    ) -> HoverExpandSimulation {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = Self::new(
            view,
            &theme,
            (0, 0),
            NativePopupOptions {
                session: Some(NativeBranchSession::new(|_, _| Vec::new())),
                restorer: Box::new(NoopFocusRestorer),
                hover_expand_delay_ms: delay,
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        let (content_y, advance, dpi) = {
            let layout = popup.state.layout();
            (
                layout.content_rect.y,
                layout.row + layout.row_gap,
                popup.dpi,
            )
        };
        let row_y = |index: usize| content_y + advance * (index as f32 + 0.5);
        let hwnd = HWND::default();
        let hover = |popup: &mut Self, row: usize| {
            let _ = popup.handle_message(
                hwnd,
                WM_MOUSEMOVE,
                WPARAM(0),
                pack_logical_pos(40.0, row_y(row), dpi),
            );
        };

        hover(&mut popup, 0);
        let configured_delay_ms = popup.hover_expand_delay_ms;
        let target_after_hover = popup.hover_target;
        let timer_active_after_hover = popup.hover_timer_active;
        let pending_after_hover = popup.state.pending_expand().is_some();

        // Hovering away must cancel both the armed timer and any in-flight hover expansion.
        let pending_before_move = popup.state.pending_expand().is_some();
        let generation_before_move = popup.state.expand_generation();
        hover(&mut popup, 1);
        let pending_after_move = popup.state.pending_expand().is_some();
        let expand_replaced =
            pending_after_move && popup.state.expand_generation() == generation_before_move;
        let cancelled_on_move_away = pending_before_move && !expand_replaced;
        let target_after_move_away = popup.hover_target;
        let timer_active_after_move_away = popup.hover_timer_active;
        let pending_after_move_away = popup.state.pending_expand().is_some();

        // Re-arm (or immediately expand) on the first row, then leave the popup entirely.
        hover(&mut popup, 0);
        let generation_before_leave = popup.state.expand_generation();
        let pending_before_leave = popup.state.pending_expand().is_some();
        let _ = popup.handle_message(hwnd, WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        let cancelled_on_leave = pending_before_leave
            && popup.state.pending_expand().is_none()
            && popup.state.expand_generation() != generation_before_leave;

        HoverExpandSimulation {
            configured_delay_ms,
            target_after_hover,
            timer_active_after_hover,
            pending_after_hover,
            cancelled_on_move_away,
            target_after_move_away,
            timer_active_after_move_away,
            pending_after_move_away,
            cancelled_on_leave,
            timer_active_after_leave: popup.hover_timer_active,
            target_after_leave: popup.hover_target,
            pending_after_leave: popup.state.pending_expand().is_some(),
        }
    }

    /// Keyboard expansion is immediate even when a long hover delay is configured.
    #[cfg(test)]
    pub(in crate::native_menu) fn simulate_keyboard_expand_with_hover_delay(
        view: MenuView,
        delay: Option<u32>,
    ) -> (u32, bool, bool) {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut popup = Self::new(
            view,
            &theme,
            (0, 0),
            NativePopupOptions {
                session: Some(NativeBranchSession::new(|_, _| Vec::new())),
                restorer: Box::new(NoopFocusRestorer),
                hover_expand_delay_ms: delay,
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        );
        let _ = popup.state.on_key(MenuKey::Down);
        let outcome = popup.state.on_key(MenuKey::Right);
        (
            popup.hover_expand_delay_ms,
            matches!(outcome, StateOutcome::RequestExpand(_)),
            popup.hover_timer_active,
        )
    }

    /// Configured (clamped) hover expand delay actually stored on the popup.
    #[cfg(test)]
    pub(in crate::native_menu) fn configured_hover_expand_delay(delay: Option<u32>) -> u32 {
        Self::new(
            MenuView::default(),
            &ThemeConfig::from_preset(ThemePreset::DarkFluent),
            (0, 0),
            NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                hover_expand_delay_ms: delay,
                offscreen: true,
                ..NativePopupOptions::default()
            },
            NativeMenuRenderer::new(),
            0,
        )
        .hover_expand_delay_ms
    }
}

fn unpack_logical_pos(lp: LPARAM, dpi: u32) -> (f32, f32) {
    let raw = lp.0 as usize;
    let x_px = (raw & 0xFFFF) as u16 as i16 as f32;
    let y_px = ((raw >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = dpi_scale(dpi);
    (x_px / scale, y_px / scale)
}

#[cfg(test)]
fn pack_logical_pos(x: f32, y: f32, dpi: u32) -> LPARAM {
    let scale = dpi_scale(dpi);
    let x = (x * scale).round().max(0.0) as u32 & 0xFFFF;
    let y = (y * scale).round().max(0.0) as u32 & 0xFFFF;
    LPARAM(((y << 16) | x) as isize)
}

fn translate_vk(vk: VIRTUAL_KEY) -> Option<MenuKey> {
    match vk {
        VK_UP => Some(MenuKey::Up),
        VK_DOWN => Some(MenuKey::Down),
        VK_LEFT => Some(MenuKey::Left),
        VK_RIGHT => Some(MenuKey::Right),
        VK_HOME => Some(MenuKey::Home),
        VK_END => Some(MenuKey::End),
        VK_PRIOR => Some(MenuKey::PageUp),
        VK_NEXT => Some(MenuKey::PageDown),
        VK_RETURN => Some(MenuKey::Enter),
        VK_ESCAPE => Some(MenuKey::Escape),
        VK_BACK => Some(MenuKey::Backspace),
        VK_TAB => {
            let shift_down = (unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } & (1 << 15)) != 0;
            Some(if shift_down {
                MenuKey::ShiftTab
            } else {
                MenuKey::Tab
            })
        }
        _ => None,
    }
}

fn read_ime_string(hwnd: HWND, index: u32) -> String {
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc == 0 {
        return String::new();
    }
    let bytes = unsafe { ImmGetCompositionStringW(himc, index, std::ptr::null_mut(), 0) };
    let text = if bytes > 0 {
        let units = (bytes as usize) / 2;
        let mut buf = vec![0u16; units];
        let copied = unsafe {
            ImmGetCompositionStringW(himc, index, buf.as_mut_ptr().cast(), (units * 2) as u32)
        };
        if copied > 0 {
            String::from_utf16_lossy(&buf[..(copied as usize) / 2])
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let _ = unsafe { ImmReleaseContext(hwnd, himc) };
    text
}

fn cursor_inside_window(hwnd: HWND) -> bool {
    let mut pt = POINT::default();
    let mut rect = RECT::default();
    unsafe { GetCursorPos(&mut pt) }.is_ok()
        && unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && (rect.left..rect.right).contains(&pt.x)
        && (rect.top..rect.bottom).contains(&pt.y)
}

pub(super) unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut NativePopupWindow;
        if let Some(popup) = ptr.as_mut()
            && let Some(result) = popup.handle_message(hwnd, msg, wp, lp)
        {
            return result;
        }
        if msg == WM_SETTINGCHANGE && should_refresh_menu_font_on_setting_change(wp.0) {
            // Idle hidden warm-host window: drop the process font face so renderers rebuild
            // their FontCache from the refreshed system metric on the next open/render.
            invalidate_system_menu_font_cache();
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

impl NativePopupWindow {
    pub(super) fn handle_message(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut painted = false;
                if !dc.is_invalid() {
                    if self.renderer_surface().is_none() {
                        let _ = self.render_frame();
                    }
                    if let Some(surface) = self.renderer_surface() {
                        painted = surface.blit_to(dc).is_ok();
                    }
                }
                let _ = unsafe { EndPaint(hwnd, &ps) };
                if painted {
                    self.show_paint_handled = true;
                    #[cfg(test)]
                    if let Some(renderer) = self.renderer.as_mut() {
                        renderer.note_paint();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if !self.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                        self.tracking_mouse = true;
                    }
                }
                let (lx, ly) = unpack_logical_pos(lp, self.dpi);
                let hover = self.state.on_mouse_move_with_hover(lx, ly);
                if hover.cancelled_expand {
                    self.last_dispatched_gen = self.state.expand_generation();
                    if let Some(session) = &self.session {
                        session.cancel_active_expand();
                    }
                }
                let _ = self.update_hover_target(hwnd, hover.hovered_deferred);
                if hover.repainted {
                    let _ = self.render_frame();
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                if self.state.edge_scroll_target(ly).is_some() {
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
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_mouse = false;
                // Keep `WATCH_TIMER_ID` running: outside clicks and unfocused Escape
                // dismissal are specifically needed once the pointer leaves the popup.
                self.stop_hover_and_edge_timers(hwnd);
                let leave = self.state.on_mouse_leave_with_hover();
                if leave.cancelled_expand {
                    self.last_dispatched_gen = self.state.expand_generation();
                    if let Some(session) = &self.session {
                        session.cancel_active_expand();
                    }
                }
                if leave.repainted {
                    let _ = self.render_frame();
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == HOVER_EXPAND_TIMER_ID => {
                let _ = unsafe { KillTimer(Some(hwnd), HOVER_EXPAND_TIMER_ID) };
                self.hover_timer_active = false;
                if let Some((item_idx, _)) = self.hover_target {
                    let outcome = self.state.request_hover_expand(item_idx);
                    self.apply_outcome(hwnd, outcome);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == WATCH_TIMER_ID => {
                let foreground = unsafe { GetForegroundWindow() };
                let active = foreground == hwnd;
                self.was_foreground |= active;
                let prev = self.watch_buttons;
                let next = popup_buttons();
                let [left, right, middle, escape] = popup_button_presses(prev, next);
                self.watch_buttons = next;
                let inside = cursor_inside_window(hwnd);
                let clicked_outside = (left || right || middle) && !inside;
                let lost_foreground = self.focus_loss_dismissal_ready()
                    && !active
                    && !foreground.is_invalid()
                    && (self.was_foreground
                        || (self.origin_hwnd != 0 && foreground.0 as isize != self.origin_hwnd));
                if should_dismiss_popup_watch(clicked_outside, lost_foreground, escape, active) {
                    tracing::debug!(
                        hwnd = hwnd.0 as usize,
                        elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                        clicked_outside,
                        lost_foreground,
                        escape,
                        active,
                        inside,
                        prev = ?prev,
                        next = ?next,
                        fg = foreground.0 as isize,
                        origin = self.origin_hwnd,
                        "native popup watch dismiss"
                    );
                    self.finish(hwnd, StateOutcome::Dismissed);
                }
                Some(LRESULT(0))
            }
            WM_APP_BRANCH_READY => {
                self.drain_branch_updates(hwnd);
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == EDGE_SCROLL_TIMER_ID => {
                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&mut pt) }.is_ok()
                    && unsafe { ScreenToClient(hwnd, &mut pt) }.as_bool()
                {
                    let scale = dpi_scale(self.dpi);
                    let ly = pt.y as f32 / scale;
                    if self.state.step_edge_scroll(ly) {
                        let _ = self.render_frame();
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                        return Some(LRESULT(0));
                    }
                }
                let _ = unsafe { KillTimer(Some(hwnd), EDGE_SCROLL_TIMER_ID) };
                self.edge_timer_active = false;
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (lx, ly) = unpack_logical_pos(lp, self.dpi);
                let outcome = self.state.on_click(lx, ly);
                self.apply_outcome(hwnd, outcome);
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                tracing::debug!(
                    elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                    "native popup WM_RBUTTONUP dismiss"
                );
                self.finish(hwnd, StateOutcome::Dismissed);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as u16) as i16;
                let notches = f32::from(delta) / 120.0;
                if self.state.on_wheel(notches) {
                    let _ = self.render_frame();
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if let Some(key) = translate_vk(VIRTUAL_KEY(wp.0 as u16)) {
                    let outcome = self.state.on_key(key);
                    self.apply_outcome(hwnd, outcome);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CHAR => {
                let unit = (wp.0 & 0xFFFF) as u16;
                if (0xD800..=0xDBFF).contains(&unit) {
                    self.high_surrogate = Some(unit);
                    return Some(LRESULT(0));
                }
                let ch = if (0xDC00..=0xDFFF).contains(&unit) {
                    self.high_surrogate.take().and_then(|high| {
                        let code = 0x10000
                            + (((u32::from(high) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                        char::from_u32(code)
                    })
                } else {
                    self.high_surrogate = None;
                    char::from_u32(u32::from(unit))
                };
                if let Some(ch) = ch
                    && self.state.push_char(ch)
                {
                    self.sync_window_and_repaint(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_IME_STARTCOMPOSITION => {
                if self.state.start_search() {
                    self.sync_window_and_repaint(hwnd);
                }
                None
            }
            WM_IME_COMPOSITION => {
                let flags = lp.0 as u32;
                if flags & GCS_COMPSTR != 0 {
                    let comp = read_ime_string(hwnd, GCS_COMPSTR);
                    if self.state.set_ime_composition(comp) {
                        self.sync_window_and_repaint(hwnd);
                    }
                }
                if flags & GCS_RESULTSTR != 0 && self.state.clear_ime_composition() {
                    self.sync_window_and_repaint(hwnd);
                }
                // Let DefWindowProcW forward committed GCS_RESULTSTR characters via WM_CHAR.
                None
            }
            WM_IME_ENDCOMPOSITION => {
                if self.state.clear_ime_composition() {
                    self.sync_window_and_repaint(hwnd);
                }
                None
            }
            WM_DPICHANGED => {
                let new_dpi = (wp.0 & 0xFFFF) as u32;
                if new_dpi >= 96 {
                    let previous_dpi = self.dpi;
                    let previous_layout_size = self.state.layout().size;
                    self.dpi = new_dpi;
                    let suggested = unsafe { (lp.0 as *const RECT).as_ref() }.copied();
                    let anchor = suggested
                        .map(|r| POINT {
                            x: r.left,
                            y: r.top,
                        })
                        .unwrap_or(self.anchor);
                    self.anchor = anchor;
                    let (work_px, _) = monitor_work_area(anchor);
                    let scale = dpi_scale(self.dpi);
                    let work_logical = (
                        (work_px.right - work_px.left).max(1) as f32 / scale,
                        (work_px.bottom - work_px.top).max(1) as f32 / scale,
                    );
                    self.state.set_work_area(Some(work_logical));
                    let (lw, lh) = self.state.layout().size;
                    let layout_changed = self.state.layout().size != previous_layout_size;
                    let pw = scale_px(lw, self.dpi).max(1);
                    let ph = scale_px(lh, self.dpi).max(1);
                    let _ = unsafe {
                        SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            anchor.x,
                            anchor.y,
                            pw,
                            ph,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        )
                    };
                    if new_dpi != previous_dpi
                        || layout_changed
                        || self.rendered_dpi != Some(new_dpi)
                    {
                        self.rendered_dpi = None;
                        let _ = self.render_frame();
                    }
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE if should_refresh_menu_font_on_setting_change(wp.0) => {
                invalidate_system_menu_font_cache();
                self.invalidate_font_cache();
                let _ = self.render_frame();
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                tracing::debug!(
                    elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                    "native popup WM_CLOSE dismiss"
                );
                // Hide-only teardown: `DefWindowProcW` is deliberately not called, so a warm
                // host window survives `WM_CLOSE` and can be reused for the next popup.
                self.finish(hwnd, StateOutcome::Dismissed);
                Some(LRESULT(0))
            }
            WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                if self.focus_loss_dismissal_ready() {
                    tracing::debug!(
                        elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                        "native popup WM_ACTIVATE(WA_INACTIVE) dismiss"
                    );
                    self.finish(hwnd, StateOutcome::Dismissed);
                }
                Some(LRESULT(0))
            }
            WM_KILLFOCUS => {
                if self.focus_loss_dismissal_ready() {
                    tracing::debug!(
                        elapsed_ms = self.shown_at.map(|t| t.elapsed().as_millis()),
                        "native popup WM_KILLFOCUS dismiss"
                    );
                    self.finish(hwnd, StateOutcome::Dismissed);
                }
                Some(LRESULT(0))
            }
            WM_NCDESTROY => {
                // The HWND was destroyed outside the normal modal teardown (host shutdown or
                // an external `DestroyWindow`). Finalize, clear the instance pointer, and let
                // `DefWindowProcW` complete window destruction.
                self.finalize(hwnd, 0, StateOutcome::Dismissed);
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                None
            }
            _ => None,
        }
    }
}
