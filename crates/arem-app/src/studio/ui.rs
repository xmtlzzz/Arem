use std::rc::Rc;

use arem_core::{TargetKind, UiLocale};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable, StyledExt, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::Text;
use super::StudioView;

#[derive(Clone, Copy)]
pub(super) struct StudioPalette {
    pub is_dark: bool,
    pub base: Hsla,
    pub sidebar: Hsla,
    pub raised: Hsla,
    pub surface_subtle: Hsla,
    pub preview: Hsla,
    pub preview_bottom: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub border: Hsla,
    pub divider: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
}

impl StudioPalette {
    pub(super) fn new(cx: &App) -> Self {
        let theme = Theme::global(cx);
        if theme.is_dark() {
            let accent: Hsla = rgb(0x60a5fa).into();
            Self {
                is_dark: true,
                base: rgb(0x141416).into(),
                sidebar: rgb(0x111113).into(),
                raised: rgb(0x1b1b1e).into(),
                surface_subtle: rgb(0x222226).into(),
                preview: rgb(0x1b1d24).into(),
                preview_bottom: rgb(0x121318).into(),
                hover: rgb(0x27272c).into(),
                active: rgb(0x2d2d33).into(),
                border: rgb(0x2a2a30).into(),
                divider: rgb(0x232328).into(),
                text: rgb(0xf4f4f6).into(),
                muted: rgb(0x9c9ca8).into(),
                subtle: rgb(0x71717d).into(),
                accent,
                accent_soft: accent.opacity(0.14),
                success: rgb(0x34d399).into(),
                warning: rgb(0xfbbf24).into(),
                danger: rgb(0xf87171).into(),
            }
        } else {
            let accent: Hsla = rgb(0x2563eb).into();
            Self {
                is_dark: false,
                base: rgb(0xf5f6f8).into(),
                sidebar: rgb(0xeeeff3).into(),
                raised: rgb(0xffffff).into(),
                surface_subtle: rgb(0xf1f2f6).into(),
                preview: rgb(0xe9edf5).into(),
                preview_bottom: rgb(0xdfe4ef).into(),
                hover: rgb(0xe7e9ef).into(),
                active: rgb(0xffffff).into(),
                border: rgb(0xe2e4e9).into(),
                divider: rgb(0xecedf2).into(),
                text: rgb(0x18181b).into(),
                muted: rgb(0x5c606d).into(),
                subtle: rgb(0x888d9b).into(),
                accent,
                accent_soft: accent.opacity(0.10),
                success: rgb(0x059669).into(),
                warning: rgb(0xd97706).into(),
                danger: rgb(0xdc2626).into(),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusTone {
    Success,
    Warning,
    Danger,
    Accent,
    Muted,
}

impl StatusTone {
    fn color(self, palette: StudioPalette) -> Hsla {
        match self {
            Self::Success => palette.success,
            Self::Warning => palette.warning,
            Self::Danger => palette.danger,
            Self::Accent => palette.accent,
            Self::Muted => palette.muted,
        }
    }
}

pub(super) fn status_badge(label: impl Into<SharedString>, tone: StatusTone, cx: &App) -> Div {
    let palette = StudioPalette::new(cx);
    let color = tone.color(palette);
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(color.opacity(if palette.is_dark { 0.13 } else { 0.10 }))
        .border_1()
        .border_color(color.opacity(if palette.is_dark { 0.25 } else { 0.22 }))
        .text_size(px(11.))
        .font_medium()
        .text_color(color)
        .child(div().size(px(5.)).rounded_full().bg(color).flex_shrink_0())
        .child(label.into())
}

pub(super) fn count_pill(label: impl Into<SharedString>, active: bool, cx: &App) -> Div {
    let palette = StudioPalette::new(cx);
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded_full()
        .text_size(px(10.))
        .font_medium()
        .bg(if active {
            palette.accent_soft
        } else {
            palette.surface_subtle
        })
        .text_color(if active { palette.accent } else { palette.subtle })
        .child(label.into())
}

pub(super) fn section_micro_label(label: impl Into<SharedString>, cx: &App) -> Div {
    let palette = StudioPalette::new(cx);
    div()
        .px_2()
        .pt_3()
        .pb_1()
        .text_size(px(11.))
        .font_semibold()
        .text_color(palette.subtle)
        .child(label.into())
}

/// Argus/Arke signature settings section: heading sits cleanly above a rounded
/// neutral surface card whose child rows are separated by delicate 1px dividers.
pub(super) fn setting_group(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Div {
    setting_group_inner(title.into(), description, None, rows, cx)
}

pub(super) fn setting_group_with_header(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    header_right: impl IntoElement,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Div {
    setting_group_inner(
        title.into(),
        description,
        Some(header_right.into_any_element()),
        rows,
        cx,
    )
}

fn setting_group_inner(
    title: SharedString,
    description: Option<SharedString>,
    header_right: Option<AnyElement>,
    rows: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let palette = StudioPalette::new(cx);
    let mut header = div()
        .flex()
        .items_end()
        .justify_between()
        .gap_3()
        .px(px(2.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_semibold()
                        .text_color(palette.text)
                        .child(title),
                )
                .when_some(description, |col, desc| {
                    col.child(div().text_xs().text_color(palette.muted).child(desc))
                }),
        );
    if let Some(right) = header_right {
        header = header.child(div().flex_shrink_0().flex().items_center().gap_2().child(right));
    }

    let mut container = div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden();

    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            container = container.child(div().w_full().h(px(1.)).bg(palette.divider));
        }
        container = container.child(row);
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(header)
        .child(container)
}

/// Horizontal key-value setting row: title + optional description on the left,
/// control aligned cleanly on the right.
pub(super) fn setting_row(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let palette = StudioPalette::new(cx);
    div()
        .w_full()
        .px_4()
        .py_3()
        .min_h(px(48.))
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(title.into()),
                )
                .when_some(description, |col, desc| {
                    col.child(div().text_xs().text_color(palette.muted).child(desc))
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .child(control),
        )
}

/// Full-width padded row block inside a `setting_group` for multi-line inputs,
/// slider grids, swatches, or lists.
pub(super) fn setting_block(content: impl IntoElement) -> Div {
    div().w_full().px_4().py(px(14.)).child(content)
}

/// Crisp Argus/Arke segmented pill control inside a recessed neutral track.
pub(super) fn segmented_control<T: Copy + PartialEq + 'static>(
    id: &'static str,
    values: &[(T, &'static str)],
    selected: T,
    change: impl Fn(&mut StudioView, T, &mut Window, &mut Context<StudioView>) + 'static,
    cx: &Context<StudioView>,
) -> Div {
    let palette = StudioPalette::new(cx);
    let change = Rc::new(change);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(8.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .children(values.iter().enumerate().map(|(index, &(value, label))| {
            let active = value == selected;
            let change = change.clone();
            div()
                .id((id, index))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .text_xs()
                .cursor_pointer()
                .when(active, |pill| {
                    pill.bg(if palette.is_dark {
                        palette.active
                    } else {
                        palette.raised
                    })
                    .border_1()
                    .border_color(if palette.is_dark {
                        palette.border
                    } else {
                        palette.border
                    })
                    .text_color(palette.text)
                    .font_semibold()
                })
                .when(!active, |pill| {
                    pill.border_1()
                        .border_color(gpui_kit::transparent_black())
                        .text_color(palette.muted)
                        .hover(move |s| {
                            s.text_color(palette.text)
                                .bg(palette.hover.opacity(0.65))
                        })
                })
                .on_click(cx.listener(move |studio, _, window, cx| {
                    change(studio, value, window, cx)
                }))
                .child(label)
        }))
}

/// Collapsible Argus/Arke disclosure section for secondary/advanced settings.
pub(super) fn disclosure_group(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    summary: Option<SharedString>,
    open: bool,
    on_toggle: impl Fn(&mut StudioView, &ClickEvent, &mut Window, &mut Context<StudioView>) + 'static,
    body: Option<AnyElement>,
    cx: &Context<StudioView>,
) -> Div {
    let palette = StudioPalette::new(cx);
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let header = div()
        .id(id)
        .w_full()
        .px_4()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .cursor_pointer()
        .hover(move |s| s.bg(palette.hover.opacity(0.45)))
        .on_click(cx.listener(on_toggle))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    Icon::new(chevron)
                        .size(px(14.))
                        .text_color(palette.muted)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(palette.text)
                                .child(title.into()),
                        )
                        .when_some(description, |col, desc| {
                            col.child(div().text_xs().text_color(palette.muted).child(desc))
                        }),
                ),
        )
        .when_some(summary, |row, text| {
            row.child(count_pill(text, open, cx))
        });

    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
        .child(header)
        .when(open, |card| {
            card.when_some(body, |card, content| {
                card.child(div().w_full().h(px(1.)).bg(palette.divider))
                    .child(content)
            })
        })
}

pub(super) fn form_field(id: &str, label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .min_w_0()
        .child(
            Label::new(label)
                .id(SharedString::from(format!("field-label-{id}")))
                .text_xs()
                .font_medium(),
        )
        .child(content)
}

pub(super) fn card(title: impl Into<SharedString>, cx: &App) -> Div {
    let palette = StudioPalette::new(cx);
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded(px(10.))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .text_size(px(13.))
                .font_semibold()
                .text_color(palette.text)
                .child(title.into()),
        )
}

pub(super) fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(StudioPalette::new(cx).muted)
        .child(text.into())
}

pub(super) fn status_line(
    label: &'static str,
    value: &'static str,
    ok: bool,
    palette: StudioPalette,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .min_w_0()
                .child(div().size(px(6.)).rounded_full().flex_shrink_0().bg(if ok {
                    palette.success
                } else {
                    palette.warning
                }))
                .child(div().text_color(palette.muted).truncate().child(label)),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_medium()
                .text_color(if ok { palette.success } else { palette.muted })
                .child(value),
        )
}

pub(super) fn chip(
    id: impl Into<ElementId>,
    label: &'static str,
    selected: bool,
    cx: &App,
) -> Button {
    let palette = StudioPalette::new(cx);
    let style = ButtonCustomVariant::new(cx)
        .color(if selected {
            palette.accent_soft
        } else {
            palette.surface_subtle
        })
        .foreground(if selected {
            palette.accent
        } else {
            palette.muted
        })
        .hover(palette.hover)
        .active(palette.accent.opacity(0.22))
        .shadow(false);
    Button::new(id).small().compact().custom(style).label(label)
}

pub(super) fn choices<T: Copy + PartialEq + 'static>(
    id: &'static str,
    values: &[(T, &'static str)],
    selected: T,
    change: impl Fn(&mut StudioView, T, &mut Window, &mut Context<StudioView>) + 'static,
    cx: &Context<StudioView>,
) -> Div {
    let change = Rc::new(change);
    div()
        .flex()
        .flex_wrap()
        .gap(px(5.))
        .children(values.iter().enumerate().map(|(index, &(value, label))| {
            let change = change.clone();
            chip((id, index), label, value == selected, cx).on_click(
                cx.listener(move |studio, _, window, cx| change(studio, value, window, cx)),
            )
        }))
}

pub(super) fn switch(
    id: impl Into<ElementId>,
    label: &'static str,
    checked: bool,
    change: impl Fn(&mut StudioView, bool, &mut Window, &mut Context<StudioView>) + 'static,
    cx: &Context<StudioView>,
) -> Switch {
    Switch::new(id)
        .small()
        .checked(checked)
        .label(label)
        .color(StudioPalette::new(cx).accent)
        .on_change(
            cx.listener(move |studio, value: &bool, window, cx| change(studio, *value, window, cx)),
        )
}

pub(super) fn target_chips(
    id: &'static str,
    targets: &[TargetKind],
    locale: UiLocale,
    change: impl Fn(&mut StudioView, TargetKind, &mut Context<StudioView>) + 'static,
    cx: &Context<StudioView>,
) -> Div {
    let options = [
        (TargetKind::Any, Text::AnyTarget),
        (TargetKind::File, Text::File),
        (TargetKind::Directory, Text::Folder),
        (TargetKind::Background, Text::Background),
        (TargetKind::Desktop, Text::Desktop),
        (TargetKind::Taskbar, Text::Taskbar),
        (TargetKind::Drive, Text::Drive),
        (TargetKind::Multiple, Text::Multiple),
    ];
    let change = Rc::new(change);
    div()
        .flex()
        .flex_wrap()
        .gap(px(5.))
        .children(
            options
                .into_iter()
                .enumerate()
                .map(|(index, (target, label))| {
                    let selected = targets.contains(&target)
                        || (target == TargetKind::Any && targets.is_empty());
                    let change = change.clone();
                    chip((id, index), label.get(locale), selected, cx)
                        .on_click(cx.listener(move |studio, _, _, cx| change(studio, target, cx)))
                }),
        )
}
