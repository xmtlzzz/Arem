use arem_core::{BackdropStyle, ThemeConfig, ThemePreset};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};

use super::*;
use crate::settings::Appearance;
use crate::theme::{ParsedTheme, parse_hex};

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

#[derive(Default)]
pub(super) struct ThemeControls {
    sliders: HashMap<&'static str, (Entity<SliderState>, Subscription)>,
}

#[derive(Clone, Copy)]
enum Metric {
    Opacity,
    Radius,
    Min,
    Max,
    Row,
    Font,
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
                26.0,
                56.0,
                1.0,
                theme.item_height,
            ),
            Self::Font => (
                "font-size",
                Text::FontSize,
                10.0,
                24.0,
                1.0,
                theme.font_size,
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
            Self::Row => appearance.item_height = value,
            Self::Font => theme.font_size = value,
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
        let theme = &settings.core.theme;
        let parsed = ParsedTheme::new(theme, &settings.appearance);
        let palette = StudioPalette::new(cx);

        // 1. Visual Theme Preset Gallery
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
                            let sample = if preset == ThemePreset::Custom {
                                parsed
                            } else {
                                ParsedTheme::new(
                                    &ThemeConfig::from_preset(preset),
                                    &Appearance::default(),
                                )
                            };
                            div()
                                .id(("theme-preset", index))
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .w(px(150.))
                                .p(px(9.))
                                .rounded(px(9.))
                                .border_1()
                                .border_color(if active {
                                    palette.accent
                                } else {
                                    palette.border
                                })
                                .bg(if active {
                                    palette.accent_soft
                                } else {
                                    palette.surface_subtle
                                })
                                .cursor_pointer()
                                .hover(move |style| style.border_color(palette.accent))
                                .child(
                                    // Miniature Windows 11 context menu thumbnail
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(5.))
                                        .p(px(7.))
                                        .rounded(px(6.))
                                        .bg(sample.surface)
                                        .border_1()
                                        .border_color(sample.border)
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
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(if active {
                                                    palette.text
                                                } else {
                                                    palette.muted
                                                })
                                                .truncate()
                                                .child(t(label)),
                                        )
                                        .when(active, |row| {
                                            row.child(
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
                                            )
                                        }),
                                )
                                .on_click(cx.listener(move |studio, _, _, cx| {
                                    studio.edit(cx, |settings| {
                                        if preset == ThemePreset::Custom {
                                            settings.core.theme.preset = preset;
                                        } else {
                                            settings.core.theme = ThemeConfig::from_preset(preset);
                                            settings.appearance = Appearance::default();
                                        }
                                    });
                                    studio.clear_fields();
                                    studio.theme_controls = ThemeControls::default();
                                }))
                        }),
                );

        let presets = setting_group(
            t(Text::ThemePresets),
            Some(t(Text::ThemePresetsDesc).into()),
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

        let mut sliders = div().flex().flex_col().gap_4();
        for pair in [
            [Metric::Opacity, Metric::Radius],
            [Metric::Min, Metric::Max],
            [Metric::Row, Metric::Font],
        ] {
            sliders = sliders.child(div().flex().gap_5().children(pair.map(|metric| {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.theme_metric(metric, parsed, window, cx))
            })));
        }

        let material = setting_group(
            t(Text::MaterialAndSize),
            Some(t(Text::MaterialAndSizeDesc).into()),
            vec![
                backdrop_row.into_any_element(),
                shadow_row.into_any_element(),
                setting_block(sliders).into_any_element(),
            ],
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
        let behavior = setting_group(
            t(Text::MenuBehavior),
            Some(t(Text::MenuBehaviorDesc).into()),
            vec![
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

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.search_section(SearchTarget::ThemePresets, presets))
            .child(self.search_section(SearchTarget::ThemeMaterial, material))
            .child(self.search_section(SearchTarget::ThemeColors, colors))
            .child(self.search_section(SearchTarget::ThemeBehavior, behavior))
    }

    fn theme_metric(
        &mut self,
        metric: Metric,
        parsed: ParsedTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = StudioPalette::new(cx);
        let (key, label, min, max, step, value) = metric.properties(parsed);
        let label = label.get(self.locale(cx));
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
                            studio.edit(cx, |settings| metric.write(settings, *value));
                        });
                    }
                });
            (slider, subscription)
        });
        if slider.read(cx).value() != SliderValue::Single(value) {
            slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
        }
        let text = match metric {
            Metric::Opacity => format!("{:.0}%", value * 100.),
            _ => format!("{value:.0} px"),
        };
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
