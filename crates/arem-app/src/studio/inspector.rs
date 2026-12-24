use super::*;
use crate::inspection::{self, Capture, Row};
use arem_core::{
    IpcRequest, IpcResponse, NativeItemRule, NativeOperation, NativeRuleExplanation, PIPE_NAME,
    ProbeReason, RuleLookupTrace, RuleMatchMode, RuleMatchOutcome, RuleMissReason,
    WhereExplanation, menu::matching_native_rules,
};
use arem_win::PipeClient;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod checks;

pub(super) struct Inspector {
    check: Option<checks::Check>,
    pub(super) capture: Option<Capture>,
    pub(super) snapshot: Option<MenuContext>,
    remote: Option<RemoteCapture>,
    remote_dirty: bool,
    selected: Option<usize>,
    filter: String,
    editing: Option<String>,
    show_lookup_explanation: bool,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            check: None,
            capture: None,
            snapshot: None,
            remote: None,
            remote_dirty: false,
            selected: None,
            filter: String::new(),
            editing: None,
            show_lookup_explanation: true,
        }
    }
}

#[derive(Clone)]
enum RemoteOutcome {
    Waiting,
    Captured(MenuContext),
    Cancelled,
    TimedOut,
    Failed(String),
}

struct RemoteCapture {
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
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
        self.cancel_remote();
        self.capture = None;
        self.filter.clear();
        self.editing = None;
    }

    pub(super) fn armed(&self) -> bool {
        self.capture.is_some() || self.remote.is_some()
    }

    pub(super) fn take_remote_dirty(&mut self) -> bool {
        std::mem::take(&mut self.remote_dirty)
    }

    /// Signals the polling thread and asks the resident runtime to drop any
    /// pending or completed snapshot immediately.
    pub(super) fn cancel_remote(&mut self) {
        if let Some(remote) = self.remote.take() {
            remote.cancel.store(true, Ordering::Release);
            if let Some(worker) = remote.worker {
                let _ = worker.join();
            }
            // Send only after the worker stopped, so a re-arm can never race an
            // older cancellation.
            cancel_runtime_now();
        }
    }

    /// Release-path variant that never blocks the UI thread while the process
    /// is shutting down. No new arm can follow, so the late cancel is safe.
    pub(super) fn cancel_remote_async(&mut self) {
        if let Some(remote) = self.remote.take() {
            remote.cancel.store(true, Ordering::Release);
            let _ = std::thread::Builder::new()
                .name("arem-inspector-release".into())
                .spawn(move || {
                    if let Some(worker) = remote.worker {
                        let _ = worker.join();
                    }
                    cancel_runtime_now();
                });
        }
    }
}

fn cancel_runtime_now() {
    let _ = PipeClient::request(PIPE_NAME, &IpcRequest::CancelInspector, 1_500);
}

fn remote_inspector_loop(cancel: Arc<AtomicBool>, outcome: Arc<Mutex<RemoteOutcome>>) {
    let publish = |value: RemoteOutcome| {
        *outcome.lock().unwrap_or_else(PoisonError::into_inner) = value;
    };
    let request = |request: IpcRequest| PipeClient::request(PIPE_NAME, &request, 1_500);
    if let Err(error) = request(IpcRequest::ArmInspector) {
        let _ = request(IpcRequest::CancelInspector);
        publish(RemoteOutcome::Failed(error.to_string()));
        return;
    }
    let deadline = Instant::now() + inspection::ARM_TIMEOUT;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            publish(RemoteOutcome::Cancelled);
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
        if cancel.load(Ordering::Acquire) {
            publish(RemoteOutcome::Cancelled);
            return;
        }
        match request(IpcRequest::TakeInspectorSnapshot) {
            Ok(IpcResponse::InspectorSnapshot {
                context: Some(context),
            }) => {
                if cancel.load(Ordering::Acquire) {
                    publish(RemoteOutcome::Cancelled);
                } else {
                    publish(RemoteOutcome::Captured(context));
                }
                return;
            }
            Ok(_) => {}
            Err(error) => {
                let _ = request(IpcRequest::CancelInspector);
                publish(RemoteOutcome::Failed(error.to_string()));
                return;
            }
        }
    }
    let _ = request(IpcRequest::CancelInspector);
    publish(RemoteOutcome::TimedOut);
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

fn format_parent_path(path: &[String]) -> String {
    if path.is_empty() {
        "顶层 / Root".to_owned()
    } else {
        path.join(" › ")
    }
}

fn format_scope(parent_scoped: bool, locale: UiLocale) -> &'static str {
    if locale == UiLocale::ZhCn {
        if parent_scoped {
            "分支作用域"
        } else {
            "全局"
        }
    } else if parent_scoped {
        "branch-scoped"
    } else {
        "global"
    }
}

fn format_match_mode(mode: &RuleMatchMode, locale: UiLocale) -> &'static str {
    let (zh, en) = match mode {
        RuleMatchMode::Verb => ("命令键 verb", "Command verb"),
        RuleMatchMode::Title => ("标题 title", "Title"),
        RuleMatchMode::FindGlob => ("通配 find", "Find glob"),
        RuleMatchMode::FindAndVerb => ("find + 命令键", "find + verb"),
        RuleMatchMode::FindAndTitle => ("find + 标题", "find + title"),
    };
    if locale == UiLocale::ZhCn { zh } else { en }
}

fn format_operation(operation: &NativeOperation, locale: UiLocale) -> &'static str {
    let (zh, en) = match operation {
        NativeOperation::Hide => ("隐藏", "Hide"),
        NativeOperation::Rename { .. } => ("重命名", "Rename"),
        NativeOperation::MoveToSubmenu { .. } => ("移动到子菜单", "Move to submenu"),
        NativeOperation::PromoteToTop => ("置顶", "Promote to top"),
        NativeOperation::PinToBottom => ("置底", "Pin to bottom"),
        NativeOperation::PlaceBefore { .. } => ("置于其前", "Place before"),
        NativeOperation::PlaceAfter { .. } => ("置于其后", "Place after"),
        NativeOperation::AddSeparator { .. } => ("分隔线", "Separator"),
    };
    if locale == UiLocale::ZhCn { zh } else { en }
}

fn format_verb_lookup(explanation: &NativeRuleExplanation, locale: UiLocale) -> String {
    let zh = locale == UiLocale::ZhCn;
    let none = if zh { "无" } else { "none" };
    let explicit = explanation.explicit_verb.as_deref().unwrap_or(none);
    let inferred = explanation.inferred_verb.as_deref().unwrap_or(none);
    let effective = explanation.effective_verb.as_deref().unwrap_or(none);
    let source = if explanation.explicit_verb.is_some() {
        if zh {
            "显式命令键"
        } else {
            "explicit shell key"
        }
    } else if explanation.inferred_verb.is_some() {
        if zh { "标题推断" } else { "title-inferred" }
    } else if zh {
        "无可用命令键"
    } else {
        "no command key"
    };
    if zh {
        format!("显式 {explicit} · 推断 {inferred} · 生效 {effective}（{source}）")
    } else {
        format!("Explicit {explicit} · inferred {inferred} · effective {effective} ({source})")
    }
}

fn format_miss_reason(reason: &RuleMissReason, locale: UiLocale) -> String {
    let zh = locale == UiLocale::ZhCn;
    match reason {
        RuleMissReason::MenuDisabled => {
            if zh {
                "菜单总开关已关闭".to_owned()
            } else {
                "Menu is disabled".to_owned()
            }
        }
        RuleMissReason::NativeItemsDisabled => {
            if zh {
                "行为设置已关闭原生项".to_owned()
            } else {
                "Native items are disabled by behavior".to_owned()
            }
        }
        RuleMissReason::RuleDisabled => {
            if zh {
                "规则已停用".to_owned()
            } else {
                "Rule is disabled".to_owned()
            }
        }
        RuleMissReason::InvalidFindPattern => {
            if zh {
                "通配 find 表达式无效".to_owned()
            } else {
                "Invalid find glob".to_owned()
            }
        }
        RuleMissReason::EmptySelector => {
            if zh {
                "规则没有命令键、标题或 find 选择器".to_owned()
            } else {
                "Rule has no verb, title or find selector".to_owned()
            }
        }
        RuleMissReason::ConditionNotMet => {
            if zh {
                "条件不匹配".to_owned()
            } else {
                "Condition not met".to_owned()
            }
        }
        RuleMissReason::AncestorHidden {
            depth,
            title,
            hidden_by_rule_index,
        } => {
            let by = match hidden_by_rule_index {
                Some(index) => {
                    if zh {
                        format!("隐藏规则 #{}", *index + 1)
                    } else {
                        format!("Hide rule #{}", *index + 1)
                    }
                }
                None => {
                    if zh {
                        "菜单过滤".to_owned()
                    } else {
                        "a menu filter".to_owned()
                    }
                }
            };
            if zh {
                format!("上级「{title}」（第 {} 层）已被{by}隐藏", *depth + 1)
            } else {
                format!(
                    "Ancestor \"{title}\" (depth {}) is hidden by {by}",
                    *depth + 1
                )
            }
        }
        RuleMissReason::ParentPathMismatch { expected, actual } => {
            let expected = format_parent_path(expected);
            let actual = format_parent_path(actual);
            if zh {
                format!("分支不匹配：需要「{expected}」，实际「{actual}」")
            } else {
                format!("Parent path mismatch: expected \"{expected}\", actual \"{actual}\"")
            }
        }
        RuleMissReason::FindMismatch => {
            if zh {
                "标题未匹配 find 通配".to_owned()
            } else {
                "Title did not match the find glob".to_owned()
            }
        }
        RuleMissReason::VerbMismatch {
            expected,
            actual,
            supplied_elsewhere,
        } => {
            let expected = if expected.trim().is_empty() {
                if zh { "空" } else { "empty" }
            } else {
                expected.as_str()
            };
            let actual = actual.as_deref().unwrap_or(if zh {
                "无显式命令键"
            } else {
                "no explicit verb"
            });
            let mut text = if zh {
                format!("命令键不匹配：需要 {expected}，实际 {actual}")
            } else {
                format!("Verb mismatch: expected {expected}, actual {actual}")
            };
            if *supplied_elsewhere {
                text.push_str(if zh {
                    "（该命令键已由同级其他项提供）"
                } else {
                    " (the verb is supplied by another sibling)"
                });
            }
            text
        }
        RuleMissReason::TitleMismatch { expected, actual } => {
            if zh {
                format!("标题不匹配：需要「{expected}」，实际「{actual}」")
            } else {
                format!("Title mismatch: expected \"{expected}\", actual \"{actual}\"")
            }
        }
    }
}

fn format_probe_reason(reason: ProbeReason, locale: UiLocale) -> &'static str {
    let (zh, en) = match reason {
        ProbeReason::Ok => ("正常", "OK"),
        ProbeReason::Disabled => ("文件条件探测已关闭", "File predicate probes are disabled"),
        ProbeReason::EmptyPath => ("路径为空", "Empty path"),
        ProbeReason::NetworkPath => (
            "网络路径不执行磁盘探测，已安全回退",
            "Network/UNC path skipped without blocking",
        ),
        ProbeReason::InvalidOrDevicePath => ("无效路径或设备路径", "Invalid or device path"),
        ProbeReason::NonFixedDrive => ("非固定磁盘不探测", "Non-fixed drive is not probed"),
        ProbeReason::ReparseAncestor => ("路径经过重解析点", "Reparse point in the path"),
        ProbeReason::NotFound => ("文件或目录不存在", "File or directory not found"),
        ProbeReason::PermissionDenied => ("无权读取该文件", "Permission denied"),
        ProbeReason::Timeout => ("探测超时已跳过", "Probe timed out and was skipped"),
        ProbeReason::Busy => ("探测通道繁忙，已跳过", "Probe was busy and was skipped"),
        ProbeReason::IoError => ("读取文件信息失败", "Could not read file metadata"),
    };
    if locale == UiLocale::ZhCn { zh } else { en }
}

fn format_where_probe(
    expr: &str,
    explanation: &WhereExplanation,
    locale: UiLocale,
) -> Option<String> {
    let zh = locale == UiLocale::ZhCn;
    let mut reasons: Vec<ProbeReason> = Vec::new();
    for probe in &explanation.probes {
        if probe.reason != ProbeReason::Ok && !reasons.contains(&probe.reason) {
            reasons.push(probe.reason);
        }
    }
    if reasons.is_empty() && explanation.error.is_none() {
        return None;
    }
    let mut parts = Vec::new();
    if !reasons.is_empty() {
        let list = reasons
            .iter()
            .map(|reason| {
                format!(
                    "{} ({})",
                    format_probe_reason(*reason, locale),
                    reason.code()
                )
            })
            .collect::<Vec<_>>()
            .join(if zh { "；" } else { "; " });
        parts.push(if zh {
            format!("探测回退：{list}")
        } else {
            format!("Probe fallback: {list}")
        });
    }
    if let Some(error) = &explanation.error {
        parts.push(if zh {
            format!("表达式错误：{}", error.message)
        } else {
            format!("Expression error: {}", error.message)
        });
    }
    Some(format!("where: {expr} · {}", parts.join(" · ")))
}

fn summarize_rule_explanation(trace: &RuleLookupTrace, locale: UiLocale) -> String {
    let zh = locale == UiLocale::ZhCn;
    let operation = format_operation(&trace.operation, locale);
    match &trace.outcome {
        RuleMatchOutcome::Matched {
            mode,
            parent_scoped,
            hit_order,
        } => {
            let scope = format_scope(*parent_scoped, locale);
            let mode = format_match_mode(mode, locale);
            if zh {
                format!("命中 #{hit_order} · {scope} · {mode} · {operation}")
            } else {
                format!("Hit #{hit_order} · {scope} · {mode} · {operation}")
            }
        }
        RuleMatchOutcome::ShadowedByHide {
            mode,
            parent_scoped,
            hide_rule_index,
            hide_rule_id,
        } => {
            let scope = format_scope(*parent_scoped, locale);
            let mode = format_match_mode(mode, locale);
            let hide = *hide_rule_index + 1;
            if zh {
                format!(
                    "已被前序隐藏规则 #{hide}（{hide_rule_id}）截断 · {scope} · {mode} · {operation}"
                )
            } else {
                format!(
                    "Shadowed by earlier Hide rule #{hide} ({hide_rule_id}) · {scope} · {mode} · {operation}"
                )
            }
        }
        RuleMatchOutcome::Unmatched { reason } => {
            let reason = format_miss_reason(reason, locale);
            if zh {
                format!("未命中 · {operation} · {reason}")
            } else {
                format!("Unmatched · {operation} · {reason}")
            }
        }
    }
}

fn explanation_subhead(title: &str, palette: StudioPalette) -> Div {
    div()
        .text_size(px(11.))
        .font_medium()
        .text_color(palette.subtle)
        .child(title.to_owned())
}

fn explanation_field(label: &str, value: String, palette: StudioPalette) -> Div {
    div()
        .flex()
        .items_start()
        .gap_2()
        .child(
            div()
                .w(px(108.))
                .flex_shrink_0()
                .text_xs()
                .text_color(palette.subtle)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(palette.text)
                .child(value),
        )
}

fn trace_header(trace: &RuleLookupTrace, locale: UiLocale) -> String {
    format!(
        "#{} · {} · {}",
        trace.rule_index + 1,
        trace.rule_id,
        format_operation(&trace.operation, locale)
    )
}

fn lookup_explanation_rows(
    explanation: &NativeRuleExplanation,
    config: &arem_core::AremConfig,
    snapshot: &MenuContext,
    locale: UiLocale,
    palette: StudioPalette,
    cx: &App,
) -> Vec<AnyElement> {
    let zh = locale == UiLocale::ZhCn;
    let mut rows: Vec<AnyElement> = Vec::new();

    let mut target = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(explanation_subhead(
            if zh {
                "目标查找字段"
            } else {
                "Target lookup fields"
            },
            palette,
        ))
        .child(explanation_field(
            if zh { "显示标题" } else { "Display title" },
            explanation.display_title.clone(),
            palette,
        ))
        .child(explanation_field(
            if zh { "原始标题" } else { "Raw caption" },
            explanation.raw_title.clone(),
            palette,
        ))
        .child(explanation_field(
            if zh { "父分支" } else { "Parent branch" },
            format_parent_path(&explanation.parent_path),
            palette,
        ))
        .child(explanation_field(
            if zh { "命令键" } else { "Command key" },
            format_verb_lookup(explanation, locale),
            palette,
        ));
    if let Some((depth, title, hidden_by)) = &explanation.ancestor_hidden {
        let by = hidden_by
            .map(|index| format!("#{}", index + 1))
            .unwrap_or_else(|| {
                if zh {
                    "菜单过滤".to_owned()
                } else {
                    "a menu filter".to_owned()
                }
            });
        let warning = if zh {
            format!(
                "警告：上级「{title}」（第 {} 层）已被 {by} 隐藏，其下规则不会执行",
                *depth + 1
            )
        } else {
            format!(
                "Warning: ancestor \"{title}\" (depth {}) is hidden by {by}; rules below it never run",
                *depth + 1
            )
        };
        target = target.child(div().text_xs().text_color(palette.warning).child(warning));
    }
    rows.push(setting_block(target).into_any_element());

    let matched = explanation
        .traces
        .iter()
        .filter(|trace| {
            matches!(
                &trace.outcome,
                RuleMatchOutcome::Matched { .. } | RuleMatchOutcome::ShadowedByHide { .. }
            )
        })
        .collect::<Vec<_>>();
    if !matched.is_empty() {
        let mut column = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(explanation_subhead(
                if zh {
                    "命中规则（按生效顺序）"
                } else {
                    "Matched rules (hit order)"
                },
                palette,
            ));
        for trace in matched {
            let shadowed = matches!(&trace.outcome, RuleMatchOutcome::ShadowedByHide { .. });
            column = column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(if shadowed {
                                palette.warning
                            } else {
                                palette.text
                            })
                            .child(trace_header(trace, locale)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(summarize_rule_explanation(trace, locale)),
                    ),
            );
        }
        rows.push(setting_block(column).into_any_element());
    }

    let unmatched = explanation
        .traces
        .iter()
        .filter(|trace| matches!(&trace.outcome, RuleMatchOutcome::Unmatched { .. }))
        .collect::<Vec<_>>();
    if !unmatched.is_empty() {
        let mut column = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(explanation_subhead(
                if zh {
                    "未匹配与不生效规则"
                } else {
                    "Unmatched and ineffective rules"
                },
                palette,
            ));
        for trace in unmatched {
            let mut item = div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.text)
                        .child(trace_header(trace, locale)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(summarize_rule_explanation(trace, locale)),
                );
            if matches!(
                &trace.outcome,
                RuleMatchOutcome::Unmatched {
                    reason: RuleMissReason::ConditionNotMet
                }
            ) && let Some(rule) = config.native_rules.get(trace.rule_index)
                && let Some(expr) = rule
                    .condition
                    .where_expr
                    .as_deref()
                    .map(str::trim)
                    .filter(|expr| !expr.is_empty())
            {
                let explained =
                    arem_core::explain_where(expr, snapshot, config.behavior.file_predicates);
                if let Some(detail) = format_where_probe(expr, &explained, locale) {
                    item = item.child(div().text_xs().text_color(palette.warning).child(detail));
                }
            }
            column = column.child(item);
        }
        rows.push(setting_block(column).into_any_element());
    }

    if rows.is_empty() {
        rows.push(
            setting_block(note(
                if zh {
                    "没有可解释的规则。"
                } else {
                    "No rules are available to explain."
                },
                cx,
            ))
            .into_any_element(),
        );
    }
    rows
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
        self.tab == Tab::Organize
            && self.organize_sub_tab == OrganizeSubTab::Inspect
            && self.inspector.snapshot.is_some()
    }

    pub(super) fn reset_capture(&mut self, arm: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.cancel_remote();
        self.inspector = Inspector::default();
        self.clear_fields();
        self.execute_preview = false;
        self.preview_log.clear();
        self.update_preview(true, window, cx);
        if arm {
            if self.state.read(cx).notify_resident {
                self.start_remote_capture(cx);
            } else {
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
        }
        cx.notify();
    }

    /// In editor mode Studio never owns `PIPE_NAME`. Arm the resident runtime
    /// and poll only while this window is alive; every exit path cancels the
    /// runtime copy.
    fn start_remote_capture(&mut self, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let outcome = Arc::new(Mutex::new(RemoteOutcome::Waiting));
        self.inspector.remote = Some(RemoteCapture {
            cancel: Arc::clone(&cancel),
            worker: None,
        });
        let worker_cancel = Arc::clone(&cancel);
        let worker_outcome = Arc::clone(&outcome);
        let worker = std::thread::Builder::new()
            .name("arem-inspector-poll".into())
            .spawn(move || remote_inspector_loop(worker_cancel, worker_outcome));
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                self.inspector.remote = None;
                AppState::report_notice(
                    &self.state,
                    NoticeLevel::Error,
                    Text::InspectorCaptureFailed,
                    error.to_string(),
                    cx,
                );
                return;
            }
        };
        if let Some(remote) = self.inspector.remote.as_mut() {
            remote.worker = Some(worker);
        }

        let timer = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            loop {
                timer.timer(Duration::from_millis(250)).await;
                let current = view.update(cx, |view, _| {
                    view.inspector
                        .remote
                        .as_ref()
                        .is_some_and(|remote| Arc::ptr_eq(&remote.cancel, &cancel))
                });
                if !current.unwrap_or(false) {
                    cancel.store(true, Ordering::Release);
                    break;
                }
                let outcome = outcome
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                match outcome {
                    RemoteOutcome::Waiting => {}
                    RemoteOutcome::Captured(context) => {
                        let _ = view.update(cx, |view, cx| {
                            if view
                                .inspector
                                .remote
                                .as_ref()
                                .is_some_and(|remote| Arc::ptr_eq(&remote.cancel, &cancel))
                            {
                                view.inspector.remote = None;
                                view.inspector.snapshot = Some(context);
                                view.inspector.remote_dirty = true;
                                view.clear_fields();
                                view.execute_preview = false;
                                view.preview_log.clear();
                                cx.notify();
                            }
                        });
                        break;
                    }
                    RemoteOutcome::Cancelled => {
                        let _ = view.update(cx, |view, cx| {
                            view.inspector.remote = None;
                            cx.notify();
                        });
                        break;
                    }
                    RemoteOutcome::TimedOut => {
                        let _ = view.update(cx, |view, cx| {
                            view.inspector.remote = None;
                            cx.notify();
                        });
                        break;
                    }
                    RemoteOutcome::Failed(error) => {
                        let _ = view.update(cx, |view, cx| {
                            view.inspector.remote = None;
                            AppState::report_notice(
                                &view.state,
                                NoticeLevel::Error,
                                Text::InspectorCaptureFailed,
                                error,
                                cx,
                            );
                        });
                        break;
                    }
                }
            }
        })
        .detach();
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
        if std::mem::take(&mut self.inspector.remote_dirty) {
            self.update_preview(true, window, cx);
        }
        let armed = self.inspector.armed();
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
            let mut rows: Vec<AnyElement> = Vec::new();
            if armed {
                rows.push(
                    setting_block(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded(px(9.))
                            .bg(palette.accent_soft)
                            .border_1()
                            .border_color(palette.accent.opacity(0.3))
                            .text_xs()
                            .font_medium()
                            .text_color(palette.accent)
                            .child(div().size(px(6.)).rounded_full().bg(palette.accent))
                            .child(t(Text::CaptureWaiting)),
                    )
                    .into_any_element(),
                );
            }
            rows.push(
                empty_state(
                    IconName::Search,
                    t(Text::InspectOriginal),
                    Some(t(Text::InspectorHelp).into()),
                    cx,
                )
                .into_any_element(),
            );
            return setting_group_with_header(
                t(Text::InspectOriginal),
                None,
                header_controls,
                rows,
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
                                AppState::report_notice(
                                    &view.state,
                                    NoticeLevel::Error,
                                    Text::PlaceBefore,
                                    Text::InspectDrag,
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
            l.child(empty_state(
                IconName::Search,
                t(Text::InspectNoMatch),
                None,
                cx,
            ))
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
        let explanation_toggle = switch(
            "lookup-explanation",
            if locale == UiLocale::ZhCn {
                "显示"
            } else {
                "Show"
            },
            self.inspector.show_lookup_explanation,
            |view, value, _, cx| {
                view.inspector.show_lookup_explanation = value;
                cx.notify();
            },
            cx,
        );
        let explanation_title = if locale == UiLocale::ZhCn {
            "查找条件与命中解释"
        } else {
            "Rule lookup explanation"
        };
        let explanation_rows = if self.inspector.show_lookup_explanation {
            match arem_core::explain_native_rules(&expanded.core, snapshot, &row.path) {
                Some(explanation) => lookup_explanation_rows(
                    &explanation,
                    &expanded.core,
                    snapshot,
                    locale,
                    palette,
                    cx,
                ),
                None => vec![
                    setting_block(note(
                        if locale == UiLocale::ZhCn {
                            "该行无法解释：路径已失效或不是普通菜单项。"
                        } else {
                            "This row cannot be explained: the path is stale or not a normal menu item."
                        },
                        cx,
                    ))
                    .into_any_element(),
                ],
            }
        } else {
            vec![
                setting_block(note(
                    if locale == UiLocale::ZhCn {
                        "查找解释已关闭。打开开关可查看每条规则的命中与未命中原因。"
                    } else {
                        "Lookup explanation is off. Turn it on to inspect every rule hit and miss."
                    },
                    cx,
                ))
                .into_any_element(),
            ]
        };
        content = content.child(setting_group_with_header(
            explanation_title,
            Some(
                (if locale == UiLocale::ZhCn {
                    "命令键、分支作用域、命中顺序与磁盘探测回退"
                } else {
                    "Selectors, branch scope, hit order and disk-probe fallbacks"
                })
                .into(),
            ),
            explanation_toggle,
            explanation_rows,
            cx,
        ));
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
    use super::{
        format_where_probe, inspection, matching_native_rules, move_rule, rule_for,
        summarize_rule_explanation,
    };
    use arem_core::{
        AremConfig, MatchCondition, MenuContext, MenuEngine, NativeItemRule, NativeMenuItem,
        NativeOperation, ProbeReason, RuleMatchOutcome, RuleMissReason, TargetKind, UiLocale,
        explain_native_rules, explain_where,
    };

    fn branch(id: u32, title: &str, child_id: u32, child: &str) -> NativeMenuItem {
        NativeMenuItem {
            command_id: id,
            title: title.into(),
            raw_title: title.into(),
            children: vec![NativeMenuItem {
                command_id: child_id,
                title: child.into(),
                raw_title: child.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn title_rule(id: &str, title: &str, operation: NativeOperation) -> NativeItemRule {
        NativeItemRule {
            id: id.into(),
            enabled: true,
            verb: None,
            title: Some(title.into()),
            find: Vec::new(),
            parent_path: None,
            condition: MatchCondition::default(),
            operation,
        }
    }

    fn rename(title: &str) -> NativeOperation {
        NativeOperation::Rename {
            new_title: title.into(),
            new_icon: None,
        }
    }

    #[test]
    fn parent_scoped_explanation_reports_hit_and_branch_mismatch_in_both_locales() {
        let snapshot = MenuContext {
            targets: vec![TargetKind::Directory, TargetKind::Multiple],
            native_items: vec![
                branch(10, "Branch A", 101, "压缩文件夹"),
                branch(20, "Branch B", 201, "压缩文件夹"),
            ],
            ..Default::default()
        };
        let config = AremConfig {
            native_rules: vec![NativeItemRule {
                parent_path: Some(vec!["Branch A".into()]),
                ..title_rule("rename-a", "压缩文件夹", rename("压缩文件夹 (A)"))
            }],
            ..Default::default()
        };
        let first = explain_native_rules(&config, &snapshot, &[0, 0]).unwrap();
        assert_eq!(
            first.traces[0].outcome,
            RuleMatchOutcome::Matched {
                mode: arem_core::RuleMatchMode::Title,
                parent_scoped: true,
                hit_order: 1,
            }
        );
        let second = explain_native_rules(&config, &snapshot, &[1, 0]).unwrap();
        assert_eq!(
            second.traces[0].outcome,
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::ParentPathMismatch {
                    expected: vec!["Branch A".into()],
                    actual: vec!["Branch B".into()],
                },
            }
        );

        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let line = summarize_rule_explanation(&first.traces[0], locale);
            assert!(line.contains("#1"), "{locale:?}: {line}");
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "分支作用域"
                } else {
                    "branch-scoped"
                }),
                "{locale:?}: {line}"
            );
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "标题 title"
                } else {
                    "Title"
                }),
                "{locale:?}: {line}"
            );

            let line = summarize_rule_explanation(&second.traces[0], locale);
            assert!(line.contains("Branch A"), "{locale:?}: {line}");
            assert!(line.contains("Branch B"), "{locale:?}: {line}");
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "分支不匹配"
                } else {
                    "Parent path mismatch"
                }),
                "{locale:?}: {line}"
            );
        }
    }

    #[test]
    fn shadowed_hide_is_flagged_with_the_blocking_rule_in_both_locales() {
        let snapshot = MenuContext {
            native_items: vec![NativeMenuItem {
                command_id: 1,
                title: "Rename".into(),
                raw_title: "Rename".into(),
                verb: Some("rename".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let config = AremConfig {
            native_rules: vec![
                title_rule("rename-first", "Rename", rename("Renamed")),
                NativeItemRule {
                    id: "hide".into(),
                    verb: Some("rename".into()),
                    title: None,
                    ..title_rule("hide", "unused", NativeOperation::Hide)
                },
                title_rule("promote", "Rename", NativeOperation::PromoteToTop),
            ],
            ..Default::default()
        };
        let explanation = explain_native_rules(&config, &snapshot, &[0]).unwrap();
        assert!(matches!(
            &explanation.traces[2].outcome,
            RuleMatchOutcome::ShadowedByHide { .. }
        ));
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let line = summarize_rule_explanation(&explanation.traces[2], locale);
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "已被前序隐藏规则 #2"
                } else {
                    "Shadowed by earlier Hide rule #2"
                }),
                "{locale:?}: {line}"
            );
            assert!(line.contains("hide"), "{locale:?}: {line}");
        }
    }

    #[test]
    fn disabled_rule_and_verb_mismatch_are_explained_in_both_locales() {
        let snapshot = MenuContext {
            native_items: vec![NativeMenuItem {
                command_id: 1,
                title: "Rename".into(),
                raw_title: "Rename".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let disabled = AremConfig {
            native_rules: vec![NativeItemRule {
                enabled: false,
                ..title_rule("disabled", "Rename", NativeOperation::Hide)
            }],
            ..Default::default()
        };
        let explanation = explain_native_rules(&disabled, &snapshot, &[0]).unwrap();
        assert_eq!(
            explanation.traces[0].outcome,
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::RuleDisabled,
            }
        );
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let line = summarize_rule_explanation(&explanation.traces[0], locale);
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "规则已停用"
                } else {
                    "Rule is disabled"
                }),
                "{locale:?}: {line}"
            );
        }

        let snapshot = MenuContext {
            native_items: vec![NativeMenuItem {
                command_id: 1,
                title: "Rename".into(),
                raw_title: "Rename".into(),
                verb: Some("copy".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let config = AremConfig {
            native_rules: vec![NativeItemRule {
                id: "wanted".into(),
                enabled: true,
                verb: Some("rename".into()),
                title: None,
                find: Vec::new(),
                parent_path: None,
                condition: MatchCondition::default(),
                operation: NativeOperation::PromoteToTop,
            }],
            ..Default::default()
        };
        let explanation = explain_native_rules(&config, &snapshot, &[0]).unwrap();
        assert_eq!(
            explanation.traces[0].outcome,
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::VerbMismatch {
                    expected: "rename".into(),
                    actual: Some("copy".into()),
                    supplied_elsewhere: false,
                },
            }
        );
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let line = summarize_rule_explanation(&explanation.traces[0], locale);
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "命令键不匹配"
                } else {
                    "Verb mismatch"
                }),
                "{locale:?}: {line}"
            );
            assert!(line.contains("rename") && line.contains("copy"), "{line}");
        }
    }

    #[test]
    fn condition_miss_explains_unc_probe_fallback_in_both_locales() {
        let snapshot = MenuContext {
            paths: vec![r"\\server\share\doc.txt".into()],
            targets: vec![TargetKind::File],
            native_items: vec![branch(10, "Branch A", 101, "压缩文件夹")],
            ..Default::default()
        };
        let expr = "file.exists(sel.item(0))";
        let config = AremConfig {
            native_rules: vec![NativeItemRule {
                condition: MatchCondition {
                    where_expr: Some(expr.into()),
                    ..Default::default()
                },
                ..title_rule("rename-a", "压缩文件夹", rename("压缩文件夹 (A)"))
            }],
            ..Default::default()
        };
        let explanation = explain_native_rules(&config, &snapshot, &[0, 0]).unwrap();
        assert_eq!(
            explanation.traces[0].outcome,
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::ConditionNotMet,
            }
        );
        let explained = explain_where(expr, &snapshot, true);
        assert!(
            explained
                .probes
                .iter()
                .any(|probe| probe.reason == ProbeReason::NetworkPath),
            "{:?}",
            explained.probes
        );
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let line = summarize_rule_explanation(&explanation.traces[0], locale);
            assert!(
                line.contains(if locale == UiLocale::ZhCn {
                    "条件不匹配"
                } else {
                    "Condition not met"
                }),
                "{locale:?}: {line}"
            );
            let note = format_where_probe(expr, &explained, locale).unwrap();
            assert!(note.contains("network_path"), "{locale:?}: {note}");
            assert!(
                note.contains(if locale == UiLocale::ZhCn {
                    "网络路径"
                } else {
                    "Network/UNC path"
                }),
                "{locale:?}: {note}"
            );
        }
    }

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
