use std::collections::BTreeMap;
use std::path::Path;

use arem_core::{
    BuiltinCommand, EscapeKey, MatchCondition, MenuItemRule, MenuPosition, MenuScene, RuleKind,
    SelectionMode, ShellKind, eval::preview_condition, join_args_line, split_args_line,
};

use super::*;
use crate::icon_cache::{ExecutableIcon, automatic_icon, executable_icon, menu_icon};
use crate::theme::semantic_icon;

mod create;
mod file_tools;
mod locations;

const POSITIONS: [(MenuPosition, Text); 3] = [
    (MenuPosition::Top, Text::Top),
    (MenuPosition::Middle, Text::Middle),
    (MenuPosition::Bottom, Text::Bottom),
];
const SELECTIONS: [(SelectionMode, Text); 4] = [
    (SelectionMode::Any, Text::AnySelection),
    (SelectionMode::Single, Text::SingleSelection),
    (SelectionMode::Multiple, Text::MultipleSelection),
    (SelectionMode::SameExtension, Text::SameExtension),
];
const SHELLS: [(ShellKind, &str); 3] = [
    (ShellKind::PowerShell, "PowerShell"),
    (ShellKind::Cmd, "CMD"),
    (ShellKind::WindowsTerminal, "Windows Terminal"),
];
const BUILTINS: [BuiltinCommand; 27] = [
    BuiltinCommand::ToggleDesktop,
    BuiltinCommand::MinimizeAll,
    BuiltinCommand::UndoMinimizeAll,
    BuiltinCommand::CascadeWindows,
    BuiltinCommand::ShowWindowsStacked,
    BuiltinCommand::ShowWindowsSideBySide,
    BuiltinCommand::OpenStudio,
    BuiltinCommand::ReloadConfig,
    BuiltinCommand::CopyPaths,
    BuiltinCommand::CopyPosixPaths,
    BuiltinCommand::CopyFileNames,
    BuiltinCommand::ChangeExtension,
    BuiltinCommand::AddFilePrefix,
    BuiltinCommand::AddFileSuffix,
    BuiltinCommand::ReplaceFileText,
    BuiltinCommand::NumberFiles,
    BuiltinCommand::CopyToFolder,
    BuiltinCommand::MoveToFolder,
    BuiltinCommand::OpenShortcutLocation,
    BuiltinCommand::FileSha256,
    BuiltinCommand::SelectAll,
    BuiltinCommand::SelectNone,
    BuiltinCommand::InvertSelection,
    BuiltinCommand::OpenConfigDir,
    BuiltinCommand::ToggleHiddenFiles,
    BuiltinCommand::ToggleFileExtensions,
    BuiltinCommand::RestartExplorer,
];
const VARIABLES: [(&str, Text); 6] = [
    ("@sel.path", Text::SelectedPathTip),
    ("@sel.dir", Text::SelectedDirTip),
    ("@sel.name", Text::SelectedNameTip),
    ("@sel.ext", Text::SelectedExtTip),
    ("@sel.posix", Text::SelectedPosixTip),
    ("@sel.paths", Text::SelectedPathsTip),
];
const COPY_VARIABLES: [(&str, Text); 10] = [
    ("@sel.paths_lines", Text::PathLines),
    ("@sel.names_lines", Text::NameLines),
    ("@sel.stems_lines", Text::StemLines),
    ("@sel.posix_lines", Text::PosixLines),
    ("@sel.parent", Text::ParentTip),
    ("@sel.dirs_lines", Text::DirsTip),
    ("@sel.exts_lines", Text::ExtsTip),
    ("@sel.uri", Text::UriTip),
    ("@sel.uris_lines", Text::UrisTip),
    ("@sel.markdown_lines", Text::MarkdownTip),
];
const ICONS: [(&str, Text); 18] = [
    ("terminal", Text::TerminalIcon),
    ("code", Text::CodeIcon),
    ("copy", Text::Copy),
    ("folder", Text::Folder),
    ("file", Text::File),
    ("trash", Text::TrashIcon),
    ("shield", Text::ShieldIcon),
    ("settings", Text::SettingsIcon),
    ("link", Text::LinkIcon),
    ("search", Text::SearchIcon),
    ("wrench", Text::WrenchIcon),
    ("globe", Text::GlobeIcon),
    ("git", Text::GitIcon),
    ("archive", Text::ArchiveIcon),
    ("star", Text::StarIcon),
    ("info", Text::InfoIcon),
    ("play", Text::PlayIcon),
    ("edit", Text::EditIcon),
];

fn rule_label(kind: RuleKind) -> Text {
    match kind {
        RuleKind::Item => Text::Item,
        RuleKind::SubMenu => Text::Submenu,
        RuleKind::Separator => Text::Separator,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionKind {
    BrowseFolder,
    CreateFile,
    CreateFolder,
    Launch,
    Shell,
    Copy,
    Url,
    Builtin,
}

impl ActionKind {
    const OPTIONS: [(Option<Self>, Text); 8] = [
        (Some(Self::BrowseFolder), Text::FolderMenu),
        (Some(Self::Launch), Text::Launch),
        (Some(Self::Shell), Text::ShellCommand),
        (Some(Self::Copy), Text::CopyToClipboard),
        (Some(Self::Url), Text::OpenUrl),
        (Some(Self::Builtin), Text::BuiltinCommand),
        (Some(Self::CreateFile), Text::CreateFile),
        (Some(Self::CreateFolder), Text::CreateFolder),
    ];

    fn of(action: &ItemAction) -> Self {
        match action {
            ItemAction::BrowseFolder { .. } => Self::BrowseFolder,
            ItemAction::CreateFile { .. } => Self::CreateFile,
            ItemAction::CreateFolder { .. } => Self::CreateFolder,
            ItemAction::Launch { .. } => Self::Launch,
            ItemAction::ShellCommand { .. } => Self::Shell,
            ItemAction::CopyText { .. } => Self::Copy,
            ItemAction::OpenUrl { .. } => Self::Url,
            ItemAction::Builtin { .. } => Self::Builtin,
        }
    }

    fn empty(self) -> ItemAction {
        match self {
            Self::BrowseFolder => ItemAction::BrowseFolder {
                path: String::new(),
            },
            Self::CreateFile => ItemAction::CreateFile {
                name: "{date}-{time}.txt".into(),
                content: String::new(),
            },
            Self::CreateFolder => ItemAction::CreateFolder {
                name: "{date}".into(),
            },
            Self::Launch => launch("", &[]),
            Self::Shell => ItemAction::ShellCommand {
                script: String::new(),
                shell: ShellKind::PowerShell,
                keep_open: false,
                admin: false,
            },
            Self::Copy => ItemAction::CopyText {
                template: "@sel.path".into(),
            },
            Self::Url => ItemAction::OpenUrl { url: String::new() },
            Self::Builtin => ItemAction::Builtin {
                command: BuiltinCommand::CopyPaths,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuickTemplate {
    FolderMenu,
    FileTools,
    InstalledTools,
    CopyTools,
    Places,
    SystemLocations,
    Create,
    OpenWith,
    Terminal,
    Script,
    CopyPath,
    Jump,
    Search,
    Submenu,
    Separator,
}

impl QuickTemplate {
    const ALL: [Self; 15] = [
        Self::OpenWith,
        Self::InstalledTools,
        Self::Terminal,
        Self::Script,
        Self::CopyPath,
        Self::Jump,
        Self::Search,
        Self::Create,
        Self::FileTools,
        Self::CopyTools,
        Self::Places,
        Self::SystemLocations,
        Self::FolderMenu,
        Self::Submenu,
        Self::Separator,
    ];

    fn label_and_icon(self, locale: UiLocale) -> (&'static str, IconName) {
        match self {
            Self::OpenWith => (Text::OpenWithApp.get(locale), IconName::FolderOpen),
            Self::Terminal => (Text::TerminalHere.get(locale), IconName::Terminal),
            Self::Script => (Text::RunScript.get(locale), IconName::Code),
            Self::CopyPath => (Text::CopyPath.get(locale), IconName::Copy),
            Self::Jump => (Text::JumpToFolder.get(locale), IconName::Folder),
            Self::Search => (Text::WebSearch.get(locale), IconName::Search),
            Self::Create => (Text::QuickCreate.get(locale), IconName::Plus),
            Self::FileTools => (Text::FileTools.get(locale), IconName::Folder),
            Self::InstalledTools => (Text::InstalledTools.get(locale), IconName::Search),
            Self::CopyTools => (Text::CopyTools.get(locale), IconName::Copy),
            Self::Places => (Text::Places.get(locale), IconName::FolderOpen),
            Self::SystemLocations => (
                if locale == UiLocale::ZhCn {
                    "系统常用位置"
                } else {
                    "System Locations"
                },
                IconName::FolderOpen,
            ),
            Self::FolderMenu => (Text::FolderMenu.get(locale), IconName::Folder),
            Self::Submenu => (Text::Submenu.get(locale), IconName::ListTree),
            Self::Separator => (Text::Separator.get(locale), IconName::Minus),
        }
    }

    fn rule(self, locale: UiLocale) -> MenuItemRule {
        use TargetKind::{Any, Directory, File};

        let title = self.label_and_icon(locale).0;
        let (icon, targets, action) = match self {
            Self::Create => return create::preset(locale),
            Self::FileTools => return file_tools::preset(locale),
            Self::InstalledTools => return file_tools::installed(locale),
            Self::CopyTools => return locations::copy_tools(locale),
            Self::Places => return locations::places(locale),
            Self::SystemLocations => return locations::system_locations(locale),
            Self::FolderMenu => ("folder", vec![Any], ActionKind::BrowseFolder.empty()),
            Self::OpenWith => ("auto", vec![File], launch("", &["@sel.path"])),
            Self::Terminal => ("auto", vec![Any], launch("wt.exe", &["-d", "@sel.dir"])),
            Self::Script => (
                "code",
                vec![Any],
                ItemAction::ShellCommand {
                    script: "Get-Location".into(),
                    shell: ShellKind::PowerShell,
                    keep_open: true,
                    admin: false,
                },
            ),
            Self::CopyPath => ("copy", vec![File, Directory], ActionKind::Copy.empty()),
            Self::Jump => ("auto", vec![Any], launch("explorer.exe", &["@sel.dir"])),
            Self::Search => (
                "search",
                vec![File, Directory],
                ItemAction::OpenUrl {
                    url: "https://www.google.com/search?q=@sel.name".into(),
                },
            ),
            Self::Submenu => return new_item(RuleKind::SubMenu, title, Some("folder"), None),
            Self::Separator => return new_item(RuleKind::Separator, "", None, None),
        };
        let mut rule = new_item(RuleKind::Item, title, Some(icon), Some(action));
        rule.condition.targets = targets;
        rule
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetScope {
    All,
    Files,
    Folders,
    Background,
    Taskbar,
    Virtual,
    Custom,
}

impl TargetScope {
    const OPTIONS: [(Self, Text); 7] = [
        (Self::All, Text::AllTargets),
        (Self::Files, Text::OnlyFiles),
        (Self::Folders, Text::OnlyFolders),
        (Self::Background, Text::Background),
        (Self::Taskbar, Text::Taskbar),
        (Self::Virtual, Text::VirtualFolder),
        (Self::Custom, Text::Custom),
    ];

    fn from_targets(targets: &[TargetKind]) -> Self {
        match targets {
            [] | [TargetKind::Any] => Self::All,
            [TargetKind::File] => Self::Files,
            [TargetKind::Directory] => Self::Folders,
            [TargetKind::Background] => Self::Background,
            [TargetKind::Taskbar] => Self::Taskbar,
            [TargetKind::Virtual] => Self::Virtual,
            _ => Self::Custom,
        }
    }

    fn targets(self) -> Option<Vec<TargetKind>> {
        Some(match self {
            Self::All => Vec::new(),
            Self::Files => vec![TargetKind::File],
            Self::Folders => vec![TargetKind::Directory],
            Self::Background => vec![TargetKind::Background],
            Self::Taskbar => vec![TargetKind::Taskbar],
            Self::Virtual => vec![TargetKind::Virtual],
            Self::Custom => return None,
        })
    }
}

impl StudioView {
    pub(super) fn items_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let root = &self.state.read(cx).draft.core.items;
        let level = self.item_level.clone();
        let mut parents = Vec::new();
        let mut entries = root.as_slice();
        for &index in &level {
            let Some(parent) = entries.get(index) else {
                break;
            };
            parents.push(parent.title.clone());
            entries = &parent.children;
        }
        let entries = entries.to_vec();
        let active = self
            .selected_item
            .and_then(|index| entries.get(index))
            .cloned();
        let subtitle = active
            .as_ref()
            .and_then(|rule| self.state.read(cx).draft.subtitles.get(&rule.id))
            .cloned()
            .unwrap_or_default();
        let selected = self.selected_item.filter(|index| *index < entries.len());
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .when(!level.is_empty(), |bar| {
                bar.child(
                    Button::new("item-parent")
                        .small()
                        .ghost()
                        .icon(IconName::ChevronLeft)
                        .label(t(Text::UpOneLevel))
                        .on_click(cx.listener(|studio, _, _, cx| {
                            studio.selected_item = studio.item_level.pop();
                            studio.child_list_scroll.scroll_to_item(0);
                            studio.clear_fields();
                            studio.item_advanced = false;
                            if let Some(index) = studio.selected_item {
                                studio.item_list_scroll.scroll_to_item(index);
                            }
                            studio.editor_scroll.set_offset(point(px(0.), px(0.)));
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("add-rule")
                    .small()
                    .secondary()
                    .icon(IconName::Plus)
                    .label(t(Text::AddItem))
                    .on_click(cx.listener(|studio, _, _, cx| {
                        studio.add_item(&studio.item_level.clone(), RuleKind::Item, cx);
                    })),
            )
            .child(
                Button::new("duplicate-rule")
                    .small()
                    .ghost()
                    .icon(IconName::Copy)
                    .label(t(Text::Duplicate))
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        if let Some(index) = selected {
                            studio.duplicate_selected(index, cx);
                        }
                    })),
            )
            .child(
                Button::new("delete-rule")
                    .small()
                    .ghost()
                    .icon(IconName::Trash)
                    .label(t(Text::Delete))
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        if let Some(index) = selected {
                            studio.remove_item(&studio.item_level.clone(), index, cx);
                        }
                    })),
            );
        let list = setting_group_with_header(
            if parents.is_empty() {
                t(Text::MenuStructure).to_owned()
            } else {
                parents.join("  ›  ")
            },
            None,
            controls,
            vec![
                self.rule_list(&level, &entries, selected, false, cx)
                    .into_any_element(),
            ],
            cx,
        );
        let mut content = div()
            .flex()
            .flex_col()
            .gap_5()
            .when(level.is_empty(), |content| {
                content.child(self.search_section(SearchTarget::ItemsScene, self.menu_scene(cx)))
            })
            .child(self.search_section(SearchTarget::ItemsTemplates, self.quick_templates(cx)))
            .child(self.search_section(SearchTarget::ItemsStructure, list));
        if let Some(rule) = active {
            content = content.child(self.item_detail(&rule, subtitle, window, cx));
        }
        content
    }

    fn menu_scene(&self, cx: &Context<Self>) -> Div {
        let behavior = &self.state.read(cx).draft.core.behavior;
        let label = |zh: &'static str, en: &'static str| match behavior.locale {
            UiLocale::ZhCn => zh,
            UiLocale::EnUs => en,
        };
        let modes = [
            (MenuScene::Off, label("关闭", "Off")),
            (MenuScene::Auto, label("自动", "Auto")),
            (MenuScene::Development, label("开发", "Development")),
            (MenuScene::Daily, label("日常", "Daily")),
            (MenuScene::Minimal, label("极简", "Minimal")),
        ];
        let description = match behavior.menu_scene {
            MenuScene::Off => "",
            MenuScene::Auto => label(
                "选中常见源文件时使用开发场景，其余使用日常场景。",
                "Use Development for source files and Daily otherwise.",
            ),
            MenuScene::Development => label(
                "优先显示终端、编辑器和路径复制工具。",
                "Keep terminals, code editors and path tools in view.",
            ),
            MenuScene::Daily => label(
                "将开发工具和系统设置收进「更多命令」。",
                "Find developer tools and system settings under More commands.",
            ),
            MenuScene::Minimal => label(
                "保留常用操作和原生子菜单，其余收进「更多命令」。",
                "Keep common actions and native submenus in view. Find the rest under More commands.",
            ),
        };
        let shift = if behavior.escape_key == EscapeKey::Shift {
            label(
                "Shift 已设为原生菜单快捷键。",
                "Shift is assigned to the native Windows menu.",
            )
        } else {
            label(
                "按住 Shift 右键可查看完整菜单。",
                "Shift + right-click for the full menu.",
            )
        };
        let control = segmented_control(
            "menu-scene",
            &modes,
            behavior.menu_scene,
            |studio, scene, _, cx| {
                studio.edit(cx, |settings| settings.core.behavior.menu_scene = scene);
            },
            cx,
        );
        setting_group(
            Text::MenuScene.get(behavior.locale),
            None,
            vec![
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(control)
                        .when(behavior.menu_scene != MenuScene::Off, |block| {
                            block.child(note(format!("{description} {shift}"), cx))
                        }),
                )
                .into_any_element(),
            ],
            cx,
        )
    }

    fn quick_templates(&self, cx: &Context<Self>) -> Div {
        let locale = self.locale(cx);
        let open = self.quick_templates_open;
        let body = if open {
            Some(
                setting_block(
                    div().flex().flex_wrap().gap(px(6.)).children(
                        QuickTemplate::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(index, template)| {
                                let (label, icon) = template.label_and_icon(locale);
                                Button::new(("quick-template", index))
                                    .small()
                                    .secondary()
                                    .icon(icon)
                                    .label(label)
                                    .disabled(
                                        matches!(
                                            template,
                                            QuickTemplate::OpenWith | QuickTemplate::FolderMenu
                                        ) && self.item_browsing,
                                    )
                                    .on_click(cx.listener(move |studio, _, window, cx| {
                                        if matches!(template, QuickTemplate::FolderMenu) {
                                            studio.add_folder_menu(window, cx);
                                            return;
                                        }
                                        let rule = template.rule(studio.locale(cx));
                                        if template == QuickTemplate::InstalledTools
                                            && rule.children.is_empty()
                                        {
                                            AppState::report(
                                                &studio.state,
                                                Text::InstalledTools,
                                                Text::NoTools.get(studio.locale(cx)).to_owned(),
                                                false,
                                                cx,
                                            );
                                            return;
                                        }
                                        if studio.insert_item(&studio.item_level.clone(), rule, cx)
                                        {
                                            match template {
                                                QuickTemplate::OpenWith => studio.browse_item(
                                                    BrowseTarget::Program,
                                                    window,
                                                    cx,
                                                ),
                                                QuickTemplate::Create => studio
                                                    .select_preview_context(
                                                        PreviewContext::Background,
                                                        window,
                                                        cx,
                                                    ),
                                                QuickTemplate::FileTools => studio
                                                    .select_preview_context(
                                                        PreviewContext::Multiple,
                                                        window,
                                                        cx,
                                                    ),
                                                _ => {}
                                            }
                                        }
                                    }))
                            }),
                    ),
                )
                .into_any_element(),
            )
        } else {
            None
        };
        disclosure_group(
            "toggle-quick-templates",
            Text::QuickTemplates.get(locale),
            Some(Text::QuickTemplatesDesc.get(locale).into()),
            Some(QuickTemplate::ALL.len().to_string().into()),
            |studio, _, _, cx| {
                studio.quick_templates_open = !studio.quick_templates_open;
                cx.notify();
            },
            body,
            cx,
        )
    }

    fn rule_list(
        &self,
        level: &[usize],
        items: &[MenuItemRule],
        selected: Option<usize>,
        inline: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let mut rows = div().flex().flex_col();
        for (index, rule) in items.iter().enumerate() {
            let kind = rule_label(rule.kind).get(locale);
            let title: SharedString = if rule.kind == RuleKind::Separator {
                kind.into()
            } else if rule.title.trim().is_empty() {
                Text::Untitled.get(locale).into()
            } else {
                rule.title.clone().into()
            };
            let icon = match rule.kind {
                RuleKind::Separator => IconName::Minus,
                RuleKind::SubMenu if rule.icon.is_none() => IconName::Folder,
                _ => semantic_icon(rule.icon.as_deref()),
            };
            let active = selected == Some(index);
            let select_path = level.to_vec();
            let enable_path = level.to_vec();
            let select = div()
                .id(("select-menu-item", index))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .on_click(cx.listener(move |studio, _, _, cx| {
                    studio.select_item(&select_path, index, inline, cx)
                }))
                .child(
                    div()
                        .w(px(3.))
                        .h(px(18.))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(if active {
                            palette.accent
                        } else {
                            gpui_kit::transparent_black()
                        }),
                )
                .child(
                    div()
                        .size(px(26.))
                        .rounded(px(6.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if active {
                            palette.accent_soft
                        } else {
                            palette.surface_subtle
                        })
                        .child(Icon::new(icon).size(px(14.)).text_color(if active {
                            palette.accent
                        } else {
                            palette.muted
                        })),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_medium()
                        .text_color(if rule.enabled {
                            palette.text
                        } else {
                            palette.muted
                        })
                        .child(title),
                )
                .child(count_pill(kind, active, cx));
            let mut row = div()
                .flex()
                .items_center()
                .h(px(40.))
                .flex_shrink_0()
                .when(index > 0, |row| {
                    row.border_t_1().border_color(palette.divider)
                })
                .gap_1()
                .pl(px(8.))
                .pr(px(12.))
                .bg(if active {
                    palette.accent_soft.opacity(0.6)
                } else {
                    gpui_kit::transparent_black()
                })
                .hover(move |s| {
                    if active {
                        s
                    } else {
                        s.bg(palette.hover.opacity(0.5))
                    }
                })
                .child(select)
                .child(
                    Switch::new(("enable-rule", index))
                        .small()
                        .checked(rule.enabled)
                        .color(palette.accent)
                        .accessibility_label(Text::EnableItem.get(locale))
                        .on_change(cx.listener(move |studio, value: &bool, _, cx| {
                            studio.edit(cx, |settings| {
                                if let Some(rule) =
                                    list_at_mut(&mut settings.core.items, &enable_path)
                                        .and_then(|items| items.get_mut(index))
                                {
                                    rule.enabled = *value;
                                }
                            });
                        })),
                );
            for (delta, icon, label, disabled) in [
                (-1, IconName::ArrowUp, Text::MoveUp, index == 0),
                (
                    1,
                    IconName::ArrowDown,
                    Text::MoveDown,
                    index + 1 >= items.len(),
                ),
            ] {
                let path = level.to_vec();
                let id = if delta < 0 {
                    "raise-menu-item"
                } else {
                    "lower-menu-item"
                };
                row = row.child(
                    Button::new((id, index))
                        .small()
                        .compact()
                        .ghost()
                        .icon(icon)
                        .tooltip(label.get(locale))
                        .disabled(disabled)
                        .on_click(cx.listener(move |studio, _, _, cx| {
                            studio.reorder_item(&path, index, delta, cx)
                        })),
                );
            }
            if inline {
                let path = level.to_vec();
                row = row.child(
                    Button::new(("remove-child", index))
                        .small()
                        .compact()
                        .ghost()
                        .icon(IconName::Trash)
                        .tooltip(Text::RemoveChild.get(locale))
                        .on_click(cx.listener(move |studio, _, _, cx| {
                            studio.remove_item(&path, index, cx)
                        })),
                );
            }
            rows = rows.child(row);
        }
        if items.is_empty() {
            rows = rows.child(setting_block(note(Text::EmptyLevel.get(locale), cx)));
        }
        if inline {
            rule_list_viewport("inline-children", rows, &self.child_list_scroll, px(200.))
        } else {
            rule_list_viewport("custom-rule-list", rows, &self.item_list_scroll, px(240.))
        }
    }

    pub(super) fn select_item(
        &mut self,
        level: &[usize],
        index: usize,
        scroll_top: bool,
        cx: &mut Context<Self>,
    ) {
        if self.item_level != level || self.selected_item != Some(index) {
            self.item_level = level.to_vec();
            self.selected_item = Some(index);
            self.clear_fields();
            self.item_advanced = false;
            self.item_list_scroll.scroll_to_item(index);
            self.child_list_scroll.scroll_to_item(0);
            if scroll_top {
                self.editor_scroll.set_offset(point(px(0.), px(0.)));
            }
            cx.notify();
        }
    }

    fn add_item(&mut self, level: &[usize], kind: RuleKind, cx: &mut Context<Self>) {
        let locale = self.locale(cx);
        let (title, icon, action) = match kind {
            RuleKind::Item => (
                Text::NewItem.get(locale),
                None,
                Some(ActionKind::Copy.empty()),
            ),
            RuleKind::SubMenu => (Text::NewSubmenu.get(locale), Some("folder"), None),
            RuleKind::Separator => ("", None, None),
        };
        self.insert_item(level, new_item(kind, title, icon, action), cx);
    }

    fn insert_item(&mut self, level: &[usize], rule: MenuItemRule, cx: &mut Context<Self>) -> bool {
        let mut added = None;
        self.edit(cx, |settings| {
            let Some(rows) = list_at_mut(&mut settings.core.items, level) else {
                return;
            };
            added = Some(rows.len());
            rows.push(rule);
        });
        if let Some(index) = added {
            self.select_item(level, index, self.item_level != level, cx);
        }
        added.is_some()
    }

    fn remove_item(&mut self, level: &[usize], index: usize, cx: &mut Context<Self>) {
        let mut count = None;
        self.edit(cx, |settings| {
            let Some(rows) =
                list_at_mut(&mut settings.core.items, level).filter(|rows| index < rows.len())
            else {
                return;
            };
            let rule = rows.remove(index);
            count = Some(rows.len());
            clear_subtitles(&rule, &mut settings.subtitles);
        });
        if let Some(count) = count
            && self.item_level == level
        {
            self.selected_item = self.selected_item.and_then(|selected| {
                if count == 0 {
                    None
                } else if selected > index {
                    Some(selected - 1)
                } else {
                    Some(selected.min(count - 1))
                }
            });
            self.clear_fields();
            self.item_advanced = false;
            self.child_list_scroll.scroll_to_item(0);
            if let Some(index) = self.selected_item {
                self.item_list_scroll.scroll_to_item(index);
            }
        }
    }

    fn reorder_item(
        &mut self,
        level: &[usize],
        index: usize,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let mut next = None;
        self.edit(cx, |settings| {
            next = list_at_mut(&mut settings.core.items, level)
                .and_then(|rows| move_row(rows, index, delta));
        });
        if let Some(next) = next {
            if self.item_level != level {
                self.child_list_scroll.scroll_to_item(next);
                return;
            }
            self.item_list_scroll.scroll_to_item(next);
            self.selected_item = self.selected_item.map(|selected| {
                if selected == index {
                    next
                } else if selected == next {
                    index
                } else {
                    selected
                }
            });
        }
    }

    fn duplicate_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        let level = self.item_level.clone();
        let suffix = Text::CopySuffix.get(self.locale(cx));
        let mut added = false;
        self.edit(cx, |settings| {
            let Some(rows) = list_at_mut(&mut settings.core.items, &level) else {
                return;
            };
            let Some(mut duplicate) = rows.get(index).cloned() else {
                return;
            };
            duplicate.title.push(' ');
            duplicate.title.push_str(suffix);
            renew_ids(&mut duplicate, &mut settings.subtitles);
            rows.insert(index + 1, duplicate);
            added = true;
        });
        if added {
            self.select_item(&level, index + 1, false, cx);
        }
    }

    fn change_item(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut MenuItemRule)) {
        if let Some(index) = self.selected_item {
            self.edit(cx, |settings| {
                if let Some(rule) = list_at_mut(&mut settings.core.items, &self.item_level)
                    .and_then(|rows| rows.get_mut(index))
                {
                    change(rule);
                }
            });
        }
    }

    fn item_detail(
        &mut self,
        rule: &MenuItemRule,
        subtitle: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let mut basic_rows: Vec<AnyElement> = Vec::new();
        if rule.kind != RuleKind::Separator {
            basic_rows.push(
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(self.form_input(
                            FieldSpec::new("item-title", t(Text::ItemName), &rule.title),
                            window,
                            cx,
                            |studio, title, cx| studio.change_item(cx, |rule| rule.title = title),
                        ))
                        .child(self.icon_picker(rule, window, cx)),
                )
                .into_any_element(),
            );
        }
        basic_rows.push(
            setting_row(
                t(Text::AppliesTo),
                None,
                segmented_control(
                    "item-scope",
                    &option_labels(locale, TargetScope::OPTIONS),
                    TargetScope::from_targets(&rule.condition.targets),
                    |studio, scope, _, cx| {
                        if let Some(targets) = scope.targets() {
                            studio.change_item(cx, |rule| rule.condition.targets = targets);
                        } else {
                            studio.item_advanced = true;
                            cx.notify();
                        }
                    },
                    cx,
                ),
                cx,
            )
            .into_any_element(),
        );
        let basic = setting_group(
            t(Text::BasicInfo),
            Some(t(Text::BasicInfoDesc).into()),
            basic_rows,
            cx,
        );

        let content = div().flex().flex_col().gap_5().child(basic);
        let content = match rule.kind {
            RuleKind::Item => content.child(self.action_editor(rule.action.as_ref(), window, cx)),
            RuleKind::SubMenu => content.child(self.submenu_editor(rule, cx)),
            RuleKind::Separator => content,
        };
        let advanced = self.item_advanced;
        let adv_body = if advanced {
            Some(
                self.advanced_editor(rule, subtitle, window, cx)
                    .into_any_element(),
            )
        } else {
            None
        };
        let section = disclosure_group(
            "item-advanced",
            t(Text::AdvancedSettings),
            Some(t(Text::AdvancedSettingsDesc).into()),
            None,
            |studio, _, _, cx| {
                studio.item_advanced = !studio.item_advanced;
                cx.notify();
            },
            adv_body,
            cx,
        );
        content.child(self.search_section(SearchTarget::ItemsAdvanced, section))
    }

    fn submenu_editor(&self, rule: &MenuItemRule, cx: &Context<Self>) -> Div {
        let locale = self.locale(cx);
        let mut path = self.item_level.clone();
        path.extend(self.selected_item);
        let children = self.rule_list(&path, &rule.children, None, true, cx);
        let additions = [
            (RuleKind::Item, Text::AddChild),
            (RuleKind::SubMenu, Text::AddChildSubmenu),
            (RuleKind::Separator, Text::AddChildSeparator),
        ];
        let buttons =
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(
                    additions
                        .into_iter()
                        .enumerate()
                        .map(|(index, (kind, label))| {
                            let path = path.clone();
                            Button::new(("add-menu-child", index))
                                .small()
                                .ghost()
                                .icon(IconName::Plus)
                                .label(label.get(locale))
                                .on_click(cx.listener(move |studio, _, _, cx| {
                                    studio.add_item(&path, kind, cx)
                                }))
                        }),
                );
        setting_group_with_header(
            Text::SubmenuContents.get(locale),
            None,
            buttons,
            vec![children.into_any_element()],
            cx,
        )
    }

    fn icon_picker(&self, rule: &MenuItemRule, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let palette = StudioPalette::new(cx);
        let selected = rule.icon.as_deref();
        let program = match &rule.action {
            Some(ItemAction::Launch { program, .. }) => Some(program.as_str()),
            _ => None,
        };
        let auto = automatic_icon(selected);
        let image = if auto {
            program.and_then(|program| executable_icon(program, window, cx))
        } else {
            None
        };
        let (id, label, choice) = if program.is_some() {
            ("item-icon-auto", Text::AutoIcon, Some("auto"))
        } else {
            ("item-icon-default", Text::DefaultIcon, None)
        };
        let options = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .child(
                chip(id, label.get(locale), auto, cx)
                    .when_some(image, |chip, image| chip.child(menu_icon(image)))
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        studio.change_item(cx, |rule| rule.icon = choice.map(str::to_owned));
                        studio.fields.remove("item-icon-key");
                    })),
            )
            .children(ICONS.into_iter().enumerate().map(|(index, (key, label))| {
                let active = selected == Some(key);
                let style = ButtonCustomVariant::new(cx)
                    .color(if active {
                        palette.accent_soft
                    } else {
                        palette.surface_subtle
                    })
                    .foreground(if active {
                        palette.accent
                    } else {
                        palette.muted
                    })
                    .hover(palette.hover)
                    .shadow(false);
                Button::new(("item-icon", index))
                    .small()
                    .compact()
                    .custom(style)
                    .icon(semantic_icon(Some(key)))
                    .accessibility_label(label.get(locale))
                    .tooltip(label.get(locale))
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        studio.change_item(cx, |rule| rule.icon = Some(key.into()));
                        studio.fields.remove("item-icon-key");
                    }))
            }));
        form_field("item-icon-picker", Text::Icon.get(locale), options)
    }

    fn advanced_editor(
        &mut self,
        rule: &MenuItemRule,
        subtitle: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let palette = StudioPalette::new(cx);
        let mut rows: Vec<AnyElement> = vec![
            setting_row(
                t(Text::Position),
                None,
                segmented_control(
                    "item-position",
                    &option_labels(locale, POSITIONS),
                    rule.position,
                    |studio, position, _, cx| {
                        studio.change_item(cx, |rule| rule.position = position)
                    },
                    cx,
                ),
                cx,
            )
            .into_any_element(),
        ];
        if rule.kind != RuleKind::Separator {
            let id = rule.id.clone();
            rows.push(
                setting_block(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div().flex_1().min_w_0().child(
                                self.form_input(
                                    FieldSpec::new("item-subtitle", t(Text::Subtitle), subtitle)
                                        .placeholder(t(Text::SubtitleExample)),
                                    window,
                                    cx,
                                    move |studio, subtitle, cx| {
                                        studio.edit(cx, |settings| {
                                            if let Some(subtitle) = optional(subtitle) {
                                                settings.subtitles.insert(id.clone(), subtitle);
                                            } else {
                                                settings.subtitles.remove(&id);
                                            }
                                        })
                                    },
                                ),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                self.form_input(
                                    FieldSpec::new(
                                        "item-icon-key",
                                        t(Text::IconKey),
                                        rule.icon.as_deref().unwrap_or_default(),
                                    )
                                    .placeholder(t(Text::IconKeyExample)),
                                    window,
                                    cx,
                                    |studio, icon, cx| {
                                        studio.change_item(cx, |rule| rule.icon = optional(icon))
                                    },
                                ),
                            ),
                        ),
                )
                .into_any_element(),
            );
        }
        rows.push(setting_block(self.match_editor(&rule.condition, window, cx)).into_any_element());
        if let Some(ItemAction::Launch {
            working_dir,
            hidden,
            for_each,
            ..
        }) = &rule.action
        {
            let field = self.action_text(
                FieldSpec::new(
                    "launch-directory",
                    t(Text::WorkingDirectory),
                    working_dir.as_deref().unwrap_or_default(),
                )
                .placeholder(t(Text::WorkingDirectoryExample)),
                false,
                window,
                cx,
            );
            rows.push(
                setting_block(browse_row(
                    field,
                    self.browse_button(BrowseTarget::WorkingDirectory, cx),
                ))
                .into_any_element(),
            );
            rows.push(
                setting_row(
                    t(Text::HiddenWindow),
                    None,
                    action_toggle("launch-hidden", "", *hidden, ActionToggle::Hidden, cx)
                        .accessibility_label(t(Text::HiddenWindow)),
                    cx,
                )
                .into_any_element(),
            );
            rows.push(
                setting_row(
                    t(Text::ForEach),
                    None,
                    action_toggle("launch-each", "", *for_each, ActionToggle::Each, cx)
                        .accessibility_label(t(Text::ForEach)),
                    cx,
                )
                .into_any_element(),
            );
        }

        let mut container = div().w_full().flex().flex_col();
        for (i, row) in rows.into_iter().enumerate() {
            if i > 0 {
                container = container.child(div().w_full().h(px(1.)).bg(palette.divider));
            }
            container = container.child(row);
        }
        container
    }

    fn change_condition(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut MatchCondition)) {
        match self.tab {
            Tab::Items => self.change_item(cx, |rule| change(&mut rule.condition)),
            Tab::Native | Tab::Inspect => {
                self.change_native(cx, |rule| change(&mut rule.condition))
            }
            Tab::System | Tab::Theme | Tab::Applications => {}
        }
    }

    pub(super) fn match_editor(
        &mut self,
        condition: &MatchCondition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let (shift, expression) = split_shift(condition.where_expr.as_deref());
        let targets = target_chips(
            "item-target",
            &condition.targets,
            locale,
            |studio, target, cx| {
                studio.change_condition(cx, |condition| {
                    toggle_target(&mut condition.targets, target)
                });
            },
            cx,
        );
        let selection = segmented_control(
            "item-selection",
            &option_labels(locale, SELECTIONS),
            condition.selection,
            |studio, selection, _, cx| {
                studio.change_condition(cx, |condition| condition.selection = selection);
            },
            cx,
        );
        let verdict = if condition == &MatchCondition::default() {
            status_badge(t(Text::WhereUnrestricted), StatusTone::Muted, cx).into_any_element()
        } else {
            let sample;
            let context = if self.inspecting() {
                self.inspector.snapshot.as_ref().unwrap()
            } else {
                sample = sample_context(self.preview_context, locale);
                &sample
            };
            match preview_condition(condition, context) {
                Ok(true) => {
                    status_badge(t(Text::WhereMatches), StatusTone::Success, cx).into_any_element()
                }
                Ok(false) => status_badge(t(Text::WhereDoesNotMatch), StatusTone::Warning, cx)
                    .into_any_element(),
                Err(err) => div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(status_badge(t(Text::WhereInvalid), StatusTone::Danger, cx))
                    .child(note(err.to_string(), cx))
                    .into_any_element(),
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(form_field(
                "item-target-label",
                t(Text::TargetTypes),
                targets,
            ))
            .child(form_field(
                "item-selection-label",
                t(Text::SelectionCount),
                selection,
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div().flex_1().min_w_0().child(
                            self.form_input(
                                FieldSpec::new(
                                    "item-extensions",
                                    t(Text::Extensions),
                                    condition.extensions.join(", "),
                                )
                                .placeholder("rs, toml, txt"),
                                window,
                                cx,
                                |studio, value, cx| {
                                    studio.change_condition(cx, |condition| {
                                        condition.extensions = value
                                            .split([',', '，', ' ', '\t'])
                                            .filter(|ext| !ext.is_empty())
                                            .map(str::to_owned)
                                            .collect();
                                    })
                                },
                            ),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            self.form_input(
                                FieldSpec::new("item-where", t(Text::WhereExpression), expression)
                                    .placeholder("sel.count > 0 && !key.ctrl"),
                                window,
                                cx,
                                |studio, expression, cx| {
                                    studio.change_condition(cx, |condition| {
                                        let (shift, _) =
                                            split_shift(condition.where_expr.as_deref());
                                        condition.where_expr = join_shift(shift, &expression);
                                    })
                                },
                            ),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(switch(
                        "item-shift",
                        t(if self.tab == Tab::Items {
                            Text::ShiftOnly
                        } else {
                            Text::ShiftRule
                        }),
                        shift,
                        |studio, enabled, _, cx| {
                            studio.change_condition(cx, |condition| {
                                let (_, expression) = split_shift(condition.where_expr.as_deref());
                                condition.where_expr = join_shift(enabled, expression);
                            });
                        },
                        cx,
                    ))
                    .child(verdict),
            )
    }

    fn action_editor(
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

    fn action_text(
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

    fn selected_rule<'a>(&self, cx: &'a App) -> Option<&'a MenuItemRule> {
        let mut items = self.state.read(cx).draft.core.items.as_slice();
        for &index in &self.item_level {
            items = &items.get(index)?.children;
        }
        items.get(self.selected_item?)
    }

    fn browse_button(&self, target: BrowseTarget, cx: &Context<Self>) -> Button {
        let locale = self.locale(cx);
        Button::new(SharedString::from(format!("browse-{}", target.field())))
            .small()
            .secondary()
            .flex_shrink_0()
            .icon(IconName::FolderOpen)
            .label(target.label().get(locale))
            .accessibility_label(target.title().get(locale))
            .disabled(self.item_browsing)
            .on_click(
                cx.listener(move |studio, _, window, cx| studio.browse_item(target, window, cx)),
            )
    }

    fn folder_parent_id<'a>(&self, cx: &'a App) -> Option<&'a str> {
        let (&last, parents) = self.item_level.split_last()?;
        let mut items = self.state.read(cx).draft.core.items.as_slice();
        for &index in parents {
            items = &items.get(index)?.children;
        }
        Some(&items.get(last)?.id)
    }

    fn add_folder_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Keep the draft untouched until the picker succeeds. A different draft
        // or a reordered tree may no longer have the same parent at this index.
        let generation = self.state.read(cx).generation;
        let parent = self.folder_parent_id(cx).map(str::to_owned);
        let level = self.item_level.clone();
        self.pick_path(
            BrowseTarget::FolderMenu,
            window,
            cx,
            move |studio, path, _, cx| {
                if studio.item_level != level
                    || generation != studio.state.read(cx).generation
                    || parent.as_deref() != studio.folder_parent_id(cx)
                {
                    return;
                }
                let mut rule = QuickTemplate::FolderMenu.rule(studio.locale(cx));
                if let Some(name) = folder_title(&path) {
                    rule.title = name.into();
                }
                rule.action = Some(ItemAction::BrowseFolder { path });
                if studio.insert_item(&level, rule, cx) {
                    studio
                        .state
                        .update(cx, |state, cx| state.refresh_folders(true, cx));
                }
            },
        );
    }

    fn browse_item(&mut self, target: BrowseTarget, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rule) = self.selected_rule(cx) else {
            return;
        };
        let Some(action @ (ItemAction::Launch { .. } | ItemAction::BrowseFolder { .. })) =
            rule.action.clone()
        else {
            return;
        };
        let request = BrowseRequest {
            target,
            id: rule.id.clone(),
            generation: self.state.read(cx).generation,
            action,
        };
        self.pick_path(target, window, cx, move |studio, path, window, cx| {
            studio.apply_browse_result(request, path, window, cx)
        });
    }

    fn pick_path(
        &mut self,
        target: BrowseTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.item_browsing {
            return;
        }
        let title = target.title().get(self.locale(cx));
        self.item_browsing = true;
        cx.notify();
        let result = cx.background_executor().spawn(async move {
            match target {
                BrowseTarget::Program => arem_win::pick_executable_file(title),
                _ => arem_win::pick_folder(title),
            }
        });
        cx.spawn_in(window, async move |studio, cx| {
            let result = result.await;
            let _ = studio.update_in(cx, |studio, window, cx| {
                studio.item_browsing = false;
                match result {
                    Ok(Some(path)) => apply(studio, path, window, cx),
                    Ok(None) => {}
                    Err(err) => {
                        AppState::report(&studio.state, target.error(), err.to_string(), true, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_browse_result(
        &mut self,
        request: BrowseRequest,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request.generation != self.state.read(cx).generation {
            return;
        }
        let locale = self.locale(cx);
        let mut changed = None;
        let mut title = None;
        self.edit(cx, |settings| {
            let Some(rule) = find_rule_mut(&mut settings.core.items, &request.id)
                .filter(|rule| rule.action.as_ref() == Some(&request.action))
            else {
                return;
            };
            if let Some(ItemAction::BrowseFolder { path: root }) = &mut rule.action {
                *root = path.clone();
                changed = Some(path.clone());
                if rule.title == Text::FolderMenu.get(locale)
                    && let Some(name) = folder_title(&path)
                {
                    rule.title = name.to_owned();
                    title = Some(rule.title.clone());
                }
                return;
            }
            let Some(ItemAction::Launch {
                program,
                args,
                working_dir,
                ..
            }) = &mut rule.action
            else {
                return;
            };
            changed = Some(match request.target {
                BrowseTarget::FolderMenu => return,
                BrowseTarget::Program => {
                    *program = path.clone();
                    if is_generic_title(&rule.title)
                        && let Some(name) =
                            Path::new(&path).file_stem().and_then(|stem| stem.to_str())
                    {
                        rule.title = i18n::open_with_name(locale, name);
                        title = Some(rule.title.clone());
                    }
                    path.clone()
                }
                BrowseTarget::WorkingDirectory => {
                    *working_dir = Some(path.clone());
                    path.clone()
                }
                BrowseTarget::FolderArgument => {
                    *args = vec![path.clone()];
                    join_args_line(args)
                }
            });
        });

        let Some(value) = changed else { return };
        if request.target == BrowseTarget::FolderMenu {
            self.state
                .update(cx, |state, cx| state.refresh_folders(true, cx));
        }
        if request.target == BrowseTarget::Program {
            cx.fetch_asset::<ExecutableIcon>(&path);
        }
        if self
            .selected_rule(cx)
            .is_some_and(|rule| rule.id == request.id)
        {
            let changes = [(request.target.field(), Some(value)), ("item-title", title)];
            for (key, value) in changes {
                if let Some(value) = value
                    && let Some(field) = self.fields.get(key)
                {
                    field
                        .input
                        .update(cx, |input, cx| input.set_value(value, window, cx));
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BrowseTarget {
    FolderMenu,
    Program,
    WorkingDirectory,
    FolderArgument,
}

impl BrowseTarget {
    fn field(self) -> &'static str {
        match self {
            Self::FolderMenu => "action-folder",
            Self::Program => "launch-program",
            Self::WorkingDirectory => "launch-directory",
            Self::FolderArgument => "launch-args",
        }
    }

    fn label(self) -> Text {
        match self {
            Self::FolderMenu => Text::BrowseFolder,
            Self::Program => Text::BrowseProgram,
            Self::WorkingDirectory => Text::BrowseFolder,
            Self::FolderArgument => Text::BrowseDestination,
        }
    }

    fn title(self) -> Text {
        match self {
            Self::Program => Text::ChooseProgram,
            _ => Text::ChooseFolder,
        }
    }

    fn error(self) -> Text {
        match self {
            Self::Program => Text::BrowseProgramFailed,
            _ => Text::BrowseFolderFailed,
        }
    }
}

fn folder_title(path: &str) -> Option<&str> {
    Path::new(path)
        .file_name()?
        .to_str()
        .filter(|name| !name.contains('@'))
}

struct BrowseRequest {
    target: BrowseTarget,
    id: String,
    generation: u64,
    action: ItemAction,
}

fn browse_row(field: Div, browse: Button) -> Div {
    div()
        .flex()
        .items_end()
        .gap_2()
        .child(div().flex_1().min_w_0().child(field))
        .child(browse)
}

fn is_folder_jump(program: &str, args: &[String]) -> bool {
    Path::new(program.trim())
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
        && match args {
            [] => true,
            [arg] => !arg.starts_with(['/', '-']),
            _ => false,
        }
}

fn is_generic_title(title: &str) -> bool {
    let title = title.trim();
    title.is_empty()
        || [UiLocale::ZhCn, UiLocale::EnUs].into_iter().any(|locale| {
            [Text::NewItem, Text::OpenWithApp]
                .into_iter()
                .any(|text| title.eq_ignore_ascii_case(text.get(locale)))
        })
}

fn new_item(
    kind: RuleKind,
    title: &str,
    icon: Option<&str>,
    action: Option<ItemAction>,
) -> MenuItemRule {
    MenuItemRule {
        id: new_rule_id("item"),
        title: title.into(),
        icon: icon.map(str::to_owned),
        enabled: true,
        kind,
        position: MenuPosition::Middle,
        condition: MatchCondition::default(),
        action,
        children: Vec::new(),
    }
}

fn launch(program: &str, args: &[&str]) -> ItemAction {
    ItemAction::Launch {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        working_dir: None,
        admin: false,
        hidden: false,
        for_each: false,
    }
}

fn find_rule_mut<'a>(rules: &'a mut [MenuItemRule], id: &str) -> Option<&'a mut MenuItemRule> {
    for rule in rules {
        if rule.id == id {
            return Some(rule);
        }
        if let Some(child) = find_rule_mut(&mut rule.children, id) {
            return Some(child);
        }
    }
    None
}

#[derive(Clone, Copy)]
enum ActionToggle {
    Admin,
    Hidden,
    Each,
    Keep,
}

fn action_toggle(
    id: &'static str,
    label: &'static str,
    value: bool,
    field: ActionToggle,
    cx: &Context<StudioView>,
) -> Switch {
    switch(
        id,
        label,
        value,
        move |studio, value, _, cx| {
            studio.change_item(cx, |rule| match (field, &mut rule.action) {
                (
                    ActionToggle::Admin,
                    Some(ItemAction::Launch { admin, .. } | ItemAction::ShellCommand { admin, .. }),
                ) => *admin = value,
                (ActionToggle::Hidden, Some(ItemAction::Launch { hidden, .. })) => *hidden = value,
                (ActionToggle::Each, Some(ItemAction::Launch { for_each, .. })) => {
                    *for_each = value
                }
                (ActionToggle::Keep, Some(ItemAction::ShellCommand { keep_open, .. })) => {
                    *keep_open = value
                }
                _ => {}
            })
        },
        cx,
    )
}

fn list_at_mut<'a>(
    mut rules: &'a mut Vec<MenuItemRule>,
    level: &[usize],
) -> Option<&'a mut Vec<MenuItemRule>> {
    for &index in level {
        rules = &mut rules.get_mut(index)?.children;
    }
    Some(rules)
}

fn renew_ids(rule: &mut MenuItemRule, subtitles: &mut BTreeMap<String, String>) {
    let id = new_rule_id("item");
    if let Some(subtitle) = subtitles.get(&rule.id).cloned() {
        subtitles.insert(id.clone(), subtitle);
    }
    rule.id = id;
    for child in &mut rule.children {
        renew_ids(child, subtitles);
    }
}

fn clear_subtitles(rule: &MenuItemRule, subtitles: &mut BTreeMap<String, String>) {
    subtitles.remove(&rule.id);
    for child in &rule.children {
        clear_subtitles(child, subtitles);
    }
}

// Store Shift-only using the core expression format. The line breaks delimit the Studio wrapper.
const SHIFT_ONLY: &str = "key.shift\n";
const SHIFT_PREFIX: &str = "key.shift && (\n";
const SHIFT_SUFFIX: &str = "\n)";

fn split_shift(expression: Option<&str>) -> (bool, &str) {
    let expression = expression.unwrap_or_default();
    if expression == SHIFT_ONLY {
        return (true, "");
    }
    if let Some(inner) = expression
        .strip_prefix(SHIFT_PREFIX)
        .and_then(|expr| expr.strip_suffix(SHIFT_SUFFIX))
    {
        (true, inner)
    } else {
        (false, expression)
    }
}

fn join_shift(shift: bool, expression: &str) -> Option<String> {
    match (shift, expression.trim().is_empty()) {
        (true, true) => Some(SHIFT_ONLY.into()),
        (true, false) => Some(format!("{SHIFT_PREFIX}{expression}{SHIFT_SUFFIX}")),
        (false, true) => None,
        (false, false) => Some(expression.to_owned()),
    }
}

#[cfg(test)]
mod scene_tests {
    use super::{
        EscapeKey, MenuModel, MenuScene, PreviewContext, Settings, UiLocale, sample_context,
    };

    #[test]
    fn virtual_scope_previews_native_rows_without_a_fake_file() {
        use super::TargetScope;
        let targets = TargetScope::Virtual.targets().unwrap();
        assert!(TargetScope::from_targets(&targets) == TargetScope::Virtual);
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let ctx = sample_context(PreviewContext::Virtual, locale);
            assert_eq!(ctx.targets, targets);
            assert!(ctx.paths.is_empty() && ctx.directory.is_none());
            let settings = Settings::preset(locale);
            let preview = MenuModel::new(&settings, &ctx).menu;
            assert_eq!(preview, MenuModel::from_shell(&settings, &ctx).menu);
            let rows = preview.filter_flat("");
            assert!(!rows.is_empty());
            assert!(
                rows.iter()
                    .all(|row| matches!(row.origin, arem_core::ResolvedOrigin::Native { .. }))
            );
        }
    }

    #[test]
    fn scene_preview_survives_save_and_respects_shift_bypass() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let mut settings = Settings::preset(locale);
            settings.core.behavior.menu_scene = MenuScene::Auto;
            let saved = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
            for kind in [
                PreviewContext::File,
                PreviewContext::Folder,
                PreviewContext::ShiftFile,
            ] {
                let ctx = sample_context(kind, locale);
                let preview = MenuModel::new(&settings, &ctx).menu;
                assert_eq!(preview, MenuModel::from_shell(&saved, &ctx).menu);
                let terminal = preview
                    .filter_flat("")
                    .into_iter()
                    .find(|row| row.id.starts_with("terminal-"))
                    .unwrap();
                assert_eq!(
                    terminal.breadcrumb.is_empty(),
                    kind != PreviewContext::Folder
                );
            }
            let shifted = sample_context(PreviewContext::ShiftFile, locale);
            assert!(
                crate::MenuPolicy::new(&saved, 1)
                    .fallback(&shifted)
                    .is_none()
            );
            settings.core.behavior.escape_key = EscapeKey::Shift;
            assert!(
                crate::MenuPolicy::new(&settings, 1)
                    .fallback(&shifted)
                    .is_some()
            );
        }
    }
}
