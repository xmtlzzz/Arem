use super::warm_host::WarmCommand;
use super::*;
use arem_core::{MenuActionRow, MenuCommandRef, MenuIconRef, MenuViewItem};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use crate::native_menu::render::LARGE_SURFACE_BYTES;

fn test_view(rows: usize) -> MenuView {
    let items = (0..rows)
        .map(|i| {
            MenuViewItem::Action(MenuActionRow {
                id: format!("r{i}"),
                title: format!("Row {i}"),
                icon: MenuIconRef::default(),
                enabled: true,
                checked: false,
                binding_index: None,
                command: MenuCommandRef::Custom {
                    rule_id: format!("r{i}"),
                },
            })
        })
        .collect();
    MenuView {
        quick_actions: Vec::new(),
        items,
        search_enabled: false,
        actions: Vec::new(),
    }
}

fn test_state(rows: usize) -> NativeMenuState {
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    NativeMenuState::new(test_view(rows), palette, Some((960.0, 520.0)))
}

fn rendered_host(rows: usize, dpi: u32) -> WarmPopupHost {
    let mut host = WarmPopupHost::new();
    host.renderer
        .render(&test_state(rows), dpi)
        .expect("render test menu");
    host
}

fn open_request() -> WarmOpenRequest {
    WarmOpenRequest {
        view: test_view(4),
        theme: ThemeConfig::from_preset(ThemePreset::DarkFluent),
        cursor: (0, 0),
        options: NativePopupOptions::default(),
        origin_hwnd: 0,
    }
}

struct TrackingFocusRestorer {
    captures: Arc<AtomicIsize>,
    origin: isize,
}

impl FocusRestorer for TrackingFocusRestorer {
    fn capture_origin(&self) -> isize {
        self.captures.fetch_add(1, Ordering::AcqRel);
        self.origin
    }

    fn hide_popup(&self, _popup_hwnd: isize) {}

    fn restore_origin_focus(&self, _origin_hwnd: isize) {}
}

#[test]
fn try_enqueue_warm_offscreen_returns_original_inputs_without_capturing_origin() {
    let view = test_view(3);
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let expected_background = theme.background.clone();
    let expected_backdrop = theme.backdrop;
    let captures = Arc::new(AtomicIsize::new(0));
    let options = NativePopupOptions {
        restorer: Box::new(TrackingFocusRestorer {
            captures: Arc::clone(&captures),
            origin: 4242,
        }),
        hover_expand_delay_ms: Some(321),
        offscreen: true,
        ..NativePopupOptions::default()
    };

    let Err(inputs) = NativePopupWindow::try_enqueue_warm(view, theme, (12, 34), options) else {
        panic!("offscreen popups must not use the warm host");
    };
    let (view, theme, options) = *inputs;
    assert_eq!(view.items.len(), 3);
    assert_eq!(theme.background, expected_background);
    assert_eq!(theme.backdrop, expected_backdrop);
    assert!(options.offscreen);
    assert_eq!(options.hover_expand_delay_ms, Some(321));
    assert_eq!(captures.load(Ordering::Acquire), 0);
    assert_eq!(options.restorer.capture_origin(), 4242);
    assert_eq!(captures.load(Ordering::Acquire), 1);
}

#[test]
fn native_popup_window_applies_localized_options() {
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let popup = NativePopupWindow::new(
        test_view(2),
        &theme,
        (0, 0),
        NativePopupOptions {
            locale: UiLocale::EnUs,
            ..NativePopupOptions::default()
        },
        NativeMenuRenderer::new(),
        0,
    );
    assert_eq!(popup.state.locale(), UiLocale::EnUs);
}

#[test]
fn try_enqueue_warm_send_failure_returns_original_inputs() {
    let view = test_view(2);
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let expected_background = theme.background.clone();
    let expected_backdrop = theme.backdrop;
    let options = NativePopupOptions {
        restorer: Box::new(NoopFocusRestorer),
        hover_expand_delay_ms: Some(75),
        offscreen: false,
        ..NativePopupOptions::default()
    };
    let (sender, receiver) = mpsc::channel::<WarmCommand>();
    drop(receiver);

    let Err(inputs) = NativePopupWindow::enqueue_warm(sender, view, theme, (56, 78), options, 1234)
    else {
        panic!("send to a closed host channel must fail");
    };
    let (view, theme, options) = *inputs;
    assert_eq!(view.items.len(), 2);
    assert_eq!(theme.background, expected_background);
    assert_eq!(theme.backdrop, expected_backdrop);
    assert!(!options.offscreen);
    assert_eq!(options.hover_expand_delay_ms, Some(75));
    assert_eq!(options.restorer.capture_origin(), 0);
}

#[test]
fn initial_frame_reconciles_dpi_layout_and_renders_once() {
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let mut popup = NativePopupWindow::new(
        test_view(8),
        &theme,
        (320, 240),
        NativePopupOptions {
            restorer: Box::new(NoopFocusRestorer),
            ..NativePopupOptions::default()
        },
        NativeMenuRenderer::new(),
        0,
    );
    let initial_dpi = popup.dpi;
    let target_dpi = [96u32, 120, 144, 192]
        .into_iter()
        .find(|&dpi| dpi != initial_dpi)
        .expect("a different target DPI");
    assert_eq!(popup.renderer.as_ref().expect("renderer").render_count(), 0);
    let placement = popup.apply_window_dpi_layout(target_dpi);
    assert_eq!(popup.dpi, target_dpi);
    assert_eq!(popup.rendered_dpi, None);
    assert_eq!(
        popup.renderer.as_ref().expect("renderer").render_count(),
        0,
        "layout/DPI correction alone must not render"
    );
    popup.ensure_initial_frame().expect("render first frame");
    assert_eq!(
        popup.renderer.as_ref().expect("renderer").render_count(),
        1,
        "the reconciled first frame must render exactly once"
    );
    assert_eq!(popup.rendered_dpi, Some(target_dpi));
    popup.ensure_initial_frame().expect("already rendered");
    assert_eq!(
        popup.renderer.as_ref().expect("renderer").render_count(),
        1,
        "a frame already rendered for this DPI must not render again"
    );

    let surface = popup.renderer_surface().expect("surface");
    let (logical_w, logical_h) = popup.state.layout().size;
    assert_eq!(surface.width(), scale_px(logical_w, target_dpi).max(1));
    assert_eq!(surface.height(), scale_px(logical_h, target_dpi).max(1));
    assert_eq!(
        (placement.2, placement.3),
        (surface.width(), surface.height())
    );
    let (work_px, _) = monitor_work_area(popup.anchor);
    assert!(placement.0 >= work_px.left);
    assert!(placement.1 >= work_px.top);
    assert!(placement.0 + placement.2 <= work_px.right);
    assert!(placement.1 + placement.3 <= work_px.bottom);
    let scale = dpi_scale(target_dpi);
    let work_logical_w = (work_px.right - work_px.left).max(1) as f32 / scale;
    assert!(logical_w <= work_logical_w + 0.5);
}

#[test]
fn prewarm_fonts_prepares_font_cache_without_allocating_surface() {
    let mut host = WarmPopupHost::new();
    assert!(host.renderer.surface().is_none());
    assert_eq!(host.renderer.font_cache_key(), None);
    host.prewarm_fonts(144, 14.0).expect("prewarm fonts");
    host.renderer.prewarm_chinese_text();
    assert_eq!(host.renderer.font_cache_key(), Some((144, 140)));
    assert!(
        host.renderer.surface().is_none(),
        "font prewarm must not allocate an offscreen DIB"
    );
    let state = test_state(4);
    host.renderer
        .render(&state, 144)
        .expect("render after prewarm");
    assert_eq!(
        host.renderer.font_cache_key(),
        Some((144, 140)),
        "a matching first frame must reuse the prewarmed font cache"
    );
}

#[test]
fn prewarm_with_custom_theme_prefills_fonts_and_appearance_without_surface() {
    enable_per_monitor_dpi_v2();
    let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    theme.background = "#F2F2F2".into();
    theme.backdrop = arem_core::BackdropStyle::Acrylic;
    theme.rounded_corners = false;
    theme.font_size = 17.0;
    let mut host = WarmPopupHost::new();

    host.prewarm_with_theme(&theme)
        .expect("prewarm hidden host with theme");
    assert!(
        host.renderer.surface().is_none(),
        "theme prewarm must not allocate an offscreen DIB"
    );
    let (dpi, tenths) = host
        .renderer
        .font_cache_key()
        .expect("theme prewarm prepares the font cache");
    assert!(dpi >= 96);
    assert_eq!(tenths, 170, "theme font size must drive the font cache");

    let expected_appearance = PopupWindowAppearance::from_theme(&theme);
    assert_eq!(host.last_appearance(), Some(expected_appearance));
    assert_eq!(host.appearance_applications(), 1);

    let mut cursor = POINT::default();
    assert!(unsafe { GetCursorPos(&mut cursor) }.is_ok());
    let cursor = (cursor.x, cursor.y);
    let view = test_view(4);
    let open_options = || NativePopupOptions {
        restorer: Box::new(NoopFocusRestorer),
        on_shown: Some(Box::new(|| false)),
        offscreen: true,
        ..NativePopupOptions::default()
    };
    for _ in 0..2 {
        let outcome = host
            .open(WarmOpenRequest {
                view: view.clone(),
                theme: theme.clone(),
                cursor,
                options: open_options(),
                origin_hwnd: 0,
            })
            .expect("warm open after theme prewarm");
        assert_eq!(outcome, NativePopupOutcome::Dismissed);
        assert_eq!(
            host.renderer.font_cache_key(),
            Some((dpi, tenths)),
            "a matching theme open must reuse the prewarmed font cache"
        );
        assert_eq!(host.last_appearance(), Some(expected_appearance));
        assert_eq!(
            host.appearance_applications(),
            1,
            "a matching theme open must not re-apply DWM appearance"
        );
    }
}

#[test]
fn threshold_and_small_surface_are_not_timed_or_discarded() {
    assert!(matches!(
        OffscreenSurface::new(0, 1),
        Err(WinError::InvalidInput(_))
    ));
    assert!(matches!(
        OffscreenSurface::new(i32::MAX, i32::MAX),
        Err(WinError::InvalidInput(_))
    ));
    assert_eq!(
        OffscreenSurface::new(512, 512).expect("1 MiB").byte_len(),
        LARGE_SURFACE_BYTES
    );
    assert!(
        OffscreenSurface::new(512, 513)
            .expect("over 1 MiB")
            .byte_len()
            > LARGE_SURFACE_BYTES
    );
    let mut small = rendered_host(4, 96);
    assert!(!small.retains_large_surface());
    let dc = small.renderer.surface().expect("small").dc();
    let (tx, rx) = mpsc::channel();
    tx.send(WarmCommand::Shutdown).expect("queue shutdown");
    assert!(matches!(
        small.wait_for_command(&rx, Duration::ZERO),
        Ok(WarmCommand::Shutdown)
    ));
    assert_eq!(small.renderer.surface().expect("small").dc(), dc);
}

#[test]
fn idle_timeout_releases_large_surface_and_rebuilds_on_next_render() {
    let mut host = rendered_host(20, 192);
    assert!(host.retains_large_surface());
    let (tx, rx) = mpsc::channel::<WarmCommand>();
    assert!(matches!(
        host.wait_for_command(&rx, Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    assert!(host.renderer.surface().is_none());
    assert!(!host.retains_large_surface());
    let rebuilt = host
        .renderer
        .render(&test_state(20), 192)
        .expect("rebuild surface");
    assert!(rebuilt.byte_len() > LARGE_SURFACE_BYTES);
    drop(tx);
}

#[test]
fn queued_opens_reuse_surface_and_shutdown_or_disconnect_exit_immediately() {
    let mut host = rendered_host(20, 192);
    let surface = host.renderer.surface().expect("large surface");
    let (dc, bytes) = (surface.dc(), surface.byte_len());
    let (tx, rx) = mpsc::channel();
    for _ in 0..2 {
        let (reply, _reply_rx) = mpsc::channel();
        tx.send(WarmCommand::Open {
            request: Box::new(open_request()),
            reply,
        })
        .expect("queue open");
    }
    for _ in 0..2 {
        assert!(matches!(
            host.wait_for_command(&rx, LARGE_SURFACE_IDLE_TIMEOUT),
            Ok(WarmCommand::Open { .. })
        ));
    }
    let reused = host.renderer.surface().expect("reused surface");
    assert_eq!((reused.dc(), reused.byte_len()), (dc, bytes));
    tx.send(WarmCommand::Shutdown).expect("queue shutdown");
    assert!(matches!(
        host.wait_for_command(&rx, LARGE_SURFACE_IDLE_TIMEOUT),
        Ok(WarmCommand::Shutdown)
    ));
    drop(tx);
    assert!(matches!(
        host.wait_for_command(&rx, LARGE_SURFACE_IDLE_TIMEOUT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[derive(Default)]
struct FakeImeState {
    alive: bool,
    disassociate_result: bool,
    disassociate_calls: usize,
    restore_calls: usize,
}

struct FakeImeAssociator {
    state: Rc<RefCell<FakeImeState>>,
}

impl FakeImeAssociator {
    fn create(alive: bool, disassociate_result: bool) -> (Self, Rc<RefCell<FakeImeState>>) {
        let state = Rc::new(RefCell::new(FakeImeState {
            alive,
            disassociate_result,
            ..FakeImeState::default()
        }));
        (
            Self {
                state: Rc::clone(&state),
            },
            state,
        )
    }
}

impl PopupImeAssociator for FakeImeAssociator {
    fn is_window(&self) -> bool {
        self.state.borrow().alive
    }

    fn disassociate(&mut self) -> bool {
        let mut state = self.state.borrow_mut();
        state.disassociate_calls += 1;
        state.disassociate_result
    }

    fn restore_default(&mut self) -> bool {
        self.state.borrow_mut().restore_calls += 1;
        true
    }
}

#[test]
fn ime_disassociation_applies_only_to_interactive_non_search_menus() {
    assert!(should_disassociate_ime(true, false));
    assert!(!should_disassociate_ime(true, true));
    assert!(!should_disassociate_ime(false, false));
    assert!(!should_disassociate_ime(false, true));

    for (interactive, search_enabled, expect) in [
        (true, false, true),
        (true, true, false),
        (false, false, false),
        (false, true, false),
    ] {
        let (fake, state) = FakeImeAssociator::create(true, true);
        {
            let mut guard = ImeAssociationGuard::new(fake);
            guard.prepare_show(interactive, search_enabled);
            let expected = usize::from(expect);
            assert_eq!(state.borrow().disassociate_calls, expected);
        }
        let expected = usize::from(expect);
        assert_eq!(state.borrow().restore_calls, expected);
    }
}

#[test]
fn ime_association_guard_handles_early_exit_failure_and_destroy_safely() {
    // Early exit before ShowWindow: no IME calls at all.
    let (fake, state) = FakeImeAssociator::create(true, true);
    {
        let _guard = ImeAssociationGuard::new(fake);
        assert_eq!(state.borrow().disassociate_calls, 0);
    }
    assert_eq!(state.borrow().restore_calls, 0);

    // A failed detachment does not arm a later restore call.
    let (fake, state) = FakeImeAssociator::create(true, false);
    {
        let mut guard = ImeAssociationGuard::new(fake);
        guard.prepare_show(true, false);
        assert_eq!(state.borrow().disassociate_calls, 1);
    }
    assert_eq!(state.borrow().restore_calls, 0);

    // Detachment followed by HWND destruction: never call IMM on a dead HWND.
    let (fake, state) = FakeImeAssociator::create(true, true);
    {
        let mut guard = ImeAssociationGuard::new(fake);
        guard.prepare_show(true, false);
        state.borrow_mut().alive = false;
    }
    assert_eq!(state.borrow().disassociate_calls, 1);
    assert_eq!(state.borrow().restore_calls, 0);

    // Idempotent prepare/restore: at most one detach and one restore per popup run.
    let (fake, state) = FakeImeAssociator::create(true, true);
    {
        let mut guard = ImeAssociationGuard::new(fake);
        guard.prepare_show(true, false);
        guard.prepare_show(true, false);
        assert_eq!(state.borrow().disassociate_calls, 1);
        guard.restore_after_hide();
        assert_eq!(state.borrow().restore_calls, 1);
    }
    assert_eq!(state.borrow().restore_calls, 1);
}

#[test]
fn ime_association_restores_reused_hwnd_before_next_searchable_menu() {
    let (fake, state) = FakeImeAssociator::create(true, true);
    {
        let mut guard = ImeAssociationGuard::new(fake);
        guard.prepare_show(true, false);
    }
    assert_eq!(state.borrow().disassociate_calls, 1);
    assert_eq!(state.borrow().restore_calls, 1);

    // The same retained HWND is reopened for a searchable menu: the previous popup's
    // drop already restored the default association, so no extra IMM calls are needed.
    {
        let mut guard = ImeAssociationGuard::new(FakeImeAssociator {
            state: Rc::clone(&state),
        });
        guard.prepare_show(true, true);
    }
    assert_eq!(state.borrow().disassociate_calls, 1);
    assert_eq!(state.borrow().restore_calls, 1);

    // Reopening a non-search menu detaches and restores the same HWND again.
    {
        let mut guard = ImeAssociationGuard::new(FakeImeAssociator {
            state: Rc::clone(&state),
        });
        guard.prepare_show(true, false);
        assert_eq!(state.borrow().disassociate_calls, 2);
        assert_eq!(state.borrow().restore_calls, 1);
    }
    assert_eq!(state.borrow().restore_calls, 2);
}

#[test]
#[ignore = "measure with one fresh process per sample"]
fn measure_first_native_frame() {
    enable_per_monitor_dpi_v2();
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let mut view = test_view(28);
    for (i, row) in view.items.iter_mut().enumerate() {
        if let MenuViewItem::Action(r) = row {
            r.title = format!("菜单命令 文件 Copy {i}");
        }
    }
    let state = NativeMenuState::new(
        view,
        NativeMenuPalette::from_theme(&theme),
        Some((1600., 1200.)),
    );
    let mut host = WarmPopupHost::new();
    let start = Instant::now();
    host.prewarm_with_theme(&theme).unwrap();
    if std::env::var("AREM_TEST_PRIME").as_deref() == Ok("1") {
        host.renderer.prewarm_chinese_text();
    }
    let prep = start.elapsed();
    let dpi = host.renderer.font_cache_key().unwrap().0;
    let start = Instant::now();
    host.renderer.render(&state, dpi).unwrap();
    let frame = start.elapsed();
    eprintln!(
        "first_frame_us prep={} frame={}",
        prep.as_micros(),
        frame.as_micros()
    );
    drop(host);
}

#[test]
fn dpi_reflow_clamps_across_seams_and_keeps_selected_command_visible() {
    let mut popup = NativePopupWindow::new(
        test_view(128),
        &ThemeConfig::from_preset(ThemePreset::DarkFluent),
        (10, 10),
        NativePopupOptions {
            offscreen: true,
            ..Default::default()
        },
        NativeMenuRenderer::new(),
        0,
    );
    let _ = popup.state.on_key(MenuKey::End);
    let selection = popup.state.selection();
    let Some(ActiveSelection::Item(index)) = selection else {
        panic!("missing selection")
    };
    for (dpi, (left, top, right, bottom)) in [
        (96, (0, 0, 1920, 1040)),
        (120, (-1600, -100, 0, 760)),
        (144, (1920, -1080, 4480, 320)),
        (192, (-1920, -1200, 0, -40)),
        (96, (0, 0, 1920, 1040)),
    ] {
        let work = RECT {
            left,
            top,
            right,
            bottom,
        };
        for point in [
            POINT {
                x: right - 1,
                y: bottom - 1,
            },
            POINT {
                x: left - 8,
                y: top - 4,
            },
        ] {
            let (x, y, w, h) = popup.layout_on_monitor(dpi, point, work);
            assert!(x >= left && y >= top && x + w <= right && y + h <= bottom);
            assert_eq!(popup.state.selection(), selection);
            let layout = popup.state.layout();
            let items = popup.state.visible_items();
            let row_y = layout.item_y(items, index) - popup.state.scroll_offset();
            assert!(
                row_y >= -0.5
                    && row_y + layout.row_advance(&items[index])
                        <= layout.content_rect.height + 0.5,
                "dpi={dpi} y={row_y} viewport={}",
                layout.content_rect.height
            );
            popup.ensure_initial_frame().unwrap();
            assert_eq!(popup.rendered_dpi, Some(dpi));
        }
    }
}
