use super::*;
use crate::inspection::{self, Capture, Row};
use arem_core::{NativeItemRule, NativeOperation, menu::matching_native_rules};

mod checks;

#[derive(Default)]
pub(super) struct Inspector {
    check: Option<checks::Check>,
    pub(super) capture: Option<Capture>,
    pub(super) snapshot: Option<MenuContext>,
    selected: Option<usize>,
    filter: String,
    editing: Option<String>,
}

impl Inspector {
    pub(super) fn receive(&mut self) -> bool {
        let Some(menu) = self.capture.as_ref().and_then(Capture::take) else {
            return false;
        };
        *self = Self {
            snapshot: Some(menu),
            ..Default::default()
        };
        true
    }

    pub(super) fn tab_changed(&mut self) {
        self.capture = None;
        self.filter.clear();
        self.editing = None;
    }
}

#[derive(Clone)]
struct DragEntry {
    index: usize,
    title: String,
}

impl Render for DragEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = StudioPalette::new(cx);
        div()
            .px_3()
            .py(px(5.))
            .rounded(px(7.))
            .bg(palette.raised)
            .border_1()
            .border_color(palette.accent)
            .text_xs()
            .font_medium()
            .text_color(palette.text)
            .child(self.title.clone())
    }
}

fn unique_verb<'a>(
    siblings: &'a [NativeMenuItem],
    index: usize,
    parent: Option<&NativeMenuItem>,
) -> Option<&'a str> {
    let verb = siblings.get(index)?.rule_verb(parent)?;
    (!siblings.iter().enumerate().any(|(i, item)| {
        i != index
            && !item.is_separator
            && item
                .rule_verb(parent)
                .is_some_and(|v| v.eq_ignore_ascii_case(verb))
    }))
    .then_some(verb)
}

fn rule_for(
    row: &Row<'_>,
    ctx: &MenuContext,
    operation: NativeOperation,
) -> Option<NativeItemRule> {
    if !row.unique
        || row
            .parents
            .iter()
            .any(|s| s.trim().to_ascii_lowercase().starts_with("verb:") || s.trim() == "/")
    {
        return None;
    }
    let (last, parents) = row.path.split_last()?;
    let mut siblings = ctx.native_items.as_slice();
    let mut parent = None;
    let mut parent_path = Vec::with_capacity(parents.len());
    for &i in parents {
        let ancestor = siblings.get(i)?;
        // Parent selectors use only global verbs. Do not infer generic
        // captions like "Folder" independently of the surrounding menu.
        parent_path.push(match unique_verb(siblings, i, None) {
            Some(verb) => format!("verb:{verb}"),
            None => ancestor.display_title(),
        });
        parent = Some(ancestor);
        siblings = &ancestor.children;
    }
    let verb = unique_verb(siblings, *last, parent);
    let title = row.item.display_title();
    Some(NativeItemRule {
        id: new_rule_id("inspect"),
        enabled: true,
        title: Some(title),
        verb: verb.map(str::to_owned),
        find: Vec::new(),
        parent_path: Some(parent_path),
        condition: Default::default(),
        operation,
    })
}

fn rule_identity<'a>(row: &Row<'a>, ctx: &'a MenuContext) -> Option<&'a str> {
    let (_, parents) = row.path.split_last()?;
    let mut siblings = ctx.native_items.as_slice();
    let mut parent = None;
    for &i in parents {
        let ancestor = siblings.get(i)?;
        parent = Some(ancestor);
        siblings = &ancestor.children;
    }
    row.item.rule_verb(parent)
}

fn match_hint(rule: Option<&NativeItemRule>, locale: UiLocale) -> &'static str {
    let (zh, en) = match rule {
        None => (
            "标题或路径不明确，无法生成唯一规则。",
            "Ambiguous title or path. No unique rule is available.",
        ),
        Some(rule) if rule.verb.is_some() => (
            "本层命令键唯一。资源管理器中的命令键由标题推断，无法确认扩展来源。",
            "Unique key at this level. Explorer keys are inferred from captions and cannot identify the publisher.",
        ),
        Some(_) => (
            "仅按本层标题匹配。语言或文件名变化可能导致规则失效。",
            "Title only at this level. A different language or file name may break the rule.",
        ),
    };
    if locale == UiLocale::ZhCn { zh } else { en }
}

fn section(
    config: &arem_core::AremConfig,
    ctx: &MenuContext,
    row: &Row<'_>,
) -> Option<arem_core::MenuPosition> {
    use arem_core::MenuPosition;
    let mut result = Some(MenuPosition::Middle);
    for rule in matching_native_rules(config, ctx, &row.path) {
        match rule.operation {
            NativeOperation::Hide => return None,
            NativeOperation::PromoteToTop => result = Some(MenuPosition::Top),
            NativeOperation::PinToBottom => result = Some(MenuPosition::Bottom),
            NativeOperation::MoveToSubmenu { .. } => result = None,
            _ => {}
        }
    }
    result
}

fn move_rule(
    config: &arem_core::AremConfig,
    ctx: &MenuContext,
    from: usize,
    to: usize,
) -> Option<NativeItemRule> {
    let rows = inspection::rows(ctx);
    let (src, dst) = (rows.get(from)?, rows.get(to)?);
    if from == to
        || !src.item.enabled
        || !dst.item.enabled
        || !dst.unique
        || src.parents != dst.parents
        || section(config, ctx, src)? != section(config, ctx, dst)?
    {
        return None;
    }
    rule_for(
        src,
        ctx,
        NativeOperation::PlaceBefore {
            title: dst.item.display_title(),
        },
    )
}

impl StudioView {
    pub(super) fn inspecting(&self) -> bool {
        self.tab == Tab::Inspect && self.inspector.snapshot.is_some()
    }

    pub(super) fn reset_capture(&mut self, arm: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector = Inspector::default();
        self.clear_fields();
        self.execute_preview = false;
        self.preview_log.clear();
        self.update_preview(true, window, cx);
        if arm {
            self.inspector.capture = Some(self.state.read(cx).inspection.arm());
            let timer = cx.background_executor().timer(inspection::ARM_TIMEOUT);
            cx.spawn(async move |view, cx| {
                timer.await;
                let _ = view.update(cx, |view, cx| {
                    if view
                        .inspector
                        .capture
                        .as_ref()
                        .is_some_and(Capture::expired)
                    {
                        view.inspector.capture = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn inspect_edit(&mut self, id: String, cx: &mut Context<Self>) {
        let rules = &self.state.read(cx).draft.core.native_rules;
        if let Some(index) = rules.iter().position(|r| r.id == id) {
            self.inspector.editing = Some(id);
            self.select_native(index, cx);
            cx.notify();
        }
    }

    fn inspect_add(&mut self, rule: NativeItemRule, cx: &mut Context<Self>) {
        let existing = self
            .state
            .read(cx)
            .draft
            .core
            .native_rules
            .iter()
            .enumerate()
            .find(|(_, r)| {
                r.parent_path == rule.parent_path
                    && r.verb == rule.verb
                    && r.title == rule.title
                    && r.find == rule.find
                    && r.condition == rule.condition
                    && r.operation == rule.operation
            });
        if let Some((index, existing)) = existing {
            let id = existing.id.clone();
            if !existing.enabled {
                self.edit(cx, |s| s.core.native_rules[index].enabled = true);
            }
            self.inspect_edit(id, cx);
            return;
        }
        let id = rule.id.clone();
        self.edit(cx, |settings| settings.core.native_rules.push(rule));
        self.inspect_edit(id, cx);
    }

    pub(super) fn inspector_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let t = |key: Text| key.get(locale);
        let palette = StudioPalette::new(cx);
        let armed = self.inspector.capture.is_some();
        let has_menu = self.inspector.snapshot.is_some();

        let status = if armed {
            status_badge(t(Text::InspectorStatusArmed), StatusTone::Warning, cx)
        } else if has_menu {
            status_badge(t(Text::InspectorStatusCaptured), StatusTone::Success, cx)
        } else {
            status_badge(t(Text::InspectorStatusIdle), StatusTone::Muted, cx)
        };

        let header_controls =
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(status)
                .child(
                    Button::new("capture-menu")
                        .small()
                        .primary()
                        .label(t(if armed {
                            Text::CancelCapture
                        } else {
                            Text::CaptureNext
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reset_capture(!armed, window, cx)
                        })),
                )
                .when(has_menu, |row| {
                    row.child(
                        Button::new("clear-snapshot")
                            .small()
                            .ghost()
                            .label(t(Text::ClearCapture))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_capture(false, window, cx)
                            })),
                    )
                });

        if !has_menu {
            let empty_body = setting_block(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(armed, |p| {
                        p.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .rounded(px(8.))
                                .bg(palette.accent_soft)
                                .border_1()
                                .border_color(palette.accent.opacity(0.3))
                                .text_xs()
                                .font_medium()
                                .text_color(palette.accent)
                                .child(div().size(px(6.)).rounded_full().bg(palette.accent))
                                .child(t(Text::CaptureWaiting)),
                        )
                    })
                    .child(note(t(Text::InspectorHelp), cx)),
            );
            return setting_group_with_header(
                t(Text::InspectOriginal),
                None,
                header_controls,
                vec![empty_body.into_any_element()],
                cx,
            );
        }

        let filter_block = setting_block(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.form_input(
                    FieldSpec::new(
                        "inspect-filter",
                        t(Text::InspectFilter),
                        &self.inspector.filter,
                    ),
                    window,
                    cx,
                    |view, value, cx| {
                        view.inspector.filter = value;
                        view.inspector.selected = None;
                        view.inspector.editing = None;
                        cx.notify();
                    },
                ))
                .child(note(t(Text::InspectDrag), cx)),
        );

        let snapshot = self.inspector.snapshot.as_ref().unwrap();
        let rows = inspection::rows(snapshot);
        let filter = self.inspector.filter.trim().to_lowercase();
        let mut list = div()
            .id("captured-list")
            .max_h(px(268.))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let mut any = false;
        for (index, row) in rows.iter().enumerate() {
            let title = row.item.display_title();
            let verb = rule_identity(row, snapshot).unwrap_or_default();
            if !filter.is_empty()
                && !title.to_lowercase().contains(&filter)
                && !verb.to_lowercase().contains(&filter)
                && !arem_core::context::native_command(verb).is_some_and(|command| {
                    command.label(locale).to_lowercase().contains(&filter)
                        || command
                            .category
                            .label(locale)
                            .to_lowercase()
                            .contains(&filter)
                })
            {
                continue;
            }
            if any {
                list = list.child(div().w_full().h(px(1.)).bg(palette.divider));
            }
            any = true;
            let active = self.inspector.selected == Some(index);
            let status_el: Option<AnyElement> = if !row.item.enabled {
                Some(
                    status_badge(t(Text::InspectDisabled), StatusTone::Muted, cx)
                        .into_any_element(),
                )
            } else if row.item.deferred && row.item.children.is_empty() {
                Some(
                    status_badge(t(Text::InspectUnloaded), StatusTone::Warning, cx)
                        .into_any_element(),
                )
            } else if !verb.is_empty() {
                Some(count_pill(verb.to_owned(), active, cx).into_any_element())
            } else {
                None
            };
            let drag = DragEntry {
                index,
                title: title.clone(),
            };
            let can_drag = row.unique && row.item.enabled;
            let entry = div()
                .id(("captured-item", index))
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(10. + row.parents.len() as f32 * 14.))
                .pr_3()
                .h(px(34.))
                .flex_shrink_0()
                .bg(if active {
                    palette.accent_soft.opacity(0.6)
                } else {
                    gpui_kit::transparent_black()
                })
                .cursor_pointer()
                .hover(move |s| {
                    if active {
                        s
                    } else {
                        s.bg(palette.hover.opacity(0.5))
                    }
                })
                .when(can_drag, |entry| {
                    entry
                        .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                        .drag_over::<DragEntry>(move |s, _, _, _| {
                            s.border_t_2().border_color(palette.accent)
                        })
                        .on_drop(cx.listener(move |view, drag: &DragEntry, _, cx| {
                            let Some(menu) = &view.inspector.snapshot else {
                                return;
                            };
                            if let Some(rule) = move_rule(
                                &view.state.read(cx).draft.expanded().core,
                                menu,
                                drag.index,
                                index,
                            ) {
                                view.inspector.selected = Some(drag.index);
                                view.inspect_add(rule, cx);
                            } else {
                                AppState::report(
                                    &view.state,
                                    Text::PlaceBefore,
                                    Text::InspectDrag,
                                    true,
                                    cx,
                                );
                            }
                        }))
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.inspector.selected = Some(index);
                    view.inspector.editing = None;
                    view.fields.retain(|key, _| key == "inspect-filter");
                    view.areas.clear();
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(3.))
                        .h(px(15.))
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
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(if row.item.enabled {
                            palette.text
                        } else {
                            palette.muted
                        })
                        .truncate()
                        .child(title),
                )
                .when_some(status_el, |row, badge| row.child(badge));
            list = list.child(entry);
        }
        let list = list.when(!any, |l| {
            l.child(setting_block(note(t(Text::InspectNoMatch), cx)))
        });

        let panel = setting_group_with_header(
            t(Text::InspectOriginal),
            None,
            header_controls,
            vec![filter_block.into_any_element(), list.into_any_element()],
            cx,
        );

        let mut content = div().flex().flex_col().gap_5().child(panel);
        let Some(row) = self.inspector.selected.and_then(|i| rows.get(i)) else {
            return content;
        };
        let title = row.item.display_title();
        let path = row
            .parents
            .iter()
            .cloned()
            .chain([title.clone()])
            .collect::<Vec<_>>()
            .join("  ›  ");
        let verb = rule_identity(row, snapshot).unwrap_or(t(Text::InspectTitle));
        let base_rule = rule_for(row, snapshot, NativeOperation::Hide);
        let identity = match arem_core::context::native_command(verb) {
            Some(command) => format!(
                "{}  ›  {}  ·  {verb}",
                command.category.label(locale),
                command.label(locale)
            ),
            None => verb.to_owned(),
        };

        let mut detail_rows: Vec<AnyElement> = vec![
            setting_block(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(note(row.item.raw_title.clone(), cx))
                    .child(note(identity, cx))
                    .child(note(match_hint(base_rule.as_ref(), locale), cx)),
            )
            .into_any_element(),
        ];

        let draft = &self.state.read(cx).draft;
        let config = &draft.core;
        let expanded = draft.expanded();
        let matched = matching_native_rules(&expanded.core, snapshot, &row.path);
        if !matched.is_empty() {
            let mut line = div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .items_center()
                .child(note(t(Text::InspectRule), cx));
            for (i, rule) in matched.iter().enumerate() {
                let id = rule.id.clone();
                if let Some(source) = draft.rule_source(&id) {
                    line = line.child(count_pill(format!("{source} / {id}"), false, cx));
                    continue;
                }
                line = line.child(
                    Button::new(("inspect-edit", i))
                        .small()
                        .secondary()
                        .label(id.clone())
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.inspect_edit(id.clone(), cx)),
                        ),
                );
            }
            detail_rows.push(setting_block(line).into_any_element());
        }
        if let Some(base) = base_rule {
            let choices = [
                (Text::Hide, NativeOperation::Hide),
                (
                    Text::Rename,
                    NativeOperation::Rename {
                        new_title: title,
                        new_icon: None,
                    },
                ),
                (
                    Text::MoveToSubmenu,
                    NativeOperation::MoveToSubmenu {
                        submenu_title: t(Text::Tools).into(),
                        submenu_icon: Some("folder".into()),
                    },
                ),
                (Text::PinTop, NativeOperation::PromoteToTop),
                (Text::PinBottom, NativeOperation::PinToBottom),
                (
                    Text::Separator,
                    NativeOperation::AddSeparator {
                        position: arem_core::SeparatorPosition::Before,
                    },
                ),
            ];
            let mut actions = div().flex().flex_wrap().gap(px(6.));
            for (i, (key, operation)) in choices.into_iter().enumerate() {
                let rule = NativeItemRule {
                    operation,
                    ..base.clone()
                };
                actions = actions.child(
                    Button::new(("inspect-add", i))
                        .small()
                        .secondary()
                        .label(t(key))
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.inspect_add(rule.clone(), cx)),
                        ),
                );
            }
            detail_rows.push(setting_block(actions).into_any_element());
        } else {
            detail_rows.push(setting_block(note(t(Text::InspectAmbiguous), cx)).into_any_element());
        }

        content = content.child(setting_group(path, None, detail_rows, cx));
        if let Some((index, rule)) = config
            .native_rules
            .iter()
            .enumerate()
            .find(|(_, r)| self.inspector.editing.as_ref() == Some(&r.id))
            .map(|(i, r)| (i, r.clone()))
        {
            content = content.child(self.native_detail(&rule, window, cx)).child(
                div().flex().justify_end().child(
                    Button::new("inspect-remove-rule")
                        .small()
                        .ghost()
                        .icon(IconName::Trash)
                        .label(t(Text::DeleteRule))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.delete_native(index, cx);
                            view.inspector.editing = None;
                            cx.notify();
                        })),
                ),
            );
        }
        content
    }
}

#[cfg(test)]
mod tests {
    use super::{inspection, matching_native_rules, move_rule, rule_for};
    use arem_core::{AremConfig, MenuContext, MenuEngine, NativeMenuItem, NativeOperation};
    #[test]
    fn scoped_rule_survives_localization_and_duplicate_keys_use_titles() {
        let mut menu = MenuContext::sample_background();
        let rule = rule_for(&inspection::rows(&menu)[1], &menu, NativeOperation::Hide).unwrap();
        assert_eq!(rule.verb.as_deref(), Some("view.large"));
        assert_eq!(rule.parent_path.as_ref().unwrap(), &["verb:eye"]);
        let mut config = AremConfig::default();
        config.native_rules.push(rule);
        let zh = MenuContext::sample_background_for(arem_core::UiLocale::ZhCn);
        assert_eq!(matching_native_rules(&config, &zh, &[0, 0]).len(), 1);
        assert!(matching_native_rules(&config, &zh, &[0, 1]).is_empty());
        let mut other = menu.native_items[0].clone();
        other.title = "Other".into();
        menu.native_items.push(other);
        let rows = inspection::rows(&menu);
        let rule = rule_for(&rows[1], &menu, NativeOperation::Hide).unwrap();
        assert_eq!(rule.parent_path.unwrap(), ["View"]);
        assert_eq!(
            rule_for(&rows[0], &menu, NativeOperation::Hide)
                .unwrap()
                .verb,
            None
        );
    }
    #[test]
    fn inspection_only_modifies_original_parent_and_can_reorder_siblings() {
        let leaf = |id, title: &str| NativeMenuItem {
            command_id: id,
            title: title.into(),
            ..Default::default()
        };
        let menu = MenuContext {
            native_items: vec![
                leaf(1, "Edit"),
                NativeMenuItem {
                    title: "Tools".into(),
                    children: vec![leaf(2, "Edit"), leaf(3, "Run")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut config = AremConfig::default();
        assert!(move_rule(&config, &menu, 2, 0).is_none());
        config
            .native_rules
            .push(move_rule(&config, &menu, 3, 2).unwrap());
        let resolved = MenuEngine::resolve(&config, &menu, None);
        let arem_core::ResolvedEntry::SubMenu(sub) = &resolved.entries[1] else {
            panic!()
        };
        assert!(matches!(&sub.children[0],arem_core::ResolvedEntry::Action(a) if a.title=="Run"));
        let rows = inspection::rows(&menu);
        config
            .native_rules
            .push(rule_for(&rows[2], &menu, NativeOperation::Hide).unwrap());
        assert_eq!(matching_native_rules(&config, &menu, &[1, 0]).len(), 1);
        assert!(matching_native_rules(&config, &menu, &[0]).is_empty());
        assert_eq!(
            MenuEngine::resolve(&config, &menu, None)
                .filter_flat("Edit")
                .len(),
            1
        );
    }
}
