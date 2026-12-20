use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use arem_core::{
    BuiltinCommand, EscapeKey, NativeRendererMode, PIPE_NAME, TaskbarMode, default_config_path,
};
use arem_win::{ClassicMenuState, HookRegistrationStatus, WIN11_CLASSIC_MENU_CLSID};
use gpui_kit::Stateful;

use super::*;
use crate::i18n::FileMenuText;
use crate::updater::AvailableUpdate;
use arem_runtime::settings::{ImportConflict, ImportItemKind, ImportPreview, MenuModule};

mod updates;

pub(super) struct SystemPanel {
    pub snapshot: Option<SystemSnapshot>,
    busy: bool,
    pending: Option<IntegrationAction>,
    import: Option<Entity<TextareaState>>,
    import_error: Option<Message>,
    import_preview: Option<ImportPreview>,
    selected_import_items: HashSet<String>,
    selected_import_native: HashSet<String>,
    selected_import_modules: HashSet<String>,
    last_import_summary: Option<String>,
    can_undo_last_import: bool,
    post_import_config: Option<Settings>,
    module_file: String,
    pub(super) show_diagnostics: bool,
    pub(super) show_modules: bool,
    pub(super) show_import: bool,
    pub(super) show_file_menu_advanced: bool,
    update: UpdateState,
    _monitor: Task<()>,
}

enum UpdateState {
    Idle,
    Checking,
    UpToDate { version: String },
    Available(AvailableUpdate),
    Downloading { version: String },
    Launching { version: String },
    Error { message: String },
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
            import_preview: None,
            selected_import_items: HashSet::new(),
            selected_import_native: HashSet::new(),
            selected_import_modules: HashSet::new(),
            last_import_summary: None,
            can_undo_last_import: false,
            post_import_config: None,
            module_file: String::new(),
            show_diagnostics: false,
            show_modules: false,
            show_import: false,
            show_file_menu_advanced: false,
            update: UpdateState::Idle,
            _monitor: monitor,
        }
    }
}

#[derive(Clone, Copy)]
enum IntegrationAction {
    Classic(bool),
    ReleaseClassic,
    Register,
    FolderHandler(bool),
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
            Self::FolderHandler(true) => Text::EnableVirtualFolders,
            Self::FolderHandler(false) => Text::DisableVirtualFolders,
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
            Self::FolderHandler(enabled) => arem_win::registry::set_folder_handler(enabled),
            Self::Unregister => arem_win::unregister_hook_dll(),
            Self::Restart => arem_win::restart_explorer(),
            Self::Refresh | Self::Reset => Ok(()),
        }
        .map_err(|err| err.to_string().into())
    }
}

fn health_tile(
    title: &'static str,
    status: &'static str,
    tone: StatusTone,
    detail: Option<String>,
    cx: &App,
) -> Div {
    let palette = StudioPalette::new(cx);
    div()
        .flex_1()
        .min_w_0()
        .p(px(11.))
        .rounded(px(8.))
        .bg(palette.surface_subtle)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text)
                        .truncate()
                        .child(title),
                )
                .child(status_badge(status, tone, cx)),
        )
        .when_some(detail, |tile, text| {
            tile.child(
                div()
                    .text_size(px(11.))
                    .text_color(palette.subtle)
                    .truncate()
                    .child(text),
            )
        })
}

impl StudioView {
    pub(super) fn system_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let readiness = self.renderer_readiness(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let data = self.state.read(cx);
        let escape = data.draft.core.behavior.escape_key;
        let taskbar_mode = data.draft.core.behavior.taskbar_menu;
        let taskbar_modifier_groups = data.draft.core.behavior.taskbar_modifier_groups;
        let file_predicates = data.draft.core.behavior.file_predicates;
        let custom_first = data.draft.core.behavior.custom_first_extensions.clone();
        let fast_menu_extensions = data.draft.core.behavior.fast_menu_extensions.clone();
        let light_icon_extensions = data.draft.core.behavior.light_icon_extensions.clone();
        let menu_renderer = data.draft.core.behavior.native_renderer;
        let can_undo = data.history.can_step(true);
        let can_redo = data.history.can_step(false);
        let draft_changes = data.draft.changes(&data.applied, locale);
        let custom_first_input = custom_extension_input(&custom_first);
        let fast_menu_input = popup_extension_input(&fast_menu_extensions);
        let light_icon_input = popup_extension_input(&light_icon_extensions);
        let fast_menu_count = fast_menu_extensions.len();
        let light_icon_count = light_icon_extensions.len();
        let ipc = data.pipe.is_some();
        let tray = data.tray.is_some();
        let excluded_count = data.draft.core.behavior.excluded_processes.len()
            + data.draft.core.behavior.excluded_window_classes.len();
        let total_modules = data.draft.imports.len();
        let enabled_modules = data.draft.imports.iter().filter(|m| m.enabled).count();
        let snapshot = self.system.snapshot.as_ref();
        let hook = snapshot.map(|snapshot| &snapshot.hook);
        let com = hook.is_some_and(|hook| hook.com_registered);
        let handlers = hook.is_some_and(|hook| hook.handlers_registered);
        let folder_handler = hook.is_some_and(|hook| hook.folder_handler);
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
        let sibling = snapshot
            .and_then(|snapshot| snapshot.sibling.as_ref())
            .map(|p| p.display().to_string());
        let registered_dll = hook.and_then(|h| h.dll_path.as_deref()).map(|path| {
            if hook.is_some_and(|h| h.dll_exists_on_disk) {
                path.to_owned()
            } else {
                format!("{path} · {}", t(Text::MissingFile))
            }
        });
        let busy = self.system.busy;
        let needs_register = !com || !handlers;

        // 1. Explorer Integration & Compact 2-Column Health Matrix
        let mut health_grid = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(health_tile(
                        t(Text::NamedPipe),
                        t(if ipc { Text::Listening } else { Text::Offline }),
                        if ipc {
                            StatusTone::Success
                        } else {
                            StatusTone::Warning
                        },
                        Some(PIPE_NAME.to_owned()),
                        cx,
                    ))
                    .child(health_tile(
                        t(Text::SystemTray),
                        t(if tray { Text::Running } else { Text::Offline }),
                        if tray {
                            StatusTone::Success
                        } else {
                            StatusTone::Muted
                        },
                        None,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(health_tile(
                        "arem_hook.dll",
                        t(if sibling_exists {
                            Text::Found
                        } else {
                            Text::Missing
                        }),
                        if sibling_exists {
                            StatusTone::Success
                        } else {
                            StatusTone::Danger
                        },
                        sibling,
                        cx,
                    ))
                    .child(health_tile(
                        t(Text::ComRegistration),
                        t(if com {
                            Text::Registered
                        } else {
                            Text::Unregistered
                        }),
                        if com {
                            StatusTone::Success
                        } else {
                            StatusTone::Warning
                        },
                        registered_dll,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(health_tile(
                        "ContextMenuHandlers",
                        t(if handlers {
                            Text::Registered
                        } else {
                            Text::IncompleteRegistration
                        }),
                        if handlers {
                            StatusTone::Success
                        } else {
                            StatusTone::Warning
                        },
                        None,
                        cx,
                    ))
                    .child(health_tile(
                        t(Text::ClassicMenu),
                        t(classic_label),
                        if classic {
                            StatusTone::Success
                        } else if hook.is_none() {
                            StatusTone::Muted
                        } else {
                            StatusTone::Warning
                        },
                        Some(format!("HKCU · CLSID\\{WIN11_CLASSIC_MENU_CLSID}")),
                        cx,
                    )),
            );

        if let Some(status) = hook {
            match status.shared_handlers.as_deref() {
                Some([]) => {}
                Some(targets) => {
                    let scopes = targets.join(", ");
                    let message = match locale {
                        UiLocale::ZhCn => format!(
                            "Arem 和 Nilesoft Shell 同时注册了以下范围（{scopes}）。若菜单显示异常，请分别测试两套扩展。"
                        ),
                        UiLocale::EnUs => format!(
                            "Arem and Nilesoft Shell are both registered for {scopes}. If menus misbehave, test each extension separately."
                        ),
                    };
                    health_grid = health_grid.child(Alert::warning("shared-handlers", message));
                }
                None => {
                    health_grid = health_grid.child(note(
                        match locale {
                            UiLocale::ZhCn => "无法检查与 Nilesoft Shell 的重叠注册。",
                            UiLocale::EnUs => {
                                "Unable to check for overlapping Nilesoft Shell registrations."
                            }
                        },
                        cx,
                    ));
                }
            }
        }

        let register_btn = {
            let btn = integration_button(
                "register-hook",
                IntegrationAction::Register,
                busy || !sibling_exists,
                false,
                locale,
                cx,
            );
            if needs_register { btn.primary() } else { btn }
        };

        let mut actions_block = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(register_btn)
                    .child(integration_button(
                        "folder-handler",
                        IntegrationAction::FolderHandler(!folder_handler),
                        busy || (!folder_handler
                            && (needs_register || !hook.is_some_and(|h| h.dll_exists_on_disk))),
                        !folder_handler,
                        locale,
                        cx,
                    ))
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
                        "restart-explorer",
                        IntegrationAction::Restart,
                        busy,
                        true,
                        locale,
                        cx,
                    ))
                    .child(
                        integration_button(
                            "refresh-system",
                            IntegrationAction::Refresh,
                            busy,
                            false,
                            locale,
                            cx,
                        )
                        .icon(IconName::RefreshCw),
                    )
                    .child(
                        integration_button(
                            "unregister-hook",
                            IntegrationAction::Unregister,
                            busy || hook.is_none(),
                            false,
                            locale,
                            cx,
                        )
                        .ghost(),
                    ),
            )
            .child(note(t(Text::RegistrationHint), cx))
            .child(note(t(Text::HookUpdateHint), cx));

        if let Some(IntegrationAction::FolderHandler(true)) = self.system.pending {
            actions_block = actions_block.child(confirmation(
                "enable-folder-handler",
                Text::VirtualFolderHint,
                IntegrationAction::FolderHandler(true),
                locale,
                cx,
            ));
        }
        if let Some(IntegrationAction::Restart) = self.system.pending {
            actions_block = actions_block.child(confirmation(
                "restart",
                Text::RestartHint,
                IntegrationAction::Restart,
                locale,
                cx,
            ));
        }

        let integration = setting_group(
            t(Text::ExplorerIntegration),
            Some(t(Text::IntegrationStatusDesc).into()),
            vec![
                setting_block(health_grid).into_any_element(),
                setting_block(actions_block).into_any_element(),
            ],
            cx,
        );

        // 2. Menu renderer: GPUI, Win32 trial, or Win32 native.
        let renderer_group = setting_group(
            t(Text::MenuRenderer),
            Some(t(Text::MenuRendererDesc).into()),
            vec![
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(segmented_control(
                            "native-renderer",
                            &renderer_options(locale),
                            menu_renderer,
                            |studio, mode, _, cx| {
                                studio.edit(cx, |settings| {
                                    settings.core.behavior.native_renderer = mode;
                                });
                            },
                            cx,
                        ))
                        .child(super::renderer_guide::readiness_panel(
                            readiness,
                            menu_renderer,
                            self.preview_context,
                            locale,
                            cx,
                        )),
                )
                .into_any_element(),
            ],
            cx,
        );

        // 2b. File Menu Acceleration: custom-first tokens/extensions + advanced
        // fast-menu / light-icon extension strategies.
        let palette = StudioPalette::new(cx);
        let mut builtin_chips = div().flex().flex_wrap().gap(px(6.));
        for (index, (token, label, hint)) in CUSTOM_FIRST_BUILTINS.into_iter().enumerate() {
            let selected = builtin_enabled(&custom_first, token);
            builtin_chips = builtin_chips.child(
                chip(
                    ("custom-first-token", index),
                    label.get(locale),
                    selected,
                    cx,
                )
                .tooltip(hint.get(locale))
                .accessibility_label(hint.get(locale))
                .on_click(cx.listener(move |studio, _, _, cx| {
                    let current = studio
                        .state
                        .read(cx)
                        .draft
                        .core
                        .behavior
                        .custom_first_extensions
                        .clone();
                    let enabled = !builtin_enabled(&current, token);
                    let next = toggle_builtin_token(&current, token, enabled);
                    studio.edit(cx, |settings| {
                        settings.core.behavior.custom_first_extensions = next;
                    });
                })),
            );
        }
        let custom_extensions_field = self.form_input(
            FieldSpec::new(
                "custom-first-extensions",
                FileMenuText::CustomExtensionsLabel.get(locale),
                custom_first_input,
            )
            .placeholder("txt, md, json"),
            window,
            cx,
            |studio, value, cx| {
                studio.edit(cx, |settings| {
                    let next = replace_custom_extensions(
                        &settings.core.behavior.custom_first_extensions,
                        &value,
                    );
                    settings.core.behavior.custom_first_extensions = next;
                });
            },
        );
        let custom_first_block = div()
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
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.text)
                            .child(FileMenuText::CustomFirstTitle.get(locale)),
                    )
                    .child(status_badge(
                        if custom_first.is_empty() {
                            FileMenuText::CustomFirstOff.get(locale)
                        } else {
                            FileMenuText::CustomFirstOn.get(locale)
                        },
                        if custom_first.is_empty() {
                            StatusTone::Muted
                        } else {
                            StatusTone::Success
                        },
                        cx,
                    )),
            )
            .child(note(FileMenuText::CustomFirstHint.get(locale), cx))
            .child(builtin_chips)
            .child(custom_extensions_field)
            .child(note(FileMenuText::CustomExtensionsNote.get(locale), cx));
        let file_menu_group = setting_group(
            FileMenuText::SectionTitle.get(locale),
            Some(FileMenuText::SectionDescription.get(locale).into()),
            vec![setting_block(custom_first_block).into_any_element()],
            cx,
        );

        let advanced_open = self.system.show_file_menu_advanced;
        let advanced_body = if advanced_open {
            let fast_menu_field = self.form_input(
                FieldSpec::new(
                    "fast-menu-extensions",
                    FileMenuText::FastMenuLabel.get(locale),
                    fast_menu_input,
                )
                .placeholder("txt, md, pdf"),
                window,
                cx,
                |studio, value, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.behavior.fast_menu_extensions =
                            parse_popup_extensions(&value);
                    });
                },
            );
            let light_icon_field = self.form_input(
                FieldSpec::new(
                    "light-icon-extensions",
                    FileMenuText::LightIconLabel.get(locale),
                    light_icon_input,
                )
                .placeholder("png, jpg, webp"),
                window,
                cx,
                |studio, value, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.behavior.light_icon_extensions =
                            parse_popup_extensions(&value);
                    });
                },
            );
            Some(
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(note(FileMenuText::AdvancedRequirement.get(locale), cx))
                        .child(note(FileMenuText::ExtensionInputHint.get(locale), cx))
                        .child(fast_menu_field)
                        .child(note(FileMenuText::FastMenuNote.get(locale), cx))
                        .child(light_icon_field)
                        .child(note(FileMenuText::LightIconNote.get(locale), cx)),
                )
                .into_any_element(),
            )
        } else {
            None
        };
        let file_menu_advanced = disclosure_group(
            "toggle-file-menu-advanced",
            FileMenuText::AdvancedTitle.get(locale),
            Some(FileMenuText::AdvancedDescription.get(locale).into()),
            Some(format!("{}", fast_menu_count + light_icon_count).into()),
            |studio, _, _, cx| {
                studio.system.show_file_menu_advanced = !studio.system.show_file_menu_advanced;
                cx.notify();
            },
            advanced_body,
            cx,
        );
        let file_menu_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_4()
            .child(file_menu_group)
            .child(file_menu_advanced);

        // 3. Taskbar & Bypass Shortcuts
        let keys = [
            (EscapeKey::Win, "Win"),
            (EscapeKey::CtrlShift, "Ctrl+Shift"),
            (EscapeKey::Shift, "Shift"),
            (EscapeKey::Alt, "Alt"),
            (EscapeKey::None, t(Text::NoKey)),
        ];

        let taskbar_and_bypass = setting_group(
            t(Text::TaskbarAndBypass),
            Some(t(Text::TaskbarAndBypassDesc).into()),
            vec![
                div()
                    .flex()
                    .flex_col()
                    .child(setting_row(
                        t(Text::TaskbarBlank),
                        Some(t(Text::TaskbarHint).into()),
                        segmented_control(
                            "taskbar-mode",
                            &[
                                (TaskbarMode::Off, t(Text::TaskbarOff)),
                                (TaskbarMode::CtrlRightClick, t(Text::CtrlRightClick)),
                                (TaskbarMode::RightClick, t(Text::RightClick)),
                            ],
                            taskbar_mode,
                            |studio, mode, _, cx| {
                                studio.edit(cx, |settings| {
                                    settings.core.behavior.taskbar_menu = mode
                                });
                            },
                            cx,
                        ),
                        cx,
                    ))
                    .child(div().px_4().pb_3().child(note(t(Text::TaskbarRules), cx)))
                    .child(setting_row(
                        if locale == UiLocale::ZhCn {
                            "任务栏修饰键分组"
                        } else {
                            "Taskbar modifier-key groups"
                        },
                        Some(
                            (if locale == UiLocale::ZhCn {
                                "开启后在任务栏空白处按 Shift=窗口 / Alt=常用位置 / Ctrl=管理工具切换分组，不影响任务栏图标、托盘区与现有空白处配置"
                            } else {
                                "Switch blank-taskbar menu group by Shift (Windows), Alt (Places), or Ctrl (Admin); taskbar icons, tray, and existing background rules stay untouched"
                            })
                            .into(),
                        ),
                        switch(
                            "taskbar-modifier-groups",
                            t(Text::Enabled),
                            taskbar_modifier_groups,
                            |studio, enabled, _, cx| {
                                studio.edit(cx, |settings| {
                                    settings.core.behavior.taskbar_modifier_groups = enabled;
                                });
                            },
                            cx,
                        ),
                        cx,
                    ))
                    .child(setting_row(
                        if locale == UiLocale::ZhCn {
                            "只读文件条件探测"
                        } else {
                            "Read-only file predicates"
                        },
                        Some(
                            (if locale == UiLocale::ZhCn {
                                "关闭后立即跳过所有磁盘/目录属性探测并返回可解释结果，零磁盘等待"
                            } else {
                                "Disable to short-circuit all disk/directory probes with explainable reasons and zero disk I/O"
                            })
                            .into(),
                        ),
                        switch(
                            "file-predicates",
                            t(Text::Enabled),
                            file_predicates,
                            |studio, enabled, _, cx| {
                                studio.edit(cx, |settings| {
                                    settings.core.behavior.file_predicates = enabled;
                                });
                            },
                            cx,
                        ),
                        cx,
                    ))
                    .into_any_element(),
                setting_row(
                    t(Text::BypassKey),
                    Some(t(Text::BypassHint).into()),
                    segmented_control(
                        "native-bypass",
                        &keys,
                        escape,
                        |studio, key, _, cx| {
                            studio.edit(cx, |settings| settings.core.behavior.escape_key = key);
                        },
                        cx,
                    ),
                    cx,
                )
                .into_any_element(),
            ],
            cx,
        );

        // 4. Configuration & Maintenance
        let config_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                Button::new("open-config-directory")
                    .small()
                    .secondary()
                    .icon(IconName::FolderOpen)
                    .label(t(Text::OpenConfigDir))
                    .on_click(cx.listener(|studio, _, _, cx| studio.open_config_dir(cx))),
            )
            .child(
                Button::new("export-config")
                    .small()
                    .secondary()
                    .icon(IconName::Copy)
                    .label(t(Text::CopyToml))
                    .on_click(cx.listener(|studio, _, _, cx| studio.export_toml(cx))),
            )
            .child(
                integration_button(
                    "reset-config",
                    IntegrationAction::Reset,
                    false,
                    true,
                    locale,
                    cx,
                )
                .ghost(),
            );

        let mut config_rows = vec![
            setting_row(
                t(Text::ConfigFile),
                Some(default_config_path().display().to_string().into()),
                config_actions,
                cx,
            )
            .into_any_element(),
        ];
        if let Some(IntegrationAction::Reset) = self.system.pending {
            config_rows.push(
                setting_block(confirmation(
                    "reset",
                    Text::ResetHint,
                    IntegrationAction::Reset,
                    locale,
                    cx,
                ))
                .into_any_element(),
            );
        }

        let history_actions = div()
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
                            .disabled(!if undo { can_undo } else { can_redo })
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
                            state.set_status(Text::RestoreConfig, Text::ReviewAndSave, false, cx);
                        }),
                        Err(err) => {
                            AppState::report(&studio.state, Text::RestoreConfig, err, true, cx)
                        }
                    })),
            )
            .child(
                Button::new("export-bundle")
                    .small()
                    .secondary()
                    .label(t(Text::ExportBundle))
                    .disabled(busy)
                    .on_click(cx.listener(|studio, _, _, cx| studio.export_bundle(cx))),
            );
        let history = setting_group(
            t(Text::ConfigHistory),
            Some(t(Text::HistoryHint).into()),
            vec![
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(note(draft_changes, cx))
                        .child(history_actions),
                )
                .into_any_element(),
            ],
            cx,
        );
        let config = setting_group(
            t(Text::ConfigAndMaintenance),
            Some(t(Text::ConfigAndMaintenanceDesc).into()),
            config_rows,
            cx,
        );

        // 5. Collapsible Disclosures for Diagnostics, Modules & TOML Import
        let diag_open = self.system.show_diagnostics;
        let diag_body = if diag_open {
            Some(self.menu_diagnostics(window, cx).into_any_element())
        } else {
            None
        };
        let diagnostics_disclosure = disclosure_group(
            "toggle-diagnostics",
            t(Text::AdvancedDiagnostics),
            Some(t(Text::AdvancedDiagnosticsDesc).into()),
            Some(excluded_count.to_string().into()),
            |studio, _, _, cx| {
                studio.system.show_diagnostics = !studio.system.show_diagnostics;
                cx.notify();
            },
            diag_body,
            cx,
        );

        let modules_open = self.system.show_modules;
        let modules_body = if modules_open {
            Some(self.module_panel(window, cx).into_any_element())
        } else {
            None
        };
        let modules_disclosure = disclosure_group(
            "toggle-modules",
            t(Text::Modules),
            Some(t(Text::ModuleHint).into()),
            Some(format!("{enabled_modules}/{total_modules}").into()),
            |studio, _, _, cx| {
                studio.system.show_modules = !studio.system.show_modules;
                cx.notify();
            },
            modules_body,
            cx,
        );

        let import_open = self.system.show_import || self.system.import_error.is_some();
        let import_body = if import_open {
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
            let preview_card = self.system.import_preview.as_ref().map(|preview| {
                import_preview_card(
                    preview,
                    &self.system.selected_import_items,
                    &self.system.selected_import_native,
                    &self.system.selected_import_modules,
                    locale,
                    cx,
                )
            });
            let (still_current, can_undo_history) = {
                let state = self.state.read(cx);
                let still_current = self
                    .system
                    .post_import_config
                    .as_ref()
                    .is_some_and(|saved| {
                        let draft = &state.draft;
                        saved.core == draft.core
                            && saved.appearance == draft.appearance
                            && saved.imports == draft.imports
                            && saved.subtitles == draft.subtitles
                    });
                (still_current, state.history.can_step(true))
            };
            let can_undo_last_import =
                self.system.can_undo_last_import && still_current && can_undo_history;
            let summary_card = self
                .system
                .last_import_summary
                .as_deref()
                .map(|summary| import_result_card(summary, can_undo_last_import, locale, cx));
            Some(
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(Textarea::new(&input).aria_label(t(Text::TomlConfig)))
                        .when_some(self.system.import_error.as_ref(), |col, error| {
                            col.child(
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
                                        .on_click(cx.listener(|studio, _, window, cx| {
                                            studio.fill_toml(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("preview-import")
                                        .small()
                                        .secondary()
                                        .label(if locale == UiLocale::ZhCn {
                                            "预览片段导入"
                                        } else {
                                            "Preview Modular Import"
                                        })
                                        .on_click(cx.listener(|studio, _, _, cx| {
                                            studio.preview_import(cx)
                                        })),
                                )
                                .child(
                                    Button::new("import-toml")
                                        .small()
                                        .primary()
                                        .label(t(Text::ApplyToDraft))
                                        .on_click(
                                            cx.listener(|studio, _, _, cx| studio.import_toml(cx)),
                                        ),
                                ),
                        )
                        .when_some(preview_card, |col, card| col.child(card))
                        .when_some(summary_card, |col, card| col.child(card)),
                )
                .into_any_element(),
            )
        } else {
            None
        };
        let import_disclosure = disclosure_group(
            "toggle-import-toml",
            t(Text::ImportToml),
            Some(t(Text::ImportTomlDesc).into()),
            None,
            move |studio, _, _, cx| {
                studio.system.show_import = !import_open;
                if !studio.system.show_import {
                    studio.system.import_error = None;
                }
                cx.notify();
            },
            import_body,
            cx,
        );

        let updates = self.updates_card(cx);
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.search_section(SearchTarget::SystemIntegration, integration))
            .child(self.search_section(SearchTarget::SystemRenderer, renderer_group))
            .child(self.search_section(SearchTarget::SystemFileMenu, file_menu_section))
            .child(self.search_section(SearchTarget::SystemTaskbar, taskbar_and_bypass))
            .child(self.search_section(SearchTarget::SystemConfig, config))
            .child(self.search_section(SearchTarget::SystemHistory, history))
            .child(self.search_section(SearchTarget::SystemUpdates, updates))
            .child(self.search_section(SearchTarget::SystemDiagnostics, diagnostics_disclosure))
            .child(self.search_section(SearchTarget::SystemModules, modules_disclosure))
            .child(self.search_section(SearchTarget::SystemImportToml, import_disclosure))
    }

    fn module_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let mut container = div().w_full().flex().flex_col();
        for (i, module) in self.state.read(cx).draft.imports.iter().enumerate() {
            let (items, rules) = module.counts();
            let summary = match locale {
                UiLocale::ZhCn => format!("{items} 个顶层项目 · {rules} 条原生规则"),
                UiLocale::EnUs => format!("{items} top-level items · {rules} native rules"),
            };
            if i > 0 {
                container = container.child(div().w_full().h(px(1.)).bg(palette.divider));
            }
            container = container.child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_3()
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
                                    .text_color(if module.enabled {
                                        palette.text
                                    } else {
                                        palette.muted
                                    })
                                    .truncate()
                                    .child(module.file.clone()),
                            )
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
        if !self.state.read(cx).draft.imports.is_empty() {
            container = container.child(div().w_full().h(px(1.)).bg(palette.divider));
        }
        container.child(setting_block(
            div()
                .flex()
                .flex_col()
                .gap_3()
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
                                .icon(IconName::Plus)
                                .label(t(Text::AddModule))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    let file = view.system.module_file.trim().to_owned();
                                    if view.edit_modules(cx, |modules| {
                                        modules.push(MenuModule::new(file))
                                    }) {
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
                                .on_click(cx.listener(|view, _, _, cx| {
                                    match MenuModule::create_example(
                                        default_config_path().parent().unwrap(),
                                    ) {
                                        Ok(module) => {
                                            view.edit_modules(cx, |modules| modules.push(module));
                                        }
                                        Err(err) => AppState::report(
                                            &view.state,
                                            Text::Modules,
                                            err,
                                            true,
                                            cx,
                                        ),
                                    }
                                })),
                        )
                        .child(
                            Button::new("refresh-modules")
                                .small()
                                .ghost()
                                .icon(IconName::RefreshCw)
                                .label(t(Text::RefreshModules))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.edit_modules(cx, |_| {});
                                })),
                        ),
                ),
        ))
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
            let defaults = Settings::new_config(self.locale(cx));
            self.system.import_preview = None;
            self.system.selected_import_items.clear();
            self.system.selected_import_native.clear();
            self.system.selected_import_modules.clear();
            self.system.last_import_summary = None;
            self.system.can_undo_last_import = false;
            self.system.post_import_config = None;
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
                    self.system.import_preview = None;
                    self.system.selected_import_items.clear();
                    self.system.selected_import_native.clear();
                    self.system.selected_import_modules.clear();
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
                    self.system.import_preview = None;
                    self.system.selected_import_items.clear();
                    self.system.selected_import_native.clear();
                    self.system.selected_import_modules.clear();
                    self.system.last_import_summary = None;
                    self.system.can_undo_last_import = false;
                    self.system.post_import_config = None;
                    self.state.update(cx, |state, cx| {
                        state.replace_draft(settings, cx);
                        state.set_status(Text::TomlDraftLoaded, Text::ReviewAndSave, false, cx);
                    });
                }
                Err(err) => self.system.import_error = Some(err.into()),
            }
        }
        cx.notify();
    }

    fn preview_import(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.system.import.as_ref() else {
            return;
        };
        let text = input.read(cx).value();
        if text.trim().is_empty() {
            self.system.import_preview = None;
            self.system.import_error = Some(Text::EmptyToml.into());
            cx.notify();
            return;
        }
        let preview = self.state.read(cx).draft.preview_import_toml(&text);
        match preview {
            Ok(preview) => {
                self.system.selected_import_items = preview.selectable_item_ids();
                self.system.selected_import_native = preview.selectable_native_ids();
                self.system.selected_import_modules = preview.selectable_modules();
                self.system.import_preview = Some(preview);
                self.system.import_error = None;
                self.system.show_import = true;
            }
            Err(err) => {
                self.system.import_preview = None;
                self.system.import_error = Some(err.into());
            }
        }
        cx.notify();
    }

    fn apply_import(&mut self, cx: &mut Context<Self>) {
        let result = {
            let Some(preview) = self.system.import_preview.as_ref() else {
                return;
            };
            self.state.read(cx).draft.apply_import_selection(
                preview,
                &self.system.selected_import_items,
                &self.system.selected_import_native,
                &self.system.selected_import_modules,
            )
        };
        let locale = self.locale(cx);
        let summary = import_summary(
            locale,
            result.added_items,
            result.added_native_rules,
            result.added_modules,
            result.skipped_conflicts.len(),
        );
        let changed = result.added_items + result.added_native_rules + result.added_modules > 0;
        let post_import_config = if changed {
            Some(result.next.clone())
        } else {
            None
        };
        if changed {
            self.state.update(cx, |state, cx| {
                // Merge is a deliberate one-shot gesture: never coalesce it with
                // an in-flight text edit, so Undo restores the pre-import draft.
                state.history.control = None;
                state.replace_draft(result.next, cx);
                state.set_status(Text::ImportToml, summary.clone(), false, cx);
            });
        } else {
            self.state.update(cx, |state, cx| {
                state.set_status(Text::ImportToml, summary.clone(), false, cx);
            });
        }
        self.system.import_preview = None;
        self.system.selected_import_items.clear();
        self.system.selected_import_native.clear();
        self.system.selected_import_modules.clear();
        self.system.last_import_summary = Some(summary);
        self.system.can_undo_last_import = changed;
        self.system.post_import_config = post_import_config;
        cx.notify();
    }

    fn cancel_import_preview(&mut self, cx: &mut Context<Self>) {
        self.system.import_preview = None;
        self.system.selected_import_items.clear();
        self.system.selected_import_native.clear();
        self.system.selected_import_modules.clear();
        cx.notify();
    }

    fn undo_last_import(&mut self, cx: &mut Context<Self>) {
        let can_undo = self.state.read(cx).history.can_step(true);
        if can_undo {
            self.state
                .update(cx, |state, cx| state.step_history(true, cx));
        }
        self.system.can_undo_last_import = false;
        self.system.last_import_summary = None;
        self.system.post_import_config = None;
        cx.notify();
    }
}

struct ImportEntry<'a> {
    index: usize,
    kind: ImportItemKind,
    id: &'a str,
    label: &'a str,
    selected: bool,
    selectable: bool,
    locale: UiLocale,
}

fn import_preview_card(
    preview: &ImportPreview,
    selected_items: &HashSet<String>,
    selected_native: &HashSet<String>,
    selected_modules: &HashSet<String>,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Div {
    let palette = StudioPalette::new(cx);
    let zh = locale == UiLocale::ZhCn;
    let selectable_items = preview.selectable_item_ids();
    let selectable_native = preview.selectable_native_ids();
    let selectable_modules = preview.selectable_modules();

    let mut entries = div().w_full().flex().flex_col().gap(px(1.));
    if !preview.items.is_empty() {
        entries = entries.child(section_micro_label(
            if zh {
                "自定义项目"
            } else {
                "Custom items"
            },
            cx,
        ));
        for (index, item) in preview.items.iter().enumerate() {
            let label = if item.title.trim().is_empty() {
                item.id.as_str()
            } else {
                item.title.as_str()
            };
            entries = entries.child(import_entry_row(
                ImportEntry {
                    index,
                    kind: ImportItemKind::CustomItem,
                    id: &item.id,
                    label,
                    selected: selected_items.contains(&item.id),
                    selectable: selectable_items.contains(&item.id),
                    locale,
                },
                cx,
            ));
        }
    }
    if !preview.native_rules.is_empty() {
        entries = entries.child(section_micro_label(
            if zh { "原生规则" } else { "Native rules" },
            cx,
        ));
        for (index, rule) in preview.native_rules.iter().enumerate() {
            let label = rule
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty())
                .or(rule.verb.as_deref())
                .unwrap_or(rule.id.as_str());
            entries = entries.child(import_entry_row(
                ImportEntry {
                    index,
                    kind: ImportItemKind::NativeRule,
                    id: &rule.id,
                    label,
                    selected: selected_native.contains(&rule.id),
                    selectable: selectable_native.contains(&rule.id),
                    locale,
                },
                cx,
            ));
        }
    }
    if !preview.modules.is_empty() {
        entries = entries.child(section_micro_label(if zh { "模块" } else { "Modules" }, cx));
        for (index, module) in preview.modules.iter().enumerate() {
            entries = entries.child(import_entry_row(
                ImportEntry {
                    index,
                    kind: ImportItemKind::Module,
                    id: &module.file,
                    label: &module.file,
                    selected: selected_modules.contains(&module.file),
                    selectable: selectable_modules.contains(&module.file),
                    locale,
                },
                cx,
            ));
        }
    }

    let total = preview.items.len() + preview.native_rules.len() + preview.modules.len();
    let selected = selected_items.len() + selected_native.len() + selected_modules.len();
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
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text)
                        .child(if zh {
                            "片段导入预览"
                        } else {
                            "Modular import preview"
                        }),
                )
                .child(count_pill(format!("{selected} / {total}"), false, cx)),
        )
        .child(entries)
        .when(!preview.conflicts.is_empty(), |card| {
            let mut conflicts = div().w_full().flex().flex_col().gap_2().child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(palette.warning)
                    .child(if zh {
                        format!("冲突 ({} 个，已自动跳过)", preview.conflicts.len())
                    } else {
                        format!("Conflicts ({} skipped)", preview.conflicts.len())
                    }),
            );
            for (index, conflict) in preview.conflicts.iter().enumerate() {
                conflicts = conflicts.child(import_conflict_row(index, conflict, locale, cx));
            }
            card.child(conflicts)
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("merge-import")
                        .small()
                        .primary()
                        .label(if zh {
                            "合并导入选中项"
                        } else {
                            "Merge Selected"
                        })
                        .disabled(selected == 0)
                        .on_click(cx.listener(|studio, _, _, cx| studio.apply_import(cx))),
                )
                .child(
                    Button::new("cancel-import-preview")
                        .small()
                        .ghost()
                        .label(if zh { "取消预览" } else { "Cancel Preview" })
                        .on_click(cx.listener(|studio, _, _, cx| studio.cancel_import_preview(cx))),
                ),
        )
}

fn import_entry_row(entry: ImportEntry<'_>, cx: &Context<StudioView>) -> Stateful<Div> {
    let palette = StudioPalette::new(cx);
    let kind = entry.kind;
    let id = entry.id.to_owned();
    let checked = entry.selected && entry.selectable;
    let tag = match kind {
        ImportItemKind::CustomItem => "import-entry-item",
        ImportItemKind::NativeRule => "import-entry-native",
        ImportItemKind::Module => "import-entry-module",
    };
    div()
        .id((tag, entry.index))
        .w_full()
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap_2()
        .when(entry.selectable, |row| {
            row.cursor_pointer()
                .hover(move |style| style.bg(palette.hover))
                .on_click(cx.listener(move |studio, _, _, cx| {
                    toggle_import_selection(&mut studio.system, kind, &id);
                    cx.notify();
                }))
        })
        .when(!entry.selectable, |row| row.opacity(0.65))
        .child(
            div()
                .size(px(14.))
                .flex_shrink_0()
                .rounded(px(3.))
                .border_1()
                .border_color(if checked {
                    palette.accent
                } else {
                    palette.border
                })
                .bg(if checked {
                    palette.accent
                } else {
                    gpui_kit::transparent_black()
                })
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |checkbox| {
                    checkbox.child(Icon::new(IconName::Check).size(px(10.)).text_color(white()))
                }),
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
                        .text_color(palette.text)
                        .truncate()
                        .child(entry.label.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(palette.subtle)
                        .truncate()
                        .child(entry.id.to_owned()),
                ),
        )
        .when(!entry.selectable, |row| {
            row.child(status_badge(
                if entry.locale == UiLocale::ZhCn {
                    "冲突"
                } else {
                    "Conflict"
                },
                StatusTone::Danger,
                cx,
            ))
        })
}

fn import_conflict_row(
    index: usize,
    conflict: &ImportConflict,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Stateful<Div> {
    let palette = StudioPalette::new(cx);
    let zh = locale == UiLocale::ZhCn;
    div()
        .id(("import-conflict", index))
        .w_full()
        .p(px(8.))
        .rounded(px(6.))
        .bg(palette.warning.opacity(0.08))
        .border_1()
        .border_color(palette.warning.opacity(0.35))
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(status_badge(
                    if zh {
                        "冲突已跳过"
                    } else {
                        "Duplicate skipped"
                    },
                    StatusTone::Warning,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text)
                        .child(format!(
                            "{} · {}",
                            import_kind_label(conflict.kind, locale),
                            conflict.id
                        )),
                ),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(palette.muted)
                .child(format!(
                    "{}: {} · {}: {}",
                    if zh { "本地" } else { "Local" },
                    conflict.local_label,
                    if zh { "导入" } else { "Incoming" },
                    conflict.incoming_label,
                )),
        )
        .child(note(
            if zh {
                "冲突已跳过，不覆盖本地条目"
            } else {
                "Duplicate ID skipped — local entry preserved"
            },
            cx,
        ))
}

fn import_result_card(
    summary: &str,
    can_undo: bool,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Div {
    let palette = StudioPalette::new(cx);
    let zh = locale == UiLocale::ZhCn;
    div()
        .w_full()
        .p(px(10.))
        .rounded(px(8.))
        .bg(palette.success.opacity(0.08))
        .border_1()
        .border_color(palette.success.opacity(0.3))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(status_badge(
                    if zh { "导入完成" } else { "Import applied" },
                    StatusTone::Success,
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text)
                        .child(summary.to_owned()),
                ),
        )
        .when(can_undo, |card| {
            card.child(
                Button::new("undo-last-import")
                    .small()
                    .secondary()
                    .icon(IconName::Undo)
                    .label(if zh {
                        "一键撤销上次导入"
                    } else {
                        "Undo Last Import"
                    })
                    .on_click(cx.listener(|studio, _, _, cx| studio.undo_last_import(cx))),
            )
        })
}

fn import_kind_label(kind: ImportItemKind, locale: UiLocale) -> &'static str {
    match (kind, locale) {
        (ImportItemKind::CustomItem, UiLocale::ZhCn) => "自定义项目",
        (ImportItemKind::CustomItem, UiLocale::EnUs) => "Custom item",
        (ImportItemKind::NativeRule, UiLocale::ZhCn) => "原生规则",
        (ImportItemKind::NativeRule, UiLocale::EnUs) => "Native rule",
        (ImportItemKind::Module, UiLocale::ZhCn) => "模块",
        (ImportItemKind::Module, UiLocale::EnUs) => "Module",
    }
}

fn import_summary(
    locale: UiLocale,
    items: usize,
    native_rules: usize,
    modules: usize,
    skipped: usize,
) -> String {
    if locale == UiLocale::ZhCn {
        format!(
            "已添加 {items} 个自定义项目、{native_rules} 条原生规则、{modules} 个模块；跳过 {skipped} 个冲突。"
        )
    } else {
        format!(
            "Added {items} custom items, {native_rules} native rules, {modules} modules; skipped {skipped} conflicts."
        )
    }
}

fn toggle_import_selection(panel: &mut SystemPanel, kind: ImportItemKind, id: &str) {
    let selected = match kind {
        ImportItemKind::CustomItem => &mut panel.selected_import_items,
        ImportItemKind::NativeRule => &mut panel.selected_import_native,
        ImportItemKind::Module => &mut panel.selected_import_modules,
    };
    if !selected.remove(id) {
        selected.insert(id.to_owned());
    }
}

const CUSTOM_FIRST_BUILTINS: [(&str, FileMenuText, FileMenuText); 5] = [
    (
        ":documents",
        FileMenuText::BuiltinDocuments,
        FileMenuText::BuiltinDocumentsHint,
    ),
    (
        ":images",
        FileMenuText::BuiltinImages,
        FileMenuText::BuiltinImagesHint,
    ),
    (
        ":archives",
        FileMenuText::BuiltinArchives,
        FileMenuText::BuiltinArchivesHint,
    ),
    (
        ":folders",
        FileMenuText::BuiltinFolders,
        FileMenuText::BuiltinFoldersHint,
    ),
    (
        ":slow",
        FileMenuText::BuiltinSlow,
        FileMenuText::BuiltinSlowHint,
    ),
];

fn canonical_builtin_token(token: &str) -> Option<&'static str> {
    let trimmed = token.trim();
    CUSTOM_FIRST_BUILTINS
        .iter()
        .map(|(candidate, _, _)| *candidate)
        .find(|candidate| trimmed.eq_ignore_ascii_case(candidate))
}

fn builtin_enabled(entries: &[String], token: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(token.trim()))
}

fn preserve_custom_first_tokens(entries: &[String]) -> Vec<String> {
    let mut tokens = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if !trimmed.starts_with(':') {
            continue;
        }
        let canonical = canonical_builtin_token(trimmed).unwrap_or(trimmed);
        if !tokens
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(canonical))
        {
            tokens.push(canonical.to_owned());
        }
    }
    tokens
}

fn toggle_builtin_token(entries: &[String], token: &str, enabled: bool) -> Vec<String> {
    let canonical = canonical_builtin_token(token).unwrap_or(token.trim());
    let mut next = preserve_custom_first_tokens(entries);
    next.retain(|existing| !existing.eq_ignore_ascii_case(canonical));
    if enabled {
        next.push(canonical.to_owned());
    }
    let mut extensions: Vec<String> = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        if !extensions
            .iter()
            .any(|existing: &String| existing.to_lowercase() == trimmed.to_lowercase())
        {
            extensions.push(trimmed.to_owned());
        }
    }
    next.extend(extensions);
    next
}

fn normalize_extension(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return None;
    }
    let without_dot = trimmed.trim_start_matches('.');
    if without_dot.is_empty() || without_dot.contains(['*', '?', '/', '\\', '.', ':']) {
        return None;
    }
    Some(without_dot.to_lowercase())
}

fn parse_extension_tokens(input: &str) -> Vec<String> {
    let mut extensions = Vec::new();
    for raw in input.split(|character: char| {
        character.is_whitespace() || matches!(character, ',' | ';' | '，' | '；')
    }) {
        let Some(extension) = normalize_extension(raw) else {
            continue;
        };
        if !extensions.contains(&extension) {
            extensions.push(extension);
        }
    }
    extensions
}

fn parse_popup_extensions(input: &str) -> Vec<String> {
    let mut extensions = Vec::new();
    for extension in parse_extension_tokens(input) {
        if extension.len() > 16
            || !extension
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            continue;
        }
        extensions.push(extension);
        if extensions.len() == 32 {
            break;
        }
    }
    extensions
}

fn custom_extension_input(entries: &[String]) -> String {
    parse_extension_tokens(&entries.join(", ")).join(", ")
}

fn popup_extension_input(entries: &[String]) -> String {
    parse_popup_extensions(&entries.join(", ")).join(", ")
}

fn replace_custom_extensions(entries: &[String], input: &str) -> Vec<String> {
    let mut next = preserve_custom_first_tokens(entries);
    next.extend(parse_extension_tokens(input));
    next
}

fn renderer_options(locale: UiLocale) -> [(NativeRendererMode, &'static str); 3] {
    [
        (NativeRendererMode::Off, Text::RendererGpui.get(locale)),
        (
            NativeRendererMode::TrialLocalFiles,
            Text::RendererWin32Trial.get(locale),
        ),
        (
            NativeRendererMode::Enabled,
            Text::RendererWin32Native.get(locale),
        ),
    ]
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use arem_core::{AremConfig, BehaviorConfig};

    use super::{
        CUSTOM_FIRST_BUILTINS, NativeRendererMode, Settings, Text, UiLocale, builtin_enabled,
        custom_extension_input, parse_extension_tokens, parse_popup_extensions,
        popup_extension_input, renderer_options, replace_custom_extensions, toggle_builtin_token,
    };

    #[test]
    fn renderer_options_are_bilingual_and_cover_every_mode() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let options = renderer_options(locale);
            assert_eq!(options[0].0, NativeRendererMode::Off);
            assert_eq!(options[1].0, NativeRendererMode::TrialLocalFiles);
            assert_eq!(options[2].0, NativeRendererMode::Enabled);
            for (_, label) in options {
                assert!(!label.trim().is_empty());
            }
        }
        for text in [
            Text::MenuRenderer,
            Text::MenuRendererDesc,
            Text::RendererGpui,
            Text::RendererWin32Trial,
            Text::RendererWin32Native,
        ] {
            assert_ne!(text.get(UiLocale::ZhCn), text.get(UiLocale::EnUs));
        }
        let english = renderer_options(UiLocale::EnUs);
        assert_eq!(english[0].1, "GPUI compatibility");
        assert_eq!(english[1].1, "Win32 trial");
        assert_eq!(english[2].1, "Win32 native");
    }

    #[test]
    fn renderer_mode_round_trips_through_the_draft_toml() {
        for mode in [
            NativeRendererMode::Off,
            NativeRendererMode::TrialLocalFiles,
            NativeRendererMode::Enabled,
        ] {
            let mut settings = Settings::default();
            settings.core.behavior.native_renderer = mode;
            let text = settings.core.to_toml_pretty().unwrap();
            let parsed = arem_core::AremConfig::from_toml_str(&text).unwrap();
            assert_eq!(parsed.behavior.native_renderer, mode);
        }
    }

    #[test]
    fn builtin_tokens_detect_and_toggle_without_touching_custom_entries() {
        assert_eq!(
            CUSTOM_FIRST_BUILTINS
                .iter()
                .map(|(token, _, _)| *token)
                .collect::<Vec<_>>(),
            [":documents", ":images", ":archives", ":folders", ":slow"]
        );

        let mut entries: Vec<String> = Vec::new();
        for (token, _, _) in CUSTOM_FIRST_BUILTINS {
            assert!(!builtin_enabled(&entries, token));
            entries = toggle_builtin_token(&entries, token, true);
            assert!(builtin_enabled(&entries, token));
        }
        assert_eq!(entries.len(), 5);
        for (token, _, _) in CUSTOM_FIRST_BUILTINS {
            assert!(builtin_enabled(&entries, token), "{token}");
        }

        // Disabling one keeps the other built-ins plus hand-written extensions
        // and unknown :tokens.
        entries.push(" .TXT ".into());
        entries.push("md".into());
        entries.push(":Custom".into());
        let next = toggle_builtin_token(&entries, ":images", false);
        assert!(!builtin_enabled(&next, ":images"));
        for token in [":documents", ":archives", ":folders", ":slow"] {
            assert!(builtin_enabled(&next, token), "{token}");
        }
        assert!(next.iter().any(|entry| entry == ".TXT"));
        assert!(next.iter().any(|entry| entry == "md"));
        assert!(next.iter().any(|entry| entry == ":Custom"));

        // Detection and canonical storage are trimmed and case-insensitive.
        let mixed = vec![" :IMAGES ".into(), ".PNG".into(), ":custom".into()];
        assert!(builtin_enabled(&mixed, ":images"));
        let disabled = toggle_builtin_token(&mixed, ":IMAGES", false);
        assert_eq!(disabled, [":custom", ".PNG"]);
        let enabled = toggle_builtin_token(&disabled, ":IMAGES", true);
        assert_eq!(enabled, [":custom", ":images", ".PNG"]);
        let removed_unknown = toggle_builtin_token(&enabled, ":Custom", false);
        assert_eq!(removed_unknown, [":images", ".PNG"]);
    }

    #[test]
    fn custom_extensions_parse_and_dedupe_leading_dots_case_and_delimiters() {
        assert_eq!(
            parse_extension_tokens(" .TXT, txt; MD\nmd\tPng，.JPG；zip "),
            ["txt", "md", "png", "jpg", "zip"]
        );
        assert_eq!(
            parse_extension_tokens("..TXT; .Md ， PDF"),
            ["txt", "md", "pdf"]
        );
        assert_eq!(parse_extension_tokens("Ä, ä, ß"), ["ä", "ß"]);
        assert!(parse_extension_tokens(" , ; \n\t . ").is_empty());
        assert!(parse_extension_tokens("*.exe, t?t, data.tar.gz, a/b").is_empty());
        assert_eq!(
            parse_popup_extensions(".PDF, PNG; 12345678901234567, bad*, ok_ext-2"),
            ["pdf", "png", "ok_ext-2"]
        );
        assert_eq!(
            custom_extension_input(&[
                ":documents".into(),
                ".TXT".into(),
                ":custom".into(),
                "MD".into(),
                "txt".into(),
            ]),
            "txt, md"
        );
        assert_eq!(
            popup_extension_input(&[".TXT".into(), "md".into(), "TXT".into()]),
            "txt, md"
        );
    }

    #[test]
    fn editing_custom_extensions_preserves_builtin_and_unknown_tokens() {
        let current = vec![
            ":DOCUMENTS".to_owned(),
            "old".to_owned(),
            ":custom".to_owned(),
            ".TXT".to_owned(),
            ":Slow".to_owned(),
        ];
        let next = replace_custom_extensions(&current, ".MD, txt; .TXT\npdf");
        assert_eq!(next, [":documents", ":custom", ":slow", "md", "txt", "pdf"]);
        assert!(builtin_enabled(&next, ":documents"));
        assert!(builtin_enabled(&next, ":slow"));

        assert_eq!(
            replace_custom_extensions(&current, "   "),
            [":documents", ":custom", ":slow"]
        );
        assert!(replace_custom_extensions(&[".TXT".into()], "").is_empty());
        assert!(replace_custom_extensions(&[], "").is_empty());
    }

    #[test]
    fn file_menu_acceleration_lists_round_trip_through_behavior_toml() {
        let mut config = AremConfig::default();
        let mut custom = toggle_builtin_token(&[".TXT".into(), "md".into()], ":documents", true);
        custom = toggle_builtin_token(&custom, ":folders", true);
        custom = replace_custom_extensions(&custom, ".MD, txt, json");
        assert_eq!(custom, [":documents", ":folders", "md", "txt", "json"]);
        config.behavior.custom_first_extensions = custom;
        config.behavior.fast_menu_extensions = parse_popup_extensions("TXT, .md, pdf");
        config.behavior.light_icon_extensions = parse_popup_extensions("png; .JPG");

        let text = config.to_toml_pretty().unwrap();
        assert!(text.contains("custom_first_extensions"));
        assert!(text.contains("fast_menu_extensions"));
        assert!(text.contains("light_icon_extensions"));
        let parsed = AremConfig::from_toml_str(&text).unwrap();
        assert_eq!(parsed, config);
        assert!(parsed.behavior.custom_first_matches(Path::new("notes.txt")));
        assert!(
            parsed
                .behavior
                .custom_first_matches(Path::new("readme.PDF"))
        );
        assert!(parsed.behavior.custom_first_matches(Path::new("data.JSON")));
        assert!(!parsed.behavior.custom_first_matches(Path::new("photo.JPG")));
        assert!(
            !parsed
                .behavior
                .custom_first_matches(Path::new("archive.zip"))
        );

        // Empty lists stay omitted so legacy config round-trips remain byte-clean.
        let defaults = AremConfig::default();
        let default_text = defaults.to_toml_pretty().unwrap();
        assert!(!default_text.contains("custom_first_extensions"));
        assert!(!default_text.contains("fast_menu_extensions"));
        assert!(!default_text.contains("light_icon_extensions"));

        let empty = BehaviorConfig {
            custom_first_extensions: toggle_builtin_token(&[":slow".into()], ":slow", false),
            ..BehaviorConfig::default()
        };
        assert!(empty.custom_first_extensions.is_empty());
        let empty_config = AremConfig {
            behavior: empty,
            ..AremConfig::default()
        };
        let empty_text = empty_config.to_toml_pretty().unwrap();
        assert!(!empty_text.contains("custom_first_extensions"));
        assert_eq!(
            AremConfig::from_toml_str(&empty_text).unwrap(),
            empty_config
        );
    }
}
