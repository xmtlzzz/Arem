use arem_core::menu::apps::Scope;
use arem_core::{MenuItemRule, NativeRendererMode, RuleKind, TargetKind, UiLocale};
use arem_win::{ClassicMenuState, StartupStatus};

use super::applications::AppSummaryRow;
use super::system_tab::IntegrationAction;
use super::*;
use crate::icon_cache::{app_icon, app_icon_img, executable_icon, native_icon};

fn metric_chip(
    icon: IconName,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    palette: StudioPalette,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(11.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .size(px(28.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .bg(palette.accent_soft)
                .child(Icon::new(icon).size(px(14.)).text_color(palette.accent)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(palette.subtle)
                        .child(label.into()),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .font_semibold()
                        .text_color(palette.text)
                        .child(value.into()),
                ),
        )
}

fn quick_control_card(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    control: Switch,
    palette: StudioPalette,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .rounded(px(12.))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.border)
        .hover(move |style| {
            style.border_color(
                palette
                    .accent
                    .opacity(if palette.is_dark { 0.45 } else { 0.35 }),
            )
        })
        .p_4()
        .shadow(card_shadow(palette.is_dark))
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
                .gap(px(3.))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(subtitle.into()),
                ),
        )
        .child(control)
}

fn item_icon_tile(image: Option<Arc<Image>>, fallback: IconName, palette: StudioPalette) -> Div {
    let content = if let Some(image) = image {
        app_icon_img(image, 18.).into_any_element()
    } else {
        Icon::new(fallback)
            .size(px(15.))
            .text_color(palette.muted)
            .into_any_element()
    };
    div()
        .size(px(28.))
        .rounded(px(8.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(content)
}

fn custom_item_icon(rule: &MenuItemRule) -> IconName {
    if rule.kind == RuleKind::SubMenu {
        return IconName::Folder;
    }
    let key = rule
        .icon
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match key.as_str() {
        "terminal" => IconName::Terminal,
        "code" | "braces" => IconName::Code,
        "copy" => IconName::Copy,
        "folder" => IconName::Folder,
        "folder-open" => IconName::FolderOpen,
        "file" => IconName::File,
        "trash" => IconName::Trash,
        "shield" => IconName::Shield,
        "settings" => IconName::Settings,
        "search" => IconName::Search,
        "wrench" => IconName::Wrench,
        "globe" => IconName::Globe,
        "git" => IconName::GitBranch,
        "archive" => IconName::Archive,
        "star" => IconName::Star,
        "play" => IconName::Play,
        "power" => IconName::Power,
        "eye" => IconName::Eye,
        "scissors" => IconName::Scissors,
        "monitor" | "desktop" => IconName::Monitor,
        "palette" => IconName::Palette,
        "external-link" => IconName::ExternalLink,
        "plus" => IconName::Plus,
        "refresh" | "reload" => IconName::RefreshCw,
        _ => match &rule.action {
            Some(ItemAction::BrowseFolder { .. }) => IconName::FolderOpen,
            Some(ItemAction::CreateFile { .. } | ItemAction::CreateFolder { .. }) => IconName::File,
            Some(ItemAction::CopyText { .. }) => IconName::Copy,
            Some(ItemAction::OpenUrl { .. }) => IconName::Globe,
            Some(ItemAction::ShellCommand { .. }) => IconName::Terminal,
            Some(ItemAction::Launch { .. }) => IconName::Play,
            Some(ItemAction::Builtin { .. }) => IconName::Wrench,
            None => IconName::FileText,
        },
    }
}

fn custom_scope_hint(targets: &[TargetKind], locale: UiLocale) -> Option<SharedString> {
    if targets.is_empty() || (targets.len() == 1 && targets[0] == TargetKind::Any) {
        return None;
    }
    let label = |kind: TargetKind| match kind {
        TargetKind::File => Text::File.get(locale),
        TargetKind::Directory => Text::Folder.get(locale),
        TargetKind::Background => Text::Background.get(locale),
        TargetKind::Desktop => Text::Desktop.get(locale),
        TargetKind::Taskbar => Text::Taskbar.get(locale),
        TargetKind::Drive => Text::Drive.get(locale),
        TargetKind::Virtual => Text::VirtualFolder.get(locale),
        TargetKind::Multiple => Text::Multiple.get(locale),
        TargetKind::Any => Text::AnyTarget.get(locale),
    };
    let labels: Vec<&'static str> = targets
        .iter()
        .filter(|kind| **kind != TargetKind::Any)
        .map(|kind| label(*kind))
        .collect();
    if labels.is_empty() {
        return None;
    }
    let mut text = labels
        .iter()
        .take(2)
        .copied()
        .collect::<Vec<_>>()
        .join(" · ");
    if labels.len() > 2 {
        text.push('…');
    }
    Some(text.into())
}

impl StudioView {
    pub(super) fn home_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let zh = locale == UiLocale::ZhCn;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let palette = StudioPalette::new(cx);
        let viewport = window.viewport_size().width;
        let wide_hero = viewport >= px(980.);
        let wide_bottom = viewport >= px(940.);
        let content_width = {
            let rail = if viewport < px(1120.) { 202. } else { 228. };
            let pad = if viewport < px(1160.) { 16. } else { 28. };
            (viewport.as_f32() - rail - pad * 2.).clamp(320., 1040.)
        };
        let wide_controls = content_width >= 820.;

        let (
            runtime_enabled,
            items_count,
            native_count,
            hidden_count,
            renderer_native,
            follow_system_font_size,
            custom_items,
            hook_ok,
            ipc_ok,
            dll_mismatch,
            classic_on,
            startup_on,
            busy,
        ) = {
            let data = self.state.read(cx);
            let snapshot = self.system.snapshot.as_ref();
            let hidden = &data.draft.core.behavior.hidden_menus;
            let hidden_count = hidden.files.len() + hidden.background.len() + hidden.new.len();
            let custom_items: Vec<(usize, MenuItemRule)> = data
                .draft
                .core
                .items
                .iter()
                .enumerate()
                .filter(|(_, rule)| rule.kind != RuleKind::Separator)
                .take(5)
                .map(|(index, rule)| (index, rule.clone()))
                .collect();
            let hook_ok =
                snapshot.is_some_and(|s| s.hook.com_registered && s.hook.handlers_registered);
            let ipc_ok =
                data.pipe.is_some() || snapshot.is_some_and(SystemSnapshot::resident_online);
            (
                data.runtime_enabled,
                data.draft.core.items.len(),
                data.draft.core.native_rules.len(),
                hidden_count,
                data.draft.core.behavior.native_renderer != NativeRendererMode::Off,
                data.draft.core.theme.follow_system_font_size,
                custom_items,
                hook_ok,
                ipc_ok,
                snapshot.is_some_and(|s| s.dll_mismatch),
                snapshot.is_some_and(|s| s.hook.classic_state == ClassicMenuState::Owned),
                snapshot.is_some_and(|s| matches!(&s.startup, StartupStatus::EnabledCurrent(_))),
                self.system.busy,
            )
        };

        let (status_label, status_tone) = if !runtime_enabled {
            (tr("已暂停接管", "Paused"), StatusTone::Muted)
        } else if hook_ok && ipc_ok {
            (
                tr("运行中 · Win32 原生引擎", "Active · Win32 Native Engine"),
                StatusTone::Success,
            )
        } else if dll_mismatch {
            (
                tr("检测到版本不匹配", "Hook Version Mismatch"),
                StatusTone::Warning,
            )
        } else {
            (
                tr("待完成资源管理器接入", "Setup Pending"),
                StatusTone::Warning,
            )
        };
        let (headline, subtitle) = if !runtime_enabled {
            (
                tr("右键接管已暂停", "Takeover paused"),
                tr(
                    "开启右键接管后即时生效，所有自定义菜单将恢复显示。",
                    "Enable takeover to restore your custom context menus immediately.",
                ),
            )
        } else if hook_ok && ipc_ok {
            (
                tr("右键菜单已接管", "Context menu takeover active"),
                tr(
                    "右键菜单已接管，关闭管理窗口后常驻引擎仍持续生效",
                    "Context menus are active and continue running in the background after Studio closes",
                ),
            )
        } else if dll_mismatch {
            (
                tr(
                    "需要更新资源管理器接入",
                    "Explorer integration needs update",
                ),
                tr(
                    "检测到已注册的 Hook 版本不匹配，请立即重新接入当前版本。",
                    "The registered hook version differs from this build. Connect the current version to continue.",
                ),
            )
        } else {
            (
                tr("还差一步即可生效", "One step to go live"),
                tr(
                    "完成资源管理器接入后，右键菜单将立即由 Arem 接管。",
                    "Connect Explorer to hand context menus over to Arem.",
                ),
            )
        };
        let engine_label = if renderer_native {
            tr("Win32 原生", "Win32 Native")
        } else {
            "GPUI"
        };
        let ipc_label = if ipc_ok {
            tr("IPC 在线", "IPC Online")
        } else {
            tr("离线", "Offline")
        };
        let engine_value = format!("{engine_label} · {ipc_label}");

        let metrics = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .child(metric_chip(
                IconName::ListTree,
                tr("自定义命令", "Custom Items"),
                format!("{} {}", items_count, tr("项", "items")),
                palette,
            ))
            .child(metric_chip(
                IconName::Layers,
                tr("右键已整理", "Hidden · Rules"),
                (hidden_count + native_count).to_string(),
                palette,
            ))
            .child(metric_chip(
                IconName::Monitor,
                tr("运行引擎", "Engine"),
                engine_value,
                palette,
            ));

        let mut ctas = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new("home-pop-out")
                    .small()
                    .primary()
                    .icon(IconName::ExternalLink)
                    .label(tr("弹出测试菜单", "Test Popup"))
                    .on_click(cx.listener(|this, _, _, cx| this.pop_out(cx))),
            )
            .child(
                Button::new("home-open-guide")
                    .small()
                    .secondary()
                    .icon(IconName::Star)
                    .label(tr("配置向导", "Setup Guide"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.onboarding.reopen();
                        this.onboarding_body_scroll
                            .set_offset(point(px(0.), px(0.)));
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    })),
            );
        if !hook_ok || dll_mismatch {
            ctas = ctas.child(
                Button::new("home-connect-explorer")
                    .small()
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .color(palette.warning.opacity(if palette.is_dark {
                                0.16
                            } else {
                                0.10
                            }))
                            .foreground(palette.warning)
                            .hover(palette.warning.opacity(0.20))
                            .active(palette.warning.opacity(0.28))
                            .shadow(false),
                    )
                    .icon(IconName::Plug)
                    .label(tr("立即接入", "Connect Explorer"))
                    .on_click(cx.listener(|studio, _, window, cx| {
                        studio.system_sub_tab = SystemSubTab::Integration;
                        if studio.tab == Tab::System {
                            cx.notify();
                        } else {
                            studio.switch_tab(Tab::System, window, cx);
                        }
                    })),
            );
        }

        let left = div()
            .flex_1()
            .min_w_0()
            .p_6()
            .flex()
            .flex_col()
            .justify_between()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(status_badge(status_label, status_tone, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_semibold()
                                    .text_color(palette.text)
                                    .child(headline),
                            )
                            .child(div().text_xs().text_color(palette.muted).child(subtitle)),
                    )
                    .child(metrics),
            )
            .child(ctas);

        let preview = self.preview.clone();
        let (menu_width, menu_height) = self.preview.read(cx).preferred_size();
        let preview_switcher = segmented_control(
            "home-preview-context",
            &[
                (PreviewContext::File, tr("文件", "File")),
                (PreviewContext::Folder, tr("文件夹", "Folder")),
                (PreviewContext::Background, tr("空白处", "Background")),
            ],
            self.preview_context,
            |studio, next, window, cx| studio.select_preview_context(next, window, cx),
            cx,
        );
        let right = div()
            .when(wide_hero, |col| {
                col.w(px(330.))
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(palette.border)
            })
            .when(!wide_hero, |col| {
                col.w_full().border_t_1().border_color(palette.border)
            })
            .p_4()
            .flex()
            .flex_col()
            .gap(px(10.))
            .bg(linear_gradient(
                145.,
                linear_color_stop(palette.preview, 0.),
                linear_color_stop(palette.preview_bottom, 1.),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.text)
                            .child(tr("实时菜单预览", "Live Menu")),
                    )
                    .child(preview_switcher),
            )
            .child(
                div()
                    .id("home-hero-preview-scroll")
                    .w_full()
                    .flex_1()
                    .min_h(px(250.))
                    .max_h(px(340.))
                    .flex()
                    .items_start()
                    .justify_center()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w(px(menu_width + 20.))
                            .max_w_full()
                            .h(px(menu_height + 36.))
                            .flex_shrink_0()
                            .child(preview),
                    ),
            );

        let hero = div()
            .w_full()
            .rounded(px(16.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
            .shadow(card_shadow(palette.is_dark))
            .overflow_hidden()
            .flex()
            .when(wide_hero, |card| card.items_stretch())
            .when(!wide_hero, |card| card.flex_col())
            .child(left)
            .child(right);

        let enable_switch = Switch::new("home-enable-arem")
            .small()
            .checked(runtime_enabled)
            .color(palette.accent)
            .accessibility_label(tr("启用 Arem", "Enable Arem"))
            .tooltip(tr("启用 Arem", "Enable Arem"))
            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_enabled(*enabled, cx))
            }));
        let classic_switch = Switch::new("home-classic-menu")
            .small()
            .checked(classic_on)
            .color(palette.accent)
            .disabled(busy)
            .accessibility_label(tr("Win11 经典右键", "Win11 Classic Menu"))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.run_integration(IntegrationAction::Classic(*checked), cx)
            }));
        let startup_switch = Switch::new("home-startup")
            .small()
            .checked(startup_on)
            .color(palette.accent)
            .disabled(busy)
            .accessibility_label(tr("开机自动启动", "Start at Sign-in"))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.run_integration(IntegrationAction::Startup(*checked), cx)
            }));
        let font_switch = Switch::new("home-native-font")
            .small()
            .checked(follow_system_font_size)
            .color(palette.accent)
            .accessibility_label(tr("Windows 原生字体", "Native System Font"))
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.edit(cx, |settings| {
                    settings.core.theme.follow_system_font_size = *checked;
                });
            }));

        let enable_card = quick_control_card(
            tr("右键接管总开关", "Enable Arem"),
            tr(
                "全局启用或暂停右键菜单接管",
                "Enable or pause menu takeover",
            ),
            enable_switch,
            palette,
        );
        let classic_card = quick_control_card(
            tr("Win11 经典右键", "Win11 Classic Menu"),
            tr(
                "在 Windows 11 中恢复经典系统菜单",
                "Restore the classic Windows 11 menu",
            ),
            classic_switch,
            palette,
        );
        let startup_card = quick_control_card(
            tr("开机自动启动", "Start at Sign-in"),
            tr(
                "登录 Windows 后自动运行常驻引擎",
                "Launch the resident engine at sign-in",
            ),
            startup_switch,
            palette,
        );
        let font_card = quick_control_card(
            tr("Windows 原生字体", "Native System Font"),
            tr(
                "菜单字号跟随系统设置",
                "Follow the system font size in menus",
            ),
            font_switch,
            palette,
        );
        let quick_controls = if wide_controls {
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap_3()
                .child(enable_card)
                .child(classic_card)
                .child(startup_card)
                .child(font_card)
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_stretch()
                        .gap_3()
                        .child(enable_card)
                        .child(classic_card),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_stretch()
                        .gap_3()
                        .child(startup_card)
                        .child(font_card),
                )
        };

        let manage_items = Button::new("home-manage-items")
            .small()
            .compact()
            .ghost()
            .label(tr("管理全部 →", "Manage all →"))
            .on_click(
                cx.listener(|studio, _, window, cx| studio.switch_tab(Tab::Items, window, cx)),
            );
        let mut custom_rows = div().flex().flex_col();
        if custom_items.is_empty() {
            custom_rows = custom_rows.child(note(
                tr(
                    "还没有自定义菜单项，前往“自定义菜单”创建第一条命令。",
                    "No custom items yet. Open Custom Menu to create your first command.",
                ),
                cx,
            ));
        } else {
            let custom_hover = motion::HoverTracker::new("home-custom-rows-hover", window, cx);
            let custom_hovered = custom_hover.hovered(cx);
            for (row_index, (item_index, rule)) in custom_items.iter().enumerate() {
                let item_index = *item_index;
                let hovered = custom_hovered == Some(row_index);
                let title: SharedString = if rule.title.trim().is_empty() {
                    tr("未命名项", "Untitled item").into()
                } else {
                    rule.title.clone().into()
                };
                let image = match &rule.action {
                    Some(ItemAction::Launch { program, .. }) => {
                        executable_icon(program, window, cx)
                    }
                    _ => None,
                };
                let fallback = custom_item_icon(rule);
                let subtitle: Option<SharedString> = if rule.kind == RuleKind::SubMenu {
                    if rule.children.is_empty() {
                        Some(tr("子菜单", "Submenu").into())
                    } else {
                        Some(format!("{} {}", rule.children.len(), tr("项", "items")).into())
                    }
                } else {
                    custom_scope_hint(&rule.condition.targets, locale)
                };
                let mut row = div()
                    .id(("home-custom-row", row_index))
                    .relative()
                    .cursor_pointer()
                    .when(row_index > 0, |row| {
                        row.border_t_1().border_color(palette.divider)
                    })
                    .px(px(2.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .on_hover(custom_hover.bind(row_index))
                    .active(move |style| style.bg(palette.accent.opacity(0.14)))
                    .on_click(cx.listener(move |studio, _, window, cx| {
                        let selectable = {
                            let state = studio.state.read(cx);
                            state
                                .draft
                                .core
                                .items
                                .get(item_index)
                                .is_some_and(|rule| rule.kind != RuleKind::Separator)
                        };
                        studio.switch_tab(Tab::Items, window, cx);
                        if selectable {
                            studio.select_item(&[], item_index, true, cx);
                        }
                    }));
                if hovered {
                    row = row.child(motion::hover_layer(
                        format!("home-custom-row-hover-{row_index}"),
                        palette.hover.opacity(0.75),
                        px(6.),
                    ));
                }
                row =
                    row.child(item_icon_tile(image, fallback, palette))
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
                                        .text_color(if rule.enabled {
                                            palette.text
                                        } else {
                                            palette.muted
                                        })
                                        .truncate()
                                        .child(title),
                                )
                                .when_some(subtitle, |col, subtitle| {
                                    col.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(palette.subtle)
                                            .truncate()
                                            .child(subtitle),
                                    )
                                }),
                        )
                        .child(div().size(px(7.)).rounded_full().flex_shrink_0().bg(
                            if rule.enabled {
                                palette.success
                            } else {
                                palette.subtle
                            },
                        ));
                custom_rows = custom_rows.child(row);
            }
        }
        let custom_card = div()
            .flex_1()
            .min_w_0()
            .when(!wide_bottom, |card| card.w_full())
            .rounded(px(12.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
            .p_4()
            .shadow(card_shadow(palette.is_dark))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(26.))
                                    .rounded(px(7.))
                                    .bg(palette.accent_soft)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        Icon::new(IconName::ListTree)
                                            .size(px(14.))
                                            .text_color(palette.accent),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text)
                                    .truncate()
                                    .child(tr("自定义菜单速览", "Custom Menu Snapshot")),
                            ),
                    )
                    .child(manage_items),
            )
            .child(custom_rows);

        let apps_loading = self.applications.catalog.is_none();
        let apps = self.app_preview_items(cx, 5);
        let manage_apps = Button::new("home-manage-apps")
            .small()
            .compact()
            .ghost()
            .label(tr("管理全部 →", "Manage all →"))
            .on_click(cx.listener(|studio, _, window, cx| {
                studio.organize_sub_tab = OrganizeSubTab::Apps;
                if studio.tab == Tab::Organize {
                    if studio.applications.catalog.is_none() {
                        studio.refresh_apps(cx);
                    }
                    studio.inspector.tab_changed();
                    studio.update_preview(true, window, cx);
                    studio.editor_scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                } else {
                    studio.switch_tab(Tab::Organize, window, cx);
                }
            }));
        let mut apps_rows = div().flex().flex_col();
        if apps_loading && apps.is_empty() {
            apps_rows = apps_rows.child(note(
                tr("正在读取本机应用与图标…", "Loading local apps and icons…"),
                cx,
            ));
        } else if apps.is_empty() {
            apps_rows = apps_rows.child(note(
                tr(
                    "未检测到第三方右键应用，读取一次实际右键菜单可补充项目和图标。",
                    "No third-party context-menu apps detected yet. Capture a live menu to add entries and icons.",
                ),
                cx,
            ));
        } else {
            for (index, app) in apps.into_iter().enumerate() {
                let AppSummaryRow {
                    id,
                    label,
                    on,
                    icon: icon_data,
                    icon_hint,
                } = app;
                let icon = icon_data
                    .as_ref()
                    .and_then(|data| native_icon(data, cx))
                    .or_else(|| {
                        icon_hint
                            .as_deref()
                            .and_then(|hint| app_icon(hint, window, cx))
                    });
                let fallback = match id.as_str() {
                    "app:Git" => IconName::GitBranch,
                    "app:VS Code" => IconName::Code,
                    "app:Notepad++" => IconName::FileText,
                    "app:7-Zip" | "app:WinRAR" | "app:Bandizip" => IconName::Archive,
                    "app:百度网盘" | "app:OneDrive" | "app:夸克网盘" => IconName::Globe,
                    "app:火绒安全" => IconName::Shield,
                    _ => IconName::AppWindow,
                };
                let toggle = Switch::new(("home-app-toggle", index))
                    .small()
                    .checked(on)
                    .color(palette.accent)
                    .accessibility_label(label.clone())
                    .on_change(cx.listener(move |studio, value: &bool, _, cx| {
                        let id = id.clone();
                        studio.edit(cx, |settings| {
                            let set = settings
                                .core
                                .behavior
                                .hidden_menus
                                .entries_mut(Scope::Files);
                            if *value {
                                set.remove(&id);
                            } else {
                                set.insert(id.clone());
                            }
                        });
                    }));
                apps_rows = apps_rows.child(
                    div()
                        .when(index > 0, |row| {
                            row.border_t_1().border_color(palette.divider)
                        })
                        .px(px(2.))
                        .py(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(item_icon_tile(icon, fallback, palette))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .font_medium()
                                .text_color(if on { palette.text } else { palette.muted })
                                .truncate()
                                .child(label),
                        )
                        .child(toggle),
                );
            }
        }
        let apps_card = div()
            .flex_1()
            .min_w_0()
            .when(!wide_bottom, |card| card.w_full())
            .rounded(px(12.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
            .p_4()
            .shadow(card_shadow(palette.is_dark))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(26.))
                                    .rounded(px(7.))
                                    .bg(palette.accent_soft)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        Icon::new(IconName::AppWindow)
                                            .size(px(14.))
                                            .text_color(palette.accent),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text)
                                    .truncate()
                                    .child(tr("右键应用管理速览", "Menu Apps Snapshot")),
                            ),
                    )
                    .child(manage_apps),
            )
            .child(apps_rows);

        let bottom = div()
            .w_full()
            .flex()
            .gap_4()
            .when(wide_bottom, |row| row.items_start())
            .when(!wide_bottom, |row| row.flex_col())
            .child(custom_card)
            .child(apps_card);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_5()
            .child(hero)
            .child(quick_controls)
            .child(bottom)
    }
}
