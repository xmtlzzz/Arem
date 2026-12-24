use std::rc::Rc;

use arem_core::{TargetKind, UiLocale};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable, StyledExt, Theme};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::StudioView;
use super::motion;
use crate::i18n::Text;

pub(super) fn card_shadow(is_dark: bool) -> Vec<BoxShadow> {
    if is_dark {
        vec![BoxShadow::new(px(0.), px(2.), black().opacity(0.22)).blur_radius(px(8.))]
    } else {
        vec![
            BoxShadow::new(px(0.), px(1.), black().opacity(0.04)).blur_radius(px(2.)),
            BoxShadow::new(px(0.), px(4.), black().opacity(0.025)).blur_radius(px(12.)),
        ]
    }
}

pub(super) fn pill_shadow(is_dark: bool) -> Vec<BoxShadow> {
    if is_dark {
        vec![BoxShadow::new(px(0.), px(1.), black().opacity(0.28)).blur_radius(px(3.))]
    } else {
        vec![BoxShadow::new(px(0.), px(1.), black().opacity(0.06)).blur_radius(px(2.))]
    }
}

pub(super) fn floating_shadow(is_dark: bool) -> Vec<BoxShadow> {
    if is_dark {
        vec![BoxShadow::new(px(0.), px(10.), black().opacity(0.45)).blur_radius(px(28.))]
    } else {
        vec![
            BoxShadow::new(px(0.), px(8.), black().opacity(0.12)).blur_radius(px(24.)),
            BoxShadow::new(px(0.), px(2.), black().opacity(0.06)).blur_radius(px(6.)),
        ]
    }
}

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
            let accent: Hsla = rgb(0x4f8ff7).into();
            Self {
                is_dark: true,
                base: rgb(0x111216).into(),
                sidebar: rgb(0x0d0e12).into(),
                raised: rgb(0x181a20).into(),
                surface_subtle: rgb(0x1e212a).into(),
                preview: rgb(0x181b25).into(),
                preview_bottom: rgb(0x101219).into(),
                hover: rgb(0x252933).into(),
                active: rgb(0x2a2f3c).into(),
                border: rgb(0x262a34).into(),
                divider: rgb(0x1f222c).into(),
                text: rgb(0xf1f3f5).into(),
                muted: rgb(0x939ba8).into(),
                subtle: rgb(0x727a88).into(),
                accent,
                accent_soft: accent.opacity(0.14),
                success: rgb(0x34d399).into(),
                warning: rgb(0xf59e0b).into(),
                danger: rgb(0xf87171).into(),
            }
        } else {
            let accent: Hsla = rgb(0x2563eb).into();
            Self {
                is_dark: false,
                base: rgb(0xf6f7f9).into(),
                sidebar: rgb(0xeef0f4).into(),
                raised: rgb(0xffffff).into(),
                surface_subtle: rgb(0xf0f2f6).into(),
                preview: rgb(0xe6ecf6).into(),
                preview_bottom: rgb(0xdbe3f0).into(),
                hover: rgb(0xe8ebf1).into(),
                active: rgb(0xffffff).into(),
                border: rgb(0xe2e5ec).into(),
                divider: rgb(0xedf0f5).into(),
                text: rgb(0x12141a).into(),
                muted: rgb(0x5c6472).into(),
                subtle: rgb(0x7b8394).into(),
                accent,
                accent_soft: accent.opacity(0.09),
                success: rgb(0x059669).into(),
                warning: rgb(0xb45309).into(),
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
    Muted,
}

impl StatusTone {
    fn color(self, palette: StudioPalette) -> Hsla {
        match self {
            Self::Success => palette.success,
            Self::Warning => palette.warning,
            Self::Danger => palette.danger,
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
        .py(px(2.5))
        .rounded_full()
        .bg(color.opacity(if palette.is_dark { 0.12 } else { 0.08 }))
        .border_1()
        .border_color(color.opacity(if palette.is_dark { 0.24 } else { 0.18 }))
        .text_size(px(11.))
        .font_medium()
        .text_color(color)
        .child(div().size(px(4.5)).rounded_full().bg(color).flex_shrink_0())
        .child(label.into())
}

pub(super) fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    cx: &App,
) -> Div {
    let palette = StudioPalette::new(cx);
    div()
        .w_full()
        .py_7()
        .px_4()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .text_center()
        .child(
            div()
                .size(px(36.))
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .bg(palette.surface_subtle)
                .border_1()
                .border_color(palette.border)
                .child(Icon::new(icon).size(px(16.)).text_color(palette.subtle)),
        )
        .child(
            div()
                .text_sm()
                .font_medium()
                .text_color(palette.text)
                .child(title.into()),
        )
        .when_some(subtitle, |block, subtitle| {
            block.child(
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .max_w(px(360.))
                    .child(subtitle),
            )
        })
}

pub(super) fn inline_callout(
    id: impl Into<ElementId>,
    tone: StatusTone,
    message: impl Into<SharedString>,
    action: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let palette = StudioPalette::new(cx);
    let color = tone.color(palette);
    let icon = match tone {
        StatusTone::Success => IconName::CircleCheck,
        StatusTone::Warning => IconName::TriangleAlert,
        StatusTone::Danger => IconName::CircleX,
        StatusTone::Muted => IconName::Info,
    };
    div()
        .id(id)
        .w_full()
        .rounded(px(10.))
        .bg(color.opacity(if palette.is_dark { 0.11 } else { 0.07 }))
        .border_1()
        .border_color(color.opacity(if palette.is_dark { 0.25 } else { 0.20 }))
        .px(px(12.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            Icon::new(icon)
                .size(px(15.))
                .text_color(color)
                .flex_shrink_0(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(palette.text)
                .child(message.into()),
        )
        .when_some(action, |callout, action| {
            callout.child(div().flex_shrink_0().child(action))
        })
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
        .text_color(if active {
            palette.accent
        } else {
            palette.subtle
        })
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
    let show_header = !title.is_empty() || description.is_some() || header_right.is_some();
    let mut header = div()
        .flex()
        .items_end()
        .flex_wrap()
        .justify_between()
        .gap_3()
        .px(px(2.))
        .child(
            div()
                .flex_1()
                .min_w(px(120.))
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
        header = header.child(
            div()
                .max_w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(right),
        );
    }

    let mut container = div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.border)
        .shadow(card_shadow(palette.is_dark))
        .overflow_hidden();

    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            container = container.child(div().w_full().h(px(1.)).bg(palette.divider));
        }
        container = container.child(row);
    }

    let mut root = div().w_full().flex().flex_col().gap(px(7.));
    if show_header {
        root = root.child(header);
    }
    root.child(container)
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
        .py(px(10.))
        .min_h(px(44.))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap_x_4()
        .gap_y_2()
        .child(
            div()
                .flex_1()
                .min_w(px(120.))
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
                .max_w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(control),
        )
}

/// Full-width padded row block inside a `setting_group` for multi-line inputs,
/// slider grids, swatches, or lists.
pub(super) fn setting_block(content: impl IntoElement) -> Div {
    div().w_full().px_4().py(px(12.)).child(content)
}

type PillClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

struct PillItem<T> {
    value: T,
    label: &'static str,
    on_click: PillClickHandler,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PillLayout {
    Segmented,
    SubTabs,
}

/// Crisp Argus/Arke selectable pill bar with a spring-sliding active surface.
#[derive(IntoElement)]
pub(super) struct PillTabs<T: Copy + PartialEq + 'static> {
    id: &'static str,
    items: Vec<PillItem<T>>,
    selected: T,
    layout: PillLayout,
    style: StyleRefinement,
}

impl<T: Copy + PartialEq + 'static> Styled for PillTabs<T> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<T: Copy + PartialEq + 'static> RenderOnce for PillTabs<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = StudioPalette::new(cx);
        let Self {
            id,
            items,
            selected,
            layout,
            style,
        } = self;
        let selected_ix = items.iter().position(|item| item.value == selected);
        let count = items.len();
        let base: SharedString = format!("{id}-pill").into();
        let track = motion::slide_track(base.clone(), count, window, cx);
        let pill = selected_ix.and_then(|ix| motion::sliding_pill(base, ix, &track, window, cx));
        let pill_ready = pill
            .as_ref()
            .is_some_and(|pill| pill.width > px(0.0) && pill.height > px(0.0));
        let selection_epoch = pill.as_ref().map(|pill| pill.epoch).unwrap_or(0);
        let view = window.current_view();
        let hover = motion::HoverTracker::new(format!("{id}-hover"), window, cx);
        let pointer_hover = hover.hovered(cx);

        let active_surface_bg = if palette.is_dark {
            palette.active
        } else {
            palette.raised
        };
        // The measured/pill-bearing surface sits inside the padded track so
        // absolute pill coordinates share the items' exact coordinate space.
        let mut surface = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(2.0))
            .on_prepaint(motion::capture_container(track.clone()));
        if layout == PillLayout::Segmented {
            surface = surface.flex_wrap();
        }
        if let Some(pill) = pill.filter(|pill| pill.width > px(0.0) && pill.height > px(0.0)) {
            surface = surface.child(
                div()
                    .absolute()
                    .left(pill.left)
                    .top(pill.top)
                    .w(pill.width)
                    .h(pill.height)
                    .rounded(px(7.0))
                    .bg(active_surface_bg)
                    .shadow(pill_shadow(palette.is_dark))
                    .border_1()
                    .border_color(palette.border),
            );
        }

        for (index, item) in items.into_iter().enumerate() {
            let active = selected_ix == Some(index);
            let hovered = pointer_hover == Some(index) && !active;
            let PillItem {
                label, on_click, ..
            } = item;

            let mut entry = div()
                .id((id, index))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .px(px(11.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .text_xs()
                .whitespace_nowrap()
                .cursor_pointer();
            entry = entry
                .active(move |style| style.bg(palette.accent.opacity(0.18)))
                .on_hover(hover.bind(index))
                .on_click(move |event, window, cx| on_click(event, window, cx))
                .on_prepaint(motion::capture_item(track.clone(), index, active, view));
            if active && !pill_ready {
                entry = entry.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(7.0))
                        .bg(active_surface_bg)
                        .shadow(pill_shadow(palette.is_dark))
                        .border_1()
                        .border_color(palette.border),
                );
            }
            if hovered {
                entry = entry.child(motion::hover_layer(
                    format!("{id}-hover-{index}"),
                    palette.hover.opacity(0.65),
                    px(7.0),
                ));
            }

            let label_el = div()
                .text_xs()
                .whitespace_nowrap()
                .when(active, |el| el.font_semibold())
                .child(label);
            let label_el = if active {
                motion::animated_text_color(
                    label_el,
                    format!("{id}-select-{index}"),
                    selection_epoch,
                    palette.muted,
                    palette.text,
                )
            } else if hovered {
                motion::hover_text_color(
                    label_el,
                    format!("{id}-hover-text-{index}"),
                    palette.muted,
                    palette.text,
                )
            } else {
                label_el.text_color(palette.muted).into_any_element()
            };
            entry = entry.child(label_el);
            surface = surface.child(entry);
        }

        let track_el = div()
            .p(px(3.0))
            .rounded(px(9.0))
            .bg(palette.surface_subtle)
            .border_1()
            .border_color(palette.border)
            .child(surface);
        if layout == PillLayout::Segmented {
            track_el.self_start().refine_style(&style)
        } else {
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_start()
                .refine_style(&style)
                .child(track_el)
        }
    }
}

/// Crisp Argus/Arke segmented pill control inside a recessed neutral track.
pub(super) fn segmented_control<T: Copy + PartialEq + 'static>(
    id: &'static str,
    values: &[(T, &'static str)],
    selected: T,
    change: impl Fn(&mut StudioView, T, &mut Window, &mut Context<StudioView>) + 'static,
    cx: &Context<StudioView>,
) -> PillTabs<T> {
    let change = Rc::new(change);
    let items = values
        .iter()
        .map(|&(value, label)| {
            let change = change.clone();
            let on_click: PillClickHandler =
                Rc::new(cx.listener(move |studio, _: &ClickEvent, window, cx| {
                    change(studio, value, window, cx);
                }));
            PillItem {
                value,
                label,
                on_click,
            }
        })
        .collect();
    PillTabs {
        id,
        items,
        selected,
        layout: PillLayout::Segmented,
        style: StyleRefinement::default(),
    }
}

/// Arke-style horizontal pill tab strip for sub-sections inside a page.
pub(super) fn sub_tab_bar<T: Copy + PartialEq + 'static>(
    id: &'static str,
    tabs: &[(T, &'static str)],
    active: T,
    on_select: impl Fn(&mut StudioView, T, &mut Window, &mut Context<StudioView>) + 'static,
    cx: &Context<StudioView>,
) -> PillTabs<T> {
    let on_select = Rc::new(on_select);
    let items = tabs
        .iter()
        .map(|&(value, label)| {
            let on_select = on_select.clone();
            let on_click: PillClickHandler =
                Rc::new(cx.listener(move |studio, _: &ClickEvent, window, cx| {
                    on_select(studio, value, window, cx);
                }));
            PillItem {
                value,
                label,
                on_click,
            }
        })
        .collect();
    PillTabs {
        id,
        items,
        selected: active,
        layout: PillLayout::SubTabs,
        style: StyleRefinement::default(),
    }
}

/// Collapsible Argus/Arke disclosure section for secondary/advanced settings.
pub(super) fn disclosure_group(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    summary: Option<SharedString>,
    on_toggle: impl Fn(&mut StudioView, &ClickEvent, &mut Window, &mut Context<StudioView>) + 'static,
    body: Option<AnyElement>,
    cx: &Context<StudioView>,
) -> Div {
    let palette = StudioPalette::new(cx);
    let open = body.is_some();
    let id: ElementId = id.into();
    let key = id.to_string();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let chevron_icon = Icon::new(chevron)
        .size(px(14.))
        .text_color(palette.muted)
        .flex_shrink_0();
    let chevron = if open {
        motion::enter_slide_fade(
            div().child(chevron_icon),
            format!("{key}-chevron"),
            1,
            point(px(-2.), px(0.)),
            0.7,
        )
    } else {
        div().child(chevron_icon).into_any_element()
    };
    let header = div()
        .id(id)
        .relative()
        .w_full()
        .px_4()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .cursor_pointer()
        .rounded_t(px(12.))
        .hover(move |s| s.bg(palette.hover.opacity(0.45)))
        .active(move |s| s.bg(palette.accent.opacity(0.12)))
        .on_click(cx.listener(on_toggle))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(chevron)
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
        .when_some(summary, |row, text| row.child(count_pill(text, open, cx)));

    let body = body.map(|content| {
        motion::enter_appear(
            div().w_full().child(content),
            format!("{key}-body"),
            motion::EnterFrom::Top,
        )
    });

    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.border)
        .shadow(card_shadow(palette.is_dark))
        .overflow_hidden()
        .child(header)
        .when_some(body, |card, content| {
            card.child(div().w_full().h(px(1.)).bg(palette.divider))
                .child(content)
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
        .hover_foreground(if selected {
            palette.accent
        } else {
            palette.text
        })
        .hover(if selected {
            palette.accent.opacity(0.16)
        } else {
            palette.hover.opacity(0.85)
        })
        .active(palette.accent.opacity(0.26))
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
        (TargetKind::Virtual, Text::VirtualFolder),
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
