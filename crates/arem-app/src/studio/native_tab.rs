use arem_core::{MatchCondition, NativeItemRule, NativeOperation};

use super::*;
use crate::theme::semantic_icon;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Hide,
    Rename,
    Group,
    Top,
    Bottom,
}

impl Operation {
    const ALL: [Self; 5] = [
        Self::Hide,
        Self::Rename,
        Self::Group,
        Self::Top,
        Self::Bottom,
    ];

    fn of(operation: &NativeOperation) -> Self {
        match operation {
            NativeOperation::Hide => Self::Hide,
            NativeOperation::Rename { .. } => Self::Rename,
            NativeOperation::MoveToSubmenu { .. } => Self::Group,
            NativeOperation::PromoteToTop => Self::Top,
            NativeOperation::PinToBottom => Self::Bottom,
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
        }
    }

    fn label(self) -> Text {
        match self {
            Self::Hide => Text::Hide,
            Self::Rename => Text::Rename,
            Self::Group => Text::MoveToSubmenu,
            Self::Top => Text::PinTop,
            Self::Bottom => Text::PinBottom,
        }
    }
}

impl StudioView {
    pub(super) fn native_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = StudioPalette::new(cx);
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let config = &self.state.read(cx).draft.core;
        let mut quick = card(t(Text::QuickActions), cx).child(switch(
            "enable-quick-bar",
            t(Text::ShowQuickActions),
            config.behavior.show_quick_actions,
            |studio, value, _, cx| {
                studio.edit(cx, |settings| {
                    settings.core.behavior.show_quick_actions = value
                });
            },
            cx,
        ));
        for (index, action) in config.quick_actions.iter().enumerate() {
            let row = div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .bg(palette.base)
                .child(
                    Icon::new(semantic_icon(action.icon.as_deref()))
                        .size(px(16.))
                        .text_color(palette.accent),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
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
            let row = [
                (-1, IconName::ArrowUp, Text::MoveUp, index == 0),
                (
                    1,
                    IconName::ArrowDown,
                    Text::MoveDown,
                    index + 1 == config.quick_actions.len(),
                ),
            ]
            .into_iter()
            .fold(row, |row, (delta, icon, label, disabled)| {
                let id = if delta < 0 { "quick-up" } else { "quick-down" };
                row.child(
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
                )
            });
            quick = quick.child(row);
        }
        if config.quick_actions.is_empty() {
            quick = quick.child(
                Button::new("restore-quick-actions")
                    .small()
                    .ghost()
                    .label(t(Text::RestoreQuickActions))
                    .on_click(cx.listener(|studio, _, _, cx| {
                        studio.edit(cx, |settings| {
                            settings.core.quick_actions = arem_core::default_nilesoft_config_for(
                                settings.core.behavior.locale,
                            )
                            .quick_actions;
                        })
                    })),
            );
        }

        let selected = self
            .selected_native
            .and_then(|index| config.native_rules.get(index))
            .cloned();
        let count = config.native_rules.len();
        let mut list = div()
            .id("native-rule-list")
            .max_h(px(237.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();
        for (index, rule) in config.native_rules.iter().enumerate() {
            let active = self.selected_native == Some(index);
            let mut title = rule
                .title
                .as_deref()
                .or(rule.verb.as_deref())
                .unwrap_or(t(Text::UnconfiguredRule))
                .to_owned();
            if let Some(path) = &rule.parent_path {
                title = format!("{} / {title}", path.join(" / "));
            }
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(34.))
                    .rounded(px(6.))
                    .bg(if active {
                        palette.accent.opacity(0.12)
                    } else {
                        palette.base
                    })
                    .child(
                        div()
                            .id(("select-native", index))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |studio, _, _, cx| {
                                    studio.select_native(index, cx)
                                }),
                            )
                            .child(div().min_w_0().text_sm().truncate().child(title))
                            .child(
                                Tag::secondary()
                                    .rounded_full()
                                    .child(t(Operation::of(&rule.operation).label())),
                            ),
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
            list = list.child(note(t(Text::AddRuleHint), cx));
        }
        let active = self.selected_native.filter(|index| *index < count);
        let rules = card(t(Text::NativeMenus), cx)
            .child(switch(
                "show-native-items",
                t(Text::ShowNativeItems),
                config.behavior.show_native_items,
                |studio, checked, _, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.behavior.show_native_items = checked
                    });
                },
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("add-native-rule")
                            .small()
                            .ghost()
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
                    ),
            )
            .child(list);
        let presets = card(t(Text::RulePresets), cx).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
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
        );
        let mut content = div().flex().flex_col().gap_4().child(quick).child(rules);
        if let Some(rule) = selected {
            content = content.child(self.native_detail(&rule, window, cx));
        }
        content.child(presets)
    }

    fn select_native(&mut self, index: usize, cx: &mut Context<Self>) {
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

    fn delete_native(&mut self, index: usize, cx: &mut Context<Self>) {
        let count = self.state.read(cx).draft.core.native_rules.len();
        if index >= count {
            return;
        }
        self.edit(cx, |settings| {
            settings.core.native_rules.remove(index);
        });
        self.selected_native = (count > 1).then(|| index.min(count - 2));
        self.clear_fields();
    }

    fn change_native(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut NativeItemRule)) {
        if let Some(index) = self.selected_native {
            self.edit(cx, |settings| {
                if let Some(rule) = settings.core.native_rules.get_mut(index) {
                    change(rule);
                }
            });
        }
    }

    fn native_detail(
        &mut self,
        rule: &NativeItemRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
        let controls = choices(
            "native-operation",
            &Operation::ALL.map(|op| (op, t(op.label()))),
            Operation::of(&rule.operation),
            move |studio, operation, _, cx| {
                studio.change_native(cx, |rule| {
                    if Operation::of(&rule.operation) != operation {
                        rule.operation = operation.new_operation(locale);
                    }
                });
                studio.fields.remove("native-operation-title");
                studio.fields.remove("native-operation-icon");
            },
            cx,
        );
        let zh = locale == UiLocale::ZhCn;
        let mut details = card(t(Text::RuleDetails), cx)
            .child(
                self.form_input(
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
                ),
            )
            .child(
                self.form_input(
                    FieldSpec::new(
                        "native-verb",
                        t(Text::Verb),
                        rule.verb.as_deref().unwrap_or_default(),
                    )
                    .placeholder(t(Text::VerbExample)),
                    window,
                    cx,
                    |studio, verb, cx| studio.change_native(cx, |rule| rule.verb = optional(verb)),
                ),
            )
            .child(self.form_area(
                FieldSpec::new(
                    "native-parent-path",
                    if zh { "父菜单路径" } else { "Parent menu path" },
                    display_parent(rule.parent_path.as_deref()),
                ).placeholder("verb:openwith"),
                window, cx,
                |studio, value, cx| studio.change_native(cx, |rule| rule.parent_path = parse_parent(&value)),
            ))
            .child(note(if zh {
                "留空匹配所有层级，单独填 / 仅匹配根菜单。指定路径时，从外到内每行填写一层原始标题或 verb:openwith 这样的动词。"
            } else {
                "Leave blank for all levels or use / for the root. Enter one original title or verb such as verb:openwith per line, starting at the outermost menu."
            }, cx))
            .child(form_field(
                "native-target-types",
                t(Text::TargetTypes),
                target_chips(
                    "native-target",
                    &rule.condition.targets,
                    locale,
                    |studio, target, cx| {
                        studio.change_native(cx, |rule| {
                            toggle_target(&mut rule.condition.targets, target)
                        });
                    },
                    cx,
                ),
            ))
            .child(form_field(
                "native-rule-operation",
                t(Text::Operation),
                controls,
            ));
        let (title, icon, operation_name) = match &rule.operation {
            NativeOperation::Rename {
                new_title,
                new_icon,
            } => (new_title, new_icon, Text::NewTitle),
            NativeOperation::MoveToSubmenu {
                submenu_title,
                submenu_icon,
            } => (submenu_title, submenu_icon, Text::SubmenuTitle),
            _ => return details,
        };
        details = details
            .child(self.form_input(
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
            ))
            .child(self.form_input(
                FieldSpec::new(
                    "native-operation-icon",
                    t(Text::OptionalIconKey),
                    icon.as_deref().unwrap_or_default(),
                ),
                window,
                cx,
                |studio, value, cx| {
                    studio.change_native(cx, |rule| match &mut rule.operation {
                        NativeOperation::Rename { new_icon, .. } => *new_icon = optional(value),
                        NativeOperation::MoveToSubmenu { submenu_icon, .. } => {
                            *submenu_icon = optional(value)
                        }
                        _ => {}
                    })
                },
            ));
        details
    }
}

fn display_parent(path: Option<&[String]>) -> String {
    match path {
        None => String::new(),
        Some([]) => "/".into(),
        Some(path) => path.join("\n"),
    }
}

fn parse_parent(value: &str) -> Option<Vec<String>> {
    match value.trim() {
        "" => None,
        "/" => Some(Vec::new()),
        path => Some(
            path.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
    }
}

fn new_rule(title: Option<String>, operation: NativeOperation) -> NativeItemRule {
    NativeItemRule {
        id: new_rule_id("native"),
        enabled: true,
        verb: None,
        parent_path: None,
        title,
        condition: MatchCondition::default(),
        operation,
    }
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
    fn parent_form_distinguishes_any_root_and_nested_titles() {
        for value in ["", "/", "verb:openwith\nA/B"] {
            let parsed = super::parse_parent(value);
            assert_eq!(super::display_parent(parsed.as_deref()), value);
        }
    }
}
