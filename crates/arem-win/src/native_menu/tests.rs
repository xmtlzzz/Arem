//! Unit and strictly offscreen verification tests for `arem_win::native_menu`.

use arem_core::{
    BackdropStyle, IconSourceKind, MenuActionBinding, MenuActionRow, MenuCommandRef, MenuContext,
    MenuEngine, MenuIconData, MenuIconRef, MenuQuickButton, MenuSubMenuRow, MenuView, MenuViewItem,
    NativeMenuItem, ResolvedAction, ResolvedEntry, ResolvedOrigin, ThemeConfig, ThemePreset,
    UiLocale, default_nilesoft_config_for,
};
use std::sync::Arc;
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources, GetProcessHandleCount,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use super::window::{WarmOpenRequest, WarmPopupHost};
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

fn expected_fill_rgb(palette: &NativeMenuPalette) -> Color {
    let [b, g, r, _] = palette.fill_color().to_premultiplied_bgra();
    Color::rgb(r, g, b)
}

fn assert_valid_premultiplied_bgra(pixels: &[u8], context: &str) {
    for (index, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        assert!(
            b <= a && g <= a && r <= a,
            "{context}: pixel {index} is not premultiplied BGRA: {px:?}"
        );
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
    // Every opaque preset remains supported; high contrast bypasses transparency checks.
    for preset in [
        ThemePreset::DarkFluent,
        ThemePreset::LightFluent,
        ThemePreset::NilesoftDark,
        ThemePreset::MidnightGlass,
        ThemePreset::Custom,
    ] {
        let preset_theme = ThemeConfig::from_preset(preset);
        assert_eq!(
            native_renderer_support_with(&preset_theme, false, false),
            NativeRendererSupport::Supported {
                high_contrast: false
            }
        );
    }
    let mut transparent_backdrop = default_theme.clone();
    transparent_backdrop.backdrop = BackdropStyle::Transparent;
    assert_eq!(
        native_renderer_support_with(&transparent_backdrop, false, false),
        NativeRendererSupport::Supported {
            high_contrast: false
        }
    );
    assert_eq!(
        native_renderer_support_with(&transparent_backdrop, false, true),
        NativeRendererSupport::Supported {
            high_contrast: true
        }
    );
    assert_eq!(
        native_renderer_support_with(&transparent_backdrop, true, false),
        NativeRendererSupport::FallbackToGpui(NativeRendererFallbackReason::ScreenReaderActive)
    );
    let mut alpha_background = default_theme.clone();
    alpha_background.background = "#20202080".into();
    assert_eq!(
        native_renderer_support_with(&alpha_background, false, false),
        NativeRendererSupport::Supported {
            high_contrast: false
        }
    );

    // Cancellation before a window exists just flips the shared flag safely.
    let cancel = NativePopupCancelHandle::new();
    assert!(!cancel.is_cancelled());
    cancel.cancel();
    assert!(cancel.is_cancelled());
    cancel.cancel();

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
        let expected_background = expected_fill_rgb(&palette);
        assert_eq!(
            surface.pixel_rgb(sample_x, row2_y),
            Some(expected_background),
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
fn follow_system_font_size_resolves_native_metric_and_clamps_custom_sizes() {
    let system = system_menu_font_info();
    assert!(
        (9.0..=24.0).contains(&system.logical_size_px),
        "system menu font metric must be clamped, got {}",
        system.logical_size_px
    );

    let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    theme.font_size = 19.0;
    theme.follow_system_font_size = true;
    let followed = NativeMenuPalette::from_theme(&theme);
    assert_eq!(followed.font_size, system.logical_size_px.clamp(9.0, 24.0));
    assert_eq!(
        NativeMenuPalette::high_contrast_with_metrics(&theme).font_size,
        followed.font_size
    );
    assert_eq!(
        NativeMenuPalette::from_system_high_contrast(&theme).font_size,
        followed.font_size
    );

    theme.follow_system_font_size = false;
    for (raw, expected) in [
        (4.0, 9.0),
        (9.0, 9.0),
        (14.0, 14.0),
        (24.0, 24.0),
        (40.0, 24.0),
    ] {
        theme.font_size = raw;
        assert_eq!(
            NativeMenuPalette::from_theme(&theme).font_size,
            expected,
            "custom font size {raw} should clamp to {expected}"
        );
        assert_eq!(
            NativeMenuPalette::high_contrast_with_metrics(&theme).font_size,
            expected
        );
    }
}

#[test]
fn font_size_enforces_readable_row_height_floor() {
    let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    theme.font_size = 22.0;
    let mut palette = NativeMenuPalette::from_theme(&theme);
    assert_eq!(palette.font_size, 22.0);
    assert!(
        palette.item_height >= 32.0,
        "22px text needs at least 32px rows, got {}",
        palette.item_height
    );
    NativePaletteOverrides {
        item_height: Some(24.0),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut palette);
    assert!(
        palette.item_height >= 32.0,
        "overrides must not crush rows below the font floor, got {}",
        palette.item_height
    );

    theme.font_size = 24.0;
    assert_eq!(NativeMenuPalette::from_theme(&theme).item_height, 34.0);

    let default_theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let mut default_palette = NativeMenuPalette::from_theme(&default_theme);
    assert_eq!(default_palette.item_height, 32.0);
    NativePaletteOverrides {
        item_height: Some(28.0),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut default_palette);
    assert_eq!(
        default_palette.item_height, 28.0,
        "default 14px text must preserve compact 28px rows"
    );
}

#[test]
fn search_and_breadcrumb_heights_scale_with_font_size() {
    let view = synthetic_rows_view(4, None);
    let spec = LayoutSpec {
        quick_count: 0,
        show_search_bar: true,
        show_breadcrumb: true,
        search_enabled: true,
        allow_multi_column: false,
        work_logical: Some((1280.0, 720.0)),
    };
    let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);

    let default_palette = NativeMenuPalette::from_theme(&theme);
    let default_layout = NativeMenuLayout::compute(&view.items, &default_palette, spec);
    assert_eq!(default_layout.search_bar_rect.height, SEARCH_BAR_HEIGHT);
    assert_eq!(default_layout.search_bar_rect.height, 28.0);
    assert_eq!(default_layout.breadcrumb_rect.height, BREADCRUMB_HEIGHT);
    assert_eq!(default_layout.breadcrumb_rect.height, 22.0);

    theme.font_size = 20.0;
    let large_palette = NativeMenuPalette::from_theme(&theme);
    let large_layout = NativeMenuLayout::compute(&view.items, &large_palette, spec);
    assert_eq!(large_layout.search_bar_rect.height, 34.0);
    assert_eq!(large_layout.breadcrumb_rect.height, 28.0);
    assert_eq!(large_layout.search_bar_rect.height, search_bar_height(20.0));
    assert_eq!(large_layout.breadcrumb_rect.height, breadcrumb_height(20.0));
    assert_eq!(search_bar_total_height_for_font(true, 20.0), 34.0 + 4.0);
    assert_eq!(
        breadcrumb_total_height_for_font(true, 20.0),
        28.0 + 3.0 + 1.0
    );
    assert!(
        large_layout.breadcrumb_rect.bottom() < large_layout.content_rect.y,
        "large breadcrumb must not overlap menu content"
    );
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
    let [bg_b, bg_g, bg_r, _] = light_palette.fill_color().to_premultiplied_bgra();
    assert!(
        blended.r >= bg_r && blended.g >= bg_g && blended.b >= bg_b,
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
    if !enter_isolated_handle_test("offscreen_rendering_leaks_zero_gdi_objects_across_200_cycles") {
        return;
    }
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

    let _handle_guard = HANDLE_STRESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

static HANDLE_STRESS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const ISOLATED_HANDLE_TEST_CHILD: &str = "AREM_TEST_ISOLATED_HANDLE_CHILD";

/// Runs one handle-counting test in a fresh single-test process because
/// `GetGuiResources` and `GetProcessHandleCount` report process-wide state.
/// Returns `true` in the child so the test body runs, and `false` in the parent
/// after verifying that the child executed exactly this test and passed.
fn enter_isolated_handle_test(test_name: &str) -> bool {
    let path = module_path!();
    let (_, module_path) = path
        .split_once("::")
        .expect("test module path includes crate name");
    let full_name = format!("{module_path}::{test_name}");
    if std::env::var_os(ISOLATED_HANDLE_TEST_CHILD)
        .is_some_and(|value| value.to_str() == Some(full_name.as_str()))
    {
        return true;
    }
    let result = std::process::Command::new(
        std::env::current_exe().expect("resolve current test executable"),
    )
    .args(["--exact", full_name.as_str(), "--test-threads=1"])
    .env(ISOLATED_HANDLE_TEST_CHILD, full_name.as_str())
    .output()
    .expect("spawn isolated handle test subprocess");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "isolated test {full_name} failed (status={}):\n{stdout}\n{stderr}",
        result.status
    );
    false
}

#[test]
fn thousand_open_close_cycles_leak_zero_gdi_and_user_handles() {
    if !enter_isolated_handle_test("thousand_open_close_cycles_leak_zero_gdi_and_user_handles") {
        return;
    }
    let _handle_guard = HANDLE_STRESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let view = synthetic_rows_view(6, Some(3));
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let process = unsafe { GetCurrentProcess() };
    let sample = || {
        let gdi = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };
        let user = unsafe { GetGuiResources(process, GR_USEROBJECTS) };
        let mut handles = 0u32;
        unsafe { GetProcessHandleCount(process, &mut handles) }
            .expect("query process handle count");
        (gdi, user, handles)
    };
    let stable_sample = || {
        let mut best = sample();
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let next = sample();
            best = (best.0.min(next.0), best.1.min(next.1), best.2.min(next.2));
        }
        best
    };

    let mut samples = Vec::new();
    for cycle in 1..=1_000usize {
        let options = NativePopupOptions {
            restorer: Box::new(NoopFocusRestorer),
            // Returning false exercises the post-show hide gate immediately: the
            // window is created, painted, and destroyed exactly once per cycle.
            on_shown: Some(Box::new(|| false)),
            offscreen: true,
            ..NativePopupOptions::default()
        };
        let outcome =
            NativePopupWindow::show_with_options(view.clone(), &theme, (-32_000, -32_000), options)
                .unwrap_or_else(|error| panic!("offscreen native cycle {cycle} failed: {error}"));
        assert_eq!(outcome, NativePopupOutcome::Dismissed);
        if matches!(cycle, 20 | 100 | 500 | 1_000) {
            samples.push((cycle, stable_sample()));
        }
    }

    let find = |cycle| {
        samples
            .iter()
            .find_map(|(at, values)| (*at == cycle).then_some(*values))
            .unwrap_or_else(|| panic!("missing sample at cycle {cycle}"))
    };
    let (gdi20, user20, kernel20) = find(20);
    let (gdi100, user100, kernel100) = find(100);
    let (gdi1000, user1000, kernel1000) = find(1_000);

    assert!(
        gdi1000 <= gdi20 + 2,
        "GDI leak: cycle 20={gdi20}, cycle 100={gdi100}, cycle 1000={gdi1000}"
    );
    assert!(
        gdi1000 <= gdi100 + 1,
        "GDI continued growing: cycle 100={gdi100}, cycle 1000={gdi1000}"
    );
    assert!(
        user1000 <= user20 + 2,
        "USER leak: cycle 20={user20}, cycle 100={user100}, cycle 1000={user1000}"
    );
    assert!(
        user1000 <= user100 + 1,
        "USER continued growing: cycle 100={user100}, cycle 1000={user1000}"
    );
    assert!(
        kernel1000 <= kernel20 + 8,
        "kernel handle leak: cycle 20={kernel20}, cycle 100={kernel100}, cycle 1000={kernel1000}"
    );
    assert!(
        kernel1000 <= kernel100 + 4,
        "kernel handles continued growing: cycle 100={kernel100}, cycle 1000={kernel1000}"
    );
}

#[test]
fn warm_popup_host_reuses_hwnd_and_skips_redundant_appearance() {
    if !enter_isolated_handle_test("warm_popup_host_reuses_hwnd_and_skips_redundant_appearance") {
        return;
    }

    let _handle_guard = HANDLE_STRESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let view = synthetic_rows_view(6, Some(3));
    let dark = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let light = ThemeConfig::from_preset(ThemePreset::LightFluent);
    enable_per_monitor_dpi_v2();

    let process = unsafe { GetCurrentProcess() };
    let sample = || {
        let gdi = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };
        let user = unsafe { GetGuiResources(process, GR_USEROBJECTS) };
        let mut handles = 0u32;
        unsafe { GetProcessHandleCount(process, &mut handles) }
            .expect("query process handle count");
        (gdi, user, handles)
    };
    // Concurrent unit tests briefly allocate GDI/USER objects, so take the quietest of
    // several observations exactly like the full open/close stress test.
    let stable_sample = || {
        let mut best = sample();
        for _ in 0..16 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            let next = sample();
            best = (best.0.min(next.0), best.1.min(next.1), best.2.min(next.2));
        }
        best
    };

    let mut host = WarmPopupHost::new();
    let run_offscreen = |host: &mut WarmPopupHost, theme: &ThemeConfig| {
        let options = NativePopupOptions {
            restorer: Box::new(NoopFocusRestorer),
            // Returning false hides immediately after the first `UpdateWindow` paint.
            on_shown: Some(Box::new(|| false)),
            offscreen: true,
            ..NativePopupOptions::default()
        };
        host.open(WarmOpenRequest {
            view: view.clone(),
            theme: theme.clone(),
            cursor: (-32_000, -32_000),
            options,
            origin_hwnd: 0,
        })
        .expect("warm popup open")
    };

    assert_eq!(
        run_offscreen(&mut host, &dark),
        NativePopupOutcome::Dismissed
    );
    let hwnd = host.hwnd().expect("warm host window created");
    let dark_appearance = host.last_appearance().expect("dark appearance recorded");
    assert_eq!(
        host.appearance_applications(),
        1,
        "first open must configure the fresh hidden window"
    );
    let surface = host.renderer().surface().expect("offscreen surface");
    let surface_ptr: *const OffscreenSurface = surface;

    // Same appearance on the second open: the exact same HWND is reused and the five
    // synchronous DWM/Acrylic roundtrips are skipped.
    assert_eq!(
        run_offscreen(&mut host, &dark),
        NativePopupOutcome::Dismissed
    );
    assert_eq!(host.hwnd(), Some(hwnd), "warm opens must reuse the HWND");
    assert_eq!(host.last_appearance(), Some(dark_appearance));
    assert_eq!(
        host.appearance_applications(),
        1,
        "unchanged appearance must not re-apply DWM/Acrylic settings"
    );

    // A theme preset change re-applies appearance on the same retained window.
    assert_eq!(
        run_offscreen(&mut host, &light),
        NativePopupOutcome::Dismissed
    );
    assert_eq!(
        host.hwnd(),
        Some(hwnd),
        "a theme change must not recreate the HWND"
    );
    assert_ne!(host.last_appearance(), Some(dark_appearance));
    assert_eq!(
        host.appearance_applications(),
        2,
        "theme preset change must re-apply DWM/Acrylic settings once"
    );

    let before = stable_sample();
    for _ in 0..200 {
        assert_eq!(
            run_offscreen(&mut host, &light),
            NativePopupOutcome::Dismissed
        );
        assert_eq!(host.hwnd(), Some(hwnd), "200 reused cycles keep one HWND");
    }
    let after = stable_sample();

    assert_eq!(
        host.appearance_applications(),
        2,
        "200 unchanged warm opens must not re-apply appearance"
    );
    assert_eq!(
        host.renderer().surface().map(std::ptr::from_ref),
        Some(surface_ptr),
        "the offscreen surface must be reused instead of recreated"
    );
    assert!(
        after.0 <= before.0,
        "GDI leak across 200 warm reuse cycles: before={before:?}, after={after:?}"
    );
    assert!(
        after.1 <= before.1,
        "USER leak across 200 warm reuse cycles: before={before:?}, after={after:?}"
    );
    assert!(
        after.2 <= before.2,
        "kernel handle leak across 200 warm reuse cycles: before={before:?}, after={after:?}"
    );

    drop(host);
    assert!(
        !unsafe { IsWindow(Some(hwnd)) }.as_bool(),
        "dropping the warm host must destroy its hidden HWND"
    );
}

#[test]
fn warm_open_renders_and_paints_first_frame_once() {
    let view = synthetic_rows_view(6, Some(3));
    let dark = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    enable_per_monitor_dpi_v2();
    let mut host = WarmPopupHost::new();
    let outcome = host
        .open(WarmOpenRequest {
            view,
            theme: dark,
            cursor: (-32_000, -32_000),
            options: NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                on_shown: Some(Box::new(|| false)),
                offscreen: true,
                ..NativePopupOptions::default()
            },
            origin_hwnd: 0,
        })
        .expect("warm popup open");
    assert_eq!(outcome, NativePopupOutcome::Dismissed);
    assert_eq!(
        host.renderer().render_count(),
        1,
        "first frame must render once, not once before placement and again after DPI correction"
    );
    assert_eq!(
        host.renderer().paint_count(),
        1,
        "ShowWindow/UpdateWindow must present the first frame with a single WM_PAINT"
    );
    assert!(host.renderer().surface().is_some());
}

#[test]
fn warm_popup_host_does_not_poison_message_loop_across_reopens() {
    let _handle_guard = HANDLE_STRESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let view = synthetic_rows_view(6, Some(3));
    let dark = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    enable_per_monitor_dpi_v2();

    let mut host = WarmPopupHost::new();
    // Mix early `on_shown -> false` exits and live modal loops dismissed via `WM_CLOSE`
    // after 45ms. Previously, `PostQuitMessage(0)` left the worker thread's `QS_QUIT`
    // flag sticky so subsequent warm opens exited `GetMessageW` immediately (~0-2ms).
    for cycle in 0..4 {
        let early_outcome = host
            .open(WarmOpenRequest {
                view: view.clone(),
                theme: dark.clone(),
                cursor: (-32_000, -32_000),
                options: NativePopupOptions {
                    restorer: Box::new(NoopFocusRestorer),
                    on_shown: Some(Box::new(|| false)),
                    offscreen: true,
                    ..NativePopupOptions::default()
                },
                origin_hwnd: 0,
            })
            .expect("early warm open");
        assert_eq!(early_outcome, NativePopupOutcome::Dismissed);

        let cancel = NativePopupCancelHandle::new();
        let cancel_worker = cancel.clone();
        let shown_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shown_worker = std::sync::Arc::clone(&shown_flag);
        let cancel_thread = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while !shown_worker.load(std::sync::atomic::Ordering::Acquire)
                && start.elapsed() < std::time::Duration::from_secs(2)
            {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            std::thread::sleep(std::time::Duration::from_millis(45));
            cancel_worker.cancel();
        });

        let modal_start = std::time::Instant::now();
        let modal_outcome = host
            .open(WarmOpenRequest {
                view: view.clone(),
                theme: dark.clone(),
                cursor: (-32_000, -32_000),
                options: NativePopupOptions {
                    restorer: Box::new(NoopFocusRestorer),
                    cancel_handle: Some(cancel),
                    on_shown: Some(Box::new(move || {
                        shown_flag.store(true, std::sync::atomic::Ordering::Release);
                        true
                    })),
                    offscreen: true,
                    ..NativePopupOptions::default()
                },
                origin_hwnd: 0,
            })
            .expect("modal warm open");
        let elapsed = modal_start.elapsed();
        cancel_thread.join().expect("cancel thread");

        assert_eq!(modal_outcome, NativePopupOutcome::Dismissed);
        assert!(
            elapsed >= std::time::Duration::from_millis(30),
            "cycle {cycle}: warm popup exited prematurely in {elapsed:?} (stale thread quit flag)"
        );
    }
}

fn synthetic_deferred_view(branch_count: usize) -> MenuView {
    let items = (0..branch_count)
        .map(|i| {
            MenuViewItem::SubMenu(MenuSubMenuRow {
                id: format!("lazy-branch-{i}"),
                title: format!("Deferred Branch {i}"),
                icon: MenuIconRef {
                    key: Some("folder".into()),
                    ..Default::default()
                },
                enabled: true,
                deferred_index: Some(i),
                children: Vec::new(),
            })
        })
        .collect();
    MenuView {
        quick_actions: Vec::new(),
        items,
        search_enabled: true,
        actions: Vec::new(),
    }
}

fn simple_native_resolver(raw: Vec<NativeMenuItem>) -> Vec<ResolvedEntry> {
    raw.into_iter()
        .map(|item| {
            ResolvedEntry::Action(ResolvedAction {
                id: format!("native:{}", item.command_id),
                title: item.title,
                icon: None,
                native_icon: item.icon_rgba,
                enabled: item.enabled,
                checked: item.checked,
                origin: ResolvedOrigin::Native {
                    command_id: item.command_id,
                    verb: item.verb,
                },
                breadcrumb: Vec::new(),
            })
        })
        .collect()
}

fn deferred_row_center_y(state: &NativeMenuState, row: usize) -> f32 {
    let layout = state.layout();
    layout.content_rect.y + (layout.row + layout.row_gap) * (row as f32 + 0.5)
}

#[test]
fn rapid_submenu_switching_across_24_branches_rejects_stale_and_supports_hover_cancel() {
    use std::sync::{Arc, Mutex};

    const BRANCHES: usize = 24;
    let view = synthetic_deferred_view(BRANCHES);
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 900.0)));

    let resolved_log = Arc::new(Mutex::new(Vec::<usize>::new()));
    let log_ref = Arc::clone(&resolved_log);
    let session = NativeBranchSession::new(move |idx, raw| {
        log_ref.lock().unwrap().push(idx);
        simple_native_resolver(raw)
    });

    // Rapidly switch across all 24 deferred branches (0 -> 1 -> ... -> 23) without awaiting replies.
    let mut requests = Vec::with_capacity(BRANCHES);
    for idx in 0..BRANCHES {
        if !state.submenu_stack().is_empty() {
            assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
            session.cancel_active_expand();
        }
        state.set_selection(Some(ActiveSelection::Item(idx)));
        let StateOutcome::RequestExpand(req) = state.on_key(MenuKey::Right) else {
            panic!("expected RequestExpand for branch {idx}");
        };
        assert_eq!(req.deferred_index, idx);
        let ExpandDispatch::Pending(fetch) = session.submit_request(&req) else {
            panic!("expected Pending dispatch for branch {idx}");
        };
        // Simulate pipe worker pulling some requests into flight while others are overwritten in-slot.
        if idx % 2 == 0 || idx == BRANCHES - 1 {
            let _ = session.take_next_fetch();
        }
        requests.push((req, fetch));
    }

    // Deliver deliberately delayed / out-of-order replies for earlier branches BEFORE and AFTER the active branch.
    let out_of_order_stale = [0usize, 13, 5, 22, 1, 18, 9, 21, 3, 14, 7];
    for &idx in &out_of_order_stale {
        let (ref req, fetch) = requests[idx];
        let stale_payload = vec![NativeMenuItem {
            command_id: 8000 + idx as u32,
            title: format!("Stale Child {idx}"),
            enabled: true,
            ..Default::default()
        }];
        assert!(
            matches!(
                session.deliver_reply(
                    fetch.generation,
                    fetch.deferred_index,
                    stale_payload.clone()
                ),
                DeliverOutcome::Stale { .. }
            ),
            "late reply for branch {idx} must be rejected by session"
        );
        assert!(
            !state.apply_deferred_branch(
                req.generation,
                req.deferred_index,
                &simple_native_resolver(stale_payload),
            ),
            "late reply for branch {idx} must be rejected by NativeMenuState"
        );
    }
    assert!(session.take_ready_updates().is_empty());

    // Deliver the final active branch (BRANCHES - 1 = 23) -> applies cleanly!
    let (ref final_req, final_fetch) = requests[BRANCHES - 1];
    let final_payload = vec![
        NativeMenuItem {
            command_id: 9023,
            title: "Final Branch Action A".into(),
            enabled: true,
            ..Default::default()
        },
        NativeMenuItem {
            command_id: 9024,
            title: "Final Branch Action B".into(),
            enabled: true,
            ..Default::default()
        },
    ];
    assert_eq!(
        session.deliver_reply(
            final_fetch.generation,
            final_fetch.deferred_index,
            final_payload,
        ),
        DeliverOutcome::Applied
    );
    let ready = session.take_ready_updates();
    assert_eq!(ready.len(), 1);
    assert!(state.apply_deferred_branch(
        ready[0].generation,
        ready[0].deferred_index,
        &ready[0].entries
    ));

    // Even a late reply arriving AFTER branch 23 applied is still rejected and never overwrites it!
    let (_, late_after) = requests[2];
    assert!(matches!(
        session.deliver_reply(
            late_after.generation,
            late_after.deferred_index,
            vec![NativeMenuItem {
                command_id: 8002,
                title: "Too Late".into(),
                enabled: true,
                ..Default::default()
            }],
        ),
        DeliverOutcome::Stale { .. }
    ));

    // Active submenu shows the EXACT expected children of branch 23.
    assert_eq!(state.visible_items().len(), 2);
    assert!(matches!(
        &state.visible_items()[0],
        MenuViewItem::Action(row) if row.title == "Final Branch Action A"
            && row.command == MenuCommandRef::Native { command_id: 9023, verb: None }
    ));
    assert!(matches!(
        &state.visible_items()[1],
        MenuViewItem::Action(row) if row.title == "Final Branch Action B"
    ));
    let stats = session.stats();
    assert!(
        stats.stale_dropped > out_of_order_stale.len(),
        "expected stale_dropped > 0, got {stats:?}"
    );
    assert_eq!(stats.applied, 1);
    assert_eq!(*resolved_log.lock().unwrap(), vec![BRANCHES - 1]);

    // Session cache prevents duplicate fetches when re-requesting branch 23.
    assert!(matches!(
        session.request_expand(final_req.deferred_index),
        ExpandDispatch::Cached(update) if update.deferred_index == BRANCHES - 1 && update.entries.len() == 2
    ));
    assert_eq!(session.stats().cache_hits, 1);

    // Hovering a deferred row triggers hover-expand; hovering away cancels it immediately.
    assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
    let row0_y = state.layout().content_rect.y + state.layout().row * 0.5;
    let row1_y = state.layout().content_rect.y + state.layout().row * 1.5;
    let hover0 = state.on_mouse_move_with_hover(40.0, row0_y);
    assert_eq!(hover0.hovered_deferred, Some((0, 0)));
    let StateOutcome::RequestExpand(hover_req) = state.request_hover_expand(0) else {
        panic!("expected hover RequestExpand for row 0");
    };
    let ExpandDispatch::Pending(hover_fetch) = session.submit_request(&hover_req) else {
        panic!("expected Pending for hover row 0");
    };
    let _ = session.take_next_fetch();

    // Move mouse away from row 0 onto row 1 -> cancels hover expand for row 0!
    let hover1 = state.on_mouse_move_with_hover(40.0, row1_y);
    assert!(hover1.cancelled_expand);
    assert_eq!(hover1.hovered_deferred, Some((1, 1)));
    session.cancel_active_expand();
    assert!(matches!(
        session.deliver_reply(
            hover_fetch.generation,
            hover_fetch.deferred_index,
            vec![NativeMenuItem {
                command_id: 9900,
                title: "Abandoned Hover Child".into(),
                enabled: true,
                ..Default::default()
            }],
        ),
        DeliverOutcome::Stale { .. }
    ));
}

#[test]
fn hover_prefetch_is_reused_by_click_and_right_without_duplicate_request_or_leave_cancel() {
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());

    // Actual pointer click reuses the in-flight hover prefetch.
    let mut state =
        NativeMenuState::new(synthetic_deferred_view(2), palette, Some((1280.0, 720.0)));
    let session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
    let row0_y = deferred_row_center_y(&state, 0);
    assert_eq!(
        state
            .on_mouse_move_with_hover(40.0, row0_y)
            .hovered_deferred,
        Some((0, 0))
    );
    let StateOutcome::RequestExpand(req) = state.request_hover_expand(0) else {
        panic!("expected hover RequestExpand");
    };
    let ExpandDispatch::Pending(fetch) = session.submit_request(&req) else {
        panic!("expected Pending hover fetch");
    };
    assert_eq!(fetch.generation, req.generation);

    assert_eq!(state.on_click(40.0, row0_y), StateOutcome::Changed);
    assert_eq!(state.submenu_stack().len(), 1);
    assert_eq!(state.pending_expand(), Some(&req));
    assert_eq!(state.expand_generation(), req.generation);
    assert!(state.visible_items().is_empty());
    let leave = state.on_mouse_leave_with_hover();
    assert!(!leave.cancelled_expand);
    assert_eq!(state.pending_expand(), Some(&req));
    assert_eq!(state.expand_generation(), req.generation);
    assert_eq!(session.stats().requests_submitted, 1);

    // Keyboard Right reuses the same hover prefetch identically.
    let mut key_state =
        NativeMenuState::new(synthetic_deferred_view(2), palette, Some((1280.0, 720.0)));
    let key_session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
    let row0_y = deferred_row_center_y(&key_state, 0);
    assert_eq!(
        key_state
            .on_mouse_move_with_hover(40.0, row0_y)
            .hovered_deferred,
        Some((0, 0))
    );
    let StateOutcome::RequestExpand(key_req) = key_state.request_hover_expand(0) else {
        panic!("expected hover RequestExpand");
    };
    assert!(matches!(
        key_session.submit_request(&key_req),
        ExpandDispatch::Pending(_)
    ));
    assert_eq!(key_state.on_key(MenuKey::Right), StateOutcome::Changed);
    assert_eq!(key_state.pending_expand(), Some(&key_req));
    assert_eq!(key_state.expand_generation(), key_req.generation);
    assert!(!key_state.on_mouse_leave_with_hover().cancelled_expand);
    assert_eq!(key_state.pending_expand(), Some(&key_req));
    assert_eq!(key_session.stats().requests_submitted, 1);
}

#[test]
fn reused_hover_prefetch_accepts_delayed_reply_after_mouse_leave() {
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state =
        NativeMenuState::new(synthetic_deferred_view(2), palette, Some((1280.0, 720.0)));
    let session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
    let row0_y = deferred_row_center_y(&state, 0);
    assert_eq!(
        state
            .on_mouse_move_with_hover(40.0, row0_y)
            .hovered_deferred,
        Some((0, 0))
    );
    let StateOutcome::RequestExpand(req) = state.request_hover_expand(0) else {
        panic!("expected hover RequestExpand");
    };
    let ExpandDispatch::Pending(fetch) = session.submit_request(&req) else {
        panic!("expected Pending hover fetch");
    };
    assert_eq!(state.on_click(40.0, row0_y), StateOutcome::Changed);
    assert!(!state.on_mouse_leave_with_hover().cancelled_expand);

    let payload = vec![NativeMenuItem {
        command_id: 7100,
        title: "Delayed Child".into(),
        enabled: true,
        ..Default::default()
    }];
    assert_eq!(
        session.deliver_reply(fetch.generation, fetch.deferred_index, payload),
        DeliverOutcome::Applied
    );
    let ready = session.take_ready_updates();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].generation, req.generation);
    assert!(state.apply_deferred_branch(
        ready[0].generation,
        ready[0].deferred_index,
        &ready[0].entries
    ));
    assert!(state.pending_expand().is_none());
    assert_eq!(state.submenu_stack().len(), 1);
    assert_eq!(state.submenu_stack()[0].deferred_index, None);
    assert_eq!(state.selection(), Some(ActiveSelection::Item(0)));
    assert!(matches!(
        &state.visible_items()[0],
        MenuViewItem::Action(row) if row.title == "Delayed Child"
    ));
}

#[test]
fn reused_hover_prefetch_back_then_reenter_rejects_old_reply_and_requests_fresh_generation() {
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state =
        NativeMenuState::new(synthetic_deferred_view(2), palette, Some((1280.0, 720.0)));
    let session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
    let row0_y = deferred_row_center_y(&state, 0);
    assert_eq!(
        state
            .on_mouse_move_with_hover(40.0, row0_y)
            .hovered_deferred,
        Some((0, 0))
    );
    let StateOutcome::RequestExpand(req1) = state.request_hover_expand(0) else {
        panic!("expected hover RequestExpand");
    };
    let ExpandDispatch::Pending(fetch1) = session.submit_request(&req1) else {
        panic!("expected Pending hover fetch");
    };
    assert_eq!(state.on_key(MenuKey::Right), StateOutcome::Changed);
    assert_eq!(state.pending_expand(), Some(&req1));

    assert_eq!(state.on_key(MenuKey::Left), StateOutcome::Changed);
    assert!(state.submenu_stack().is_empty());
    assert!(state.pending_expand().is_none());
    assert_eq!(state.selection(), Some(ActiveSelection::Item(0)));
    session.cancel_active_expand();

    let stale_payload = vec![NativeMenuItem {
        command_id: 7200,
        title: "Stale Child".into(),
        enabled: true,
        ..Default::default()
    }];
    assert!(matches!(
        session.deliver_reply(
            fetch1.generation,
            fetch1.deferred_index,
            stale_payload.clone()
        ),
        DeliverOutcome::Stale { .. }
    ));
    assert!(!state.apply_deferred_branch(
        req1.generation,
        req1.deferred_index,
        &simple_native_resolver(stale_payload)
    ));

    let StateOutcome::RequestExpand(req2) = state.on_key(MenuKey::Right) else {
        panic!("expected fresh RequestExpand after backing out");
    };
    assert!(req2.generation > req1.generation);
    assert_eq!(req2.deferred_index, 0);
    assert_eq!(req2.submenu_path, vec![0]);
    let ExpandDispatch::Pending(fetch2) = session.submit_request(&req2) else {
        panic!("expected fresh Pending fetch");
    };
    assert_eq!(fetch2.generation, req2.generation);

    let fresh_payload = vec![NativeMenuItem {
        command_id: 7201,
        title: "Fresh Child".into(),
        enabled: true,
        ..Default::default()
    }];
    assert_eq!(
        session.deliver_reply(fetch2.generation, fetch2.deferred_index, fresh_payload),
        DeliverOutcome::Applied
    );
    let ready = session.take_ready_updates();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].generation, req2.generation);
    assert!(state.apply_deferred_branch(
        ready[0].generation,
        ready[0].deferred_index,
        &ready[0].entries
    ));
    assert!(state.pending_expand().is_none());
    assert_eq!(state.submenu_stack().len(), 1);
    assert!(matches!(
        &state.visible_items()[0],
        MenuViewItem::Action(row) if row.title == "Fresh Child"
    ));
}

#[test]
fn close_while_fetching_cancels_in_flight_stops_queued_fetches_and_returns_dismissed() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    let view = synthetic_deferred_view(3);
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    let session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
    let cancel_token = session.cancellation_token();
    let guard = NativeDispatchGuard::new();

    // Trigger deferred branch 0 expansion.
    state.set_selection(Some(ActiveSelection::Item(0)));
    let StateOutcome::RequestExpand(req0) = state.on_key(MenuKey::Right) else {
        panic!("expected RequestExpand");
    };
    let ExpandDispatch::Pending(fetch0) = session.submit_request(&req0) else {
        panic!("expected Pending");
    };

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let pipe_calls = Arc::new(AtomicUsize::new(0));
    let pipe_calls_worker = Arc::clone(&pipe_calls);
    let worker_session = session.clone();

    // Simulate pipe worker blocking in Explorer `load(0)` while menu dismisses.
    let worker = thread::spawn(move || {
        let mut loader = move |index: usize| {
            pipe_calls_worker.fetch_add(1, Ordering::AcqRel);
            let _ = started_tx.send(index);
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
            vec![NativeMenuItem {
                command_id: 6001,
                title: "Late Explorer Item".into(),
                enabled: true,
                ..Default::default()
            }]
        };
        worker_session.pump_with_loader(&mut loader, Duration::from_millis(5), || false);
    });

    assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
    assert!(!cancel_token.load(Ordering::Acquire));

    // Dismiss menu immediately while `load(0)` is in-flight!
    assert_eq!(state.on_key(MenuKey::Escape), StateOutcome::Changed);
    let dismissed = state.on_key(MenuKey::Escape);
    assert_eq!(dismissed, StateOutcome::Dismissed);
    let accepted = guard
        .accept_outcome(dismissed)
        .expect("single-shot dismissal");
    assert_eq!(accepted, NativePopupOutcome::Dismissed);
    session.cancel();

    assert!(cancel_token.load(Ordering::Acquire));
    assert!(session.is_cancelled());
    // Any subsequent expand request after close is rejected immediately.
    assert_eq!(session.request_expand(1), ExpandDispatch::Cancelled);
    assert_eq!(session.request_expand(2), ExpandDispatch::Cancelled);

    // Now unblock the in-flight pipe reply -> late reply MUST be dropped and worker stops!
    release_tx.send(()).unwrap();
    worker.join().unwrap();

    assert_eq!(pipe_calls.load(Ordering::Acquire), 1);
    assert!(session.take_ready_updates().is_empty());
    assert!(
        !state.apply_deferred_branch(
            fetch0.generation,
            fetch0.deferred_index,
            &simple_native_resolver(vec![NativeMenuItem {
                command_id: 6001,
                title: "Late Explorer Item".into(),
                enabled: true,
                ..Default::default()
            }]),
        ),
        "late reply after close must never apply"
    );
    assert!(session.stats().cancelled_dropped >= 1);
    assert_eq!(guard.outcome(), NativePopupOutcome::Dismissed);
    assert_eq!(guard.execution_count(), 0);
}

#[test]
fn single_shot_dispatch_guard_enforces_at_most_once_and_zero_on_disabled_or_cancel() {
    let mut actions = Vec::new();
    let copy_cmd = MenuCommandRef::Native {
        command_id: 4097,
        verb: Some("copy".into()),
    };
    actions.push(MenuActionBinding {
        id: "quick-copy".into(),
        title: "Copy".into(),
        command: copy_cmd.clone(),
        from_quick_bar: true,
    });
    let leaf_cmd = MenuCommandRef::Custom {
        rule_id: "open-terminal".into(),
    };
    actions.push(MenuActionBinding {
        id: "open-terminal".into(),
        title: "Open Terminal".into(),
        command: leaf_cmd.clone(),
        from_quick_bar: false,
    });

    let view = MenuView {
        quick_actions: vec![
            MenuQuickButton {
                id: "quick-copy".into(),
                title: "Copy".into(),
                icon: MenuIconRef {
                    key: Some("copy".into()),
                    ..Default::default()
                },
                enabled: true,
                command: Some(copy_cmd),
                binding_index: Some(0),
            },
            MenuQuickButton {
                id: "quick-paste".into(),
                title: "Paste".into(),
                icon: MenuIconRef {
                    key: Some("paste".into()),
                    ..Default::default()
                },
                enabled: false,
                command: None,
                binding_index: None,
            },
        ],
        items: vec![
            MenuViewItem::Action(MenuActionRow {
                id: "disabled-row".into(),
                title: "Disabled Row".into(),
                icon: MenuIconRef::default(),
                enabled: false,
                checked: false,
                command: MenuCommandRef::Custom {
                    rule_id: "disabled-row".into(),
                },
                binding_index: None,
            }),
            MenuViewItem::Separator,
            MenuViewItem::SubMenu(MenuSubMenuRow {
                id: "disabled-parent".into(),
                title: "Disabled Parent".into(),
                icon: MenuIconRef::default(),
                enabled: false,
                deferred_index: None,
                children: vec![MenuViewItem::Action(MenuActionRow {
                    id: "disabled-child".into(),
                    title: "Child Under Disabled".into(),
                    icon: MenuIconRef::default(),
                    enabled: true,
                    checked: false,
                    command: MenuCommandRef::Native {
                        command_id: 4999,
                        verb: None,
                    },
                    binding_index: None,
                })],
            }),
            MenuViewItem::Action(MenuActionRow {
                id: "open-terminal".into(),
                title: "Open Terminal".into(),
                icon: MenuIconRef::default(),
                enabled: true,
                checked: false,
                command: leaf_cmd,
                binding_index: Some(1),
            }),
        ],
        search_enabled: true,
        actions,
    };

    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());

    // 1. Valid activation fires strictly ONCE; duplicate clicks, keypresses, and late dismissals are ignored.
    let mut state = NativeMenuState::new(view.clone(), palette, Some((1280.0, 720.0)));
    let guard = NativeDispatchGuard::new();
    let q_disabled = state.layout().quick_button_rect(1, 2).unwrap();
    assert_eq!(
        guard.accept_outcome(state.on_click(q_disabled.x + 4.0, q_disabled.y + 4.0)),
        None
    );
    let disabled_row_y = state.layout().content_rect.y + 6.0;
    assert_eq!(
        guard.accept_outcome(state.on_click(40.0, disabled_row_y)),
        None
    );
    let sep_y = state.layout().content_rect.y + state.layout().row + 4.0;
    assert_eq!(guard.accept_outcome(state.on_click(40.0, sep_y)), None);
    let disabled_parent_y =
        state.layout().content_rect.y + state.layout().row + SEPARATOR_HEIGHT + 6.0;
    assert_eq!(
        guard.accept_outcome(state.on_click(40.0, disabled_parent_y)),
        None
    );
    assert_eq!(guard.execution_count(), 0);
    assert!(!guard.is_completed());

    // Select & activate the valid row -> accepted once!
    assert_eq!(state.on_key(MenuKey::Down), StateOutcome::Changed);
    let first = guard.accept_outcome(state.on_key(MenuKey::Enter));
    assert!(matches!(
        first,
        Some(NativePopupOutcome::Activated(ref b)) if b.id == "open-terminal"
    ));
    assert_eq!(guard.execution_count(), 1);

    // Fire duplicate Enter, quick-bar click, and late Esc/kill-focus dismissals -> ALL ignored!
    assert_eq!(guard.accept_outcome(state.on_key(MenuKey::Enter)), None);
    let q_enabled = state.layout().quick_button_rect(0, 2).unwrap();
    assert_eq!(
        guard.accept_outcome(state.on_click(q_enabled.x + 4.0, q_enabled.y + 4.0)),
        None
    );
    assert_eq!(guard.accept_outcome(StateOutcome::Dismissed), None);
    assert_eq!(guard.execution_count(), 1);
    assert!(matches!(
        guard.outcome(),
        NativePopupOutcome::Activated(b) if b.id == "open-terminal"
    ));

    // 2. Esc dismissal or outside click locks in Dismissed with ZERO executions even if a late activation arrives.
    let mut cancel_state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    let cancel_guard = NativeDispatchGuard::new();
    assert_eq!(
        cancel_guard.accept_outcome(cancel_state.on_key(MenuKey::Escape)),
        Some(NativePopupOutcome::Dismissed)
    );
    assert_eq!(cancel_guard.execution_count(), 0);
    assert_eq!(cancel_state.on_key(MenuKey::Down), StateOutcome::Changed);
    assert_eq!(
        cancel_guard.accept_outcome(cancel_state.on_key(MenuKey::Enter)),
        None
    );
    assert_eq!(cancel_guard.execution_count(), 0);
    assert_eq!(cancel_guard.outcome(), NativePopupOutcome::Dismissed);
}

#[test]
fn rename_native_command_enforces_hide_restore_focus_then_invoke_native_order() {
    use std::sync::{Arc, Mutex};

    #[derive(Debug, PartialEq, Eq)]
    enum SeqEvent {
        HidePopup(isize),
        RestoreOriginFocus(isize),
        EmitInvokeNative { command_id: u32 },
        EmitCustom { rule_id: String },
        EmitDismissed,
    }

    struct RecordingRestorer {
        origin: isize,
        events: Arc<Mutex<Vec<SeqEvent>>>,
    }

    impl FocusRestorer for RecordingRestorer {
        fn capture_origin(&self) -> isize {
            self.origin
        }
        fn hide_popup(&self, popup_hwnd: isize) {
            self.events
                .lock()
                .unwrap()
                .push(SeqEvent::HidePopup(popup_hwnd));
        }
        fn restore_origin_focus(&self, origin_hwnd: isize) {
            self.events
                .lock()
                .unwrap()
                .push(SeqEvent::RestoreOriginFocus(origin_hwnd));
        }
    }

    let origin_hwnd = 0x1234_5678isize;
    let popup_hwnd = 0x00AB_CDEFisize;

    // 1. Native "rename" command: HidePopup -> RestoreOriginFocus(origin_hwnd) -> InvokeNative { command_id }.
    let events = Arc::new(Mutex::new(Vec::new()));
    let restorer = RecordingRestorer {
        origin: origin_hwnd,
        events: Arc::clone(&events),
    };
    let guard = NativeDispatchGuard::new();
    let session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
    let rename_binding = MenuActionBinding {
        id: "quick-rename".into(),
        title: "重命名".into(),
        command: MenuCommandRef::Native {
            command_id: 4099,
            verb: Some("rename".into()),
        },
        from_quick_bar: true,
    };

    let emitted = finalize_popup_outcome(
        &guard,
        Some(&session),
        &restorer,
        popup_hwnd,
        restorer.capture_origin(),
        StateOutcome::Activated(rename_binding),
        |outcome| {
            if let NativePopupOutcome::Activated(MenuActionBinding {
                command: MenuCommandRef::Native { command_id, .. },
                ..
            }) = &outcome
            {
                events.lock().unwrap().push(SeqEvent::EmitInvokeNative {
                    command_id: *command_id,
                });
            }
            outcome
        },
    );
    assert!(emitted.is_some());
    assert!(session.is_cancelled());
    assert_eq!(guard.execution_count(), 1);

    // Re-entrant WM_KILLFOCUS dismissal during SetForegroundWindow must be ignored!
    assert!(
        finalize_popup_outcome(
            &guard,
            Some(&session),
            &restorer,
            popup_hwnd,
            origin_hwnd,
            StateOutcome::Dismissed,
            |_| {
                events.lock().unwrap().push(SeqEvent::EmitDismissed);
            },
        )
        .is_none()
    );
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            SeqEvent::HidePopup(popup_hwnd),
            SeqEvent::RestoreOriginFocus(origin_hwnd),
            SeqEvent::EmitInvokeNative { command_id: 4099 },
        ]
    );

    // 2. Dismissal also hides then restores origin focus before emitting Dismissed.
    let dismiss_events = Arc::new(Mutex::new(Vec::new()));
    let dismiss_restorer = RecordingRestorer {
        origin: origin_hwnd,
        events: Arc::clone(&dismiss_events),
    };
    let dismiss_guard = NativeDispatchGuard::new();
    let _ = finalize_popup_outcome(
        &dismiss_guard,
        None,
        &dismiss_restorer,
        popup_hwnd,
        origin_hwnd,
        StateOutcome::Dismissed,
        |_| {
            dismiss_events.lock().unwrap().push(SeqEvent::EmitDismissed);
        },
    );
    assert_eq!(
        *dismiss_events.lock().unwrap(),
        vec![
            SeqEvent::HidePopup(popup_hwnd),
            SeqEvent::RestoreOriginFocus(origin_hwnd),
            SeqEvent::EmitDismissed,
        ]
    );

    // 3. Custom action hides popup and emits Custom WITHOUT forcing focus back onto Explorer.
    let custom_events = Arc::new(Mutex::new(Vec::new()));
    let custom_restorer = RecordingRestorer {
        origin: origin_hwnd,
        events: Arc::clone(&custom_events),
    };
    let custom_guard = NativeDispatchGuard::new();
    let _ = finalize_popup_outcome(
        &custom_guard,
        None,
        &custom_restorer,
        popup_hwnd,
        origin_hwnd,
        StateOutcome::Activated(MenuActionBinding {
            id: "terminal".into(),
            title: "Open Terminal".into(),
            command: MenuCommandRef::Custom {
                rule_id: "terminal".into(),
            },
            from_quick_bar: false,
        }),
        |outcome| {
            if let NativePopupOutcome::Activated(MenuActionBinding {
                command: MenuCommandRef::Custom { rule_id },
                ..
            }) = outcome
            {
                custom_events
                    .lock()
                    .unwrap()
                    .push(SeqEvent::EmitCustom { rule_id });
            }
        },
    );
    assert_eq!(
        *custom_events.lock().unwrap(),
        vec![
            SeqEvent::HidePopup(popup_hwnd),
            SeqEvent::EmitCustom {
                rule_id: "terminal".into(),
            },
        ]
    );
}

#[test]
fn real_named_pipe_e2e_expands_submenus_dispatches_all_outcomes_and_stops_after_close() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use arem_core::{IpcRequest, IpcResponse};

    use crate::pipe::{PipeClient, PipeServer, PopupCancellation};

    let pipe_name = format!(r"\\.\pipe\arem-b03-native-e2e-{}", std::process::id());
    let server_expand_after_close_blocked = Arc::new(AtomicUsize::new(0));
    let blocked_ref = Arc::clone(&server_expand_after_close_blocked);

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

            let config = default_nilesoft_config_for(UiLocale::ZhCn);
            let resolved = MenuEngine::resolve(&config, &context, None);
            let view = MenuView::from_resolved(&resolved);
            let session = NativeBranchSession::new(|_, raw| simple_native_resolver(raw));
            let (ready_tx, ready_rx) = mpsc::channel();
            session.set_notifier(Some(Arc::new(move || {
                let _ = ready_tx.send(());
            })));

            let ui_session = session.clone();
            let blocked_ui = Arc::clone(&blocked_ref);
            let outcome = thread::scope(|scope| {
                let ui = scope.spawn(move || {
                    let palette = NativeMenuPalette::from_theme(&ThemeConfig::default());
                    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
                    let guard = NativeDispatchGuard::new();

                    match request_id {
                        // Scenario 1: expand deferred submenu over real pipe, verify caching on
                        // re-entry, then invoke expanded native command.
                        8801 => {
                            let row = state
                                .visible_items()
                                .iter()
                                .position(|item| {
                                    matches!(item, MenuViewItem::SubMenu(s) if s.deferred_index == Some(0))
                                })
                                .expect("deferred row 0");
                            state.set_selection(Some(ActiveSelection::Item(row)));
                            let StateOutcome::RequestExpand(expand) = state.on_key(MenuKey::Right)
                            else {
                                panic!("expected RequestExpand");
                            };
                            assert!(matches!(
                                ui_session.submit_request(&expand),
                                ExpandDispatch::Pending(_)
                            ));
                            ready_rx
                                .recv_timeout(Duration::from_secs(2))
                                .expect("pipe submenu ready");
                            let updates = ui_session.take_ready_updates();
                            assert_eq!(updates.len(), 1);
                            assert!(state.apply_deferred_branch(
                                updates[0].generation,
                                updates[0].deferred_index,
                                &updates[0].entries
                            ));
                            // Re-requesting same deferred_index hits cache (never hits pipe twice).
                            assert!(matches!(
                                ui_session.request_expand(0),
                                ExpandDispatch::Cached(_)
                            ));
                            let activated = guard
                                .accept_outcome(state.on_key(MenuKey::Enter))
                                .expect("expanded native activation");
                            ui_session.cancel();
                            // Expanding branch 1 after close must be rejected!
                            if ui_session.request_expand(1) == ExpandDispatch::Cancelled {
                                blocked_ui.fetch_add(1, Ordering::AcqRel);
                            }
                            activated
                        }
                        // Scenario 2: activate custom rule binding cleanly.
                        8802 => {
                            let custom = state
                                .view()
                                .find_by_action_id("copy-full-path")
                                .expect("copy-full-path")
                                .clone();
                            let activated = guard
                                .accept_activation(custom)
                                .expect("custom activation");
                            ui_session.cancel();
                            activated
                        }
                        // Scenario 3: dismiss immediately -> zero expand calls, Dismissed outcome.
                        _ => {
                            let dismissed = guard
                                .accept_outcome(state.on_key(MenuKey::Escape))
                                .expect("escape dismissal");
                            ui_session.cancel();
                            if ui_session.request_expand(0) == ExpandDispatch::Cancelled {
                                blocked_ui.fetch_add(1, Ordering::AcqRel);
                            }
                            dismissed
                        }
                    }
                });
                session.pump_with_loader(load, Duration::from_millis(5), || cancel.is_cancelled());
                ui.join().unwrap()
            });

            match outcome {
                NativePopupOutcome::Dismissed => IpcResponse::Dismissed { request_id },
                NativePopupOutcome::Activated(binding) => match binding.command {
                    MenuCommandRef::Native { command_id, .. } => IpcResponse::InvokeNative {
                        request_id,
                        command_id,
                    },
                    MenuCommandRef::Custom { rule_id } => IpcResponse::ExecutedCustom {
                        request_id,
                        item_id: rule_id,
                    },
                },
            }
        })
        .unwrap();

    let make_req = |request_id: u64| {
        let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
        ctx.native_items = vec![
            NativeMenuItem {
                deferred: true,
                title: "7-Zip".into(),
                raw_title: "7-Zip".into(),
                enabled: true,
                ..Default::default()
            },
            NativeMenuItem {
                deferred: true,
                title: "Git".into(),
                raw_title: "Git".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        IpcRequest::ShowContextMenu {
            request_id,
            context: ctx,
        }
    };

    // 1. Expand + InvokeNative over real pipe.
    let mut expanded_indices = Vec::new();
    let res1 = PipeClient::request_popup_with_submenus(
        &pipe_name,
        &make_req(8801),
        500,
        1_500,
        5_000,
        Some(&mut |index| {
            expanded_indices.push(index);
            vec![NativeMenuItem {
                command_id: 7071,
                title: "Extract Files".into(),
                raw_title: "Extract Files".into(),
                enabled: true,
                ..Default::default()
            }]
        }),
    )
    .unwrap();
    assert_eq!(expanded_indices, vec![0]);
    assert_eq!(
        res1,
        IpcResponse::InvokeNative {
            request_id: 8801,
            command_id: 7071,
        }
    );

    // 2. ExecutedCustom over real pipe (zero unnecessary Expand frames).
    let mut custom_expands = 0usize;
    let res2 = PipeClient::request_popup_with_submenus(
        &pipe_name,
        &make_req(8802),
        500,
        1_500,
        5_000,
        Some(&mut |_| {
            custom_expands += 1;
            Vec::new()
        }),
    )
    .unwrap();
    assert_eq!(custom_expands, 0);
    assert_eq!(
        res2,
        IpcResponse::ExecutedCustom {
            request_id: 8802,
            item_id: "copy-full-path".into(),
        }
    );

    // 3. Dismissed over real pipe (zero Expand frames, post-close expand blocked).
    let mut dismiss_expands = 0usize;
    let res3 = PipeClient::request_popup_with_submenus(
        &pipe_name,
        &make_req(8803),
        500,
        1_500,
        5_000,
        Some(&mut |_| {
            dismiss_expands += 1;
            Vec::new()
        }),
    )
    .unwrap();
    assert_eq!(dismiss_expands, 0);
    assert_eq!(res3, IpcResponse::Dismissed { request_id: 8803 });
    assert_eq!(server_expand_after_close_blocked.load(Ordering::Acquire), 2);
}

#[test]
fn watch_dismissal_handles_foreground_locked_escape_and_outside_clicks() {
    use super::window::{WatchAction, popup_button_presses, popup_watch_action};

    // Held button at popup open must not trigger dismissal when still held or released.
    assert_eq!(
        popup_button_presses([-32768, 0, 0, 0], [-32768, 0, 0, 0]),
        [false, false, false, false]
    );
    assert_eq!(
        popup_button_presses([-32768, 0, 0, 0], [0, 0, 0, 0]),
        [false, false, false, false]
    );
    // Fresh Escape pulse (low bit set) or down edge triggers press detection.
    assert_eq!(
        popup_button_presses([0, 0, 0, 0], [0, 0, 0, 1]),
        [false, false, false, true]
    );
    let idle = [false; 4];
    let esc = [false, false, false, true];
    let no_hit_test = || panic!("should not query cursor or window bounds");
    assert_eq!(
        popup_watch_action(idle, false, false, no_hit_test),
        WatchAction::None
    );
    assert_eq!(
        popup_watch_action(esc, false, false, no_hit_test),
        WatchAction::Escape
    );
    assert_eq!(
        popup_watch_action(esc, false, true, no_hit_test),
        WatchAction::None
    );
    assert_eq!(
        popup_watch_action(esc, true, false, no_hit_test),
        WatchAction::Dismiss
    );
    for button in 0..3 {
        let mut click = idle;
        click[button] = true;
        assert_eq!(
            popup_watch_action(click, false, true, || true),
            WatchAction::None
        );
        assert_eq!(
            popup_watch_action(click, false, true, || false),
            WatchAction::Dismiss
        );
    }
}

const PROBE_GLYPHS: [SemanticGlyph; 8] = [
    SemanticGlyph::Cut,
    SemanticGlyph::Copy,
    SemanticGlyph::Paste,
    SemanticGlyph::Rename,
    SemanticGlyph::Delete,
    SemanticGlyph::Folder,
    SemanticGlyph::Terminal,
    SemanticGlyph::Settings,
];

fn probe_native_icon() -> MenuIconData {
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for (index, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        pixel.copy_from_slice(&[
            (index as u8).wrapping_mul(7),
            (index as u8).wrapping_mul(3),
            (index as u8).wrapping_mul(11),
            0xC0,
        ]);
    }
    MenuIconData::from_rgba(16, 16, &rgba).expect("valid probe native icon")
}

fn shared_cache_probe_view() -> MenuView {
    let mut actions = Vec::new();
    let items = vec![
        synthetic_action(
            "probe-native",
            "Native Icon",
            true,
            false,
            MenuIconRef {
                native: Some(probe_native_icon()),
                ..Default::default()
            },
            &mut actions,
        ),
        synthetic_action(
            "probe-glyph",
            "Glyph Icon",
            true,
            false,
            MenuIconRef {
                key: Some("copy".into()),
                ..Default::default()
            },
            &mut actions,
        ),
        synthetic_action(
            "probe-program",
            "Program Icon",
            true,
            false,
            MenuIconRef {
                launch_program: Some("notepad.exe".into()),
                ..Default::default()
            },
            &mut actions,
        ),
    ];
    MenuView {
        quick_actions: Vec::new(),
        items,
        search_enabled: false,
        actions,
    }
}

#[test]
fn shared_icon_cache_reuses_native_program_and_glyph_artifacts_across_renderers() {
    let shared = Arc::new(SharedIconCache::new());
    let view = shared_cache_probe_view();
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));

    let mut first =
        NativeMenuRenderer::with_icon_cache(NativeIconCache::from_shared(Arc::clone(&shared)));
    let first_state = NativeMenuState::new(view.clone(), palette, Some((1280.0, 720.0)));
    first
        .render(&first_state, 96)
        .expect("first shared-cache render");
    let after_first = shared.stats();
    assert_eq!(after_first.native_decoded, 1);
    assert_eq!(after_first.program_extracted, 1);
    assert!(after_first.glyphs >= 1);
    let first_frame = first.surface().expect("first frame").pixels().to_vec();

    let mut second =
        NativeMenuRenderer::with_icon_cache(NativeIconCache::from_shared(Arc::clone(&shared)));
    let second_state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    second
        .render(&second_state, 96)
        .expect("warm shared-cache render");
    assert_eq!(
        shared.stats(),
        after_first,
        "a warm open must not re-decode, re-extract, or re-rasterize any artifact"
    );
    assert_eq!(
        second.surface().expect("second frame").pixels(),
        first_frame.as_slice(),
        "artifacts served from the shared cache must render identically"
    );

    // Independent cache handles backed by the same store return the exact same allocations.
    let tint = Color::rgb(240, 240, 240);
    let mut handle_a = NativeIconCache::from_shared(Arc::clone(&shared));
    let mut handle_b = NativeIconCache::from_shared(Arc::clone(&shared));
    let native_ref = MenuIconRef {
        native: Some(probe_native_icon()),
        ..Default::default()
    };
    let native_a = handle_a
        .resolve(&native_ref, None, 16, tint)
        .expect("native resolve a");
    let native_b = handle_b
        .resolve(&native_ref, None, 16, tint)
        .expect("native resolve b");
    assert!(
        Arc::ptr_eq(&native_a, &native_b),
        "native icons must be shared, not re-decoded"
    );
    let glyph_a = handle_a.glyph(SemanticGlyph::Copy, 16, tint);
    let glyph_b = handle_b.glyph(SemanticGlyph::Copy, 16, tint);
    assert!(
        Arc::ptr_eq(&glyph_a, &glyph_b),
        "glyphs must be shared, not re-rasterized"
    );
    let program_ref = MenuIconRef {
        launch_program: Some("notepad.exe".into()),
        ..Default::default()
    };
    let program_a = handle_a.resolve(&program_ref, None, 16, tint);
    let program_b = handle_b.resolve(&program_ref, None, 16, tint);
    assert_eq!(program_a.is_some(), program_b.is_some());
    if let (Some(program_a), Some(program_b)) = (program_a, program_b) {
        assert!(
            Arc::ptr_eq(&program_a, &program_b),
            "program icons must be shared, not re-extracted"
        );
    }
}

#[test]
fn shared_icon_cache_enforces_entry_and_byte_caps() {
    let shared = Arc::new(SharedIconCache::new());
    let mut cache = NativeIconCache::from_shared(Arc::clone(&shared));
    let tint = Color::rgb(220, 220, 220);

    for index in 0..(SHARED_GLYPH_CAP + 24) {
        let glyph = PROBE_GLYPHS[index % PROBE_GLYPHS.len()];
        let color = Color::rgb(index as u8, 0x40, 0xC0);
        cache.glyph(glyph, 16, color);
    }
    let stats = shared.stats();
    assert_eq!(
        stats.glyphs, SHARED_GLYPH_CAP,
        "glyph entries must stop at the cap"
    );
    assert!(stats.bytes <= SHARED_ICON_CACHE_MAX_BYTES);

    for index in 0..(SHARED_NATIVE_DECODED_CAP + 16) {
        let rgba = [index as u8, 0x10, 0x20, 0xFF].repeat(4);
        let native = MenuIconData::from_rgba(2, 2, &rgba).expect("2x2 probe icon");
        cache.resolve(
            &MenuIconRef {
                native: Some(native),
                ..Default::default()
            },
            None,
            16,
            tint,
        );
    }
    assert_eq!(
        shared.stats().native_decoded,
        SHARED_NATIVE_DECODED_CAP,
        "native icon entries must stop at the cap"
    );

    for index in 0..(SHARED_PROGRAM_EXTRACTED_CAP + 8) {
        // Extensionless, non-existent names fail lookup before Shell extraction, so the
        // bucket holds deterministic zero-byte negative entries and the entry cap binds.
        let program = format!("arem-shared-cache-probe-{index}");
        cache.resolve(
            &MenuIconRef {
                launch_program: Some(program),
                ..Default::default()
            },
            None,
            16,
            tint,
        );
    }
    let stats = shared.stats();
    assert_eq!(
        stats.program_extracted, SHARED_PROGRAM_EXTRACTED_CAP,
        "program icon entries must stop at the cap"
    );
    assert!(stats.bytes <= SHARED_ICON_CACHE_MAX_BYTES);

    // 64x64 icons are 16 KiB each, so the byte budget must evict below the entry cap.
    for index in 0..40u8 {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        rgba[0] = index;
        rgba[1] = index.wrapping_add(1);
        let native = MenuIconData::from_rgba(64, 64, &rgba).expect("64x64 probe icon");
        cache.resolve(
            &MenuIconRef {
                native: Some(native),
                ..Default::default()
            },
            None,
            32,
            tint,
        );
    }
    let stats = shared.stats();
    assert!(
        stats.bytes <= SHARED_ICON_CACHE_MAX_BYTES,
        "retained payload must stay inside the cache budget, got {} bytes",
        stats.bytes
    );
    assert!(
        stats.native_decoded <= SHARED_NATIVE_DECODED_BYTES.div_ceil(64 * 64 * 4),
        "byte budget must bound large native icons, got {} entries",
        stats.native_decoded
    );
}

#[test]
fn shared_icon_cache_is_thread_safe_and_bounded_under_contention() {
    let shared = Arc::new(SharedIconCache::new());
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let mut cache = NativeIconCache::from_shared(shared);
                let tint = Color::rgb(200, 200, 200);
                for index in 0..(SHARED_GLYPH_CAP + 16) {
                    let glyph = PROBE_GLYPHS[index % PROBE_GLYPHS.len()];
                    cache.glyph(glyph, 8 + (index / PROBE_GLYPHS.len()) as u32, tint);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("shared icon cache worker");
    }
    let stats = shared.stats();
    assert!(stats.glyphs <= SHARED_GLYPH_CAP);
    assert!(stats.bytes <= SHARED_ICON_CACHE_MAX_BYTES);
}

#[test]
fn process_shared_icon_cache_is_a_singleton() {
    let first = shared_icon_cache();
    let second = shared_icon_cache();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(
        first.stats().entries()
            <= SHARED_NATIVE_DECODED_CAP
                + SHARED_PROGRAM_EXTRACTED_CAP
                + SHARED_GLYPH_CAP
                + SHARED_ICON_PACK_CAP
    );
}

#[test]
fn renderer_local_icon_caches_stay_isolated() {
    let mut first = NativeIconCache::new();
    let second = NativeIconCache::new();
    first.glyph(SemanticGlyph::Check, 16, Color::rgb(12, 34, 56));
    assert_eq!(first.stats().entries(), 1);
    assert_eq!(
        second.stats().entries(),
        0,
        "renderer-local caches must not share state"
    );
}

#[test]
fn mouse_leave_stops_hover_and_edge_timers_without_killing_watch_timer() {
    let (edge_active, hover_active, watch_active) =
        NativePopupWindow::simulate_mouse_leave_preserves_watch_timer();
    assert!(!edge_active, "WM_MOUSELEAVE must stop edge scroll timer");
    assert!(!hover_active, "WM_MOUSELEAVE must stop hover expand timer");
    assert!(
        watch_active,
        "WM_MOUSELEAVE must keep WATCH_TIMER_ID running for outside clicks and unfocused Escape"
    );
}

#[test]
fn transient_focus_loss_during_open_grace_does_not_dismiss_popup() {
    let (dismissed_before_show, dismissed_in_grace, dismissed_after_grace) =
        NativePopupWindow::simulate_focus_loss_grace();
    assert!(
        !dismissed_before_show,
        "synchronous WM_KILLFOCUS during ShowWindow must not dismiss"
    );
    assert!(
        !dismissed_in_grace,
        "transient WA_INACTIVE bounce within 80ms of opening must not flash-dismiss"
    );
    assert!(
        dismissed_after_grace,
        "WA_INACTIVE after the open grace window must dismiss normally"
    );
}

// ---------------------------------------------------------------------------------------------
// P2-02: safe multi-source icon resolution, original-icon recovery, and zero black boxes.
// ---------------------------------------------------------------------------------------------

/// 16x16 mostly transparent Explorer-style bitmap with one opaque colored 8x8 block.
fn transparent_colored_native_icon() -> MenuIconData {
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 4..12 {
        for x in 4..12 {
            let idx = (y * 16 + x) * 4;
            rgba[idx] = 0x30;
            rgba[idx + 1] = 0xB0;
            rgba[idx + 2] = 0xFF;
            rgba[idx + 3] = 0xFF;
        }
    }
    MenuIconData::from_rgba(16, 16, &rgba).expect("valid colored native icon")
}

/// Device-pixel icon slot `(x, y, size)` painted for visible row `row` at `dpi`.
fn icon_slot_region(
    state: &NativeMenuState,
    palette: &NativeMenuPalette,
    dpi: u32,
    row: usize,
) -> (i32, i32, i32) {
    let layout = state.layout();
    let items = state.visible_items();
    let scale = dpi_scale(dpi);
    let advance = layout.row_advance(&items[row]);
    let top_logical = layout.content_rect.y + layout.item_y(items, row);
    let top = (top_logical * scale).round() as i32;
    let bottom = ((top_logical + advance) * scale).round() as i32;
    let icon_px = scale_px(palette.icon_size, dpi).max(12);
    let icon_x = (layout.content_rect.x * scale).round() as i32 + scale_px(8.0, dpi);
    let icon_y = top + ((bottom - top) - icon_px) / 2;
    (icon_x, icon_y, icon_px)
}

/// Every sampled RGB color inside the icon slot of visible row `row`.
fn icon_slot_colors(
    surface: &OffscreenSurface,
    state: &NativeMenuState,
    palette: &NativeMenuPalette,
    dpi: u32,
    row: usize,
) -> Vec<Color> {
    let (x, y, size) = icon_slot_region(state, palette, dpi, row);
    let mut colors = Vec::with_capacity((size * size) as usize);
    for py in y..y + size {
        for px in x..x + size {
            colors.push(
                surface
                    .pixel_rgb(px, py)
                    .unwrap_or_else(|| panic!("icon slot pixel ({px}, {py}) outside surface")),
            );
        }
    }
    colors
}

fn assert_zero_opaque_black_box(colors: &[Color], context: &str) {
    let black = colors
        .iter()
        .filter(|color| color.r == 0 && color.g == 0 && color.b == 0)
        .count();
    assert_eq!(
        black, 0,
        "{context}: icon slot must never contain an opaque black (0, 0, 0) box"
    );
}

#[test]
fn missing_custom_icon_file_recovers_original_native_pixels_without_black_box() {
    let mut actions = Vec::new();
    let view = MenuView {
        quick_actions: Vec::new(),
        items: vec![synthetic_action(
            "custom-missing",
            "Custom Missing Icon",
            true,
            false,
            MenuIconRef {
                // Missing custom file path plus the original captured Explorer bitmap.
                key: Some(r"C:\nonexistent\missing_icon.ico".into()),
                native: Some(transparent_colored_native_icon()),
                launch_program: None,
            },
            &mut actions,
        )],
        search_enabled: false,
        actions,
    };
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let palette = NativeMenuPalette::from_theme(&theme);
    assert!(palette.is_dark, "requires a dark surface");
    let state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    let mut renderer = NativeMenuRenderer::new();
    let surface = renderer.render(&state, 96).expect("render dark frame");

    let colors = icon_slot_colors(surface, &state, &palette, 96, 0);
    let expected = Color::rgb(0x30, 0xB0, 0xFF);
    let recovered = colors.iter().filter(|color| **color == expected).count();
    assert_eq!(
        recovered, 64,
        "the original 8x8 colored Explorer icon block must be recovered from `native`"
    );
    assert!(
        colors.iter().any(|color| *color != palette.background),
        "the icon slot must show visible recovered pixels, not just background"
    );
    assert_zero_opaque_black_box(&colors, "missing .ico with native fallback");

    // Provenance is deterministic: a broken custom file falls back to the original bitmap.
    let icon = MenuIconRef {
        key: Some(r"C:\nonexistent\missing_icon.ico".into()),
        native: Some(transparent_colored_native_icon()),
        launch_program: None,
    };
    assert_eq!(
        classify_native_icon_resolution(&icon, false),
        (IconSourceKind::Native, true)
    );
    assert_eq!(
        classify_native_icon_resolution(&icon, true),
        (IconSourceKind::CustomFile, false)
    );

    // The renderer-facing cache resolves the same icon to the native bitmap pixels.
    let mut cache = NativeIconCache::new();
    let decoded = cache
        .resolve(&icon, None, 16, palette.foreground)
        .expect("native fallback decoded");
    assert_eq!((decoded.width, decoded.height), (16, 16));
    let pixel = (8 * 16 + 8) * 4;
    let pixel_rgba = &decoded.rgba[pixel..pixel + 4];
    assert_eq!(pixel_rgba, &[0x30, 0xB0, 0xFF, 0xFF]);
}

#[test]
fn missing_custom_icon_file_without_native_renders_exact_background_without_black_box() {
    let mut actions = Vec::new();
    let view = MenuView {
        quick_actions: Vec::new(),
        items: vec![synthetic_action(
            "broken-png",
            "Broken Png Icon",
            true,
            false,
            MenuIconRef {
                key: Some(r"C:\nonexistent\broken.png".into()),
                native: None,
                launch_program: None,
            },
            &mut actions,
        )],
        search_enabled: false,
        actions,
    };
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let palette = NativeMenuPalette::from_theme(&theme);
    let state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    let mut renderer = NativeMenuRenderer::new();
    let surface = renderer.render(&state, 96).expect("render dark frame");

    let colors = icon_slot_colors(surface, &state, &palette, 96, 0);
    let expected_background = expected_fill_rgb(&palette);
    for color in &colors {
        assert_eq!(
            *color, expected_background,
            "a missing custom icon without a native fallback must leave a clean transparent slot"
        );
    }
    assert_zero_opaque_black_box(&colors, "missing .png without native fallback");

    // No semantic glyph is invented for a file path key, and no program fallback exists.
    let icon = MenuIconRef {
        key: Some(r"C:\nonexistent\broken.png".into()),
        native: None,
        launch_program: None,
    };
    assert_eq!(
        classify_native_icon_resolution(&icon, false),
        (IconSourceKind::None, false)
    );
    let mut cache = NativeIconCache::new();
    let broken_resolution = cache.resolve(&icon, None, 16, palette.foreground);
    assert!(broken_resolution.is_none());

    // A launch-program hint still recovers a usable executable icon after a broken custom file.
    let with_program = MenuIconRef {
        key: Some(r"C:\nonexistent\broken.png".into()),
        native: None,
        launch_program: Some("notepad.exe".into()),
    };
    assert_eq!(
        classify_native_icon_resolution(&with_program, false),
        (IconSourceKind::AppInferred, true)
    );
}

#[test]
fn decoded_rgba_rejects_zero_sized_mismatched_and_oversized_bitmaps() {
    let zero_sized = MenuIconData {
        width: 0,
        height: 0,
        rgba_base64: Arc::from(""),
    };
    assert!(DecodedRgba::from_menu_icon(&zero_sized).is_none());

    // Valid header dimensions with a truncated payload must never reach the compositor.
    let mismatched = MenuIconData {
        width: 4,
        height: 4,
        rgba_base64: Arc::from("AAAA"),
    };
    assert!(DecodedRgba::from_menu_icon(&mismatched).is_none());

    let oversized = MenuIconData {
        width: MAX_DECODED_ICON_DIMENSION + 1,
        height: 1,
        rgba_base64: Arc::from(""),
    };
    assert!(DecodedRgba::from_menu_icon(&oversized).is_none());

    // A validated transparent bitmap still decodes: transparency is a legitimate clean slot.
    let pixels = [0u8; 16 * 16 * 4];
    let transparent = MenuIconData::from_rgba(16, 16, &pixels).expect("transparent");
    let decoded = DecodedRgba::from_menu_icon(&transparent).expect("valid transparent decode");
    assert_eq!((decoded.width, decoded.height), (16, 16));
    assert!(decoded.rgba.iter().all(|byte| *byte == 0));

    // The bounded custom-file check rejects empty, missing, and directory paths without extraction.
    assert!(!custom_icon_file_is_usable(""));
    assert!(!custom_icon_file_is_usable("   "));
    assert!(!custom_icon_file_is_usable(r"C:\nope.ico"));
    assert!(!custom_icon_file_is_usable(r"C:\Windows"));
}

// ---------------------------------------------------------------------------------------------
// P2-06: configurable hover expand delay, keyboard immediacy, density, and high contrast.
// ---------------------------------------------------------------------------------------------

#[test]
fn keyboard_right_expands_deferred_submenu_immediately_despite_long_hover_delay() {
    let view = synthetic_deferred_view(2);
    let (configured, expanded, timer_active) =
        NativePopupWindow::simulate_keyboard_expand_with_hover_delay(view.clone(), Some(500));
    assert_eq!(configured, 500, "500ms hover delay is preserved");
    assert!(
        expanded,
        "MenuKey::Right must return StateOutcome::RequestExpand on the spot"
    );
    assert!(
        !timer_active,
        "keyboard expansion must never arm the mouse hover timer"
    );

    // The identical transition completes synchronously (0 ms) with no timer or sleep involved.
    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    let mut state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    state.set_selection(Some(ActiveSelection::Item(0)));
    let started = std::time::Instant::now();
    let outcome = state.on_key(MenuKey::Right);
    assert!(
        matches!(outcome, StateOutcome::RequestExpand(_)),
        "keyboard Right must expand the deferred submenu immediately"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(50),
        "keyboard expansion must not wait for the configured mouse hover delay"
    );
    assert!(state.pending_expand().is_some());

    // Enter follows the same immediate path.
    let mut enter_state =
        NativeMenuState::new(synthetic_deferred_view(2), palette, Some((1280.0, 720.0)));
    enter_state.set_selection(Some(ActiveSelection::Item(0)));
    assert!(matches!(
        enter_state.on_key(MenuKey::Enter),
        StateOutcome::RequestExpand(_)
    ));
}

#[test]
fn hover_expand_delay_clamps_and_defers_until_move_away_or_leave_cancels_it() {
    assert_eq!(clamp_hover_expand_delay(None), HOVER_EXPAND_DELAY_MS);
    assert_eq!(HOVER_EXPAND_DELAY_MS, 150);
    assert_eq!(clamp_hover_expand_delay(Some(0)), 0);
    assert_eq!(clamp_hover_expand_delay(Some(1)), 1);
    assert_eq!(clamp_hover_expand_delay(Some(500)), 500);
    assert_eq!(clamp_hover_expand_delay(Some(601)), 600);
    assert_eq!(clamp_hover_expand_delay(Some(u32::MAX)), 600);
    for (requested, expected) in [
        (None, 150),
        (Some(0), 0),
        (Some(500), 500),
        (Some(900), 600),
    ] {
        assert_eq!(
            NativePopupWindow::configured_hover_expand_delay(requested),
            expected,
            "hover_expand_delay_ms {requested:?} must clamp to {expected}"
        );
    }

    let hover_view = deferred_and_plain_view();
    let simulated =
        NativePopupWindow::simulate_hover_expand_deferral(hover_view.clone(), Some(500));
    assert_eq!(simulated.configured_delay_ms, 500);
    assert_eq!(
        simulated.target_after_hover,
        Some(0),
        "hovering a deferred row must record the hover target"
    );
    assert!(
        simulated.timer_active_after_hover,
        "a positive hover delay must arm HOVER_EXPAND_TIMER_ID"
    );
    assert!(
        !simulated.pending_after_hover,
        "a positive hover delay must NOT expand the submenu immediately"
    );
    assert_eq!(
        simulated.target_after_move_away, None,
        "hovering a non-deferred row must clear the deferred hover target"
    );
    assert!(
        !simulated.timer_active_after_move_away,
        "moving the cursor off the deferred row must kill the pending hover timer"
    );
    assert!(
        !simulated.pending_after_move_away,
        "a deferred hover must not have expanded before the timer fired"
    );
    assert!(
        !simulated.timer_active_after_leave,
        "WM_MOUSELEAVE must kill the pending hover timer"
    );
    assert_eq!(
        simulated.target_after_leave, None,
        "WM_MOUSELEAVE must clear the hover target"
    );
    assert!(!simulated.pending_after_leave);

    // A zero delay expands immediately on hover (no Win32 10ms timer floor) and both moving away
    // and WM_MOUSELEAVE cancel the in-flight expansion cleanly.
    let immediate = NativePopupWindow::simulate_hover_expand_deferral(hover_view, Some(0));
    assert_eq!(immediate.configured_delay_ms, 0);
    assert!(!immediate.timer_active_after_hover);
    assert!(
        immediate.pending_after_hover,
        "delay = 0 must expand synchronously on hover"
    );
    assert!(
        immediate.cancelled_on_move_away,
        "moving away must cancel an in-flight immediate hover expansion"
    );
    assert!(!immediate.pending_after_move_away);
    assert!(
        immediate.cancelled_on_leave,
        "WM_MOUSELEAVE must cancel an in-flight immediate hover expansion"
    );
    assert!(!immediate.pending_after_leave);
    assert!(!immediate.timer_active_after_leave);
}

fn density_palette(item_height: f32, row_gap: f32) -> NativeMenuPalette {
    let mut palette =
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    palette.item_height = item_height;
    palette.row_gap = row_gap;
    palette
}

/// Deferred submenu followed by a plain action row (a non-deferred hover target).
fn deferred_and_plain_view() -> MenuView {
    let mut actions = Vec::new();
    let action = synthetic_action(
        "plain-row",
        "Plain Row",
        true,
        false,
        MenuIconRef::default(),
        &mut actions,
    );
    MenuView {
        quick_actions: Vec::new(),
        items: vec![
            MenuViewItem::SubMenu(MenuSubMenuRow {
                id: "deferred-row".into(),
                title: "Deferred Row".into(),
                icon: MenuIconRef {
                    key: Some("folder".into()),
                    ..Default::default()
                },
                enabled: true,
                deferred_index: Some(0),
                children: Vec::new(),
            }),
            action,
        ],
        search_enabled: false,
        actions,
    }
}

#[test]
fn compact_density_row_gap_shrinks_height_monotonically_without_overlapping_rows() {
    let view = synthetic_rows_view(10, None);
    let variants = [
        ("compact", density_palette(28.0, 1.0)),
        ("standard", density_palette(32.0, 2.0)),
        ("comfortable", density_palette(36.0, 4.0)),
    ];
    let mut heights = Vec::new();
    for (label, palette) in variants {
        let state = NativeMenuState::new(view.clone(), palette, Some((1280.0, 720.0)));
        let layout = state.layout();
        assert_eq!(layout.row, palette.item_height, "{label}: row height");
        assert_eq!(layout.row_gap, palette.row_gap, "{label}: row gap");
        heights.push((label, layout.size.1));

        let bounds = layout.row_device_bounds(
            state.visible_items(),
            0..state.visible_items().len(),
            layout.content_rect.y,
            0.0,
            96,
        );
        assert_eq!(bounds.len(), view.items.len());
        for pair in bounds.windows(2) {
            assert_eq!(
                pair[0].2, pair[1].1,
                "{label}: adjacent rows must stay contiguous with zero overlap and zero dead band"
            );
        }
        for &(index, top, bottom) in &bounds {
            assert!(bottom > top, "{label}: row {index} collapsed");
            // Hit-testing owns the full advance, including the gap band below each row.
            for sample in [
                top as f32 + 0.5,
                (top + bottom) as f32 * 0.5,
                bottom as f32 - 0.5,
            ] {
                assert_eq!(
                    state.hit_test(40.0, sample),
                    HitTarget::Item(index),
                    "{label}: hit-testing must match the painted advance of row {index}"
                );
            }
        }
        let last_bottom = bounds.last().map(|bound| bound.2).unwrap_or_default();
        assert!(
            last_bottom <= layout.content_rect.bottom().round() as i32,
            "{label}: content rows must stay inside the content rect"
        );
    }
    assert!(
        heights[0].1 < heights[1].1 && heights[1].1 < heights[2].1,
        "layout height must shrink monotonically from comfortable -> standard -> compact: {heights:?}"
    );
    assert!(
        heights[2].1 - heights[0].1 >= 30.0,
        "compact rows must be meaningfully tighter than comfortable rows: {heights:?}"
    );
}

#[test]
fn high_contrast_enforces_readable_minimum_metrics_and_keeps_crisp_palette() {
    let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let crisp = NativeMenuPalette::resolve(&theme, Some(true));
    assert!(crisp.high_contrast);

    // Compact density + zero row spacing must never crush high-contrast rows.
    let mut crushed = crisp;
    NativePaletteOverrides {
        item_height: Some(20.0),
        row_gap: Some(0.0),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut crushed);
    assert!(
        crushed.item_height >= HIGH_CONTRAST_MIN_ITEM_HEIGHT,
        "high contrast must keep item_height >= 28, got {}",
        crushed.item_height
    );
    assert!(
        crushed.row_gap >= HIGH_CONTRAST_MIN_ROW_GAP,
        "high contrast must keep row_gap >= 2, got {}",
        crushed.row_gap
    );
    // Colors, the high-contrast flag, and the 2px border weight are never weakened.
    assert!(crushed.high_contrast);
    assert_eq!(crushed.background, crisp.background);
    assert_eq!(crushed.foreground, crisp.foreground);
    assert_eq!(crushed.border, crisp.border);
    assert_eq!(crushed.selection, crisp.selection);
    assert_eq!(crushed.muted, crisp.muted);

    // Non-high-contrast overrides still clamp row_gap into 0.0..=8.0.
    let mut dark = NativeMenuPalette::from_theme(&theme);
    NativePaletteOverrides {
        row_gap: Some(99.0),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut dark);
    assert_eq!(dark.row_gap, MAX_ROW_GAP);
    NativePaletteOverrides {
        row_gap: Some(-4.0),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut dark);
    assert_eq!(dark.row_gap, MIN_ROW_GAP);
    NativePaletteOverrides {
        row_gap: Some(f32::NAN),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut dark);
    assert_eq!(dark.row_gap, MIN_ROW_GAP);

    // The rendered high-contrast frame keeps its crisp 2px border and readable rows.
    let high_contrast_view = synthetic_rows_view(4, None);
    let state = NativeMenuState::new(high_contrast_view, crushed, Some((1280.0, 720.0)));
    assert!(state.layout().row >= HIGH_CONTRAST_MIN_ITEM_HEIGHT);
    assert!(state.layout().row_gap >= HIGH_CONTRAST_MIN_ROW_GAP);
    let mut renderer = NativeMenuRenderer::new();
    let surface = renderer.render(&state, 96).expect("render high contrast");
    assert_eq!(surface.pixel_rgb(0, 0), Some(crisp.border));
    assert_eq!(
        surface.pixel_rgb(1, 0),
        Some(crisp.border),
        "high contrast must keep its 2px border"
    );
    assert_eq!(
        surface.pixel_rgb(1, 1),
        Some(crisp.border),
        "high contrast border thickness is 2 device pixels"
    );
    assert_ne!(
        surface.pixel_rgb(2, 2),
        Some(crisp.border),
        "the 2px border must not swallow the menu interior"
    );
}

#[test]
fn icon_pack_overrides_semantic_glyphs_in_root_submenu_and_quick_slots() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "arem-native-render-pack-{}-{unique}",
        std::process::id()
    ));
    let pack_dir = root.join("Ocean");
    std::fs::create_dir_all(&pack_dir).expect("create temporary icon pack");
    let svg = |color: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="{color}"/></svg>"#
        )
        .into_bytes()
    };
    std::fs::write(pack_dir.join("copy.light.svg"), svg("#FF0000")).expect("light copy svg");
    std::fs::write(pack_dir.join("copy.dark.svg"), svg("#0000FF")).expect("dark copy svg");
    std::fs::write(pack_dir.join("folder.svg"), svg("#00FF00")).expect("folder svg");

    let mut actions = Vec::new();
    let row = synthetic_action(
        "copy-as-path",
        "Copy as path",
        true,
        false,
        MenuIconRef {
            key: Some("CopyAsPath".into()),
            native: Some(transparent_colored_native_icon()),
            ..Default::default()
        },
        &mut actions,
    );
    let child = synthetic_action(
        "child-copy",
        "Child",
        true,
        false,
        MenuIconRef {
            key: Some("copy".into()),
            ..Default::default()
        },
        &mut actions,
    );
    let submenu = MenuViewItem::SubMenu(MenuSubMenuRow {
        id: "more".into(),
        title: "More".into(),
        icon: MenuIconRef {
            key: Some("folder".into()),
            ..Default::default()
        },
        enabled: true,
        deferred_index: None,
        children: vec![child],
    });
    let view = MenuView {
        quick_actions: vec![MenuQuickButton {
            id: "quick-copy".into(),
            title: "Copy".into(),
            icon: MenuIconRef {
                key: Some("copy".into()),
                ..Default::default()
            },
            enabled: true,
            command: Some(MenuCommandRef::Native {
                command_id: 1,
                verb: Some("copy".into()),
            }),
            binding_index: None,
        }],
        items: vec![row, submenu],
        search_enabled: false,
        actions,
    };
    let palette =
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::LightFluent));
    let state = NativeMenuState::new(view, palette, Some((1280.0, 720.0)));
    let red = Some(Color::rgb(255, 0, 0));
    let blue = Some(Color::rgb(0, 0, 255));
    let green = Some(Color::rgb(0, 255, 0));
    let sample = |renderer: &mut NativeMenuRenderer| {
        let surface = renderer.render(&state, 96).expect("render offscreen frame");
        let (x, y, size) = icon_slot_region(&state, &palette, 96, 0);
        let root_center = surface.pixel_rgb(x + size / 2, y + size / 2);
        let (x, y, size) = icon_slot_region(&state, &palette, 96, 1);
        let submenu_center = surface.pixel_rgb(x + size / 2, y + size / 2);
        let scale = dpi_scale(96);
        let qrect = state
            .layout()
            .quick_button_rect(0, 1)
            .expect("quick action rect");
        let left = (qrect.x * scale).round() as i32;
        let top = (qrect.y * scale).round() as i32;
        let right = (qrect.right() * scale).round() as i32;
        let bottom = (qrect.bottom() * scale).round() as i32;
        let icon_px = scale_px(palette.icon_size, 96).max(12);
        let quick_center = surface.pixel_rgb(
            left + ((right - left) - icon_px) / 2 + icon_px / 2,
            top + ((bottom - top) - icon_px) / 2 + icon_px / 2,
        );
        (root_center, submenu_center, quick_center)
    };

    let mut renderer = NativeMenuRenderer::new();
    let (root_center, submenu_center, quick_center) = sample(&mut renderer);
    assert_ne!(root_center, red);
    assert_ne!(submenu_center, green);
    assert_ne!(quick_center, red);

    renderer.set_icon_pack_at(&root, NativeIconPack::new("Ocean", false, 16));
    let (root_center, submenu_center, quick_center) = sample(&mut renderer);
    assert_eq!(root_center, red, "CopyAsPath alias uses copy.light.svg");
    assert_eq!(submenu_center, green, "submenu uses shared folder.svg");
    assert_eq!(quick_center, red, "quick action uses copy.light.svg");

    renderer.set_icon_pack_at(&root, NativeIconPack::new("Ocean", true, 16));
    let (root_center, submenu_center, quick_center) = sample(&mut renderer);
    assert_eq!(root_center, blue, "dark variant copy");
    assert_eq!(
        submenu_center, green,
        "shared folder unchanged in dark mode"
    );
    assert_eq!(quick_center, blue, "dark variant quick action copy");

    renderer.set_icon_pack(NativeIconPack::default());
    let (root_center, submenu_center, quick_center) = sample(&mut renderer);
    assert_ne!(
        root_center, blue,
        "clearing the pack restores fallback icons"
    );
    assert_ne!(submenu_center, green);
    assert_ne!(quick_center, blue);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unc_launch_program_and_custom_icon_lookups_skip_without_network_io() {
    let mut cache = NativeIconCache::new();
    let tint = Color::rgb(200, 200, 200);
    let start = std::time::Instant::now();
    assert!(
        cache
            .resolve(
                &MenuIconRef {
                    launch_program: Some(r"\\server\share\app.exe".into()),
                    ..Default::default()
                },
                None,
                16,
                tint,
            )
            .is_none()
    );
    assert!(
        cache
            .resolve(
                &MenuIconRef {
                    key: Some(r"\\server\share\tool.exe".into()),
                    ..Default::default()
                },
                None,
                16,
                tint,
            )
            .is_none()
    );
    assert!(
        cache
            .resolve(
                &MenuIconRef {
                    key: Some("copy".into()),
                    launch_program: Some(r"\\server\share\app.cmd".into()),
                    ..Default::default()
                },
                None,
                16,
                tint,
            )
            .is_some(),
        "UNC launch extraction is skipped and the semantic glyph still renders"
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(1),
        "UNC lookups must reject lexically without touching SMB"
    );
    assert!(!custom_icon_file_is_usable(r"\\server\share\icon.ico"));
    assert!(!custom_icon_file_is_usable("//server/share/icon.ico"));
    assert!(!custom_icon_file_is_usable(
        r"\\?\UNC\server\share\icon.ico"
    ));
}

#[test]
fn native_appearance_uses_the_studio_opacity_shadow_and_corner_overrides() {
    let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    theme.background = "#202020".into();
    let mut palette = NativeMenuPalette::from_theme(&theme);
    for (radius, expected) in [(0., 0), (4., 4), (8., 8), (24., 8)] {
        NativePaletteOverrides {
            opacity: Some(1.),
            shadow: Some(false),
            corner_radius: Some(radius),
            ..Default::default()
        }
        .apply(&mut palette);
        let appearance = palette.popup_appearance();
        assert_eq!(appearance.corner_radius, expected);
        assert_eq!(appearance.backdrop, BackdropStyle::Solid);
        assert!(!appearance.shadow && !palette.is_translucent());
    }
}

fn translucent_probe_palettes() -> Vec<(&'static str, NativeMenuPalette)> {
    let mut palettes = Vec::new();

    let acrylic = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    assert_eq!(acrylic.backdrop, BackdropStyle::Acrylic);
    assert_eq!(acrylic.popup_appearance().backdrop, BackdropStyle::Acrylic);
    palettes.push(("acrylic", acrylic));

    let mica = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::LightFluent));
    assert_eq!(mica.backdrop, BackdropStyle::Mica);
    assert_eq!(mica.popup_appearance().backdrop, BackdropStyle::Mica);
    palettes.push(("mica", mica));

    let mut transparent_theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    transparent_theme.backdrop = BackdropStyle::Transparent;
    let transparent = NativeMenuPalette::from_theme(&transparent_theme);
    assert_eq!(transparent.backdrop, BackdropStyle::Transparent);
    assert_eq!(
        transparent.popup_appearance().backdrop,
        BackdropStyle::Transparent
    );
    palettes.push(("transparent", transparent));

    let mut alpha_theme = ThemeConfig::from_preset(ThemePreset::NilesoftDark);
    alpha_theme.background = "#20202080".into();
    let alpha = NativeMenuPalette::from_theme(&alpha_theme);
    assert_eq!(alpha.background.a, 0x80);
    assert_eq!(alpha.surface_alpha(), 0x80);
    assert_eq!(
        alpha.popup_appearance().backdrop,
        BackdropStyle::Transparent,
        "a translucent Solid background uses DWM frame alpha without blur"
    );
    palettes.push(("rgba-background", alpha));

    let mut opacity =
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::NilesoftDark));
    NativePaletteOverrides {
        opacity: Some(0.72),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut opacity);
    assert_eq!(opacity.surface_alpha(), 184);
    assert_eq!(
        opacity.popup_appearance().backdrop,
        BackdropStyle::Transparent
    );
    palettes.push(("opacity-0.72-solid", opacity));

    let mut acrylic_opacity =
        NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    NativePaletteOverrides {
        opacity: Some(0.72),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut acrylic_opacity);
    assert_eq!(acrylic_opacity.surface_alpha(), 184);
    palettes.push(("opacity-0.72-acrylic", acrylic_opacity));

    palettes
}

#[test]
fn translucent_surfaces_keep_premultiplied_alpha_across_materials_text_and_icons() {
    let view = synthetic_rows_view(4, None);
    let mut renderer = NativeMenuRenderer::new();

    for (label, palette) in translucent_probe_palettes() {
        assert!(
            palette.is_translucent(),
            "{label}: expected translucent path"
        );
        let expected_alpha = palette.surface_alpha();
        assert!(
            expected_alpha > 0 && expected_alpha < 255,
            "{label}: expected translucent surface alpha, got {expected_alpha}"
        );
        assert_eq!(palette.fill_color().a, expected_alpha, "{label}");

        let mut state = NativeMenuState::new(view.clone(), palette, Some((1280.0, 720.0)));
        let _ = state.start_search();
        state.set_selection(Some(ActiveSelection::Item(1)));
        let surface = renderer
            .render(&state, 96)
            .expect("render translucent frame");
        let pixels = surface.pixels();
        assert_valid_premultiplied_bgra(pixels, label);

        let stride = surface.width() as usize;
        let layout = state.layout();
        let sample_x = surface.width() - 14;
        let row2_y = (layout.content_rect.y + layout.row * 2.5).round() as i32;
        let bg_idx = (row2_y as usize * stride + sample_x as usize) * 4;
        assert_eq!(
            pixels[bg_idx + 3],
            expected_alpha,
            "{label}: unselected background alpha"
        );
        let mut bg = [0u8; 4];
        bg.copy_from_slice(&pixels[bg_idx..bg_idx + 4]);
        let expected_bg = palette.fill_color().to_premultiplied_bgra();
        assert_eq!(
            bg, expected_bg,
            "{label}: background fill must be premultiplied"
        );

        // Row 0 is unselected: text pixels must have alpha strictly greater than background alpha,
        // proving GDI text rasterization never wiped destination alpha bytes.
        let (icon_x, icon_y, icon_px) = icon_slot_region(&state, &palette, 96, 0);
        let bounds =
            layout.row_device_bounds(state.visible_items(), 0..1, layout.content_rect.y, 0.0, 96);
        let (_, top, bottom) = bounds[0];
        let mut text_pixels_above_bg = 0usize;
        for y in top..bottom {
            for x in (icon_x + icon_px + 2)..(surface.width() - 20) {
                let idx = (y as usize * stride + x as usize) * 4;
                if pixels[idx + 3] > expected_alpha {
                    text_pixels_above_bg += 1;
                }
            }
        }
        assert!(
            text_pixels_above_bg > 0,
            "{label}: text pixels must remain more opaque than the translucent background"
        );

        let mut icon_pixels_above_bg = 0usize;
        for y in icon_y..icon_y + icon_px {
            for x in icon_x..icon_x + icon_px {
                let idx = (y as usize * stride + x as usize) * 4;
                if pixels[idx + 3] > expected_alpha {
                    icon_pixels_above_bg += 1;
                }
            }
        }
        assert!(
            icon_pixels_above_bg > 0,
            "{label}: icon pixels must composite above the translucent background alpha"
        );
    }
}

#[test]
fn opaque_solid_and_high_contrast_frames_stay_fully_opaque() {
    let view = synthetic_rows_view(4, None);
    let solid = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::NilesoftDark));
    assert!(!solid.is_translucent());
    assert_eq!(solid.surface_alpha(), 255);
    assert_eq!(solid.popup_appearance().backdrop, BackdropStyle::Solid);

    let high_contrast = NativeMenuPalette::high_contrast();
    assert!(!high_contrast.is_translucent());
    assert_eq!(high_contrast.surface_alpha(), 255);
    assert_eq!(
        high_contrast.popup_appearance().backdrop,
        BackdropStyle::Solid
    );

    let mut hc_theme = ThemeConfig::from_preset(ThemePreset::NilesoftDark);
    hc_theme.backdrop = BackdropStyle::Acrylic;
    hc_theme.background = "#20202080".into();
    let mut forced_hc = NativeMenuPalette::resolve(&hc_theme, Some(true));
    NativePaletteOverrides {
        opacity: Some(0.3),
        ..NativePaletteOverrides::default()
    }
    .apply(&mut forced_hc);
    assert!(forced_hc.high_contrast);
    assert_eq!(forced_hc.background.a, 255);
    assert_eq!(forced_hc.opacity, 1.0);
    assert_eq!(forced_hc.surface_alpha(), 255);
    assert!(!forced_hc.is_translucent());
    assert_eq!(forced_hc.popup_appearance().backdrop, BackdropStyle::Solid);

    let mut renderer = NativeMenuRenderer::new();
    for (label, palette) in [
        ("solid", solid),
        ("high-contrast", high_contrast),
        ("forced-high-contrast", forced_hc),
    ] {
        let mut state = NativeMenuState::new(view.clone(), palette, Some((1280.0, 720.0)));
        let _ = state.start_search();
        state.set_selection(Some(ActiveSelection::Item(1)));
        let surface = renderer.render(&state, 96).expect("render opaque frame");
        assert!(
            surface
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[3] == 255),
            "{label}: opaque fast path must keep alpha 255 on every pixel"
        );
        assert!(
            !renderer.has_translucent_text_cache(),
            "{label}: opaque fast path must not allocate the translucent scratch DIB"
        );
        assert!(
            palette_uses_clear_type_fast_path(&palette),
            "{label}: high contrast and opaque Solid must keep the ClearType fast path"
        );
    }
}

fn palette_uses_clear_type_fast_path(palette: &NativeMenuPalette) -> bool {
    palette.high_contrast
        || (palette.backdrop == BackdropStyle::Solid
            && palette.background.a == 255
            && palette.opacity >= 0.999)
}

#[test]
fn translucent_rendering_leaks_zero_gdi_and_user_objects_across_200_cycles() {
    if !enter_isolated_handle_test(
        "translucent_rendering_leaks_zero_gdi_and_user_objects_across_200_cycles",
    ) {
        return;
    }
    let _handle_guard = HANDLE_STRESS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let view = sample_rich_view();
    let palettes: Vec<NativeMenuPalette> = translucent_probe_palettes()
        .into_iter()
        .map(|(_, p)| p)
        .collect();
    let dpis = [96u32, 120, 144, 192];

    // Warm up GDI/font caches once before sampling process-wide handle counts.
    {
        let mut warm = NativeMenuRenderer::new();
        for (index, palette) in palettes.iter().copied().enumerate() {
            let dpi = dpis[index % dpis.len()];
            let scale = dpi_scale(dpi);
            let mut state = NativeMenuState::new(
                view.clone(),
                palette,
                Some((1920.0 / scale, 1040.0 / scale)),
            );
            let _ = state.start_search();
            warm.render(&state, dpi).expect("warm translucent render");
        }
    }

    let process = unsafe { GetCurrentProcess() };
    let before = (unsafe { GetGuiResources(process, GR_GDIOBJECTS) }, unsafe {
        GetGuiResources(process, GR_USEROBJECTS)
    });
    let mut reused = NativeMenuRenderer::new();
    for index in 0..200usize {
        let palette = palettes[index % palettes.len()];
        let dpi = dpis[index % dpis.len()];
        let scale = dpi_scale(dpi);
        let mut state = NativeMenuState::new(
            view.clone(),
            palette,
            Some((1920.0 / scale, 1040.0 / scale)),
        );
        if index % 3 == 0 {
            let _ = state.on_key(MenuKey::Down);
            let _ = state.start_search();
        } else if index % 3 == 1 {
            let _ = state.push_str("复制");
            let _ = state.set_ime_composition("fuzhi");
        }
        if index % 2 == 0 {
            let surface = reused
                .render(&state, dpi)
                .expect("reused translucent render");
            assert!(surface.width() > 0 && surface.height() > 0);
        } else {
            let mut fresh = NativeMenuRenderer::new();
            let surface = fresh.render(&state, dpi).expect("fresh translucent render");
            assert!(surface.width() > 0 && surface.height() > 0);
        }
    }
    drop(reused);
    let after = (unsafe { GetGuiResources(process, GR_GDIOBJECTS) }, unsafe {
        GetGuiResources(process, GR_USEROBJECTS)
    });
    assert!(
        after.0 <= before.0,
        "GDI handle leak across 200 translucent cycles: before={before:?}, after={after:?}"
    );
    assert!(
        after.1 <= before.1,
        "USER handle leak across 200 translucent cycles: before={before:?}, after={after:?}"
    );
}

#[test]
fn warm_popup_host_reapplies_dwm_appearance_for_each_backdrop_and_opacity() {
    enable_per_monitor_dpi_v2();
    let view = synthetic_rows_view(4, None);
    let solid = ThemeConfig::from_preset(ThemePreset::NilesoftDark);
    let acrylic = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    let mica = ThemeConfig::from_preset(ThemePreset::LightFluent);
    let mut transparent = ThemeConfig::from_preset(ThemePreset::DarkFluent);
    transparent.backdrop = BackdropStyle::Transparent;

    let open = |host: &mut WarmPopupHost,
                theme: &ThemeConfig,
                palette_overrides: NativePaletteOverrides| {
        host.open(WarmOpenRequest {
            view: view.clone(),
            theme: theme.clone(),
            cursor: (-32_000, -32_000),
            options: NativePopupOptions {
                restorer: Box::new(NoopFocusRestorer),
                palette_overrides,
                on_shown: Some(Box::new(|| false)),
                offscreen: true,
                ..NativePopupOptions::default()
            },
            origin_hwnd: 0,
        })
        .expect("warm popup open")
    };

    let opacity_72 = NativePaletteOverrides {
        opacity: Some(0.72),
        ..NativePaletteOverrides::default()
    };
    let cases = [
        (
            &solid,
            NativePaletteOverrides::default(),
            BackdropStyle::Solid,
        ),
        (
            &acrylic,
            NativePaletteOverrides::default(),
            BackdropStyle::Acrylic,
        ),
        (
            &mica,
            NativePaletteOverrides::default(),
            BackdropStyle::Mica,
        ),
        (
            &transparent,
            NativePaletteOverrides::default(),
            BackdropStyle::Transparent,
        ),
        (&solid, opacity_72, BackdropStyle::Transparent),
        (
            &solid,
            NativePaletteOverrides::default(),
            BackdropStyle::Solid,
        ),
    ];
    let mut host = WarmPopupHost::new();
    let mut applications = 0usize;
    for (index, (theme, overrides, expected_backdrop)) in cases.into_iter().enumerate() {
        assert_eq!(
            open(&mut host, theme, overrides),
            NativePopupOutcome::Dismissed
        );
        applications += 1;
        assert_eq!(
            host.last_appearance().map(|appearance| appearance.backdrop),
            Some(expected_backdrop),
            "case {index}: appearance after switching backdrop/opacity"
        );
        assert_eq!(host.appearance_applications(), applications, "case {index}");
    }
    let hwnd = host.hwnd().expect("warm host hwnd");
    // Repeating the unchanged appearance must reuse the HWND without another DWM roundtrip.
    assert_eq!(
        open(&mut host, &solid, NativePaletteOverrides::default()),
        NativePopupOutcome::Dismissed
    );
    assert_eq!(host.hwnd(), Some(hwnd));
    assert_eq!(host.appearance_applications(), applications);
    drop(host);
    assert!(
        !unsafe { IsWindow(Some(hwnd)) }.as_bool(),
        "dropping the warm host destroys its window"
    );
}

#[test]
fn icon_compositing_uses_exact_premultiplied_source_over_on_translucent_destination() {
    let mut src = vec![0u8; 4];
    src.copy_from_slice(&[255, 0, 0, 128]);
    let mut dst = vec![0u8; 4];
    // Premultiplied translucent background: B=20, G=30, R=40, A=120.
    dst.copy_from_slice(&[20, 30, 40, 120]);
    composite_rgba_icon(&mut dst, 1, 1, 0, 0, 1, &src, 1, 1, 1.0);
    let inv = 255u16 - 128;
    let expected_b = ((20u16 * inv + 127) / 255) as u8;
    let expected_g = ((30u16 * inv + 127) / 255) as u8;
    let expected_r = 128u8 + ((40u16 * inv + 127) / 255) as u8;
    let expected_a = 128u8 + ((120u16 * inv + 127) / 255) as u8;
    assert_eq!(
        dst.as_slice(),
        [expected_b, expected_g, expected_r, expected_a].as_slice()
    );
    assert!(dst[0] <= dst[3] && dst[1] <= dst[3] && dst[2] <= dst[3]);
}

#[test]
fn native_menu_fixed_labels_localize_for_zh_cn_and_en_us() {
    let cases = [
        (
            NativeMenuText::SearchPlaceholder,
            "搜索菜单…",
            "Search menu…",
        ),
        (NativeMenuText::BreadcrumbBack, "返回", "Back"),
        (NativeMenuText::Loading, "正在加载…", "Loading…"),
        (NativeMenuText::NoMatches, "无匹配项", "No matches"),
        (NativeMenuText::EmptyMenu, "空菜单", "Empty menu"),
    ];
    for (text, zh, en) in cases {
        assert_eq!(text.get(UiLocale::ZhCn), zh, "{text:?} zh-CN");
        assert_eq!(text.get(UiLocale::EnUs), en, "{text:?} en-US");
        assert_ne!(zh, en, "{text:?}");
    }

    let palette = NativeMenuPalette::from_theme(&ThemeConfig::from_preset(ThemePreset::DarkFluent));
    let mut state = NativeMenuState::new(sample_rich_view(), palette, Some((1280.0, 720.0)));
    assert_eq!(NativePopupOptions::default().locale, UiLocale::ZhCn);
    assert_eq!(state.locale(), UiLocale::ZhCn);
    state.set_locale(UiLocale::EnUs);
    assert_eq!(state.locale(), UiLocale::EnUs);
}
