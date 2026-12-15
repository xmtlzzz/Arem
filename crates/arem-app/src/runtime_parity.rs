//! C-01 single-ownership tests.
//!
//! The GPUI model and the renderer-neutral runtime must resolve the same
//! settings/context pair to byte-identical `ResolvedMenu` and `MenuView`
//! values, and the Win32 bridge must merge lazy branches exactly like the GPUI
//! `Branches` cache.

use std::sync::{Arc, mpsc};

use arem_core::{
    IpcResponse, MenuContext, MenuView, MenuViewItem, NativeItemRule, NativeMenuItem,
    NativeOperation, ResolvedEntry, ThemeConfig,
};
use arem_runtime::native_bridge::{NativeMenuBridge, resolve_shell, resolve_shell_menu};
use arem_runtime::settings::Settings;
use arem_runtime::taskbar;
use arem_runtime::ticket::PopupReply;
use arem_win::native_menu::{
    ActiveSelection, DeliverOutcome, ExpandDispatch, MenuKey, NativeMenuPalette, NativeMenuState,
    NativePopupOutcome, StateOutcome,
};

use crate::branches::{Branches, collect};
use crate::inspection::Recorder;
use crate::menu_view::MenuModel;

fn contexts() -> Vec<(&'static str, MenuContext)> {
    vec![
        ("file", MenuContext::sample_file()),
        ("folder", MenuContext::sample_folder()),
        ("background", MenuContext::sample_background()),
        ("taskbar", taskbar::context()),
        ("shift-file", MenuContext::sample_shift_file()),
    ]
}

fn settings() -> Vec<(&'static str, Settings)> {
    vec![
        ("zh-default", Settings::default()),
        ("en-preset", Settings::preset(arem_core::UiLocale::EnUs)),
    ]
}

#[test]
fn gpui_and_runtime_resolve_identical_menus_and_views() {
    for (settings_name, settings) in settings() {
        for (context_name, context) in contexts() {
            let scenario = format!("{settings_name}/{context_name}");
            let gpui = MenuModel::from_shell(&settings, &context);
            let runtime = resolve_shell_menu(&settings, &context);
            assert_eq!(gpui.menu, runtime, "{scenario}: resolved menu");
            assert_eq!(
                MenuView::from_resolved(&gpui.menu),
                MenuView::from_resolved(&runtime),
                "{scenario}: projected view"
            );

            // The preview model (without the local editor fallback) uses the
            // same base pipeline, so Studio previews cannot drift either.
            let preview = MenuModel::new(&settings, &context);
            assert_eq!(
                preview.menu,
                resolve_shell(&settings, &context).menu,
                "{scenario}: preview base"
            );
        }
    }
}

#[test]
fn lazy_branch_rules_and_inspection_capture_match_gpui_branches_parity() {
    let mut settings = Settings::default();
    settings.core.native_rules = vec![
        NativeItemRule {
            find: Vec::new(),
            id: "group".into(),
            enabled: true,
            title: Some("Tools".into()),
            verb: None,
            parent_path: Some(vec![]),
            condition: Default::default(),
            operation: NativeOperation::MoveToSubmenu {
                submenu_title: "Extras".into(),
                submenu_icon: None,
            },
        },
        NativeItemRule {
            find: Vec::new(),
            id: "rename-child".into(),
            enabled: true,
            title: Some("Test entry".into()),
            verb: None,
            parent_path: Some(vec!["Tools".into()]),
            condition: Default::default(),
            operation: NativeOperation::Rename {
                new_title: "Renamed child".into(),
                new_icon: None,
            },
        },
    ];
    let mut ctx = MenuContext::sample_file();
    ctx.native_items = vec![NativeMenuItem {
        title: "Tools".into(),
        deferred: true,
        ..Default::default()
    }];
    let raw_reply = vec![NativeMenuItem {
        title: "Test entry".into(),
        command_id: 42,
        ..Default::default()
    }];

    // Reference GPUI `Branches` resolution.
    let (send, receive) = mpsc::channel();
    let gpui_root = MenuModel::from_shell(&settings, &ctx);
    let gpui_branches = Branches::new(settings.clone(), ctx.clone(), send, None);
    let mut indices = Vec::new();
    for entry in &gpui_root.menu.entries {
        if let ResolvedEntry::SubMenu(sub) = entry {
            collect(sub, &mut indices);
        }
    }
    assert_eq!(indices, [0]);
    assert!(gpui_branches.plan(indices));
    let (_, pending) = gpui_branches.next().unwrap();
    receive.recv().unwrap().deliver(raw_reply.clone());
    assert!(gpui_branches.merge(0, pending.try_recv().unwrap()));
    let gpui_merged = gpui_branches.resolve_changes().unwrap();

    // Native bridge resolution + the Studio one-shot inspection capture. The
    // same `Ticket` is adapted to the bridge's thread-safe hook.
    let recorder = Recorder::default();
    let (reply, _rx) = PopupReply::new(922);
    let request = Arc::downgrade(&reply.ticket);
    let capture = recorder.arm();
    let capture_ticket = recorder.begin(request.clone(), &ctx).unwrap();

    let bridge = NativeMenuBridge::new(922, settings, ctx, Some(capture_ticket.hook()));
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(
        bridge.initial_view().clone(),
        palette,
        Some((1280.0, 720.0)),
    );

    // Navigate Extras -> Tools (deferred_index == Some(0)).
    let extras_idx = state
        .visible_items()
        .iter()
        .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.title == "Extras"))
        .expect("Extras group");
    state.set_selection(Some(ActiveSelection::Item(extras_idx)));
    assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);

    let tools_idx = state
        .visible_items()
        .iter()
        .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.deferred_index == Some(0)))
        .expect("Tools deferred submenu inside Extras");
    state.set_selection(Some(ActiveSelection::Item(tools_idx)));
    let StateOutcome::RequestExpand(req) = state.on_key(MenuKey::Right) else {
        panic!("expected RequestExpand for Tools");
    };

    let session = bridge.session();
    assert!(matches!(
        session.submit_request(&req),
        ExpandDispatch::Pending(_)
    ));
    let fetch = session.take_next_fetch().unwrap();
    assert_eq!(
        session.deliver_reply(fetch.generation, fetch.deferred_index, raw_reply),
        DeliverOutcome::Applied
    );
    bridge.sync_inspection();
    let updates = session.take_ready_updates();
    assert!(state.apply_deferred_branch(
        updates[0].generation,
        updates[0].deferred_index,
        &updates[0].entries
    ));

    // ResolvedMenu matches GPUI `Branches` identically.
    assert_eq!(bridge.resolved_menu(), gpui_merged.menu);

    // Searching "renamed child" finds the renamed child with the same breadcrumb.
    assert!(state.push_str("renamed child"));
    assert_eq!(state.visible_items().len(), 1);
    assert_eq!(
        state.filtered_breadcrumb(0),
        Some(&["Extras".to_owned(), "Tools".to_owned()][..])
    );
    let binding = state.on_key(MenuKey::Enter).into_binding().unwrap();
    let res = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding));
    assert_eq!(
        res.response,
        IpcResponse::InvokeNative {
            request_id: 922,
            command_id: 42,
        }
    );

    // The Studio inspection hook captured the expanded branch exactly once.
    assert!(recorder.finish(&request));
    let recorded = capture.take().expect("inspection snapshot");
    assert_eq!(recorded.native_items[0].children[0].title, "Test entry");
    assert!(capture.take().is_none());
}

#[test]
fn gpui_and_runtime_deduplicate_dual_notepad_entries_identically() {
    let settings = Settings::default();
    let mut ctx = MenuContext::sample_file();
    ctx.native_items.push(NativeMenuItem {
        command_id: 31001,
        title: "以 Notepad++ 编辑".into(),
        enabled: true,
        ..Default::default()
    });
    ctx.native_items.push(NativeMenuItem {
        command_id: 31110,
        title: "以 Notepad++ 编辑".into(),
        enabled: false,
        ..Default::default()
    });

    let gpui = MenuModel::from_shell(&settings, &ctx);
    let runtime = resolve_shell_menu(&settings, &ctx);
    assert_eq!(gpui.menu, runtime);
    let editors = gpui.menu.filter_flat("Notepad++");
    assert_eq!(editors.len(), 1);
    assert!(editors[0].enabled);
    assert_eq!(
        editors[0].origin,
        arem_core::ResolvedOrigin::Native {
            command_id: 31001,
            verb: None,
        }
    );
}
