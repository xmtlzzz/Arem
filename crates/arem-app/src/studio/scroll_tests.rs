use super::{
    App, AppContext, AppState, Bounds, PlatformInput, ScrollDelta, ScrollEvent, ScrollHandle,
    Settings, StudioView, Tab, Window, WindowBounds, WindowOptions, point, px, size,
};
use std::rc::Rc;

// Exercise the real GPUI layout and event dispatch without sending desktop
// input, loading user settings, starting a tray or registering an extension.
#[test]
#[ignore = "requires a Windows desktop and graphics device"]
fn studio_nested_rule_scrolling() {
    let passed = Rc::new(std::cell::Cell::new(false));
    let done = passed.clone();
    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let mut settings = Settings::default();
            let core = &mut settings.core;
            let item = core.items[0].clone();
            let native = core.native_rules[0].clone();
            let mut submenu = core
                .items
                .iter()
                .find(|i| !i.children.is_empty())
                .unwrap()
                .clone();
            core.items.clear();
            core.native_rules.clear();
            submenu.children.clear();
            for i in 0..48 {
                let mut row = item.clone();
                row.id = format!("child-{i}");
                submenu.children.push(row.clone());
                row.id = format!("item-{i}");
                core.items.push(row);
                let mut rule = native.clone();
                rule.id = format!("native-{i}");
                core.native_rules.push(rule);
            }
            core.items[0] = submenu;
            let state = cx.new(|_| AppState::new(settings));
            let opening = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(1100.), px(720.)),
                        cx,
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| StudioView::new(state, window, cx)),
            );
            cx.spawn(async move |cx| {
                let opened = opening.await;
                let mut narrow_layout_ok = false;
                if let Ok((handle, view)) = &opened {
                    // At minimum width the editor should have the space occupied
                    // by the preview, until the user explicitly opens it.
                    handle
                        .update(cx, |_, w, _| w.resize(size(px(940.), px(620.))))
                        .unwrap();
                    for _ in 0..50 {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(20))
                            .await;
                        narrow_layout_ok = handle
                            .update(cx, |_, w, cx| {
                                if w.viewport_size().width >= px(1100.) {
                                    return false;
                                }
                                w.refresh();
                                w.draw(cx).clear(cx);
                                let studio = view.read(cx);
                                !studio.preview_visible(w)
                                    && studio.editor_scroll.bounds().size.width > px(650.)
                            })
                            .unwrap();
                        if narrow_layout_ok {
                            break;
                        }
                    }
                    handle
                        .update(cx, |_, w, _| w.resize(size(px(1100.), px(720.))))
                        .unwrap();
                    for _ in 0..50 {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(20))
                            .await;
                        if handle
                            .update(cx, |_, w, _| {
                                w.viewport_size().height > px(600.)
                                    && w.viewport_size().width >= px(1100.)
                            })
                            .unwrap()
                        {
                            break;
                        }
                    }
                }
                cx.update(|cx| {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        assert!(narrow_layout_ok, "preview crowded the narrow editor");
                        let (handle, view) = opened.unwrap();
                        handle
                            .update(cx, |_, window, cx| {
                                let studio = view.read(cx);
                                assert!(studio.preview_visible(window));
                                let editor = studio.editor_scroll.clone();
                                let items = studio.item_list_scroll.clone();
                                let children = studio.child_list_scroll.clone();
                                let native = studio.native_list_scroll.clone();
                                check_list(&items, &editor, window, cx);
                                check_list(&children, &editor, window, cx);
                                view.update(cx, |v, cx| {
                                    v.tab = Tab::Native;
                                    v.clear_fields();
                                    cx.notify();
                                });
                                check_list(&native, &editor, window, cx);
                                view.update(cx, |v, cx| {
                                    v.applications.catalog = Some(
                                        (0..64)
                                            .map(|i| {
                                                (
                                                    arem_core::menu::apps::Scope::Files,
                                                    format!("App {i}"),
                                                )
                                            })
                                            .collect(),
                                    );
                                    v.switch_tab(Tab::Applications, window, cx);
                                });
                                window.refresh();
                                window.draw(cx).clear(cx);
                                assert!(!view.read(cx).preview_visible(window));
                                assert!(editor.max_offset().y > px(1200.));
                                window.dispatch_event(
                                    PlatformInput::Scroll(ScrollEvent {
                                        position: editor.bounds().center(),
                                        delta: ScrollDelta::Lines(point(0., -400.)),
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                window.refresh();
                                window.draw(cx).clear(cx);
                                assert_eq!(editor.offset().y, -editor.max_offset().y);
                            })
                            .unwrap();
                    }));
                    done.set(result.is_ok());
                    cx.quit();
                });
            })
            .detach();
        });
    assert!(passed.get());
}

fn check_list(list: &ScrollHandle, editor: &ScrollHandle, window: &mut Window, cx: &mut App) {
    let draw = |w: &mut Window, cx: &mut App| {
        w.refresh();
        w.draw(cx).clear(cx);
    };
    draw(window, cx);
    // Bring the nested viewport into the middle of the outer editor.
    let y = editor.offset().y + editor.bounds().center().y - list.bounds().center().y;
    editor.set_offset(point(
        px(0.),
        y.clamp(-editor.max_offset().y + px(65.), px(-65.)),
    ));
    draw(window, cx);
    let wheel = |delta: f32, w: &mut Window, cx: &mut App| {
        w.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: list.bounds().center(),
                delta: ScrollDelta::Lines(point(0., delta)),
                ..Default::default()
            }),
            cx,
        );
        draw(w, cx);
    };
    let parent = editor.offset().y;
    assert!(list.bounds_for_item(47).unwrap().size.height >= px(40.));
    wheel(-3., window, cx);
    assert!(list.offset().y < px(0.));
    assert_eq!(editor.offset().y, parent);
    wheel(-200., window, cx);
    assert_eq!(list.offset().y, -list.max_offset().y);
    assert_eq!(editor.offset().y, parent);
    let last = list.bounds_for_item(47).unwrap();
    assert!((last.bottom() + list.offset().y - list.bounds().bottom()).abs() < px(1.));
    wheel(-2., window, cx);
    assert!(editor.offset().y < parent);
    let parent = editor.offset().y;
    wheel(200., window, cx);
    assert_eq!(list.offset().y, px(0.));
    assert_eq!(editor.offset().y, parent);
    wheel(2., window, cx);
    assert!(editor.offset().y > parent);
}
