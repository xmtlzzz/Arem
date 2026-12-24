mod applications;
mod diagnostics;
mod home_tab;
mod inspector;
mod items_tab;
mod motion;
mod native_tab;
mod onboarding;
mod renderer_guide;
#[cfg(test)]
mod scroll_tests;
mod search;
mod system_tab;
mod theme_tab;
mod ui;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use arem_core::{
    ExecutionError, ItemAction, MenuContext, NativeMenuItem, TargetKind, UiLocale,
    build_command_plan, expand_template, localize_builtin_items,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::{ScrollableElement, ScrollableMask};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, TitleBar, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::{self, Message, Text, option_labels};
use crate::menu_view::{ContextMenuSurface, MenuModel, SurfaceMode};
use crate::{AppState, NoticeLevel, dispatch_action, popup};
use arem_runtime::settings::Settings;
use arem_runtime::ticket::MenuActivation;
use search::SearchTarget;
use system_tab::{SystemPanel, SystemSnapshot};
use theme_tab::ThemeControls;
use ui::{
    StatusTone, StudioPalette, card_shadow, chip, choices, count_pill, disclosure_group,
    empty_state, floating_shadow, form_field, inline_callout, note, pill_shadow,
    section_micro_label, segmented_control, setting_block, setting_group,
    setting_group_with_header, setting_row, status_badge, status_line, sub_tab_bar, switch,
    target_chips,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Home,
    Items,
    Organize,
    Theme,
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum OrganizeSubTab {
    #[default]
    Apps,
    Rules,
    QuickActions,
    Inspect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ThemeSubTab {
    #[default]
    Appearance,
    ColorsAndLayout,
    Icons,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SystemSubTab {
    #[default]
    Integration,
    Behavior,
    Config,
}

impl Tab {
    fn metadata(self, locale: UiLocale) -> (&'static str, &'static str, &'static str, IconName) {
        let zh = locale == UiLocale::ZhCn;
        match self {
            Self::Home => (
                "home",
                if zh { "概览" } else { "Overview" },
                if zh {
                    "一眼掌握右键菜单状态、常用开关与快捷入口。"
                } else {
                    "At-a-glance menu status, quick controls, and workspace shortcuts."
                },
                IconName::Monitor,
            ),
            Self::Items => (
                "items",
                if zh { "自定义菜单" } else { "Custom Menu" },
                Text::ItemsDescription.get(locale),
                IconName::ListTree,
            ),
            Self::Organize => (
                "organize",
                if zh { "右键整理" } else { "Organize Menu" },
                if zh {
                    "按应用一键开关第三方右键，或通过精细规则、顶部快捷栏与实景检查器整理系统菜单。"
                } else {
                    "Toggle third-party apps with real icons, refine native rules, quick actions, and live captures."
                },
                IconName::Layers,
            ),
            Self::Theme => (
                "theme",
                if zh { "外观主题" } else { "Appearance" },
                Text::ThemeDescription.get(locale),
                IconName::Palette,
            ),
            Self::System => (
                "system",
                if zh {
                    "设置与集成"
                } else {
                    "Settings & Integration"
                },
                Text::SystemDescription.get(locale),
                IconName::Settings,
            ),
        }
    }

    fn nav_index(self) -> usize {
        match self {
            Self::Home => 0,
            Self::Items => 1,
            Self::Organize => 2,
            Self::Theme => 3,
            Self::System => 4,
        }
    }
}

const SIDEBAR_NAV_COUNT: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewContext {
    File,
    Folder,
    Background,
    Multiple,
    SameExtension,
    ShiftFile,
    Taskbar,
    Virtual,
}

impl PreviewContext {
    const OPTIONS: [(Self, Text); 8] = [
        (Self::File, Text::File),
        (Self::Folder, Text::Folder),
        (Self::Background, Text::Background),
        (Self::Multiple, Text::Multiple),
        (Self::SameExtension, Text::SameExtension),
        (Self::ShiftFile, Text::ShiftFile),
        (Self::Taskbar, Text::Taskbar),
        (Self::Virtual, Text::VirtualFolder),
    ];
}

pub(crate) fn sample_context(kind: PreviewContext, locale: UiLocale) -> MenuContext {
    let mut context = match kind {
        PreviewContext::File => MenuContext::sample_file_for(locale),
        PreviewContext::Folder => MenuContext::sample_folder_for(locale),
        PreviewContext::Background => MenuContext::sample_background_for(locale),
        PreviewContext::Multiple => MenuContext::sample_multi_select_for(locale),
        PreviewContext::SameExtension => {
            let mut ctx = MenuContext::sample_multi_select_for(locale);
            if let Some(path) = ctx.paths.get_mut(1) {
                *path = std::path::Path::new(path)
                    .with_file_name("lib.rs")
                    .to_string_lossy()
                    .into_owned();
            }
            ctx
        }
        PreviewContext::ShiftFile => MenuContext::sample_shift_file_for(locale),
        PreviewContext::Taskbar => return arem_runtime::taskbar::context(),
        PreviewContext::Virtual => return MenuContext::sample_virtual_for(locale),
    };
    if kind != PreviewContext::Background {
        let sample = |id, title: &str| NativeMenuItem {
            command_id: id,
            verb: arem_core::context::infer_verb(title).map(str::to_owned),
            title: title.into(),
            raw_title: title.into(),
            ..Default::default()
        };
        let extensions = [
            NativeMenuItem {
                children: vec![
                    sample(0x1101, Text::AddArchive.get(locale)),
                    sample(0x1102, Text::ExtractHere.get(locale)),
                ],
                ..sample(0, "7-Zip")
            },
            sample(0x1103, "Git Bash Here"),
            sample(0x1104, "Git GUI Here"),
            NativeMenuItem {
                children: vec![sample(
                    0x1105,
                    if locale == UiLocale::ZhCn {
                        "特定用户…"
                    } else {
                        "Specific people…"
                    },
                )],
                ..sample(0, Text::GiveAccess.get(locale))
            },
            sample(0x1106, Text::RestoreVersions.get(locale)),
        ];
        // Keep the illustrative third-party entries ahead of file operations.
        let index = context
            .native_items
            .iter()
            .position(|item| item.is_separator)
            .unwrap_or(context.native_items.len());
        context.native_items.splice(index..index, extensions);
    }
    context
}

pub(crate) fn describe_activation(activation: &MenuActivation, context: &MenuContext) -> Message {
    match activation {
        MenuActivation::Dismissed => Text::MenuDismissed.into(),
        MenuActivation::Native { command_id, title } => Message::bilingual(|locale| {
            format!(
                "{} · {title} (cmd_id={command_id})",
                Text::Native.get(locale)
            )
        }),
        MenuActivation::Custom { title, action, .. } => {
            let detail = match action {
                ItemAction::BrowseFolder { path } => path.clone().into(),
                ItemAction::CreateFile { name, .. } | ItemAction::CreateFolder { name } => {
                    Message::bilingual(|locale| {
                        format!(
                            "{} · {}",
                            Text::CreatePreview.get(locale),
                            arem_core::create::example_name(name).unwrap_or_else(str::to_owned)
                        )
                    })
                }
                ItemAction::Launch { .. } | ItemAction::ShellCommand { .. } => {
                    match build_command_plan(action, context, None) {
                        Ok(plans) if plans.is_empty() => Text::NoSelectedPaths.into(),
                        Ok(plans) => {
                            let first = &plans[0];
                            let program = if first.program.contains(' ') {
                                format!("\"{}\"", first.program)
                            } else {
                                first.program.clone()
                            };
                            let command = format!("{program} {}", first.windows_parameters());
                            if plans.len() > 1 {
                                Message::bilingual(|locale| {
                                    format!(
                                        "{} · {}",
                                        command.trim_end(),
                                        i18n::run_count(locale, plans.len())
                                    )
                                })
                            } else {
                                command.trim_end().to_owned().into()
                            }
                        }
                        Err(ExecutionError::EmptyProgram) => Text::EmptyProgram.into(),
                        Err(err) => err.to_string().into(),
                    }
                }
                ItemAction::CopyText { template } => {
                    let value = expand_template(template, context, None);
                    Message::bilingual(|locale| format!("{} {value}", Text::Copy.get(locale)))
                }
                ItemAction::OpenUrl { url } => expand_template(url, context, None).into(),
                ItemAction::Builtin { command } => i18n::builtin_label(*command).into(),
            };
            Message::bilingual(|locale| {
                format!(
                    "{} · {title} → {}",
                    Text::Custom.get(locale),
                    detail.get(locale)
                )
            })
        }
    }
}

struct Field {
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct AreaField {
    input: Entity<TextareaState>,
    _subscription: Subscription,
}

struct StudioToast;

pub(crate) struct StudioView {
    state: Entity<AppState>,
    app_icon: Arc<Image>,
    focus_handle: FocusHandle,
    tab: Tab,
    pub(super) organize_sub_tab: OrganizeSubTab,
    pub(super) theme_sub_tab: ThemeSubTab,
    pub(super) system_sub_tab: SystemSubTab,
    search_input: Entity<InputState>,
    search_query: String,
    search_jump: Option<(SearchTarget, ScrollAnchor)>,
    _search_sub: Subscription,
    _release_sub: Subscription,
    preview_override: Option<bool>,
    quick_templates_open: bool,
    native_presets_open: bool,
    item_level: Vec<usize>,
    selected_item: Option<usize>,
    selected_native: Option<usize>,
    inspector: inspector::Inspector,
    applications: applications::Panel,
    fields: HashMap<String, Field>,
    areas: HashMap<String, AreaField>,
    theme_controls: ThemeControls,
    item_advanced: bool,
    item_custom_scope: bool,
    item_browsing: bool,
    onboarding: onboarding::OnboardingState,
    renderer_guide: renderer_guide::RendererGuide,
    item_list_scroll: ScrollHandle,
    child_list_scroll: ScrollHandle,
    native_list_scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    onboarding_body_scroll: ScrollHandle,
    preview_context: PreviewContext,
    preview_renderer: popup::PreviewRenderer,
    preview: Entity<ContextMenuSurface>,
    execute_preview: bool,
    preview_log: VecDeque<Message>,
    generation: u64,
    preview_revision: u64,
    system: SystemPanel,
    _settings_observer: Subscription,
}

impl StudioView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = state.read(cx);
        let locale = data.draft.core.behavior.locale;
        let generation = data.generation;
        let preview_revision = data.revision;
        let pending_notices = data.has_pending_notices();
        let onboarding = onboarding::OnboardingState::detect(data.config_load_failed);
        let guide = renderer_guide::RendererGuide::detect();
        let model = MenuModel::new(&data.draft, &sample_context(PreviewContext::File, locale));
        let view = cx.weak_entity();
        let preview = cx.new(|cx| {
            ContextMenuSurface::new(
                model,
                SurfaceMode::Preview,
                move |activation, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if view.inspecting() {
                            return;
                        }
                        let context = sample_context(view.preview_context, view.locale(cx));
                        view.record(activation, context, view.execute_preview, cx);
                    });
                },
                window,
                cx,
            )
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(Text::SearchSettingsPlaceholder.get(locale))
        });
        let search_sub = cx.subscribe_in(&search_input, window, |studio, input, event, _, cx| {
            if let InputEvent::Change = event {
                studio.search_query = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        let release_sub = cx.on_release(|view, _| view.inspector.cancel_remote_async());
        let observer = cx.observe_in(&state, window, |view, state, window, cx| {
            let data = state.read(cx);
            let generation = data.generation;
            let revision = data.revision;
            if view.generation != generation {
                view.generation = generation;
                view.item_level.clear();
                view.selected_item = Some(0);
                view.selected_native = Some(0);
                view.inspector.tab_changed();
                view.clear_fields();
                view.item_advanced = false;
                view.item_custom_scope = false;
                view.item_list_scroll.scroll_to_item(0);
                view.child_list_scroll.scroll_to_item(0);
                view.native_list_scroll.scroll_to_item(0);
                view.theme_controls.reset_widgets();
            }
            let captured = view.inspector.receive();
            if captured {
                if view.tab == Tab::Organize && view.organize_sub_tab == OrganizeSubTab::Apps {
                    view.accept_app_capture();
                }
                view.clear_fields();
                view.execute_preview = false;
                view.preview_log.clear();
            }
            if view.preview_revision != revision || captured {
                view.preview_revision = revision;
                view.update_preview(captured, window, cx);
            }
            view.flush_pending_notices(true, window, cx);
            cx.notify();
        });
        let system = SystemPanel::new(cx);
        let mut view = Self {
            state,
            app_icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../../assets/arem-taskbar.png").to_vec(),
            )),
            focus_handle: cx.focus_handle(),
            tab: Tab::Home,
            organize_sub_tab: OrganizeSubTab::default(),
            theme_sub_tab: ThemeSubTab::default(),
            system_sub_tab: SystemSubTab::default(),
            search_input,
            search_query: String::new(),
            search_jump: None,
            _search_sub: search_sub,
            _release_sub: release_sub,
            preview_override: None,
            quick_templates_open: false,
            native_presets_open: false,
            item_level: Vec::new(),
            selected_item: Some(0),
            selected_native: Some(0),
            inspector: inspector::Inspector::default(),
            applications: Default::default(),
            fields: HashMap::new(),
            areas: HashMap::new(),
            theme_controls: ThemeControls::default(),
            item_advanced: false,
            item_custom_scope: false,
            item_browsing: false,
            onboarding,
            renderer_guide: guide,
            item_list_scroll: ScrollHandle::new(),
            child_list_scroll: ScrollHandle::new(),
            native_list_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            onboarding_body_scroll: ScrollHandle::new(),
            preview_context: PreviewContext::File,
            preview_renderer: popup::PreviewRenderer::Auto,
            preview,
            execute_preview: false,
            preview_log: VecDeque::new(),
            generation,
            preview_revision,
            system,
            _settings_observer: observer,
        };
        if pending_notices {
            let weak = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.flush_pending_notices(false, window, cx);
                });
            });
        }
        view.refresh_apps(cx);
        if view.onboarding.open {
            view.focus_handle.focus(window, cx);
        }
        view
    }

    fn edit(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Settings)) {
        self.state.update(cx, |state, cx| state.edit(edit, cx));
    }

    fn continuous_edit(
        &mut self,
        control: EntityId,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.state.update(cx, |state, _| {
            state.history.control = Some(control.as_u64())
        });
        change(self, cx);
        self.state
            .update(cx, |state, _| state.history.control = None);
    }

    fn locale(&self, cx: &App) -> UiLocale {
        self.state.read(cx).draft.core.behavior.locale
    }

    fn draft_is_dirty(&self, cx: &App) -> bool {
        let data = self.state.read(cx);
        data.draft != data.applied
    }

    fn save_config(&mut self, cx: &mut Context<Self>) {
        let saved = self.state.update(cx, AppState::save);
        if saved {
            self.onboarding.dismiss();
        }
        cx.notify();
    }

    fn flush_pending_notices(
        &self,
        allow_defer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.root::<gpui_kit::base::Root>().is_none() {
            if allow_defer {
                let weak = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.flush_pending_notices(false, window, cx);
                    });
                });
            }
            return;
        }
        let notices = self.state.update(cx, |state, _| state.take_notices());
        if notices.is_empty() {
            return;
        }
        let locale = self.locale(cx);
        let palette = StudioPalette::new(cx);
        for notice in notices {
            let notification_type = match notice.level {
                NoticeLevel::Info => NotificationType::Info,
                NoticeLevel::Success => NotificationType::Success,
                NoticeLevel::Warning => NotificationType::Warning,
                NoticeLevel::Error => NotificationType::Error,
            };
            let key = match notice.level {
                NoticeLevel::Error => notice.id as usize,
                _ => (1usize << 31) | (notice.title as usize),
            };
            let notification = Notification::new()
                .id1::<StudioToast>(key)
                .title(notice.title.get(locale))
                .message(notice.text.get(locale))
                .with_type(notification_type)
                .autohide(true)
                .font_family(crate::theme::studio_font_family(locale))
                .text_color(palette.text)
                .border_1()
                .border_color(palette.border)
                .max_h(px(220.));
            window.push_notification(notification, cx);
        }
    }

    fn toggle_locale(&mut self, cx: &mut Context<Self>) {
        let next = match self.locale(cx) {
            UiLocale::ZhCn => UiLocale::EnUs,
            UiLocale::EnUs => UiLocale::ZhCn,
        };
        self.edit(cx, |settings| {
            settings.core.behavior.locale = next;
            localize_builtin_items(&mut settings.core, next);
        });
        for key in ["item-title", "native-title", "native-operation-title"] {
            self.fields.remove(key);
        }
    }

    fn preview_visible(&self, window: &Window) -> bool {
        if self.tab == Tab::Home {
            return false;
        }
        self.inspecting()
            || self.preview_override.unwrap_or(
                !matches!(
                    (self.tab, self.organize_sub_tab),
                    (Tab::System, _) | (Tab::Organize, OrganizeSubTab::Apps)
                ) && window.viewport_size().width >= px(1100.),
            )
    }

    fn toggle_preview(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.inspecting() {
            return;
        }
        let next = !self.preview_visible(window);
        self.preview_override = Some(next);
        cx.notify();
    }

    fn switch_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        if matches!(tab, Tab::Organize | Tab::Home) && self.applications.catalog.is_none() {
            self.refresh_apps(cx);
        }
        self.clear_fields();
        self.inspector.tab_changed();
        self.update_preview(true, window, cx);
        self.editor_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_query.is_empty() {
            return;
        }
        self.search_query.clear();
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn jump_to_search(
        &mut self,
        target: SearchTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_tab(target.tab(), window, cx);
        match target {
            SearchTarget::Applications => self.organize_sub_tab = OrganizeSubTab::Apps,
            SearchTarget::NativeRules => self.organize_sub_tab = OrganizeSubTab::Rules,
            SearchTarget::NativeQuickActions => {
                self.organize_sub_tab = OrganizeSubTab::QuickActions
            }
            SearchTarget::InspectorCapture => self.organize_sub_tab = OrganizeSubTab::Inspect,
            SearchTarget::ThemePresets | SearchTarget::ThemeMaterial => {
                self.theme_sub_tab = ThemeSubTab::Appearance;
            }
            SearchTarget::ThemeColors | SearchTarget::ThemeBehavior => {
                self.theme_sub_tab = ThemeSubTab::ColorsAndLayout;
            }
            SearchTarget::ThemeIcons => self.theme_sub_tab = ThemeSubTab::Icons,
            SearchTarget::SystemIntegration
            | SearchTarget::SystemRenderer
            | SearchTarget::SystemUpdates => {
                self.system_sub_tab = SystemSubTab::Integration;
            }
            SearchTarget::SystemFileMenu
            | SearchTarget::SystemTaskbar
            | SearchTarget::SystemBypass
            | SearchTarget::SystemDiagnostics => {
                self.system_sub_tab = SystemSubTab::Behavior;
            }
            SearchTarget::SystemConfig
            | SearchTarget::SystemHistory
            | SearchTarget::SystemModules
            | SearchTarget::SystemImportToml => {
                self.system_sub_tab = SystemSubTab::Config;
            }
            _ => {}
        }
        if target == SearchTarget::Applications && self.applications.catalog.is_none() {
            self.refresh_apps(cx);
        }
        match target {
            SearchTarget::ItemsScene if !self.item_level.is_empty() => {
                let parent = self.item_level[0];
                self.select_item(&[], parent, true, cx);
            }
            SearchTarget::ItemsTemplates => self.quick_templates_open = true,
            SearchTarget::ItemsAdvanced => self.item_advanced = true,
            SearchTarget::SystemFileMenu => self.system.show_file_menu_advanced = true,
            SearchTarget::SystemDiagnostics => self.system.show_diagnostics = true,
            SearchTarget::SystemModules => self.system.show_modules = true,
            SearchTarget::SystemImportToml => self.system.show_import = true,
            _ => {}
        }
        if self.system.show_diagnostics {
            self.refresh_remote_timings(cx);
        }
        self.editor_scroll.set_offset(point(px(0.), px(0.)));
        let section = if target == SearchTarget::SystemBypass {
            SearchTarget::SystemTaskbar
        } else {
            target
        };
        self.search_jump = Some((
            section,
            ScrollAnchor::for_handle(self.editor_scroll.clone()),
        ));
        self.clear_search(window, cx);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn search_section(&self, target: SearchTarget, section: Div) -> impl IntoElement + use<> {
        let anchor = self
            .search_jump
            .as_ref()
            .filter(|(pending, _)| *pending == target)
            .map(|(_, anchor)| anchor.clone());
        section
            .id(("settings-section", target as usize))
            .anchor_scroll(anchor)
    }

    fn clear_fields(&mut self) {
        self.fields.clear();
        self.areas.clear();
    }

    fn update_preview(&self, reset: bool, window: &mut Window, cx: &mut Context<Self>) {
        let settings = &self.state.read(cx).draft;
        let model = if self.inspecting() {
            MenuModel::from_shell(settings, self.inspector.snapshot.as_ref().unwrap())
        } else {
            MenuModel::new(
                settings,
                &sample_context(self.preview_context, self.locale(cx)),
            )
        };
        self.preview.update(cx, |preview, cx| {
            preview.replace_model(model, reset, window, cx)
        });
    }

    fn select_preview_context(
        &mut self,
        context: PreviewContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_context = context;
        self.update_preview(true, window, cx);
        cx.notify();
    }

    fn log(&mut self, message: Message, cx: &mut Context<Self>) {
        self.preview_log.push_front(message);
        self.preview_log.truncate(25);
        cx.notify();
    }

    fn record(
        &mut self,
        activation: MenuActivation,
        context: MenuContext,
        execute: bool,
        cx: &mut Context<Self>,
    ) {
        self.log(describe_activation(&activation, &context), cx);
        if execute
            && let MenuActivation::Custom { title, action, .. } = activation
            && !action.is_creation()
        {
            let result = dispatch_action(&self.state, action, context, cx);
            cx.spawn(async move |view, cx| {
                let outcome = match result.await {
                    Ok(()) => Message::bilingual(|locale| {
                        format!("{} · {title}", Text::PreviewExecuted.get(locale))
                    }),
                    Err(err) => Message::bilingual(|locale| {
                        format!("{} · {title} · {err}", Text::PreviewFailed.get(locale))
                    }),
                };
                let _ = view.update(cx, |view, cx| view.log(outcome, cx));
            })
            .detach();
        }
    }

    fn pop_out(&self, cx: &mut Context<Self>) {
        // A saved menu snapshot must never re-enter live command dispatch.
        if self.inspecting() {
            return;
        }
        let mut context = sample_context(self.preview_context, self.locale(cx));
        (context.cursor_x, context.cursor_y) = arem_win::cursor_pos();
        let settings = self.state.read(cx).draft.clone();
        let execute = self.execute_preview;
        let studio = cx.weak_entity();
        let active_context = context.clone();
        popup::open_preview(
            &self.state,
            &settings,
            &context,
            self.preview_renderer,
            move |activation, cx| {
                let _ = studio.update(cx, |studio, cx| {
                    studio.record(activation, active_context.clone(), execute, cx)
                });
            },
            cx,
        );
    }

    fn form_input(
        &mut self,
        spec: FieldSpec<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) -> Div {
        let FieldSpec {
            key,
            label,
            value,
            placeholder,
        } = spec;
        let field = self.fields.entry(key.to_owned()).or_insert_with(|| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
            });
            let subscription =
                cx.subscribe_in(&input, window, move |studio, input, event, _, cx| {
                    if let InputEvent::Change = event {
                        studio.continuous_edit(input.entity_id(), cx, |studio, cx| {
                            change(studio, input.read(cx).value().to_string(), cx);
                        });
                    }
                });
            Field {
                input,
                _subscription: subscription,
            }
        });
        if field.input.read(cx).presentation().placeholder().as_str() != placeholder {
            field.input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }
        form_field(key, label, Input::new(&field.input).aria_label(label))
    }

    fn form_area(
        &mut self,
        spec: FieldSpec<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) -> Div {
        let FieldSpec {
            key,
            label,
            value,
            placeholder,
        } = spec;
        let field = self.areas.entry(key.to_owned()).or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(3)
                    .default_value(value)
                    .placeholder(placeholder)
            });
            let subscription =
                cx.subscribe_in(&input, window, move |studio, input, event, _, cx| {
                    if let InputEvent::Change = event {
                        studio.continuous_edit(input.entity_id(), cx, |studio, cx| {
                            change(studio, input.read(cx).value().to_string(), cx);
                        });
                    }
                });
            AreaField {
                input,
                _subscription: subscription,
            }
        });
        if field.input.read(cx).presentation().placeholder().as_str() != placeholder {
            field.input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }
        form_field(key, label, Textarea::new(&field.input).aria_label(label))
    }

    fn heading(&self, preview_open: bool, cx: &Context<Self>) -> impl IntoElement {
        let palette = StudioPalette::new(cx);
        let data = self.state.read(cx);
        let locale = self.locale(cx);
        let zh = locale == UiLocale::ZhCn;
        let dirty = data.draft != data.applied;
        let preview_btn_style = ButtonCustomVariant::new(cx)
            .color(if preview_open {
                palette.accent_soft
            } else {
                gpui_kit::transparent_black()
            })
            .foreground(if preview_open {
                palette.accent
            } else {
                palette.muted
            })
            .hover(palette.hover)
            .active(palette.accent.opacity(0.22))
            .shadow(false);
        let guide_btn_style = ButtonCustomVariant::new(cx)
            .color(if self.onboarding.open {
                palette.accent_soft
            } else {
                gpui_kit::transparent_black()
            })
            .foreground(if self.onboarding.open {
                palette.accent
            } else {
                palette.muted
            })
            .hover(palette.hover)
            .active(palette.accent.opacity(0.22))
            .shadow(false);

        let save_btn = {
            let btn = Button::new("save-config")
                .small()
                .icon(IconName::Save)
                .label(Text::SaveConfig.get(locale))
                .tooltip(SharedString::from(format!(
                    "{} · Ctrl+S",
                    Text::SaveConfig.get(locale)
                )))
                .on_click(cx.listener(|this, _, _, cx| this.save_config(cx)));
            if dirty { btn.primary() } else { btn.ghost() }
        };
        let toggle_preview = Button::new("toggle-preview")
            .small()
            .compact()
            .disabled(self.inspecting())
            .custom(preview_btn_style)
            .icon(IconName::Columns2)
            .tooltip(Text::TogglePreview.get(locale))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)));
        let guide_btn = Button::new("open-onboarding")
            .small()
            .compact()
            .custom(guide_btn_style)
            .icon(if self.onboarding.open {
                IconName::Star
            } else {
                IconName::Info
            })
            .label(if zh { "向导" } else { "Guide" })
            .tooltip(if zh {
                "打开新手配置向导"
            } else {
                "Open setup guide"
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if this.onboarding.open {
                    this.onboarding.dismiss();
                } else {
                    this.onboarding.reopen();
                    this.onboarding_body_scroll
                        .set_offset(point(px(0.), px(0.)));
                    this.focus_handle.focus(window, cx);
                }
                cx.notify();
            }));

        TitleBar::new()
            .h(px(44.))
            .bg(palette.sidebar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .child(img(self.app_icon.clone()).size(px(18.)).flex_shrink_0())
                    .child(
                        div()
                            .font_semibold()
                            .text_size(px(13.))
                            .text_color(palette.text)
                            .child("Arem"),
                    ),
            )
            .child(
                div()
                    // Keep the caption's drag hitbox behind these controls.
                    // Otherwise Windows consumes clicks as title-bar drags.
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pr_3()
                    .child(guide_btn)
                    .when(!self.onboarding.open && self.tab != Tab::Home, |bar| {
                        bar.child(toggle_preview)
                    })
                    .child(save_btn),
            )
    }

    fn sidebar(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let (items_count, native_count, hidden_count, runtime_enabled) = {
            let data = self.state.read(cx);
            let hidden = &data.draft.core.behavior.hidden_menus;
            (
                data.draft.core.items.len(),
                data.draft.core.native_rules.len(),
                hidden.files.len() + hidden.background.len() + hidden.new.len(),
                data.runtime_enabled,
            )
        };
        let hook_ok = self.system.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.hook.com_registered && snapshot.hook.handlers_registered
        });
        let ipc_ok = {
            let data = self.state.read(cx);
            data.pipe.is_some()
                || self
                    .system
                    .snapshot
                    .as_ref()
                    .is_some_and(SystemSnapshot::resident_online)
        };
        let inspector_armed = self.inspector.armed();
        let inspector_snapshot = self.inspector.snapshot.is_some();
        let system_snapshot = self.system.snapshot.is_some();

        let search_box = div().w_full().pb_2().child(
            Input::new(&self.search_input)
                .small()
                .prefix(
                    Icon::new(IconName::Search)
                        .size(px(13.))
                        .text_color(palette.subtle),
                )
                .when(self.search_query.is_empty(), |input| {
                    input.suffix(
                        gpui_kit::component::kbd::Kbd::label("Ctrl+F").text_color(palette.subtle),
                    )
                })
                .cleanable(true)
                .aria_label(Text::SearchSettingsPlaceholder.get(locale)),
        );

        let nav_body = if !self.search_query.trim().is_empty() {
            let matches = search::search_settings(&self.search_query);
            let mut results = div()
                .id("sidebar-search-results")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(3.));
            if matches.is_empty() {
                results = results.child(
                    div()
                        .px_2()
                        .py_6()
                        .text_xs()
                        .text_center()
                        .text_color(palette.muted)
                        .child(Text::NoSettingsFound.get(locale)),
                );
            } else {
                for entry in matches {
                    let target = entry.target;
                    results = results.child(
                        div()
                            .id(entry.id)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(palette.hover))
                            .on_click(cx.listener(move |studio, _, window, cx| {
                                studio.jump_to_search(target, window, cx)
                            }))
                            .child(
                                Icon::new(entry.icon)
                                    .size(px(14.))
                                    .text_color(palette.accent)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(palette.text)
                                            .truncate()
                                            .child(entry.title.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(palette.subtle)
                                            .truncate()
                                            .child(entry.tab_label.get(locale)),
                                    ),
                            ),
                    );
                }
            }
            results
        } else {
            let groups: [(&'static str, &[Tab]); 2] = [
                (
                    if locale == UiLocale::ZhCn {
                        "工作台"
                    } else {
                        "Workspace"
                    },
                    &[Tab::Home, Tab::Items, Tab::Organize],
                ),
                (
                    if locale == UiLocale::ZhCn {
                        "定制与系统"
                    } else {
                        "Preferences"
                    },
                    &[Tab::Theme, Tab::System],
                ),
            ];
            let base: SharedString = "sidebar-nav-pill".into();
            let track = motion::slide_track(base.clone(), SIDEBAR_NAV_COUNT, window, cx);
            let selected_ix = self.tab.nav_index();
            let pill = motion::sliding_pill(base, selected_ix, &track, window, cx);
            let pill_ready = pill
                .as_ref()
                .is_some_and(|pill| pill.width > px(0.) && pill.height > px(0.));
            let selection_epoch = pill.as_ref().map(|pill| pill.epoch).unwrap_or(0);
            let view = window.current_view();
            let hover = motion::HoverTracker::new("sidebar-nav-hover", window, cx);
            let pointer_hover = hover.hovered(cx);

            let mut inner = div()
                .relative()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .on_prepaint(motion::capture_container(track.clone()));
            if let Some(pill) = pill.filter(|pill| pill.width > px(0.) && pill.height > px(0.)) {
                inner = inner.child(
                    div()
                        .absolute()
                        .left(pill.left)
                        .top(pill.top)
                        .w(pill.width)
                        .h(pill.height)
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .pl(px(6.))
                        .bg(if palette.is_dark {
                            palette.active
                        } else {
                            palette.raised
                        })
                        .shadow(pill_shadow(palette.is_dark))
                        .border_1()
                        .border_color(palette.border)
                        .child(
                            div()
                                .w(px(2.5))
                                .h(px(15.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(palette.accent),
                        ),
                );
            }
            for (group_index, (group_label, tabs)) in groups.into_iter().enumerate() {
                inner = inner.child(
                    section_micro_label(group_label, cx).when(group_index == 0, |el| el.pt_1()),
                );
                for &tab in tabs {
                    let row_ix = tab.nav_index();
                    let (id, label, _, icon) = tab.metadata(locale);
                    let active = self.tab == tab;
                    let hovered = pointer_hover == Some(row_ix) && !active;
                    let trailing: Option<AnyElement> = match tab {
                        Tab::Items => {
                            Some(count_pill(items_count.to_string(), active, cx).into_any_element())
                        }
                        Tab::Organize if inspector_armed => Some(
                            div()
                                .size(px(7.))
                                .rounded_full()
                                .bg(palette.warning)
                                .into_any_element(),
                        ),
                        Tab::Organize if inspector_snapshot => Some(
                            div()
                                .size(px(7.))
                                .rounded_full()
                                .bg(palette.success)
                                .into_any_element(),
                        ),
                        Tab::Organize if hidden_count + native_count > 0 => Some(
                            count_pill((hidden_count + native_count).to_string(), active, cx)
                                .into_any_element(),
                        ),
                        Tab::System if system_snapshot => Some(
                            div()
                                .size(px(7.))
                                .rounded_full()
                                .bg(if hook_ok {
                                    palette.success
                                } else {
                                    palette.warning
                                })
                                .into_any_element(),
                        ),
                        _ => None,
                    };
                    let mut row = div()
                        .id(id)
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .h(px(34.))
                        .pl(px(7.))
                        .pr(px(11.))
                        .rounded(px(8.))
                        .cursor_pointer();
                    row = row
                        .active(move |style| {
                            style.bg(palette.accent.opacity(if active { 0.12 } else { 0.18 }))
                        })
                        .on_hover(hover.bind(row_ix))
                        .on_prepaint(motion::capture_item(track.clone(), row_ix, active, view))
                        .on_click(cx.listener(move |studio, _, window, cx| {
                            studio.switch_tab(tab, window, cx)
                        }));
                    if active && !pill_ready {
                        row = row.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .rounded(px(8.))
                                .bg(if palette.is_dark {
                                    palette.active
                                } else {
                                    palette.raised
                                })
                                .shadow(pill_shadow(palette.is_dark))
                                .border_1()
                                .border_color(palette.border),
                        );
                    }
                    if hovered {
                        row = row.child(motion::hover_layer(
                            format!("sidebar-nav-hover-{row_ix}"),
                            palette.hover,
                            px(8.),
                        ));
                    }
                    row = row.child(
                        div()
                            .w(px(2.5))
                            .h(px(15.))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(if active && !pill_ready {
                                palette.accent
                            } else {
                                gpui_kit::transparent_black()
                            }),
                    );
                    row = row.child(Icon::new(icon).size(px(15.)).flex_shrink_0().text_color(
                        if active {
                            palette.accent
                        } else {
                            palette.muted
                        },
                    ));
                    let label_el = div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.))
                        .truncate()
                        .when(active, |el| el.font_semibold())
                        .child(label);
                    let label_el = if active {
                        motion::animated_text_color(
                            label_el,
                            format!("sidebar-nav-select-{row_ix}"),
                            selection_epoch,
                            palette.muted,
                            palette.text,
                        )
                    } else if hovered {
                        motion::hover_text_color(
                            label_el,
                            format!("sidebar-nav-hover-text-{row_ix}"),
                            palette.muted,
                            palette.text,
                        )
                    } else {
                        label_el.text_color(palette.muted).into_any_element()
                    };
                    row = row
                        .child(label_el)
                        .when_some(trailing, |item, badge| item.child(badge));
                    inner = inner.child(row);
                }
            }
            div()
                .id("sidebar-nav")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .child(inner)
        };

        let status_hover = motion::HoverTracker::new("sidebar-status-hover", window, cx);
        let status_hovered = status_hover.hovered(cx) == Some(0);
        let mut status_card = div()
            .id("sidebar-status-card")
            .relative()
            .cursor_pointer()
            .rounded(px(7.))
            .px(px(6.))
            .py(px(5.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .on_hover(status_hover.bind(0))
            .active(move |style| style.bg(palette.accent.opacity(0.12)))
            .on_click(cx.listener(|studio, _, window, cx| {
                studio.system_sub_tab = SystemSubTab::Integration;
                if studio.tab == Tab::System {
                    cx.notify();
                } else {
                    studio.switch_tab(Tab::System, window, cx);
                }
            }));
        if status_hovered {
            status_card = status_card.child(motion::hover_layer(
                "sidebar-status-card-hover",
                palette.hover.opacity(0.7),
                px(7.),
            ));
        }
        status_card = status_card
            .child(status_line(
                Text::ExplorerHook.get(locale),
                (if self.system.snapshot.is_none() {
                    Text::Checking
                } else if hook_ok {
                    Text::Registered
                } else {
                    Text::PendingRegistration
                })
                .get(locale),
                hook_ok,
                palette,
            ))
            .child(status_line(
                "IPC",
                (if ipc_ok {
                    Text::Listening
                } else {
                    Text::Offline
                })
                .get(locale),
                ipc_ok,
                palette,
            ));

        let footer = div()
            .mt_3()
            .p(px(10.))
            .rounded(px(10.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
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
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(div().size(px(6.)).rounded_full().flex_shrink_0().bg(
                                if runtime_enabled {
                                    palette.success
                                } else {
                                    palette.subtle
                                },
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(if runtime_enabled {
                                        palette.text
                                    } else {
                                        palette.muted
                                    })
                                    .child(
                                        if runtime_enabled {
                                            Text::StatusEnabled
                                        } else {
                                            Text::StatusPaused
                                        }
                                        .get(locale),
                                    ),
                            ),
                    )
                    .child(
                        Switch::new("global-enabled")
                            .small()
                            .checked(runtime_enabled)
                            .color(palette.accent)
                            .accessibility_label(Text::EnableArem.get(locale))
                            .tooltip(Text::EnableArem.get(locale))
                            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.set_enabled(*enabled, cx))
                            })),
                    ),
            )
            .child(status_card)
            .child(
                div()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(palette.divider)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(px(10.5))
                    .text_color(palette.subtle)
                    .child(concat!("v", env!("CARGO_PKG_VERSION")))
                    .child(
                        Button::new("studio-locale")
                            .small()
                            .compact()
                            .ghost()
                            .label("中 / EN")
                            .accessibility_label(Text::SwitchLanguage.get(locale))
                            .tooltip(Text::SwitchLanguage.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_locale(cx))),
                    ),
            );

        div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(palette.sidebar)
            .border_r_1()
            .border_color(palette.border)
            .p_3()
            .child(search_box)
            .child(nav_body)
            .child(footer)
    }

    fn preview_panel(&self, width: f32, cx: &Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let settings = &self.state.read(cx).draft;
        let (menu_width, menu_height) = self.preview.read(cx).preferred_size();
        let context = sample_context(self.preview_context, locale);
        let native = popup::PreviewRenderer::Auto
            .route(
                settings,
                &context,
                arem_win::native_menu::is_screen_reader_active(),
            )
            .unwrap_or(false);
        let auto_label = match (locale == UiLocale::ZhCn, native) {
            (true, true) => "跟随 · Win32",
            (true, false) => "跟随 · GPUI",
            (false, true) => "Auto · Win32",
            (false, false) => "Auto · GPUI",
        };
        let description = match context.paths.as_slice() {
            [] if self.preview_context == PreviewContext::Taskbar => {
                Text::TaskbarBlank.get(locale).into()
            }
            [] if self.preview_context == PreviewContext::Virtual => {
                Text::VirtualPreview.get(locale).into()
            }
            [path] => path.clone(),
            [] => context.directory.unwrap_or_default(),
            paths => i18n::selected_count(locale, paths.len()),
        };
        let scene = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(palette.border)
            .shadow(card_shadow(palette.is_dark))
            .bg(linear_gradient(
                145.,
                linear_color_stop(palette.preview, 0.),
                linear_color_stop(palette.preview_bottom, 1.),
            ))
            .child(
                div()
                    .w(px(menu_width + 24.))
                    .max_w_full()
                    .h(px(menu_height + 44.))
                    .max_h_full()
                    .child(self.preview.clone()),
            );
        let extra_active = matches!(
            self.preview_context,
            PreviewContext::SameExtension
                | PreviewContext::ShiftFile
                | PreviewContext::Taskbar
                | PreviewContext::Virtual
        );
        let more_label: SharedString = match self.preview_context {
            PreviewContext::SameExtension => Text::SameExtension.get(locale).into(),
            PreviewContext::ShiftFile => Text::ShiftFile.get(locale).into(),
            PreviewContext::Taskbar => Text::Taskbar.get(locale).into(),
            PreviewContext::Virtual => Text::VirtualFolder.get(locale).into(),
            _ => (if locale == UiLocale::ZhCn {
                "更多"
            } else {
                "More"
            })
            .into(),
        };
        let more_tip: SharedString = if locale == UiLocale::ZhCn {
            "更多菜单场景".into()
        } else {
            "More menu scenarios".into()
        };
        let more_button = if extra_active {
            Button::new("preview-more-btn")
                .small()
                .compact()
                .label(more_label)
                .icon(IconName::ChevronDown)
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(palette.accent_soft)
                        .foreground(palette.accent)
                        .hover(palette.hover)
                        .active(palette.accent.opacity(0.22))
                        .shadow(false),
                )
        } else {
            Button::new("preview-more-btn")
                .small()
                .compact()
                .secondary()
                .label(more_label)
                .icon(IconName::ChevronDown)
        }
        .tooltip(more_tip);
        let weak = cx.weak_entity();
        let active_context = self.preview_context;
        let more_popover = Popover::new("preview-more-contexts")
            .anchor(Anchor::TopRight)
            .trigger(more_button)
            .content(move |_, _, cx| {
                const EXTRA_CONTEXTS: [(PreviewContext, Text); 4] = [
                    (PreviewContext::SameExtension, Text::SameExtension),
                    (PreviewContext::ShiftFile, Text::ShiftFile),
                    (PreviewContext::Taskbar, Text::Taskbar),
                    (PreviewContext::Virtual, Text::VirtualFolder),
                ];
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w(px(164.))
                    .children(EXTRA_CONTEXTS.into_iter().map(|(context, label)| {
                        let weak = weak.clone();
                        let selected = context == active_context;
                        div()
                            .id(("preview-more-item", context as usize))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_xs()
                            .when(selected, |row| {
                                row.bg(palette.accent_soft)
                                    .text_color(palette.accent)
                                    .font_medium()
                            })
                            .when(!selected, |row| {
                                row.text_color(palette.text)
                                    .hover(move |s| s.bg(palette.hover))
                            })
                            .child(label.get(locale))
                            .when(selected, |row| {
                                row.child(
                                    Icon::new(IconName::Check)
                                        .size(px(13.))
                                        .text_color(palette.accent),
                                )
                            })
                            .on_click(cx.listener(move |popover, _, window, cx| {
                                let _ = weak.update(cx, |studio, cx| {
                                    studio.select_preview_context(context, window, cx);
                                });
                                popover.dismiss(window, cx);
                            }))
                    }))
            });
        let activity_hint = self.preview_log.is_empty();
        let activity_text: SharedString = self
            .preview_log
            .front()
            .map(|message| message.get(locale))
            .unwrap_or_else(|| Text::PreviewHint.get(locale).into());
        let activity_strip = div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .truncate()
                    .text_color(if activity_hint {
                        palette.subtle
                    } else {
                        palette.muted
                    })
                    .child(activity_text),
            )
            .child(
                div().flex_shrink_0().child(
                    Switch::new("run-preview")
                        .small()
                        .checked(self.execute_preview)
                        .color(palette.accent)
                        .label(if locale == UiLocale::ZhCn {
                            "执行"
                        } else {
                            "Run"
                        })
                        .tooltip(Text::ExecutePreview.get(locale))
                        .accessibility_label(Text::ExecutePreview.get(locale))
                        .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                            studio.execute_preview = *checked;
                            cx.notify();
                        })),
                ),
            );
        div()
            .w(px(width))
            .flex_shrink_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p_4()
            .bg(palette.sidebar)
            .border_l_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(palette.text)
                            .child(Text::LivePreview.get(locale)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("pop-out")
                                    .small()
                                    .compact()
                                    .ghost()
                                    .disabled(self.inspecting())
                                    .icon(IconName::ExternalLink)
                                    .tooltip(Text::PopOut.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| this.pop_out(cx))),
                            )
                            .when(
                                settings.core.enabled && settings.core.behavior.enable_search,
                                |actions| {
                                    actions.child(
                                        Button::new("preview-search")
                                            .small()
                                            .compact()
                                            .ghost()
                                            .icon(IconName::Search)
                                            .tooltip(Text::PreviewSearch.get(locale))
                                            .on_click(cx.listener(|studio, _, window, cx| {
                                                studio.preview.update(cx, |preview, cx| {
                                                    preview.focus_search(window, cx)
                                                })
                                            })),
                                    )
                                },
                            )
                            .when(!self.inspecting(), |actions| {
                                actions.child(
                                    Button::new("collapse-preview")
                                        .small()
                                        .compact()
                                        .ghost()
                                        .icon(IconName::ChevronRight)
                                        .tooltip(Text::HidePreview.get(locale))
                                        .on_click(cx.listener(|studio, _, _, cx| {
                                            studio.preview_override = Some(false);
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .when(!self.inspecting(), |p| {
                p.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            segmented_control(
                                "preview-context",
                                &[
                                    (PreviewContext::File, Text::File.get(locale)),
                                    (PreviewContext::Folder, Text::Folder.get(locale)),
                                    (PreviewContext::Background, Text::Background.get(locale)),
                                    (PreviewContext::Multiple, Text::Multiple.get(locale)),
                                ],
                                self.preview_context,
                                Self::select_preview_context,
                                cx,
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .child(more_popover),
                )
            })
            .child(div().text_xs().text_color(palette.subtle).truncate().child(
                if self.inspecting() {
                    Text::SnapshotPreview.get(locale).to_owned()
                } else {
                    description
                },
            ))
            .child(scene)
            .when(!self.inspecting(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(palette.muted).child(
                            if locale == UiLocale::ZhCn {
                                "弹窗"
                            } else {
                                "Popup"
                            },
                        ))
                        .child(
                            segmented_control(
                                "preview-renderer",
                                &[
                                    (popup::PreviewRenderer::Auto, auto_label),
                                    (popup::PreviewRenderer::Win32, "Win32"),
                                    (popup::PreviewRenderer::Gpui, "GPUI"),
                                ],
                                self.preview_renderer,
                                |studio, mode, _, cx| {
                                    studio.preview_renderer = mode;
                                    cx.notify();
                                },
                                cx,
                            )
                            .flex_1()
                            .min_w_0(),
                        ),
                )
            })
            .when(!self.inspecting(), |p| p.child(activity_strip))
    }
}

impl Render for StudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let onboarding_open = self.onboarding.open;
        let search_placeholder = Text::SearchSettingsPlaceholder.get(locale);
        if self
            .search_input
            .read(cx)
            .presentation()
            .placeholder()
            .as_str()
            != search_placeholder
        {
            self.search_input.update(cx, |input, cx| {
                input.set_placeholder(search_placeholder, window, cx)
            });
        }
        let viewport = window.viewport_size().width.as_f32();
        let rail_width = if viewport < 1120. { 202. } else { 228. };
        let preview_width = if viewport < 1160. { 348. } else { 392. };
        let show_preview = self.preview_visible(window);
        let dirty = self.draft_is_dirty(cx);
        let can_undo = self.state.read(cx).history.can_step(true);
        let (_, title, subtitle, tab_icon) = self.tab.metadata(locale);
        let unsaved_label: SharedString = if locale == UiLocale::ZhCn {
            "有未保存的更改".into()
        } else {
            "Unsaved changes".into()
        };
        let content = match self.tab {
            Tab::Home => self.home_tab(window, cx),
            Tab::Items => self.items_tab(window, cx),
            Tab::Organize => self.organize_tab(window, cx),
            Tab::Theme => self.theme_tab(window, cx),
            Tab::System => self.system_tab(window, cx),
        };
        let transition_epoch = motion::change_epoch("studio-view-transition", self.tab, window, cx);
        let content = motion::enter_on_epoch(
            content,
            "studio-content-enter",
            transition_epoch,
            motion::EnterFrom::Bottom,
        );
        // Wait for the newly opened section to be laid out before scrolling.
        if let Some((_, anchor)) = self.search_jump.take() {
            anchor.scroll_to(window, cx);
            window.request_animation_frame();
        }
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|studio, event: &KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                if keystroke.modifiers.control && keystroke.key.eq_ignore_ascii_case("s") {
                    studio.save_config(cx);
                    cx.stop_propagation();
                } else if studio.onboarding.open {
                    match keystroke.key.as_str() {
                        "escape" => {
                            studio.onboarding.dismiss();
                            cx.notify();
                        }
                        "left" => {
                            studio.onboarding.prev();
                            studio
                                .onboarding_body_scroll
                                .set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        }
                        "right" => {
                            studio.onboarding.next();
                            studio
                                .onboarding_body_scroll
                                .set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        }
                        "enter" => {
                            if studio.onboarding.step < onboarding::ONBOARDING_STEPS - 1 {
                                studio.onboarding.next();
                                studio
                                    .onboarding_body_scroll
                                    .set_offset(point(px(0.), px(0.)));
                                cx.notify();
                            } else {
                                studio.save_config(cx);
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                } else if keystroke.modifiers.control && keystroke.key.eq_ignore_ascii_case("f") {
                    studio.search_input.update(cx, |input, cx| {
                        input.focus_handle(cx).focus(window, cx);
                    });
                    cx.stop_propagation();
                } else if keystroke.key == "escape" && !studio.search_query.is_empty() {
                    studio.clear_search(window, cx);
                    studio.focus_handle.focus(window, cx);
                    cx.stop_propagation();
                }
            }))
            .font_family(crate::theme::studio_font_family(locale))
            .text_color(palette.text)
            .bg(palette.base)
            .child(self.heading(show_preview, cx))
            .child(div().h(px(1.)).bg(palette.border))
            .when(onboarding_open, |root| {
                root.child(self.onboarding_view(window, cx))
            })
            .when(!onboarding_open, |root| {
                root.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.sidebar(rail_width, window, cx))
                        .child(
                            div()
                                .id("editor-scroll")
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .relative()
                                .child(
                                    div()
                                        .id("editor-content")
                                        .size_full()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.editor_scroll)
                                        .child(
                                            div()
                                                .w_full()
                                                .max_w(px(match self.tab {
                                                    Tab::Home => 1040.,
                                                    Tab::Items => 1080.,
                                                    _ => 900.,
                                                }))
                                                .mx_auto()
                                                .px(px(if viewport < 1160. { 16. } else { 28. }))
                                                .pt_6()
                                                .pb(px(if dirty { 84. } else { 32. }))
                                                .flex()
                                                .flex_col()
                                                .gap_5()
                                                .when(self.tab != Tab::Home, |col| {
                                                    col.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(10.))
                                                            .pb_3()
                                                            .child(
                                                                div()
                                                                    .size(px(30.))
                                                                    .rounded(px(8.))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .flex_shrink_0()
                                                                    .bg(palette.accent_soft)
                                                                    .border_1()
                                                                    .border_color(
                                                                        palette
                                                                            .accent
                                                                            .opacity(0.18),
                                                                    )
                                                                    .child(
                                                                        Icon::new(tab_icon)
                                                                            .size(px(15.))
                                                                            .text_color(
                                                                                palette.accent,
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap(px(2.))
                                                                    .min_w_0()
                                                                    .child(
                                                                        div()
                                                                            .text_size(px(17.))
                                                                            .font_semibold()
                                                                            .text_color(
                                                                                palette.text,
                                                                            )
                                                                            .child(title),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(
                                                                                palette.muted,
                                                                            )
                                                                            .child(subtitle),
                                                                    ),
                                                            ),
                                                    )
                                                })
                                                .child(content),
                                        ),
                                )
                                .when(dirty, |panel| {
                                    let bar = div()
                                        .occlude()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .px(px(14.))
                                        .py(px(8.))
                                        .rounded(px(12.))
                                        .bg(palette.raised)
                                        .border_1()
                                        .border_color(palette.border)
                                        .shadow(floating_shadow(palette.is_dark))
                                        .child(
                                            div()
                                                .size(px(7.))
                                                .rounded_full()
                                                .bg(palette.warning)
                                                .flex_shrink_0(),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_medium()
                                                .text_color(palette.text)
                                                .child(unsaved_label),
                                        )
                                        .when(can_undo, |pill| {
                                            pill.child(
                                                Button::new("floating-undo")
                                                    .small()
                                                    .ghost()
                                                    .icon(IconName::Undo)
                                                    .label(Text::UndoDraft.get(locale))
                                                    .on_click(cx.listener(|studio, _, _, cx| {
                                                        studio.state.update(cx, |state, cx| {
                                                            state.step_history(true, cx);
                                                        });
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new("floating-save")
                                                .small()
                                                .primary()
                                                .icon(IconName::Save)
                                                .label(Text::SaveConfig.get(locale))
                                                .on_click(cx.listener(|studio, _, _, cx| {
                                                    studio.save_config(cx)
                                                })),
                                        );
                                    let bar = motion::enter_slide_fade(
                                        bar,
                                        "studio-dirty-bar",
                                        1,
                                        point(px(0.), px(12.)),
                                        0.0,
                                    );
                                    panel.child(
                                        div()
                                            .absolute()
                                            .bottom(px(18.))
                                            .left_0()
                                            .right_0()
                                            .flex()
                                            .justify_center()
                                            .px_4()
                                            .child(bar),
                                    )
                                })
                                .vertical_scrollbar(&self.editor_scroll),
                        )
                        .when(show_preview, |row| {
                            row.child(self.preview_panel(preview_width, cx))
                        }),
                )
            })
    }
}

// Keep the mask and thumb stationary while rows move. The mask consumes the
// wheel only when this list can scroll, leaving the editor to handle its edges.
fn rule_list_viewport(
    id: &'static str,
    rows: Div,
    handle: &ScrollHandle,
    height: Pixels,
) -> impl IntoElement + use<> {
    div()
        .id(id)
        .relative()
        .flex_shrink_0()
        .child(
            rows.id("rows")
                .max_h(height)
                .overflow_y_scroll()
                .track_scroll(handle)
                .pr_2(),
        )
        .child(ScrollableMask::new(Axis::Vertical, handle))
        .vertical_scrollbar(handle)
}

struct FieldSpec<'a> {
    key: &'a str,
    label: &'static str,
    value: String,
    placeholder: &'static str,
}

impl<'a> FieldSpec<'a> {
    fn new(key: &'a str, label: &'static str, value: impl Into<String>) -> Self {
        Self {
            key,
            label,
            value: value.into(),
            placeholder: "",
        }
    }

    fn placeholder(mut self, placeholder: &'static str) -> Self {
        self.placeholder = placeholder;
        self
    }
}

fn toggle_target(targets: &mut Vec<TargetKind>, target: TargetKind) {
    if target == TargetKind::Any {
        targets.clear();
        return;
    }
    targets.retain(|value| *value != TargetKind::Any);
    if let Some(position) = targets.iter().position(|value| *value == target) {
        targets.remove(position);
    } else {
        targets.push(target);
    }
}

fn optional(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

fn move_row<T>(rows: &mut [T], index: usize, delta: isize) -> Option<usize> {
    let next = index
        .checked_add_signed(delta)
        .filter(|next| *next < rows.len())?;
    if index >= rows.len() {
        return None;
    }
    rows.swap(index, next);
    Some(next)
}

fn new_rule_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static NEXT_RULE: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{prefix}-{timestamp:x}-{:x}",
        NEXT_RULE.fetch_add(1, Ordering::Relaxed)
    )
}
