use super::*;
use arem_core::MenuIconData;
use arem_core::menu::apps::{HiddenMenus, Scope, is_new, key};
use arem_win::registry::menu_catalog::MenuCatalogEntry;
use std::collections::BTreeMap;

#[derive(Default, Clone, Copy, PartialEq)]
enum Show {
    #[default]
    All,
    Allowed,
    Hidden,
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) catalog: Option<Vec<MenuCatalogEntry>>,
    busy: bool,
    scope: Scope,
    show: Show,
    query: String,
}

#[derive(Default)]
struct Row {
    captions: Vec<String>,
    seen: bool,
    icon: Option<arem_core::MenuIconData>,
    icon_hint: Option<String>,
}

pub(super) struct AppSummaryRow {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) on: bool,
    pub(super) icon: Option<MenuIconData>,
    pub(super) icon_hint: Option<String>,
}

fn inventory(
    scope: Scope,
    catalog: &[MenuCatalogEntry],
    snapshot: Option<&MenuContext>,
    hidden: &HiddenMenus,
) -> BTreeMap<String, Row> {
    let mut rows = BTreeMap::<String, Row>::new();
    for entry in catalog {
        if entry.scope == scope {
            let row = rows.entry(key(scope, &entry.title)).or_default();
            if !row.captions.contains(&entry.title) {
                row.captions.push(entry.title.clone());
            }
            if row.icon_hint.is_none() {
                row.icon_hint = entry.icon_hint.clone();
            }
        }
    }
    if let Some(ctx) = snapshot
        && let Some(root) = Scope::root(ctx)
    {
        let items = if scope == root {
            Some(&ctx.native_items)
        } else if scope == Scope::New && root == Scope::Background {
            ctx.native_items
                .iter()
                .find(|i| is_new(i))
                .map(|i| &i.children)
        } else {
            None
        };
        for item in items.into_iter().flatten() {
            if item.is_separator {
                continue;
            }
            let title = item.display_title();
            if title.trim().is_empty() || title.len() > 512 {
                continue;
            }
            let id = key(scope, &title);
            // System operations are handled by Native Rules. Do not offer
            // "New" itself, otherwise its lazy children become unreachable.
            if scope != Scope::New && !id.starts_with("app:") && item.effective_verb().is_some() {
                continue;
            }
            let row = rows.entry(id).or_default();
            if !row.seen {
                row.captions.clear();
            }
            row.seen = true;
            if row.icon.is_none() {
                row.icon = item.icon_rgba.clone();
            }
            if !row.captions.contains(&title) {
                row.captions.push(title);
            }
        }
    }
    // Hidden entries stay reversible even after uninstall or a different capture.
    for id in hidden.entries(scope) {
        rows.entry(id.clone()).or_default();
    }
    rows
}

fn name(id: &str, row: &Row) -> String {
    if id.starts_with("title:")
        && let Some(caption) = row.captions.first()
    {
        return caption.clone();
    }
    id.split_once(':').map_or(id, |(_, s)| s).to_owned()
}

impl StudioView {
    pub(super) fn top_file_apps(&self, cx: &App, limit: usize) -> Vec<AppSummaryRow> {
        let state = self.state.read(cx);
        let hidden = &state.draft.core.behavior.hidden_menus;
        let entries = inventory(
            Scope::Files,
            self.applications.catalog.as_deref().unwrap_or_default(),
            self.inspector.snapshot.as_ref(),
            hidden,
        );
        let blocked = hidden.entries(Scope::Files);
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by_cached_key(|(id, r)| (!r.seen, name(id, r).to_lowercase()));
        entries
            .into_iter()
            .take(limit)
            .map(|(id, row)| AppSummaryRow {
                label: name(&id, &row),
                on: !blocked.contains(&id),
                icon: row.icon,
                icon_hint: row.icon_hint,
                id,
            })
            .collect()
    }

    pub(super) fn app_preview_items(&self, cx: &App, limit: usize) -> Vec<AppSummaryRow> {
        self.top_file_apps(cx, limit)
    }

    pub(super) fn refresh_apps(&mut self, cx: &mut Context<Self>) {
        if self.applications.busy {
            return;
        }
        self.applications.busy = true;
        let work = cx
            .background_executor()
            .spawn(async { arem_win::registry::menu_catalog::candidates() });
        cx.spawn(async move |view, cx| {
            let list = work.await;
            let _ = view.update(cx, |studio, cx| {
                studio.applications.catalog = Some(list);
                studio.applications.busy = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn accept_app_capture(&mut self) {
        if let Some(ctx) = self.inspector.snapshot.as_ref()
            && let Some(scope) = Scope::root(ctx)
        {
            self.applications.scope = if scope == Scope::Background
                && ctx
                    .native_items
                    .iter()
                    .any(|i| is_new(i) && !i.children.is_empty())
            {
                Scope::New
            } else {
                scope
            };
        }
        self.applications.query.clear();
        self.applications.show = Show::All;
        self.editor_scroll.set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn applications_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.inspector.take_remote_dirty() {
            self.accept_app_capture();
            self.update_preview(true, window, cx);
        }
        let locale = self.locale(cx);
        let t = |zh: &'static str, en: &'static str| if locale == UiLocale::ZhCn { zh } else { en };
        let p = StudioPalette::new(cx);
        let scope = self.applications.scope;
        let show = self.applications.show;
        let query = self.applications.query.trim().to_lowercase();
        let filter = self.form_input(
            FieldSpec::new("apps-query", t("搜索", "Search"), &self.applications.query)
                .placeholder(t("应用或菜单项名称", "App or menu item")),
            window,
            cx,
            |view, value, cx| {
                view.applications.query = value;
                cx.notify();
            },
        );
        let snapshot = self.inspector.snapshot.as_ref();
        let state = self.state.read(cx);
        let can_capture = state.pipe.is_some() || state.notify_resident;
        let hidden = &state.draft.core.behavior.hidden_menus;
        let entries = inventory(
            scope,
            self.applications.catalog.as_deref().unwrap_or_default(),
            snapshot,
            hidden,
        );
        let total = entries.len();
        let blocked = hidden.entries(scope).clone();
        let allowed = total - blocked.len();
        let armed = self.inspector.armed();
        let title = if locale == UiLocale::ZhCn {
            format!("{allowed} 项允许显示 · {} 项已隐藏", blocked.len())
        } else {
            format!("{allowed} allowed · {} hidden", blocked.len())
        };
        let tabs = segmented_control(
            "apps-scope",
            &[
                (Scope::Files, t("文件和文件夹", "Files & folders")),
                (Scope::Background, t("桌面和空白处", "Desktop & background")),
                (Scope::New, t("新建菜单", "New menu")),
            ],
            scope,
            |view, next, _, cx| {
                view.applications.scope = next;
                view.applications.show = Show::All;
                view.applications.query.clear();
                view.fields.remove("apps-query");
                cx.notify();
            },
            cx,
        );
        let modes = segmented_control(
            "apps-show",
            &[
                (Show::All, t("全部", "All")),
                (Show::Allowed, t("允许", "Allowed")),
                (Show::Hidden, t("已隐藏", "Hidden")),
            ],
            show,
            |view, next, _, cx| {
                view.applications.show = next;
                cx.notify();
            },
            cx,
        );
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new("apps-refresh")
                    .small()
                    .disabled(self.applications.busy)
                    .label(if self.applications.busy {
                        t("读取中…", "Reading…")
                    } else {
                        t("刷新", "Refresh")
                    })
                    .on_click(cx.listener(|view, _, _, cx| view.refresh_apps(cx))),
            )
            .child(
                Button::new("apps-capture")
                    .small()
                    .primary()
                    .disabled(!can_capture)
                    .label(if armed {
                        Text::CancelCapture.get(locale)
                    } else {
                        Text::CaptureNext.get(locale)
                    })
                    .on_click(cx.listener(move |view, _, w, cx| view.reset_capture(!armed, w, cx))),
            )
            .when(snapshot.is_some(), |a| {
                a.child(
                    Button::new("apps-clear")
                        .small()
                        .ghost()
                        .label(Text::ClearCapture.get(locale))
                        .on_click(cx.listener(|v, _, w, cx| v.reset_capture(false, w, cx))),
                )
            });
        let hint = if !can_capture {
            t(
                "从 Arem 托盘打开 Studio 即可读取真实菜单。",
                "Open Studio from the Arem tray to capture live menus.",
            )
        } else if armed {
            t(
                "60 秒内打开一次右键菜单，查看新建项时请展开“新建”，再按 Esc。",
                "Right-click within 60 seconds. For new items expand New, then press Esc.",
            )
        } else if snapshot.is_some_and(|ctx| Scope::root(ctx).is_none()) {
            t(
                "该菜单不属于文件或空白处，请重新读取。",
                "Capture a file or background menu instead.",
            )
        } else if scope == Scope::New {
            t(
                "只管理系统“新建”的直接子项。读取时请先展开“新建”，再按 Esc。",
                "Only direct children of Windows New. Expand New before pressing Esc.",
            )
        } else {
            t(
                "检测项来自本机注册信息，可能不出现在每次右键中。读取实际菜单可补充项目和图标。",
                "Detected entries may vary by selection. Capture a menu to include its labels and icons.",
            )
        };
        let help = t(
            "按原始标题匹配。同名项一起切换，已有隐藏规则仍有效。",
            "Matching uses original labels. Identical labels switch together. Existing hide rules still apply.",
        );
        let controls = setting_block(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .justify_between()
                        .child(tabs)
                        .child(modes),
                )
                .child(filter)
                .child(note(hint, cx))
                .child(note(help, cx)),
        );
        let mut body = vec![controls.into_any_element()];
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by_cached_key(|(id, r)| (!r.seen, name(id, r).to_lowercase()));
        let row_hover = motion::HoverTracker::new("apps-list-hover", window, cx);
        let hovered_row = row_hover.hovered(cx);
        for (i, (id, row)) in entries.into_iter().enumerate() {
            let on = !blocked.contains(&id);
            let label = name(&id, &row);
            let detail = row.captions.join(" / ");
            if (show == Show::Hidden && on)
                || (show == Show::Allowed && !on)
                || (!query.is_empty()
                    && !label.to_lowercase().contains(&query)
                    && !detail.to_lowercase().contains(&query))
            {
                continue;
            }
            let icon = row
                .icon
                .as_ref()
                .and_then(|data| crate::icon_cache::native_icon(data, cx))
                .or_else(|| {
                    row.icon_hint
                        .as_deref()
                        .and_then(|hint| crate::icon_cache::app_icon(hint, window, cx))
                });
            let glyph_content = if let Some(icon) = icon {
                crate::icon_cache::app_icon_img(icon, 20.).into_any_element()
            } else {
                Icon::new(match id.as_str() {
                    "app:Git" => IconName::GitBranch,
                    "app:VS Code" => IconName::Code,
                    "app:Notepad++" => IconName::FileText,
                    "app:7-Zip" | "app:WinRAR" | "app:Bandizip" => IconName::Archive,
                    "app:百度网盘" | "app:OneDrive" | "app:夸克网盘" => IconName::Globe,
                    "app:火绒安全" => IconName::Shield,
                    _ if scope == Scope::New => IconName::File,
                    _ => IconName::AppWindow,
                })
                .size(px(16.))
                .text_color(p.muted)
                .into_any_element()
            };
            let glyph = div()
                .size(px(34.))
                .rounded(px(9.))
                .bg(p.surface_subtle)
                .border_1()
                .border_color(p.border)
                .shadow(pill_shadow(p.is_dark))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(glyph_content)
                .into_any_element();
            let source = if row.seen {
                t("实测", "Captured")
            } else if row.captions.is_empty() {
                t("已保存", "Saved")
            } else {
                t("检测到", "Detected")
            };
            let control = Switch::new(("app-toggle", i))
                .small()
                .checked(on)
                .color(p.accent)
                .accessibility_label(label.clone())
                .on_change(cx.listener(move |studio, value: &bool, _, cx| {
                    studio.edit(cx, |settings| {
                        let set = settings.core.behavior.hidden_menus.entries_mut(scope);
                        if *value {
                            set.remove(&id);
                        } else {
                            set.insert(id.clone());
                        }
                    });
                }));
            let mut row_div = div()
                .id(("apps-row", i))
                .relative()
                .px_4()
                .py_2()
                .min_h(px(42.))
                .flex()
                .items_center()
                .gap_3()
                .on_hover(row_hover.bind(i))
                .active(move |style| style.bg(p.accent.opacity(0.16)));
            if hovered_row == Some(i) {
                row_div = row_div.child(motion::hover_layer(
                    format!("apps-row-hover-{i}"),
                    p.hover.opacity(0.85),
                    px(0.),
                ));
            }
            body.push(
                row_div
                    .child(glyph)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(if on { p.text } else { p.muted })
                                    .child(label.clone()),
                            )
                            .when(!detail.is_empty() && detail != label, |d| {
                                d.child(note(detail, cx))
                            }),
                    )
                    .child(status_badge(
                        source,
                        if row.seen {
                            StatusTone::Success
                        } else {
                            StatusTone::Muted
                        },
                        cx,
                    ))
                    .child(control)
                    .into_any_element(),
            );
        }
        if body.len() == 1 {
            body.push(
                empty_state(
                    IconName::Search,
                    t("没有匹配项", "No matches"),
                    Some(
                        t(
                            "可切换筛选或读取一次实际右键菜单。",
                            "Change filters or capture a real menu.",
                        )
                        .into(),
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        let section = setting_group_with_header(title, None, actions, body, cx);
        div().child(self.search_section(SearchTarget::Applications, section))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MenuCatalogEntry, MenuContext, NativeMenuItem, Scope, Settings, TargetKind, inventory,
    };
    #[test]
    fn merge_verified_apps_and_keep_hidden_rows_recoverable() {
        let catalog = vec![
            MenuCatalogEntry {
                scope: Scope::Files,
                title: "Git Bash Here".into(),
                icon_hint: Some(r"C:\Program Files\Git\git-bash.exe".into()),
            },
            MenuCatalogEntry {
                scope: Scope::Background,
                title: "Other".into(),
                icon_hint: None,
            },
        ];
        let ctx = MenuContext {
            targets: vec![TargetKind::Directory],
            native_items: ["Git GUI Here", "Git Bash Here", "Git Bash Here", "Rename"]
                .into_iter()
                .map(|label| NativeMenuItem {
                    title: label.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut settings = Settings::default();
        assert!(!settings.to_toml().unwrap().contains("hidden_menus"));
        settings
            .core
            .behavior
            .hidden_menus
            .files
            .insert("title:uninstalled".into());
        let loaded = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
        let entries = inventory(
            Scope::Files,
            &catalog,
            Some(&ctx),
            &loaded.core.behavior.hidden_menus,
        );
        assert_eq!(entries.len(), 2);
        assert!(entries["app:Git"].seen);
        assert_eq!(entries["app:Git"].captions.len(), 2);
        assert_eq!(
            entries["app:Git"].icon_hint.as_deref(),
            Some(r"C:\Program Files\Git\git-bash.exe")
        );
        assert!(!entries["title:uninstalled"].seen);
        assert_eq!(loaded.core.native_rules, settings.core.native_rules);
    }
}
