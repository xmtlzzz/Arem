use arem_core::{BackdropStyle, ThemeConfig, ThemePreset};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, rgb, white};

use arem_runtime::settings::{Appearance, IconVariant, MenuDensity};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ParsedTheme {
    pub surface: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub opacity: f32,
    pub corner_radius: f32,
    pub item_height: f32,
    pub row_gap: f32,
    pub density: MenuDensity,
    pub submenu_delay_ms: u32,
    pub font_size: f32,
    pub icon_size: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub backdrop: BackdropStyle,
    pub shadow: bool,
}

impl ParsedTheme {
    pub fn new(theme: &ThemeConfig, appearance: &Appearance) -> Self {
        let preset = ThemeConfig::from_preset(theme.preset);
        let color = |value: &str, fallback: &str| {
            parse_hex(value)
                .or_else(|| parse_hex(fallback))
                .unwrap_or_else(|| rgb(0x202020).into())
        };
        let min_width = metric(theme.min_width, preset.min_width, 208.0, 600.0);
        let opacity_default = match theme.backdrop {
            BackdropStyle::Solid => 1.0,
            BackdropStyle::Acrylic => 0.58,
            BackdropStyle::Mica => 0.70,
            BackdropStyle::Transparent => 0.78,
        };
        let corner_default = if theme.rounded_corners { 9.0 } else { 0.0 };
        Self {
            surface: color(&theme.background, &preset.background),
            text: color(&theme.foreground, &preset.foreground),
            muted: color(&theme.muted, &preset.muted),
            accent: color(&theme.accent, &preset.accent),
            hover: color(&theme.hover, &preset.hover),
            border: color(&theme.border, &preset.border),
            opacity: metric(
                appearance.opacity.unwrap_or(opacity_default),
                opacity_default,
                0.2,
                1.0,
            ),
            corner_radius: metric(
                appearance.corner_radius.unwrap_or(corner_default),
                corner_default,
                0.0,
                24.0,
            ),
            item_height: metric(appearance.effective_item_height(), 32.0, 24.0, 56.0),
            row_gap: metric(appearance.effective_row_gap(), 2.0, 0.0, 8.0),
            density: appearance.density,
            submenu_delay_ms: appearance.effective_submenu_delay_ms(),
            font_size: metric(theme.font_size, preset.font_size, 10.0, 24.0),
            icon_size: appearance.icon_size.clamp(12, 20) as f32,
            min_width,
            max_width: metric(appearance.menu_max_width, 432.0, min_width, 700.0),
            backdrop: theme.backdrop,
            shadow: appearance.shadow,
        }
    }

    pub fn fill(self) -> Hsla {
        // A 1% slider step can produce 0.99999994 at its upper endpoint.
        // Match the 8-bit framebuffer, including any alpha in the theme color.
        let alpha = self.surface.a * self.opacity;
        Hsla {
            a: if alpha >= 1.0 - 0.5 / 255.0 {
                1.0
            } else {
                alpha
            },
            ..self.surface
        }
    }

    pub fn popup_backdrop(self) -> BackdropStyle {
        if self.fill().a == 1.0 {
            BackdropStyle::Solid
        } else {
            self.backdrop
        }
    }

    pub fn is_dark(self) -> bool {
        self.surface.l < 0.55
    }

    pub fn dark_icons(self, variant: IconVariant) -> bool {
        match variant {
            IconVariant::Auto => self.is_dark(),
            IconVariant::Dark => true,
            IconVariant::Light => false,
        }
    }

    /// Keep the menu readable in Windows high-contrast mode even when the
    /// selected density compacts rows.
    #[allow(dead_code)]
    pub fn ensure_high_contrast_metrics(mut self, high_contrast: bool) -> Self {
        if high_contrast {
            self.item_height = self.item_height.max(28.0);
            self.row_gap = self.row_gap.max(2.0);
        }
        self
    }

    pub fn dwm_border_rgb(self) -> u32 {
        let border = if self.backdrop == BackdropStyle::Acrylic && self.is_dark() {
            self.border.blend(white().opacity(0.12))
        } else {
            self.border
        };
        let Rgba { r, g, b, .. } = border.to_rgb();
        let byte = |channel: f32| (channel * 255.0).round() as u32;
        (byte(r) << 16) | (byte(g) << 8) | byte(b)
    }
}

fn metric(value: f32, fallback: f32, min: f32, max: f32) -> f32 {
    let finite = if value.is_finite() { value } else { fallback };
    finite.clamp(min, max)
}

pub(crate) fn parse_hex(value: &str) -> Option<Hsla> {
    let digits = value.trim().strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let bits = u32::from_str_radix(digits, 16).ok()?;
    let rgba = if digits.len() == 6 {
        (bits << 8) | 0xff
    } else {
        bits
    };
    Some(
        Rgba {
            r: ((rgba >> 24) & 0xff) as f32 / 255.0,
            g: ((rgba >> 16) & 0xff) as f32 / 255.0,
            b: ((rgba >> 8) & 0xff) as f32 / 255.0,
            a: (rgba & 0xff) as f32 / 255.0,
        }
        .into(),
    )
}

fn theme_mode(theme: &ThemeConfig) -> ThemeMode {
    match theme.preset {
        ThemePreset::LightFluent => ThemeMode::Light,
        ThemePreset::Custom
            if parse_hex(&theme.background).is_some_and(|color| color.l >= 0.55) =>
        {
            ThemeMode::Light
        }
        _ => ThemeMode::Dark,
    }
}

pub(crate) fn sync_gpui_theme(theme: &ThemeConfig, cx: &mut App) {
    let mode = theme_mode(theme);
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
}

pub(crate) fn semantic_icon(name: Option<&str>) -> IconName {
    let name = name.unwrap_or_default().trim().to_ascii_lowercase();
    match arem_core::context::native_command(&name).map_or(name.as_str(), |cmd| cmd.icon) {
        "terminal" => IconName::Terminal,
        "code" | "braces" => IconName::Code,
        "copy" => IconName::Copy,
        "folder" => IconName::Folder,
        "folder-open" => IconName::FolderOpen,
        "folder-plus" => IconName::FolderPlus,
        "file" => IconName::File,
        "trash" => IconName::Trash,
        "shield" => IconName::Shield,
        "settings" => IconName::Settings,
        "link" => IconName::Link,
        "search" => IconName::Search,
        "wrench" => IconName::Wrench,
        "globe" => IconName::Globe,
        "git" => IconName::GitBranch,
        "archive" => IconName::Archive,
        "archive-restore" => IconName::ArchiveRestore,
        "star" => IconName::Star,
        "star-off" => IconName::StarOff,
        "pin" => IconName::Pin,
        "pin-off" => IconName::PinOff,
        "info" => IconName::Info,
        "play" => IconName::Play,
        "edit" => IconName::Pencil,
        "refresh" | "reload" => IconName::RefreshCw,
        "rotate-cw" => IconName::RotateCw,
        "rotate-ccw" => IconName::RotateCcw,
        "undo" => IconName::Undo,
        "redo" => IconName::Redo,
        "user" => IconName::User,
        "users" => IconName::Users,
        "plus" => IconName::Plus,
        "printer" => IconName::Printer,
        "download" => IconName::Download,
        "cloud" => IconName::Cloud,
        "network" => IconName::Network,
        "drive" => IconName::HardDrive,
        "eject" => IconName::Eject,
        "palette" => IconName::Palette,
        "sort" => IconName::SortAscending,
        "group" => IconName::Group,
        "ellipsis" => IconName::Ellipsis,
        "power" => IconName::Power,
        "eye" => IconName::Eye,
        "scissors" => IconName::Scissors,
        "clipboard" => IconName::Clipboard,
        "windows" => IconName::AppWindow,
        "desktop" => IconName::Monitor,
        "minimize" => IconName::Minimize,
        "rows" => IconName::Rows2,
        "columns" => IconName::Columns2,
        "chevron-right" => IconName::ChevronRight,
        "external-link" => IconName::ExternalLink,
        _ => IconName::FileText,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_acrylic_fill_is_translucent() {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let parsed = ParsedTheme::new(&theme, &Appearance::default());
        assert_eq!(parsed.backdrop, BackdropStyle::Acrylic);
        assert_eq!(parsed.opacity, 0.58);
        assert_eq!(parsed.fill().a, 0.58);
        assert_eq!(parsed.popup_backdrop(), BackdropStyle::Acrylic);
    }

    #[test]
    fn opaque_slider_endpoint_skips_native_material_but_respects_rgba() {
        let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        for material in [
            BackdropStyle::Acrylic,
            BackdropStyle::Mica,
            BackdropStyle::Transparent,
        ] {
            theme.backdrop = material;
            theme.background = "#202020".into();
            let appearance = Appearance {
                opacity: Some(0.999_999_94),
                ..Default::default()
            };
            let opaque = ParsedTheme::new(&theme, &appearance);
            assert_eq!(opaque.fill().a, 1.0);
            assert_eq!(opaque.popup_backdrop(), BackdropStyle::Solid);
            assert_eq!(opaque.backdrop, material);
            let almost = ParsedTheme {
                opacity: 0.99,
                ..opaque
            };
            assert_eq!(almost.popup_backdrop(), material);
            theme.background = "#20202080".into();
            assert_eq!(
                ParsedTheme::new(&theme, &appearance).popup_backdrop(),
                material
            );
        }
    }

    #[test]
    fn detects_dark_surfaces_by_lightness() {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let mut parsed = ParsedTheme::new(&theme, &Appearance::default());
        assert!(parsed.is_dark());
        parsed.surface.l = 0.55;
        assert!(!parsed.is_dark());
    }

    #[test]
    fn density_adjusts_item_height_and_row_gap_monotonically() {
        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let parsed: Vec<_> = [
            MenuDensity::Compact,
            MenuDensity::Standard,
            MenuDensity::Comfortable,
        ]
        .into_iter()
        .map(|density| {
            ParsedTheme::new(
                &theme,
                &Appearance {
                    density,
                    ..Default::default()
                },
            )
        })
        .collect();
        assert!(parsed[0].item_height < parsed[1].item_height);
        assert!(parsed[1].item_height < parsed[2].item_height);
        assert!(parsed[0].row_gap < parsed[1].row_gap);
        assert!(parsed[1].row_gap < parsed[2].row_gap);
        assert_eq!(parsed[1].density, MenuDensity::Standard);
        assert_eq!(parsed[1].item_height, 32.0);
        assert_eq!(parsed[1].row_gap, 2.0);
    }

    #[test]
    fn submenu_delay_is_clamped_and_high_contrast_keeps_rows_readable() {
        use arem_runtime::settings::MAX_SUBMENU_DELAY_MS;

        let theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        let zero = Appearance {
            submenu_delay_ms: 0,
            ..Default::default()
        };
        assert_eq!(ParsedTheme::new(&theme, &zero).submenu_delay_ms, 0);
        let excessive = Appearance {
            submenu_delay_ms: 9_000,
            ..Default::default()
        };
        assert_eq!(
            ParsedTheme::new(&theme, &excessive).submenu_delay_ms,
            MAX_SUBMENU_DELAY_MS
        );
        let compact = ParsedTheme::new(
            &theme,
            &Appearance {
                density: MenuDensity::Compact,
                item_height: 26.0,
                row_spacing: Some(0.0),
                ..Default::default()
            },
        );
        assert!(compact.item_height < 28.0);
        assert_eq!(compact.row_gap, 0.0);
        let high_contrast = compact.ensure_high_contrast_metrics(true);
        assert_eq!(high_contrast.item_height, 28.0);
        assert_eq!(high_contrast.row_gap, 2.0);
        assert_eq!(compact.ensure_high_contrast_metrics(false), compact);
    }

    #[test]
    fn reset_theme_and_interaction_restores_exact_defaults() {
        use arem_core::UiLocale;
        use arem_runtime::settings::Settings;

        let mut settings = Settings::preset(UiLocale::ZhCn);
        settings.appearance = Appearance {
            item_height: 48.0,
            density: MenuDensity::Comfortable,
            submenu_delay_ms: 500,
            row_spacing: Some(7.0),
            icon_source_preview: true,
            ..Default::default()
        };
        settings.core.theme.preset = ThemePreset::Custom;
        settings.reset_theme_and_interaction();
        assert_eq!(settings.appearance, Appearance::default());
        assert_eq!(
            settings.core.theme,
            ThemeConfig::from_preset(ThemePreset::NilesoftDark)
        );
        let parsed = ParsedTheme::new(&settings.core.theme, &settings.appearance);
        assert_eq!(parsed.density, MenuDensity::Standard);
        assert_eq!(parsed.item_height, 32.0);
        assert_eq!(parsed.row_gap, 2.0);
        assert_eq!(parsed.submenu_delay_ms, 150);
    }

    #[test]
    fn dwm_border_rgb_lightens_dark_acrylic_and_packs_rgb() {
        let mut theme = ThemeConfig::from_preset(ThemePreset::DarkFluent);
        theme.border = "#12345680".into();
        let dark_acrylic = ParsedTheme::new(&theme, &Appearance::default());
        assert_eq!(dark_acrylic.dwm_border_rgb(), 0x002e_4c6a);

        let light_acrylic = ParsedTheme {
            surface: white(),
            ..dark_acrylic
        };
        assert_eq!(light_acrylic.dwm_border_rgb(), 0x0012_3456);

        let dark_solid = ParsedTheme {
            backdrop: BackdropStyle::Solid,
            ..dark_acrylic
        };
        assert_eq!(dark_solid.dwm_border_rgb(), 0x0012_3456);
    }

    #[test]
    fn parses_only_complete_rgb_and_rgba_hex() {
        assert_eq!(parse_hex(" #ABCdEf "), Some(rgb(0xabcdef).into()));
        let color = parse_hex("#12345680").unwrap().to_rgb();
        assert!((color.r - 18.0 / 255.0).abs() < 0.00001);
        assert!((color.g - 52.0 / 255.0).abs() < 0.00001);
        assert!((color.b - 86.0 / 255.0).abs() < 0.00001);
        assert_eq!(color.a, 128.0 / 255.0);
        for invalid in [
            "abc123",
            "#FFF",
            "#GG1234",
            "#é1234",
            "#12345678aa",
            "# 123456",
        ] {
            assert_eq!(parse_hex(invalid), None);
        }
    }

    #[test]
    fn resolves_palette_mode_and_sanitizes_overrides() {
        let mut theme = ThemeConfig::from_preset(ThemePreset::LightFluent);
        theme.background = "bad".into();
        theme.font_size = f32::NAN;
        theme.min_width = 500.0;
        let parsed = ParsedTheme::new(&theme, &Appearance::default());
        assert_eq!(theme_mode(&theme), ThemeMode::Light);
        assert_eq!(parsed.surface, parse_hex("#FAFAFA").unwrap());
        assert_eq!(parsed.backdrop, BackdropStyle::Mica);
        assert_eq!(parsed.font_size, 14.0);
        assert_eq!(parsed.max_width, 500.0);

        let mut theme = ThemeConfig::from_preset(ThemePreset::MidnightGlass);
        assert_eq!(theme_mode(&theme), ThemeMode::Dark);
        assert_eq!(
            ParsedTheme::new(&theme, &Appearance::default()).accent,
            parse_hex("#A9A0FF").unwrap()
        );
        theme.preset = ThemePreset::Custom;
        theme.background = "#FFFFFF80".into();
        assert_eq!(theme_mode(&theme), ThemeMode::Light);
    }

    #[test]
    fn every_native_verb_resolves_to_its_catalog_icon() {
        for command in arem_core::context::NATIVE_COMMANDS {
            let icon = semantic_icon(Some(command.verb));
            assert_ne!(icon, IconName::FileText, "{}", command.verb);
            assert_eq!(icon, semantic_icon(Some(command.icon)), "{}", command.verb);
        }
    }

    #[test]
    fn semantic_icons_use_bundled_assets() {
        for (name, path) in [
            ("terminal", "icons/terminal.svg"),
            ("Cut", "icons/scissors.svg"),
            ("paste", "icons/clipboard.svg"),
            ("properties", "icons/info.svg"),
            ("git", "icons/git-branch.svg"),
            ("external-link", "icons/external-link.svg"),
            ("openlocation", "icons/folder-open.svg"),
            ("runas", "icons/shield.svg"),
            ("windows", "icons/app-window.svg"),
            ("desktop", "icons/monitor.svg"),
            ("minimize", "icons/minimize.svg"),
            ("rows", "icons/rows-2.svg"),
            ("columns", "icons/columns-2.svg"),
            ("restore", "icons/refresh-cw.svg"),
            ("pintohome", "icons/star.svg"),
            ("copyaspath", "icons/copy.svg"),
            ("share", "icons/link.svg"),
            ("wrench", "icons/wrench.svg"),
            ("eye", "icons/eye.svg"),
            ("refresh", "icons/refresh-cw.svg"),
            ("undelete", "icons/undo.svg"),
            ("emptyrecyclebin", "icons/trash.svg"),
            ("extractall", "icons/archive-restore.svg"),
            ("rotateleft", "icons/rotate-ccw.svg"),
            ("OpenInTerminal", "icons/terminal.svg"),
            ("unknown", "icons/file-text.svg"),
        ] {
            assert_eq!(semantic_icon(Some(name)).path().as_ref(), path);
        }
    }
}
