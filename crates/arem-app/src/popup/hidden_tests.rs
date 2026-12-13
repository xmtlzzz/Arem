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
fn hidden_root_defers_and_reuses_child() {
    if run_isolated() {
        return;
    }
    let passed = Rc::new(Cell::new(false));
    let done = passed.clone();
    let start = Instant::now();
    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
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
                assert!(popup.submenu.get().is_none());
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
                    submenu_generation: Cell::new(1),
                    deadline: Instant::now() + Duration::from_secs(10),
                };
                assert!(
                    popup
                        .child_window(&session, 0, layout, &model, cx)
                        .await
                        .is_none()
                );
                assert!(popup.submenu.get().is_none());
                let child = popup
                    .child_window(&session, 1, layout, &model, cx)
                    .await
                    .unwrap();
                assert!(!unsafe { IsWindowVisible(child.native.hwnd()) }.as_bool());
                assert_eq!(report("first branch"), 2);
                session.submenu_generation.set(2);
                let again = popup
                    .child_window(&session, 2, layout, &model, cx)
                    .await
                    .unwrap();
                assert_eq!(again.native.hwnd(), child.native.hwnd());
                session.discard();
                assert!(
                    popup
                        .child_window(&session, 2, layout, &model, cx)
                        .await
                        .is_none()
                );
                cx.update(|cx| shutdown(&state, cx));
                for _ in 0..100 {
                    if cx.update(|cx| cx.windows().is_empty()) {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                }
                assert_eq!(report("released"), 0);
                done.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert!(passed.get());
}
