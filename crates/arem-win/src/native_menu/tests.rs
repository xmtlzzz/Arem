//! Unit and strictly offscreen verification tests for `arem_win::native_menu`.

use arem_core::{
    MenuActionBinding, MenuActionRow, MenuCommandRef, MenuContext, MenuEngine, MenuIconData,
    MenuIconRef, MenuQuickButton, MenuSubMenuRow, MenuView, MenuViewItem, NativeMenuItem,
    ResolvedAction, ResolvedEntry, ResolvedOrigin, ThemeConfig, ThemePreset, UiLocale,
    default_nilesoft_config_for,
};
use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};

use super::*;

fn sample_rich_view() -> MenuView {
    let config = default_nilesoft_config_for(UiLocale::ZhCn);
    let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
    // Attach a semi-transparent RGBA icon to a native item so alpha compositing is exercised.
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 2..14 {
        for x in 2..14 {
            let idx = (y * 16 + x) * 4;
            rgba[idx] = 0x30;
            rgba[idx + 1] = 0xB0;
            rgba[idx + 2] = 0xFF;
            rgba[idx + 3] = 0xA0;
        }
    }
    if let Some(first) = ctx.native_items.first_mut() {
        first.icon_rgba = MenuIconData::from_rgba(16, 16, &rgba);
    }
    ctx.native_items.push(NativeMenuItem {
        deferred: true,
        command_id: 0,
        title: "7-Zip".into(),
        raw_title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    });
    let resolved = MenuEngine::resolve(&config, &ctx, None);
    MenuView::from_resolved(&resolved)
}

fn synthetic_action(
    id: &str,
    title: &str,
    enabled: bool,
    checked: bool,
    icon: MenuIconRef,
    actions: &mut Vec<MenuActionBinding>,
) -> MenuViewItem {
    let command = MenuCommandRef::Custom {
        rule_id: id.to_owned(),
    };
    let binding_index = enabled.then(|| {
        let index = actions.len();
        actions.push(MenuActionBinding {
            id: id.to_owned(),
            title: title.to_owned(),
            command: command.clone(),
            from_quick_bar: false,
        });
        index
    });
    MenuViewItem::Action(MenuActionRow {
        id: id.to_owned(),
        title: title.to_owned(),
        icon,
        enabled,
        checked,
        command,
        binding_index,
    })
}

fn synthetic_rows_view(count: usize, separator_every: Option<usize>) -> MenuView {
    let mut actions = Vec::new();
    let mut items = Vec::new();
    for i in 0..count {
        if let Some(step) = separator_every
            && i > 0
            && i % step == 0
        {
            items.push(MenuViewItem::Separator);
        }
        items.push(synthetic_action(
            &format!("row-{i}"),
            &format!("Command Item {i}"),
            true,
            i == 1,
            MenuIconRef {
                key: Some("file".into()),
                ..Default::default()
            },
            &mut actions,
        ));
    }
    MenuView {
        quick_actions: Vec::new(),
        items,
        search_enabled: true,
        actions,
    }
}

#[test]
fn palettes_cover_all_presets_high_contrast_and_offscreen_pixels() {
    for preset in [
        ThemePreset::DarkFluent,
        ThemePreset::LightFluent,
        ThemePreset::NilesoftDark,
        ThemePreset::MidnightGlass,
        ThemePreset::Custom,
    ] {
        let theme = ThemeConfig::from_preset(preset);
        let palette = NativeMenuPalette::from_theme(&theme);
        assert_ne!(palette.background, palette.foreground);
        assert_ne!(palette.background, palette.hover);
        assert_ne!(palette.background, palette.disabled);
        assert_eq!(palette.is_dark, preset != ThemePreset::LightFluent);
    }

    // Invalid hex values fall back gracefully to the preset colors.
    let mut malformed = ThemeConfig::from_preset(ThemePreset::LightFluent);
    malformed.background = "invalid".into();
    malformed.font_size = f32::NAN;
    let parsed = NativeMenuPalette::from_theme(&malformed);
    assert_eq!(parsed.background, Color::rgb(0xFA, 0xFA, 0xFA));
    assert_eq!(parsed.font_size, 14.0);

    // System high-contrast constructor returns non-degenerate palette without panic.
    let sys_hc = NativeMenuPalette::from_system_high_contrast(&ThemeConfig::default());
    assert!(sys_hc.high_contrast);

    // Pre-display screen-reader fallback check.
    let default_theme = ThemeConfig::default();
    assert_eq!(
        native_renderer_support_with(&default_theme, true, false),
        NativeRendererSupport::FallbackToGpui(NativeRendererFallbackReason::ScreenReaderActive)
    );
    assert_eq!(
        native_renderer_support_with(&default_theme, false, true),
        NativeRendererSupport::Supported {
            high_contrast: true
        }
    );

    // Build a deterministic menu covering quick-bar, normal, hovered, disabled, checked, and search.
    let mut actions = Vec::new();
    let quick_cmd = MenuCommandRef::Native {
        command_id: 101,
        verb: Some("copy".into()),
    };
    actions.push(MenuActionBinding {
        id: "quick-copy".into(),
        title: "复制".into(),
        command: quick_cmd.clone(),
        from_quick_bar: true,
    });
    let quick_actions = vec![
        MenuQuickButton {
            id: "quick-copy".into(),
            title: "复制".into(),
            icon: MenuIconRef {
                key: Some("copy".into()),
                ..Default::default()
            },
            enabled: true,
            command: Some(quick_cmd),
            binding_index: Some(0),
        },
        MenuQuickButton {
            id: "quick-paste".into(),
            title: "粘贴".into(),
            icon: MenuIconRef {
                key: Some("paste".into()),
                ..Default::default()
            },
            enabled: false,
            command: None,
            binding_index: None,
        },
    ];
    let items = vec![
        synthetic_action(
            "normal",
            "普通项",
            true,
            false,
            MenuIconRef {
                key: Some("terminal".into()),
                ..Default::default()
            },
            &mut actions,
        ),
        synthetic_action(
            "checked",
            "已勾选",
            true,
            true,
            MenuIconRef::default(),
            &mut actions,
        ),
        synthetic_action(
            "disabled",
            "禁用项",
            false,
            false,
            MenuIconRef {
                key: Some("delete".into()),
                ..Default::default()
            },
            &mut actions,
        ),
    ];
    let view = MenuView {
        quick_actions,
        items,
        search_enabled: true,
        actions,
    };

    let palettes = [
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent)),
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::LightFluent)),
        NativeMenuPalette::high_contrast(),
    ];
    let mut renderer = NativeMenuRenderer::new();

    for palette in palettes {
        let mut state = NativeMenuState::new(view.clone(), palette, Some((1280.0, 720.0)));
        // Hover row 0 (normal item) and enable search box.
        state.start_search();
        state.set_selection(Some(ActiveSelection::Item(0)));
        let surface = renderer.render(&state, 96).expect("render theme frame");

        // Border pixel at (0, 0) matches palette.border.
        assert_eq!(surface.pixel_rgb(0, 0), Some(palette.border));

        // Selected row 0 background interior (right side free of text) matches palette.selection.
        let content_y = state.layout().content_rect.y;
        let row0_y = (content_y + state.layout().row * 0.5).round() as i32;
        let sample_x = surface.width() - 14;
        assert_eq!(
            surface.pixel_rgb(sample_x, row0_y),
            Some(palette.selection),
            "selected row fill mismatch (high_contrast={})",
            palette.high_contrast
        );

        // Unselected row 2 (disabled) background interior matches palette.background.
        let row2_y = (content_y + state.layout().row * 2.5).round() as i32;
        assert_eq!(
            surface.pixel_rgb(sample_x, row2_y),
            Some(palette.background),
            "disabled row background mismatch"
        );

        // Search box interior (right side free of text) matches palette.surface_elevated.
        let srect = state.layout().search_bar_rect;
        let sx = (srect.right() - 8.0).round() as i32;
        let sy = (srect.y + srect.height * 0.5).round() as i32;
        assert_eq!(
            surface.pixel_rgb(sx, sy),
            Some(palette.surface_elevated),
            "search box fill mismatch"
        );

        // Quick-action button hover fill verification.
        state.clear_query();
        state.set_selection(Some(ActiveSelection::QuickBar(0)));
        let surface = renderer.render(&state, 96).expect("render quick bar hover");
        let qrect = state
            .layout()
            .quick_button_rect(0, 2)
            .expect("quick button 0 rect");
        let qx = (qrect.x + 3.0).round() as i32;
        let qy = (qrect.y + 3.0).round() as i32;
        assert_eq!(
            surface.pixel_rgb(qx, qy),
            Some(palette.quick_hover),
            "quick button hover fill mismatch"
        );
    }
}

#[test]
fn rgba_alpha_compositing_blends_cleanly_over_dark_and_light_without_black_halo() {
    // 4x4 straight RGBA icon: outer border transparent (0,0,0,0), center 2x2 semi-transparent red (255,0,0,128).
    let mut src = vec![0u8; 4 * 4 * 4];
    for y in 1..3 {
        for x in 1..3 {
            let idx = (y * 4 + x) * 4;
            src[idx] = 255;
            src[idx + 1] = 0;
            src[idx + 2] = 0;
            src[idx + 3] = 128;
        }
    }

    // 1:1 exact premultiplied source-over verification on both light (#FFFFFF) and dark (#202020) surfaces.
    for bg in [Color::rgb(255, 255, 255), Color::rgb(32, 32, 32)] {
        let mut dst = vec![0u8; 8 * 8 * 4];
        for px in dst.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&bg.to_bgra());
        }
        composite_rgba_icon(&mut dst, 8, 8, 2, 2, 4, &src, 4, 4, 1.0);

        // Transparent border pixel (2, 2) MUST remain exact background color.
        let border_idx = (2 * 8 + 2) * 4;
        assert_eq!(&dst[border_idx..border_idx + 3], &[bg.b, bg.g, bg.r]);

        // Semi-transparent center pixel (3, 3): premultiplied red (128, 0, 0, 128) over bg.
        let center_idx = (3 * 8 + 3) * 4;
        let inv = 255u16 - 128;
        let expected_r = (128 + (u16::from(bg.r) * inv + 127) / 255) as u8;
        let expected_g = ((u16::from(bg.g) * inv + 127) / 255) as u8;
        let expected_b = ((u16::from(bg.b) * inv + 127) / 255) as u8;
        assert_eq!(dst[center_idx + 2], expected_r);
        assert_eq!(dst[center_idx + 1], expected_g);
        assert_eq!(dst[center_idx], expected_b);
    }

    // Scaled (4x4 -> 16x16) semi-transparent white over white surface must NEVER dip below 255 (zero black halo!).
    let mut white_src = vec![0u8; 4 * 4 * 4];
    for y in 1..3 {
        for x in 1..3 {
            let idx = (y * 4 + x) * 4;
            white_src[idx] = 255;
            white_src[idx + 1] = 255;
            white_src[idx + 2] = 255;
            white_src[idx + 3] = 160;
        }
    }
    let mut light_dst = vec![255u8; 20 * 20 * 4];
    composite_rgba_icon(&mut light_dst, 20, 20, 2, 2, 16, &white_src, 4, 4, 1.0);
    for px in light_dst.as_chunks::<4>().0 {
        assert_eq!(
            &px[..3],
            &[255, 255, 255],
            "premultiplied bilinear scaling must never introduce a dark halo"
        );
    }

    // End-to-end renderer test with a real MenuIconData attached to a MenuViewItem.
    let mut icon_rgba = vec![0u8; 16 * 16 * 4];
    for px in icon_rgba.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[255, 255, 255, 128]);
    }
    let icon_data = MenuIconData::from_rgba(16, 16, &icon_rgba).unwrap();
    let mut actions = Vec::new();
    let view = MenuView {
        quick_actions: Vec::new(),
        items: vec![synthetic_action(
            "alpha",
            "Alpha Icon",
            true,
            false,
            MenuIconRef {
                key: None,
                native: Some(icon_data),
                launch_program: None,
            },
            &mut actions,
        )],
        search_enabled: false,
        actions,
    };
    let light_palette =
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::LightFluent));
    let state = NativeMenuState::new(view, light_palette, Some((1000.0, 600.0)));
    let mut renderer = NativeMenuRenderer::new();
    let surface = renderer.render(&state, 96).unwrap();
    // Icon center is at x = PANEL_PADDING + 8 + 8 = 21, y = PANEL_PADDING + 16 = 21.
    let blended = surface.pixel_rgb(21, 21).unwrap();
    assert!(
        blended.r >= light_palette.background.r
            && blended.g >= light_palette.background.g
            && blended.b >= light_palette.background.b,
        "white semi-transparent icon on light surface must stay bright, got {blended:?}"
    );

    // Every catalog native verb resolves to a semantic glyph, and launch_program extraction caches cleanly.
    for cmd in arem_core::context::NATIVE_COMMANDS {
        assert!(
            SemanticGlyph::from_key(Some(cmd.verb)).is_some(),
            "missing glyph for verb {}",
            cmd.verb
        );
    }
    let mut cache = NativeIconCache::new();
    let notepad = cache.resolve(
        &MenuIconRef {
            key: None,
            native: None,
            launch_program: Some("notepad.exe".into()),
        },
        None,
        16,
        Color::rgb(255, 255, 255),
    );
    assert!(notepad.is_some());
}

#[test]
fn dpi_scales_96_120_144_192_have_monotonic_bounds_zero_drift_and_fit_work_area() {
    let view = synthetic_rows_view(47, Some(4));
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    let mut renderer = NativeMenuRenderer::new();
    let mut prev_single_row_h = 0;

    for dpi in [96u32, 120, 144, 192] {
        let scale = dpi_scale(dpi);
        let work_px = (1920i32, 1080i32);
        let work_logical = (work_px.0 as f32 / scale, work_px.1 as f32 / scale);
        let state = NativeMenuState::new(view.clone(), palette, Some(work_logical));
        let layout = state.layout();

        assert!(
            layout.size.0 <= work_logical.0 + 0.5 && layout.size.1 <= work_logical.1 + 0.5,
            "dpi={dpi}: layout {:?} exceeds work {:?}",
            layout.size,
            work_logical
        );

        let surface = renderer.render(&state, dpi).expect("render at dpi");
        assert!(surface.width() <= work_px.0 + 1);
        assert!(surface.height() <= work_px.1 + 1);

        let single = 0..view.items.len();
        let ranges = if layout.columns.is_empty() {
            std::slice::from_ref(&single)
        } else {
            layout.columns.as_slice()
        };
        for range in ranges {
            let bounds = layout.row_device_bounds(
                &view.items,
                range.clone(),
                layout.content_rect.y,
                0.0,
                dpi,
            );
            assert_eq!(bounds.len(), range.len());
            for pair in bounds.windows(2) {
                assert_eq!(
                    pair[0].2, pair[1].1,
                    "dpi={dpi}: adjacent rows must touch with zero gap or overlap"
                );
            }
            for &(idx, top, bottom) in &bounds {
                assert!(bottom > top, "dpi={dpi}: row {idx} collapsed");
                let expected_top = ((layout.content_rect.y + layout.item_y(&view.items, idx))
                    * scale)
                    .round() as i32;
                assert_eq!(top, expected_top, "dpi={dpi}: rounding drift on row {idx}");
            }
            if !layout.columns.is_empty() {
                let last_bottom = bounds.last().unwrap().2;
                let content_bottom = (layout.content_rect.bottom() * scale).round() as i32;
                assert!(
                    last_bottom <= content_bottom + 1,
                    "dpi={dpi}: column clipped ({last_bottom} > {content_bottom})"
                );
            }
        }

        // Verify a small fixed-item menu grows strictly monotonically across 96 -> 120 -> 144 -> 192.
        let small_view = synthetic_rows_view(5, None);
        let small_state = NativeMenuState::new(small_view, palette, Some(work_logical));
        let small_surface = renderer.render(&small_state, dpi).unwrap();
        assert!(
            small_surface.height() > prev_single_row_h,
            "dpi={dpi}: expected monotonic growth {} > {}",
            small_surface.height(),
            prev_single_row_h
        );
        prev_single_row_h = small_surface.height();
    }
}

#[test]
fn multi_column_balancing_and_extreme_hidden_scrollbar_wheel_and_edge_scroll() {
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));

    // Long menu packs cleanly into 2+ balanced columns without separators on column edges.
    let mut long_view = synthetic_rows_view(72, Some(8));
    let state = NativeMenuState::new(long_view.clone(), palette, Some((1440.0, 655.0)));
    assert!(
        state.layout().columns.len() >= 3,
        "expected >=3 columns, got {:?}",
        state.layout().columns
    );
    assert!(!state.layout().is_scrollable());
    for range in &state.layout().columns {
        assert!(!matches!(
            long_view.items[range.start],
            MenuViewItem::Separator
        ));
        assert!(!matches!(
            long_view.items[range.end - 1],
            MenuViewItem::Separator
        ));
    }

    // Horizontal navigation skips an entirely disabled middle column.
    let mid_range = state.layout().columns[1].clone();
    for idx in mid_range {
        if let MenuViewItem::Action(row) = &mut long_view.items[idx] {
            row.enabled = false;
            row.binding_index = None;
        }
    }
    let mut nav_state = NativeMenuState::new(long_view, palette, Some((1440.0, 655.0)));
    let col0_item = nav_state.layout().columns[0].start + 1;
    let col2_range = nav_state.layout().columns[2].clone();
    nav_state.set_selection(Some(ActiveSelection::Item(col0_item)));
    assert_eq!(nav_state.on_key(MenuKey::Right), StateOutcome::Changed);
    let Some(ActiveSelection::Item(jumped)) = nav_state.selection() else {
        panic!("expected selection in third column");
    };
    assert!(
        col2_range.contains(&jumped),
        "expected Right to jump over disabled middle column into {col2_range:?}, got {jumped}"
    );
    assert_eq!(nav_state.on_key(MenuKey::Left), StateOutcome::Changed);
    assert_eq!(
        nav_state.selection(),
        Some(ActiveSelection::Item(col0_item))
    );

    // Extreme list falls back to single-column scrollable list with hidden scrollbar across all DPIs.
    let extreme_view = synthetic_rows_view(360, None);
    for dpi in [96u32, 120, 144, 192] {
        let scale = dpi_scale(dpi);
        let work = (1920.0 / scale, 1040.0 / scale);
        let mut scroll_state = NativeMenuState::new(extreme_view.clone(), palette, Some(work));
        assert!(scroll_state.layout().columns.is_empty());
        assert!(scroll_state.layout().is_scrollable());
        let limit = scroll_state.layout().scroll_limit;
        assert!(limit > 100.0);

        // Wheel scroll down then up.
        assert!(scroll_state.on_wheel(-2.0));
        let after_down = scroll_state.scroll_offset();
        assert!(after_down > 0.0);
        assert!(scroll_state.on_wheel(2.0));
        assert_eq!(scroll_state.scroll_offset(), 0.0);
        assert!(!scroll_state.on_wheel(1.0));

        // Hover edge-scrolling reaches bottom cleanly and stops outside/at ends.
        let content = scroll_state.layout().content_rect;
        let mid_y = content.y + content.height * 0.5;
        assert_eq!(scroll_state.edge_scroll_target(mid_y), None);
        assert_eq!(scroll_state.edge_scroll_target(content.y - 2.0), None);
        assert_eq!(
            scroll_state.edge_scroll_target(content.bottom() + 2.0),
            None
        );

        let bottom_zone_y = content.bottom() - 4.0;
        let max_ticks = (limit / EDGE_SCROLL_STEP).ceil() as usize + 2;
        for _ in 0..max_ticks {
            if !scroll_state.step_edge_scroll(bottom_zone_y) {
                break;
            }
        }
        assert!((scroll_state.scroll_offset() - limit).abs() < 0.01);
        assert!(!scroll_state.step_edge_scroll(bottom_zone_y));

        let top_zone_y = content.y + 4.0;
        for _ in 0..max_ticks {
            if !scroll_state.step_edge_scroll(top_zone_y) {
                break;
            }
        }
        assert_eq!(scroll_state.scroll_offset(), 0.0);
        assert!(!scroll_state.step_edge_scroll(top_zone_y));
    }
}

#[test]
fn cn_en_search_ime_composition_and_esc_restores_prior_branch_and_focus() {
    let view = sample_rich_view();
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));

    // Descend into a submenu first so we can verify Esc from search restores both branch & selection.
    let submenu_idx = state
        .visible_items()
        .iter()
        .position(
            |item| matches!(item, MenuViewItem::SubMenu(s) if !s.children.is_empty() && s.enabled),
        )
        .expect("populated submenu");
    state.set_selection(Some(ActiveSelection::Item(submenu_idx)));
    assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);
    assert_eq!(state.submenu_stack().len(), 1);
    let saved_child_sel = state.selection();
    assert!(saved_child_sel.is_some());

    // Start IME composition preview -> search bar appears without losing saved branch.
    assert!(state.set_ime_composition("fuzhi"));
    assert!(state.search_box_visible());
    assert_eq!(state.ime_composition(), "fuzhi");

    // Render with active IME composition to verify offscreen rendering handles underline cleanly.
    let mut renderer = NativeMenuRenderer::new();
    let _surface = renderer
        .render(&state, 144)
        .expect("render with IME composition");

    // Commit Chinese search query matching nested items (preserving breadcrumb).
    assert!(state.push_str("复制"));
    assert!(state.filtering());
    assert!(state.ime_composition().is_empty());
    assert!(
        state.layout().columns.is_empty(),
        "filtered search must be single-column"
    );
    assert!(!state.visible_items().is_empty());

    // Find a nested result and verify parent breadcrumb is preserved.
    let has_breadcrumb = (0..state.visible_items().len())
        .any(|i| state.filtered_breadcrumb(i).is_some_and(|b| !b.is_empty()));
    assert!(
        has_breadcrumb,
        "expected nested Chinese search match to preserve breadcrumb"
    );

    // Case-insensitive English query also works cleanly.
    assert!(state.clear_query());
    assert_eq!(state.submenu_stack().len(), 1);
    assert_eq!(state.selection(), saved_child_sel);

    assert!(state.push_str("ZIP"));
    assert!(state.filtering());
    // Type an active IME string while searching, then press Esc once -> clears IME only.
    assert!(state.set_ime_composition("ceshi"));
    assert_eq!(state.on_key(MenuKey::Escape), StateOutcome::Changed);
    assert!(state.ime_composition().is_empty());
    assert!(state.search_box_visible());

    // Press Esc again -> clears search & restores exact prior submenu branch and focus WITHOUT dismissing!
    assert_eq!(state.on_key(MenuKey::Escape), StateOutcome::Changed);
    assert!(!state.search_box_visible());
    assert!(!state.filtering());
    assert_eq!(state.submenu_stack().len(), 1);
    assert_eq!(state.selection(), saved_child_sel);
}

#[test]
fn submenu_stack_deferred_generation_and_disabled_cancel_safety() {
    let mut actions = Vec::new();
    let leaf_cmd = MenuCommandRef::Custom {
        rule_id: "deep-leaf".into(),
    };
    actions.push(MenuActionBinding {
        id: "deep-leaf".into(),
        title: "Deep Leaf".into(),
        command: leaf_cmd.clone(),
        from_quick_bar: false,
    });
    let quick_disabled = MenuQuickButton {
        id: "q-disabled".into(),
        title: "Disabled Quick".into(),
        icon: MenuIconRef {
            key: Some("cut".into()),
            ..Default::default()
        },
        enabled: false,
        command: None,
        binding_index: None,
    };
    let view = MenuView {
        quick_actions: vec![quick_disabled],
        items: vec![
            MenuViewItem::Action(MenuActionRow {
                id: "disabled-item".into(),
                title: "Disabled".into(),
                icon: MenuIconRef::default(),
                enabled: false,
                checked: false,
                command: MenuCommandRef::Custom {
                    rule_id: "disabled-item".into(),
                },
                binding_index: None,
            }),
            MenuViewItem::Separator,
            MenuViewItem::SubMenu(MenuSubMenuRow {
                id: "level1".into(),
                title: "Level 1".into(),
                icon: MenuIconRef {
                    key: Some("folder".into()),
                    ..Default::default()
                },
                enabled: true,
                deferred_index: None,
                children: vec![MenuViewItem::SubMenu(MenuSubMenuRow {
                    id: "level2".into(),
                    title: "Level 2".into(),
                    icon: MenuIconRef {
                        key: Some("folder".into()),
                        ..Default::default()
                    },
                    enabled: true,
                    deferred_index: None,
                    children: vec![MenuViewItem::Action(MenuActionRow {
                        id: "deep-leaf".into(),
                        title: "Deep Leaf".into(),
                        icon: MenuIconRef::default(),
                        enabled: true,
                        checked: false,
                        command: leaf_cmd,
                        binding_index: Some(0),
                    })],
                })],
            }),
            MenuViewItem::SubMenu(MenuSubMenuRow {
                id: "lazy-7zip".into(),
                title: "7-Zip".into(),
                icon: MenuIconRef {
                    key: Some("archive".into()),
                    ..Default::default()
                },
                enabled: true,
                deferred_index: Some(7),
                children: Vec::new(),
            }),
        ],
        search_enabled: true,
        actions,
    };

    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));

    // Disabled quick action and disabled row cannot be selected or invoked.
    let q0 = state.layout().quick_button_rect(0, 1).unwrap();
    assert_eq!(state.on_click(q0.x + 4.0, q0.y + 4.0), StateOutcome::None);
    let disabled_y = state.layout().content_rect.y + 8.0;
    assert_eq!(state.on_click(40.0, disabled_y), StateOutcome::None);
    let sep_y = state.layout().content_rect.y + state.layout().row + 4.0;
    assert_eq!(state.on_click(40.0, sep_y), StateOutcome::None);

    // Down skips disabled item (0) and separator (1), landing directly on Level 1 (2).
    assert_eq!(state.on_key(MenuKey::Down), StateOutcome::Changed);
    assert_eq!(state.selection(), Some(ActiveSelection::Item(2)));

    // Descend Level 1 -> Level 2 -> activate Deep Leaf, then test Left/Esc ascent restoring exact parent index.
    assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);
    assert_eq!(state.submenu_stack().len(), 1);
    assert_eq!(state.selection(), Some(ActiveSelection::Item(0)));

    assert_eq!(state.on_key(MenuKey::Enter), StateOutcome::Changed);
    assert_eq!(state.submenu_stack().len(), 2);
    assert_eq!(state.selection(), Some(ActiveSelection::Item(0)));

    // Ascend with Left -> restores Level 2 index (0) inside Level 1.
    assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
    assert_eq!(state.submenu_stack().len(), 1);
    assert_eq!(state.selection(), Some(ActiveSelection::Item(0)));

    // Ascend with Esc -> restores Level 1 index (2) at root.
    assert_eq!(state.on_key(MenuKey::Escape), StateOutcome::Changed);
    assert!(state.submenu_stack().is_empty());
    assert_eq!(state.selection(), Some(ActiveSelection::Item(2)));

    // Re-enter Level 1 -> Level 2 -> Enter activates Deep Leaf binding.
    assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);
    assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);
    let activated = state.on_key(MenuKey::Enter).into_binding();
    assert_eq!(activated.as_ref().map(|b| b.id.as_str()), Some("deep-leaf"));

    // Return to root and test deferred submenu (index 3) request generation + stale cancellation + projection.
    assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
    assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
    assert_eq!(state.on_key(MenuKey::Down), StateOutcome::Changed);
    assert_eq!(state.selection(), Some(ActiveSelection::Item(3)));

    let StateOutcome::RequestExpand(req1) = state.on_key(MenuKey::Right) else {
        panic!("expected RequestExpand for unloaded deferred submenu");
    };
    assert_eq!(req1.deferred_index, 7);
    assert_eq!(req1.submenu_path, vec![3]);

    // Ascend cancels req1's generation; a late response with req1.generation is ignored!
    assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
    let lazy_entries = vec![ResolvedEntry::Action(ResolvedAction {
        id: "native:5001".into(),
        title: "Extract Here".into(),
        icon: None,
        native_icon: None,
        enabled: true,
        checked: false,
        origin: ResolvedOrigin::Native {
            command_id: 5001,
            verb: None,
        },
        breadcrumb: Vec::new(),
    })];
    assert!(
        !state.apply_deferred_branch(req1.generation, 7, &lazy_entries),
        "stale deferred response must be discarded"
    );

    // Re-enter deferred submenu -> fresh generation succeeds and projects the action binding.
    let StateOutcome::RequestExpand(req2) = state.on_key(MenuKey::Right) else {
        panic!("expected fresh RequestExpand");
    };
    assert!(req2.generation > req1.generation);
    assert!(state.apply_deferred_branch(req2.generation, 7, &lazy_entries));
    assert_eq!(state.selection(), Some(ActiveSelection::Item(0)));
    let binding = state
        .on_key(MenuKey::Enter)
        .into_binding()
        .expect("projected binding");
    assert_eq!(
        binding.command,
        MenuCommandRef::Native {
            command_id: 5001,
            verb: None
        }
    );

    // Cancel via Esc at root always produces None.
    assert_eq!(state.on_key(MenuKey::Escape), StateOutcome::Changed);
    let dismissed = state.on_key(MenuKey::Escape);
    assert_eq!(dismissed, StateOutcome::Dismissed);
    assert_eq!(dismissed.into_binding(), None);
}

#[test]
fn offscreen_rendering_leaks_zero_gdi_objects_across_200_cycles() {
    let view = sample_rich_view();
    let themes = [
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent)),
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::LightFluent)),
        NativeMenuPalette::high_contrast(),
    ];
    let dpis = [96u32, 120, 144, 192];

    // Warm up GDI & font subsystem caches once so one-time OS initialization is excluded.
    {
        let mut warm = NativeMenuRenderer::new();
        for &dpi in &dpis {
            let state = NativeMenuState::new(view.clone(), themes[0], Some((1280.0, 720.0)));
            let _ = warm.render(&state, dpi).unwrap();
        }
    }

    let process = unsafe { GetCurrentProcess() };
    let before = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };

    for i in 0..200usize {
        let palette = themes[i % themes.len()];
        let dpi = dpis[i % dpis.len()];
        let scale = dpi_scale(dpi);
        let mut state = NativeMenuState::new(
            view.clone(),
            palette,
            Some((1920.0 / scale, 1040.0 / scale)),
        );
        if i % 3 == 0 {
            let _ = state.on_key(MenuKey::Down);
        } else if i % 3 == 1 {
            let _ = state.push_str("复制");
            let _ = state.set_ime_composition("fuzhi");
        }
        let mut renderer = NativeMenuRenderer::new();
        let surface = renderer
            .render(&state, dpi)
            .expect("offscreen render cycle");
        assert!(surface.width() > 0 && surface.height() > 0);
        drop(renderer);
    }

    let after = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };
    assert!(
        after <= before,
        "GDI handle leak detected across 200 cycles: before={before}, after={after}"
    );
}
