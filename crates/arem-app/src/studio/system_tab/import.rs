use super::*;
use arem_core::NssConvertError;
use arem_runtime::settings::{ImportConflict, ImportItemKind};
use gpui_kit::Stateful;

impl StudioView {
    pub(super) fn import_disclosure(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let t = |text: Text| text.get(locale);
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
                                    Button::new("convert-nss")
                                        .small()
                                        .secondary()
                                        .label(t(Text::ConvertNss))
                                        .on_click(cx.listener(|studio, _, window, cx| {
                                            studio.convert_nss(window, cx)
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
                        .when_some(self.system.nss_report.as_ref(), |col, report| {
                            col.child(nss_report_card(report, locale, cx))
                        })
                        .when_some(preview_card, |col, card| col.child(card))
                        .when_some(summary_card, |col, card| col.child(card)),
                )
                .into_any_element(),
            )
        } else {
            None
        };
        disclosure_group(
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
        )
    }

    pub(super) fn export_bundle(&mut self, cx: &mut Context<Self>) {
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
                    Err(err) => AppState::report_notice(
                        &view.state,
                        NoticeLevel::Error,
                        Text::ExportBundle,
                        err,
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn export_toml(&self, cx: &mut Context<Self>) {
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
            Err(err) => AppState::report_notice(
                &self.state,
                NoticeLevel::Error,
                Text::CopyTomlFailed,
                err,
                cx,
            ),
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
                    self.system.nss_report = None;
                    cx.notify();
                }
            }
            Err(err) => AppState::report_notice(
                &self.state,
                NoticeLevel::Error,
                Text::GenerateTomlFailed,
                err.to_string(),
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
                        state.notify(
                            NoticeLevel::Info,
                            Text::TomlDraftLoaded,
                            Text::ReviewAndSave,
                            cx,
                        );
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

    fn convert_nss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.system.import.clone() else {
            return;
        };
        let source = input.read(cx).value();
        if source.trim().is_empty() {
            self.system.import_preview = None;
            self.system.nss_report = None;
            self.system.import_error = Some(Message::bilingual(|locale| match locale {
                UiLocale::ZhCn => "请先粘贴 Nilesoft Shell .nss 文本。".to_owned(),
                UiLocale::EnUs => "Paste Nilesoft Shell .nss text first.".to_owned(),
            }));
            cx.notify();
            return;
        }
        match convert_nss_source(&source) {
            Ok(conversion) => {
                let report = NssReport::from_conversion(&conversion);
                let summary = nss_summary_text(self.locale(cx), &report);
                let toml = conversion.toml;
                input.update(cx, |input, cx| input.set_value(toml, window, cx));
                self.system.nss_report = Some(report);
                self.system.import_error = None;
                self.preview_import(cx);
                self.state.update(cx, |state, cx| {
                    state.notify(NoticeLevel::Success, Text::NssConverted, summary, cx);
                });
                cx.notify();
            }
            Err(error) => {
                self.system.nss_report = None;
                self.system.import_preview = None;
                self.system.import_error = Some(nss_error_message(&error));
                cx.notify();
            }
        }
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
                state.notify(NoticeLevel::Success, Text::ImportToml, summary.clone(), cx);
            });
        } else {
            self.state.update(cx, |state, cx| {
                state.notify(NoticeLevel::Success, Text::ImportToml, summary.clone(), cx);
            });
        }
        self.system.import_preview = None;
        self.system.selected_import_items.clear();
        self.system.selected_import_native.clear();
        self.system.selected_import_modules.clear();
        self.system.last_import_summary = Some(summary);
        self.system.can_undo_last_import = changed;
        self.system.post_import_config = post_import_config;
        self.system.nss_report = None;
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

pub(super) fn convert_nss_source(source: &str) -> Result<NssConversion, NssConvertError> {
    arem_core::nss::convert_nss_to_toml(source)
}

pub(super) fn nss_summary_text(locale: UiLocale, report: &NssReport) -> String {
    match locale {
        UiLocale::ZhCn => format!(
            "已转换 .nss：{} 个自定义菜单项、{} 条原生规则，{} 条警告。",
            report.items,
            report.native_rules,
            report.warnings.len()
        ),
        UiLocale::EnUs => format!(
            "Converted .nss: {} custom items, {} native rules, {} warnings.",
            report.items,
            report.native_rules,
            report.warnings.len()
        ),
    }
}

pub(super) fn nss_warning_text(locale: UiLocale, warning: &NssWarning) -> String {
    match locale {
        UiLocale::ZhCn => format!(
            "第 {} 行 [{}]：{}",
            warning.line, warning.code, warning.message
        ),
        UiLocale::EnUs => format!(
            "Line {} [{}]: {}",
            warning.line, warning.code, warning.message
        ),
    }
}

fn nss_error_message(error: &NssConvertError) -> Message {
    Message::bilingual(|locale| match locale {
        UiLocale::ZhCn => format!("无法转换 .nss：{error}"),
        UiLocale::EnUs => format!("Could not convert .nss: {error}"),
    })
}

fn nss_report_card(report: &NssReport, locale: UiLocale, cx: &Context<StudioView>) -> Div {
    let palette = StudioPalette::new(cx);
    let zh = locale == UiLocale::ZhCn;
    let mut card = div()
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
                .text_xs()
                .font_semibold()
                .text_color(palette.text)
                .child(nss_summary_text(locale, report)),
        );
    if !report.warnings.is_empty() {
        let mut warnings = div().w_full().flex().flex_col().gap_1();
        for warning in report.warnings.iter().take(3) {
            warnings = warnings.child(
                div()
                    .text_size(px(10.))
                    .text_color(palette.muted)
                    .child(nss_warning_text(locale, warning)),
            );
        }
        if report.warnings.len() > 3 {
            let extra = report.warnings.len() - 3;
            warnings = warnings.child(div().text_size(px(10.)).text_color(palette.muted).child(
                if zh {
                    format!("…另有 {extra} 条警告，请手动检查。")
                } else {
                    format!("...and {extra} more warning(s) for manual review.")
                },
            ));
        }
        card = card.child(warnings);
    }
    card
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
