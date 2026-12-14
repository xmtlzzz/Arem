//! Explicit, read-only Studio check. Clearing the capture also drops its pending task.
use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use super::*;
use arem_core::context::native_title_key;
use arem_core::{AremConfig, MenuItemRule, ProbeReason, QuickActionTarget, RuleKind};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};
use windows::core::PCWSTR;

#[cfg(test)]
mod tests;

pub(super) struct Check {
    revision: u64,
    scroll: ScrollHandle,
    report: Option<Vec<(String, Option<usize>)>>,
    _task: Task<()>,
}

#[derive(Debug, PartialEq, Eq)]
enum Finding {
    Pair(usize, usize, Reason, Option<String>),
    Unmatched(usize),
    Missing(String, String),
    Suspect(String),
    ProbeIssue {
        rule_id: String,
        rule_title: String,
        path: String,
        reason: ProbeReason,
    },
    ExpressionIssue {
        rule_id: String,
        rule_title: String,
        path: String,
        message: String,
    },
}

#[derive(Debug, PartialEq, Eq, Hash, Copy, Clone)]
enum Reason {
    Duplicate,
    HideRename,
    Hidden,
    Title,
    Overridden,
}

// Use only provable inclusion. Arbitrary glob intersections and expressions
// require an actual shared match in the recorded menu.
fn covers(a: &NativeItemRule, b: &NativeItemRule) -> bool {
    let verb = |r: &NativeItemRule| r.verb.as_deref().unwrap_or("").trim().to_ascii_lowercase();
    let title = |r: &NativeItemRule| r.title.as_deref().map(native_title_key);
    (a.parent_path.is_none() || a.parent_path == b.parent_path)
        && (a.condition == Default::default() || a.condition == b.condition)
        && (a.find.is_empty() || a.find == b.find || a.find == ["*"])
        && ((a.verb.is_none() && a.title.is_none() && !a.find.is_empty())
            || (verb(a) == verb(b) && title(a) == title(b)))
}

// Return the affected rule first. A hide stops resolution. The last title,
// placement and separator each win independently. Relative moves compose.
fn conflict(rules: &[NativeItemRule], i: usize, j: usize, sample: Option<&str>) -> Option<Finding> {
    use NativeOperation::*;
    let (a, b) = (&rules[i], &rules[j]);
    let (ab, ba) = (covers(a, b), covers(b, a));
    let (affected, other, reason, proven) = match (&a.operation, &b.operation) {
        (x, y) if x == y && ab && ba => (j, i, Reason::Duplicate, true),
        (Hide, Rename { .. }) => (j, i, Reason::HideRename, ab),
        (Rename { .. }, Hide) => (i, j, Reason::HideRename, ba),
        (Hide, _) => (j, i, Reason::Hidden, ab),
        (_, Hide) => (i, j, Reason::Hidden, ba),
        (Rename { .. }, Rename { .. }) => (i, j, Reason::Title, ba),
        (
            PromoteToTop | PinToBottom | MoveToSubmenu { .. },
            PromoteToTop | PinToBottom | MoveToSubmenu { .. },
        )
        | (AddSeparator { .. }, AddSeparator { .. }) => (i, j, Reason::Overridden, ba),
        _ => return None,
    };
    let evidence = if proven {
        None
    } else {
        Some(sample?.to_owned())
    };
    Some(Finding::Pair(affected, other, reason, evidence))
}

fn explainable_probe(reason: ProbeReason) -> bool {
    matches!(
        reason,
        ProbeReason::NetworkPath
            | ProbeReason::PermissionDenied
            | ProbeReason::Timeout
            | ProbeReason::Busy
            | ProbeReason::Disabled
            | ProbeReason::NonFixedDrive
            | ProbeReason::ReparseAncestor
            | ProbeReason::InvalidOrDevicePath
            | ProbeReason::IoError
    )
}

fn check_where_expr(
    rule_id: &str,
    rule_title: &str,
    expr: &str,
    snapshot: &MenuContext,
    file_predicates: bool,
    out: &mut Vec<Finding>,
) {
    let explained = arem_core::explain_where(expr, snapshot, file_predicates);
    let fallback_path = snapshot.paths.first().cloned().unwrap_or_default();
    if let Some(error) = &explained.error {
        out.push(Finding::ExpressionIssue {
            rule_id: rule_id.to_owned(),
            rule_title: rule_title.to_owned(),
            path: fallback_path.clone(),
            message: error.message.clone(),
        });
    }
    let mut seen = HashSet::new();
    for probe in &explained.probes {
        if !explainable_probe(probe.reason) || !seen.insert((probe.reason, probe.path.clone())) {
            continue;
        }
        out.push(Finding::ProbeIssue {
            rule_id: rule_id.to_owned(),
            rule_title: rule_title.to_owned(),
            path: if probe.path.is_empty() {
                fallback_path.clone()
            } else {
                probe.path.clone()
            },
            reason: probe.reason,
        });
    }
}

fn check_custom_conditions(
    items: &[MenuItemRule],
    snapshot: &MenuContext,
    file_predicates: bool,
    out: &mut Vec<Finding>,
) {
    for item in items.iter().filter(|item| item.enabled) {
        if let Some(expr) = item
            .condition
            .where_expr
            .as_deref()
            .map(str::trim)
            .filter(|expr| !expr.is_empty())
        {
            let title = if item.title.trim().is_empty() {
                &item.id
            } else {
                &item.title
            };
            check_where_expr(&item.id, title, expr, snapshot, file_predicates, out);
        }
        check_custom_conditions(&item.children, snapshot, file_predicates, out);
    }
}

fn check_native_conditions(config: &AremConfig, snapshot: &MenuContext, out: &mut Vec<Finding>) {
    for rule in config.native_rules.iter().filter(|rule| rule.enabled) {
        if let Some(expr) = rule
            .condition
            .where_expr
            .as_deref()
            .map(str::trim)
            .filter(|expr| !expr.is_empty())
        {
            let title = rule
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty())
                .or_else(|| rule.verb.as_deref().filter(|verb| !verb.trim().is_empty()))
                .unwrap_or(&rule.id);
            check_where_expr(
                &rule.id,
                title,
                expr,
                snapshot,
                config.behavior.file_predicates,
                out,
            );
        }
    }
}

fn inspect(config: &AremConfig, snapshot: Option<&MenuContext>) -> Vec<Finding> {
    let mut out = Vec::new();
    let rules = &config.native_rules;
    let mut pairs = HashSet::new();
    let mut active = Vec::new();
    let mut reasons = HashSet::new();
    for (j, rule) in rules.iter().enumerate() {
        if !rule.enabled
            || arem_core::validate_native_find(&rule.find).is_err()
            || (rule.find.is_empty()
                && rule.verb.as_deref().unwrap_or("").trim().is_empty()
                && rule
                    .title
                    .as_deref()
                    .is_none_or(|s| native_title_key(s).is_empty()))
        {
            continue;
        }
        // Keep one example per cause, so a duplicate is still visible when
        // both copies also collide with a preceding hide.
        for &i in &active {
            if let Some(issue @ Finding::Pair(affected, _, reason, _)) = conflict(rules, i, j, None)
                && reasons.insert((affected, reason))
            {
                out.push(issue);
                pairs.insert((i, j));
            }
        }
        active.push(j);
    }
    if let Some(ctx) = snapshot {
        // Use the engine's verb precedence, title fallback and glob matcher,
        // but defer Hide so we can see selectors it would otherwise mask.
        let mut probe = AremConfig::default();
        let evaluation = arem_core::eval::Evaluation::new(ctx);
        let mut eligible = Vec::new();
        for &i in &active {
            if evaluation.matches_condition(&rules[i].condition) {
                eligible.push(i);
                let mut rule = rules[i].clone();
                rule.condition = Default::default();
                rule.operation = NativeOperation::PromoteToTop;
                probe.native_rules.push(rule);
            }
        }
        let indices: HashMap<_, _> = probe
            .native_rules
            .iter()
            .map(std::ptr::from_ref)
            .zip(eligible.iter().copied())
            .collect();
        let mut hits = HashSet::new();
        let mut hidden: Vec<(Vec<usize>, usize)> = Vec::new();
        let rows = inspection::rows(ctx);
        let partial = rows
            .iter()
            .any(|row| row.item.deferred && row.item.children.is_empty());
        let mut disabled_parent: Option<&[usize]> = None;
        for row in &rows {
            let item = row.item;
            disabled_parent = disabled_parent.filter(|path| row.path.starts_with(path));
            if !item.enabled && disabled_parent.is_none() {
                disabled_parent = Some(&row.path);
            }
            let name = row
                .parents
                .iter()
                .cloned()
                .chain([item.display_title()])
                .collect::<Vec<_>>()
                .join(" › ");
            if disabled_parent.is_none()
                && !item.deferred
                && item.children.is_empty()
                && !item.is_command()
                && !item.display_title().trim().is_empty()
                && item.effective_verb().is_none()
            {
                out.push(Finding::Suspect(name.clone()));
            }
            let mut previous = Vec::new();
            for rule in matching_native_rules(&probe, ctx, &row.path) {
                let j = indices[&std::ptr::from_ref(rule)];
                hits.insert(j);
                if let Some((_, i)) = hidden
                    .iter()
                    .find(|(path, _)| row.path.len() > path.len() && row.path.starts_with(path))
                {
                    if pairs.insert((*i, j)) {
                        out.push(Finding::Pair(j, *i, Reason::Hidden, Some(name.clone())));
                    }
                    continue;
                }
                for &i in &previous {
                    if pairs.contains(&(i, j)) {
                        break;
                    }
                    if let Some(issue) = conflict(rules, i, j, Some(&name)) {
                        out.push(issue);
                        pairs.insert((i, j));
                        break;
                    }
                }
                if rules[j].operation == NativeOperation::Hide && !item.children.is_empty() {
                    hidden.push((row.path.clone(), j));
                }
                previous.push(j);
            }
        }
        if !rows.is_empty() {
            for i in eligible {
                if !hits.contains(&i) && (!partial || rules[i].parent_path.as_deref() == Some(&[]))
                {
                    out.push(Finding::Unmatched(i));
                }
            }
        }
    }
    if let Some(ctx) = snapshot {
        check_custom_conditions(
            &config.items,
            ctx,
            config.behavior.file_predicates,
            &mut out,
        );
        check_native_conditions(config, ctx, &mut out);
    }
    check_items(&config.items, &mut out);
    for quick in config
        .quick_actions
        .iter()
        .filter(|q| q.enabled && config.behavior.show_quick_actions)
    {
        if let QuickActionTarget::Custom(action) = &quick.target {
            check_action(&quick.id, action, &mut out);
        }
    }
    out
}

fn check_items(items: &[MenuItemRule], out: &mut Vec<Finding>) {
    for item in items.iter().filter(|item| item.enabled) {
        match item.kind {
            RuleKind::SubMenu => check_items(&item.children, out),
            RuleKind::Item => {
                if let Some(action) = &item.action {
                    check_action(&item.id, action, out)
                }
            }
            _ => {}
        }
    }
}

fn check_action(id: &str, action: &ItemAction, out: &mut Vec<Finding>) {
    if let ItemAction::Launch { program, .. } = action
        && missing_program(program)
    {
        out.push(Finding::Missing(id.into(), program.clone()));
    }
}

fn literal_program(name: &str) -> bool {
    matches!(name.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
        && name.len() <= 4096
        && !name.contains(['@', '%', '$'])
        && Path::new(name).extension().is_some()
        && name[3..]
            .split(['\\', '/'])
            .all(|s| arem_core::create::validate_leaf(s).is_ok())
}

// No PATH lookup, mapped drives, junction traversal or execution. Access
// denied and other inconclusive errors are deliberately not "missing".
fn missing_program(program: &str) -> bool {
    if !literal_program(program) {
        return false;
    }
    let root = [program.as_bytes()[0] as u16, b':' as u16, b'\\' as u16, 0];
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 {
        return false;
    }
    let file = Path::new(program);
    for part in file.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match part.symlink_metadata() {
            Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => {
                return false;
            }
            Ok(meta) if part == file => return !meta.is_file(),
            Ok(_) => {}
            Err(err) => return err.kind() == std::io::ErrorKind::NotFound,
        }
    }
    false
}

impl Finding {
    fn describe(&self, draft: &Settings, rules: &[NativeItemRule]) -> (String, Option<usize>) {
        let zh = draft.core.behavior.locale == UiLocale::ZhCn;
        let label = |i: usize| {
            let id = &rules[i].id;
            match draft.rule_source(id) {
                Some(file) => format!("{file} / {id}"),
                None => format!("#{} {id}", i + 1),
            }
        };
        let editable = |i: usize| (i < draft.core.native_rules.len()).then_some(i);
        match self {
            Self::Pair(i, j, reason, example) => {
                let message = match (zh, reason) {
                    (true, Reason::Duplicate) => "重复规则",
                    (false, Reason::Duplicate) => "Duplicate rules",
                    (true, Reason::HideRename) => "隐藏与重命名冲突，隐藏优先",
                    (false, Reason::HideRename) => "Hide overrides rename",
                    (true, Reason::Hidden) => "被隐藏规则覆盖",
                    (false, Reason::Hidden) => "Masked by hide",
                    (true, Reason::Title) => "标题被后续重命名覆盖",
                    (false, Reason::Title) => "Title replaced by later rename",
                    (true, Reason::Overridden) => "被后续规则覆盖",
                    (false, Reason::Overridden) => "Overridden by later rule",
                };
                let mut text = format!("{message} · {} ← {}", label(*i), label(*j));
                if let Some(row) = example {
                    text.push_str(if zh {
                        " · 仅本次采集 "
                    } else {
                        " · This capture only · "
                    });
                    text.push_str(row);
                }
                (text, editable(*i).or_else(|| editable(*j)))
            }
            Self::Unmatched(i) => {
                let status = if zh {
                    "本次采集未匹配"
                } else {
                    "No match in this capture"
                };
                (format!("{status} · {}", label(*i)), editable(*i))
            }
            Self::Missing(id, path) => {
                let status = if zh {
                    "启动路径未找到程序"
                } else {
                    "No program at launch path"
                };
                (format!("{status} · {id} · {path}"), None)
            }
            Self::Suspect(row) => {
                let status = if zh {
                    "疑似残留项，未采集到有效命令 ID 或子菜单"
                } else {
                    "Possible leftover entry without a valid command ID or submenu"
                };
                (format!("{status} · {row}"), None)
            }
            Self::ProbeIssue {
                rule_id,
                rule_title,
                path,
                reason,
            } => {
                let status = if zh {
                    "文件条件探测已跳过"
                } else {
                    "File predicate probe skipped"
                };
                let location = if path.is_empty() {
                    String::new()
                } else {
                    format!(" · {path}")
                };
                let detail =
                    format_probe_reason(*reason, if zh { UiLocale::ZhCn } else { UiLocale::EnUs });
                (
                    format!(
                        "{status} · {rule_title} ({rule_id}){location} · {detail} ({})",
                        reason.code()
                    ),
                    None,
                )
            }
            Self::ExpressionIssue {
                rule_id,
                rule_title,
                path,
                message,
            } => {
                let status = if zh {
                    "条件表达式无效，已跳过该条件"
                } else {
                    "Invalid condition expression; the condition was skipped"
                };
                let location = if path.is_empty() {
                    String::new()
                } else {
                    format!(" · {path}")
                };
                (
                    format!("{status} · {rule_title} ({rule_id}){location} · {message}"),
                    None,
                )
            }
        }
    }
}

impl StudioView {
    fn check_rules(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let revision = state.revision;
        let draft = state.draft.clone();
        let menu = self.inspector.snapshot.clone();
        let work = cx.background_executor().spawn(async move {
            let expanded = draft.expanded();
            inspect(&expanded.core, menu.as_ref())
                .iter()
                .map(|f| f.describe(&draft, &expanded.core.native_rules))
                .collect::<Vec<_>>()
        });
        let task = cx.spawn(async move |view, cx| {
            let report = work.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(check) = &mut view.inspector.check
                    && check.revision == revision
                {
                    check.report = Some(report);
                    cx.notify();
                }
            });
        });
        self.inspector.check = Some(Check {
            revision,
            scroll: ScrollHandle::new(),
            report: None,
            _task: task,
        });
        cx.notify();
    }

    pub(in crate::studio) fn check_panel(&self, cx: &Context<Self>) -> Div {
        let zh = self.locale(cx) == UiLocale::ZhCn;
        let revision = self.state.read(cx).revision;
        let check = self
            .inspector
            .check
            .as_ref()
            .filter(|c| c.revision == revision);
        let busy = check.is_some_and(|c| c.report.is_none());
        let label = match (zh, busy) {
            (true, false) => "智能规则检查",
            (false, false) => "Check rules",
            (true, true) => "检查中…",
            (false, true) => "Checking…",
        };
        let hint = match (zh, self.inspector.snapshot.is_some()) {
            (true, true) => "检查启用的规则、本地程序路径和最近采集。单次采集无法确认软件已卸载。",
            (false, true) => {
                "Checks enabled rules, local programs and the last capture. One sample cannot confirm an uninstall."
            }
            (true, false) => {
                "检查启用的规则和本地程序路径。先在菜单检查器采集菜单，还可检查匹配和疑似残留项。"
            }
            (false, false) => {
                "Checks enabled rules and local programs. Capture a menu in Inspector to check matches and possible leftover entries."
            }
        };
        let panel = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("check-native")
                        .small()
                        .secondary()
                        .label(label)
                        .disabled(busy)
                        .on_click(cx.listener(|view, _, _, cx| view.check_rules(cx))),
                )
                .child(note(hint, cx).flex_1().min_w_0()),
        );
        let Some(Check {
            report: Some(report),
            scroll,
            ..
        }) = check
        else {
            return panel;
        };
        if report.is_empty() {
            return panel.child(note(
                if zh {
                    "在检查范围内未发现问题"
                } else {
                    "No issues found within check scope"
                },
                cx,
            ));
        }
        let mut list = div().flex().flex_col().gap_2();
        for (n, (message, edit)) in report.iter().enumerate() {
            let mut row = div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(note(message.clone(), cx).flex_1().min_w_0());
            if let Some(i) = *edit {
                row = row.child(
                    Button::new(("jump-native", n))
                        .small()
                        .ghost()
                        .label(if zh { "定位" } else { "Select" })
                        .on_click(cx.listener(move |studio, _, _, cx| {
                            if studio.state.read(cx).revision == revision {
                                studio.select_native(i, cx);
                            }
                        })),
                );
            }
            list = list.child(row);
        }
        panel.child(rule_list_viewport("check-results", list, scroll, px(192.)))
    }
}
