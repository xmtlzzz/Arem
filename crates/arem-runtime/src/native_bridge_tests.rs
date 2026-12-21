use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use arem_core::{
    BackdropStyle, BuiltinCommand, IpcRequest, IpcResponse, ItemAction, MenuActionBinding,
    MenuCommandRef, MenuContext, MenuViewItem, NativeItemRule, NativeMenuItem, NativeOperation,
    TargetKind, ThemeConfig, ThemePreset, UiLocale, VirtualContext, VirtualFolder,
    default_nilesoft_config_for,
};
use arem_win::native_menu::{
    ActiveSelection, DeliverOutcome, ExpandDispatch, MenuKey, NativeMenuPalette, NativeMenuState,
    NativePopupOutcome, StateOutcome,
};
use arem_win::pipe::{PipeClient, PipeServer, PopupCancellation};

use super::*;

fn sample_settings() -> Settings {
    Settings {
        core: default_nilesoft_config_for(UiLocale::ZhCn),
        ..Default::default()
    }
}

fn trial_settings() -> Settings {
    let mut settings = sample_settings();
    settings.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
    settings
}

fn local_txt_context() -> MenuContext {
    let mut context = MenuContext::sample_file();
    context.paths = vec![r"C:\Users\Alex\Projects\Arem Studio\notes.txt".into()];
    context.targets = vec![TargetKind::File];
    context.virtual_context = None;
    context
}

fn local_folder_context() -> MenuContext {
    let mut context = MenuContext::sample_folder();
    context.paths = vec![r"D:\Work\Arem".into()];
    context.targets = vec![TargetKind::Directory];
    context.virtual_context = None;
    context
}

#[test]
fn borrowed_resolved_menu_check_sees_nested_custom_action() {
    let bridge = NativeMenuBridge::new(9201, enabled_settings(), local_txt_context(), None);
    fn contains_action(entries: &[ResolvedEntry], target: &str) -> bool {
        entries.iter().any(|entry| match entry {
            ResolvedEntry::Action(action) => action.id == target,
            ResolvedEntry::SubMenu(submenu) => contains_action(&submenu.children, target),
            ResolvedEntry::Separator => false,
        })
    }
    assert!(bridge.with_resolved_menu(|menu| contains_action(&menu.entries, "copy-full-path")));
    assert_eq!(
        bridge.with_resolved_menu(|menu| menu.entries.len()),
        bridge.resolved_menu().entries.len()
    );
}

#[test]
fn native_trial_eligibility_covers_scene_theme_accessibility_and_config_gate() {
    let settings = trial_settings();
    let txt = local_txt_context();
    let folder = local_folder_context();

    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &txt, false, false, false),
        Ok(())
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &folder, false, false, false),
        Ok(())
    );
    let mut upper = txt.clone();
    upper.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\NOTES.TXT".into();
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &upper, false, false, false),
        Ok(())
    );

    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &txt, true, false, false),
        Err(NativeTrialFallbackReason::InspectorArmed)
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &txt, false, true, false),
        Err(NativeTrialFallbackReason::ScreenReader)
    );

    let mut icon_pack = settings.clone();
    icon_pack.appearance.icon_pack = "Ocean".into();
    assert_eq!(
        evaluate_native_trial_eligibility(&icon_pack, &txt, false, false, false),
        Ok(())
    );

    let mut opacity = settings.clone();
    opacity.appearance.opacity = Some(0.75);
    assert_eq!(
        evaluate_native_trial_eligibility(&opacity, &txt, false, false, false),
        Ok(())
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&opacity, &txt, false, true, false),
        Err(NativeTrialFallbackReason::ScreenReader),
        "opacity themes still defer to GPUI for active screen readers"
    );

    let mut transparent_backdrop = settings.clone();
    transparent_backdrop.core.theme.backdrop = BackdropStyle::Transparent;
    assert_eq!(
        evaluate_native_trial_eligibility(&transparent_backdrop, &txt, false, false, false),
        Ok(())
    );
    let mut alpha_background = settings.clone();
    alpha_background.core.theme.background = "#20202080".into();
    assert_eq!(
        evaluate_native_trial_eligibility(&alpha_background, &txt, false, false, false),
        Ok(())
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&transparent_backdrop, &txt, false, false, true),
        Ok(())
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&transparent_backdrop, &txt, false, true, false),
        Err(NativeTrialFallbackReason::ScreenReader)
    );

    let mut markdown = txt.clone();
    markdown.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\notes.md".into();
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &markdown, false, false, false),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );

    let mut multi = txt.clone();
    multi
        .paths
        .push(r"C:\Users\Alex\Projects\Arem Studio\other.txt".into());
    multi.targets.push(TargetKind::Multiple);
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &multi, false, false, false),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );

    for target in [
        TargetKind::Background,
        TargetKind::Taskbar,
        TargetKind::Desktop,
        TargetKind::Drive,
        TargetKind::Multiple,
    ] {
        let mut context = txt.clone();
        context.targets = vec![target];
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &context, false, false, false),
            Err(NativeTrialFallbackReason::UnsupportedScene)
        );
    }

    let mut unc = txt.clone();
    unc.paths[0] = r"\\server\share\notes.txt".into();
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &unc, false, false, false),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
    let mut virtual_folder = txt.clone();
    virtual_folder.virtual_context = Some(VirtualContext {
        id: VirtualFolder::ThisPc,
        count: 1,
    });
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &virtual_folder, false, false, false),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
    let mut background = MenuContext::sample_background();
    background.paths = vec![r"C:\Users\Alex\Projects".into()];
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &background, false, false, false),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );

    assert!(native_trial_config_eligible_with(
        &settings, false, false, false
    ));
    assert!(!native_trial_config_eligible_with(
        &settings, true, false, false
    ));
    assert!(native_trial_config_eligible_with(
        &icon_pack, false, false, false
    ));
    assert!(native_trial_config_eligible_with(
        &opacity, false, false, false
    ));
    assert!(native_trial_config_eligible_with(
        &transparent_backdrop,
        false,
        false,
        false
    ));
    let mut off = settings.clone();
    off.core.behavior.native_renderer = NativeRendererMode::Off;
    assert!(!native_trial_config_eligible_with(
        &off, false, false, false
    ));
}

#[test]
fn runtime_trial_allows_an_armed_inspector_and_taskbar_uses_the_renderer_gate() {
    let settings = trial_settings();
    let txt = local_txt_context();
    // The in-process GPUI trial still refuses to race a local inspector.
    assert_eq!(
        check_native_trial_eligibility(&settings, &txt, true),
        Err(NativeTrialFallbackReason::InspectorArmed)
    );
    // The standalone runtime captures natively while armed.
    assert_eq!(
        check_runtime_native_trial_eligibility(&settings, &txt, true),
        Ok(())
    );
    let mut markdown = txt.clone();
    markdown.paths[0] = r"C:\Users\Alex\Projects\Arem Studio\notes.md".into();
    assert_eq!(
        check_runtime_native_trial_eligibility(&settings, &markdown, true),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );

    assert!(native_taskbar_eligible(&settings));
    let mut off = settings.clone();
    off.core.behavior.native_renderer = NativeRendererMode::Off;
    assert!(!native_taskbar_eligible(&off));
    let mut icon_pack = settings.clone();
    icon_pack.appearance.icon_pack = "Ocean".into();
    assert!(native_taskbar_eligible(&icon_pack));
    let mut opacity = settings.clone();
    opacity.appearance.opacity = Some(0.5);
    assert!(native_taskbar_eligible(&opacity));
    let mut transparent = settings.clone();
    transparent.core.theme.backdrop = BackdropStyle::Transparent;
    assert!(native_taskbar_eligible(&transparent));
}

fn enabled_settings() -> Settings {
    let mut settings = sample_settings();
    settings.core.behavior.native_renderer = NativeRendererMode::Enabled;
    settings
}

#[test]
fn fresh_config_uses_native_with_default_theme_and_keeps_fallbacks() {
    let path = std::env::temp_dir().join(format!("arem-missing-{}.toml", std::process::id()));
    let settings = Settings::read_file(&path, true).unwrap();
    let mut ctx = local_txt_context();
    ctx.paths[0] = r"C:\Source\lib.rs".into();
    let check = |reader| evaluate_native_trial_eligibility(&settings, &ctx, false, reader, false);
    assert_eq!(check(false), Ok(()));
    assert_eq!(check(true), Err(NativeTrialFallbackReason::ScreenReader));
    ctx.paths[0] = r"\\server\share\lib.rs".into();
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &ctx, false, false, false),
        Ok(())
    );
}

#[test]
fn enabled_mode_covers_every_local_scene() {
    let settings = enabled_settings();
    let eligible = |context: &MenuContext| {
        evaluate_native_trial_eligibility(&settings, context, false, false, false)
    };
    let txt = local_txt_context();
    let folder = local_folder_context();
    assert_eq!(eligible(&txt), Ok(()));
    assert_eq!(eligible(&folder), Ok(()));

    // Any extension, not just `.txt`.
    for name in ["notes.md", "archive.zip", "script.ps1", "LICENSE"] {
        let mut context = txt.clone();
        context.paths[0] = format!(r"C:\Users\Alex\Projects\Arem Studio\{name}");
        assert_eq!(eligible(&context), Ok(()), "{name}");
    }

    // Local multi-selection: files, folders, and a mixture.
    let mut files = txt.clone();
    files
        .paths
        .push(r"C:\Users\Alex\Projects\Arem Studio\other.md".into());
    files.targets.push(TargetKind::Multiple);
    assert_eq!(eligible(&files), Ok(()));
    let mut mixed = files.clone();
    mixed.paths[1] = r"D:\Work\Arem".into();
    mixed.targets = vec![
        TargetKind::File,
        TargetKind::Directory,
        TargetKind::Multiple,
    ];
    assert_eq!(eligible(&mixed), Ok(()));

    // A local drive root.
    let mut drive = txt.clone();
    drive.paths[0] = r"C:\".into();
    drive.targets = vec![TargetKind::Drive];
    assert_eq!(eligible(&drive), Ok(()));

    // Blank folder and desktop space: no selection, local owning folder.
    let background = MenuContext::sample_background();
    assert!(background.paths.is_empty());
    assert_eq!(eligible(&background), Ok(()));
    let mut desktop = background.clone();
    desktop.targets = vec![TargetKind::Desktop];
    assert_eq!(eligible(&desktop), Ok(()));
    // A blank capture may also carry the folder as an explicit local path.
    let mut folder_background = background.clone();
    folder_background.paths = vec![r"C:\Users\Alex\Projects".into()];
    assert_eq!(eligible(&folder_background), Ok(()));
}

#[test]
fn enabled_mode_keeps_every_display_time_safety_fallback() {
    let settings = enabled_settings();
    let txt = local_txt_context();
    let eligible = |settings: &Settings, context: &MenuContext| {
        evaluate_native_trial_eligibility(settings, context, false, false, false)
    };

    let mut taskbar = txt.clone();
    taskbar.targets = vec![TargetKind::Taskbar];
    assert_eq!(
        eligible(&settings, &taskbar),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
    let mut virtual_target = txt.clone();
    virtual_target.targets = vec![TargetKind::Virtual];
    assert_eq!(
        eligible(&settings, &virtual_target),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
    let mut virtual_folder = txt.clone();
    virtual_folder.virtual_context = Some(VirtualContext {
        id: VirtualFolder::ThisPc,
        count: 1,
    });
    assert_eq!(eligible(&settings, &virtual_folder), Ok(()));
    let virtual_sample = MenuContext::sample_virtual_for(UiLocale::EnUs);
    assert!(virtual_sample.virtual_context.is_some());
    assert_eq!(eligible(&settings, &virtual_sample), Ok(()));
    let mut unc = txt.clone();
    unc.paths[0] = r"\\server\share\notes.txt".into();
    assert_eq!(eligible(&settings, &unc), Ok(()));
    let mut extended_unc = txt.clone();
    extended_unc.paths[0] = r"\\?\UNC\server\share\dir\notes.txt".into();
    assert_eq!(eligible(&settings, &extended_unc), Ok(()));
    let mut unc_folder = txt.clone();
    unc_folder.paths[0] = r"\\server\share\Projects".into();
    unc_folder.targets = vec![TargetKind::Directory];
    assert_eq!(eligible(&settings, &unc_folder), Ok(()));
    let mut unc_multi = txt.clone();
    unc_multi.paths = vec![
        r"C:\Users\Alex\Projects\Arem Studio\notes.txt".into(),
        r"\\server\share\other.txt".into(),
    ];
    unc_multi.targets = vec![TargetKind::File, TargetKind::Multiple];
    assert_eq!(eligible(&settings, &unc_multi), Ok(()));
    for malformed in [
        r"\\server",
        r"\\server\",
        r"\\server\\share",
        r"\\?\UNC\server",
        r"\\?\UNC\server\",
        r"\\.\pipe\notes.txt",
        r"\\?\C:\notes.txt",
        r"\\server\share\..\notes.txt",
        r"\\server\share\bad:name",
        r"\\server\share\\notes.txt",
    ] {
        let mut bad = txt.clone();
        bad.paths[0] = malformed.into();
        assert_eq!(
            eligible(&settings, &bad),
            Err(NativeTrialFallbackReason::UnsupportedScene),
            "{malformed}"
        );
    }
    let mut relative = txt.clone();
    relative.paths[0] = r"notes.txt".into();
    assert_eq!(
        eligible(&settings, &relative),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
    let mut empty = txt.clone();
    empty.paths.clear();
    assert_eq!(
        eligible(&settings, &empty),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
    let mut unc_background = MenuContext::sample_background();
    unc_background.directory = Some(r"\\server\share".into());
    assert_eq!(eligible(&settings, &unc_background), Ok(()));
    let mut no_folder = MenuContext::sample_background();
    no_folder.directory = None;
    assert_eq!(
        eligible(&settings, &no_folder),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );

    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &txt, true, false, false),
        Err(NativeTrialFallbackReason::InspectorArmed)
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&settings, &txt, false, true, false),
        Err(NativeTrialFallbackReason::ScreenReader)
    );
    let mut icon_pack = settings.clone();
    icon_pack.appearance.icon_pack = "Ocean".into();
    assert_eq!(eligible(&icon_pack, &txt), Ok(()));
    let mut opacity = settings.clone();
    opacity.appearance.opacity = Some(0.75);
    assert_eq!(eligible(&opacity, &txt), Ok(()));
    let mut transparent = settings.clone();
    transparent.core.theme.backdrop = BackdropStyle::Transparent;
    assert_eq!(eligible(&transparent, &txt), Ok(()));
    assert_eq!(
        evaluate_native_trial_eligibility(&transparent, &txt, false, false, true),
        Ok(())
    );
    assert_eq!(
        evaluate_native_trial_eligibility(&transparent, &txt, false, true, false),
        Err(NativeTrialFallbackReason::ScreenReader)
    );
    let mut off = settings.clone();
    off.core.behavior.native_renderer = NativeRendererMode::Off;
    assert_eq!(
        eligible(&off, &txt),
        Err(NativeTrialFallbackReason::UnsupportedScene)
    );
}

#[test]
fn enabled_mode_is_config_eligible_and_keeps_the_shared_gates() {
    let settings = enabled_settings();
    assert!(native_trial_config_eligible_with(
        &settings, false, false, false
    ));
    assert!(!native_trial_config_eligible_with(
        &settings, true, false, false
    ));
    assert!(!native_trial_config_eligible_with(
        &settings, false, true, false
    ));
    let mut icon_pack = settings.clone();
    icon_pack.appearance.icon_pack = "Ocean".into();
    assert!(native_trial_config_eligible_with(
        &icon_pack, false, false, false
    ));
    let mut opacity = settings.clone();
    opacity.appearance.opacity = Some(0.5);
    assert!(native_trial_config_eligible_with(
        &opacity, false, false, false
    ));
    let mut transparent = settings.clone();
    transparent.core.theme.backdrop = BackdropStyle::Transparent;
    assert!(native_trial_config_eligible_with(
        &transparent,
        false,
        false,
        false
    ));
    let mut off = settings.clone();
    off.core.behavior.native_renderer = NativeRendererMode::Off;
    assert!(!native_trial_config_eligible_with(
        &off, false, false, false
    ));
    assert!(native_taskbar_eligible(&settings));
}

#[test]
fn native_icon_pack_config_maps_variant_theme_and_clamps_size() {
    use crate::settings::IconVariant;

    let mut settings = enabled_settings();
    settings.core.theme = ThemeConfig::from_preset(ThemePreset::LightFluent);
    settings.appearance.icon_pack = "  Ocean  ".into();
    settings.appearance.icon_size = 99;
    settings.appearance.icon_variant = IconVariant::Auto;
    let config = native_icon_pack_config(&settings);
    assert_eq!(config.name, "Ocean");
    assert_eq!(config.icon_size, 20);
    assert!(!config.dark);

    settings.core.theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    assert!(native_icon_pack_config(&settings).dark);
    settings.appearance.icon_size = 1;
    settings.appearance.icon_variant = IconVariant::Light;
    let config = native_icon_pack_config(&settings);
    assert_eq!(config.icon_size, 12);
    assert!(!config.dark);
    settings.appearance.icon_variant = IconVariant::Dark;
    assert!(native_icon_pack_config(&settings).dark);

    let context = local_txt_context();
    let bridge = NativeMenuBridge::new(9301, settings.clone(), context, None);
    assert_eq!(
        bridge.icon_pack_config(),
        &native_icon_pack_config(&settings)
    );
}

#[test]
fn native_popup_options_receive_the_clamped_icon_pack_configuration() {
    use crate::settings::IconVariant;

    let mut settings = enabled_settings();
    settings.appearance.icon_pack = "Ocean".into();
    settings.appearance.icon_variant = IconVariant::Dark;
    settings.appearance.icon_size = 250;
    let context = local_txt_context();
    let mut bridge = NativeMenuBridge::new(9302, settings.clone(), context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9302, Duration::from_secs(30));
    let stopping = AtomicBool::new(false);
    let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
    let captured = Arc::new(std::sync::Mutex::new(None));
    let seen = Arc::clone(&captured);
    let _ = run_native_trial_popup(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        Box::new(move |_view, _theme, _cursor, options| {
            *seen.lock().expect("capture lock") = Some((
                options.icon_pack.clone(),
                options.palette_overrides.icon_size,
            ));
            Ok(NativePopupOutcome::Dismissed)
        }),
    );
    let captured_value = (*captured.lock().expect("capture lock"))
        .clone()
        .expect("popup executor ran");
    let (pack, palette_size) = captured_value;
    assert_eq!(pack, native_icon_pack_config(&settings));
    assert_eq!(pack.name, "Ocean");
    assert_eq!(pack.icon_size, 20);
    assert!(pack.dark);
    assert_eq!(palette_size, Some(20.0));
}

#[test]
fn shared_shell_resolution_drops_third_party_disabled_placeholders_for_both_renderers() {
    let settings = sample_settings();
    let mut context = MenuContext::sample_file_for(UiLocale::ZhCn);
    context.native_items.push(NativeMenuItem {
        command_id: 42001,
        title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    });
    context.native_items.push(NativeMenuItem {
        command_id: 42002,
        title: "7-Zip".into(),
        enabled: false,
        ..Default::default()
    });
    let menu = resolve_shell_menu(&settings, &context);
    let rows = menu.filter_flat("7-Zip");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].enabled);
    assert_eq!(
        rows[0].origin,
        ResolvedOrigin::Native {
            command_id: 42001,
            verb: None,
        }
    );
    // The same cleanup feeds `MenuView::from_resolved` for the GPUI renderer.
    let view = MenuView::from_resolved(&menu);
    fn count_rows(items: &[MenuViewItem]) -> usize {
        items
            .iter()
            .map(|item| match item {
                MenuViewItem::Action(row) => usize::from(row.title.contains("7-Zip")),
                MenuViewItem::SubMenu(row) => {
                    usize::from(row.title.contains("7-Zip")) + count_rows(&row.children)
                }
                MenuViewItem::Separator => 0,
            })
            .sum()
    }
    assert_eq!(count_rows(&view.items), 1);
}

#[test]
fn resolves_native_lazy_child_custom_disabled_and_dismissed_with_single_shot_guard() {
    let settings = sample_settings();
    let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
    let deferred_idx = ctx.native_items.len();
    ctx.native_items.push(NativeMenuItem {
        deferred: true,
        title: "7-Zip".into(),
        raw_title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    });
    ctx.native_items.push(NativeMenuItem {
        command_id: 7777,
        title: "Disabled Native".into(),
        raw_title: "Disabled Native".into(),
        enabled: false,
        ..Default::default()
    });
    ctx.native_items.push(NativeMenuItem {
        title: "Disabled Group".into(),
        raw_title: "Disabled Group".into(),
        enabled: false,
        children: vec![NativeMenuItem {
            command_id: 7778,
            title: "Nested Under Disabled".into(),
            raw_title: "Nested Under Disabled".into(),
            enabled: true,
            ..Default::default()
        }],
        ..Default::default()
    });

    // 1. Lazily expand deferred submenu and activate a native command inside it.
    let original = Arc::new(ctx.clone());
    let shared = Arc::new(settings.clone());
    let before = Instant::now();
    let bridge = NativeMenuBridge::new(1001, Arc::clone(&shared), Arc::clone(&original), None);
    assert!(before <= bridge.build_start && bridge.build_start <= bridge.build_end);
    assert!(bridge.build_end <= Instant::now());
    assert!(Arc::ptr_eq(
        &bridge.state.lock().unwrap().context,
        &original
    ));
    assert_eq!(Arc::strong_count(&shared), 2);
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(
        bridge.initial_view().clone(),
        palette,
        Some((1280.0, 720.0)),
    );

    let sub_pos = state
        .visible_items()
        .iter()
        .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.deferred_index == Some(deferred_idx)))
        .expect("deferred submenu row");
    state.set_selection(Some(ActiveSelection::Item(sub_pos)));
    let StateOutcome::RequestExpand(req) = state.on_key(MenuKey::Right) else {
        panic!("expected RequestExpand");
    };
    assert_eq!(req.deferred_index, deferred_idx);

    let session = bridge.session();
    assert!(matches!(
        session.submit_request(&req),
        ExpandDispatch::Pending(_)
    ));
    let fetch = session.take_next_fetch().expect("queued fetch");
    assert_eq!(fetch.deferred_index, deferred_idx);

    // Before expansion, command_id 9123 is unknown and MUST NOT dispatch!
    let premature_binding = MenuActionBinding {
        id: "native:9123".into(),
        title: "Extract Here".into(),
        command: MenuCommandRef::Native {
            command_id: 9123,
            verb: None,
        },
        from_quick_bar: false,
    };
    assert!(matches!(
        resolve_binding_in_menu(&bridge.resolved_menu(), &premature_binding),
        MenuActivation::Dismissed
    ));

    // Deliver lazy Explorer items -> resolves & projects into state!
    assert_eq!(
        session.deliver_reply(
            fetch.generation,
            fetch.deferred_index,
            vec![NativeMenuItem {
                command_id: 9123,
                title: "Extract Here".into(),
                raw_title: "Extract Here".into(),
                enabled: true,
                ..Default::default()
            }],
        ),
        DeliverOutcome::Applied
    );
    assert!(original.native_items[deferred_idx].children.is_empty());
    assert!(!Arc::ptr_eq(
        &bridge.state.lock().unwrap().context,
        &original
    ));
    let updates = session.take_ready_updates();
    assert_eq!(updates.len(), 1);
    assert!(state.apply_deferred_branch(
        updates[0].generation,
        updates[0].deferred_index,
        &updates[0].entries
    ));
    let binding = state
        .on_key(MenuKey::Enter)
        .into_binding()
        .expect("lazy child binding");

    let result = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding.clone()));
    assert_eq!(
        result.response,
        IpcResponse::InvokeNative {
            request_id: 1001,
            command_id: 9123,
        }
    );
    assert!(matches!(
        result.activation,
        MenuActivation::Native {
            command_id: 9123,
            ref title
        } if title == "Extract Here"
    ));
    assert!(result.custom_execution.is_none());
    assert_eq!(bridge.execution_count(), 1);
    assert!(session.is_cancelled());

    // Single-shot guard: a second activation on the same bridge is ignored -> Dismissed!
    let duplicate = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding));
    assert_eq!(
        duplicate.response,
        IpcResponse::Dismissed { request_id: 1001 }
    );
    assert!(matches!(duplicate.activation, MenuActivation::Dismissed));
    assert_eq!(bridge.execution_count(), 1);

    // 2. Custom rule_id resolves to exact ItemAction + ExecutedCustom.
    let custom_bridge = NativeMenuBridge::new(1002, settings.clone(), ctx.clone(), None);
    let custom_binding = custom_bridge
        .initial_view()
        .find_by_action_id("copy-full-path")
        .expect("copy-full-path binding")
        .clone();
    let custom_result = custom_bridge.finish_to_ipc(NativePopupOutcome::Activated(custom_binding));
    assert_eq!(
        custom_result.response,
        IpcResponse::ExecutedCustom {
            request_id: 1002,
            item_id: "copy-full-path".into(),
        }
    );
    let pending_custom = custom_result
        .custom_execution
        .expect("pending custom execution");
    assert_eq!(pending_custom.rule_id, "copy-full-path");
    assert_eq!(
        pending_custom.action,
        ItemAction::Builtin {
            command: BuiltinCommand::CopyPaths
        }
    );
    assert!(pending_custom.context.native_items.is_empty());
    assert_eq!(custom_bridge.execution_count(), 1);

    // 3. Disabled item, disabled parent descendant, unknown command_id, and dismissal => Dismissed (0 executions).
    for (req_id, bad_outcome) in [
        (
            1003,
            NativePopupOutcome::Activated(MenuActionBinding {
                id: "native:7777".into(),
                title: "Disabled Native".into(),
                command: MenuCommandRef::Native {
                    command_id: 7777,
                    verb: None,
                },
                from_quick_bar: false,
            }),
        ),
        (
            1004,
            NativePopupOutcome::Activated(MenuActionBinding {
                id: "native:7778".into(),
                title: "Nested Under Disabled".into(),
                command: MenuCommandRef::Native {
                    command_id: 7778,
                    verb: None,
                },
                from_quick_bar: false,
            }),
        ),
        (
            1005,
            NativePopupOutcome::Activated(MenuActionBinding {
                id: "native:99999".into(),
                title: "Fabricated".into(),
                command: MenuCommandRef::Native {
                    command_id: 99999,
                    verb: None,
                },
                from_quick_bar: false,
            }),
        ),
        (1006, NativePopupOutcome::Dismissed),
    ] {
        let b = NativeMenuBridge::new(req_id, settings.clone(), ctx.clone(), None);
        let res = b.finish_to_ipc(bad_outcome);
        assert_eq!(res.response, IpcResponse::Dismissed { request_id: req_id });
        assert!(matches!(res.activation, MenuActivation::Dismissed));
        assert!(res.custom_execution.is_none());
        assert_eq!(b.execution_count(), 0);
    }
}

#[test]
fn named_pipe_e2e_bridge_expands_renamed_branch_and_invokes_native() {
    let pipe_name = format!(r"\\.\pipe\arem-b03-bridge-e2e-{}", std::process::id());
    let mut settings = Settings::default();
    settings.core.native_rules = vec![NativeItemRule {
        find: Vec::new(),
        id: "rename-extract".into(),
        enabled: true,
        title: Some("Extract Here".into()),
        verb: None,
        parent_path: Some(vec!["7-Zip".into()]),
        condition: Default::default(),
        operation: NativeOperation::Rename {
            new_title: "解压到当前文件夹".into(),
            new_icon: None,
        },
    }];

    let _server = PipeServer::try_bind(&pipe_name)
        .unwrap()
        .unwrap()
        .serve_with_submenus(move |req, load| {
            let IpcRequest::ShowContextMenu {
                request_id,
                context,
            } = req
            else {
                return IpcResponse::Ack;
            };
            let cancel = PopupCancellation::open(request_id).unwrap();
            assert!(cancel.mark_shown());

            let bridge = NativeMenuBridge::new(request_id, settings.clone(), context, None);
            let session = bridge.session();
            let view = bridge.initial_view().clone();

            let (ready_tx, ready_rx) = mpsc::channel();
            session.set_notifier(Some(Arc::new(move || {
                let _ = ready_tx.send(());
            })));

            let ui_session = session.clone();
            let outcome = thread::scope(|scope| {
                let ui = scope.spawn(move || {
                    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
                    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
                    let idx = state
                        .visible_items()
                        .iter()
                        .position(|i| {
                            matches!(i, MenuViewItem::SubMenu(s) if s.deferred_index == Some(0))
                        })
                        .expect("7-Zip deferred row");
                    state.set_selection(Some(ActiveSelection::Item(idx)));
                    let StateOutcome::RequestExpand(expand) = state.on_key(MenuKey::Right) else {
                        panic!("expected RequestExpand");
                    };
                    assert!(matches!(
                        ui_session.submit_request(&expand),
                        ExpandDispatch::Pending(_)
                    ));
                    ready_rx
                        .recv_timeout(Duration::from_secs(2))
                        .expect("branch ready notification");
                    let updates = ui_session.take_ready_updates();
                    assert_eq!(updates.len(), 1);
                    assert!(state.apply_deferred_branch(
                        updates[0].generation,
                        updates[0].deferred_index,
                        &updates[0].entries
                    ));
                    assert!(matches!(
                        state.visible_items().first(),
                        Some(MenuViewItem::Action(row)) if row.title == "解压到当前文件夹"
                    ));
                    let binding = state.on_key(MenuKey::Enter).into_binding().unwrap();
                    ui_session.cancel();
                    NativePopupOutcome::Activated(binding)
                });
                session.pump_with_loader(load, Duration::from_millis(5), || cancel.is_cancelled());
                ui.join().unwrap()
            });

            bridge.finish_to_ipc(outcome).response
        })
        .unwrap();

    let mut ctx = MenuContext::sample_file();
    ctx.native_items = vec![NativeMenuItem {
        deferred: true,
        title: "7-Zip".into(),
        raw_title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    }];
    let req = IpcRequest::ShowContextMenu {
        request_id: 4301,
        context: ctx,
    };
    let mut expand_calls = 0usize;
    let response = PipeClient::request_popup_with_submenus(
        &pipe_name,
        &req,
        500,
        1_500,
        5_000,
        Some(&mut |index| {
            expand_calls += 1;
            assert_eq!(index, 0);
            vec![NativeMenuItem {
                command_id: 5050,
                title: "Extract Here".into(),
                raw_title: "Extract Here".into(),
                enabled: true,
                ..Default::default()
            }]
        }),
    )
    .unwrap();

    assert_eq!(expand_calls, 1);
    assert_eq!(
        response,
        IpcResponse::InvokeNative {
            request_id: 4301,
            command_id: 5050,
        }
    );
}

#[test]
fn fast_deferred_root_expands_root_rule_and_dispatches_native_command() {
    let mut settings = sample_settings();
    settings.core.native_rules = vec![NativeItemRule {
        id: "rename-root-open".into(),
        enabled: true,
        verb: None,
        title: Some("Open".into()),
        find: Vec::new(),
        parent_path: None,
        condition: Default::default(),
        operation: NativeOperation::Rename {
            new_title: "Open (root rule)".into(),
            new_icon: None,
        },
    }];
    let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
    ctx.native_items = vec![NativeMenuItem {
        deferred: true,
        command_id: 0,
        title: "System menu".into(),
        enabled: true,
        ..Default::default()
    }];
    ctx.capture = Some(Box::new(arem_core::MenuCaptureStats {
        deferred_root: true,
        ..Default::default()
    }));
    let bridge = NativeMenuBridge::new(8101, settings, ctx, None);
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(
        bridge.initial_view().clone(),
        palette,
        Some((1280.0, 720.0)),
    );
    let initial = bridge.resolved_menu();
    assert_eq!(bridge.initial_view().deferred_submenus(), vec![0]);
    assert!(initial.entries.iter().all(|entry| match entry {
        ResolvedEntry::Action(action) => matches!(action.origin, ResolvedOrigin::Custom { .. }),
        ResolvedEntry::SubMenu(sub) =>
            sub.deferred_index.is_none()
                || (sub.id == "arem.system-menu" && sub.enabled && sub.children.is_empty()),
        ResolvedEntry::Separator => true,
    }));
    assert!(matches!(
        initial.entries.last(),
        Some(ResolvedEntry::SubMenu(sub)) if sub.id == "arem.system-menu"
    ));
    assert!(
        initial
            .quick_actions
            .iter()
            .all(|q| !q.enabled && q.origin.is_none())
    );
    let premature = MenuActionBinding {
        id: "native:5101".into(),
        title: "Open".into(),
        from_quick_bar: false,
        command: MenuCommandRef::Native {
            command_id: 5101,
            verb: None,
        },
    };
    assert!(matches!(
        resolve_binding_in_menu(&initial, &premature),
        MenuActivation::Dismissed
    ));

    let row = state
        .visible_items()
        .iter()
        .position(|item| matches!(item, MenuViewItem::SubMenu(s) if s.id == "arem.system-menu"))
        .expect("System menu row");
    assert_eq!(row + 1, state.visible_items().len());
    assert_eq!(state.on_key(MenuKey::End), StateOutcome::Changed);
    let StateOutcome::RequestExpand(request) = state.on_key(MenuKey::Right) else {
        panic!("expected RequestExpand");
    };
    let session = bridge.session();
    assert!(matches!(
        session.submit_request(&request),
        ExpandDispatch::Pending(_)
    ));
    let fetch = session.take_next_fetch().expect("queued fetch");
    let native = |command_id, title: &str| NativeMenuItem {
        command_id,
        title: title.into(),
        ..Default::default()
    };
    assert_eq!(
        session.deliver_reply(
            fetch.generation,
            fetch.deferred_index,
            vec![native(5101, "Open"), native(5102, "Share")]
        ),
        DeliverOutcome::Applied
    );
    let updates = session.take_ready_updates();
    assert_eq!(updates.len(), 1);
    assert!(state.apply_deferred_branch(
        updates[0].generation,
        updates[0].deferred_index,
        &updates[0].entries
    ));
    assert!(matches!(state.visible_items().first(),
        Some(MenuViewItem::Action(row)) if row.title == "Open (root rule)"));
    let binding = state
        .on_key(MenuKey::Enter)
        .into_binding()
        .expect("expanded binding");
    let result = bridge.finish_to_ipc(NativePopupOutcome::Activated(binding));
    assert_eq!(
        result.response,
        IpcResponse::InvokeNative {
            request_id: 8101,
            command_id: 5101
        }
    );
    assert!(result.custom_execution.is_none() && bridge.execution_count() == 1);
}

#[test]
fn shell_needs_clipboard_skips_native_rules_only_on_empty_deferred_root() {
    let mut settings = sample_settings();
    settings.core.native_rules[0].operation = NativeOperation::Rename {
        new_title: "Open @clipboard".into(),
        new_icon: None,
    };
    assert!(!settings_use_clipboard(&settings, false));
    assert!(settings_use_clipboard(&settings, true));

    let mut empty = MenuContext::sample_file_for(UiLocale::ZhCn);
    empty.native_items = vec![NativeMenuItem {
        deferred: true,
        enabled: true,
        command_id: 0,
        title: "System menu".into(),
        ..Default::default()
    }];
    empty.capture = Some(Box::new(arem_core::MenuCaptureStats {
        deferred_root: true,
        ..Default::default()
    }));
    assert!(!shell_needs_clipboard(
        &settings,
        &empty,
        ShellResolveMode::NativeMenu
    ));
    assert!(shell_needs_clipboard(
        &settings,
        &empty,
        ShellResolveMode::Full
    ));

    let mut expanded = empty.clone();
    expanded.native_items[0].children = vec![NativeMenuItem {
        command_id: 5101,
        ..Default::default()
    }];
    assert!(shell_needs_clipboard(
        &settings,
        &expanded,
        ShellResolveMode::NativeMenu
    ));

    let mut custom_title = settings.clone();
    custom_title.core.items[0].title = "Open @clipboard".into();
    assert!(shell_needs_clipboard(
        &custom_title,
        &empty,
        ShellResolveMode::NativeMenu
    ));
}

#[test]
fn warm_popup_wait_handles_completion_and_receiver_disconnect() {
    let (sender, receiver) = mpsc::channel();
    let mut wait = NativePopupWait::Warm {
        receiver,
        received: None,
    };
    assert!(!wait.is_finished());
    sender.send(Ok(NativePopupOutcome::Dismissed)).unwrap();
    assert!(wait.is_finished());
    assert_eq!(wait.join().unwrap(), NativePopupOutcome::Dismissed);

    let (sender, receiver) = mpsc::channel::<Result<NativePopupOutcome, WinError>>();
    let mut wait = NativePopupWait::Warm {
        receiver,
        received: None,
    };
    drop(sender);
    assert!(wait.is_finished());
    assert!(matches!(wait.join(), Err(WinError::Unavailable(_))));
}

#[test]
fn shown_warm_disconnect_is_terminal_dismissed_without_replay() {
    let settings = trial_settings();
    let context = local_txt_context();
    let bridge = NativeMenuBridge::new(9601, settings, context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9601, Duration::from_secs(30));
    let ticket = Arc::clone(&reply.ticket);
    assert!(ticket.acknowledge());
    assert!(ticket.shown_at().is_some());

    let run = finish_native_trial_popup(
        &bridge,
        &context,
        ticket,
        &AtomicBool::new(false),
        reply,
        receiver,
        Err(WinError::Unavailable("warm native popup host disconnected")),
    );
    match run {
        NativeTrialRun::Completed {
            outcome,
            shown_at,
            build,
        } => {
            assert_eq!(outcome, NativePopupOutcome::Dismissed);
            assert!(shown_at.is_some());
            assert!(build.is_some());
        }
        _ => panic!("a shown menu must never fall back or replay"),
    }
}

#[test]
fn pre_display_warm_disconnect_keeps_fallback_contract() {
    let settings = trial_settings();
    let context = local_txt_context();
    let bridge = NativeMenuBridge::new(9602, settings, context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9602, Duration::from_secs(30));
    let ticket = Arc::clone(&reply.ticket);

    let run = finish_native_trial_popup(
        &bridge,
        &context,
        ticket,
        &AtomicBool::new(false),
        reply,
        receiver,
        Err(WinError::Unavailable("warm native popup host disconnected")),
    );
    match run {
        NativeTrialRun::TryGpuiFallback {
            reason,
            context: returned_context,
            reply,
            receiver: _,
        } => {
            assert_eq!(reason, NativeTrialFallbackReason::WindowInitFailed);
            assert_eq!(returned_context.paths, context.paths);
            assert!(reply.ticket.pending());
        }
        _ => panic!("a disconnected pre-display popup must offer GPUI fallback"),
    }
}

#[test]
fn native_trial_timeout_cancels_and_joins_worker_before_fallback() {
    let settings = trial_settings();
    let context = local_txt_context();
    let mut bridge = NativeMenuBridge::new(9603, settings.clone(), context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9603, Duration::from_millis(40));
    let stopping = AtomicBool::new(false);
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let saw_cancel_worker = Arc::clone(&saw_cancel);
    let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
    let run = run_native_trial_popup(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        Box::new(move |_view, _theme, _cursor, options| {
            let cancel = options.cancel_handle.expect("cancel handle");
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            saw_cancel_worker.store(cancel.is_cancelled(), Ordering::Release);
            Ok(NativePopupOutcome::Dismissed)
        }),
    );
    assert!(
        saw_cancel.load(Ordering::Acquire),
        "timeout must cancel the popup handle"
    );
    match run {
        NativeTrialRun::FallbackInstant { reason } => {
            assert_eq!(reason, "Arem menu did not appear in time");
        }
        _ => panic!("a timed-out pre-display popup must not fall back to GPUI"),
    }
}

#[test]
fn native_trial_stop_cancels_and_joins_as_terminal_dismissal() {
    let settings = trial_settings();
    let context = local_txt_context();
    let mut bridge = NativeMenuBridge::new(9604, settings.clone(), context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9604, Duration::from_secs(30));
    let stopping = AtomicBool::new(true);
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let saw_cancel_worker = Arc::clone(&saw_cancel);
    let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
    let run = run_native_trial_popup(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        Box::new(move |_view, _theme, _cursor, options| {
            let cancel = options.cancel_handle.expect("cancel handle");
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            saw_cancel_worker.store(cancel.is_cancelled(), Ordering::Release);
            Ok(NativePopupOutcome::Dismissed)
        }),
    );
    assert!(
        saw_cancel.load(Ordering::Acquire),
        "stopping must cancel the popup handle"
    );
    match run {
        NativeTrialRun::Completed {
            outcome,
            shown_at,
            build,
        } => {
            assert_eq!(outcome, NativePopupOutcome::Dismissed);
            assert!(shown_at.is_none());
            assert!(build.is_none());
        }
        _ => panic!("a stopped pre-display popup must be terminal"),
    }
}

#[test]
fn native_trial_post_show_panic_is_terminal_without_replay() {
    let settings = trial_settings();
    let context = local_txt_context();
    let mut bridge = NativeMenuBridge::new(9605, settings.clone(), context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9605, Duration::from_secs(30));
    let stopping = AtomicBool::new(false);
    let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
    let run = run_native_trial_popup(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        Box::new(
            |_view, _theme, _cursor, mut options| -> Result<NativePopupOutcome, WinError> {
                assert!((options.can_show.take().expect("can_show"))());
                assert!((options.on_shown.take().expect("on_shown"))());
                panic!("injected post-show panic");
            },
        ),
    );
    match run {
        NativeTrialRun::Completed {
            outcome,
            shown_at,
            build,
        } => {
            assert_eq!(outcome, NativePopupOutcome::Dismissed);
            assert!(shown_at.is_some());
            assert!(build.is_some());
        }
        _ => panic!("a shown menu must never fall back or replay after panic"),
    }
}

#[test]
fn default_native_popup_launch_always_prefers_the_warm_host() {
    assert!(matches!(
        default_native_popup_launch(),
        TrialPopupLaunch::Warm { .. }
    ));
}

#[test]
fn warm_enqueue_failure_falls_back_to_the_executor_thread_without_replay() {
    let settings = trial_settings();
    let context = local_txt_context();
    let mut bridge = NativeMenuBridge::new(9701, settings.clone(), context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9701, Duration::from_secs(30));
    let stopping = AtomicBool::new(false);
    let mut load = |_index: usize| -> Vec<arem_core::NativeMenuItem> { Vec::new() };
    let executed = Arc::new(AtomicBool::new(false));
    let worker_executed = Arc::clone(&executed);
    let run = run_native_trial_popup_with(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        TrialPopupLaunch::Warm {
            enqueue: Box::new(|view, theme, _cursor, options| {
                assert!(!view.items.is_empty());
                Err(Box::new((view, theme, options)))
            }),
            fallback: Box::new(move |view, _theme, _cursor, mut options| {
                assert!(view.find_by_action_id("open-studio").is_some());
                assert!((options.can_show.take().expect("can_show"))());
                assert!((options.on_shown.take().expect("on_shown"))());
                worker_executed.store(true, Ordering::Release);
                Ok(NativePopupOutcome::Dismissed)
            }),
        },
    );
    assert!(executed.load(Ordering::Acquire));
    match run {
        NativeTrialRun::Completed {
            outcome,
            shown_at,
            build,
        } => {
            assert_eq!(outcome, NativePopupOutcome::Dismissed);
            assert!(shown_at.is_some());
            assert!(build.is_some());
        }
        _ => panic!("the fallback executor must complete the popup"),
    }
}

#[test]
fn warm_popup_path_keeps_the_lazy_submenu_pump() {
    let settings = sample_settings();
    let mut context = local_txt_context();
    context.native_items = vec![NativeMenuItem {
        deferred: true,
        title: "7-Zip".into(),
        raw_title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    }];
    let mut bridge = NativeMenuBridge::new(9702, settings.clone(), context.clone(), None);
    let session = bridge.session();
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(
        bridge.initial_view().clone(),
        palette,
        Some((1280.0, 720.0)),
    );
    let deferred_index = state
        .visible_items()
        .iter()
        .position(
            |item| matches!(item, MenuViewItem::SubMenu(sub) if sub.deferred_index == Some(0)),
        )
        .expect("deferred submenu row");
    state.set_selection(Some(ActiveSelection::Item(deferred_index)));
    let StateOutcome::RequestExpand(request) = state.on_key(MenuKey::Right) else {
        panic!("expected RequestExpand");
    };
    assert!(matches!(
        session.submit_request(&request),
        ExpandDispatch::Pending(_)
    ));

    let (reply, receiver) = PopupReply::with_timeout(9702, Duration::from_secs(30));
    let stopping = AtomicBool::new(false);
    let loaded = Arc::new(AtomicBool::new(false));
    let load_loaded = Arc::clone(&loaded);
    let worker_loaded = Arc::clone(&loaded);
    let mut load = |index: usize| -> Vec<NativeMenuItem> {
        assert_eq!(index, 0);
        load_loaded.store(true, Ordering::Release);
        vec![NativeMenuItem {
            command_id: 9123,
            title: "Lazy Child".into(),
            raw_title: "Lazy Child".into(),
            enabled: true,
            ..Default::default()
        }]
    };
    let run = run_native_trial_popup_with(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        TrialPopupLaunch::Warm {
            enqueue: Box::new(move |_view, _theme, _cursor, mut options| {
                assert!((options.can_show.take().expect("can_show"))());
                assert!((options.on_shown.take().expect("on_shown"))());
                let (sender, receiver) = mpsc::channel();
                thread::spawn(move || {
                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                    while !worker_loaded.load(Ordering::Acquire)
                        && std::time::Instant::now() < deadline
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let _ = sender.send(Ok(NativePopupOutcome::Dismissed));
                });
                Ok(receiver)
            }),
            fallback: Box::new(|_, _, _, _| {
                panic!("fallback must not run after warm enqueue succeeds")
            }),
        },
    );
    assert!(
        loaded.load(Ordering::Acquire),
        "the warm path must pump lazy branches through the loader"
    );
    assert!(matches!(
        run,
        NativeTrialRun::Completed {
            outcome: NativePopupOutcome::Dismissed,
            ..
        }
    ));
}

#[test]
fn warm_popup_path_cancels_on_timeout_without_gpui_fallback() {
    let settings = trial_settings();
    let context = local_txt_context();
    let mut bridge = NativeMenuBridge::new(9703, settings.clone(), context.clone(), None);
    let (reply, receiver) = PopupReply::with_timeout(9703, Duration::from_millis(40));
    let stopping = AtomicBool::new(false);
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let worker_saw_cancel = Arc::clone(&saw_cancel);
    let mut load = |_index: usize| -> Vec<NativeMenuItem> { Vec::new() };
    let run = run_native_trial_popup_with(
        &mut bridge,
        &context,
        &settings,
        reply,
        receiver,
        &stopping,
        &mut load,
        TrialPopupLaunch::Warm {
            enqueue: Box::new(move |_view, _theme, _cursor, options| {
                let cancel = options.cancel_handle.expect("cancel handle");
                let (sender, receiver) = mpsc::channel();
                thread::spawn(move || {
                    let deadline = std::time::Instant::now() + Duration::from_secs(1);
                    while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(5));
                    }
                    worker_saw_cancel.store(cancel.is_cancelled(), Ordering::Release);
                    let _ = sender.send(Ok(NativePopupOutcome::Dismissed));
                });
                Ok(receiver)
            }),
            fallback: Box::new(|_, _, _, _| {
                panic!("a timed-out warm popup must not fall back to GPUI")
            }),
        },
    );
    assert!(
        saw_cancel.load(Ordering::Acquire),
        "timeout must cancel the warm popup handle"
    );
    match run {
        NativeTrialRun::FallbackInstant { reason } => {
            assert_eq!(reason, "Arem menu did not appear in time");
        }
        _ => panic!("a timed-out pre-display popup must not fall back to GPUI"),
    }
}
