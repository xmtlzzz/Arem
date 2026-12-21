use arem_core::{NativeRendererMode, UiLocale, default_config_path};
use arem_runtime::native_bridge::{self, NativeTrialFallbackReason};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RendererReadiness {
    Gpui,
    Eligible,
    Fallback(NativeTrialFallbackReason),
}

/// Cached preflight, keyed by draft revision and preview scene, so a repaint
/// never re-queries system accessibility settings.
#[derive(Clone, Copy)]
struct Probe {
    revision: u64,
    context: PreviewContext,
    mode: NativeRendererMode,
    readiness: RendererReadiness,
}

pub(super) struct RendererGuide {
    visible: bool,
    probe: Option<Probe>,
}

impl RendererGuide {
    pub(super) fn detect(config_load_failed: bool) -> Self {
        Self {
            visible: should_show_first_run(default_config_path().is_file(), config_load_failed),
            probe: None,
        }
    }

    pub(super) fn visible(&self) -> bool {
        self.visible
    }

    pub(super) fn dismiss(&mut self) {
        self.visible = false;
    }

    pub(super) fn invalidate(&mut self) {
        self.probe = None;
    }
}

fn should_show_first_run(config_exists: bool, config_load_failed: bool) -> bool {
    !config_exists && !config_load_failed
}

impl StudioView {
    pub(super) fn renderer_guide_card(&self, cx: &Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let zh = locale == UiLocale::ZhCn;
        div()
            .w_full()
            .p_4()
            .rounded(px(10.))
            .bg(palette.accent_soft)
            .border_1()
            .border_color(palette.accent.opacity(0.28))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text)
                                    .child(if zh {
                                        "首次使用：选择菜单渲染方式"
                                    } else {
                                        "First run: choose a menu renderer"
                                    }),
                            )
                            .child(
                                div().text_xs().text_color(palette.muted).child(if zh {
                                    "Win32 原生：本地文件与文件夹、虚拟目录、UNC 路径、透明/Acrylic/Mica 主题、不透明度及本地图标包 · Win32 试用：仅限单个本地 TXT 文件或文件夹 · GPUI：读屏软件（及试用档的非本地场景）。不满足条件时自动回退到 GPUI；保存成功后生效并关闭本提示。"
                                } else {
                                    "Win32 native: local files and folders, virtual folders, UNC paths, transparent/Acrylic/Mica themes, opacity and local icon packs · Win32 trial: only a single local TXT file or folder · GPUI: active screen readers (and non-local scenes in trial mode). Falls back to GPUI automatically when conditions are not met; saving applies the choice and closes this tip."
                                }),
                            ),
                    )
                    .child(
                        Button::new("dismiss-renderer-guide")
                            .small()
                            .compact()
                            .ghost()
                            .label("×")
                            .tooltip(if zh { "关闭指引" } else { "Dismiss guide" })
                            .on_click(cx.listener(|studio, _, _, cx| {
                                studio.renderer_guide.dismiss();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("guide-open-renderer")
                            .small()
                            .secondary()
                            .label(if zh {
                                "打开渲染器设置"
                            } else {
                                "Open renderer settings"
                            })
                            .on_click(cx.listener(|studio, _, window, cx| {
                                studio.jump_to_search(SearchTarget::SystemRenderer, window, cx);
                            })),
                    )
                    .child(
                        Button::new("guide-save")
                            .small()
                            .primary()
                            .icon(IconName::Save)
                            .label(if zh { "保存" } else { "Save" })
                            .on_click(cx.listener(|studio, _, _, cx| {
                                studio.save_config(cx);
                            })),
                    ),
            )
    }

    pub(super) fn renderer_readiness(&mut self, cx: &mut Context<Self>) -> RendererReadiness {
        let data = self.state.read(cx);
        let revision = data.revision;
        let mode = data.draft.core.behavior.native_renderer;
        if mode == NativeRendererMode::Off {
            return RendererReadiness::Gpui;
        }
        let context = self.preview_context;
        if let Some(probe) = self.renderer_guide.probe
            && probe.revision == revision
            && probe.context == context
            && probe.mode == mode
        {
            return probe.readiness;
        }
        let readiness = preview_renderer_readiness(&data.draft, context);
        self.renderer_guide.probe = Some(Probe {
            revision,
            context,
            mode,
            readiness,
        });
        readiness
    }
}

fn preview_renderer_readiness(settings: &Settings, context: PreviewContext) -> RendererReadiness {
    if settings.core.behavior.native_renderer == NativeRendererMode::Off {
        return RendererReadiness::Gpui;
    }
    preview_renderer_readiness_with(
        settings,
        context,
        arem_win::native_menu::is_screen_reader_active(),
        arem_win::native_menu::is_system_high_contrast(),
    )
}

fn preview_renderer_readiness_with(
    settings: &Settings,
    context: PreviewContext,
    screen_reader_active: bool,
    high_contrast_active: bool,
) -> RendererReadiness {
    if settings.core.behavior.native_renderer == NativeRendererMode::Off {
        return RendererReadiness::Gpui;
    }
    let sample = sample_context(context, settings.core.behavior.locale);
    match native_bridge::evaluate_native_trial_eligibility(
        settings,
        &sample,
        false,
        screen_reader_active,
        high_contrast_active,
    ) {
        Ok(()) => RendererReadiness::Eligible,
        // evaluate_native_trial_eligibility already checked active screen readers
        // (and Off returned early above).
        // Taskbar menus only skip the local-scene gate.
        Err(NativeTrialFallbackReason::UnsupportedScene) if context == PreviewContext::Taskbar => {
            RendererReadiness::Eligible
        }
        Err(reason) => RendererReadiness::Fallback(reason),
    }
}

pub(super) fn readiness_panel(
    readiness: RendererReadiness,
    mode: NativeRendererMode,
    context: PreviewContext,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Div {
    let palette = StudioPalette::new(cx);
    let zh = locale == UiLocale::ZhCn;
    let scene = context_label(context, locale);
    let mode = match mode {
        NativeRendererMode::Off => Text::RendererGpui.get(locale),
        NativeRendererMode::TrialLocalFiles => Text::RendererWin32Trial.get(locale),
        NativeRendererMode::Enabled => Text::RendererWin32Native.get(locale),
    };
    let (badge, tone, detail) = match readiness {
        RendererReadiness::Gpui => (
            SharedString::from(if zh {
                "GPUI 兼容模式"
            } else {
                "GPUI compatibility mode"
            }),
            StatusTone::Muted,
            if zh {
                format!("当前草稿在{scene}场景使用 GPUI，不尝试 Win32 渲染。")
            } else {
                format!("The draft uses GPUI for {scene}; Win32 is not attempted.")
            },
        ),
        RendererReadiness::Eligible => (
            SharedString::from(if zh {
                format!("{mode} · 预检通过")
            } else {
                format!("{mode} · preflight passed")
            }),
            StatusTone::Success,
            if zh {
                format!("当前场景（{scene}）符合 Win32 条件；保存后生效。")
            } else {
                format!("The {scene} scene meets the Win32 requirements; save to apply.")
            },
        ),
        RendererReadiness::Fallback(reason) => (
            SharedString::from(if zh {
                "预计回退 GPUI"
            } else {
                "Expected GPUI fallback"
            }),
            StatusTone::Warning,
            if zh {
                format!("当前场景（{scene}）：{}", fallback_label(reason, locale))
            } else {
                format!("{scene}: {}", fallback_label(reason, locale))
            },
        ),
    };

    div()
        .w_full()
        .p(px(10.))
        .rounded(px(8.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(status_badge(badge, tone, cx))
                .child(
                    Button::new("recheck-renderer")
                        .small()
                        .compact()
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .tooltip(if zh { "重新预检" } else { "Recheck preflight" })
                        .on_click(cx.listener(|studio, _, _, cx| {
                            studio.renderer_guide.invalidate();
                            cx.notify();
                        })),
                ),
        )
        .child(note(detail, cx))
        .child(note(
            if zh {
                "预检仅依据当前草稿和预览场景；实际显示仍可能因菜单为空或原生窗口初始化失败而回退到 GPUI。"
            } else {
                "Preflight uses only the current draft and preview scene; display can still fall back to GPUI if the menu is empty or the native window fails to initialize."
            },
            cx,
        ))
}

fn context_label(context: PreviewContext, locale: UiLocale) -> &'static str {
    for (value, label) in PreviewContext::OPTIONS {
        if value == context {
            return label.get(locale);
        }
    }
    ""
}

fn fallback_label(reason: NativeTrialFallbackReason, locale: UiLocale) -> &'static str {
    let text = |zh: &'static str, en: &'static str| {
        if locale == UiLocale::ZhCn { zh } else { en }
    };
    match reason {
        NativeTrialFallbackReason::InspectorArmed => {
            text("Studio 检查器已就绪", "Studio inspector armed")
        }
        NativeTrialFallbackReason::ScreenReader => text("读屏软件已启用", "Screen reader active"),
        NativeTrialFallbackReason::UnsupportedScene => {
            text("场景不在 Win32 覆盖范围", "Scene outside Win32 coverage")
        }
        NativeTrialFallbackReason::EmptyMenu => text("菜单为空", "Empty menu"),
        NativeTrialFallbackReason::WindowInitFailed => {
            text("原生窗口初始化失败", "Native window initialization failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RendererReadiness, fallback_label, preview_renderer_readiness_with, should_show_first_run,
    };
    use crate::studio::PreviewContext;
    use arem_core::{MenuContext, NativeRendererMode, TargetKind, UiLocale};
    use arem_runtime::native_bridge::{
        NativeTrialFallbackReason, evaluate_native_trial_eligibility,
    };
    use arem_runtime::settings::Settings;

    #[test]
    fn first_run_guide_requires_a_missing_config() {
        assert!(should_show_first_run(false, false));
        assert!(!should_show_first_run(true, false));
        assert!(!should_show_first_run(false, true));
    }

    #[test]
    fn fallback_labels_are_localized() {
        for reason in [
            NativeTrialFallbackReason::InspectorArmed,
            NativeTrialFallbackReason::ScreenReader,
            NativeTrialFallbackReason::UnsupportedScene,
            NativeTrialFallbackReason::EmptyMenu,
            NativeTrialFallbackReason::WindowInitFailed,
        ] {
            let zh = fallback_label(reason, UiLocale::ZhCn);
            let en = fallback_label(reason, UiLocale::EnUs);
            assert!(!zh.trim().is_empty());
            assert!(!en.trim().is_empty());
            assert_ne!(zh, en);
        }
    }

    #[test]
    fn preflight_does_not_require_system_accessibility_or_gpu() {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = NativeRendererMode::Off;
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, false, false),
            RendererReadiness::Gpui
        );

        settings.core.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::Folder, false, false),
            RendererReadiness::Eligible
        );
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, false, false),
            RendererReadiness::Fallback(NativeTrialFallbackReason::UnsupportedScene)
        );
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::Folder, true, false),
            RendererReadiness::Fallback(NativeTrialFallbackReason::ScreenReader)
        );

        settings.core.behavior.native_renderer = NativeRendererMode::Enabled;
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, false, false),
            RendererReadiness::Eligible
        );
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::Virtual, false, false),
            RendererReadiness::Eligible
        );
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::Taskbar, false, false),
            RendererReadiness::Eligible
        );
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::Taskbar, true, false),
            RendererReadiness::Fallback(NativeTrialFallbackReason::ScreenReader)
        );

        settings.appearance.icon_pack = "custom".into();
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, false, false),
            RendererReadiness::Eligible
        );
        settings.appearance.icon_pack.clear();
        settings.appearance.opacity = Some(0.5);
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, false, false),
            RendererReadiness::Eligible
        );
        settings.core.theme.backdrop = arem_core::BackdropStyle::Transparent;
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, false, false),
            RendererReadiness::Eligible
        );
        assert_eq!(
            preview_renderer_readiness_with(&settings, PreviewContext::File, true, false),
            RendererReadiness::Fallback(NativeTrialFallbackReason::ScreenReader)
        );
    }

    #[test]
    fn native_mode_accepts_icon_pack_virtual_and_unc_while_keeping_gpui_fallbacks() {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = NativeRendererMode::Enabled;
        settings.appearance.icon_pack = "Ocean".into();
        let mut unc = MenuContext::sample_file_for(UiLocale::EnUs);
        unc.paths[0] = r"\\server\share\file.txt".into();
        unc.targets = vec![TargetKind::File];
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &unc, false, false, false),
            Ok(())
        );
        let virtual_context = MenuContext::sample_virtual_for(UiLocale::EnUs);
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &virtual_context, false, false, false),
            Ok(())
        );
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &unc, false, true, false),
            Err(NativeTrialFallbackReason::ScreenReader)
        );
        settings.appearance.opacity = Some(0.8);
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &unc, false, false, false),
            Ok(())
        );
        settings.core.theme.backdrop = arem_core::BackdropStyle::Transparent;
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &unc, false, false, false),
            Ok(())
        );
        assert_eq!(
            evaluate_native_trial_eligibility(&settings, &unc, false, true, false),
            Err(NativeTrialFallbackReason::ScreenReader)
        );
    }
}
