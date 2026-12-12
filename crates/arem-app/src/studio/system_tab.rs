use std::path::PathBuf;
use std::time::{Duration, Instant};

use arem_core::{BuiltinCommand, EscapeKey, PIPE_NAME, TaskbarMode, default_config_path};
use arem_win::{ClassicMenuState, HookRegistrationStatus, WIN11_CLASSIC_MENU_CLSID};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants};

use super::*;
use crate::settings::MenuModule;

pub(super) struct SystemPanel {
    pub snapshot: Option<SystemSnapshot>,
    busy: bool,
    pending: Option<IntegrationAction>,
    import: Option<Entity<TextareaState>>,
    import_error: Option<Message>,
    module_file: String,
    _monitor: Task<()>,
}

pub(super) struct SystemSnapshot {
    pub hook: HookRegistrationStatus,
    sibling: Option<PathBuf>,
    sibling_exists: bool,
    timestamp: Instant,
}

impl SystemSnapshot {
    fn read() -> Self {
        let timestamp = Instant::now();
        let sibling = std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("arem_hook.dll"));
        let sibling_exists = sibling.as_ref().is_some_and(|path| path.is_file());
        Self {
            hook: arem_win::query_hook_status(),
            sibling,
            sibling_exists,
            timestamp,
        }
    }
}

impl SystemPanel {
    pub fn new(cx: &Context<StudioView>) -> Self {
        let background = cx.background_executor().clone();
        let monitor = cx.spawn(async move |view, cx| {
            loop {
                let snapshot = background.spawn(async { SystemSnapshot::read() }).await;
                if view
                    .update(cx, |studio, cx| studio.accept_system_snapshot(snapshot, cx))
                    .is_err()
                {
                    break;
                }
                background.timer(Duration::from_secs(2)).await;
            }
        });
        Self {
            snapshot: None,
            busy: false,
            pending: None,
            import: None,
            import_error: None,
            module_file: String::new(),
            _monitor: monitor,
        }
    }
}

#[derive(Clone, Copy)]
enum IntegrationAction {
    Classic(bool),
    ReleaseClassic,
    Register,
    Unregister,
    Restart,
    Refresh,
    Reset,
}

impl IntegrationAction {
    fn label(self) -> Text {
        match self {
            Self::Classic(true) => Text::EnableClassic,
            Self::Classic(false) => Text::RestoreWindowsMenu,
            Self::ReleaseClassic => Text::ReleaseClassic,
            Self::Register => Text::RegisterHook,
            Self::Unregister => Text::UnregisterHook,
            Self::Restart => Text::RestartExplorer,
            Self::Refresh => Text::RefreshStatus,
            Self::Reset => Text::ResetConfig,
        }
    }

    fn run(self, sibling: Option<PathBuf>) -> Result<(), Message> {
        match self {
            Self::Classic(enabled) => arem_win::set_win11_classic_menu(enabled),
            Self::ReleaseClassic => arem_win::registry::discard_stale_classic_backup(),
            Self::Register => arem_win::register_hook_dll(&sibling.ok_or(Text::MissingHookDll)?),
            Self::Unregister => arem_win::unregister_hook_dll(),
            Self::Restart => arem_win::restart_explorer(),
            Self::Refresh | Self::Reset => Ok(()),
        }
        .map_err(|err| err.to_string().into())
    }
}

impl StudioView {
    pub(super) fn system_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let data = self.state.read(cx);
        let escape = data.draft.core.behavior.escape_key;
        let ipc = data.pipe.is_some();
        let tray = data.tray.is_some();
        let snapshot = self.system.snapshot.as_ref();
        let hook = snapshot.map(|snapshot| &snapshot.hook);
        let com = hook.is_some_and(|hook| hook.com_registered);
        let handlers = hook.is_some_and(|hook| hook.handlers_registered);
        let classic = hook.is_some_and(|hook| hook.win11_classic_menu);
        let classic_state = hook.map(|h| h.classic_state).unwrap_or_default();
        let (classic_label, classic_action) = match classic_state {
            ClassicMenuState::Disabled => (Text::DefaultMode, IntegrationAction::Classic(true)),
            ClassicMenuState::Owned => (Text::Enabled, IntegrationAction::Classic(false)),
            ClassicMenuState::External => {
                (Text::ExternalClassic, IntegrationAction::Classic(false))
            }
            ClassicMenuState::Changed => (Text::ChangedClassic, IntegrationAction::ReleaseClassic),
            ClassicMenuState::Unknown => (
                if hook.is_some() {
                    Text::UnknownClassic
                } else {
                    Text::Checking
                },
                IntegrationAction::Classic(true),
            ),
        };
        let sibling_exists = snapshot.is_some_and(|snapshot| snapshot.sibling_exists);
        let sibling = snapshot.and_then(|snapshot| snapshot.sibling.as_ref());
        let busy = self.system.busy;

        let integration = GroupBox::new()
            .id("integration-status")
            .outline()
            .title(Label::new(t(Text::IntegrationStatus)).id("integration-status-title"))
            .child(status_line(
                t(Text::NamedPipe),
                t(if ipc { Text::Listening } else { Text::Offline }),
                ipc,
                palette,
            ))
            .child(note(PIPE_NAME, cx))
            .child(status_line(
                t(Text::SystemTray),
                t(if tray { Text::Running } else { Text::Offline }),
                tray,
                palette,
            ))
            .child(status_line(
                "arem_hook.dll",
                t(if sibling_exists {
                    Text::Found
                } else {
                    Text::Missing
                }),
                sibling_exists,
                palette,
            ))
            .when_some(sibling, |card, path| {
                card.child(note(path.display().to_string(), cx))
            })
            .child(status_line(
                t(Text::ComRegistration),
                t(if com {
                    Text::Registered
                } else {
                    Text::Unregistered
                }),
                com,
                palette,
            ))
            .when_some(
                hook.and_then(|hook| hook.dll_path.as_deref()),
                |card, path| {
                    let path = if hook.is_some_and(|hook| hook.dll_exists_on_disk) {
                        path.to_owned()
                    } else {
                        format!("{path} · {}", t(Text::MissingFile))
                    };
                    card.child(note(path, cx))
                },
            )
            .child(status_line(
                "ContextMenuHandlers",
                t(if handlers {
                    Text::Registered
                } else {
                    Text::IncompleteRegistration
                }),
                handlers,
                palette,
            ))
            .child(status_line(
                t(Text::ClassicMenu),
                t(classic_label),
                classic,
                palette,
            ))
            .child(note(
                format!("HKCU · CLSID\\{WIN11_CLASSIC_MENU_CLSID}"),
                cx,
            ))
            .when_some(hook, |card, status| match status.shared_handlers.as_deref() {
                Some([]) => card,
                Some(targets) => {
                    let scopes = targets.join(", ");
                    let message = match locale {
                        UiLocale::ZhCn => format!("Arem 和 Nilesoft Shell 同时注册了以下范围（{scopes}）。若菜单显示异常，请分别测试两套扩展。"),
                        UiLocale::EnUs => format!("Arem and Nilesoft Shell are both registered for {scopes}. If menus misbehave, test each extension separately."),
                    };
                    card.child(Alert::warning("shared-handlers", message))
                }
                None => card.child(note(match locale {
                    UiLocale::ZhCn => "无法检查与 Nilesoft Shell 的重叠注册。",
                    UiLocale::EnUs => "Unable to check for overlapping Nilesoft Shell registrations.",
                },cx)),
            });

        let mut controls = card(t(Text::ExplorerIntegration), cx)
            .child(note(t(Text::RegistrationHint), cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(integration_button(
                        "classic-mode",
                        classic_action,
                        busy || matches!(
                            classic_state,
                            ClassicMenuState::External | ClassicMenuState::Unknown
                        ),
                        false,
                        locale,
                        cx,
                    ))
                    .child(integration_button(
                        "register-hook",
                        IntegrationAction::Register,
                        busy || !sibling_exists,
                        false,
                        locale,
                        cx,
                    ))
                    .child(integration_button(
                        "unregister-hook",
                        IntegrationAction::Unregister,
                        busy || hook.is_none(),
                        false,
                        locale,
                        cx,
                    ))
                    .child(integration_button(
                        "restart-explorer",
                        IntegrationAction::Restart,
                        busy,
                        true,
                        locale,
                        cx,
                    ))
                    .child(integration_button(
                        "refresh-system",
                        IntegrationAction::Refresh,
                        busy,
                        false,
                        locale,
                        cx,
                    )),
            )
            .child(note(t(Text::HookUpdateHint), cx));

        if let Some(IntegrationAction::Restart) = self.system.pending {
            controls = controls.child(confirmation(
                "restart",
                Text::RestartHint,
                IntegrationAction::Restart,
                locale,
                cx,
            ));
        }
        let taskbar = card(t(Text::TaskbarBlank), cx)
            .child(choices(
                "taskbar-mode",
                &[
                    (TaskbarMode::Off, t(Text::TaskbarOff)),
                    (TaskbarMode::CtrlRightClick, t(Text::CtrlRightClick)),
                    (TaskbarMode::RightClick, t(Text::RightClick)),
                ],
                data.draft.core.behavior.taskbar_menu,
                |studio, mode, _, cx| {
                    studio.edit(cx, |settings| settings.core.behavior.taskbar_menu = mode);
                },
                cx,
            ))
            .child(note(t(Text::TaskbarHint), cx))
            .child(note(t(Text::TaskbarRules), cx));
        let keys = [
            (EscapeKey::Win, "Win"),
            (EscapeKey::CtrlShift, "Ctrl+Shift"),
            (EscapeKey::Shift, "Shift"),
            (EscapeKey::Alt, "Alt"),
            (EscapeKey::None, t(Text::NoKey)),
        ];
        let escape_keys = card(t(Text::BypassKey), cx)
            .child(choices(
                "native-bypass",
                &keys,
                escape,
                |studio, key, _, cx| {
                    studio.edit(cx, |settings| settings.core.behavior.escape_key = key);
                },
                cx,
            ))
            .child(Alert::info("bypass-tip", t(Text::BypassHint)));
        let mut config = card(t(Text::ConfigFile), cx)
            .child(note(default_config_path().display().to_string(), cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("open-config-directory")
                            .small()
                            .secondary()
                            .icon(IconName::FolderOpen)
                            .label(t(Text::OpenConfigDir))
                            .on_click(cx.listener(|studio, _, _, cx| studio.open_config_dir(cx))),
                    )
                    .child(integration_button(
                        "reset-config",
                        IntegrationAction::Reset,
                        false,
                        true,
                        locale,
                        cx,
                    ))
                    .child(
                        Button::new("export-config")
                            .small()
                            .secondary()
                            .icon(IconName::Copy)
                            .label(t(Text::CopyToml))
                            .on_click(cx.listener(|studio, _, _, cx| studio.export_toml(cx))),
                    ),
            );
        let history = card(t(Text::ConfigHistory), cx)
            .child(note(data.draft.changes(&data.applied, locale), cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(
                        [(true, Text::UndoDraft), (false, Text::RedoDraft)]
                            .into_iter()
                            .map(|(undo, label)| {
                                Button::new(if undo { "undo-draft" } else { "redo-draft" })
                                    .small()
                                    .secondary()
                                    .label(t(label))
                                    .disabled(!data.history.can_step(undo))
                                    .on_click(cx.listener(move |studio, _, _, cx| {
                                        studio
                                            .state
                                            .update(cx, |state, cx| state.step_history(undo, cx));
                                    }))
                            }),
                    )
                    .child(
                        Button::new("recover-config")
                            .small()
                            .secondary()
                            .label(t(Text::RestoreConfig))
                            .on_click(cx.listener(|studio, _, _, cx| match Settings::recover() {
                                Ok(saved) => studio.state.update(cx, |state, cx| {
                                    state.replace_draft(saved, cx);
                                    state.history.mark_recovery(&state.draft);
                                    state.set_status(
                                        Text::RestoreConfig,
                                        Text::ReviewAndSave,
                                        false,
                                        cx,
                                    );
                                }),
                                Err(err) => AppState::report(
                                    &studio.state,
                                    Text::RestoreConfig,
                                    err,
                                    true,
                                    cx,
                                ),
                            })),
                    )
                    .child(
                        Button::new("export-bundle")
                            .small()
                            .secondary()
                            .label(t(Text::ExportBundle))
                            .disabled(busy)
                            .on_click(cx.listener(|studio, _, _, cx| studio.export_bundle(cx))),
                    ),
            )
            .child(note(t(Text::HistoryHint), cx));
        if let Some(IntegrationAction::Reset) = self.system.pending {
            config = config.child(confirmation(
                "reset",
                Text::ResetHint,
                IntegrationAction::Reset,
                locale,
                cx,
            ));
        }
        let input = self
            .system
            .import
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .rows(7)
                        .placeholder(t(Text::TomlPlaceholder))
                })
            })
            .clone();
        if input.read(cx).presentation().placeholder().as_str() != t(Text::TomlPlaceholder) {
            input.update(cx, |input, cx| {
                input.set_placeholder(t(Text::TomlPlaceholder), window, cx)
            });
        }
        let import = card(t(Text::ImportToml), cx)
            .child(Textarea::new(&input).aria_label(t(Text::TomlConfig)))
            .when_some(self.system.import_error.as_ref(), |card, error| {
                card.child(
                    div()
                        .id("import-error-scroll")
                        .max_h(px(144.))
                        .overflow_y_scroll()
                        .child(Alert::error("toml-error", error.get(locale))),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("fill-toml")
                            .small()
                            .secondary()
                            .label(t(Text::LoadDraft))
                            .on_click(
                                cx.listener(|studio, _, window, cx| studio.fill_toml(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("import-toml")
                            .small()
                            .primary()
                            .label(t(Text::ApplyToDraft))
                            .on_click(cx.listener(|studio, _, _, cx| studio.import_toml(cx))),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(integration)
            .child(controls)
            .child(taskbar)
            .child(escape_keys)
            .child(self.menu_diagnostics(window, cx))
            .child(config)
            .child(history)
            .child(self.module_panel(window, cx))
            .child(import)
    }

    fn module_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let mut panel = card(t(Text::Modules), cx).child(note(t(Text::ModuleHint), cx));
        for (i, module) in self.state.read(cx).draft.imports.iter().enumerate() {
            let (items, rules) = module.counts();
            let summary = match locale {
                UiLocale::ZhCn => format!("{items} 个顶层项目 · {rules} 条原生规则"),
                UiLocale::EnUs => format!("{items} top-level items · {rules} native rules"),
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(module.file.clone()))
                            .when(module.enabled, |row| row.child(note(summary, cx))),
                    )
                    .child(switch(
                        ("module-enabled", i),
                        t(Text::ModuleEnabled),
                        module.enabled,
                        move |view, enabled, _, cx| {
                            view.edit_modules(cx, |modules| modules[i].enabled = enabled);
                        },
                        cx,
                    ))
                    .child(
                        Button::new(("detach-module", i))
                            .small()
                            .ghost()
                            .label(t(Text::DetachModule))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.edit_modules(cx, |modules| {
                                    modules.remove(i);
                                });
                            })),
                    ),
            );
        }
        panel
            .child(
                self.form_input(
                    FieldSpec::new(
                        "module-file",
                        t(Text::ModuleFile),
                        self.system.module_file.clone(),
                    )
                    .placeholder("batch-copy.toml"),
                    window,
                    cx,
                    |view, file, _| view.system.module_file = file,
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("add-module")
                            .small()
                            .secondary()
                            .label(t(Text::AddModule))
                            .on_click(cx.listener(|view, _, _, cx| {
                                let file = view.system.module_file.trim().to_owned();
                                if view
                                    .edit_modules(cx, |modules| modules.push(MenuModule::new(file)))
                                {
                                    view.system.module_file.clear();
                                    view.fields.remove("module-file");
                                }
                            })),
                    )
                    .child(
                        Button::new("create-module-example")
                            .small()
                            .secondary()
                            .label(t(Text::CreateBatchExample))
                            .on_click(cx.listener(
                                |view, _, _, cx| match MenuModule::create_example(
                                    default_config_path().parent().unwrap(),
                                ) {
                                    Ok(module) => {
                                        view.edit_modules(cx, |modules| modules.push(module));
                                    }
                                    Err(err) => {
                                        AppState::report(&view.state, Text::Modules, err, true, cx)
                                    }
                                },
                            )),
                    )
                    .child(
                        Button::new("refresh-modules")
                            .small()
                            .secondary()
                            .label(t(Text::RefreshModules))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.edit_modules(cx, |_| {});
                            })),
                    ),
            )
    }

    fn edit_modules(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Vec<MenuModule>),
    ) -> bool {
        let draft = &self.state.read(cx).draft;
        let mut imports = draft.imports.clone();
        change(&mut imports);
        match draft.with_modules(imports) {
            Ok(next) => {
                self.state.update(cx, |state, cx| {
                    state.edit(|settings| settings.imports = next.imports, cx);
                    state.set_status(Text::Modules, Text::ReviewAndSave, false, cx);
                });
                true
            }
            Err(err) => {
                AppState::report(&self.state, Text::Modules, err, true, cx);
                false
            }
        }
    }

    fn accept_system_snapshot(&mut self, snapshot: SystemSnapshot, cx: &mut Context<Self>) {
        if self
            .system
            .snapshot
            .as_ref()
            .is_some_and(|old| old.timestamp > snapshot.timestamp)
        {
            return;
        }
        let changed = self.system.snapshot.as_ref().is_none_or(|old| {
            old.sibling_exists != snapshot.sibling_exists || old.hook != snapshot.hook
        });
        self.system.snapshot = Some(snapshot);
        if changed {
            cx.notify();
        }
    }

    fn run_integration(&mut self, action: IntegrationAction, cx: &mut Context<Self>) {
        self.system.pending = None;
        if matches!(action, IntegrationAction::Reset) {
            let defaults = Settings::preset(self.locale(cx));
            self.state.update(cx, |state, cx| {
                state.replace_draft(defaults, cx);
                state.set_status(Text::DefaultsLoaded, Text::SaveToApply, false, cx);
            });
            return;
        }
        if self.system.busy {
            return;
        }
        self.system.busy = true;
        cx.notify();
        let sibling = self
            .system
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.sibling.clone());
        let work = cx.background_executor().spawn(async move {
            let result = action.run(sibling);
            (result, SystemSnapshot::read())
        });
        cx.spawn(async move |view, cx| {
            let (result, snapshot) = work.await;
            let _ = view.update(cx, |view, cx| {
                view.system.busy = false;
                view.accept_system_snapshot(snapshot, cx);
                match result {
                    Ok(()) => AppState::report(
                        &view.state,
                        action.label(),
                        Text::OperationComplete,
                        false,
                        cx,
                    ),
                    Err(err) => AppState::report(&view.state, action.label(), err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_config_dir(&self, cx: &mut Context<Self>) {
        let action = ItemAction::Builtin {
            command: BuiltinCommand::OpenConfigDir,
        };
        let task = dispatch_action(&self.state, action, MenuContext::default(), cx);
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            if let Err(err) = task.await {
                cx.update(|cx| AppState::report(&state, Text::OpenConfigDirFailed, err, true, cx));
            }
        })
        .detach();
    }

    fn export_bundle(&mut self, cx: &mut Context<Self>) {
        if self.system.busy {
            return;
        }
        self.system.busy = true;
        cx.notify();
        let draft = self.state.read(cx).draft.clone();
        let work = cx
            .background_executor()
            .spawn(async move { draft.export_bundle() });
        cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |view, cx| {
                view.system.busy = false;
                match result {
                    Ok(path) => AppState::report(
                        &view.state,
                        Text::ExportBundle,
                        path.display().to_string(),
                        false,
                        cx,
                    ),
                    Err(err) => AppState::report(&view.state, Text::ExportBundle, err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_toml(&self, cx: &mut Context<Self>) {
        let result = self
            .state
            .read(cx)
            .draft
            .to_toml()
            .map_err(|err| err.to_string())
            .and_then(|text| arem_win::set_clipboard_text(&text).map_err(|err| err.to_string()));
        match result {
            Ok(()) => AppState::report(
                &self.state,
                Text::TomlCopied,
                Text::TomlPasteHint,
                false,
                cx,
            ),
            Err(err) => AppState::report(&self.state, Text::CopyTomlFailed, err, true, cx),
        }
    }

    fn fill_toml(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.state.read(cx).draft.to_toml() {
            Ok(text) => {
                if let Some(input) = self.system.import.as_ref() {
                    input.update(cx, |input, cx| input.set_value(text, window, cx));
                    self.system.import_error = None;
                    cx.notify();
                }
            }
            Err(err) => AppState::report(
                &self.state,
                Text::GenerateTomlFailed,
                err.to_string(),
                true,
                cx,
            ),
        }
    }

    fn import_toml(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.system.import.as_ref() else {
            return;
        };
        let text = input.read(cx).value();
        if text.trim().is_empty() {
            self.system.import_error = Some(Text::EmptyToml.into());
        } else {
            match Settings::from_toml(&text) {
                Ok(settings) => {
                    self.system.import_error = None;
                    self.state.update(cx, |state, cx| {
                        state.replace_draft(settings, cx);
                        state.set_status(Text::TomlDraftLoaded, Text::ReviewAndSave, false, cx);
                    });
                }
                Err(err) => self.system.import_error = Some(err),
            }
        }
        cx.notify();
    }
}

fn integration_button(
    id: &'static str,
    action: IntegrationAction,
    disabled: bool,
    confirm: bool,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Button {
    Button::new(id)
        .small()
        .secondary()
        .label(action.label().get(locale))
        .disabled(disabled)
        .on_click(cx.listener(move |studio, _, _, cx| {
            if confirm {
                studio.system.pending = Some(action);
                cx.notify();
            } else {
                studio.run_integration(action, cx);
            }
        }))
}

fn confirmation(
    id: &'static str,
    message: Text,
    action: IntegrationAction,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(Alert::warning(id, message.get(locale)))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new((id, 1usize))
                        .small()
                        .danger()
                        .label(Text::Confirm.get(locale))
                        .on_click(
                            cx.listener(move |studio, _, _, cx| studio.run_integration(action, cx)),
                        ),
                )
                .child(
                    Button::new((id, 2usize))
                        .small()
                        .ghost()
                        .label(Text::Cancel.get(locale))
                        .on_click(cx.listener(|studio, _, _, cx| {
                            studio.system.pending = None;
                            cx.notify();
                        })),
                ),
        )
}
