use arem_core::{MatchCondition, NativeItemRule, NativeOperation, SeparatorPosition};

use super::*;
use crate::theme::semantic_icon;

mod third_party;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Hide,
    Rename,
    Group,
    Top,
    Bottom,
    Before,
    After,
    Separator,
}

impl Operation {
    const ALL: [Self; 8] = [
        Self::Hide,
        Self::Rename,
        Self::Group,
        Self::Top,
        Self::Bottom,
        Self::Before,
        Self::After,
        Self::Separator,
    ];

    fn of(operation: &NativeOperation) -> Self {
        match operation {
            NativeOperation::Hide => Self::Hide,
            NativeOperation::Rename { .. } => Self::Rename,
            NativeOperation::MoveToSubmenu { .. } => Self::Group,
            NativeOperation::PromoteToTop => Self::Top,
            NativeOperation::PinToBottom => Self::Bottom,
            NativeOperation::PlaceBefore { .. } => Self::Before,
            NativeOperation::PlaceAfter { .. } => Self::After,
            NativeOperation::AddSeparator { .. } => Self::Separator,
        }
    }

    fn new_operation(self, locale: UiLocale) -> NativeOperation {
        match self {
            Self::Hide => NativeOperation::Hide,
            Self::Rename => NativeOperation::Rename {
                new_title: String::new(),
                new_icon: None,
            },
            Self::Group => NativeOperation::MoveToSubmenu {
                submenu_title: Text::Tools.get(locale).into(),
                submenu_icon: Some("folder".into()),
            },
            Self::Top => NativeOperation::PromoteToTop,
            Self::Bottom => NativeOperation::PinToBottom,
            Self::Before => NativeOperation::PlaceBefore {
                title: String::new(),
            },
            Self::After => NativeOperation::PlaceAfter {
                title: String::new(),
            },
            Self::Separator => NativeOperation::AddSeparator {
                position: SeparatorPosition::Before,
            },
        }
    }

    fn label(self) -> Text {
        match self {
            Self::Hide => Text::Hide,
            Self::Rename => Text::Rename,
            Self::Group => Text::MoveToSubmenu,
            Self::Top => Text::PinTop,
            Self::Bottom => Text::PinBottom,
            Self::Before => Text::PlaceBefore,
            Self::After => Text::PlaceAfter,
            Self::Separator => Text::Separator,
        }
    }
}

impl StudioView {
    pub(super) fn organize_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let tr = |cn: &'static str, en: &'static str| {
            if locale == UiLocale::ZhCn { cn } else { en }
        };
        let sub_tabs = sub_tab_bar(
            "organize-sub-tabs",
            &[
                (OrganizeSubTab::Apps, tr("应用开关", "Menu Apps")),
                (OrganizeSubTab::Rules, tr("精细规则", "Native Rules")),
                (
                    OrganizeSubTab::QuickActions,
                    tr("顶部快捷栏", "Quick Actions"),
                ),
                (OrganizeSubTab::Inspect, tr("实景检查", "Inspector")),
            ],
            self.organize_sub_tab,
            |studio, next, window, cx| {
                studio.organize_sub_tab = next;
                if next == OrganizeSubTab::Apps && studio.applications.catalog.is_none() {
                    studio.refresh_apps(cx);
                }
                studio.inspector.tab_changed();
                studio.update_preview(true, window, cx);
                studio.editor_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            },
            cx,
        );
        let body = match self.organize_sub_tab {
            OrganizeSubTab::Apps => self.applications_tab(window, cx),
            OrganizeSubTab::Rules => self.native_rules_section(window, cx),
            OrganizeSubTab::QuickActions => self.native_quick_actions_section(cx),
            OrganizeSubTab::Inspect => self.inspector_tab(window, cx),
        };
        let body_epoch =
            motion::change_epoch("organize-sub-tab-enter", self.organize_sub_tab, window, cx);
        let body = motion::enter_on_epoch(
            body,
            "organize-sub-tab-body",
            body_epoch,
            motion::EnterFrom::Bottom,
        );
        div().flex().flex_col().gap_5().child(sub_tabs).child(body)
    }

    pub(super) fn native_quick_actions_section(&self, cx: &Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let config = &self.state.read(cx).draft.core;

        // 1. Quick Actions
        let mut quick_rows: Vec<AnyElement> = vec![
            setting_row(
                t(Text::ShowQuickActions),
                Some(t(Text::ShowQuickActionsDesc).into()),
                Switch::new("enable-quick-bar")
                    .small()
                    .checked(config.behavior.show_quick_actions)
                    .color(palette.accent)
                    .accessibility_label(t(Text::ShowQuickActions))
                    .on_change(cx.listener(|studio, value: &bool, _, cx| {
                        studio.edit(cx, |settings| {
                            settings.core.behavior.show_quick_actions = *value
                        });
                    })),
                cx,
            )
            .into_any_element(),
            setting_row(
                t(Text::CompactQuick),
                None,
                Switch::new("compact-quick-actions")
                    .small()
                    .checked(config.behavior.compact_quick_actions)
                    .color(palette.accent)
                    .accessibility_label(t(Text::CompactQuick))
                    .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                        studio.edit(cx, |settings| {
                            settings.core.behavior.compact_quick_actions = *checked
                        });
                    })),
                cx,
            )
            .into_any_element(),
        ];

        for (index, action) in config.quick_actions.iter().enumerate() {
            let row_group: SharedString = format!("quick-row-{index}").into();
            let mut row = div()
                .group(row_group.clone())
                .w_full()
                .px_4()
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(26.))
                        .rounded(px(6.))
                        .bg(palette.surface_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            Icon::new(semantic_icon(action.icon.as_deref()))
                                .size(px(14.))
                                .text_color(if action.enabled {
                                    palette.accent
                                } else {
                                    palette.muted
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_medium()
                        .text_color(if action.enabled {
                            palette.text
                        } else {
                            palette.muted
                        })
                        .truncate()
                        .child(action.title.clone()),
                )
                .child(
                    Switch::new(("enable-quick-item", index))
                        .small()
                        .checked(action.enabled)
                        .color(palette.accent)
                        .accessibility_label(i18n::enable_quick_action(locale, &action.title))
                        .on_change(cx.listener(move |studio, checked: &bool, _, cx| {
                            studio.edit(cx, |settings| {
                                if let Some(action) = settings.core.quick_actions.get_mut(index) {
                                    action.enabled = *checked;
                                }
                            });
                        })),
                );
            let mut arrows = div()
                .flex()
                .items_center()
                .gap(px(1.))
                .invisible()
                .group_hover(row_group, |s| s.visible());
            for (delta, icon, label, disabled) in [
                (-1, IconName::ArrowUp, Text::MoveUp, index == 0),
                (
                    1,
                    IconName::ArrowDown,
                    Text::MoveDown,
                    index + 1 == config.quick_actions.len(),
                ),
            ] {
                let id = if delta < 0 { "quick-up" } else { "quick-down" };
                arrows = arrows.child(
                    Button::new((id, index))
                        .small()
                        .compact()
                        .ghost()
                        .icon(icon)
                        .tooltip(t(label))
                        .disabled(disabled)
                        .on_click(cx.listener(move |studio, _, _, cx| {
                            studio.edit(cx, |settings| {
                                move_row(&mut settings.core.quick_actions, index, delta);
                            })
                        })),
                );
            }
            row = row.child(arrows);
            quick_rows.push(row.into_any_element());
        }
        if config.quick_actions.is_empty() {
            quick_rows.push(
                setting_block(
                    Button::new("restore-quick-actions")
                        .small()
                        .secondary()
                        .label(t(Text::RestoreQuickActions))
                        .on_click(cx.listener(|studio, _, _, cx| {
                            studio.edit(cx, |settings| {
                                settings.core.quick_actions =
                                    arem_core::default_nilesoft_config_for(
                                        settings.core.behavior.locale,
                                    )
                                    .quick_actions;
                            })
                        })),
                )
                .into_any_element(),
            );
        }

        let quick = setting_group(
            t(Text::QuickActions),
            Some(t(Text::QuickActionsDesc).into()),
            quick_rows,
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.search_section(SearchTarget::NativeQuickActions, quick))
    }

    pub(super) fn native_rules_section(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let config = &self.state.read(cx).draft.core;

        // 2. Native Menu Rules
        let selected = self
            .selected_native
            .and_then(|index| config.native_rules.get(index))
            .cloned();
        let count = config.native_rules.len();
        let mut list = div().flex().flex_col();
        for (index, rule) in config.native_rules.iter().enumerate() {
            let active = self.selected_native == Some(index);
            let mut title = rule
                .title
                .as_deref()
                .or(rule.verb.as_deref())
                .or_else(|| rule.find.first().map(String::as_str))
                .unwrap_or(t(Text::UnconfiguredRule))
                .to_owned();
            if !rule.find.is_empty() {
                title = match &rule.operation {
                    NativeOperation::MoveToSubmenu { submenu_title, .. } => {
                        format!("{submenu_title} · {title} (find ×{})", rule.find.len())
                    }
                    _ => format!("{title} (find ×{})", rule.find.len()),
                };
            }
            if let Some(path) = &rule.parent_path {
                title = format!("{} / {title}", path.join(" / "));
            }
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pl(px(8.))
                    .pr(px(12.))
                    .h(px(40.))
                    .flex_shrink_0()
                    .when(index > 0, |row| {
                        row.border_t_1().border_color(palette.divider)
                    })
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
                    .child(
                        div()
                            .id(("select-native", index))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |studio, _, _, cx| {
                                    studio.select_native(index, cx)
                                }),
                            )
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
                                    .min_w_0()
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
                            .child(count_pill(
                                t(Operation::of(&rule.operation).label()),
                                active,
                                cx,
                            )),
                    )
                    .child(
                        Switch::new(("enable-native", index))
                            .small()
                            .checked(rule.enabled)
                            .color(palette.accent)
                            .accessibility_label(t(Text::EnableRule))
                            .on_change(cx.listener(move |studio, checked: &bool, _, cx| {
                                studio.edit(cx, |settings| {
                                    if let Some(rule) = settings.core.native_rules.get_mut(index) {
                                        rule.enabled = *checked;
                                    }
                                })
                            })),
                    ),
            );
        }
        if count == 0 {
            list = list.child(empty_state(
                IconName::Layers,
                t(Text::AddRuleHint),
                None,
                cx,
            ));
        }
        let active = self.selected_native.filter(|index| *index < count);
        let presets_open = self.native_presets_open;
        let presets_toggle = {
            let button = Button::new("toggle-native-presets")
                .small()
                .icon(IconName::Layers)
                .label(if locale == UiLocale::ZhCn {
                    "预设"
                } else {
                    "Presets"
                })
                .on_click(cx.listener(|studio, _, _, cx| {
                    studio.native_presets_open = !studio.native_presets_open;
                    cx.notify();
                }));
            if presets_open {
                button.custom(
                    ButtonCustomVariant::new(cx)
                        .color(palette.accent_soft)
                        .foreground(palette.accent)
                        .hover(palette.hover)
                        .active(palette.accent.opacity(0.22))
                        .shadow(false),
                )
            } else {
                button.ghost()
            }
        };
        let rules_header = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(presets_toggle)
            .child(
                Button::new("add-native-rule")
                    .small()
                    .secondary()
                    .icon(IconName::Plus)
                    .label(t(Text::AddRule))
                    .on_click(cx.listener(|studio, _, _, cx| studio.add_native(cx))),
            )
            .child(
                Button::new("delete-native-rule")
                    .small()
                    .ghost()
                    .icon(IconName::Trash)
                    .label(t(Text::DeleteRule))
                    .disabled(active.is_none())
                    .on_click(cx.listener(move |studio, _, _, cx| {
                        if let Some(index) = active {
                            studio.delete_native(index, cx);
                        }
                    })),
            );
        let mut rule_rows = vec![
            setting_block(self.check_panel(cx)).into_any_element(),
            setting_row(
                t(Text::ShowNativeItems),
                None,
                Switch::new("show-native-items")
                    .small()
                    .checked(config.behavior.show_native_items)
                    .color(palette.accent)
                    .accessibility_label(t(Text::ShowNativeItems))
                    .on_change(cx.listener(|studio, checked: &bool, _, cx| {
                        studio.edit(cx, |settings| {
                            settings.core.behavior.show_native_items = *checked
                        });
                    })),
                cx,
            )
            .into_any_element(),
        ];
        if presets_open {
            rule_rows.push(native_presets_row(locale, cx));
        }
        rule_rows.push(
            rule_list_viewport("native-rule-list", list, &self.native_list_scroll, px(240.))
                .into_any_element(),
        );
        let rules = setting_group_with_header(
            t(Text::NativeMenus),
            Some(t(Text::NativeMenusDesc).into()),
            rules_header,
            rule_rows,
            cx,
        );

        let mut content = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.search_section(SearchTarget::NativeRules, rules));
        if let Some(rule) = selected {
            content = content.child(self.native_detail(&rule, window, cx));
        }
        content
    }

    pub(super) fn select_native(&mut self, index: usize, cx: &mut Context<Self>) {
        self.native_list_scroll.scroll_to_item(index);
        if self.selected_native != Some(index) {
            self.selected_native = Some(index);
            self.clear_fields();
            cx.notify();
        }
    }

    fn add_native(&mut self, cx: &mut Context<Self>) {
        let index = self.state.read(cx).draft.core.native_rules.len();
        let locale = self.locale(cx);
        self.edit(cx, |settings| {
            settings
                .core
                .native_rules
                .push(new_rule(None, Operation::Hide.new_operation(locale)))
        });
        self.select_native(index, cx);
    }

    pub(super) fn delete_native(&mut self, index: usize, cx: &mut Context<Self>) {
        let count = self.state.read(cx).draft.core.native_rules.len();
        if index >= count {
            return;
        }
        self.edit(cx, |settings| {
            settings.core.native_rules.remove(index);
        });
        self.selected_native = (count > 1).then(|| index.min(count - 2));
        if let Some(index) = self.selected_native {
            self.native_list_scroll.scroll_to_item(index);
        }
        self.clear_fields();
    }

    pub(super) fn change_native(
        &self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut NativeItemRule),
    ) {
        if let Some(index) = self.selected_native {
            self.edit(cx, |settings| {
                if let Some(rule) = settings.core.native_rules.get_mut(index) {
                    change(rule);
                }
            });
        }
    }

    pub(super) fn native_detail(
        &mut self,
        rule: &NativeItemRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locale = self.locale(cx);
        let mut rows = self.native_operation_editor(rule, window, cx);
        rows.push(setting_block(self.match_editor(&rule.condition, window, cx)).into_any_element());
        setting_group(Text::RuleDetails.get(locale), None, rows, cx)
    }

    fn native_operation_editor(
        &mut self,
        rule: &NativeItemRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let controls = segmented_control(
            "native-operation",
            &Operation::ALL.map(|op| (op, t(op.label()))),
            Operation::of(&rule.operation),
            move |studio, operation, _, cx| {
                studio.change_native(cx, |rule| {
                    if Operation::of(&rule.operation) != operation {
                        rule.operation = match (&rule.operation, operation) {
                            (NativeOperation::PlaceBefore { title }, Operation::After) => {
                                NativeOperation::PlaceAfter {
                                    title: title.clone(),
                                }
                            }
                            (NativeOperation::PlaceAfter { title }, Operation::Before) => {
                                NativeOperation::PlaceBefore {
                                    title: title.clone(),
                                }
                            }
                            _ => operation.new_operation(locale),
                        };
                    }
                });
                studio.fields.remove("native-operation-title");
                studio.fields.remove("native-operation-icon");
            },
            cx,
        );
        let zh = locale == UiLocale::ZhCn;

        let match_fields = setting_block(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(self.form_input(
                            FieldSpec::new(
                                "native-title",
                                t(Text::MatchTitle),
                                rule.title.as_deref().unwrap_or_default(),
                            )
                            .placeholder(t(Text::MatchTitleExample)),
                            window,
                            cx,
                            |studio, title, cx| {
                                studio.change_native(cx, |rule| rule.title = optional(title))
                            },
                        )))
                        .child(div().flex_1().min_w_0().child(self.form_input(
                            FieldSpec::new(
                                "native-verb",
                                t(Text::Verb),
                                rule.verb.as_deref().unwrap_or_default(),
                            )
                            .placeholder(t(Text::VerbExample)),
                            window,
                            cx,
                            |studio, verb, cx| {
                                studio.change_native(cx, |rule| rule.verb = optional(verb))
                            },
                        ))),
                )
                .child(self.form_area(
                    FieldSpec::new(
                        "native-find",
                        if zh {
                            "标题通配符（find，可选）"
                        } else {
                            "Title patterns (find, optional)"
                        },
                        rule.find.join("\n"),
                    )
                    .placeholder(if zh {
                        "压缩为“*.zip”\n!*备份*"
                    } else {
                        "Compress to \"*.zip\"\n!*backup*"
                    }),
                    window,
                    cx,
                    |studio, value, cx| {
                        studio.change_native(cx, |rule| rule.find = parse_lines(&value))
                    },
                ))
                .child(note(
                    if zh {
                        "每行一个模式，匹配完整原始标题，不区分大小写。* 匹配任意长度，? 匹配单个字符，行首 ! 排除。仅用通配符时请清空标题和动词，否则还须满足原有匹配条件。"
                    } else {
                        "One pattern per line, matching the whole original title regardless of case. * matches any text, ? one character and a leading ! excludes. Clear title and verb to use patterns alone. Otherwise both filters must match."
                    },
                    cx,
                ))
                .when(arem_core::validate_native_find(&rule.find).is_err(), |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(palette.warning)
                            .child(if zh {
                                "无效模式，规则不会生效。至少填写一个包含模式，每行需有有效内容，最多 64 行、共 4096 个 UTF-8 字节。"
                            } else {
                                "Invalid patterns. This rule will not match. Include a positive pattern and use up to 64 nonempty patterns totaling at most 4096 UTF-8 bytes."
                            }),
                    )
                })
                .child(self.form_area(
                    FieldSpec::new(
                        "native-parent-path",
                        if zh { "父菜单路径" } else { "Parent menu path" },
                        display_parent(rule.parent_path.as_deref()),
                    )
                    .placeholder("verb:openwith"),
                    window,
                    cx,
                    |studio, value, cx| {
                        studio.change_native(cx, |rule| rule.parent_path = parse_parent(&value))
                    },
                ))
                .child(note(
                    if zh {
                        "留空匹配所有层级，单独填 / 仅匹配根菜单。指定路径时，从外到内每行填写一层原始标题或 verb:openwith 这样的动词。"
                    } else {
                        "Leave blank for all levels or use / for the root. Enter one original title or verb such as verb:openwith per line, starting at the outermost menu."
                    },
                    cx,
                )),
        );

        let mut op_col = div().flex().flex_col().gap_3().child(form_field(
            "native-rule-operation",
            t(Text::Operation),
            controls,
        ));
        if let NativeOperation::AddSeparator { position } = &rule.operation {
            use SeparatorPosition::{After, Before, Both};
            op_col = op_col.child(segmented_control(
                "native-separator",
                &[
                    (Before, t(Text::SeparatorBefore)),
                    (After, t(Text::SeparatorAfter)),
                    (Both, t(Text::SeparatorBoth)),
                ],
                *position,
                |studio, position, _, cx| {
                    studio.change_native(cx, |rule| {
                        rule.operation = NativeOperation::AddSeparator { position }
                    })
                },
                cx,
            ));
        } else if let NativeOperation::PlaceBefore { title }
        | NativeOperation::PlaceAfter { title } = &rule.operation
        {
            op_col = op_col.child(self.form_input(
                FieldSpec::new("native-operation-title", t(Text::AnchorTitle), title),
                window,
                cx,
                |studio, value, cx| {
                    studio.change_native(cx, |rule| {
                        if let NativeOperation::PlaceBefore { title }
                        | NativeOperation::PlaceAfter { title } = &mut rule.operation
                        {
                            *title = value;
                        }
                    });
                },
            ));
        } else if let Some((title, icon, operation_name)) = match &rule.operation {
            NativeOperation::Rename {
                new_title,
                new_icon,
            } => Some((new_title, new_icon, Text::NewTitle)),
            NativeOperation::MoveToSubmenu {
                submenu_title,
                submenu_icon,
            } => Some((submenu_title, submenu_icon, Text::SubmenuTitle)),
            _ => None,
        } {
            op_col = op_col.child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(self.form_input(
                        FieldSpec::new("native-operation-title", t(operation_name), title),
                        window,
                        cx,
                        |studio, value, cx| {
                            studio.change_native(cx, |rule| match &mut rule.operation {
                                NativeOperation::Rename { new_title, .. } => *new_title = value,
                                NativeOperation::MoveToSubmenu { submenu_title, .. } => {
                                    *submenu_title = value
                                }
                                _ => {}
                            })
                        },
                    )))
                    .child(div().flex_1().min_w_0().child(self.form_input(
                        FieldSpec::new(
                            "native-operation-icon",
                            t(Text::OptionalIconKey),
                            icon.as_deref().unwrap_or_default(),
                        ),
                        window,
                        cx,
                        |studio, value, cx| {
                            studio.change_native(cx, |rule| match &mut rule.operation {
                                NativeOperation::Rename { new_icon, .. } => {
                                    *new_icon = optional(value)
                                }
                                NativeOperation::MoveToSubmenu { submenu_icon, .. } => {
                                    *submenu_icon = optional(value)
                                }
                                _ => {}
                            })
                        },
                    ))),
            );
        }

        vec![
            match_fields.into_any_element(),
            setting_block(op_col).into_any_element(),
        ]
    }
}

fn native_presets_row(locale: UiLocale, cx: &Context<StudioView>) -> AnyElement {
    let t = |text: Text| text.get(locale);
    setting_block(
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(
                Button::new("preset-third-party")
                    .small()
                    .secondary()
                    .label(if locale == UiLocale::ZhCn {
                        "按类别收纳第三方命令"
                    } else {
                        "Group third-party commands by category"
                    })
                    .tooltip(if locale == UiLocale::ZhCn {
                        "仅收纳根菜单中的压缩、编辑器、传输与云盘、安全和开发工具。每组可单独修改或关闭。"
                    } else {
                        "Group root commands for archives, editors, transfers and cloud, security and development. Edit or disable each group separately."
                    })
                    .on_click(cx.listener(|studio, _, _, cx| {
                        let mut first = None;
                        studio.edit(cx, |settings| first = third_party::apply(settings));
                        if let Some(index) = first {
                            // Inserting before manual rules can change the row at index 0.
                            studio.clear_fields();
                            studio.select_native(index, cx);
                        }
                    })),
            )
            .child(
                Button::new("preset-less-common")
                    .small()
                    .secondary()
                    .label(if locale == UiLocale::ZhCn {
                        "收纳低频系统命令"
                    } else {
                        "Group less-used system commands"
                    })
                    .on_click(cx.listener(|studio, _, _, cx| {
                        let mut first = None;
                        studio.edit(cx, |settings| {
                            first = group_system_commands(&mut settings.core)
                        });
                        if let Some(index) = first {
                            studio.select_native(index, cx);
                        }
                    })),
            )
            .child(preset_button(
                "preset-sharing",
                t(Text::HideSharingPreset),
                &["授予访问权限", "Give access to"],
                Operation::Hide,
                cx,
            ))
            .child(preset_button(
                "preset-restore",
                t(Text::HideVersionsPreset),
                &["还原以前的版本", "Restore previous versions"],
                Operation::Hide,
                cx,
            ))
            .child(preset_button(
                "preset-tools",
                t(Text::GroupToolsPreset),
                &["7-Zip", "Git Bash Here", "Git GUI Here"],
                Operation::Group,
                cx,
            )),
    )
    .into_any_element()
}

fn display_parent(path: Option<&[String]>) -> String {
    match path {
        None => String::new(),
        Some([]) => "/".into(),
        Some(path) => path.join("\n"),
    }
}

fn parse_lines(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_parent(value: &str) -> Option<Vec<String>> {
    match value.trim() {
        "" => None,
        "/" => Some(Vec::new()),
        path => Some(parse_lines(path)),
    }
}

fn new_rule(title: Option<String>, operation: NativeOperation) -> NativeItemRule {
    NativeItemRule {
        id: new_rule_id("native"),
        enabled: true,
        verb: None,
        find: Vec::new(),
        parent_path: None,
        title,
        condition: MatchCondition::default(),
        operation,
    }
}

// Add individual editable root rules instead of an opaque global filter.
fn group_system_commands(config: &mut arem_core::AremConfig) -> Option<usize> {
    let zh = config.behavior.locale == UiLocale::ZhCn;
    let mut first = None;
    for verb in [
        "giveaccessto",
        "restore",
        "includeinlibrary",
        "casttodevice",
        "link",
        "wrench",
    ] {
        let Some(command) = arem_core::context::native_command(verb) else {
            continue;
        };
        let id = format!("more-system-{verb}");
        let index = if let Some(i) = config.native_rules.iter().position(|r| r.id == id) {
            i
        } else {
            let index = config.native_rules.len();
            config.native_rules.push(NativeItemRule {
                id,
                enabled: true,
                verb: Some(verb.into()),
                title: Some(command.label(config.behavior.locale).into()),
                find: Vec::new(),
                parent_path: Some(Vec::new()),
                condition: MatchCondition::default(),
                operation: NativeOperation::MoveToSubmenu {
                    submenu_title: if zh {
                        "更多系统选项"
                    } else {
                        "More Explorer Commands"
                    }
                    .into(),
                    submenu_icon: Some("folder".into()),
                },
            });
            index
        };
        first.get_or_insert(index);
    }
    first
}

fn preset_button(
    id: &'static str,
    label: &'static str,
    titles: &'static [&'static str],
    operation: Operation,
    cx: &Context<StudioView>,
) -> Button {
    Button::new(id)
        .small()
        .secondary()
        .label(label)
        .on_click(cx.listener(move |studio, _, _, cx| {
            let mut first = None;
            studio.edit(cx, |settings| {
                let operation_here = operation.new_operation(settings.core.behavior.locale);
                let defaults =
                    [UiLocale::ZhCn, UiLocale::EnUs].map(|locale| operation.new_operation(locale));
                let rules = &mut settings.core.native_rules;
                for &title in titles {
                    let index = if let Some(index) = rules.iter().position(|rule| {
                        rule.title.as_deref() == Some(title)
                            && defaults.contains(&rule.operation)
                            && rule.verb.is_none()
                            && rule.find.is_empty()
                            && rule.parent_path.is_none()
                            && rule.condition == MatchCondition::default()
                    }) {
                        rules[index].enabled = true;
                        index
                    } else {
                        let index = rules.len();
                        rules.push(new_rule(Some(title.into()), operation_here.clone()));
                        index
                    };
                    first.get_or_insert(index);
                }
            });
            if let Some(index) = first {
                studio.select_native(index, cx);
            }
        }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn find_lines_preserve_spaces_wildcards_exclusions_and_escapes() {
        assert_eq!(
            super::parse_lines("  压缩为“*.zip” \r\n\n Edit with ?ode\n !*test*\n\\!special "),
            ["压缩为“*.zip”", "Edit with ?ode", "!*test*", "\\!special"]
        );
    }

    #[test]
    fn system_group_is_idempotent_and_keeps_custom_edits_and_localized_verbs() {
        for locale in [arem_core::UiLocale::ZhCn, arem_core::UiLocale::EnUs] {
            let mut config = arem_core::AremConfig::default();
            config.behavior.locale = locale;
            super::group_system_commands(&mut config);
            assert_eq!(config.native_rules.len(), 6);
            for rule in &config.native_rules {
                assert_eq!(
                    arem_core::context::infer_verb(rule.title.as_ref().unwrap()),
                    rule.verb.as_deref()
                );
                assert_eq!(rule.parent_path, Some(vec![]));
            }
            config.native_rules[0].enabled = false;
            let before = config.clone();
            super::group_system_commands(&mut config);
            assert_eq!(before, config);
        }
    }

    #[test]
    fn parent_form_distinguishes_any_root_and_nested_titles() {
        for value in ["", "/", "verb:openwith\nA/B"] {
            let parsed = super::parse_parent(value);
            assert_eq!(super::display_parent(parsed.as_deref()), value);
        }
    }
}
