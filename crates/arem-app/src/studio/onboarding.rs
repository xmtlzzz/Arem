use arem_core::{MenuScene, ThemeConfig, ThemePreset, UiLocale, default_config_path};
use arem_win::{ClassicMenuState, StartupStatus};
use gpui_kit::base::spring;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::stepper::{Stepper, StepperItem};

use super::motion;
use super::system_tab::IntegrationAction;
use super::theme_tab;
use super::*;
use crate::theme::parse_hex;

pub(super) const ONBOARDING_STEPS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StepDirection {
    #[default]
    Forward,
    Backward,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OnboardingState {
    pub(super) open: bool,
    pub(super) step: usize,
    pub(super) first_run: bool,
    pub(super) direction: StepDirection,
}

impl OnboardingState {
    pub(super) fn detect(config_load_failed: bool) -> Self {
        let first_run = should_show_onboarding(default_config_path().is_file(), config_load_failed);
        Self {
            open: first_run,
            step: 0,
            first_run,
            direction: StepDirection::Forward,
        }
    }

    pub(super) fn reopen(&mut self) {
        self.open = true;
        self.step = 0;
        self.direction = StepDirection::Forward;
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }

    pub(super) fn set_step(&mut self, step: usize) {
        let next = step.min(ONBOARDING_STEPS - 1);
        if next != self.step {
            self.direction = if next > self.step {
                StepDirection::Forward
            } else {
                StepDirection::Backward
            };
            self.step = next;
        }
    }

    pub(super) fn next(&mut self) {
        self.set_step(self.step.saturating_add(1));
    }

    pub(super) fn prev(&mut self) {
        self.set_step(self.step.saturating_sub(1));
    }
}

pub(super) fn should_show_onboarding(config_exists: bool, config_load_failed: bool) -> bool {
    !config_exists && !config_load_failed
}

fn tr(zh: bool, cn: &'static str, en: &'static str) -> &'static str {
    if zh { cn } else { en }
}

fn onboarding_icon_tile(icon: IconName, size: f32, icon_size: f32, palette: StudioPalette) -> Div {
    div()
        .size(px(size))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(palette.accent_soft)
        .border_1()
        .border_color(palette.accent.opacity(0.18))
        .child(
            Icon::new(icon)
                .size(px(icon_size))
                .text_color(palette.accent),
        )
}

fn onboarding_section_heading(
    title: &'static str,
    description: &'static str,
    palette: StudioPalette,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(palette.text)
                .child(title),
        )
        .child(div().text_xs().text_color(palette.muted).child(description))
}

fn onboarding_bullet(
    icon: IconName,
    tone: StatusTone,
    text: &'static str,
    palette: StudioPalette,
) -> Div {
    let color = match tone {
        StatusTone::Success => palette.success,
        StatusTone::Warning => palette.warning,
        StatusTone::Danger => palette.danger,
        StatusTone::Muted => palette.muted,
    };
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            Icon::new(icon)
                .size(px(14.))
                .text_color(color)
                .flex_shrink_0()
                .mt(px(1.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(palette.text)
                .child(text),
        )
}

fn onboarding_comparison_card(
    title: &'static str,
    badge_label: &'static str,
    tone: StatusTone,
    tinted: bool,
    bullets: [(IconName, &'static str); 3],
    palette: StudioPalette,
    cx: &App,
) -> Div {
    let border = if tinted {
        palette.accent.opacity(0.35)
    } else {
        palette.border
    };
    let header_bg = if tinted {
        palette.accent_soft
    } else {
        palette.raised
    };
    let header_border = if tinted {
        palette.accent.opacity(0.18)
    } else {
        palette.divider
    };
    let bullet_tone = match tone {
        StatusTone::Success => StatusTone::Success,
        _ => StatusTone::Warning,
    };
    let mut body = div().p_3().flex().flex_col().gap_1p5();
    for (icon, text) in bullets {
        body = body.child(onboarding_bullet(icon, bullet_tone, text, palette));
    }
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .rounded(px(12.))
        .border_1()
        .border_color(border)
        .bg(palette.surface_subtle)
        .overflow_hidden()
        .child(
            div()
                .px_3p5()
                .py_2p5()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .bg(header_bg)
                .border_b_1()
                .border_color(header_border)
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text)
                        .child(title),
                )
                .child(status_badge(badge_label, tone, cx)),
        )
        .child(body)
}

fn onboarding_capability_card(
    icon: IconName,
    title: &'static str,
    description: &'static str,
    palette: StudioPalette,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_start()
        .gap_2p5()
        .p_3()
        .rounded(px(12.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .child(onboarding_icon_tile(icon, 28., 14., palette))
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
                        .font_semibold()
                        .text_color(palette.text)
                        .child(title),
                )
                .child(div().text_xs().text_color(palette.muted).child(description)),
        )
}

fn onboarding_control_card(content: impl IntoElement, palette: StudioPalette) -> Div {
    div()
        .w_full()
        .rounded(px(12.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
        .child(content)
}

fn onboarding_action_card(
    icon: IconName,
    title: &'static str,
    description: &'static str,
    badge: Option<Div>,
    action: impl IntoElement,
    note: Option<Div>,
    palette: StudioPalette,
) -> Div {
    div()
        .w_full()
        .px_3p5()
        .py_2p5()
        .rounded(px(12.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .flex()
        .items_center()
        .gap_3()
        .child(onboarding_icon_tile(icon, 32., 16., palette))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text)
                                .child(title),
                        )
                        .when_some(badge, |row, badge| row.child(badge)),
                )
                .child(div().text_xs().text_color(palette.muted).child(description))
                .when_some(note, |col, note| col.child(note)),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .child(action),
        )
}

fn onboarding_ready_state(label: &'static str, palette: StudioPalette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .bg(palette.success.opacity(0.10))
        .border_1()
        .border_color(palette.success.opacity(0.22))
        .child(
            Icon::new(IconName::Check)
                .size(px(13.))
                .text_color(palette.success)
                .flex_shrink_0(),
        )
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(palette.success)
                .child(label),
        )
}

fn onboarding_setting_row(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
    palette: StudioPalette,
) -> Div {
    div()
        .w_full()
        .px_3p5()
        .py_2p5()
        .min_h(px(40.))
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
                .gap(px(1.))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .truncate()
                        .child(description),
                ),
        )
        .child(div().flex_shrink_0().flex().items_center().child(control))
}

fn onboarding_shortcut_card(
    key_label: &'static str,
    title: &'static str,
    description: &'static str,
    palette: StudioPalette,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .p_3()
        .rounded(px(12.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Kbd::label(key_label).outline().text_color(palette.text))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text)
                        .child(title),
                ),
        )
        .child(div().text_xs().text_color(palette.muted).child(description))
}

struct PresetCard {
    index: usize,
    value: ThemePreset,
    label: &'static str,
    active: bool,
    hovered: bool,
}

fn onboarding_preset_card(
    card_spec: PresetCard,
    hover_tracker: &motion::HoverTracker,
    palette: StudioPalette,
    window: &mut Window,
    cx: &mut Context<StudioView>,
) -> Stateful<Div> {
    let PresetCard {
        index,
        value,
        label,
        active,
        hovered,
    } = card_spec;
    let config = ThemeConfig::from_preset(value);
    let swatch = |hex: &str| -> Div {
        div()
            .size(px(12.))
            .rounded_full()
            .border_1()
            .border_color(palette.border.opacity(0.75))
            .when_some(parse_hex(hex), |dot, color| dot.bg(color))
    };
    let selection_epoch = motion::change_epoch(
        format!("onboarding-preset-selection-{index}"),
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
            .child(label),
        format!("onboarding-preset-label-{index}"),
        selection_epoch,
        if active { palette.muted } else { palette.text },
        if active { palette.text } else { palette.muted },
    );
    let mut card = div()
        .id(("onboarding-preset", index))
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_2()
        .rounded(px(10.))
        .border_1()
        .border_color(border)
        .bg(surface)
        .cursor_pointer()
        .active(move |style| style.bg(palette.accent.opacity(0.18)))
        .on_hover(hover_tracker.bind(index))
        .on_click(cx.listener(move |studio, _, _, cx| {
            studio.edit(cx, |settings| {
                theme_tab::apply_theme_preset(settings, value)
            });
            studio.clear_fields();
            studio.theme_controls = ThemeControls::default();
            cx.notify();
        }));
    if hovered && !active {
        card = card.child(motion::hover_layer(
            format!("onboarding-preset-hover-{index}"),
            palette.hover.opacity(0.55),
            px(10.),
        ));
    }
    card = card
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .flex_shrink_0()
                .child(swatch(&config.background))
                .child(swatch(&config.accent))
                .child(swatch(&config.foreground)),
        )
        .child(label_element);
    if active {
        card = card.child(motion::enter_slide_fade(
            div()
                .size(px(16.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .bg(palette.accent)
                .child(Icon::new(IconName::Check).size(px(10.)).text_color(white())),
            format!("onboarding-preset-check-{index}"),
            1,
            point(px(-4.), px(0.)),
            0.0,
        ));
    }
    card
}

impl StudioView {
    pub(super) fn onboarding_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let zh = locale == UiLocale::ZhCn;
        let step = self.onboarding.step.min(ONBOARDING_STEPS - 1);
        let first_run = self.onboarding.first_run;
        let viewport = window.viewport_size();
        let narrow = viewport.width < px(760.);
        let shell_pad = if narrow { px(10.) } else { px(16.) };
        let card_height = (viewport.height - px(45.) - shell_pad * 2.)
            .min(px(680.))
            .max(px(460.));
        // Every transition below routes through `motion` / `spring`, which
        // collapse to their resting state when `cx.reduce_motion()` is set.
        let transition_epoch = motion::change_epoch("onboarding-step-transition", step, window, cx);
        let header = self.onboarding_header(palette, zh, step, window, cx);
        let body = match step {
            0 => self.onboarding_step_meet(palette, zh, cx),
            1 => self.onboarding_step_connect(palette, zh, cx),
            2 => self.onboarding_step_look(palette, locale, zh, window, cx),
            _ => self.onboarding_step_runtime(palette, zh, cx),
        };
        let body_offset = match self.onboarding.direction {
            StepDirection::Forward => point(px(14.), px(0.)),
            StepDirection::Backward => point(px(-14.), px(0.)),
        };
        let body = motion::enter_slide_fade(
            body,
            "onboarding-step-body",
            transition_epoch,
            body_offset,
            0.62,
        );
        let body = div()
            .id("onboarding-body")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.onboarding_body_scroll)
            .child(body);
        let footer = self.onboarding_footer(palette, zh, step, cx);
        let card = div()
            .id(if first_run {
                "onboarding-card-first-run"
            } else {
                "onboarding-card"
            })
            .w_full()
            .max_w(px(960.))
            .h(card_height)
            .rounded(px(16.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
            .shadow(floating_shadow(palette.is_dark))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .child(footer);
        let card = motion::enter_slide_fade(
            card,
            "onboarding-card-appear",
            1,
            point(px(0.), px(8.)),
            0.9,
        );
        div()
            .id("onboarding-shell")
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(palette.base)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(shell_pad)
            .child(card)
    }

    fn onboarding_header(
        &self,
        palette: StudioPalette,
        zh: bool,
        step: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = tr(
            zh,
            "欢迎使用 Arem · 极速自定义右键菜单",
            "Welcome to Arem · Fast Custom Context Menus",
        );
        let subtitle = tr(
            zh,
            "4 步快速上手，约 1 分钟完成配置",
            "4 quick steps — ready in under a minute",
        );
        let progress_target = (step + 1) as f32 / ONBOARDING_STEPS as f32;
        let progress_policy = cx.theme().motion_tokens().spring_move.with_epsilon(0.001);
        let progress = spring(
            "onboarding-progress",
            progress_target,
            progress_policy,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let stepper = Stepper::new("onboarding-stepper")
            .small()
            .selected_index(step)
            .items([
                StepperItem::new().icon(IconName::Star).child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr(zh, "认识 Arem", "Meet Arem")),
                ),
                StepperItem::new().icon(IconName::Plug).child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr(zh, "接入资源管理器", "Connect Explorer")),
                ),
                StepperItem::new().icon(IconName::Palette).child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr(zh, "外观与预览", "Look & Preview")),
                ),
                StepperItem::new().icon(IconName::Power).child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr(zh, "常驻与快捷键", "Background & Keys")),
                ),
            ])
            .on_click(cx.listener(|studio, step: &usize, window, cx| {
                studio.onboarding.set_step(*step);
                studio
                    .onboarding_body_scroll
                    .set_offset(point(px(0.), px(0.)));
                studio.focus_handle.focus(window, cx);
                cx.notify();
            }));
        div()
            .w_full()
            .flex_shrink_0()
            .relative()
            .bg(palette.sidebar)
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .size(px(32.))
                                            .rounded(px(8.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .bg(palette.accent_soft)
                                            .border_1()
                                            .border_color(palette.accent.opacity(0.18))
                                            .child(
                                                img(self.app_icon.clone())
                                                    .size(px(20.))
                                                    .flex_shrink_0(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_semibold()
                                                    .text_color(palette.text)
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(palette.muted)
                                                    .truncate()
                                                    .child(subtitle),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("onboarding-locale")
                                            .small()
                                            .compact()
                                            .ghost()
                                            .label("中 / EN")
                                            .tooltip(tr(zh, "切换语言", "Switch language"))
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.toggle_locale(cx)
                                                }),
                                            ),
                                    )
                                    .child(
                                        Button::new("onboarding-skip-top")
                                            .small()
                                            .compact()
                                            .ghost()
                                            .label(tr(zh, "跳过引导", "Skip"))
                                            .tooltip(tr(zh, "跳过引导 · Esc", "Skip · Esc"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.onboarding.dismiss();
                                                this.focus_handle.focus(window, cx);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(stepper),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .w_full()
                    .h(px(2.5))
                    .bg(palette.border)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(progress)).bg(palette.accent)),
            )
    }

    fn onboarding_step_meet(
        &self,
        palette: StudioPalette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let before = onboarding_comparison_card(
            tr(
                zh,
                "改造前 · Windows 11 默认右键",
                "Before · Default Windows 11 Menu",
            ),
            tr(zh, "两层折叠 · 冗长慢", "Two layers · slow & cluttered"),
            StatusTone::Warning,
            false,
            [
                (
                    IconName::CircleX,
                    tr(
                        zh,
                        "需要反复点「显示更多选项」",
                        "You keep clicking \"Show more options\"",
                    ),
                ),
                (
                    IconName::CircleX,
                    tr(
                        zh,
                        "第三方软件堆满右键且无法统一开关",
                        "Third-party apps pile up with no unified switches",
                    ),
                ),
                (
                    IconName::CircleX,
                    tr(
                        zh,
                        "无法直接添加终端 / 脚本 / 常用目录",
                        "No quick way to add terminals, scripts, or common folders",
                    ),
                ),
            ],
            palette,
            cx,
        );
        let after = onboarding_comparison_card(
            tr(zh, "改造后 · Arem 接管右键", "After · Powered by Arem"),
            tr(zh, "一步直达 · <20ms", "One step · <20ms"),
            StatusTone::Success,
            true,
            [
                (
                    IconName::CircleCheck,
                    tr(
                        zh,
                        "顶部快捷栏一键剪切/复制/重命名/删除",
                        "One-click cut, copy, rename, and delete in the top bar",
                    ),
                ),
                (
                    IconName::CircleCheck,
                    tr(
                        zh,
                        "自定义常用命令、子菜单、快捷目录与模板",
                        "Custom commands, submenus, quick folders, and templates",
                    ),
                ),
                (
                    IconName::CircleCheck,
                    tr(
                        zh,
                        "一键清理杂乱第三方应用，Win11 亚克力原生颜值",
                        "Clean up noisy third-party items with native Win11 Acrylic looks",
                    ),
                ),
            ],
            palette,
            cx,
        );
        let row1 = div()
            .flex()
            .gap_3()
            .child(onboarding_capability_card(
                IconName::ListTree,
                tr(zh, "自定义菜单", "Custom Menu"),
                tr(
                    zh,
                    "添加终端、脚本、用指定软件打开、常用位置和动态目录",
                    "Add terminals, scripts, app launchers, quick places, and folder menus.",
                ),
                palette,
            ))
            .child(onboarding_capability_card(
                IconName::AppWindow,
                tr(zh, "右键整理", "Organize Menu"),
                tr(
                    zh,
                    "按文件/空白处/新建分类开关第三方右键，自动显示真实应用图标",
                    "Toggle noisy 3rd-party items by scope with real app icons and rules.",
                ),
                palette,
            ));
        let row2 = div()
            .flex()
            .gap_3()
            .child(onboarding_capability_card(
                IconName::Palette,
                tr(zh, "外观与原生字体", "Theme & Native Font"),
                tr(
                    zh,
                    "支持深浅色、亚克力/云母材质与 Windows 原生字号，实时预览",
                    "Fluent Dark/Light, Acrylic/Mica backdrop, and native Windows font sizing.",
                ),
                palette,
            ))
            .child(onboarding_capability_card(
                IconName::Shield,
                tr(zh, "轻量安全可还原", "Safe & Reversible"),
                tr(
                    zh,
                    "仅写入当前用户 HKCU，零 GPU 常驻引擎，按住 Win 随时回退原生菜单",
                    "HKCU-only, zero-GPU resident engine, hold Win anytime for native menu.",
                ),
                palette,
            ));
        div()
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().flex().gap_3().child(before).child(after))
            .child(div().flex().flex_col().gap_3().child(row1).child(row2))
    }

    fn onboarding_step_connect(
        &self,
        palette: StudioPalette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let snapshot = self.system.snapshot.as_ref();
        let busy = self.system.busy;
        let hook = snapshot.map(|snapshot| &snapshot.hook);
        let com = hook.is_some_and(|hook| hook.com_registered);
        let handlers = hook.is_some_and(|hook| hook.handlers_registered);
        let registered = com && handlers;
        let dll_mismatch = snapshot.is_some_and(|snapshot| snapshot.dll_mismatch);
        let sibling_exists = snapshot.is_some_and(|snapshot| snapshot.sibling_exists);
        let classic_state = hook.map(|hook| hook.classic_state).unwrap_or_default();
        let classic_enabled = hook.is_some_and(|hook| hook.win11_classic_menu);

        let refresh = Button::new("onboarding-refresh-system")
            .small()
            .compact()
            .ghost()
            .disabled(busy)
            .icon(IconName::RefreshCw)
            .tooltip(tr(zh, "刷新状态", "Refresh status"))
            .on_click(cx.listener(|studio, _, _, cx| {
                studio.run_integration(IntegrationAction::Refresh, cx)
            }));

        let safety = inline_callout(
            "onboarding-safety-callout",
            StatusTone::Success,
            tr(
                zh,
                "安全承诺：仅写入当前用户注册表 (HKCU)，不改系统文件，无需管理员权限，可随时一键注销还原。",
                "Safe by design: HKCU-only, no system files, no admin rights, and fully reversible.",
            ),
            None,
            cx,
        );

        let (hook_badge_label, hook_tone) = if snapshot.is_none() || hook.is_none() {
            (tr(zh, "检查中…", "Checking…"), StatusTone::Muted)
        } else if dll_mismatch {
            (
                tr(zh, "版本不匹配", "Version mismatch"),
                StatusTone::Warning,
            )
        } else if registered {
            (tr(zh, "已注册", "Registered"), StatusTone::Success)
        } else {
            (tr(zh, "待注册", "Pending"), StatusTone::Warning)
        };
        let hook_badge = status_badge(hook_badge_label, hook_tone, cx);
        let register_disabled = busy || !sibling_exists;
        let hook_note = (snapshot.is_some() && !sibling_exists).then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(13.))
                        .text_color(palette.warning)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.warning)
                        .child(tr(
                            zh,
                            "未在当前目录找到 arem_hook.dll，请将它与 arem-app.exe 放在一起。",
                            "arem_hook.dll was not found next to arem-app.exe; keep both in the same folder.",
                        )),
                )
        });
        let hook_action: AnyElement = if dll_mismatch {
            Button::new("onboarding-switch-hook")
                .small()
                .primary()
                .icon(IconName::RefreshCw)
                .label(tr(zh, "切换到当前版本", "Switch to current"))
                .disabled(register_disabled)
                .on_click(cx.listener(|studio, _, _, cx| {
                    studio.run_integration(IntegrationAction::SwitchToCurrent, cx)
                }))
                .into_any_element()
        } else if !registered {
            Button::new("onboarding-register-hook")
                .small()
                .primary()
                .icon(IconName::Plug)
                .label(tr(zh, "注册 Hook", "Register Hook"))
                .disabled(register_disabled)
                .on_click(cx.listener(|studio, _, _, cx| {
                    studio.run_integration(IntegrationAction::Register, cx)
                }))
                .into_any_element()
        } else {
            onboarding_ready_state(tr(zh, "已注册", "Registered"), palette).into_any_element()
        };

        let (classic_label, classic_tone) = match classic_state {
            ClassicMenuState::Disabled => (tr(zh, "未启用", "Not enabled"), StatusTone::Muted),
            ClassicMenuState::Owned => (tr(zh, "已启用", "Enabled"), StatusTone::Success),
            ClassicMenuState::External => (
                tr(zh, "由其他工具启用", "Enabled elsewhere"),
                StatusTone::Warning,
            ),
            ClassicMenuState::Changed => (tr(zh, "状态已变化", "Changed"), StatusTone::Warning),
            ClassicMenuState::Unknown => {
                if hook.is_some() {
                    (tr(zh, "未知", "Unknown"), StatusTone::Muted)
                } else {
                    (tr(zh, "检查中…", "Checking…"), StatusTone::Muted)
                }
            }
        };
        let classic_badge = status_badge(classic_label, classic_tone, cx);
        let classic_action: AnyElement = if classic_enabled {
            onboarding_ready_state(
                tr(zh, "Win11 经典右键已启用", "Classic trigger enabled"),
                palette,
            )
            .into_any_element()
        } else {
            let classic_disabled = busy
                || hook.is_none()
                || matches!(
                    classic_state,
                    ClassicMenuState::Unknown
                        | ClassicMenuState::External
                        | ClassicMenuState::Changed
                );
            Button::new("onboarding-classic")
                .small()
                .primary()
                .icon(IconName::Plug)
                .label(tr(zh, "启用经典右键", "Enable classic trigger"))
                .disabled(classic_disabled)
                .on_click(cx.listener(|studio, _, _, cx| {
                    studio.run_integration(IntegrationAction::Classic(true), cx)
                }))
                .into_any_element()
        };
        let restart_action = Button::new("onboarding-restart-explorer")
            .small()
            .secondary()
            .icon(IconName::RefreshCw)
            .label(tr(zh, "重启资源管理器", "Restart Explorer"))
            .disabled(busy)
            .on_click(cx.listener(|studio, _, window, cx| {
                studio.open_confirm_dialog(IntegrationAction::Restart, window, cx)
            }));

        div()
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(onboarding_section_heading(
                        tr(zh, "三步接入资源管理器", "Connect File Explorer in three steps"),
                        tr(
                            zh,
                            "完成下面步骤后，右键文件、文件夹或桌面即可看到 Arem 菜单。",
                            "Finish these steps to see Arem when you right-click files, folders, or the desktop.",
                        ),
                        palette,
                    ))
                    .child(refresh),
            )
            .child(safety)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(onboarding_action_card(
                        IconName::Plug,
                        tr(
                            zh,
                            "注册资源管理器 Hook (arem_hook.dll)",
                            "Register Explorer Hook (arem_hook.dll)",
                        ),
                        tr(
                            zh,
                            "注册 arem_hook.dll 后，Explorer 右键时会加载 Arem 菜单扩展。",
                            "Registers arem_hook.dll so Explorer loads Arem's menu extension on right-click.",
                        ),
                        Some(hook_badge),
                        hook_action,
                        hook_note,
                        palette,
                    ))
                    .child(onboarding_action_card(
                        IconName::AppWindow,
                        tr(zh, "启用 Win11 经典右键触发", "Enable Win11 Classic Trigger"),
                        tr(
                            zh,
                            "Win11 默认把第三方右键折叠进「显示更多选项」；启用后 Arem 可直接接管右键。",
                            "Windows 11 folds third-party commands behind \"Show more options\"; enable this so Arem opens directly on right-click.",
                        ),
                        Some(classic_badge),
                        classic_action,
                        None,
                        palette,
                    ))
                    .child(onboarding_action_card(
                        IconName::RefreshCw,
                        tr(zh, "重启资源管理器生效", "Restart File Explorer"),
                        tr(
                            zh,
                            "重启后 Explorer 会重新加载已注册的 Hook；任务栏和桌面会短暂刷新，已打开的窗口不受影响。",
                            "Explorer reloads the registered hook after restarting; the taskbar and desktop refresh briefly while open windows stay intact.",
                        ),
                        None,
                        restart_action,
                        None,
                        palette,
                    )),
            )
    }

    fn onboarding_step_look(
        &self,
        palette: StudioPalette,
        locale: UiLocale,
        zh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (preset, follow_system, menu_scene, show_quick_actions) = {
            let data = self.state.read(cx);
            (
                data.draft.core.theme.preset,
                data.draft.core.theme.follow_system_font_size,
                data.draft.core.behavior.menu_scene,
                data.draft.core.behavior.show_quick_actions,
            )
        };
        let preset_rows = [
            [
                (
                    ThemePreset::DarkFluent,
                    tr(zh, "Fluent 深色", "Fluent Dark"),
                ),
                (
                    ThemePreset::LightFluent,
                    tr(zh, "Fluent 浅色", "Fluent Light"),
                ),
            ],
            [
                (
                    ThemePreset::MidnightGlass,
                    tr(zh, "午夜玻璃", "Midnight Glass"),
                ),
                (
                    ThemePreset::NilesoftDark,
                    tr(zh, "Nilesoft 经典", "Nilesoft Classic"),
                ),
            ],
        ];
        let preset_hover = motion::HoverTracker::new("onboarding-preset-hover", window, cx);
        let preset_hovered = preset_hover.hovered(cx);
        let mut preset_grid = div().flex().flex_col().gap_2();
        let mut preset_index = 0usize;
        for row in preset_rows {
            let mut preset_row = div().flex().gap_2();
            for (value, label) in row {
                preset_row = preset_row.child(onboarding_preset_card(
                    PresetCard {
                        index: preset_index,
                        value,
                        label,
                        active: preset == value,
                        hovered: preset_hovered == Some(preset_index),
                    },
                    &preset_hover,
                    palette,
                    window,
                    cx,
                ));
                preset_index += 1;
            }
            preset_grid = preset_grid.child(preset_row);
        }
        let preset_section = div()
            .w_full()
            .p_3()
            .rounded(px(12.))
            .bg(palette.surface_subtle)
            .border_1()
            .border_color(palette.border)
            .flex()
            .flex_col()
            .gap_2()
            .child(onboarding_section_heading(
                tr(zh, "主题预设", "Theme Preset"),
                tr(
                    zh,
                    "点击卡片立即切换，并同步右侧菜单预览",
                    "Click a card to switch instantly and update the preview",
                ),
                palette,
            ))
            .child(preset_grid);

        let font_row = onboarding_setting_row(
            tr(zh, "字体与字号", "Menu Font Sizing"),
            tr(
                zh,
                "跟随 Windows 缩放，或固定 13 px",
                "Follow Windows scaling or fix 13 px",
            ),
            segmented_control(
                "onboarding-font-size",
                &[
                    (true, tr(zh, "跟随 Windows 原生", "Windows Native")),
                    (false, tr(zh, "固定 13 px", "Fixed 13 px")),
                ],
                follow_system,
                |studio, follow, _, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.theme.follow_system_font_size = follow;
                        if !follow {
                            settings.core.theme.font_size = 13.0;
                        }
                    });
                },
                cx,
            ),
            palette,
        );
        let scene_row = onboarding_setting_row(
            tr(zh, "默认菜单场景", "Default Menu Scene"),
            tr(
                zh,
                "按场景精简菜单，按住 Shift 展开完整项",
                "Trim by scene; hold Shift to show all",
            ),
            segmented_control(
                "onboarding-menu-scene",
                &[
                    (MenuScene::Auto, tr(zh, "自动", "Auto")),
                    (MenuScene::Development, tr(zh, "开发", "Development")),
                    (MenuScene::Daily, tr(zh, "日常", "Daily")),
                    (MenuScene::Minimal, tr(zh, "极简", "Minimal")),
                ],
                menu_scene,
                |studio, scene, _, cx| {
                    studio.edit(cx, |settings| settings.core.behavior.menu_scene = scene);
                },
                cx,
            ),
            palette,
        );
        let quick_actions_row = onboarding_setting_row(
            tr(zh, "顶部快捷操作栏", "Top Quick Actions Bar"),
            tr(
                zh,
                "顶部显示剪切、复制、重命名、删除",
                "Cut, copy, rename, and delete at top",
            ),
            Switch::new("onboarding-quick-actions")
                .small()
                .checked(show_quick_actions)
                .color(palette.accent)
                .accessibility_label(tr(zh, "顶部快捷操作栏", "Top Quick Actions Bar"))
                .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.behavior.show_quick_actions = *checked
                    });
                })),
            palette,
        );
        let grouped_settings = div()
            .w_full()
            .rounded(px(12.))
            .bg(palette.surface_subtle)
            .border_1()
            .border_color(palette.border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(font_row)
            .child(div().w_full().h(px(1.)).bg(palette.divider))
            .child(scene_row)
            .child(div().w_full().h(px(1.)).bg(palette.divider))
            .child(quick_actions_row);
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(preset_section)
            .child(grouped_settings);

        let (menu_width, menu_height) = self.preview.read(cx).preferred_size();
        let preview_box = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .border_1()
            .border_color(palette.border)
            .overflow_hidden()
            .shadow(card_shadow(palette.is_dark))
            .child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .bg(palette.sidebar)
                    .border_b_1()
                    .border_color(palette.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_sm()
                            .font_semibold()
                            .text_color(palette.text)
                            .child(tr(zh, "实时预览", "Live Preview")),
                    )
                    .child(segmented_control(
                        "onboarding-preview-context",
                        &[
                            (PreviewContext::File, Text::File.get(locale)),
                            (PreviewContext::Folder, Text::Folder.get(locale)),
                            (PreviewContext::Background, Text::Background.get(locale)),
                        ],
                        self.preview_context,
                        Self::select_preview_context,
                        cx,
                    )),
            )
            .child(
                div()
                    .id("onboarding-preview-canvas")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .flex()
                    .justify_center()
                    .items_start()
                    .p_3()
                    .bg(linear_gradient(
                        145.,
                        linear_color_stop(palette.preview, 0.),
                        linear_color_stop(palette.preview_bottom, 1.),
                    ))
                    .child(
                        div()
                            .w(px(menu_width + 16.))
                            .max_w_full()
                            .h(px(menu_height + 16.))
                            .flex_shrink_0()
                            .child(self.preview.clone()),
                    ),
            );
        let right = div()
            .w(px(370.))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(preview_box);
        div()
            .w_full()
            .p_4()
            .flex()
            .gap_4()
            .items_stretch()
            .h_full()
            .min_h_0()
            .child(left)
            .child(right)
    }

    fn onboarding_step_runtime(
        &self,
        palette: StudioPalette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let snapshot = self.system.snapshot.as_ref();
        let busy = self.system.busy;
        let startup = snapshot.map(|snapshot| &snapshot.startup);
        let (startup_label, startup_tone, startup_detail, startup_enabled, startup_external) =
            match startup {
                Some(StartupStatus::Disabled) => (
                    tr(zh, "未启用", "Disabled"),
                    StatusTone::Muted,
                    tr(
                        zh,
                        "登录 Windows 时不会自动启动常驻引擎",
                        "The tray engine does not start when you sign in",
                    )
                    .to_owned(),
                    false,
                    false,
                ),
                Some(StartupStatus::EnabledCurrent(command)) => (
                    tr(zh, "已启用", "Enabled"),
                    StatusTone::Success,
                    format!("HKCU Run · {command}"),
                    true,
                    false,
                ),
                Some(StartupStatus::LegacySameDir(command)) => (
                    tr(zh, "旧版启动项", "Legacy startup"),
                    StatusTone::Warning,
                    format!(
                        "{} · {command}",
                        tr(
                            zh,
                            "同一目录的旧版启动项",
                            "Legacy entry in the same folder"
                        )
                    ),
                    true,
                    false,
                ),
                Some(StartupStatus::OtherInstall(command)) => (
                    tr(zh, "其他目录", "Other install"),
                    StatusTone::Warning,
                    format!(
                        "{} · {command}",
                        tr(
                            zh,
                            "启动项指向其他安装目录",
                            "Entry points to another install folder"
                        )
                    ),
                    true,
                    false,
                ),
                Some(StartupStatus::External(command)) => (
                    tr(zh, "外部启动项", "External"),
                    StatusTone::Warning,
                    format!(
                        "{} · {command}",
                        tr(zh, "不会被覆盖或删除", "Left untouched")
                    ),
                    false,
                    true,
                ),
                None => (
                    tr(zh, "检查中…", "Checking…"),
                    StatusTone::Muted,
                    tr(
                        zh,
                        "正在读取当前用户启动项",
                        "Reading current-user startup entry",
                    )
                    .to_owned(),
                    false,
                    true,
                ),
            };
        let startup_disabled = busy || startup_external || snapshot.is_none();
        let startup_card = onboarding_control_card(
            div()
                .w_full()
                .px_3p5()
                .py_2p5()
                .min_h(px(40.))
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
                        .gap(px(1.))
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(palette.text)
                                .child(tr(zh, "开机自动启动", "Launch at Sign-in")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted)
                                .truncate()
                                .child(startup_detail),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(status_badge(startup_label, startup_tone, cx))
                        .child(
                            Switch::new("onboarding-startup")
                                .small()
                                .checked(startup_enabled)
                                .color(palette.accent)
                                .accessibility_label(tr(zh, "开机自动启动", "Launch at sign-in"))
                                .disabled(startup_disabled)
                                .on_change(cx.listener(|studio, enabled: &bool, _, cx| {
                                    studio
                                        .run_integration(IntegrationAction::Startup(*enabled), cx);
                                })),
                        ),
                ),
            palette,
        );

        let studio_card = onboarding_capability_card(
            IconName::Settings,
            tr(
                zh,
                "Studio 管理台 (arem-app.exe)",
                "Studio Manager (arem-app.exe)",
            ),
            tr(
                zh,
                "按需打开配置菜单、外观和规则；配置完成后直接关闭即可，不占显存。",
                "Open when you want to edit menus or themes; close anytime to free GPU memory.",
            ),
            palette,
        );
        let runtime_card = onboarding_capability_card(
            IconName::Power,
            tr(
                zh,
                "轻量常驻引擎 (arem-runtime.exe)",
                "Lightweight Resident Engine (arem-runtime.exe)",
            ),
            tr(
                zh,
                "零 GPU 零显存驻留系统托盘，持续响应每一次右键菜单；关闭 Studio 后照常工作。",
                "Zero-GPU tray daemon that serves every right-click even after Studio closes.",
            ),
            palette,
        );
        let shortcuts = div()
            .flex()
            .gap_3()
            .child(onboarding_shortcut_card(
                "Win",
                tr(zh, "临时原生菜单", "Bypass to Native"),
                tr(
                    zh,
                    "按住 Win 右键可瞬间绕过 Arem，呼出系统原本菜单。",
                    "Hold Win while right-clicking to open the untouched Windows menu.",
                ),
                palette,
            ))
            .child(onboarding_shortcut_card(
                "Shift",
                tr(zh, "展开完整菜单", "Full & Shift Items"),
                tr(
                    zh,
                    "按住 Shift 右键可展开全部系统项及 Shift 专属命令。",
                    "Hold Shift for the full system menu and Shift-only commands.",
                ),
                palette,
            ))
            .child(onboarding_shortcut_card(
                "A–Z",
                tr(zh, "菜单内即时搜索", "Type to Search"),
                tr(
                    zh,
                    "菜单弹出后直接键入关键词或拼音首字母，立刻定位命令。",
                    "Start typing right after opening a menu to filter commands instantly.",
                ),
                palette,
            ));
        div()
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(onboarding_section_heading(
                        tr(
                            zh,
                            "为什么关闭 Studio 后右键依然可用？",
                            "Why right-click keeps working after Studio closes",
                        ),
                        tr(
                            zh,
                            "Arem 由管理台与常驻引擎两个进程组成，各司其职。",
                            "Arem runs as two processes, each with a clear job.",
                        ),
                        palette,
                    ))
                    .child(div().flex().gap_3().child(studio_card).child(runtime_card)),
            )
            .child(startup_card)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(onboarding_section_heading(
                        tr(zh, "常用快捷键", "Essential Shortcuts"),
                        tr(
                            zh,
                            "记住这三个手势，右键体验立刻提升。",
                            "Three gestures that make right-click faster.",
                        ),
                        palette,
                    ))
                    .child(shortcuts),
            )
    }

    fn onboarding_footer(
        &self,
        palette: StudioPalette,
        zh: bool,
        step: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut left = div().flex().items_center().gap_3().child(
            div()
                .text_xs()
                .font_medium()
                .text_color(palette.muted)
                .child(if zh {
                    format!("第 {} / {} 步", step + 1, ONBOARDING_STEPS)
                } else {
                    format!("Step {} of {}", step + 1, ONBOARDING_STEPS)
                }),
        );
        if step > 0 {
            let back = Button::new("onboarding-back")
                .small()
                .secondary()
                .icon(IconName::ChevronLeft)
                .label(tr(zh, "上一步", "Back"))
                .tooltip(tr(zh, "上一步 · ←", "Back · ←"))
                .on_click(cx.listener(|studio, _, window, cx| {
                    studio.onboarding.prev();
                    studio
                        .onboarding_body_scroll
                        .set_offset(point(px(0.), px(0.)));
                    studio.focus_handle.focus(window, cx);
                    cx.notify();
                }));
            left = left.child(motion::enter_appear(
                div().child(back),
                "onboarding-back-appear",
                motion::EnterFrom::Left,
            ));
        }
        let right = if step + 1 >= ONBOARDING_STEPS {
            let test = Button::new("onboarding-test-popup")
                .small()
                .secondary()
                .icon(IconName::ExternalLink)
                .label(tr(zh, "弹出测试菜单", "Test Popup"))
                .on_click(cx.listener(|this, _, _, cx| this.pop_out(cx)));
            let save = Button::new("onboarding-save-enter")
                .small()
                .primary()
                .icon(IconName::Save)
                .label(tr(zh, "保存并进入 Studio", "Save & Enter Studio"))
                .tooltip(tr(
                    zh,
                    "保存并进入 Studio · Enter",
                    "Save & Enter Studio · Enter",
                ))
                .on_click(cx.listener(|studio, _, _, cx| studio.save_config(cx)));
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(motion::enter_appear(
                    div().child(test),
                    "onboarding-test-appear",
                    motion::EnterFrom::Bottom,
                ))
                .child(motion::enter_appear(
                    div().child(save),
                    "onboarding-save-appear",
                    motion::EnterFrom::Right,
                ))
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("onboarding-skip-footer")
                        .small()
                        .ghost()
                        .label(tr(zh, "跳过", "Skip"))
                        .tooltip(tr(zh, "跳过引导 · Esc", "Skip · Esc"))
                        .on_click(cx.listener(|studio, _, window, cx| {
                            studio.onboarding.dismiss();
                            studio.focus_handle.focus(window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("onboarding-next")
                        .small()
                        .primary()
                        .icon(IconName::ChevronRight)
                        .label(tr(zh, "下一步", "Next"))
                        .tooltip(tr(zh, "下一步 · →", "Next · →"))
                        .on_click(cx.listener(|studio, _, window, cx| {
                            studio.onboarding.next();
                            studio
                                .onboarding_body_scroll
                                .set_offset(point(px(0.), px(0.)));
                            studio.focus_handle.focus(window, cx);
                            cx.notify();
                        })),
                )
        };
        div()
            .w_full()
            .flex_shrink_0()
            .px_5()
            .py_2p5()
            .bg(palette.sidebar)
            .border_t_1()
            .border_color(palette.border)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(left)
            .child(right)
    }
}

#[cfg(test)]
mod tests {
    use super::{ONBOARDING_STEPS, OnboardingState, StepDirection, should_show_onboarding};

    #[test]
    fn onboarding_requires_a_missing_config_without_load_failure() {
        assert!(should_show_onboarding(false, false));
        assert!(!should_show_onboarding(true, false));
        assert!(!should_show_onboarding(false, true));
    }

    #[test]
    fn onboarding_steps_clamp_at_bounds() {
        let mut state = OnboardingState {
            open: true,
            step: 0,
            first_run: true,
            direction: StepDirection::Forward,
        };
        state.prev();
        assert_eq!(state.step, 0);
        state.next();
        assert_eq!(state.step, 1);
        state.set_step(99);
        assert_eq!(state.step, ONBOARDING_STEPS - 1);
        state.next();
        assert_eq!(state.step, ONBOARDING_STEPS - 1);
        state.set_step(usize::MAX);
        assert_eq!(state.step, ONBOARDING_STEPS - 1);
    }

    #[test]
    fn reopen_and_dismiss_toggle_visibility_and_reset_step() {
        let mut state = OnboardingState {
            open: false,
            step: 2,
            first_run: true,
            direction: StepDirection::Backward,
        };
        state.reopen();
        assert!(state.open);
        assert_eq!(state.step, 0);
        assert_eq!(state.direction, StepDirection::Forward);
        state.set_step(2);
        state.dismiss();
        assert!(!state.open);
        assert_eq!(state.step, 2);
    }

    #[test]
    fn onboarding_tracks_step_direction_only_when_the_step_changes() {
        let mut state = OnboardingState {
            open: true,
            step: 0,
            first_run: true,
            direction: StepDirection::Forward,
        };
        state.set_step(0);
        assert_eq!(state.direction, StepDirection::Forward);

        state.next();
        assert_eq!(state.step, 1);
        assert_eq!(state.direction, StepDirection::Forward);
        state.next();
        assert_eq!(state.step, 2);
        assert_eq!(state.direction, StepDirection::Forward);

        state.set_step(2);
        assert_eq!(state.direction, StepDirection::Forward);

        state.prev();
        assert_eq!(state.step, 1);
        assert_eq!(state.direction, StepDirection::Backward);
        state.set_step(1);
        assert_eq!(state.direction, StepDirection::Backward);

        state.set_step(3);
        assert_eq!(state.step, 3);
        assert_eq!(state.direction, StepDirection::Forward);
        state.set_step(99);
        assert_eq!(state.step, ONBOARDING_STEPS - 1);
        assert_eq!(state.direction, StepDirection::Forward);
    }
}
