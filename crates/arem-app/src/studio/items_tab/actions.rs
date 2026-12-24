use super::*;
use arem_core::split_args_line;
use gpui_kit::component::alert::Alert;

impl StudioView {
    pub(super) fn action_editor(
        &mut self,
        action: Option<&ItemAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let action_kind = action.map(ActionKind::of);
        let mut rows: Vec<AnyElement> = vec![
            setting_block(segmented_control(
                "item-action-kind",
                &option_labels(locale, ActionKind::OPTIONS),
                action_kind,
                move |studio, kind, _, cx| {
                    if action_kind != kind {
                        studio.change_item(cx, |rule| rule.action = kind.map(ActionKind::empty));
                        studio.clear_action_fields();
                    }
                },
                cx,
            ))
            .into_any_element(),
        ];
        let Some(action) = action else {
            rows.push(setting_block(note(t(Text::ChooseAction), cx)).into_any_element());
            return setting_group(t(Text::Action), None, rows, cx);
        };
        match action {
            ItemAction::BrowseFolder { path } => {
                let input = self.action_text(
                    FieldSpec::new("action-folder", t(Text::FolderMenuRoot), path),
                    false,
                    window,
                    cx,
                );
                rows.push(
                    setting_block(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(browse_row(
                                input,
                                self.browse_button(BrowseTarget::FolderMenu, cx),
                            ))
                            .child(note(t(Text::FolderMenuHint), cx))
                            .child(
                                div().child(
                                    Button::new("refresh-folders")
                                        .small()
                                        .secondary()
                                        .icon(IconName::RefreshCw)
                                        .label(t(Text::FolderMenuRefresh))
                                        .on_click(cx.listener(|studio, _, _, cx| {
                                            studio.state.update(cx, |state, cx| {
                                                state.refresh_folders(true, cx)
                                            })
                                        })),
                                ),
                            ),
                    )
                    .into_any_element(),
                );
            }
            ItemAction::CreateFile { name, .. } | ItemAction::CreateFolder { name } => {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.action_text(
                        FieldSpec::new("action-name", t(Text::CreateName), name),
                        false,
                        window,
                        cx,
                    ))
                    .child(note(t(Text::CreateHelp), cx));
                col = match arem_core::create::example_name(name) {
                    Ok(example) => {
                        col.child(note(format!("{} · {example}", t(Text::CreateSample)), cx))
                    }
                    Err(error) => col.child(Alert::warning("invalid-create-name", error)),
                };
                if let ItemAction::CreateFile { content, .. } = action {
                    col = col.child(self.action_text(
                        FieldSpec::new("action-content", t(Text::CreateContent), content),
                        true,
                        window,
                        cx,
                    ));
                }
                rows.push(setting_block(col).into_any_element());
            }
            ItemAction::Launch {
                program,
                args,
                admin,
                ..
            } => {
                let program_field = self.action_text(
                    FieldSpec::new("launch-program", t(Text::Program), program)
                        .placeholder(t(Text::ProgramExample)),
                    false,
                    window,
                    cx,
                );
                let arguments = self.action_text(
                    FieldSpec::new("launch-args", t(Text::Arguments), join_args_line(args))
                        .placeholder(t(Text::ArgumentsExample)),
                    false,
                    window,
                    cx,
                );
                let arguments = if is_folder_jump(program, args) {
                    browse_row(
                        arguments,
                        self.browse_button(BrowseTarget::FolderArgument, cx),
                    )
                } else {
                    arguments
                };
                rows.push(
                    setting_block(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(browse_row(
                                program_field,
                                self.browse_button(BrowseTarget::Program, cx),
                            ))
                            .child(arguments)
                            .child(self.variable_chips("launch-args", cx)),
                    )
                    .into_any_element(),
                );
                rows.push(
                    setting_row(
                        t(Text::Administrator),
                        None,
                        action_toggle("launch-admin", "", *admin, ActionToggle::Admin, cx)
                            .accessibility_label(t(Text::Administrator)),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            ItemAction::ShellCommand {
                script,
                shell,
                keep_open,
                admin,
            } => {
                rows.push(
                    setting_row(
                        t(Text::Shell),
                        None,
                        segmented_control(
                            "item-shell",
                            &SHELLS,
                            *shell,
                            |studio, choice, _, cx| {
                                studio.change_item(cx, |rule| {
                                    if let Some(ItemAction::ShellCommand { shell, .. }) =
                                        &mut rule.action
                                    {
                                        *shell = choice;
                                    }
                                });
                            },
                            cx,
                        ),
                        cx,
                    )
                    .into_any_element(),
                );
                rows.push(
                    setting_block(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                self.action_text(
                                    FieldSpec::new("action-script", t(Text::Script), script)
                                        .placeholder(t(Text::ScriptPlaceholder)),
                                    true,
                                    window,
                                    cx,
                                ),
                            )
                            .child(self.variable_chips("action-script", cx)),
                    )
                    .into_any_element(),
                );
                rows.push(
                    setting_row(
                        t(Text::Administrator),
                        None,
                        action_toggle("shell-admin", "", *admin, ActionToggle::Admin, cx)
                            .accessibility_label(t(Text::Administrator)),
                        cx,
                    )
                    .into_any_element(),
                );
                rows.push(
                    setting_row(
                        t(Text::KeepOpen),
                        None,
                        action_toggle("shell-keep", "", *keep_open, ActionToggle::Keep, cx)
                            .accessibility_label(t(Text::KeepOpen)),
                        cx,
                    )
                    .into_any_element(),
                );
            }
            ItemAction::CopyText { template } => {
                rows.push(
                    setting_block(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                self.action_text(
                                    FieldSpec::new(
                                        "action-copy",
                                        t(Text::ClipboardTemplate),
                                        template,
                                    )
                                    .placeholder(t(Text::ClipboardTemplateExample)),
                                    true,
                                    window,
                                    cx,
                                ),
                            )
                            .child(self.variable_chips("action-copy", cx)),
                    )
                    .into_any_element(),
                );
            }
            ItemAction::OpenUrl { url } => {
                rows.push(
                    setting_block(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                self.action_text(
                                    FieldSpec::new("action-url", t(Text::Url), url)
                                        .placeholder("https://…"),
                                    false,
                                    window,
                                    cx,
                                ),
                            )
                            .child(self.variable_chips("action-url", cx)),
                    )
                    .into_any_element(),
                );
            }
            ItemAction::Builtin { command } => {
                rows.push(
                    setting_block(choices(
                        "built-in-command",
                        &BUILTINS.map(|command| (command, t(i18n::builtin_label(command)))),
                        *command,
                        |studio, command, _, cx| {
                            studio.change_item(cx, |rule| {
                                rule.action = Some(ItemAction::Builtin { command })
                            });
                        },
                        cx,
                    ))
                    .into_any_element(),
                );
            }
        }
        setting_group(t(Text::Action), None, rows, cx)
    }

    fn clear_action_fields(&mut self) {
        self.fields
            .retain(|key, _| !key.starts_with("action-") && !key.starts_with("launch-"));
        self.areas.clear();
    }

    pub(super) fn action_text(
        &mut self,
        spec: FieldSpec<'_>,
        multiline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = spec.key.to_owned();
        let change = move |studio: &mut Self, value, cx: &mut Context<Self>| {
            studio.set_action_text(&key, value, cx)
        };
        if multiline {
            self.form_area(spec, window, cx, change)
        } else {
            self.form_input(spec, window, cx, change)
        }
    }

    fn set_action_text(&self, key: &str, value: String, cx: &mut Context<Self>) {
        self.change_item(cx, |rule| match (key, &mut rule.action) {
            ("launch-program", Some(ItemAction::Launch { program, .. })) => *program = value,
            ("launch-directory", Some(ItemAction::Launch { working_dir, .. })) => {
                *working_dir = optional(value)
            }
            ("launch-args", Some(ItemAction::Launch { args, .. })) => {
                *args = split_args_line(&value)
            }
            ("action-script", Some(ItemAction::ShellCommand { script, .. })) => *script = value,
            ("action-copy", Some(ItemAction::CopyText { template })) => *template = value,
            ("action-url", Some(ItemAction::OpenUrl { url })) => *url = value,
            ("action-folder", Some(ItemAction::BrowseFolder { path })) => *path = value,
            (
                "action-name",
                Some(ItemAction::CreateFile { name, .. } | ItemAction::CreateFolder { name }),
            ) => *name = value,
            ("action-content", Some(ItemAction::CreateFile { content, .. })) => *content = value,
            _ => {}
        });
    }

    fn variable_chips(&self, key: &'static str, cx: &Context<Self>) -> Div {
        let locale = self.locale(cx);
        let extra = if key == "action-copy" {
            &COPY_VARIABLES[..]
        } else {
            &[]
        };
        div().flex().flex_wrap().gap_1().children(
            VARIABLES
                .into_iter()
                .chain(extra.iter().copied())
                .map(|(variable, tip)| {
                    chip(variable, variable, false, cx)
                        .tooltip(tip.get(locale))
                        .on_click(cx.listener(move |studio, _, window, cx| {
                            studio.insert_variable(key, variable, window, cx);
                        }))
                }),
        )
    }

    fn insert_variable(
        &self,
        key: &str,
        variable: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = if let Some(field) = self.fields.get(key) {
            field.input.update(cx, |input, cx| {
                let value = input.value();
                let insert = if key == "launch-args"
                    && input.selected_range() == (value.len()..value.len())
                    && value
                        .chars()
                        .next_back()
                        .is_some_and(|ch| !ch.is_whitespace())
                {
                    format!(" {variable}").into()
                } else {
                    SharedString::from(variable)
                };
                input.replace(insert, window, cx);
                input.focus_handle(cx).focus(window, cx);
                input.value().to_string()
            })
        } else if let Some(field) = self.areas.get(key) {
            field.input.update(cx, |input, cx| {
                input.replace(variable, window, cx);
                input.focus_handle(cx).focus(window, cx);
                input.value().to_string()
            })
        } else {
            return;
        };
        self.set_action_text(key, value, cx);
    }
}
