use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use arem_core::{
    BuiltinCommand, EscapeKey, IpcRequest, IpcResponse, NativeRendererMode, NssConversion,
    NssWarning, PIPE_NAME, TaskbarMode, default_config_path,
};
use arem_win::{ClassicMenuState, HookRegistrationStatus, StartupStatus, WIN11_CLASSIC_MENU_CLSID};

use super::*;
use crate::updater::AvailableUpdate;
use arem_runtime::settings::{ImportPreview, MenuModule};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::dialog::DialogFooter;

mod acceleration;
mod import;
mod updates;

pub(super) struct SystemPanel {
    pub snapshot: Option<SystemSnapshot>,
    pub(super) busy: bool,
    import: Option<Entity<TextareaState>>,
    import_error: Option<Message>,
    import_preview: Option<ImportPreview>,
    nss_report: Option<NssReport>,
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
    pub(super) remote_timings: Option<Vec<String>>,
    pub(super) remote_timings_pending: bool,
    update: UpdateState,
    _monitor: Task<()>,
}

struct NssReport {
    items: usize,
    native_rules: usize,
    warnings: Vec<NssWarning>,
}

impl NssReport {
    fn from_conversion(conversion: &NssConversion) -> Self {
        Self {
            items: conversion.item_count(),
            native_rules: conversion.native_rules.len(),
            warnings: conversion.warnings.clone(),
        }
    }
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
    install_dir: Option<PathBuf>,
    sibling: Option<PathBuf>,
    pub(super) sibling_exists: bool,
    pub dll_mismatch: bool,
    pub startup: StartupStatus,
    pub resident: ResidentProbe,
    timestamp: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ResidentProbe {
    Local,
    RemoteOnline { version: String, enabled: bool },
    Offline,
}

impl SystemSnapshot {
    fn read(local_pipe: bool) -> Self {
        let timestamp = Instant::now();
        let install_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let sibling = install_dir.as_ref().map(|dir| dir.join("arem_hook.dll"));
        let sibling_exists = sibling.as_ref().is_some_and(|path| path.is_file());
        let hook = arem_win::query_hook_status();
        let dll_mismatch = hook
            .dll_path
            .as_deref()
            .zip(sibling.as_deref())
            .is_some_and(|(registered, current)| {
                let registered = Path::new(registered);
                !arem_win::same_windows_path(registered, current)
            });
        let startup = install_dir
            .as_deref()
            .map(arem_win::query_startup_status)
            .unwrap_or(StartupStatus::Disabled);
        let resident = if local_pipe {
            ResidentProbe::Local
        } else {
            match arem_win::PipeClient::request(PIPE_NAME, &IpcRequest::Ping { popup: None }, 150) {
                Ok(IpcResponse::Pong {
                    version, enabled, ..
                }) => ResidentProbe::RemoteOnline { version, enabled },
                _ => ResidentProbe::Offline,
            }
        };
        Self {
            hook,
            install_dir,
            sibling,
            sibling_exists,
            dll_mismatch,
            startup,
            resident,
            timestamp,
        }
    }

    pub fn resident_online(&self) -> bool {
        matches!(self.resident, ResidentProbe::RemoteOnline { .. })
    }
}

impl SystemPanel {
    pub fn new(cx: &Context<StudioView>) -> Self {
        let background = cx.background_executor().clone();
        let monitor = cx.spawn(async move |view, cx| {
            loop {
                let local_pipe = view
                    .update(cx, |studio, cx| studio.state.read(cx).pipe.is_some())
                    .unwrap_or(false);
                let snapshot = background
                    .spawn(async move { SystemSnapshot::read(local_pipe) })
                    .await;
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
            import: None,
            import_error: None,
            import_preview: None,
            nss_report: None,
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
            remote_timings: None,
            remote_timings_pending: false,
            update: UpdateState::Idle,
            _monitor: monitor,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum IntegrationAction {
    Classic(bool),
    ReleaseClassic,
    Register,
    SwitchToCurrent,
    FolderHandler(bool),
    Unregister,
    UnregisterAndRestart,
    UnregisterRegistryOnly,
    Startup(bool),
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
            Self::SwitchToCurrent => Text::SwitchToCurrentVersion,
            Self::FolderHandler(true) => Text::EnableVirtualFolders,
            Self::FolderHandler(false) => Text::DisableVirtualFolders,
            Self::Unregister | Self::UnregisterAndRestart | Self::UnregisterRegistryOnly => {
                Text::UnregisterHook
            }
            Self::Startup(_) => Text::StartupTitle,
            Self::Restart => Text::RestartExplorer,
            Self::Refresh => Text::RefreshStatus,
            Self::Reset => Text::ResetConfig,
        }
    }

    fn run(
        self,
        sibling: Option<PathBuf>,
        install_dir: Option<PathBuf>,
    ) -> Result<Message, Message> {
        let error = |err: arem_win::WinError| Message::from(err.to_string());
        match self {
            Self::Classic(enabled) => arem_win::set_win11_classic_menu(enabled).map_err(error)?,
            Self::ReleaseClassic => {
                arem_win::registry::discard_stale_classic_backup().map_err(error)?
            }
            Self::Register => {
                arem_win::register_hook_dll(&sibling.ok_or(Text::MissingHookDll)?).map_err(error)?
            }
            Self::SwitchToCurrent => {
                arem_win::register_hook_dll(&sibling.ok_or(Text::MissingHookDll)?)
                    .map_err(error)?;
                return Ok(Text::SwitchDllReminder.into());
            }
            Self::FolderHandler(enabled) => {
                arem_win::registry::set_folder_handler(enabled).map_err(error)?
            }
            Self::Unregister => return Ok(Text::OperationComplete.into()),
            Self::UnregisterRegistryOnly => {
                arem_win::unregister_hook_dll().map_err(error)?;
                return Ok(Text::UnregisterRegistryOnlyDone.into());
            }
            Self::UnregisterAndRestart => return unregister_and_restart(sibling),
            Self::Startup(enabled) => {
                let dir = install_dir.ok_or_else(current_dir_unavailable)?;
                arem_win::set_startup_enabled(&dir, enabled).map_err(error)?;
            }
            Self::Restart => arem_win::restart_explorer().map_err(error)?,
            Self::Refresh | Self::Reset => {}
        }
        Ok(Text::OperationComplete.into())
    }
}

fn is_low_integrity_cached() -> bool {
    static LOW_INTEGRITY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LOW_INTEGRITY.get_or_init(arem_win::is_low_integrity_process)
}

fn current_dir_unavailable() -> Message {
    Message::bilingual(|locale| match locale {
        UiLocale::ZhCn => "无法确定当前安装目录。".to_owned(),
        UiLocale::EnUs => "Could not determine the current installation folder.".to_owned(),
    })
}

fn unregister_and_restart(sibling: Option<PathBuf>) -> Result<Message, Message> {
    let previous = arem_win::query_hook_status().dll_path.map(PathBuf::from);
    let mut errors = Vec::new();
    if let Err(err) = arem_win::unregister_hook_dll() {
        errors.push(err.to_string());
    }
    if let Err(err) = arem_win::remove_arem_startup() {
        errors.push(err.to_string());
    }
    if let Err(err) = arem_win::restart_explorer() {
        errors.push(err.to_string());
    }
    std::thread::sleep(Duration::from_millis(300));
    let mut paths: Vec<PathBuf> = Vec::new();
    for path in previous.into_iter().chain(sibling) {
        if !paths
            .iter()
            .any(|existing| arem_win::same_windows_path(existing, &path))
        {
            paths.push(path);
        }
    }
    let results: Vec<(PathBuf, Vec<String>)> = paths
        .into_iter()
        .map(|path| {
            let lockers = arem_win::find_locking_processes(&path);
            (path, lockers)
        })
        .collect();
    if errors.is_empty() {
        if results.is_empty() {
            return Ok(Text::OperationComplete.into());
        }
        return Ok(Message::bilingual(|locale| {
            lock_status_text(locale, &results)
        }));
    }
    Err(Message::bilingual(|locale| {
        let mut parts = Vec::new();
        let heading = match locale {
            UiLocale::ZhCn => "清理步骤未全部完成：",
            UiLocale::EnUs => "Cleanup steps did not all complete:",
        };
        parts.push(format!("{heading}\n{}", errors.join("\n")));
        if !results.is_empty() {
            parts.push(lock_status_text(locale, &results));
        }
        parts.join("\n")
    }))
}

fn lock_status_text(locale: UiLocale, results: &[(PathBuf, Vec<String>)]) -> String {
    results
        .iter()
        .map(|(path, lockers)| {
            if lockers.is_empty() {
                match locale {
                    UiLocale::ZhCn => {
                        format!("{} 已解锁，可安全删除或更新。", path.display())
                    }
                    UiLocale::EnUs => {
                        format!(
                            "{} is unlocked and safe to delete or update.",
                            path.display()
                        )
                    }
                }
            } else {
                match locale {
                    UiLocale::ZhCn => {
                        format!(
                            "{} 仍被以下进程占用：{}",
                            path.display(),
                            lockers.join(", ")
                        )
                    }
                    UiLocale::EnUs => {
                        format!(
                            "{} is still locked by: {}",
                            path.display(),
                            lockers.join(", ")
                        )
                    }
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn health_tile(
    icon: IconName,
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
        .p(px(12.))
        .rounded(px(10.))
        .bg(palette.surface_subtle)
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
                    Icon::new(icon)
                        .size(px(14.))
                        .text_color(palette.muted)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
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
        let tr = |cn: &'static str, en: &'static str| {
            if locale == UiLocale::ZhCn { cn } else { en }
        };
        let sub_tabs = sub_tab_bar(
            "system-sub-tabs",
            &[
                (SystemSubTab::Integration, tr("集成与渲染", "Integration")),
                (
                    SystemSubTab::Behavior,
                    tr("快捷键与加速", "Behavior & Speed"),
                ),
                (SystemSubTab::Config, tr("配置与迁移", "Config & Migration")),
            ],
            self.system_sub_tab,
            |studio, next, _, cx| {
                studio.system_sub_tab = next;
                studio.editor_scroll.set_offset(point(px(0.), px(0.)));
                if next == SystemSubTab::Behavior && studio.system.show_diagnostics {
                    studio.refresh_remote_timings(cx);
                }
                cx.notify();
            },
            cx,
        );
        let data = self.state.read(cx);
        let escape = data.draft.core.behavior.escape_key;
        let taskbar_mode = data.draft.core.behavior.taskbar_menu;
        let taskbar_modifier_groups = data.draft.core.behavior.taskbar_modifier_groups;
        let file_predicates = data.draft.core.behavior.file_predicates;
        let menu_renderer = data.draft.core.behavior.native_renderer;
        let can_undo = data.history.can_step(true);
        let can_redo = data.history.can_step(false);
        let draft_changes = data.draft.changes(&data.applied, locale);
        let snapshot = self.system.snapshot.as_ref();
        let ipc = data.pipe.is_some() || snapshot.is_some_and(SystemSnapshot::resident_online);
        let tray = data.tray.is_some() || snapshot.is_some_and(SystemSnapshot::resident_online);
        let excluded_count = data.draft.core.behavior.excluded_processes.len()
            + data.draft.core.behavior.excluded_window_classes.len();
        let total_modules = data.draft.imports.len();
        let enabled_modules = data.draft.imports.iter().filter(|m| m.enabled).count();
        let hook = snapshot.map(|snapshot| &snapshot.hook);
        let dll_mismatch = snapshot.is_some_and(|snapshot| snapshot.dll_mismatch);
        let startup = snapshot.map(|snapshot| &snapshot.startup);
        let startup_dir = snapshot.and_then(|snapshot| snapshot.install_dir.clone());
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
        let com_label = if dll_mismatch {
            Text::ComMismatch
        } else if com {
            Text::Registered
        } else {
            Text::Unregistered
        };
        let com_tone = if com && !dll_mismatch && hook.is_some_and(|h| h.dll_exists_on_disk) {
            StatusTone::Success
        } else {
            StatusTone::Warning
        };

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
                        IconName::Plug,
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
                        IconName::Monitor,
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
                        IconName::FileText,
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
                        sibling.clone(),
                        cx,
                    ))
                    .child(health_tile(
                        IconName::Shield,
                        t(Text::ComRegistration),
                        t(com_label),
                        com_tone,
                        registered_dll,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(health_tile(
                        IconName::Layers,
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
                        IconName::AppWindow,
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
                    health_grid = health_grid.child(inline_callout(
                        "shared-handlers",
                        StatusTone::Warning,
                        message,
                        None,
                        cx,
                    ));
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

        if let Some(version) = snapshot.and_then(|snapshot| match &snapshot.resident {
            ResidentProbe::RemoteOnline { version, .. } => Some(version.as_str()),
            ResidentProbe::Local | ResidentProbe::Offline => None,
        }) && version != env!("CARGO_PKG_VERSION")
        {
            health_grid = health_grid.child(inline_callout(
                "resident-version-mismatch",
                StatusTone::Warning,
                arem_runtime::message::resident_version_mismatch(
                    locale,
                    version,
                    env!("CARGO_PKG_VERSION"),
                ),
                None,
                cx,
            ));
        }

        if dll_mismatch
            && let (Some(registered), Some(current)) = (
                hook.and_then(|hook| hook.dll_path.as_deref()),
                sibling.as_deref(),
            )
        {
            let message = match locale {
                UiLocale::ZhCn => format!(
                    "当前注册的 DLL 指向旧版或其他目录：{registered}\n当前目录的 DLL：{current}"
                ),
                UiLocale::EnUs => format!(
                    "Registered DLL points to an older version or another folder: {registered}\nCurrent DLL: {current}"
                ),
            };
            let switch_button = Button::new("switch-version")
                .small()
                .secondary()
                .label(t(Text::SwitchToCurrentVersion))
                .disabled(busy || !sibling_exists)
                .on_click(cx.listener(|studio, _, _, cx| {
                    studio.run_integration(IntegrationAction::SwitchToCurrent, cx)
                }));
            health_grid = health_grid.child(inline_callout(
                "dll-path-mismatch",
                StatusTone::Warning,
                message,
                Some(switch_button.into_any_element()),
                cx,
            ));
        }

        if is_low_integrity_cached() {
            let message = match locale {
                UiLocale::ZhCn => {
                    "当前 Studio 进程处于 Windows 低完整性级别 (Low Integrity Level)，系统会拒绝写入 %APPDATA%\\Arem 配置与注册表。请使用独立目标目录（如 scripts/dev-studio.ps1 或设置 CARGO_TARGET_DIR）构建运行，或清除可执行文件的 Low 完整性标签。"
                }
                UiLocale::EnUs => {
                    "Studio is running at Windows Low Integrity Level, which blocks writing %APPDATA%\\Arem and HKCU registry keys. Build/run via an external CARGO_TARGET_DIR (e.g. scripts/dev-studio.ps1) or clear the executable's Low integrity label."
                }
            };
            health_grid = health_grid.child(inline_callout(
                "low-integrity-warning",
                StatusTone::Warning,
                message,
                None,
                cx,
            ));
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

        let refresh_btn = Button::new("refresh-system")
            .small()
            .compact()
            .ghost()
            .icon(IconName::RefreshCw)
            .tooltip(t(Text::RefreshStatus))
            .disabled(busy)
            .on_click(cx.listener(|studio, _, _, cx| {
                studio.run_integration(IntegrationAction::Refresh, cx)
            }));

        let actions_block = div()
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
                            "unregister-hook",
                            IntegrationAction::Unregister,
                            busy || hook.is_none(),
                            true,
                            locale,
                            cx,
                        )
                        .ghost(),
                    ),
            )
            .child(note(t(Text::RegistrationHint), cx))
            .child(note(t(Text::HookUpdateHint), cx));

        let startup_row = startup_setting_row(startup, startup_dir, busy, locale, cx);

        let integration = setting_group_with_header(
            t(Text::ExplorerIntegration),
            Some(t(Text::IntegrationStatusDesc).into()),
            refresh_btn,
            vec![
                setting_block(health_grid).into_any_element(),
                setting_block(actions_block).into_any_element(),
                startup_row.into_any_element(),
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
        let file_menu_section = self.file_menu_section(window, cx);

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

        let config_rows = vec![
            setting_row(
                t(Text::ConfigFile),
                Some(default_config_path().display().to_string().into()),
                config_actions,
                cx,
            )
            .into_any_element(),
        ];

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
                            state.notify(
                                NoticeLevel::Info,
                                Text::RestoreConfig,
                                Text::ReviewAndSave,
                                cx,
                            );
                        }),
                        Err(err) => AppState::report_notice(
                            &studio.state,
                            NoticeLevel::Error,
                            Text::RestoreConfig,
                            err,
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
                if studio.system.show_diagnostics {
                    studio.refresh_remote_timings(cx);
                }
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

        let import_disclosure = self.import_disclosure(window, cx);

        let updates = self.updates_card(cx);
        let body = match self.system_sub_tab {
            SystemSubTab::Integration => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.search_section(SearchTarget::SystemIntegration, integration))
                .child(self.search_section(SearchTarget::SystemRenderer, renderer_group))
                .child(self.search_section(SearchTarget::SystemUpdates, updates)),
            SystemSubTab::Behavior => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.search_section(SearchTarget::SystemTaskbar, taskbar_and_bypass))
                .child(self.search_section(SearchTarget::SystemFileMenu, file_menu_section))
                .child(
                    self.search_section(SearchTarget::SystemDiagnostics, diagnostics_disclosure),
                ),
            SystemSubTab::Config => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.search_section(SearchTarget::SystemConfig, config))
                .child(self.search_section(SearchTarget::SystemHistory, history))
                .child(self.search_section(SearchTarget::SystemModules, modules_disclosure))
                .child(self.search_section(SearchTarget::SystemImportToml, import_disclosure)),
        };
        let body_epoch =
            motion::change_epoch("system-sub-tab-enter", self.system_sub_tab, window, cx);
        let body = motion::enter_on_epoch(
            body,
            "system-sub-tab-body",
            body_epoch,
            motion::EnterFrom::Bottom,
        );
        div().flex().flex_col().gap_5().child(sub_tabs).child(body)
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
                                        Err(err) => AppState::report_notice(
                                            &view.state,
                                            NoticeLevel::Error,
                                            Text::Modules,
                                            err,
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
                    state.notify(NoticeLevel::Info, Text::Modules, Text::ReviewAndSave, cx);
                });
                true
            }
            Err(err) => {
                AppState::report_notice(&self.state, NoticeLevel::Error, Text::Modules, err, cx);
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
            old.sibling_exists != snapshot.sibling_exists
                || old.dll_mismatch != snapshot.dll_mismatch
                || old.startup != snapshot.startup
                || old.hook != snapshot.hook
                || old.resident != snapshot.resident
        });
        self.system.snapshot = Some(snapshot);
        if changed {
            cx.notify();
        }
        let local_pipe = self.state.read(cx).pipe.is_some();
        if self.system.show_diagnostics && !local_pipe {
            self.refresh_remote_timings(cx);
        }
    }

    pub(super) fn run_integration(&mut self, action: IntegrationAction, cx: &mut Context<Self>) {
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
                state.notify(
                    NoticeLevel::Info,
                    Text::DefaultsLoaded,
                    Text::SaveToApply,
                    cx,
                );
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
        let install_dir = self
            .system
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.install_dir.clone());
        let local_pipe = self.state.read(cx).pipe.is_some();
        let work = cx.background_executor().spawn(async move {
            let result = action.run(sibling, install_dir);
            (result, SystemSnapshot::read(local_pipe))
        });
        cx.spawn(async move |view, cx| {
            let (result, snapshot) = work.await;
            let _ = view.update(cx, |view, cx| {
                view.system.busy = false;
                view.accept_system_snapshot(snapshot, cx);
                match result {
                    Ok(message) => AppState::report_notice(
                        &view.state,
                        NoticeLevel::Success,
                        action.label(),
                        message,
                        cx,
                    ),
                    Err(err) => AppState::report_notice(
                        &view.state,
                        NoticeLevel::Error,
                        action.label(),
                        err,
                        cx,
                    ),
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
                cx.update(|cx| {
                    AppState::report_notice(
                        &state,
                        NoticeLevel::Error,
                        Text::OpenConfigDirFailed,
                        err,
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    pub(super) fn open_confirm_dialog(
        &self,
        action: IntegrationAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.locale(cx);
        let (message, ok_variant) = match action {
            IntegrationAction::Restart => (Text::RestartHint, ButtonVariant::Danger),
            IntegrationAction::FolderHandler(true) => {
                (Text::VirtualFolderHint, ButtonVariant::Primary)
            }
            IntegrationAction::Reset => (Text::ResetHint, ButtonVariant::Danger),
            _ => return,
        };
        let studio = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let palette = StudioPalette::new(cx);
            let studio = studio.clone();
            alert
                .centered()
                .confirm()
                .keyboard(true)
                .icon(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(18.))
                        .text_color(palette.warning),
                )
                .title(action.label().get(locale))
                .description(message.get(locale))
                .ok_text(Text::Confirm.get(locale))
                .cancel_text(Text::Cancel.get(locale))
                .ok_variant(ok_variant)
                .on_ok(move |_, _, cx| {
                    let _ = studio.update(cx, |studio, cx| {
                        studio.run_integration(action, cx);
                    });
                    true
                })
        });
    }

    fn open_unregister_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale(cx);
        let studio = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let palette = StudioPalette::new(cx);
            let registry_only_studio = studio.clone();
            let restart_studio = studio.clone();
            dialog
                .centered()
                .width(px(500.))
                .keyboard(true)
                .overlay_closable(true)
                .close_button(true)
                .title(Text::UnregisterHook.get(locale))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.text)
                                .child(Text::UnregisterCleanupHint.get(locale)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(Text::UnregisterRegistryOnlyHint.get(locale)),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .w_full()
                        .flex_wrap()
                        .justify_end()
                        .child(
                            Button::new("cancel-unregister")
                                .small()
                                .with_variant(ButtonVariant::Ghost)
                                .label(Text::Cancel.get(locale))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("unregister-registry-only")
                                .small()
                                .with_variant(ButtonVariant::Secondary)
                                .label(Text::UnregisterRegistryOnly.get(locale))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = registry_only_studio.update(cx, |studio, cx| {
                                        studio.run_integration(
                                            IntegrationAction::UnregisterRegistryOnly,
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new("unregister-and-restart")
                                .small()
                                .with_variant(ButtonVariant::Danger)
                                .label(Text::UnregisterAndRestartExplorer.get(locale))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = restart_studio.update(cx, |studio, cx| {
                                        studio.run_integration(
                                            IntegrationAction::UnregisterAndRestart,
                                            cx,
                                        );
                                    });
                                }),
                        ),
                )
        });
    }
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
        .on_click(cx.listener(move |studio, _, window, cx| {
            if confirm {
                if matches!(action, IntegrationAction::Unregister) {
                    studio.open_unregister_dialog(window, cx);
                } else {
                    studio.open_confirm_dialog(action, window, cx);
                }
            } else {
                studio.run_integration(action, cx);
            }
        }))
}

fn startup_setting_row(
    startup: Option<&StartupStatus>,
    install_dir: Option<PathBuf>,
    busy: bool,
    locale: UiLocale,
    cx: &Context<StudioView>,
) -> Div {
    let t = |text: Text| text.get(locale);
    let palette = StudioPalette::new(cx);
    let (label, tone, detail, enabled, external, needs_migrate) = match startup {
        Some(StartupStatus::Disabled) => (
            Text::StartupDisabled,
            StatusTone::Muted,
            t(Text::StartupHint).to_owned(),
            false,
            false,
            false,
        ),
        Some(StartupStatus::EnabledCurrent(command)) => (
            Text::StartupEnabled,
            StatusTone::Success,
            command.clone(),
            true,
            false,
            false,
        ),
        Some(StartupStatus::LegacySameDir(command)) => (
            Text::StartupLegacy,
            StatusTone::Warning,
            command.clone(),
            true,
            false,
            true,
        ),
        Some(StartupStatus::OtherInstall(command)) => (
            Text::StartupOther,
            StatusTone::Warning,
            command.clone(),
            true,
            false,
            true,
        ),
        Some(StartupStatus::External(command)) => (
            Text::StartupExternal,
            StatusTone::Warning,
            format!(
                "{command} · {}",
                match locale {
                    UiLocale::ZhCn => "不会被覆盖或删除",
                    UiLocale::EnUs => "left untouched",
                }
            ),
            false,
            true,
            false,
        ),
        None => (
            Text::Checking,
            StatusTone::Muted,
            t(Text::StartupHint).to_owned(),
            false,
            true,
            false,
        ),
    };
    let mut control = div()
        .flex()
        .items_center()
        .gap_2()
        .child(status_badge(t(label), tone, cx))
        .child(
            Switch::new("startup-enabled")
                .small()
                .checked(enabled)
                .color(palette.accent)
                .accessibility_label(t(Text::StartupTitle))
                .disabled(busy || external || install_dir.is_none())
                .on_change(cx.listener(|studio, enabled: &bool, _, cx| {
                    studio.run_integration(IntegrationAction::Startup(*enabled), cx);
                })),
        );
    if needs_migrate {
        control = control.child(
            Button::new("startup-migrate")
                .small()
                .secondary()
                .label(t(Text::StartupMigrate))
                .disabled(busy || install_dir.is_none())
                .on_click(cx.listener(|studio, _, _, cx| {
                    studio.run_integration(IntegrationAction::Startup(true), cx);
                })),
        );
    }
    setting_row(t(Text::StartupTitle), Some(detail.into()), control, cx)
}

#[cfg(test)]
mod tests;
