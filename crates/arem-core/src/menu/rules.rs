//! Native rule matching and the Inspector share one verdict implementation.

use super::*;
use crate::context::{infer_rule_verb, native_title_key};

/// Which selector of a native rule identified a captured row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleMatchMode {
    /// An explicit or inferred verb selector.
    Verb,
    /// An exact display-title selector.
    Title,
    /// A `find` glob list without a verb or title fallback.
    FindGlob,
    /// A `find` glob list combined with a verb selector.
    FindAndVerb,
    /// A `find` glob list combined with a title selector.
    FindAndTitle,
}

/// The first condition that stopped a native rule from selecting a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleMissReason {
    /// The whole menu is disabled.
    MenuDisabled,
    /// Captured native rows are disabled by behavior.
    NativeItemsDisabled,
    /// The rule itself is disabled.
    RuleDisabled,
    /// The `find` list does not compile or is empty after normalization.
    InvalidFindPattern,
    /// The rule has no verb, no title and no `find` list.
    EmptySelector,
    /// The rule's condition does not match this click.
    ConditionNotMet,
    /// A row on the path is hidden before any rule can run. For the target row
    /// itself this reports a captured-menu filter hiding it.
    AncestorHidden {
        /// Depth of the hidden row, zero for a root row.
        depth: usize,
        /// Display title of the hidden row.
        title: String,
        /// Matching `Hide` rule, or `None` when a captured-menu filter hides it.
        hidden_by_rule_index: Option<usize>,
    },
    /// The rule is scoped to a different parent path.
    ParentPathMismatch {
        /// Full original parent path the rule requires.
        expected: Vec<String>,
        /// Full original parent path of the explained row.
        actual: Vec<String>,
    },
    /// The `find` list did not match the normalized display title.
    FindMismatch,
    /// The verb selector did not match an explicit or inferred verb.
    VerbMismatch {
        /// Verb the rule asked for.
        expected: String,
        /// Explicit verb of the row, if the shell supplied one.
        actual: Option<String>,
        /// Another row at this level already supplies the wanted verb.
        supplied_elsewhere: bool,
    },
    /// The exact title selector did not match the row.
    TitleMismatch {
        /// Title the rule asked for.
        expected: String,
        /// Display title of the explained row.
        actual: String,
    },
}

/// Explained result of one native rule against one captured row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleMatchOutcome {
    /// The rule applies to the row.
    Matched {
        mode: RuleMatchMode,
        /// The rule is scoped with a full `parent_path`.
        parent_scoped: bool,
        /// 1-based position among the effective hits for this row.
        hit_order: usize,
    },
    /// The rule applies, but an earlier `Hide` rule already removed this row.
    ShadowedByHide {
        mode: RuleMatchMode,
        parent_scoped: bool,
        hide_rule_index: usize,
        hide_rule_id: String,
    },
    /// The rule does not apply, for the reported reason.
    Unmatched { reason: RuleMissReason },
}

/// One native rule considered while explaining a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleLookupTrace {
    /// Index in `AremConfig::native_rules`.
    pub rule_index: usize,
    pub rule_id: String,
    pub operation: NativeOperation,
    pub outcome: RuleMatchOutcome,
}

/// Why a captured native row is or is not modified by `native_rules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeRuleExplanation {
    /// Label Explorer displays, after decoding mnemonics.
    pub display_title: String,
    /// Unmodified label captured from the shell.
    pub raw_title: String,
    /// Full original parent path, from the root, using display titles.
    pub parent_path: Vec<String>,
    /// Verb supplied by the shell for this row, if any.
    pub explicit_verb: Option<String>,
    /// Verb inferred from the label and original parent for rule selectors.
    pub inferred_verb: Option<String>,
    /// `explicit_verb`, falling back to `inferred_verb`.
    pub effective_verb: Option<String>,
    /// First hidden row on this path: depth, display title and hiding rule.
    pub ancestor_hidden: Option<(usize, String, Option<usize>)>,
    /// One trace per configured rule, in configuration order.
    pub traces: Vec<RuleLookupTrace>,
}

pub(super) struct ActiveRule<'a> {
    index: usize,
    pub(super) rule: &'a NativeItemRule,
    find: find::TitleFilter,
    title_key: Option<String>,
}

pub(super) fn active_native_rules<'a>(
    config: &'a AremConfig,
    evaluation: &Evaluation<'_>,
) -> Vec<ActiveRule<'a>> {
    config
        .native_rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.enabled && evaluation.matches_condition(&rule.condition))
        .filter_map(|(index, rule)| {
            Some(ActiveRule {
                index,
                rule,
                find: find::TitleFilter::compile(&rule.find).ok()?,
                title_key: rule.title.as_deref().map(native_title_key),
            })
        })
        .collect()
}

fn verb_supplied(items: &[NativeMenuItem], rule: &NativeItemRule) -> bool {
    // A fallback label must not also edit an unrelated sibling when the
    // requested verb is already present at this level.
    rule.verb.as_deref().map(verb_name).is_some_and(|wanted| {
        items.iter().any(|item| {
            !item.is_separator
                && item
                    .explicit_verb()
                    .is_some_and(|actual| wanted.eq_ignore_ascii_case(actual))
        })
    })
}

pub(super) fn level_rules<'r, 'a>(
    items: &[NativeMenuItem],
    rules: &'r [ActiveRule<'a>],
    parents: &[&NativeMenuItem],
) -> Vec<(&'r ActiveRule<'a>, bool)> {
    // Scope once per level, before any display-only renaming or regrouping.
    rules
        .iter()
        .filter(|active| {
            active
                .rule
                .parent_path
                .as_deref()
                .is_none_or(|path| parent_path_matches(path, parents))
        })
        .map(|active| (active, verb_supplied(items, active.rule)))
        .collect()
}

/// Rules selecting one row, in configuration order, stopping after the first
/// effective `Hide` exactly like menu resolution does.
fn rule_hits<'r, 'a>(
    items: &[NativeMenuItem],
    rules: &'r [ActiveRule<'a>],
    parents: &[&NativeMenuItem],
    item: &NativeMenuItem,
    title: &str,
) -> Vec<&'r ActiveRule<'a>> {
    let normalized = std::cell::OnceCell::new();
    let mut hits = Vec::new();
    for (active, supplied) in level_rules(items, rules, parents) {
        if native_matches(
            active,
            item,
            title,
            &normalized,
            supplied,
            parents.last().copied(),
        ) {
            hits.push(active);
            if active.rule.operation == NativeOperation::Hide {
                break;
            }
        }
    }
    hits
}

/// Rules matching an original snapshot row, in application order. Indices
/// include separators and precede all reordering, renaming and grouping.
/// A hidden ancestor prevents any rules on its descendants from running.
pub fn matching_native_rules<'a>(
    config: &'a AremConfig,
    ctx: &MenuContext,
    path: &[usize],
) -> Vec<&'a NativeItemRule> {
    if !config.enabled || !config.behavior.show_native_items || path.is_empty() {
        return Vec::new();
    }
    let rules = active_native_rules(
        config,
        &Evaluation::with_file_predicates(ctx, config.behavior.file_predicates),
    );
    let filter = apps::Filter::new(&config.behavior.hidden_menus, ctx);
    let mut parents = Vec::new();
    let mut items = ctx.native_items.as_slice();
    for (depth, &index) in path.iter().enumerate() {
        let Some(item) = items.get(index).filter(|item| !item.is_separator) else {
            return Vec::new();
        };
        let title = item.display_title();
        if let Some((scope, set)) = filter.and_then(|f| f.level(&parents))
            && set.contains(&apps::key(scope, &title))
        {
            return Vec::new();
        }
        let matched = rule_hits(items, &rules, &parents, item, &title);
        if depth + 1 == path.len() {
            return matched.into_iter().map(|active| active.rule).collect();
        }
        if matched
            .last()
            .is_some_and(|active| active.rule.operation == NativeOperation::Hide)
        {
            return Vec::new();
        }
        parents.push(item);
        items = &item.children;
    }
    Vec::new()
}

/// Explain every configured native rule against one captured row.
///
/// The verdicts mirror [`matching_native_rules`]: the same `find` globs,
/// parent-path scoping, supplied-verb precedence and `Hide` short-circuit.
/// Rules that would still match after an earlier effective `Hide` are reported
/// as [`RuleMatchOutcome::ShadowedByHide`] instead of being dropped, and a row
/// hidden by captured-menu filters or by a `Hide` rule is reported through
/// [`RuleMissReason::AncestorHidden`].
///
/// Returns `None` when `path` does not name a non-separator row in `ctx`.
pub fn explain_native_rules(
    config: &AremConfig,
    ctx: &MenuContext,
    path: &[usize],
) -> Option<NativeRuleExplanation> {
    if path.is_empty() {
        return None;
    }
    let evaluation = Evaluation::with_file_predicates(ctx, config.behavior.file_predicates);
    let rules = active_native_rules(config, &evaluation);
    let mut active_by_index = vec![None; config.native_rules.len()];
    for active in &rules {
        active_by_index[active.index] = Some(active);
    }
    let filter = apps::Filter::new(&config.behavior.hidden_menus, ctx);
    let mut parents: Vec<&NativeMenuItem> = Vec::new();
    let mut items = ctx.native_items.as_slice();
    let mut hidden = None;
    let mut target = None;
    for (depth, &index) in path.iter().enumerate() {
        let item = items.get(index).filter(|item| !item.is_separator)?;
        let title = item.display_title();
        let is_target = depth + 1 == path.len();
        if hidden.is_none() {
            let filtered = filter
                .and_then(|filter| filter.level(&parents))
                .is_some_and(|(scope, set)| set.contains(&apps::key(scope, &title)));
            if filtered {
                hidden = Some((depth, title.clone(), None));
            } else if !is_target
                && let Some(hit) = rule_hits(items, &rules, &parents, item, &title)
                    .into_iter()
                    .find(|active| active.rule.operation == NativeOperation::Hide)
            {
                hidden = Some((depth, title.clone(), Some(hit.index)));
            }
        }
        if is_target {
            target = Some((item, title));
            break;
        }
        parents.push(item);
        items = &item.children;
    }
    let (item, display_title) = target?;
    let global = if !config.enabled {
        Some(RuleMissReason::MenuDisabled)
    } else if !config.behavior.show_native_items {
        Some(RuleMissReason::NativeItemsDisabled)
    } else {
        None
    };
    let actual_parents = parents
        .iter()
        .map(|parent| parent.display_title())
        .collect::<Vec<_>>();
    let normalized = std::cell::OnceCell::new();
    let mut traces = Vec::with_capacity(config.native_rules.len());
    let mut hit_order = 0;
    let mut shadow: Option<(usize, String)> = None;
    for (rule_index, rule) in config.native_rules.iter().enumerate() {
        let outcome = if let Some(reason) = &global {
            RuleMatchOutcome::Unmatched {
                reason: reason.clone(),
            }
        } else if let Some(reason) = rule_precondition(rule, &evaluation) {
            RuleMatchOutcome::Unmatched { reason }
        } else if let Some((depth, title, hidden_by)) = &hidden {
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::AncestorHidden {
                    depth: *depth,
                    title: title.clone(),
                    hidden_by_rule_index: *hidden_by,
                },
            }
        } else if !rule
            .parent_path
            .as_deref()
            .is_none_or(|expected| parent_path_matches(expected, &parents))
        {
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::ParentPathMismatch {
                    expected: rule.parent_path.clone().unwrap_or_default(),
                    actual: actual_parents.clone(),
                },
            }
        } else if let Some(active) = active_by_index[rule_index] {
            let supplied = verb_supplied(items, rule);
            match rule_verdict(
                active,
                item,
                &display_title,
                &normalized,
                supplied,
                parents.last().copied(),
            ) {
                RuleVerdict::Match(mode) => {
                    let parent_scoped = rule.parent_path.is_some();
                    if let Some((hide_rule_index, hide_rule_id)) = &shadow {
                        RuleMatchOutcome::ShadowedByHide {
                            mode,
                            parent_scoped,
                            hide_rule_index: *hide_rule_index,
                            hide_rule_id: hide_rule_id.clone(),
                        }
                    } else {
                        hit_order += 1;
                        if rule.operation == NativeOperation::Hide {
                            shadow = Some((rule_index, rule.id.clone()));
                        }
                        RuleMatchOutcome::Matched {
                            mode,
                            parent_scoped,
                            hit_order,
                        }
                    }
                }
                RuleVerdict::FindMismatch => RuleMatchOutcome::Unmatched {
                    reason: RuleMissReason::FindMismatch,
                },
                RuleVerdict::VerbMismatch => RuleMatchOutcome::Unmatched {
                    reason: RuleMissReason::VerbMismatch {
                        expected: rule
                            .verb
                            .as_deref()
                            .map(verb_name)
                            .filter(|verb| !verb.is_empty())
                            .unwrap_or_default()
                            .to_owned(),
                        actual: item.explicit_verb().map(str::to_owned),
                        supplied_elsewhere: supplied,
                    },
                },
                RuleVerdict::TitleMismatch => RuleMatchOutcome::Unmatched {
                    reason: RuleMissReason::TitleMismatch {
                        expected: rule.title.clone().unwrap_or_default(),
                        actual: display_title.clone(),
                    },
                },
            }
        } else {
            RuleMatchOutcome::Unmatched {
                reason: RuleMissReason::ConditionNotMet,
            }
        };
        traces.push(RuleLookupTrace {
            rule_index,
            rule_id: rule.id.clone(),
            operation: rule.operation.clone(),
            outcome,
        });
    }
    let inferred_verb = infer_rule_verb(parents.last().copied(), &display_title).map(str::to_owned);
    Some(NativeRuleExplanation {
        display_title,
        raw_title: item.raw_title.clone(),
        parent_path: actual_parents,
        explicit_verb: item.explicit_verb().map(str::to_owned),
        effective_verb: item
            .explicit_verb()
            .map(str::to_owned)
            .or_else(|| inferred_verb.clone()),
        inferred_verb,
        ancestor_hidden: hidden,
        traces,
    })
}

/// Whether a rule can be considered at all for this click. The order mirrors
/// [`active_native_rules`] and keeps disabled rules distinct from rules whose
/// condition does not match.
fn rule_precondition(rule: &NativeItemRule, evaluation: &Evaluation<'_>) -> Option<RuleMissReason> {
    if !rule.enabled {
        return Some(RuleMissReason::RuleDisabled);
    }
    if find::TitleFilter::compile(&rule.find).is_err() {
        return Some(RuleMissReason::InvalidFindPattern);
    }
    let no_verb = rule
        .verb
        .as_deref()
        .map(verb_name)
        .is_none_or(str::is_empty);
    let no_title = rule
        .title
        .as_deref()
        .map(native_title_key)
        .is_none_or(|title| title.is_empty());
    if rule.find.is_empty() && no_verb && no_title {
        return Some(RuleMissReason::EmptySelector);
    }
    if !evaluation.matches_condition(&rule.condition) {
        return Some(RuleMissReason::ConditionNotMet);
    }
    None
}

/// Allocation-free selector verdict shared by live resolution and explanation.
enum RuleVerdict {
    Match(RuleMatchMode),
    FindMismatch,
    VerbMismatch,
    TitleMismatch,
}

fn rule_verdict(
    active: &ActiveRule<'_>,
    item: &NativeMenuItem,
    base_title: &str,
    normalized: &std::cell::OnceCell<String>,
    supplied: bool,
    parent: Option<&NativeMenuItem>,
) -> RuleVerdict {
    let rule = active.rule;
    let wanted = rule
        .verb
        .as_deref()
        .map(verb_name)
        .filter(|verb| !verb.is_empty());
    let find = !rule.find.is_empty();
    if find
        && !active
            .find
            .matches(normalized.get_or_init(|| native_title_key(base_title)))
    {
        return RuleVerdict::FindMismatch;
    }
    let verb_mode = if find {
        RuleMatchMode::FindAndVerb
    } else {
        RuleMatchMode::Verb
    };
    let title_mode = if find {
        RuleMatchMode::FindAndTitle
    } else {
        RuleMatchMode::Title
    };
    if find && wanted.is_none() && rule.title.is_none() {
        return RuleVerdict::Match(RuleMatchMode::FindGlob);
    }
    if let Some(wanted) = wanted {
        if let Some(actual) = item.explicit_verb() {
            return if wanted.eq_ignore_ascii_case(actual) {
                RuleVerdict::Match(verb_mode)
            } else {
                RuleVerdict::VerbMismatch
            };
        }
        if supplied {
            return RuleVerdict::VerbMismatch;
        }
        if infer_rule_verb(parent, base_title)
            .is_some_and(|actual| wanted.eq_ignore_ascii_case(actual))
        {
            return RuleVerdict::Match(verb_mode);
        }
    }
    let key = normalized.get_or_init(|| native_title_key(base_title));
    match active.title_key.as_ref() {
        Some(title) if !title.is_empty() => {
            if title == key || (title.contains('&') && *title == native_title_key(&item.raw_title))
            {
                RuleVerdict::Match(title_mode)
            } else {
                RuleVerdict::TitleMismatch
            }
        }
        _ if wanted.is_some() => RuleVerdict::VerbMismatch,
        _ => RuleVerdict::TitleMismatch,
    }
}

pub(super) fn title_matches(wanted: &str, item: &NativeMenuItem, display: &str) -> bool {
    let wanted = native_title_key(wanted);
    // Studio accepts display text as well as a copied raw Explorer label.
    !wanted.is_empty()
        && (wanted == native_title_key(display)
            || (wanted.contains('&') && wanted == native_title_key(&item.raw_title)))
}

pub(super) fn parent_path_matches(path: &[String], parents: &[&NativeMenuItem]) -> bool {
    path.len() == parents.len()
        && path.iter().zip(parents).all(|(segment, parent)| {
            let segment = segment.trim();
            if let Some((prefix, verb)) = segment.split_once(':')
                && prefix.eq_ignore_ascii_case("verb")
            {
                let verb = verb_name(verb);
                !verb.is_empty()
                    && parent
                        .effective_verb()
                        .is_some_and(|actual| verb.eq_ignore_ascii_case(actual))
            } else {
                title_matches(segment, parent, &parent.display_title())
            }
        })
}

pub(super) fn native_matches(
    active: &ActiveRule<'_>,
    item: &NativeMenuItem,
    base_title: &str,
    normalized: &std::cell::OnceCell<String>,
    supplied: bool,
    parent: Option<&NativeMenuItem>,
) -> bool {
    matches!(
        rule_verdict(active, item, base_title, normalized, supplied, parent),
        RuleVerdict::Match(_)
    )
}
