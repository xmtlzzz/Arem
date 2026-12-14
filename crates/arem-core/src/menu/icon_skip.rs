//! Provably safe built-in icon replacement manifest negotiated between the app and Explorer hook.
//!
//! Only top-level canonical `NATIVE_COMMANDS` verbs whose rendered icon is guaranteed to come
//! from Arem's bundled built-in icon set (and never from Explorer's `HBITMAP` / owner-draw bitmap)
//! are eligible. Dynamic expressions, ambiguous titles, icon packs, submenus, and inspector
//! captures are strictly excluded so skipping never degrades visual fidelity or snapshots.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::config::{
    AremConfig, IconSkipMode, MatchCondition, NativeItemRule, NativeOperation, QuickActionTarget,
    SelectionMode,
};
use crate::context::{native_command, native_command_by_title, verb_name};

/// Canonical built-in icon keys guaranteed to exist in Arem's bundled icon assets
/// (and verified by `arem-app`'s asset test suite).
pub const BUILTIN_ICON_KEYS: &[&str] = &[
    "archive",
    "archive-restore",
    "braces",
    "chevron-right",
    "clipboard",
    "cloud",
    "code",
    "columns",
    "copy",
    "desktop",
    "download",
    "drive",
    "edit",
    "eject",
    "ellipsis",
    "external-link",
    "eye",
    "file",
    "folder",
    "folder-open",
    "folder-plus",
    "git",
    "globe",
    "group",
    "info",
    "link",
    "minimize",
    "network",
    "palette",
    "pin",
    "pin-off",
    "play",
    "plus",
    "power",
    "printer",
    "redo",
    "refresh",
    "reload",
    "rotate-ccw",
    "rotate-cw",
    "rows",
    "scissors",
    "search",
    "settings",
    "shield",
    "sort",
    "star",
    "star-off",
    "terminal",
    "trash",
    "undo",
    "user",
    "users",
    "windows",
    "wrench",
];

/// Returns true iff `key` resolves deterministically to a bundled built-in icon
/// (never empty, never `"auto"`, never a dynamic template or file path).
pub fn is_builtin_icon_key(key: &str) -> bool {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.contains('@')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let canonical = native_command(&lower).map_or(lower.as_str(), |cmd| cmd.icon);
    BUILTIN_ICON_KEYS.binary_search(&canonical).is_ok()
}

/// Negotiated per-generation manifest sent in `IpcResponse::Pong`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IconSkipManifest {
    /// Monotonic config revision; changing config invalidates any previous manifest.
    pub generation: u64,
    /// Active experiment strategy (`off`, `observe_only`, or `enabled`).
    pub mode: IconSkipMode,
    /// Sorted, deduplicated lowercase top-level canonical verbs eligible for pre-conversion skip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verbs: Vec<String>,
}

impl IconSkipManifest {
    /// Builds a provably safe built-in icon skip manifest for the current applied config.
    ///
    /// Returns `None` whenever skipping is disabled, an external file icon pack is active,
    /// an Inspector / raw-snapshot capture is armed, or no verbs qualify safely.
    pub fn build(
        config: &AremConfig,
        generation: u64,
        icon_pack_active: bool,
        inspector_armed: bool,
    ) -> Option<Self> {
        if !config.enabled
            || config.behavior.icon_skip_mode == IconSkipMode::Off
            || icon_pack_active
            || inspector_armed
        {
            return None;
        }

        let mut safe_verbs = BTreeSet::new();
        let mut blocked_verbs = BTreeSet::new();
        let mut has_opaque_root_retention_rule = false;

        // Inspect all enabled root-level native rules first to determine explicit built-in
        // overrides and any rule that might prevent compaction or use dynamic expressions.
        let mut explicit_builtin_overrides = BTreeSet::new();
        for rule in config.native_rules.iter().filter(|r| r.enabled) {
            let is_root = rule.parent_path.as_ref().is_none_or(|p| p.is_empty());
            if !is_root {
                continue;
            }
            let rule_verb = exact_top_level_verb(rule);
            let unconditional = is_unconditional_static(&rule.condition);

            match &rule.operation {
                NativeOperation::Rename { new_icon, .. } => {
                    let valid_builtin = new_icon.as_deref().is_some_and(is_builtin_icon_key);
                    if let Some(verb) = &rule_verb {
                        if unconditional
                            && rule.title.is_none()
                            && rule.find.is_empty()
                            && valid_builtin
                        {
                            explicit_builtin_overrides.insert(verb.clone());
                        } else {
                            // Dynamic condition, title/find ambiguity, or non-builtin icon:
                            // fail closed so this verb is never skipped.
                            explicit_builtin_overrides.remove(verb);
                            blocked_verbs.insert(verb.clone());
                        }
                    } else if let Some(verb) = inferred_title_verb(rule) {
                        explicit_builtin_overrides.remove(&verb);
                        blocked_verbs.insert(verb);
                    } else {
                        // Opaque title/find rename rule could match any root verb and set keep=true.
                        has_opaque_root_retention_rule = true;
                    }
                }
                NativeOperation::MoveToSubmenu { .. } | NativeOperation::AddSeparator { .. } => {
                    if let Some(verb) = rule_verb.or_else(|| inferred_title_verb(rule)) {
                        blocked_verbs.insert(verb);
                    } else {
                        has_opaque_root_retention_rule = true;
                    }
                }
                NativeOperation::Hide
                | NativeOperation::PromoteToTop
                | NativeOperation::PinToBottom
                | NativeOperation::PlaceBefore { .. }
                | NativeOperation::PlaceAfter { .. } => {
                    // Rules with dynamic expressions exclude their target verb conservatively.
                    if rule.condition.where_expr.is_some()
                        && let Some(verb) = rule_verb.or_else(|| inferred_title_verb(rule))
                    {
                        blocked_verbs.insert(verb);
                    }
                }
            }
        }

        // Source 1: Unconditional root native rules that explicitly assign a bundled built-in icon.
        for verb in explicit_builtin_overrides {
            if !blocked_verbs.contains(&verb) {
                safe_verbs.insert(verb);
            }
        }

        // Source 2: Quick-action promoted and compacted top-level native verbs whose quick button
        // renders strictly from a verified bundled built-in icon.
        if config.behavior.show_quick_actions
            && config.behavior.compact_quick_actions
            && !has_opaque_root_retention_rule
        {
            for quick in config.quick_actions.iter().filter(|q| q.enabled) {
                let QuickActionTarget::NativeVerb(raw_verb) = &quick.target else {
                    continue;
                };
                if !is_unconditional_static(&quick.condition) {
                    continue;
                }
                let Some(cmd) = top_level_native_command(raw_verb) else {
                    continue;
                };
                let effective_icon = quick.icon.as_deref().unwrap_or(cmd.icon);
                if !is_builtin_icon_key(effective_icon) {
                    continue;
                }
                let canonical_verb = cmd.verb.to_ascii_lowercase();
                if !blocked_verbs.contains(&canonical_verb) {
                    safe_verbs.insert(canonical_verb);
                }
            }
        }

        if safe_verbs.is_empty() {
            return None;
        }

        Some(Self {
            generation,
            mode: config.behavior.icon_skip_mode,
            verbs: safe_verbs.into_iter().collect(),
        })
    }

    pub fn is_active(&self) -> bool {
        self.mode != IconSkipMode::Off && !self.verbs.is_empty()
    }

    pub fn contains_verb(&self, verb: &str) -> bool {
        let lower = verb_name(verb).to_ascii_lowercase();
        self.verbs.binary_search(&lower).is_ok()
    }
}

fn is_unconditional_static(condition: &MatchCondition) -> bool {
    condition.targets.is_empty()
        && condition.extensions.is_empty()
        && condition.selection == SelectionMode::Any
        && condition
            .where_expr
            .as_deref()
            .is_none_or(|expr| expr.trim().is_empty())
}

fn top_level_native_command(verb: &str) -> Option<&'static crate::context::NativeCommand> {
    let cmd = native_command(verb)?;
    (!cmd.verb.contains('.')).then_some(cmd)
}

fn exact_top_level_verb(rule: &NativeItemRule) -> Option<String> {
    let raw = rule.verb.as_deref()?;
    let cmd = top_level_native_command(raw)?;
    Some(cmd.verb.to_ascii_lowercase())
}

fn inferred_title_verb(rule: &NativeItemRule) -> Option<String> {
    if !rule.find.is_empty() {
        return None;
    }
    let title = rule.title.as_deref()?;
    let cmd = native_command_by_title(title)?;
    (!cmd.verb.contains('.')).then(|| cmd.verb.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{NativeItemRule, NativeOperation, QuickAction};
    use crate::default_nilesoft_config;

    #[test]
    fn builtin_icon_keys_are_sorted_and_reject_dynamic_or_external_values() {
        assert!(BUILTIN_ICON_KEYS.windows(2).all(|w| w[0] < w[1]));
        assert!(is_builtin_icon_key("scissors"));
        assert!(is_builtin_icon_key("COPY"));
        assert!(is_builtin_icon_key("cut")); // canonical native verb resolves to "scissors"
        assert!(!is_builtin_icon_key(""));
        assert!(!is_builtin_icon_key("auto"));
        assert!(!is_builtin_icon_key("@sel.ext"));
        assert!(!is_builtin_icon_key("C:\\icons\\cut.ico"));
        assert!(!is_builtin_icon_key("custom/icon.svg"));
        assert!(!is_builtin_icon_key("unknown-vendor-icon"));
    }

    #[test]
    fn manifest_disabled_by_off_icon_pack_inspector_or_disabled_config() {
        let mut config = default_nilesoft_config();
        config.behavior.compact_quick_actions = true;
        config.behavior.icon_skip_mode = IconSkipMode::Off;
        assert!(IconSkipManifest::build(&config, 1, false, false).is_none());

        config.behavior.icon_skip_mode = IconSkipMode::Enabled;
        assert!(IconSkipManifest::build(&config, 1, true, false).is_none());
        assert!(IconSkipManifest::build(&config, 1, false, true).is_none());

        config.enabled = false;
        assert!(IconSkipManifest::build(&config, 1, false, false).is_none());
    }

    #[test]
    fn compact_quick_bar_enables_standard_builtin_verbs_for_observe_and_enabled() {
        let mut config = default_nilesoft_config();
        config.behavior.compact_quick_actions = true;
        config.behavior.icon_skip_mode = IconSkipMode::ObserveOnly;
        let observe = IconSkipManifest::build(&config, 7, false, false).unwrap();
        assert_eq!(observe.generation, 7);
        assert_eq!(observe.mode, IconSkipMode::ObserveOnly);
        for verb in ["cut", "copy", "paste", "rename", "delete", "properties"] {
            assert!(observe.contains_verb(verb), "missing {verb}");
        }
        // Unknown / third-party verbs never enter the manifest.
        assert!(!observe.contains_verb("notepad++"));
        assert!(!observe.contains_verb("bandizip"));

        config.behavior.icon_skip_mode = IconSkipMode::Enabled;
        let enabled = IconSkipManifest::build(&config, 8, false, false).unwrap();
        assert_eq!(enabled.generation, 8);
        assert_eq!(enabled.mode, IconSkipMode::Enabled);
        assert_eq!(enabled.verbs, observe.verbs);
    }

    #[test]
    fn non_compact_quick_bar_only_includes_explicit_unconditional_builtin_renames() {
        let mut config = default_nilesoft_config();
        config.behavior.compact_quick_actions = false;
        config.behavior.icon_skip_mode = IconSkipMode::Enabled;
        assert!(IconSkipManifest::build(&config, 1, false, false).is_none());

        config.native_rules.push(NativeItemRule {
            id: "open-icon".into(),
            enabled: true,
            verb: Some("open".into()),
            title: None,
            find: Vec::new(),
            parent_path: Some(Vec::new()),
            condition: MatchCondition::default(),
            operation: NativeOperation::Rename {
                new_title: "Open".into(),
                new_icon: Some("folder-open".into()),
            },
        });
        let manifest = IconSkipManifest::build(&config, 2, false, false).unwrap();
        assert_eq!(manifest.verbs, vec!["open"]);
    }

    #[test]
    fn dynamic_expressions_ambiguous_rules_and_non_builtin_overrides_are_excluded() {
        let mut config = default_nilesoft_config();
        config.behavior.compact_quick_actions = true;
        config.behavior.icon_skip_mode = IconSkipMode::Enabled;

        // Rule keeping "cut" without a built-in icon blocks skipping "cut".
        config.native_rules.push(NativeItemRule {
            id: "keep-cut".into(),
            enabled: true,
            verb: Some("cut".into()),
            title: None,
            find: Vec::new(),
            parent_path: None,
            condition: MatchCondition::default(),
            operation: NativeOperation::Rename {
                new_title: "Cut Now".into(),
                new_icon: None,
            },
        });
        // Dynamic expression on "open" rename is excluded.
        config.native_rules.push(NativeItemRule {
            id: "dynamic-open".into(),
            enabled: true,
            verb: Some("open".into()),
            title: None,
            find: Vec::new(),
            parent_path: None,
            condition: MatchCondition {
                where_expr: Some("sel.size > 0".into()),
                ..Default::default()
            },
            operation: NativeOperation::Rename {
                new_title: "Open Large".into(),
                new_icon: Some("folder-open".into()),
            },
        });
        // Dynamic @-template icon on "refresh" is excluded.
        config.native_rules.push(NativeItemRule {
            id: "template-refresh".into(),
            enabled: true,
            verb: Some("refresh".into()),
            title: None,
            find: Vec::new(),
            parent_path: None,
            condition: MatchCondition::default(),
            operation: NativeOperation::Rename {
                new_title: "Refresh".into(),
                new_icon: Some("@sel.ext".into()),
            },
        });
        // Dynamic condition on a quick action excludes that quick verb.
        config.quick_actions.push(QuickAction {
            id: "quick-open".into(),
            title: "Open".into(),
            icon: Some("folder-open".into()),
            enabled: true,
            condition: MatchCondition {
                where_expr: Some("sel.count == 1".into()),
                ..Default::default()
            },
            target: QuickActionTarget::NativeVerb("open".into()),
        });

        let manifest = IconSkipManifest::build(&config, 3, false, false).unwrap();
        assert!(!manifest.contains_verb("cut"));
        assert!(!manifest.contains_verb("open"));
        assert!(!manifest.contains_verb("refresh"));
        assert!(manifest.contains_verb("copy"));
        assert!(manifest.contains_verb("delete"));
    }
}
