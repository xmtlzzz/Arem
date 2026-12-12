mod diagnostics;
mod inspector;
mod items_tab;
mod native_tab;
#[cfg(test)]
mod scroll_tests;
mod system_tab;
mod theme_tab;

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use arem_core::{
    ExecutionError, ItemAction, MenuContext, NativeMenuItem, TargetKind, UiLocale,
    build_command_plan, expand_template, localize_builtin_items,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::{ScrollableElement, ScrollableMask};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, Theme, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::{self, Message, Text, option_labels};
use crate::menu_view::{ContextMenuSurface, MenuActivation, MenuModel, SurfaceMode};
use crate::{AppState, Settings, dispatch_action, popup};
use system_tab::SystemPanel;
use theme_tab::ThemeControls;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Items,
    Native,
    Inspect,
    Theme,
    System,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Items,
        Self::Native,
        Self::Inspect,
        Self::Theme,
        Self::System,
    ];

    fn metadata(self) -> (&'static str, Text, Text, IconName) {
        match self {
            Self::Inspect => (
                "inspector",
                Text::InspectorTab,
                Text::InspectorDescription,
                IconName::Search,
            ),
            Self::Items => (
                "items",
                Text::ItemsTab,
                Text::ItemsDescription,
                IconName::ListTree,
            ),
            Self::Native => (
                "native",
                Text::NativeTab,
                Text::NativeDescription,
                IconName::Layers,
            ),
            Self::Theme => (
                "theme",
                Text::ThemeTab,
                Text::ThemeDescription,
                IconName::Palette,
            ),
            Self::System => (
                "system",
                Text::SystemTab,
                Text::SystemDescription,
                IconName::Plug,
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewContext {
    File,
    Folder,
    Background,
    Multiple,
    SameExtension,
    ShiftFile,
    Taskbar,
}

impl PreviewContext {
    const OPTIONS: [(Self, Text); 7] = [
        (Self::File, Text::File),
        (Self::Folder, Text::Folder),
        (Self::Background, Text::Background),
        (Self::Multiple, Text::Multiple),
        (Self::SameExtension, Text::SameExtension),
        (Self::ShiftFile, Text::ShiftFile),
        (Self::Taskbar, Text::Taskbar),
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
        PreviewContext::Taskbar => return crate::taskbar::context(),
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

pub(crate) struct StudioView {
    state: Entity<AppState>,
    app_icon: Arc<Image>,
    tab: Tab,
    item_level: Vec<usize>,
    selected_item: Option<usize>,
    selected_native: Option<usize>,
    inspector: inspector::Inspector,
    fields: HashMap<String, Field>,
    areas: HashMap<String, AreaField>,
    theme_controls: ThemeControls,
    item_advanced: bool,
    item_browsing: bool,
    item_list_scroll: ScrollHandle,
    child_list_scroll: ScrollHandle,
    native_list_scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    preview_context: PreviewContext,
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
        let generation = data.generation;
        let preview_revision = data.revision;
        let model = MenuModel::new(
            &data.draft,
            &sample_context(PreviewContext::File, data.draft.core.behavior.locale),
        );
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
                view.item_list_scroll.scroll_to_item(0);
                view.child_list_scroll.scroll_to_item(0);
                view.native_list_scroll.scroll_to_item(0);
                view.theme_controls = ThemeControls::default();
            }
            let captured = view.inspector.receive();
            if captured {
                view.clear_fields();
                view.execute_preview = false;
                view.preview_log.clear();
            }
            if view.preview_revision != revision || captured {
                view.preview_revision = revision;
                view.update_preview(captured, window, cx);
            }
            cx.notify();
        });
        let system = SystemPanel::new(cx);
        Self {
            state,
            app_icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../../assets/arem-taskbar.png").to_vec(),
            )),
            tab: Tab::Items,
            item_level: Vec::new(),
            selected_item: Some(0),
            selected_native: Some(0),
            inspector: inspector::Inspector::default(),
            fields: HashMap::new(),
            areas: HashMap::new(),
            theme_controls: ThemeControls::default(),
            item_advanced: false,
            item_browsing: false,
            item_list_scroll: ScrollHandle::new(),
            child_list_scroll: ScrollHandle::new(),
            native_list_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            preview_context: PreviewContext::File,
            preview,
            execute_preview: false,
            preview_log: VecDeque::new(),
            generation,
            preview_revision,
            system,
            _settings_observer: observer,
        }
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
        self.state
            .update(cx, |state, _| state.history.control = Some(control));
        change(self, cx);
        self.state
            .update(cx, |state, _| state.history.control = None);
    }

    fn locale(&self, cx: &App) -> UiLocale {
        self.state.read(cx).draft.core.behavior.locale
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

    fn heading(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = StudioPalette::new(cx);
        let data = self.state.read(cx);
        let locale = self.locale(cx);
        let dirty = data.draft != data.applied;
        TitleBar::new()
            .h(px(54.))
            .bg(palette.raised)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(img(self.app_icon.clone()).size(px(28.)).flex_shrink_0())
                    .child(
                        div()
                            .font_semibold()
                            .text_size(px(15.))
                            .child("Arem Studio"),
                    ),
            )
            .child(
                div()
                    // Keep the caption's drag hitbox behind these controls.
                    // Otherwise Windows consumes clicks as title-bar drags.
                    .occlude()
                    .flex()
                    .items_center()
                    .gap_3()
                    .pr_3()
                    .child(
                        chip("studio-locale", "中文 / EN", locale == UiLocale::EnUs, cx)
                            .rounded(px(99.))
                            .accessibility_label(Text::SwitchLanguage.get(locale))
                            .tooltip(Text::SwitchLanguage.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_locale(cx))),
                    )
                    .child(
                        Switch::new("global-enabled")
                            .small()
                            .label(Text::EnableArem.get(locale))
                            .checked(data.runtime_enabled)
                            .color(palette.accent)
                            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.set_enabled(*enabled, cx))
                            })),
                    )
                    .when(dirty, |cluster| {
                        cluster.child(
                            Tag::warning()
                                .rounded_full()
                                .child(Text::Unsaved.get(locale)),
                        )
                    })
                    .child(
                        Button::new("pop-out")
                            .disabled(self.inspecting())
                            .small()
                            .primary()
                            .icon(IconName::ExternalLink)
                            .label(Text::PopOut.get(locale))
                            .tooltip(Text::PopOut.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| this.pop_out(cx))),
                    )
                    .child(
                        Button::new("save-config")
                            .small()
                            .secondary()
                            .icon(IconName::Save)
                            .label(Text::SaveConfig.get(locale))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.state.update(cx, AppState::save)),
                            ),
                    ),
            )
    }

    fn sidebar(&self, width: f32, cx: &Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let mut navigation = div().flex().flex_col().gap(px(4.));
        for tab in Tab::ALL {
            let (id, label, _, icon) = tab.metadata();
            let active = self.tab == tab;
            navigation = navigation.child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(39.))
                    .px_3()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_sm()
                    .when(active, |item| {
                        item.text_color(palette.accent)
                            .bg(palette.accent.opacity(0.12))
                            .font_semibold()
                    })
                    .when(!active, |item| {
                        item.text_color(palette.text)
                            .hover(move |style| style.bg(palette.hover))
                    })
                    .child(Icon::new(icon).size(px(16.)).text_color(if active {
                        palette.accent
                    } else {
                        palette.muted
                    }))
                    .child(label.get(locale))
                    .on_click(cx.listener(move |studio, _, window, cx| {
                        if studio.tab == tab {
                            return;
                        }
                        studio.tab = tab;
                        studio.clear_fields();
                        studio.inspector.tab_changed();
                        studio.update_preview(true, window, cx);
                        studio.editor_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    })),
            );
        }
        let hook = self.system.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.hook.com_registered && snapshot.hook.handlers_registered
        });
        div()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(palette.raised)
            .border_r_1()
            .border_color(palette.border)
            .p_3()
            .pt_5()
            .child(navigation)
            .child(
                div()
                    .border_t_1()
                    .border_color(palette.border)
                    .pt_3()
                    .pl_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pb_1()
                    .child(status_line(
                        Text::ExplorerHook.get(locale),
                        (if self.system.snapshot.is_none() {
                            Text::Checking
                        } else if hook {
                            Text::Registered
                        } else {
                            Text::PendingRegistration
                        })
                        .get(locale),
                        hook,
                        palette,
                    ))
                    .child(status_line(
                        "IPC",
                        (if self.state.read(cx).pipe.is_some() {
                            Text::Listening
                        } else {
                            Text::Offline
                        })
                        .get(locale),
                        self.state.read(cx).pipe.is_some(),
                        palette,
                    )),
            )
    }

    fn preview_panel(&self, width: f32, cx: &Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let settings = &self.state.read(cx).draft;
        let (menu_width, menu_height) = self.preview.read(cx).preferred_size();
        let context = sample_context(self.preview_context, locale);
        let description = match context.paths.as_slice() {
            [] if self.preview_context == PreviewContext::Taskbar => {
                Text::TaskbarBlank.get(locale).into()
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
            .justify_center()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(palette.border)
            .bg(linear_gradient(
                145.,
                linear_color_stop(palette.preview, 0.),
                linear_color_stop(palette.raised, 1.),
            ))
            .child(
                div()
                    .w(px(menu_width + 24.))
                    .max_w_full()
                    .h(px(menu_height + 44.))
                    .max_h_full()
                    .child(self.preview.clone()),
            );
        let mut events = div()
            .id("preview-events")
            .h(px(67.))
            .overflow_y_scroll()
            .text_xs()
            .text_color(palette.muted);
        if self.preview_log.is_empty() {
            events = events.child(Text::PreviewHint.get(locale));
        } else {
            events = events.children(self.preview_log.iter().map(|event| {
                div()
                    .py(px(3.))
                    .border_b_1()
                    .border_color(palette.border)
                    .child(event.get(locale))
            }));
        }
        div()
            .w(px(width))
            .flex_shrink_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(palette.raised)
            .border_l_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_semibold()
                            .child(Text::LivePreview.get(locale)),
                    )
                    .when(
                        settings.core.enabled && settings.core.behavior.enable_search,
                        |header| {
                            header.child(
                                Button::new("preview-search")
                                    .small()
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
                    ),
            )
            .when(!self.inspecting(), |p| {
                p.child(choices(
                    "preview-context",
                    &option_labels(locale, PreviewContext::OPTIONS),
                    self.preview_context,
                    Self::select_preview_context,
                    cx,
                ))
            })
            .child(div().text_xs().text_color(palette.muted).truncate().child(
                if self.inspecting() {
                    Text::SnapshotPreview.get(locale).to_owned()
                } else {
                    description
                },
            ))
            .child(scene)
            .when(!self.inspecting(), |p| {
                p.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child(Text::PreviewHistory.get(locale)),
                        )
                        .child(events)
                        .child(
                            Switch::new("run-preview")
                                .small()
                                .checked(self.execute_preview)
                                .color(palette.accent)
                                .label(Text::ExecutePreview.get(locale))
                                .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                                    studio.execute_preview = *checked;
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}

impl Render for StudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let viewport = window.viewport_size().width.as_f32();
        let rail_width = if viewport < 1080. { 166. } else { 196. };
        let preview_width = if viewport < 1080. { 324. } else { 382. };
        let (_, title, subtitle, _) = self.tab.metadata();
        let content = match self.tab {
            Tab::Items => self.items_tab(window, cx),
            Tab::Native => self.native_tab(window, cx),
            Tab::Inspect => self.inspector_tab(window, cx),
            Tab::Theme => self.theme_tab(window, cx),
            Tab::System => self.system_tab(window, cx),
        };
        let status = self.state.read(cx).status.as_ref().map(|status| {
            let alert = if status.error {
                Alert::error("studio-status", status.text.get(locale))
            } else {
                Alert::success("studio-status", status.text.get(locale))
            };
            alert
                .title(status.title.get(locale))
                .banner()
                .on_close(cx.listener(|studio, _, _, cx| {
                    studio.state.update(cx, |state, cx| {
                        state.status = None;
                        cx.notify();
                    });
                }))
        });
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .font_family("Segoe UI")
            .text_color(palette.text)
            .bg(palette.base)
            .child(self.heading(cx))
            .child(div().h(px(1.)).bg(palette.border))
            .when_some(status, |root, alert| {
                root.child(
                    div()
                        .id("status-container")
                        .max_h(px(118.))
                        .overflow_y_scroll()
                        .child(alert),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar(rail_width, cx))
                    .child(
                        div()
                            .id("editor-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.editor_scroll)
                            .vertical_scrollbar(&self.editor_scroll)
                            .child(
                                div()
                                    .w_full()
                                    .px_5()
                                    .pt_5()
                                    .pb_6()
                                    .flex()
                                    .flex_col()
                                    .gap_4()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_size(px(24.))
                                                    .font_semibold()
                                                    .child(title.get(locale)),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(palette.muted)
                                                    .child(subtitle.get(locale)),
                                            ),
                                    )
                                    .child(content),
                            ),
                    )
                    .child(self.preview_panel(preview_width, cx)),
            )
    }
}

#[derive(Clone, Copy)]
struct StudioPalette {
    base: Hsla,
    raised: Hsla,
    preview: Hsla,
    hover: Hsla,
    border: Hsla,
    text: Hsla,
    muted: Hsla,
    accent: Hsla,
    success: Hsla,
}

impl StudioPalette {
    fn new(cx: &App) -> Self {
        let theme = Theme::global(cx);
        if theme.is_dark() {
            Self {
                base: rgb(0x161a22).into(),
                raised: rgb(0x1b202b).into(),
                preview: rgb(0x28354b).into(),
                hover: rgb(0x282f3d).into(),
                border: rgb(0x333c4c).into(),
                text: rgb(0xf0f4fc).into(),
                muted: rgb(0xa4afc1).into(),
                accent: rgb(0x9bb9ff).into(),
                success: rgb(0x77d7ac).into(),
            }
        } else {
            Self {
                base: rgb(0xf7f8fc).into(),
                raised: rgb(0xffffff).into(),
                preview: rgb(0xdce6fb).into(),
                hover: rgb(0xe8edf8).into(),
                border: rgb(0xd8dfec).into(),
                text: rgb(0x1c273a).into(),
                muted: rgb(0x53627a).into(),
                accent: rgb(0x315daa).into(),
                success: rgb(0x24775a).into(),
            }
        }
    }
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

fn form_field(id: &str, label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .min_w_0()
        .child(
            Label::new(label)
                .id(SharedString::from(format!("field-label-{id}")))
                .text_sm(),
        )
        .child(content)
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

fn card(title: impl Into<SharedString>, cx: &App) -> Div {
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
        .child(div().text_sm().font_semibold().child(title.into()))
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(StudioPalette::new(cx).muted)
        .child(text.into())
}

fn status_line(label: &'static str, value: &'static str, ok: bool, palette: StudioPalette) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .child(div().size(px(6.)).rounded_full().bg(if ok {
            palette.success
        } else {
            palette.muted.opacity(0.62)
        }))
        .child(div().text_color(palette.muted).child(label))
        .child(
            div()
                .flex_1()
                .text_color(if ok { palette.success } else { palette.muted })
                .child(value),
        )
}

fn chip(id: impl Into<ElementId>, label: &'static str, selected: bool, cx: &App) -> Button {
    let palette = StudioPalette::new(cx);
    let style = ButtonCustomVariant::new(cx)
        .color(if selected {
            palette.accent.opacity(0.16)
        } else {
            palette.base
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

fn choices<T: Copy + PartialEq + 'static>(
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

fn switch(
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

fn target_chips(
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
