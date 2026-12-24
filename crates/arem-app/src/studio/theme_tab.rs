use arem_core::{
    BackdropStyle, IconSourceKind, MenuIconData, MenuIconRef, MenuItemRule, ThemeConfig,
    ThemePreset,
};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};

use super::*;
use crate::icon_cache::{
    IconPack, PackAudit, PackIssueReason, audit_pack, menu_icon, resolve_icon_summary,
};
use crate::theme::{ParsedTheme, parse_hex};
use arem_runtime::settings::{Appearance, IconVariant, MAX_SUBMENU_DELAY_MS, MenuDensity};

const PRESETS: [(ThemePreset, Text); 5] = [
    (ThemePreset::DarkFluent, Text::DarkFluent),
    (ThemePreset::LightFluent, Text::LightFluent),
    (ThemePreset::NilesoftDark, Text::NilesoftDark),
    (ThemePreset::MidnightGlass, Text::MidnightGlass),
    (ThemePreset::Custom, Text::Custom),
];
const BACKDROPS: [(BackdropStyle, Text); 4] = [
    (BackdropStyle::Acrylic, Text::Acrylic),
    (BackdropStyle::Mica, Text::Mica),
    (BackdropStyle::Transparent, Text::Transparent),
    (BackdropStyle::Solid, Text::Solid),
];
const ACCENTS: [(&str, Text); 6] = [
    ("#60CDFF", Text::IceBlue),
    ("#73A8FF", Text::Cornflower),
    ("#A9A0FF", Text::Violet),
    ("#69D5AA", Text::Mint),
    ("#E9A977", Text::Amber),
    ("#EE9AC2", Text::Rose),
];
const FONT_SIZE_PRESETS: [(u8, &str); 5] = [
    (12, "12 px"),
    (13, "13 px"),
    (14, "14 px"),
    (16, "16 px"),
    (18, "18 px"),
];
const MIN_FONT_SIZE: f32 = 9.0;
const MAX_FONT_SIZE: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FontSizeChoice {
    System,
    Px(u8),
}

pub(super) fn apply_theme_preset(settings: &mut Settings, preset: ThemePreset) {
    if preset == ThemePreset::Custom {
        settings.core.theme.preset = preset;
        return;
    }
    let follow_system_font_size = settings.core.theme.follow_system_font_size;
    let font_size = settings.core.theme.font_size;
    settings.core.theme = ThemeConfig::from_preset(preset);
    settings.core.theme.follow_system_font_size = follow_system_font_size;
    settings.core.theme.font_size = font_size;
    // Switching backgrounds should keep the selected pack and let automatic
    // variants follow the new surface.
    settings.appearance = Appearance {
        icon_pack: std::mem::take(&mut settings.appearance.icon_pack),
        icon_size: settings.appearance.icon_size,
        icon_variant: settings.appearance.icon_variant,
        ..Default::default()
    };
}

fn apply_font_size_choice(settings: &mut Settings, choice: FontSizeChoice) {
    match choice {
        FontSizeChoice::System => settings.core.theme.follow_system_font_size = true,
        FontSizeChoice::Px(size) => {
            settings.core.theme.follow_system_font_size = false;
            settings.core.theme.font_size = f32::from(size);
        }
    }
}

fn apply_font_slider(settings: &mut Settings, value: f32) {
    settings.core.theme.follow_system_font_size = false;
    settings.core.theme.font_size = value.round().clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
}

fn format_points(px: f32) -> String {
    let pt = px * 0.75;
    if (pt - pt.round()).abs() < 0.05 {
        format!("{pt:.0}")
    } else {
        format!("{pt:.1}")
    }
}

#[derive(Default)]
pub(super) struct ThemeControls {
    sliders: HashMap<&'static str, (Entity<SliderState>, Subscription)>,
    audit: Option<(String, bool, PackAudit)>,
}

impl ThemeControls {
    fn pack_audit(&mut self, appearance: &Appearance, dark: bool) -> PackAudit {
        let name = appearance.icon_pack.trim().to_owned();
        if name.is_empty() {
            return PackAudit::default();
        }
        if let Some((cached_name, cached_dark, audit)) = &self.audit
            && cached_name == &name
            && *cached_dark == dark
        {
            return audit.clone();
        }
        let audit = audit_pack(appearance, dark);
        self.audit = Some((name, dark, audit.clone()));
        audit
    }
}

fn native_sample(cx: &mut gpui_kit::App) -> Option<Arc<gpui_kit::Image>> {
    const SIDE: u32 = 8;
    let mut rgba = vec![0u8; usize::try_from(SIDE * SIDE * 4).ok()?];
    for y in 1..SIDE - 1 {
        for x in 1..SIDE - 1 {
            let offset = usize::try_from((y * SIDE + x) * 4).ok()?;
            rgba[offset..offset + 4].copy_from_slice(&[0x60, 0xc7, 0xff, 0xff]);
        }
    }
    let data = MenuIconData::from_rgba(SIDE, SIDE, &rgba)?;
    crate::icon_cache::native_icon(&data, cx)
}

fn source_tile(label: &'static str, sample: AnyElement, theme: ParsedTheme) -> Div {
    div()
        .flex_1()
        .min_w(px(96.))
        .flex()
        .items_center()
        .gap(px(7.))
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(sample),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .font_medium()
                .text_color(theme.text)
                .child(label),
        )
}

fn issue_row(location: String, reason: impl Into<SharedString>, palette: StudioPalette) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .child(
            div()
                .size(px(5.))
                .rounded_full()
                .bg(palette.warning)
                .flex_shrink_0(),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(palette.text)
                .child(location),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(palette.warning)
                .child(reason.into()),
        )
}

fn source_label(source: IconSourceKind, zh: bool) -> &'static str {
    match source {
        IconSourceKind::IconPack => {
            if zh {
                "图标包"
            } else {
                "Pack"
            }
        }
        IconSourceKind::CustomFile => {
            if zh {
                "自定义文件"
            } else {
                "Custom file"
            }
        }
        IconSourceKind::AppInferred => {
            if zh {
                "应用推断"
            } else {
                "App"
            }
        }
        IconSourceKind::Native => {
            if zh {
                "原生"
            } else {
                "Native"
            }
        }
        IconSourceKind::BuiltIn => {
            if zh {
                "内置"
            } else {
                "Built-in"
            }
        }
        IconSourceKind::None => {
            if zh {
                "无"
            } else {
                "None"
            }
        }
    }
}

fn pack_issue_reason(reason: &PackIssueReason, zh: bool) -> &'static str {
    match reason {
        PackIssueReason::PackMissing => {
            if zh {
                "图标包目录不存在"
            } else {
                "Pack folder missing"
            }
        }
        PackIssueReason::InvalidPackName => {
            if zh {
                "图标包名称无效"
            } else {
                "Invalid pack name"
            }
        }
        PackIssueReason::EmptyPack => {
            if zh {
                "图标包为空"
            } else {
                "Pack is empty"
            }
        }
        PackIssueReason::CorruptOrUnsupportedFile => {
            if zh {
                "文件损坏或格式不受支持"
            } else {
                "Corrupt or unsupported file"
            }
        }
        PackIssueReason::OversizedOrUnsafeFile => {
            if zh {
                "文件过大或不安全"
            } else {
                "Oversized or unsafe file"
            }
        }
    }
}

fn missing_custom_icons(
    items: &[MenuItemRule],
    pack_keys: &[String],
) -> Vec<(String, String, IconSourceKind)> {
    fn visit(
        items: &[MenuItemRule],
        pack_keys: &[String],
        found: &mut Vec<(String, String, IconSourceKind)>,
    ) {
        for item in items {
            if let Some(file) = item
                .icon
                .as_deref()
                .map(str::trim)
                .filter(|key| MenuIconRef::is_file_path(key))
            {
                let summary = resolve_icon_summary(
                    &MenuIconRef {
                        key: Some(file.to_owned()),
                        ..Default::default()
                    },
                    pack_keys,
                );
                let source = summary.source;
                if summary.fell_back_to_original
                    && let Some(target) = summary.missing_target
                    && !found.iter().any(|(_, existing, _)| existing == &target)
                {
                    let label = if item.title.trim().is_empty() {
                        item.id.clone()
                    } else {
                        item.title.clone()
                    };
                    found.push((label, target, source));
                }
            }
            visit(&item.children, pack_keys, found);
        }
    }

    let mut found = Vec::new();
    visit(items, pack_keys, &mut found);
    found
}

#[derive(Clone, Copy)]
enum Metric {
    Opacity,
    Radius,
    Min,
    Max,
    Row,
}

impl Metric {
    fn properties(self, theme: ParsedTheme) -> (&'static str, Text, f32, f32, f32, f32) {
        match self {
            Self::Opacity => ("opacity", Text::Opacity, 0.2, 1.0, 0.01, theme.opacity),
            Self::Radius => (
                "corner-radius",
                Text::CornerRadius,
                0.0,
                24.0,
                1.0,
                theme.corner_radius,
            ),
            Self::Min => (
                "min-width",
                Text::MenuMinWidth,
                208.0,
                600.0,
                1.0,
                theme.min_width,
            ),
            Self::Max => (
                "max-width",
                Text::MenuMaxWidth,
                208.0,
                700.0,
                1.0,
                theme.max_width,
            ),
            Self::Row => (
                "item-height",
                Text::RowHeight,
                24.0,
                56.0,
                1.0,
                theme.item_height,
            ),
        }
    }

    fn write(self, settings: &mut Settings, value: f32) {
        let theme = &mut settings.core.theme;
        let appearance = &mut settings.appearance;
        match self {
            Self::Opacity => appearance.opacity = Some((value * 100.).round() / 100.),
            Self::Radius => {
                appearance.corner_radius = Some(value);
                theme.rounded_corners = value > 0.;
            }
            Self::Min => {
                theme.min_width = value;
                appearance.menu_max_width = appearance.menu_max_width.max(value);
            }
            Self::Max => {
                appearance.menu_max_width = value.max(ParsedTheme::new(theme, appearance).min_width)
            }
            Self::Row => {
                appearance.item_height =
                    (value - appearance.density.row_height_delta()).clamp(20.0, 60.0);
            }
        }
        theme.preset = ThemePreset::Custom;
    }
}

#[derive(Clone, Copy)]
enum Color {
    Surface,
    Accent,
    Text,
    Border,
    Muted,
    Hover,
}

impl Color {
    fn properties(self, theme: &ThemeConfig) -> (&'static str, Text, &str) {
        match self {
            Self::Surface => ("color-surface", Text::SurfaceColor, &theme.background),
            Self::Accent => ("color-accent", Text::AccentColor, &theme.accent),
            Self::Text => ("color-text", Text::ForegroundColor, &theme.foreground),
            Self::Border => ("color-border", Text::BorderColor, &theme.border),
            Self::Muted => ("color-muted", Text::MutedColor, &theme.muted),
            Self::Hover => ("color-hover", Text::HoverColor, &theme.hover),
        }
    }

    fn write(self, config: &mut ThemeConfig, value: String) {
        match self {
            Self::Surface => config.background = value,
            Self::Accent => config.accent = value,
            Self::Text => config.foreground = value,
            Self::Border => config.border = value,
            Self::Muted => config.muted = value,
            Self::Hover => config.hover = value,
        }
        config.preset = ThemePreset::Custom;
    }
}

impl StudioView {
    pub(super) fn theme_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let settings = self.state.read(cx).draft.clone();
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let zh = locale == UiLocale::ZhCn;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let theme = &settings.core.theme;
        let parsed = ParsedTheme::new(theme, &settings.appearance);
        let palette = StudioPalette::new(cx);
        let sub_tabs = sub_tab_bar(
            "theme-sub-tabs",
            &[
                (ThemeSubTab::Appearance, tr("主题与字体", "Theme & Font")),
                (
                    ThemeSubTab::ColorsAndLayout,
                    tr("尺寸与配色", "Layout & Colors"),
                ),
                (ThemeSubTab::Icons, tr("图标样式", "Icons")),
            ],
            self.theme_sub_tab,
            |studio, next, _, cx| {
                studio.theme_sub_tab = next;
                studio.editor_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            },
            cx,
        );
        let restore = Button::new("theme-restore-defaults")
            .small()
            .ghost()
            .icon(IconName::RotateCcw)
            .label(tr("恢复默认", "Restore defaults"))
            .tooltip(tr(
                "恢复默认主题与交互设置",
                "Restore the default theme and interaction settings",
            ))
            .on_click(cx.listener(|studio, _, _, cx| {
                studio.edit(cx, |settings| settings.reset_theme_and_interaction());
                studio.clear_fields();
                studio.theme_controls = ThemeControls::default();
                cx.notify();
            }));

        // 1. Visual Theme Preset Gallery
        let preset_hover = motion::HoverTracker::new("theme-preset-hover", window, cx);
        let preset_hovered = preset_hover.hovered(cx);
        let preset_cards =
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.))
                .children(
                    PRESETS
                        .into_iter()
                        .enumerate()
                        .map(|(index, (preset, label))| {
                            let active = theme.preset == preset;
                            let hovered = preset_hovered == Some(index) && !active;
                            let sample = if preset == ThemePreset::Custom {
                                parsed
                            } else {
                                ParsedTheme::new(
                                    &ThemeConfig::from_preset(preset),
                                    &Appearance::default(),
                                )
                            };
                            let selection_epoch = motion::change_epoch(
                                format!("theme-preset-selection-{index}"),
                                active,
                                window,
                                cx,
                            );
                            let border = if active {
                                palette.accent
                            } else if hovered {
                                palette.accent.opacity(0.55)
                            } else {
                                palette.border
                            };
                            let surface = if active {
                                palette.accent_soft
                            } else {
                                palette.surface_subtle
                            };
                            let label_element = motion::animated_text_color(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_semibold()
                                    .truncate()
                                    .child(t(label)),
                                format!("theme-preset-label-{index}"),
                                selection_epoch,
                                if active { palette.muted } else { palette.text },
                                if active { palette.text } else { palette.muted },
                            );
                            let mut card = div()
                                .id(("theme-preset", index))
                                .relative()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .w(px(150.))
                                .p(px(9.))
                                .rounded(px(10.))
                                .border_1()
                                .border_color(border)
                                .bg(surface)
                                .when(active, |card| card.shadow(pill_shadow(palette.is_dark)))
                                .cursor_pointer()
                                .active(move |style| style.bg(palette.accent.opacity(0.18)))
                                .on_hover(preset_hover.bind(index))
                                .on_click(cx.listener(move |studio, _, _, cx| {
                                    studio
                                        .edit(cx, |settings| apply_theme_preset(settings, preset));
                                    studio.clear_fields();
                                    studio.theme_controls = ThemeControls::default();
                                }));
                            if hovered {
                                card = card.child(motion::hover_layer(
                                    format!("theme-preset-hover-{index}"),
                                    palette.hover.opacity(0.55),
                                    px(10.),
                                ));
                            }
                            card = card
                                .child(
                                    // Miniature Windows 11 context menu thumbnail
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(5.))
                                        .p(px(7.))
                                        .rounded(px(7.))
                                        .bg(sample.surface)
                                        .border_1()
                                        .border_color(sample.border)
                                        .shadow(pill_shadow(palette.is_dark))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .pb(px(4.))
                                                .border_b_1()
                                                .border_color(sample.border)
                                                .child(
                                                    div()
                                                        .size(px(6.))
                                                        .rounded(px(2.))
                                                        .bg(sample.muted.opacity(0.6)),
                                                )
                                                .child(
                                                    div()
                                                        .size(px(6.))
                                                        .rounded(px(2.))
                                                        .bg(sample.muted.opacity(0.45)),
                                                )
                                                .child(
                                                    div()
                                                        .size(px(6.))
                                                        .rounded(px(2.))
                                                        .bg(sample.muted.opacity(0.35)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .px(px(5.))
                                                .py(px(3.))
                                                .rounded(px(4.))
                                                .bg(sample.hover)
                                                .child(
                                                    div()
                                                        .w(px(2.))
                                                        .h(px(10.))
                                                        .rounded_full()
                                                        .bg(sample.accent),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.))
                                                        .font_medium()
                                                        .text_color(sample.text)
                                                        .child("Aa"),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .h(px(3.))
                                                        .rounded_full()
                                                        .bg(sample.text.opacity(0.35)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.))
                                                .px(px(5.))
                                                .child(
                                                    div()
                                                        .w(px(44.))
                                                        .h(px(3.))
                                                        .rounded_full()
                                                        .bg(sample.muted.opacity(0.45)),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .px(px(2.))
                                        .child(label_element)
                                        .when(active, |row| {
                                            row.child(motion::enter_slide_fade(
                                                div()
                                                    .size(px(15.))
                                                    .rounded_full()
                                                    .bg(palette.accent)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_shrink_0()
                                                    .child(
                                                        Icon::new(IconName::Check)
                                                            .size(px(10.))
                                                            .text_color(white()),
                                                    ),
                                                format!("theme-preset-check-{index}"),
                                                1,
                                                point(px(-4.), px(0.)),
                                                0.0,
                                            ))
                                        }),
                                );
                            card
                        }),
                );

        let presets = setting_group_with_header(
            t(Text::ThemePresets),
            Some(t(Text::ThemePresetsDesc).into()),
            restore,
            vec![setting_block(preset_cards).into_any_element()],
            cx,
        );

        // 2. Material & Dimensions
        let backdrop_row = setting_row(
            t(Text::WindowBackground),
            None,
            segmented_control(
                "menu-backdrop",
                &option_labels(locale, BACKDROPS),
                theme.backdrop,
                |studio, backdrop, _, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.theme.backdrop = backdrop;
                        settings.core.theme.preset = ThemePreset::Custom;
                    })
                },
                cx,
            ),
            cx,
        );

        let shadow_row = setting_row(
            t(Text::Shadow),
            Some(t(Text::ShadowDesc).into()),
            Switch::new("theme-shadow")
                .small()
                .checked(settings.appearance.shadow)
                .color(palette.accent)
                .accessibility_label(t(Text::Shadow))
                .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                    studio.edit(cx, |settings| {
                        settings.appearance.shadow = *checked;
                        settings.core.theme.preset = ThemePreset::Custom;
                    });
                })),
            cx,
        );

        let system_font = arem_win::native_menu::system_menu_font_info();
        let system_size = system_font.logical_size_px.clamp(9.0, 24.0);
        let system_points = format_points(system_size);
        let follow_description = if zh {
            format!(
                "当前系统：{} · {:.0} px ({} pt)",
                system_font.face, system_size, system_points
            )
        } else {
            format!(
                "System: {} · {:.0} px ({} pt)",
                system_font.face, system_size, system_points
            )
        };
        let follow_switch = Switch::new("theme-follow-system-font")
            .small()
            .checked(theme.follow_system_font_size)
            .color(palette.accent)
            .accessibility_label(t(Text::FollowSystemFontSize))
            .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                studio.edit(cx, |settings| {
                    settings.core.theme.follow_system_font_size = *checked;
                });
            }));
        let mut font_choices = Vec::with_capacity(FONT_SIZE_PRESETS.len() + 1);
        font_choices.push((FontSizeChoice::System, t(Text::FollowSystem)));
        for (size, label) in FONT_SIZE_PRESETS {
            font_choices.push((FontSizeChoice::Px(size), label));
        }
        let selected_font_choice = if theme.follow_system_font_size {
            FontSizeChoice::System
        } else {
            let rounded = parsed.font_size.round();
            let size = rounded as u8;
            if (parsed.font_size - rounded).abs() < 0.01
                && FONT_SIZE_PRESETS.iter().any(|(preset, _)| *preset == size)
            {
                FontSizeChoice::Px(size)
            } else {
                FontSizeChoice::Px(0)
            }
        };
        let font_size_choices = segmented_control(
            "font-size-preset",
            &font_choices,
            selected_font_choice,
            |studio, choice, _, cx| {
                studio.edit(cx, |settings| apply_font_size_choice(settings, choice));
            },
            cx,
        );
        let font_value_text: SharedString = if theme.follow_system_font_size {
            format!("{:.0} px · {}", parsed.font_size, tr("系统", "System")).into()
        } else {
            format!("{:.0} px", parsed.font_size).into()
        };
        let font_slider = self.theme_slider(
            "font-size",
            t(Text::FontSize).into(),
            MIN_FONT_SIZE,
            MAX_FONT_SIZE,
            1.0,
            parsed.font_size,
            font_value_text,
            window,
            cx,
            apply_font_slider,
        );
        let typography = setting_block(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text)
                                .child(t(Text::Typography)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(t(Text::TypographyDesc)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(palette.text)
                                        .child(t(Text::FollowSystemFontSize)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.muted)
                                        .child(follow_description),
                                ),
                        )
                        .child(follow_switch),
                )
                .child(div().w_full().h(px(1.)).bg(palette.divider))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(font_size_choices)
                        .child(font_slider),
                ),
        );

        let mut sliders = div().flex().flex_col().gap_4();
        for pair in [
            [Metric::Opacity, Metric::Radius],
            [Metric::Min, Metric::Max],
        ] {
            sliders = sliders.child(div().flex().gap_5().children(pair.map(|metric| {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.theme_metric(metric, parsed, window, cx))
            })));
        }
        sliders = sliders.child(
            div()
                .flex()
                .gap_5()
                .child(div().flex_1().min_w_0().child(self.theme_metric(
                    Metric::Row,
                    parsed,
                    window,
                    cx,
                ))),
        );

        let material = setting_group(
            t(Text::MaterialAndSize),
            Some(t(Text::MaterialAndSizeDesc).into()),
            vec![
                typography.into_any_element(),
                backdrop_row.into_any_element(),
                shadow_row.into_any_element(),
            ],
            cx,
        );
        let dimensions = setting_group(
            tr("尺寸与布局", "Dimensions & Layout"),
            Some(
                tr(
                    "调整菜单不透明度、圆角、宽度与行距",
                    "Adjust menu opacity, corner radius, width and row spacing",
                )
                .into(),
            ),
            vec![setting_block(sliders).into_any_element()],
            cx,
        );

        // 3. Menu Colors with live preview swatches
        let swatches = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children(ACCENTS.into_iter().enumerate().map(|(index, (hex, name))| {
                let active = theme.accent.eq_ignore_ascii_case(hex);
                let name = t(name);
                div()
                    .id(("accent-swatch", index))
                    .size(px(22.))
                    .rounded_full()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if active { palette.text } else { palette.border })
                    .bg(parse_hex(hex).unwrap_or(palette.accent))
                    .hover(move |style| style.border_color(palette.text))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx)
                    })
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        studio.edit(cx, |settings| {
                            Color::Accent.write(&mut settings.core.theme, hex.into())
                        });
                        studio.fields.remove("color-accent");
                    }))
            }));

        let accent_row = setting_row(t(Text::QuickAccents), None, swatches, cx);

        let mut color_grid = div().flex().flex_col().gap_3();
        for pair in [
            [Color::Surface, Color::Accent],
            [Color::Text, Color::Border],
            [Color::Muted, Color::Hover],
        ] {
            color_grid = color_grid.child(div().flex().gap_4().children(pair.map(|color| {
                let (key, label, value) = color.properties(theme);
                let parsed_color = parse_hex(value);
                let swatch = div()
                    .size(px(28.))
                    .mb(px(1.))
                    .rounded(px(6.))
                    .flex_shrink_0()
                    .border_1()
                    .border_color(palette.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(parsed_color, |box_el, swatch_color| box_el.bg(swatch_color))
                    .when(parsed_color.is_none(), |box_el| {
                        box_el
                            .bg(palette.surface_subtle)
                            .text_xs()
                            .text_color(palette.warning)
                            .child("?")
                    });
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().flex().items_end().gap_2().child(swatch).child(
                        div().flex_1().min_w_0().child(self.form_input(
                            FieldSpec::new(key, t(label), value).placeholder("#RRGGBB / #RRGGBBAA"),
                            window,
                            cx,
                            move |studio, value, cx| {
                                studio.edit(cx, |settings| {
                                    color.write(&mut settings.core.theme, value)
                                })
                            },
                        )),
                    ))
                    .when(parsed_color.is_none(), |field| {
                        field.child(
                            div()
                                .text_xs()
                                .text_color(palette.warning)
                                .child(t(Text::HexColorHint)),
                        )
                    })
            })));
        }

        let colors = setting_group(
            t(Text::MenuColors),
            Some(t(Text::MenuColorsDesc).into()),
            vec![
                accent_row.into_any_element(),
                setting_block(color_grid).into_any_element(),
            ],
            cx,
        );

        // 4. Menu Behavior
        let density = setting_row(
            tr("显示密度", "Display density"),
            Some(
                tr(
                    "调整菜单行高与默认行距",
                    "Adjusts row height and the default row gap",
                )
                .into(),
            ),
            segmented_control(
                "menu-density",
                &[
                    (MenuDensity::Compact, tr("紧凑", "Compact")),
                    (MenuDensity::Standard, tr("标准", "Standard")),
                    (MenuDensity::Comfortable, tr("宽松", "Comfortable")),
                ],
                settings.appearance.density,
                |studio, density, _, cx| {
                    studio.edit(cx, |settings| settings.appearance.density = density)
                },
                cx,
            ),
            cx,
        );
        let delay = self.theme_slider(
            "submenu-delay",
            tr("子菜单展开延时 (ms)", "Submenu hover delay (ms)").into(),
            0.0,
            MAX_SUBMENU_DELAY_MS as f32,
            10.0,
            parsed.submenu_delay_ms as f32,
            format!("{} ms", parsed.submenu_delay_ms).into(),
            window,
            cx,
            |settings, value| {
                settings.appearance.submenu_delay_ms =
                    value.round().clamp(0.0, MAX_SUBMENU_DELAY_MS as f32) as u32;
            },
        );
        let delay = div().flex().flex_col().gap(px(4.)).child(delay).child(
            div().text_size(px(11.)).text_color(palette.muted).child(tr(
                "键盘方向键立即展开，仅影响鼠标悬停",
                "Keyboard expands immediately; mouse hover only",
            )),
        );
        let row_gap = self.theme_slider(
            "row-gap",
            tr("紧凑行距 (px)", "Row spacing (px)").into(),
            0.0,
            8.0,
            1.0,
            parsed.row_gap,
            format!("{:.0} px", parsed.row_gap).into(),
            window,
            cx,
            |settings, value| {
                settings.appearance.row_spacing = Some(value.round().clamp(0.0, 8.0));
            },
        );
        let timing = setting_block(
            div()
                .flex()
                .flex_wrap()
                .gap_5()
                .child(div().flex_1().min_w(px(180.)).child(delay))
                .child(div().flex_1().min_w(px(180.)).child(row_gap)),
        );
        let behavior = setting_group(
            t(Text::MenuBehavior),
            Some(t(Text::MenuBehaviorDesc).into()),
            vec![
                density.into_any_element(),
                timing.into_any_element(),
                setting_row(
                    t(Text::ShowQuickActions),
                    Some(t(Text::ShowQuickActionsDesc).into()),
                    Switch::new("theme-quick-bar")
                        .small()
                        .checked(settings.core.behavior.show_quick_actions)
                        .color(palette.accent)
                        .accessibility_label(t(Text::ShowQuickActions))
                        .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                            studio.edit(cx, |settings| {
                                settings.core.behavior.show_quick_actions = *checked
                            });
                        })),
                    cx,
                )
                .into_any_element(),
                setting_row(
                    t(Text::TypeToSearch),
                    Some(t(Text::TypeToSearchDesc).into()),
                    Switch::new("theme-search")
                        .small()
                        .checked(settings.core.behavior.enable_search)
                        .color(palette.accent)
                        .accessibility_label(t(Text::TypeToSearch))
                        .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                            studio.edit(cx, |settings| {
                                settings.core.behavior.enable_search = *checked
                            });
                        })),
                    cx,
                )
                .into_any_element(),
            ],
            cx,
        );

        let icon_settings = self.icon_settings(&settings, parsed, window, cx);
        let body = match self.theme_sub_tab {
            ThemeSubTab::Appearance => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.search_section(SearchTarget::ThemePresets, presets))
                .child(self.search_section(SearchTarget::ThemeMaterial, material)),
            ThemeSubTab::ColorsAndLayout => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(dimensions)
                .child(self.search_section(SearchTarget::ThemeColors, colors))
                .child(self.search_section(SearchTarget::ThemeBehavior, behavior)),
            ThemeSubTab::Icons => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.search_section(SearchTarget::ThemeIcons, icon_settings)),
        };
        let body_epoch =
            motion::change_epoch("theme-sub-tab-enter", self.theme_sub_tab, window, cx);
        let body = motion::enter_on_epoch(
            body,
            "theme-sub-tab-body",
            body_epoch,
            motion::EnterFrom::Bottom,
        );
        div().flex().flex_col().gap_5().child(sub_tabs).child(body)
    }

    fn icon_settings(
        &mut self,
        settings: &Settings,
        theme: ParsedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let zh = self.locale(cx) == UiLocale::ZhCn;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let palette = StudioPalette::new(cx);
        let appearance = &settings.appearance;
        let pack = IconPack::new(appearance, theme);
        let images = pack.as_ref().and_then(|pack| pack.images(window, cx));
        let status = match &images {
            _ if appearance.icon_pack.trim().is_empty() => {
                tr("使用内置图标", "Built-in icons").to_owned()
            }
            _ if pack.is_none() => tr(
                "包名仅支持字母、数字、下划线和连字符，最长 96 字节",
                "Use letters, digits, _ or - (96 bytes max)",
            )
            .to_owned(),
            None => tr("正在载入…", "Loading…").to_owned(),
            Some(items) if items.is_empty() => tr(
                "未找到可用图标，已回退到默认图标",
                "No usable icons found. Using defaults.",
            )
            .to_owned(),
            Some(items) => format!("{} {}", items.len(), tr("个图标已载入", "icons loaded")),
        };
        let name = self.form_input(
            FieldSpec::new(
                "theme-icon-pack",
                tr("图标包文件夹名", "Pack folder name"),
                &appearance.icon_pack,
            )
            .placeholder(tr(
                "示例 Ocean，留空使用内置图标",
                "Try Ocean or leave blank for defaults",
            )),
            window,
            cx,
            |studio, value, cx| studio.edit(cx, |settings| settings.appearance.icon_pack = value),
        );
        let preview =
            div()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(6.))
                .p_2()
                .bg(theme.surface)
                .text_xs()
                .text_color(theme.text)
                .children(images.iter().flat_map(|items| items.iter().take(6)).map(
                    |(key, image)| {
                        let key = key.clone();
                        div()
                            .id(SharedString::from(format!("sample-{key}")))
                            .child(menu_icon(image.clone()).size(px(theme.icon_size)))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(key.clone())
                                    .build(window, cx)
                            })
                    },
                ))
                .child(status);
        let pack_available = pack.is_some();
        let reload = Button::new("reload-icon-pack")
            .small()
            .ghost()
            .icon(IconName::RefreshCw)
            .label(tr("重新加载", "Reload"))
            .disabled(!pack_available)
            .on_click(cx.listener(move |studio, _, _, cx| {
                if let Some(pack) = &pack {
                    pack.reload(cx);
                }
                studio.theme_controls.audit = None;
                cx.notify();
            }));
        let variants = segmented_control(
            "icon-variant",
            &[
                (IconVariant::Auto, tr("跟随背景", "Auto")),
                (IconVariant::Light, tr("浅色", "Light")),
                (IconVariant::Dark, tr("深色", "Dark")),
            ],
            appearance.icon_variant,
            |studio, value, _, cx| {
                studio.edit(cx, |settings| settings.appearance.icon_variant = value)
            },
            cx,
        );
        let sizes = segmented_control(
            "icon-size",
            &[(12, "12"), (14, "14"), (16, "16"), (18, "18"), (20, "20")],
            theme.icon_size as u8,
            |studio, value, _, cx| {
                studio.edit(cx, |settings| settings.appearance.icon_size = value)
            },
            cx,
        );
        let source_switch = Switch::new("theme-icon-source-preview")
            .small()
            .checked(appearance.icon_source_preview)
            .color(palette.accent)
            .accessibility_label(tr(
                "多来源图标与缺失预览",
                "Multi-source & missing-icon preview",
            ))
            .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                studio.edit(cx, |settings| {
                    settings.appearance.icon_source_preview = *checked;
                });
                studio.theme_controls.audit = None;
            }));
        let pack_sample = images
            .as_ref()
            .and_then(|items| items.values().next().cloned());
        let source_panel = if appearance.icon_source_preview {
            Some(self.icon_source_preview(settings, theme, pack_sample, palette, cx))
        } else {
            None
        };
        let mut rows = vec![
            setting_block(div().flex().flex_col().gap_2().child(name).child(preview))
                .into_any_element(),
            setting_row(tr("图标版本", "Icon variant"), None, variants, cx).into_any_element(),
            setting_row(tr("图标大小 (px)", "Icon size (px)"), None, sizes, cx).into_any_element(),
            setting_row(
                tr(
                    "多来源图标与缺失预览",
                    "Multi-source & missing-icon preview",
                ),
                Some(
                    tr(
                        "显示来源徽标、图标包审计与自动回退提示",
                        "Show source badges, pack audit, and fallback notices",
                    )
                    .into(),
                ),
                source_switch,
                cx,
            )
            .into_any_element(),
        ];
        if let Some(panel) = source_panel {
            rows.push(setting_block(panel).into_any_element());
        }
        setting_group_with_header(
            tr("菜单图标", "Menu icons"),
            Some(tr(
                r"仅使用可信图标包。将 copy.svg、copy.light.png 或 copy.dark.ico 等放入 %APPDATA%\Arem\icons\Ocean。",
                r"Use trusted packs only. Place copy.svg, copy.light.png or copy.dark.ico in %APPDATA%\Arem\icons\Ocean.",
            ).into()),
            reload,
            rows,
            cx,
        )
    }

    fn icon_source_preview(
        &mut self,
        settings: &Settings,
        theme: ParsedTheme,
        pack_sample: Option<Arc<gpui_kit::RenderImage>>,
        palette: StudioPalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let zh = self.locale(cx) == UiLocale::ZhCn;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let appearance = &settings.appearance;
        let audit = if appearance.icon_pack.trim().is_empty() {
            None
        } else {
            Some(
                self.theme_controls
                    .pack_audit(appearance, theme.dark_icons(appearance.icon_variant)),
            )
        };
        let pack_keys: &[String] = audit
            .as_ref()
            .map_or(&[], |audit| audit.loaded_keys.as_slice());
        let missing = missing_custom_icons(&settings.core.items, pack_keys);

        let native = native_sample(cx).map_or_else(
            || {
                Icon::new(IconName::AppWindow)
                    .size(px(18.))
                    .text_color(theme.text)
                    .into_any_element()
            },
            |image| menu_icon(image).size(px(20.)).into_any_element(),
        );
        let built_in = Icon::new(IconName::FileText)
            .size(px(18.))
            .text_color(theme.text)
            .into_any_element();
        let pack = pack_sample.map_or_else(
            || {
                Icon::new(IconName::Folder)
                    .size(px(18.))
                    .text_color(theme.muted)
                    .into_any_element()
            },
            |image| menu_icon(image).size(px(20.)).into_any_element(),
        );
        let app = Icon::new(IconName::AppWindow)
            .size(px(18.))
            .text_color(theme.text)
            .into_any_element();
        let samples = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(source_tile(tr("原生", "Native"), native, theme))
            .child(source_tile(tr("内置", "Built-in"), built_in, theme))
            .child(source_tile(tr("图标包", "Pack"), pack, theme))
            .child(source_tile(tr("应用推断", "App"), app, theme));

        let mut checks = div().flex().flex_col().gap_1();
        let mut problems = 0usize;
        if let Some(audit) = &audit {
            if !audit.loaded_keys.is_empty() {
                checks = checks.child(div().text_xs().text_color(palette.success).child(format!(
                    "{} {}",
                    audit.loaded_keys.len(),
                    tr("个图标可用", "icons available")
                )));
            }
            for issue in audit.issues.iter().take(6) {
                problems += 1;
                let location = issue.key.as_deref().map_or_else(
                    || issue.file.clone(),
                    |key| format!("{} · {key}", issue.file),
                );
                checks = checks.child(issue_row(
                    location,
                    pack_issue_reason(&issue.reason, zh),
                    palette,
                ));
            }
        }
        for (label, target, source) in missing.iter().take(6) {
            problems += 1;
            checks = checks.child(issue_row(
                format!("{label} · {target}"),
                format!(
                    "{} → {}",
                    tr("文件失效", "Missing or invalid"),
                    source_label(*source, zh),
                ),
                palette,
            ));
        }
        let hidden = audit
            .as_ref()
            .map_or(0, |audit| audit.issues.len().saturating_sub(6))
            + missing.len().saturating_sub(6);
        if hidden > 0 {
            checks = checks.child(
                div()
                    .text_size(px(11.))
                    .text_color(palette.muted)
                    .child(format!("+{hidden} {}", tr("更多问题", "more issues"))),
            );
        }
        checks = checks.child(if problems > 0 {
            div().text_xs().text_color(palette.warning).child(tr(
                "文件失效，已自动回退原图",
                "Missing or invalid — fell back to original",
            ))
        } else {
            div()
                .text_xs()
                .text_color(palette.success)
                .child(tr("所有图标源均可用", "All icon sources available"))
        });

        div()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(10.))
            .rounded(px(8.))
            .bg(palette.surface_subtle)
            .border_1()
            .border_color(palette.border)
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(palette.text)
                    .child(tr("图标来源预览", "Icon source preview")),
            )
            .child(samples)
            .child(div().text_size(px(11.)).text_color(palette.muted).child(tr(
                "深色表面上透明像素保持透明，不会绘制黑块。",
                "Transparent pixels stay transparent on dark surfaces — no black boxes.",
            )))
            .child(div().w_full().h(px(1.)).bg(palette.divider))
            .child(checks)
    }

    fn theme_metric(
        &mut self,
        metric: Metric,
        parsed: ParsedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (key, label, min, max, step, value) = metric.properties(parsed);
        let label = SharedString::from(label.get(self.locale(cx)));
        let text = match metric {
            Metric::Opacity => format!("{:.0}%", value * 100.),
            _ => format!("{value:.0} px"),
        };
        self.theme_slider(
            key,
            label,
            min,
            max,
            step,
            value,
            text.into(),
            window,
            cx,
            move |settings, value| metric.write(settings, value),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn theme_slider(
        &mut self,
        key: &'static str,
        label: SharedString,
        min: f32,
        max: f32,
        step: f32,
        value: f32,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
        write: impl Fn(&mut Settings, f32) + 'static,
    ) -> Div {
        let palette = StudioPalette::new(cx);
        let (slider, _) = self.theme_controls.sliders.entry(key).or_insert_with(|| {
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(step)
                    .default_value(value)
            });
            let subscription =
                cx.subscribe_in(&slider, window, move |studio, slider, event, _, cx| {
                    if let SliderEvent::Change(SliderValue::Single(value)) = event {
                        studio.continuous_edit(slider.entity_id(), cx, |studio, cx| {
                            studio.edit(cx, |settings| write(settings, *value));
                        });
                    }
                });
            (slider, subscription)
        });
        if slider.read(cx).value() != SliderValue::Single(value) {
            slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Label::new(label)
                            .id(SharedString::from(format!("theme-metric-label-{key}")))
                            .text_xs()
                            .font_medium(),
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(px(5.))
                            .bg(palette.surface_subtle)
                            .border_1()
                            .border_color(palette.border)
                            .text_size(px(11.))
                            .text_color(palette.text)
                            .child(text),
                    ),
            )
            .child(Slider::new(slider).horizontal())
    }
}

#[cfg(test)]
mod tests {
    use super::{FontSizeChoice, apply_font_size_choice, apply_font_slider, apply_theme_preset};
    use arem_core::{ThemePreset, UiLocale};
    use arem_runtime::settings::{IconVariant, Settings};

    #[test]
    fn preset_switch_preserves_font_controls_and_icon_settings() {
        let mut settings = Settings::new_config(UiLocale::ZhCn);
        settings.core.theme.preset = ThemePreset::Custom;
        settings.core.theme.follow_system_font_size = true;
        settings.core.theme.font_size = 17.0;
        settings.appearance.icon_pack = "Ocean".into();
        settings.appearance.icon_size = 18;
        settings.appearance.icon_variant = IconVariant::Light;

        apply_theme_preset(&mut settings, ThemePreset::MidnightGlass);
        assert_eq!(settings.core.theme.preset, ThemePreset::MidnightGlass);
        assert!(settings.core.theme.follow_system_font_size);
        assert_eq!(settings.core.theme.font_size, 17.0);
        assert_eq!(settings.appearance.icon_pack, "Ocean");
        assert_eq!(settings.appearance.icon_size, 18);
        assert_eq!(settings.appearance.icon_variant, IconVariant::Light);
    }

    #[test]
    fn font_choices_and_slider_toggle_system_mode_without_resetting_colors() {
        let mut settings = Settings::preset(UiLocale::EnUs);
        settings.core.theme.preset = ThemePreset::NilesoftDark;
        settings.core.theme.accent = "#123456".into();

        apply_font_size_choice(&mut settings, FontSizeChoice::Px(16));
        assert!(!settings.core.theme.follow_system_font_size);
        assert_eq!(settings.core.theme.font_size, 16.0);
        assert_eq!(settings.core.theme.preset, ThemePreset::NilesoftDark);
        assert_eq!(settings.core.theme.accent, "#123456");

        apply_font_size_choice(&mut settings, FontSizeChoice::System);
        assert!(settings.core.theme.follow_system_font_size);
        assert_eq!(settings.core.theme.font_size, 16.0);

        apply_font_slider(&mut settings, 15.0);
        assert!(!settings.core.theme.follow_system_font_size);
        assert_eq!(settings.core.theme.font_size, 15.0);
        assert_eq!(settings.core.theme.accent, "#123456");
    }
}
