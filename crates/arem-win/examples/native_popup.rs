//! Standalone Win32 native popup menu preview powered by `arem_win::native_menu`.
//!
//! No arguments or `--smoke` runs strictly offscreen verification across Dark, Light, and
//! High-Contrast themes at 96 / 120 / 144 / 192 DPI (zero visible windows, zero focus steal).
//! Only `--show` opens a live interactive popup at the cursor.

use std::error::Error;

use arem_core::{
    MenuContext, MenuEngine, MenuIconData, MenuView, NativeMenuItem, ThemeConfig, ThemePreset,
    UiLocale, default_nilesoft_config_for,
};
use arem_win::cursor_pos;
use arem_win::native_menu::{
    NativePopupWindow, NativeRendererSupport, enable_per_monitor_dpi_v2, native_renderer_support,
    run_offscreen_smoke,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SMOKE_DPIS: [u32; 4] = [96, 120, 144, 192];

fn sample_view_and_theme(preset: ThemePreset) -> (MenuView, ThemeConfig) {
    let mut config = default_nilesoft_config_for(UiLocale::ZhCn);
    config.behavior.show_quick_actions = true;
    config.theme = ThemeConfig::from_preset(preset);

    let mut context = MenuContext::sample_file_for(UiLocale::ZhCn);
    // Attach a semi-transparent RGBA icon to verify real alpha blending in the preview.
    let mut badge = vec![0u8; 16 * 16 * 4];
    for y in 2..14 {
        for x in 2..14 {
            let idx = (y * 16 + x) * 4;
            badge[idx] = 0x38;
            badge[idx + 1] = 0xB6;
            badge[idx + 2] = 0xFF;
            badge[idx + 3] = 0xC0;
        }
    }
    if let Some(first) = context.native_items.first_mut() {
        first.icon_rgba = MenuIconData::from_rgba(16, 16, &badge);
    }
    context.native_items.push(NativeMenuItem {
        deferred: true,
        command_id: 0,
        title: "7-Zip".into(),
        raw_title: "7-Zip".into(),
        enabled: true,
        ..Default::default()
    });

    let resolved = MenuEngine::resolve(&config, &context, None);
    (MenuView::from_resolved(&resolved), config.theme)
}

fn parse_theme(arg: Option<&str>) -> ThemePreset {
    match arg {
        Some("light") => ThemePreset::LightFluent,
        Some("nilesoft") => ThemePreset::NilesoftDark,
        Some("midnight") => ThemePreset::MidnightGlass,
        _ => ThemePreset::DarkFluent,
    }
}

fn run_smoke() -> Result<()> {
    let (view, _theme) = sample_view_and_theme(ThemePreset::DarkFluent);
    let report = run_offscreen_smoke(&view, &SMOKE_DPIS)?;
    let sizes: Vec<String> = report
        .surface_sizes
        .iter()
        .map(|(dpi, w, h)| format!("{dpi}dpi={w}x{h}"))
        .collect();
    println!(
        "native_popup smoke ok quick={} root_items={} actions={} themes={} {}",
        report.quick_actions,
        report.root_items,
        report.total_actions,
        report.themes_verified,
        sizes.join(" ")
    );
    Ok(())
}

fn run_show(preset: ThemePreset) -> Result<()> {
    enable_per_monitor_dpi_v2();
    let (view, theme) = sample_view_and_theme(preset);
    if let NativeRendererSupport::FallbackToGpui(reason) = native_renderer_support(&theme) {
        println!("native renderer fallback recommended: {reason:?}");
    }
    let cursor = cursor_pos();
    match NativePopupWindow::show(view, &theme, cursor)? {
        Some(binding) => println!(
            "selected {} {:?} {} (quick_bar={})",
            binding.id, binding.command, binding.title, binding.from_quick_bar
        ),
        None => println!("no selection"),
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("--smoke") => run_smoke(),
        Some("--show") => {
            let preset = parse_theme(args.get(1).map(String::as_str));
            run_show(preset)
        }
        _ => Err("usage: native_popup [--smoke | --show [dark|light|nilesoft|midnight]]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::MenuCommandRef;

    #[test]
    fn offscreen_smoke_covers_themes_and_all_four_dpis() -> Result<()> {
        let (view, _) = sample_view_and_theme(ThemePreset::DarkFluent);
        assert!(!view.quick_actions.is_empty());
        let report = run_offscreen_smoke(&view, &SMOKE_DPIS)?;
        assert_eq!(report.themes_verified, 3);
        assert_eq!(report.dpis_verified, SMOKE_DPIS);
        assert_eq!(report.surface_sizes.len(), 4);
        Ok(())
    }

    #[test]
    fn sample_view_preserves_quick_bar_native_and_custom_bindings() {
        let (view, _) = sample_view_and_theme(ThemePreset::DarkFluent);
        assert!(view.binding(0).is_none());
        assert!(
            view.quick_actions
                .iter()
                .any(|q| q.enabled && q.binding_index.is_some())
        );

        let custom = view
            .find_by_action_id("copy-full-path")
            .expect("custom copy-full-path binding");
        assert_eq!(
            custom.command,
            MenuCommandRef::Custom {
                rule_id: "copy-full-path".into()
            }
        );
        let native = view
            .find_by_action_id("native:4097")
            .expect("native 4097 binding");
        assert!(matches!(
            native.command,
            MenuCommandRef::Native {
                command_id: 4097,
                ..
            }
        ));
    }
}
