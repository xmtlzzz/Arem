//! Theme resolution and system high-contrast palettes for the Win32 native menu.

use arem_core::{BackdropStyle, ThemeConfig, ThemePreset};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_MENU,
    COLOR_MENUTEXT, COLOR_WINDOW, COLOR_WINDOWFRAME, COLOR_WINDOWTEXT, GetSysColor,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW, HIGHCONTRASTW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::PopupWindowAppearance;

use super::render::system_menu_font_info;

/// Default vertical gap between menu rows in logical pixels.
pub const DEFAULT_ROW_GAP: f32 = 2.0;
/// Smallest accepted vertical row gap in logical pixels.
pub const MIN_ROW_GAP: f32 = 0.0;
/// Largest accepted vertical row gap in logical pixels.
pub const MAX_ROW_GAP: f32 = 8.0;
/// Minimum row height enforced in system high-contrast mode so text stays legible.
pub const HIGH_CONTRAST_MIN_ITEM_HEIGHT: f32 = 28.0;
/// Minimum row gap enforced in system high-contrast mode so 2px borders never touch.
pub const HIGH_CONTRAST_MIN_ROW_GAP: f32 = 2.0;

/// Straight RGBA8 color used across the Win32 native menu renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parses `#RRGGBB` or `#RRGGBBAA` (trimmed), matching `arem-app`'s theme parser.
    pub fn from_hex(value: &str) -> Option<Self> {
        let digits = value.trim().strip_prefix('#')?;
        if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let bits = u32::from_str_radix(digits, 16).ok()?;
        let (r, g, b, a) = if digits.len() == 6 {
            (
                ((bits >> 16) & 0xFF) as u8,
                ((bits >> 8) & 0xFF) as u8,
                (bits & 0xFF) as u8,
                255,
            )
        } else {
            (
                ((bits >> 24) & 0xFF) as u8,
                ((bits >> 16) & 0xFF) as u8,
                ((bits >> 8) & 0xFF) as u8,
                (bits & 0xFF) as u8,
            )
        };
        Some(Self { r, g, b, a })
    }

    /// Converts a Win32 `COLORREF` (`0x00BBGGRR`) returned by `GetSysColor`.
    pub const fn from_colorref(colorref: u32) -> Self {
        Self::rgb(
            (colorref & 0xFF) as u8,
            ((colorref >> 8) & 0xFF) as u8,
            ((colorref >> 16) & 0xFF) as u8,
        )
    }

    /// Converts to Win32 `COLORREF` (`0x00BBGGRR`) for GDI APIs.
    pub const fn to_colorref(self) -> COLORREF {
        COLORREF((self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16))
    }

    /// Converts to packed `0x00RRGGBB` for `PopupWindowAppearance::border_rgb`.
    pub const fn to_rgb_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Converts to top-down 32-bit DIBSection `[B, G, R, A]` byte order.
    pub const fn to_bgra(self) -> [u8; 4] {
        [self.b, self.g, self.r, self.a]
    }

    /// Converts to premultiplied top-down 32-bit DIBSection `[B, G, R, A]` byte order.
    pub const fn to_premultiplied_bgra(self) -> [u8; 4] {
        let a = self.a as u32;
        [
            ((self.b as u32 * a + 127) / 255) as u8,
            ((self.g as u32 * a + 127) / 255) as u8,
            ((self.r as u32 * a + 127) / 255) as u8,
            self.a,
        ]
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// HSL lightness in `[0.0, 1.0]`, matching `arem-app/src/theme.rs::ParsedTheme::is_dark`.
    pub fn lightness(self) -> f32 {
        let max = self.r.max(self.g).max(self.b) as f32;
        let min = self.r.min(self.g).min(self.b) as f32;
        (max + min) / (2.0 * 255.0)
    }

    pub fn is_dark(self) -> bool {
        self.lightness() < 0.55
    }

    /// Composites `self` (straight alpha) over an opaque destination color `dst`.
    pub const fn blend_over(self, dst: Self) -> Self {
        if self.a == 255 {
            return Self::rgb(self.r, self.g, self.b);
        }
        if self.a == 0 {
            return Self::rgb(dst.r, dst.g, dst.b);
        }
        let a = self.a as u16;
        let inv = 255 - a;
        Self::rgb(
            ((self.r as u16 * a + dst.r as u16 * inv + 127) / 255) as u8,
            ((self.g as u16 * a + dst.g as u16 * inv + 127) / 255) as u8,
            ((self.b as u16 * a + dst.b as u16 * inv + 127) / 255) as u8,
        )
    }

    /// Linearly interpolates toward `other` (`t = 0.0` keeps `self`, `t = 1.0` returns `other`).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| -> u8 {
            (a as f32 + (b as f32 - a as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self::rgb(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
        )
    }

    pub const fn opaque(self) -> Self {
        Self::rgb(self.r, self.g, self.b)
    }
}

/// Resolved color & typography palette for Win32 native menu rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeMenuPalette {
    pub background: Color,
    pub surface_elevated: Color,
    pub foreground: Color,
    pub muted: Color,
    pub disabled: Color,
    pub hover: Color,
    pub hover_foreground: Color,
    pub selection: Color,
    pub selection_foreground: Color,
    pub border: Color,
    pub separator: Color,
    pub accent: Color,
    pub quick_hover: Color,
    pub quick_border: Color,
    pub is_dark: bool,
    pub high_contrast: bool,
    pub rounded_corners: bool,
    pub corner_radius: u8,
    pub shadow: bool,
    pub backdrop: BackdropStyle,
    /// Resolved surface opacity in `0.2..=1.0`, matching `arem-app`'s `ParsedTheme`.
    ///
    /// High-contrast palettes always keep opacity `1.0` and a fully opaque surface.
    pub opacity: f32,
    pub font_size: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub item_height: f32,
    /// Vertical gap between adjacent menu rows in logical pixels (`0.0..=8.0`).
    pub row_gap: f32,
    pub icon_size: f32,
}

impl NativeMenuPalette {
    /// Builds a palette directly from `arem_core::ThemeConfig`, supporting all presets and overrides.
    pub fn from_theme(theme: &ThemeConfig) -> Self {
        let preset = ThemeConfig::from_preset(theme.preset);
        let fallback_bg =
            Color::from_hex(&preset.background).unwrap_or(Color::rgb(0x20, 0x20, 0x20));
        let parse = |raw: &str, fallback: &str, default: Color| {
            Color::from_hex(raw)
                .or_else(|| Color::from_hex(fallback))
                .unwrap_or(default)
        };

        let raw_bg = parse(&theme.background, &preset.background, fallback_bg);
        // Preserve the theme background's alpha; opaque preset colors stay byte-identical.
        let background = raw_bg;
        let is_dark = match theme.preset {
            ThemePreset::LightFluent => background.is_dark(),
            ThemePreset::DarkFluent
            | ThemePreset::NilesoftDark
            | ThemePreset::MidnightGlass
            | ThemePreset::Custom => background.is_dark(),
        };

        let foreground = parse(
            &theme.foreground,
            &preset.foreground,
            if is_dark {
                Color::rgb(0xF5, 0xF5, 0xF5)
            } else {
                Color::rgb(0x20, 0x20, 0x20)
            },
        )
        .blend_over(background);
        let muted = parse(
            &theme.muted,
            &preset.muted,
            if is_dark {
                Color::rgb(0xAA, 0xAA, 0xAA)
            } else {
                Color::rgb(0x59, 0x59, 0x59)
            },
        )
        .blend_over(background);
        let accent = parse(
            &theme.accent,
            &preset.accent,
            if is_dark {
                Color::rgb(0x60, 0xCD, 0xFF)
            } else {
                Color::rgb(0x00, 0x67, 0xC0)
            },
        )
        .blend_over(background);
        let hover = parse(
            &theme.hover,
            &preset.hover,
            if is_dark {
                Color::rgb(0x38, 0x38, 0x38)
            } else {
                Color::rgb(0xEC, 0xEC, 0xEC)
            },
        )
        .blend_over(background);
        let border = parse(
            &theme.border,
            &preset.border,
            if is_dark {
                Color::rgb(0x45, 0x45, 0x45)
            } else {
                Color::rgb(0xDA, 0xDA, 0xDA)
            },
        )
        .blend_over(background);

        let disabled = muted.lerp(background, 0.48);
        let surface_elevated = if is_dark {
            background.lerp(Color::rgb(0xFF, 0xFF, 0xFF), 0.07)
        } else {
            Color::rgb(0xFF, 0xFF, 0xFF)
        };
        let separator = border.lerp(background, 0.25);
        let quick_hover = hover.lerp(accent, 0.14);
        let quick_border = border;

        let min_width = sanitize_metric(theme.min_width, preset.min_width, 208.0, 600.0);
        let max_width = sanitize_metric(432.0_f32.max(min_width), 432.0, min_width, 700.0);
        let font_size = resolve_font_size(theme, &preset);
        let item_height = readable_item_height(32.0, font_size);

        Self {
            background,
            surface_elevated,
            foreground,
            muted,
            disabled,
            hover,
            hover_foreground: foreground,
            selection: hover,
            selection_foreground: foreground,
            border,
            separator,
            accent,
            quick_hover,
            quick_border,
            is_dark,
            high_contrast: false,
            rounded_corners: theme.rounded_corners,
            corner_radius: if theme.rounded_corners { 8 } else { 0 },
            shadow: true,
            backdrop: theme.backdrop,
            opacity: default_backdrop_opacity(theme.backdrop),
            font_size,
            min_width,
            max_width,
            item_height,
            row_gap: DEFAULT_ROW_GAP,
            icon_size: 16.0,
        }
    }

    /// Deterministic high-contrast palette (Windows High Contrast Black style) for explicit mode & tests.
    pub fn high_contrast() -> Self {
        Self::high_contrast_with_metrics(&ThemeConfig::default())
    }

    pub fn high_contrast_with_metrics(theme: &ThemeConfig) -> Self {
        let preset = ThemeConfig::from_preset(theme.preset);
        let min_width = sanitize_metric(theme.min_width, preset.min_width, 208.0, 600.0);
        let max_width = sanitize_metric(432.0_f32.max(min_width), 432.0, min_width, 700.0);
        let font_size = resolve_font_size(theme, &preset);
        let item_height = readable_item_height(32.0, font_size);
        Self {
            background: Color::rgb(0x00, 0x00, 0x00),
            surface_elevated: Color::rgb(0x00, 0x00, 0x00),
            foreground: Color::rgb(0xFF, 0xFF, 0xFF),
            muted: Color::rgb(0xFF, 0xFF, 0x00),
            disabled: Color::rgb(0x3F, 0xF2, 0x3F),
            hover: Color::rgb(0x1A, 0xEB, 0xFF),
            hover_foreground: Color::rgb(0x00, 0x00, 0x00),
            selection: Color::rgb(0x1A, 0xEB, 0xFF),
            selection_foreground: Color::rgb(0x00, 0x00, 0x00),
            border: Color::rgb(0xFF, 0xFF, 0xFF),
            separator: Color::rgb(0xFF, 0xFF, 0xFF),
            accent: Color::rgb(0xFF, 0xFF, 0x00),
            quick_hover: Color::rgb(0x1A, 0xEB, 0xFF),
            quick_border: Color::rgb(0xFF, 0xFF, 0xFF),
            is_dark: true,
            high_contrast: true,
            rounded_corners: false,
            corner_radius: 0,
            shadow: false,
            backdrop: BackdropStyle::Solid,
            opacity: 1.0,
            font_size,
            min_width,
            max_width,
            item_height,
            row_gap: DEFAULT_ROW_GAP,
            icon_size: 16.0,
        }
    }

    /// Queries Windows system high-contrast colors via `GetSysColor`.
    pub fn from_system_high_contrast(theme: &ThemeConfig) -> Self {
        let preset = ThemeConfig::from_preset(theme.preset);
        let min_width = sanitize_metric(theme.min_width, preset.min_width, 208.0, 600.0);
        let max_width = sanitize_metric(432.0_f32.max(min_width), 432.0, min_width, 700.0);
        let font_size = resolve_font_size(theme, &preset);
        let item_height = readable_item_height(32.0, font_size);

        let sys = |index| Color::from_colorref(unsafe { GetSysColor(index) });
        let background = sys(COLOR_MENU);
        let surface_elevated = sys(COLOR_WINDOW);
        let foreground = sys(COLOR_MENUTEXT);
        let window_text = sys(COLOR_WINDOWTEXT);
        let selection = sys(COLOR_HIGHLIGHT);
        let selection_foreground = sys(COLOR_HIGHLIGHTTEXT);
        let disabled = sys(COLOR_GRAYTEXT);
        let accent = sys(COLOR_HOTLIGHT);
        let raw_border = sys(COLOR_WINDOWFRAME);
        let border = if raw_border == background {
            foreground
        } else {
            raw_border
        };

        Self {
            background,
            surface_elevated,
            foreground,
            muted: if window_text == background {
                foreground
            } else {
                window_text
            },
            disabled,
            hover: selection,
            hover_foreground: selection_foreground,
            selection,
            selection_foreground,
            border,
            separator: border,
            accent: if accent == background {
                selection
            } else {
                accent
            },
            quick_hover: selection,
            quick_border: border,
            is_dark: background.is_dark(),
            high_contrast: true,
            rounded_corners: false,
            corner_radius: 0,
            shadow: false,
            backdrop: BackdropStyle::Solid,
            opacity: 1.0,
            font_size,
            min_width,
            max_width,
            item_height,
            row_gap: DEFAULT_ROW_GAP,
            icon_size: 16.0,
        }
    }

    /// Resolves the active palette, honoring an explicit high-contrast override or OS high-contrast state.
    pub fn resolve(theme: &ThemeConfig, force_high_contrast: Option<bool>) -> Self {
        match force_high_contrast {
            Some(true) => Self::high_contrast_with_metrics(theme),
            Some(false) => Self::from_theme(theme),
            None if is_system_high_contrast() => Self::from_system_high_contrast(theme),
            None => Self::from_theme(theme),
        }
    }

    /// Whether the surface uses the alpha-preserving premultiplied BGRA rendering path.
    ///
    /// Fully opaque surfaces use the ClearType fast path even for material themes.
    pub fn is_translucent(&self) -> bool {
        self.surface_alpha() != 255
    }

    /// Effective 8-bit surface alpha combining `background.a`, `backdrop`, and `opacity`.
    ///
    /// Matches `arem-app/src/theme.rs::ParsedTheme::fill` quantization: alpha within
    /// half an 8-bit step of opaque snaps to `255`.
    pub fn surface_alpha(&self) -> u8 {
        if self.high_contrast {
            return 255;
        }
        let alpha = f32::from(self.background.a) / 255.0 * self.opacity;
        if alpha >= 1.0 - 0.5 / 255.0 {
            255
        } else {
            (alpha * 255.0).round().clamp(0.0, 255.0) as u8
        }
    }

    /// Straight BGRA fill color painted as the base surface.
    pub fn fill_color(&self) -> Color {
        if self.is_translucent() {
            Color::rgb(self.background.r, self.background.g, self.background.b)
                .with_alpha(self.surface_alpha())
        } else {
            self.background.opaque()
        }
    }

    /// Maps the palette into DWM popup window appearance settings.
    ///
    /// Returns the configured material so DWM composites true translucency. A `Solid` backdrop
    /// with a translucent background or `opacity < 1.0` switches to `BackdropStyle::Transparent`
    /// so `DwmExtendFrameIntoClientArea(-1)` enables alpha compositing without forcing blur.
    /// High Contrast always stays strictly opaque (`Solid`).
    pub fn popup_appearance(&self) -> PopupWindowAppearance {
        let backdrop = if !self.is_translucent() {
            BackdropStyle::Solid
        } else if self.backdrop == BackdropStyle::Solid {
            BackdropStyle::Transparent
        } else {
            self.backdrop
        };
        PopupWindowAppearance {
            backdrop,
            corner_radius: if self.rounded_corners && !self.high_contrast {
                self.corner_radius
            } else {
                0
            },
            shadow: self.shadow && !self.high_contrast,
            dark_mode: self.is_dark,
            border_rgb: Some(self.border.to_rgb_u32()),
        }
    }
}

fn default_backdrop_opacity(backdrop: BackdropStyle) -> f32 {
    match backdrop {
        BackdropStyle::Solid => 1.0,
        BackdropStyle::Acrylic => 0.58,
        BackdropStyle::Mica => 0.70,
        BackdropStyle::Transparent => 0.78,
    }
}

/// Queries Windows `SPI_GETHIGHCONTRAST` to determine if OS High Contrast mode is active.
pub fn is_system_high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&raw mut hc).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && (hc.dwFlags & HCF_HIGHCONTRASTON) != HIGHCONTRASTW_FLAGS(0)
}

fn sanitize_metric(value: f32, fallback: f32, min: f32, max: f32) -> f32 {
    let finite = if value.is_finite() { value } else { fallback };
    finite.clamp(min, max)
}

fn resolve_font_size(theme: &ThemeConfig, preset: &ThemeConfig) -> f32 {
    if theme.follow_system_font_size {
        system_menu_font_info().logical_size_px.clamp(9.0, 24.0)
    } else {
        sanitize_metric(theme.font_size, preset.font_size, 9.0, 24.0)
    }
}

fn readable_item_height(item_height: f32, font_size: f32) -> f32 {
    item_height.max((font_size + 10.0).ceil()).clamp(24.0, 56.0)
}

/// Optional native-menu layout and opacity overrides sourced from Studio appearance settings.
///
/// Every field is optional and [`Default`] leaves the resolved palette untouched, so existing
/// callers (including tests) need zero changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativePaletteOverrides {
    /// Row height in logical pixels.
    pub item_height: Option<f32>,
    /// Maximum popup width in logical pixels.
    pub max_width: Option<f32>,
    /// Icon edge length in logical pixels.
    pub icon_size: Option<f32>,
    /// Vertical gap between menu rows in logical pixels, clamped to `0.0..=8.0`.
    pub row_gap: Option<f32>,
    /// Surface opacity in `0.2..=1.0`, matching `arem-app`'s `ParsedTheme`.
    pub opacity: Option<f32>,
    pub corner_radius: Option<f32>,
    pub shadow: Option<bool>,
}

impl NativePaletteOverrides {
    /// Applies finite, in-range overrides to `palette`.
    ///
    /// In system high-contrast mode this enforces [`HIGH_CONTRAST_MIN_ITEM_HEIGHT`] and
    /// [`HIGH_CONTRAST_MIN_ROW_GAP`], so `Compact` density or `row_spacing = 0.0` can never
    /// crush high-contrast text and 2px borders into unreadable rows. Colors, the high-contrast
    /// flag, and the 2px border weight are never weakened.
    pub fn apply(self, palette: &mut NativeMenuPalette) {
        if let Some(value) = self
            .item_height
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            palette.item_height = value;
        }
        if let Some(value) = self
            .max_width
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            palette.max_width = value.max(palette.min_width);
        }
        if let Some(value) = self
            .icon_size
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            palette.icon_size = value;
        }
        if let Some(value) = self.row_gap.filter(|value| value.is_finite()) {
            palette.row_gap = value;
        }
        if !palette.high_contrast {
            if let Some(value) = self.corner_radius.filter(|v| v.is_finite()) {
                palette.corner_radius = PopupWindowAppearance::radius(value);
                palette.rounded_corners = palette.corner_radius != 0;
            }
            if let Some(shadow) = self.shadow {
                palette.shadow = shadow;
            }
        }
        if let Some(value) = self.opacity.filter(|value| value.is_finite()) {
            palette.opacity = value;
        }
        palette.opacity = if palette.opacity.is_finite() {
            palette.opacity.clamp(0.2, 1.0)
        } else {
            1.0
        };
        palette.row_gap = palette.row_gap.clamp(MIN_ROW_GAP, MAX_ROW_GAP);
        if palette.high_contrast {
            palette.opacity = 1.0;
            palette.background = palette.background.opaque();
            palette.item_height = palette.item_height.max(HIGH_CONTRAST_MIN_ITEM_HEIGHT);
            palette.row_gap = palette.row_gap.max(HIGH_CONTRAST_MIN_ROW_GAP);
        }
        palette.item_height = readable_item_height(palette.item_height, palette.font_size);
    }
}
