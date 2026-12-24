use super::{
    App, AppContext, AppState, Bounds, OrganizeSubTab, PlatformInput, ScrollDelta, ScrollEvent,
    ScrollHandle, Settings, StudioView, Tab, Window, WindowBounds, WindowOptions, point, px, size,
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
                    view.update(cx, |v, _| v.onboarding.dismiss());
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
                                view.update(cx, |v, cx| {
                                    v.tab = Tab::Items;
                                    v.clear_fields();
                                    cx.notify();
                                });
                                let studio = view.read(cx);
                                assert!(studio.preview_visible(window));
                                let editor = studio.editor_scroll.clone();
                                let items = studio.item_list_scroll.clone();
                                let children = studio.child_list_scroll.clone();
                                let native = studio.native_list_scroll.clone();
                                check_list(&items, &editor, window, cx);
                                check_list(&children, &editor, window, cx);
                                view.update(cx, |v, cx| {
                                    v.tab = Tab::Organize;
                                    v.organize_sub_tab = OrganizeSubTab::Rules;
                                    v.clear_fields();
                                    cx.notify();
                                });
                                check_list(&native, &editor, window, cx);
                                view.update(cx, |v, cx| {
                                    v.applications.catalog = Some(
                                        (0..64)
                                            .map(|i| {
                                                arem_win::registry::menu_catalog::MenuCatalogEntry {
                                                    scope: arem_core::menu::apps::Scope::Files,
                                                    title: format!("App {i}"),
                                                    icon_hint: None,
                                                }
                                            })
                                            .collect(),
                                    );
                                    v.tab = Tab::Items;
                                    v.organize_sub_tab = OrganizeSubTab::Apps;
                                    v.switch_tab(Tab::Organize, window, cx);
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

#[test]
#[ignore = "requires a Windows desktop and graphics device"]
fn onboarding_steps_fit_default_window_without_vertical_scroll() {
    let passed = Rc::new(std::cell::Cell::new(false));
    let done = passed.clone();
    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let settings = Settings::default();
            let state = cx.new(|_| AppState::new(settings));
            let opening = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(1320.), px(840.)),
                        cx,
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| StudioView::new(state, window, cx)),
            );
            cx.spawn(async move |cx| {
                let opened = opening.await;
                if let Ok((handle, view)) = &opened {
                    view.update(cx, |v, cx| {
                        v.onboarding.reopen();
                        cx.notify();
                    });
                    handle
                        .update(cx, |_, w, _| w.resize(size(px(1320.), px(840.))))
                        .unwrap();
                    for _ in 0..50 {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(20))
                            .await;
                        if handle
                            .update(cx, |_, w, _| {
                                w.viewport_size().width >= px(1200.)
                                    && w.viewport_size().height >= px(760.)
                            })
                            .unwrap()
                        {
                            break;
                        }
                    }
                }
                cx.update(|cx| {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let (handle, view) = opened.unwrap();
                        handle
                            .update(cx, |_, window, cx| {
                                for step in 0..super::onboarding::ONBOARDING_STEPS {
                                    view.update(cx, |v, cx| {
                                        v.onboarding.set_step(step);
                                        v.onboarding_body_scroll.set_offset(point(px(0.), px(0.)));
                                        cx.notify();
                                    });
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                    let scroll = view.read(cx).onboarding_body_scroll.clone();
                                    let max_y = scroll.max_offset().y;
                                    let bounds = scroll.bounds();
                                    assert!(
                                        bounds.size.height > px(380.),
                                        "step {step} body height too small: {:?}",
                                        bounds.size
                                    );
                                    assert!(
                                        max_y <= px(1.),
                                        "step {step} overflowed vertically by {:?} (viewport {:?}, body {:?})",
                                        max_y,
                                        window.viewport_size(),
                                        bounds.size
                                    );
                                }
                            })
                            .unwrap();
                    }));
                    if let Err(payload) = &result {
                        if let Some(msg) = payload.downcast_ref::<String>() {
                            eprintln!("onboarding layout check failed: {msg}");
                        } else if let Some(msg) = payload.downcast_ref::<&str>() {
                            eprintln!("onboarding layout check failed: {msg}");
                        }
                    }
                    done.set(result.is_ok());
                    cx.quit();
                });
            })
            .detach();
        });
    assert!(passed.get());
}

#[test]
#[ignore = "requires a Windows desktop and graphics device"]
fn custom_theme_preset_reveals_visual_editor_and_restores_colors() {
    use arem_core::ThemePreset;

    let passed = Rc::new(std::cell::Cell::new(false));
    let done = passed.clone();
    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let settings = Settings::default();
            let state = cx.new(|_| AppState::new(settings));
            let opening = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(1200.), px(800.)),
                        cx,
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| StudioView::new(state, window, cx)),
            );
            cx.spawn(async move |cx| {
                let opened = opening.await;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let (handle, view) = opened.unwrap();
                    let draw = |cx: &mut gpui_kit::AsyncApp| {
                        handle
                            .update(cx, |_, window, cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                            })
                            .unwrap();
                    };

                    handle
                        .update(cx, |_, _, cx| {
                            view.update(cx, |v, cx| {
                                v.onboarding.dismiss();
                                v.tab = Tab::Theme;
                                cx.notify();
                            });
                        })
                        .unwrap();
                    draw(cx);
                    cx.update(|cx| {
                        assert_eq!(
                            view.read(cx).theme_controls.color_picker_count(),
                            0,
                            "built-in preset starts without inline color pickers"
                        );
                    });

                    // Clicking Custom reveals all 6 visual color pickers and hex inputs right on Appearance.
                    handle
                        .update(cx, |_, _, cx| {
                            view.update(cx, |v, cx| {
                                v.select_theme_preset(ThemePreset::Custom, cx);
                            });
                        })
                        .unwrap();
                    draw(cx);
                    let surface_picker = cx.update(|cx| {
                        assert_eq!(view.read(cx).theme_controls.color_picker_count(), 6);
                        for key in [
                            "color-surface",
                            "color-accent",
                            "color-text",
                            "color-border",
                            "color-muted",
                            "color-hover",
                        ] {
                            assert!(
                                view.read(cx).fields.contains_key(key),
                                "missing inline hex field {key}"
                            );
                        }
                        view.read(cx)
                            .theme_controls
                            .color_picker("color-surface")
                            .expect("surface picker")
                            .clone()
                    });

                    // Opening the visual ColorPicker popover renders both Palette and HSLA tabs cleanly.
                    handle
                        .update(cx, |_, _, cx| {
                            surface_picker.update(cx, |picker, cx| {
                                picker.set_open(true, cx);
                                picker.set_active_tab(0, cx);
                            });
                        })
                        .unwrap();
                    draw(cx);

                    handle
                        .update(cx, |_, _, cx| {
                            surface_picker.update(cx, |picker, cx| {
                                picker.set_active_tab(1, cx);
                            });
                        })
                        .unwrap();
                    draw(cx);

                    // Selecting a color emits ColorPickerEvent::Change, updating draft and synced hex input.
                    let chosen = crate::theme::parse_hex("#1E1633").unwrap();
                    handle
                        .update(cx, |_, window, cx| {
                            surface_picker.update(cx, |picker, cx| {
                                picker.select_color(chosen, window, cx);
                            });
                        })
                        .unwrap();
                    draw(cx);
                    cx.update(|cx| {
                        let studio = view.read(cx);
                        assert_eq!(studio.state.read(cx).draft.core.theme.background, "#1E1633");
                        assert_eq!(
                            studio.fields["color-surface"]
                                .input
                                .read(cx)
                                .value()
                                .as_str(),
                            "#1E1633"
                        );
                    });

                    // Switching to LightFluent and back to Custom restores the saved custom style.
                    handle
                        .update(cx, |_, _, cx| {
                            view.update(cx, |v, cx| {
                                v.select_theme_preset(ThemePreset::LightFluent, cx);
                            });
                        })
                        .unwrap();
                    draw(cx);
                    cx.update(|cx| {
                        assert_eq!(
                            view.read(cx).state.read(cx).draft.core.theme.background,
                            "#FAFAFA"
                        );
                    });

                    handle
                        .update(cx, |_, _, cx| {
                            view.update(cx, |v, cx| {
                                v.select_theme_preset(ThemePreset::Custom, cx);
                            });
                        })
                        .unwrap();
                    draw(cx);
                    cx.update(|cx| {
                        let studio = view.read(cx);
                        assert_eq!(studio.state.read(cx).draft.core.theme.background, "#1E1633");
                        assert_eq!(
                            studio.fields["color-surface"]
                                .input
                                .read(cx)
                                .value()
                                .as_str(),
                            "#1E1633"
                        );
                    });
                }));
                if let Err(payload) = &result {
                    if let Some(msg) = payload.downcast_ref::<String>() {
                        eprintln!("custom theme render check failed: {msg}");
                    } else if let Some(msg) = payload.downcast_ref::<&str>() {
                        eprintln!("custom theme render check failed: {msg}");
                    }
                }
                done.set(result.is_ok());
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert!(passed.get());
}
