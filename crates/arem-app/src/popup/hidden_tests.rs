//! Exercise real HWND allocation without showing windows, changing focus,
//! launching services or sending keyboard/mouse events.
use super::{
    AppState, Cell, Duration, Instant, IsWindowVisible, MenuContext, MenuModel, PopupCompletion,
    PopupLayout, PopupSession, QuitMode, Rc, RefCell, Settings, prepare, shutdown,
};
use crate::popup_stress::{resources, run_isolated};
use gpui_kit::AppContext;

#[test]
#[ignore = "requires a Windows graphics device"]
fn cold_hidden_root() {
    if run_isolated() {
        return;
    }
    let settings = Settings::default();
    let service = AppState::new(settings);
    let passed = Rc::new(Cell::new(false));
    let done = passed.clone();
    let start = Instant::now();
    let application = gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .with_quit_mode(QuitMode::Explicit);
    let platform = start.elapsed();
    // Compare the old serial path in the same test binary, one process per run.
    if std::env::var_os("AREM_TEST_SERIAL_FONTS").is_none() {
        crate::lifecycle::prepare_fonts(&application);
    }
    application.run(move |cx| {
        let launched = start.elapsed();
        gpui_kit::init(cx);
        crate::sync_component_locale(service.applied.core.behavior.locale);
        crate::theme::sync_gpui_theme(
            &service.applied.core.theme,
            service.applied.core.behavior.locale,
            cx,
        );
        let state = cx.new(|_| service);
        let initialized = start.elapsed();
        prepare(&state, cx);
        cx.spawn(async move |cx| {
            loop {
                if let Some(root) = cx.update(|cx| state.read(cx).popup.warm.clone()) {
                    let ready = start.elapsed();
                    assert!(!unsafe { IsWindowVisible(root.root.native.hwnd()) }.as_bool());
                    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
                    println!(
                        "cold_root_us platform={} launch={} init={} window={} total={} private_kib={}",
                        platform.as_micros(),
                        (launched - platform).as_micros(),
                        (initialized - launched).as_micros(),
                        (ready - initialized).as_micros(),
                        ready.as_micros(),
                        resources().0 / 1024,
                    );
                    done.set(true);
                    cx.update(|cx| {
                        shutdown(&state, cx);
                        cx.quit();
                    });
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(15));
                cx.background_executor().timer(Duration::from_millis(1)).await;
            }
        }).detach();
    });
    assert!(passed.get());
}

#[test]
#[ignore = "requires a Windows graphics device"]
fn hidden_root_defers_and_reuses_child() {
    if run_isolated() {
        return;
    }
    let passed = Rc::new(Cell::new(false));
    let done = passed.clone();
    let start = Instant::now();
    let application = gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .with_quit_mode(QuitMode::Explicit);
    crate::lifecycle::prepare_fonts(&application);
    application.run(move |cx| {
        gpui_kit::init(cx);
        let settings = Settings::default();
        let model = MenuModel::from_shell(&settings, &MenuContext::sample_file());
        let layout = PopupLayout::new(&model, (50, 50));
        let state = cx.new(|_| AppState::new(settings));
        prepare(&state, cx);
        prepare(&state, cx);
        cx.spawn(async move |cx| {
            let popup = loop {
                if let Some(root) = cx.update(|cx| state.read(cx).popup.warm.clone()) {
                    break root;
                }
                assert!(start.elapsed() < Duration::from_secs(15));
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
            };
            let report = |stage: &str| {
                let (bytes, handles) = resources();
                let count = cx.update(|cx| cx.windows().len());
                eprintln!(
                    "{stage}: {count} windows, {} KiB private, {handles} handles after {:?}",
                    bytes / 1024,
                    start.elapsed()
                );
                count
            };
            assert_eq!(report("root"), 1);
            assert!(popup.submenu.borrow().is_empty());
            assert!(!unsafe { IsWindowVisible(popup.root.native.hwnd()) }.as_bool());
            let session = PopupSession {
                completion: RefCell::new(Some(PopupCompletion {
                    reply: None,
                    on_activation: Box::new(|_, _, _| panic!("must stay hidden")),
                })),
                branches: Default::default(),
                origin: Cell::default(),
                root: popup.root.native.clone(),
                submenu: popup.submenu.clone(),
                submenu_generation: RefCell::default(),
                deadline: Instant::now() + Duration::from_secs(10),
            };
            let stale = session.next_branch(0);
            let first = session.next_branch(0);
            assert!(
                popup
                    .child_window(&session, stale, layout, &model, cx)
                    .await
                    .is_none()
            );
            assert!(popup.submenu.borrow().is_empty());
            let child = popup
                .child_window(&session, first, layout, &model, cx)
                .await
                .unwrap();
            assert!(!unsafe { IsWindowVisible(child.native.hwnd()) }.as_bool());
            assert_eq!(report("first branch"), 2);
            let nested = session.next_branch(1);
            assert!(session.submenu_is_current(first));
            let deep = popup
                .child_window(&session, nested, layout, &model, cx)
                .await
                .unwrap();
            assert_ne!(deep.native.hwnd(), child.native.hwnd());
            assert_eq!(report("nested branch"), 3);
            let second = session.next_branch(0);
            assert!(!session.submenu_is_current(nested));
            assert!(!session.submenu_is_current(first));
            let again = popup
                .child_window(&session, second, layout, &model, cx)
                .await
                .unwrap();
            assert_eq!(again.native.hwnd(), child.native.hwnd());
            session.discard();
            assert!(
                popup
                    .child_window(&session, second, layout, &model, cx)
                    .await
                    .is_none()
            );
            // Exercise both actual timers with an unsaved draft and a
            // command guard. Neither should prevent device release.
            let running = cx.update(|cx| {
                crate::lifecycle::watch_idle(&state, cx);
                state.update(cx, |s, _| {
                    s.draft.core.enabled = !s.applied.core.enabled;
                    s.actions.clone()
                })
            });
            let idle = Instant::now();
            while !cx.update(|cx| cx.windows().is_empty()) {
                assert!(idle.elapsed() < Duration::from_secs(15));
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            assert_eq!(report("released"), 0);
            while cx.update(|cx| cx.graphical_environment().is_some()) {
                assert!(idle.elapsed() < Duration::from_secs(15));
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            assert_eq!(report("headless"), 0);
            let restore = Instant::now();
            cx.update(|cx| prepare(&state, cx));
            let resumed = loop {
                if let Some(root) = cx.update(|cx| state.read(cx).popup.warm.clone()) {
                    break root;
                }
                assert!(restore.elapsed() < Duration::from_secs(15));
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
            };
            assert!(!unsafe { IsWindowVisible(resumed.root.native.hwnd()) }.as_bool());
            assert_eq!(report("resumed"), 1);
            eprintln!("restore took {:?}", restore.elapsed());
            cx.update(|cx| {
                let s = state.read(cx);
                assert_ne!(s.draft, s.applied);
                assert!(std::sync::Arc::ptr_eq(&running, &s.actions));
                shutdown(&state, cx);
            });
            done.set(true);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    assert!(passed.get());
}
