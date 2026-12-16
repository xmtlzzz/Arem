use super::{
    AremConfig, Finding, ItemAction, MenuContext, MenuItemRule, NativeItemRule, NativeMenuItem,
    NativeOperation, ProbeReason, Reason, Settings, UiLocale, check_action, inspect,
    literal_program, missing_program,
};
use NativeOperation::*;
use arem_core::{MatchCondition, RuleKind, TargetKind};

fn rule(title: &str, operation: NativeOperation) -> NativeItemRule {
    NativeItemRule {
        id: title.into(),
        enabled: true,
        title: Some(title.into()),
        verb: None,
        find: vec![],
        parent_path: None,
        condition: Default::default(),
        operation,
    }
}

fn rename(title: &str) -> NativeOperation {
    Rename {
        new_title: title.into(),
        new_icon: None,
    }
}

fn leaf(title: &str) -> NativeMenuItem {
    NativeMenuItem {
        title: title.into(),
        command_id: 1,
        ..Default::default()
    }
}

fn custom_rule(id: &str, title: &str, where_expr: &str) -> MenuItemRule {
    MenuItemRule {
        id: id.into(),
        title: title.into(),
        icon: None,
        enabled: true,
        kind: RuleKind::Item,
        position: Default::default(),
        condition: MatchCondition {
            where_expr: Some(where_expr.into()),
            ..Default::default()
        },
        action: None,
        children: Vec::new(),
    }
}

fn unc_snapshot() -> MenuContext {
    MenuContext {
        paths: vec![r"\\server\share\doc.txt".into()],
        targets: vec![TargetKind::File],
        ..Default::default()
    }
}

#[test]
fn unc_file_predicate_reports_network_path_without_blocking() {
    let config = AremConfig {
        items: vec![custom_rule(
            "unc-probe",
            "UNC probe",
            "file.exists(sel.item(0))",
        )],
        ..Default::default()
    };
    let findings = inspect(&config, Some(&unc_snapshot()));
    assert!(
        findings.iter().any(|finding| matches!(
            finding,
            Finding::ProbeIssue {
                reason: ProbeReason::NetworkPath,
                ..
            }
        )),
        "{findings:?}"
    );
    for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
        let draft = Settings::preset(locale);
        let text = findings
            .iter()
            .map(|finding| finding.describe(&draft, &[]).0)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("network_path"), "{locale:?}: {text}");
        assert!(
            text.contains(if locale == UiLocale::ZhCn {
                "网络路径"
            } else {
                "Network/UNC path"
            }),
            "{locale:?}: {text}"
        );
    }
}

#[test]
fn disabled_file_predicates_report_disabled_without_blocking() {
    let mut config = AremConfig {
        items: vec![custom_rule(
            "disabled-probe",
            "Disabled probe",
            "file.exists(sel.item(0))",
        )],
        ..Default::default()
    };
    config.behavior.file_predicates = false;
    let findings = inspect(&config, Some(&unc_snapshot()));
    assert!(
        findings.iter().any(|finding| matches!(
            finding,
            Finding::ProbeIssue {
                reason: ProbeReason::Disabled,
                ..
            }
        )),
        "{findings:?}"
    );
    for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
        let draft = Settings::preset(locale);
        let text = findings
            .iter()
            .map(|finding| finding.describe(&draft, &[]).0)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("disabled"), "{locale:?}: {text}");
        assert!(
            text.contains(if locale == UiLocale::ZhCn {
                "文件条件探测已关闭"
            } else {
                "File predicate probes are disabled"
            }),
            "{locale:?}: {text}"
        );
    }
}

#[test]
fn independent_effects_compose_but_a_later_title_or_placement_wins() {
    let config = AremConfig {
        native_rules: vec![
            rule("Editor...", rename("One")),
            rule("EDITOR", PromoteToTop),
            rule("editor", PinToBottom),
            rule("Editor", rename("Two")),
            rule("Old", Hide),
            rule("OLD", Hide),
            rule("Link", Hide),
            rule("Link", rename("Name")),
            rule("Other", rename("Another")),
            rule("Other", Hide),
        ],
        ..Default::default()
    };
    assert_eq!(
        inspect(&config, None),
        vec![
            Finding::Pair(1, 2, Reason::Overridden, None),
            Finding::Pair(0, 3, Reason::Title, None),
            Finding::Pair(5, 4, Reason::Duplicate, None),
            Finding::Pair(7, 6, Reason::HideRename, None),
            Finding::Pair(8, 9, Reason::HideRename, None),
        ]
    );
}

#[test]
fn capture_only_flags_evidenced_overlap_and_applicable_unmatched_rules() {
    let config = AremConfig {
        native_rules: vec![
            NativeItemRule {
                condition: arem_core::MatchCondition {
                    where_expr: Some("false".into()),
                    ..Default::default()
                },
                ..rule("Other", Hide)
            },
            NativeItemRule {
                title: None,
                find: vec!["Edit*".into()],
                ..rule("Group", Hide)
            },
            rule("Editor", rename("New")),
            rule("Missing", PinToBottom),
            NativeItemRule {
                enabled: false,
                ..rule("Editor", Hide)
            },
            NativeItemRule {
                parent_path: Some(vec!["Tools".into()]),
                ..rule("Editor", PromoteToTop)
            },
        ],
        ..Default::default()
    };
    assert!(inspect(&config, None).is_empty());
    let menu = MenuContext {
        native_items: vec![leaf("Editor")],
        ..Default::default()
    };
    assert_eq!(
        inspect(&config, Some(&menu)),
        vec![
            Finding::Pair(2, 1, Reason::HideRename, Some("Editor".into())),
            Finding::Unmatched(3),
            Finding::Unmatched(5),
        ]
    );
}

#[test]
fn hidden_parent_masks_child_without_reporting_it_missing() {
    let config = AremConfig {
        native_rules: vec![rule("Tools", Hide), rule("Editor", rename("Edit"))],
        ..Default::default()
    };
    let menu = MenuContext {
        native_items: vec![NativeMenuItem {
            children: vec![leaf("Editor")],
            ..leaf("Tools")
        }],
        ..Default::default()
    };
    assert_eq!(
        inspect(&config, Some(&menu)),
        vec![Finding::Pair(
            1,
            0,
            Reason::Hidden,
            Some("Tools › Editor".into())
        )]
    );
}

#[test]
fn disabled_deferred_and_real_commands_are_not_orphan_evidence() {
    let empty = NativeMenuItem {
        command_id: 0,
        ..leaf("Lost plugin")
    };
    let menu = MenuContext {
        native_items: vec![
            NativeMenuItem {
                enabled: false,
                children: vec![empty.clone()],
                ..empty.clone()
            },
            NativeMenuItem {
                deferred: true,
                ..empty.clone()
            },
            NativeMenuItem {
                is_separator: true,
                ..empty.clone()
            },
            leaf("Good plugin"),
            empty,
        ],
        ..Default::default()
    };
    let config = AremConfig {
        native_rules: vec![rule("Unloaded item", Hide)],
        ..Default::default()
    };
    assert_eq!(
        inspect(&config, Some(&menu)),
        vec![Finding::Suspect("Lost plugin".into())]
    );
}

#[test]
fn launch_probe_skips_devices_templates_relative_and_unc_names() {
    for name in [
        r"\\server\share\tool.exe",
        r"\\?\C:\tool.exe",
        r"C:\@sel.name.exe",
        r"C:\%USER%\tool.exe",
        r"C:\nul.exe",
        r"C:\..\tool.exe",
        "tool.exe",
        "C:tool.exe",
        r"C:\tool",
    ] {
        assert!(!literal_program(name), "{name}");
    }
    assert!(literal_program(r"C:\Program Files\工具\app.exe"));
    // A redirected Desktop can put the entire checkout under a junction.
    // Use the physical drive path for the positive probe; the production
    // checker deliberately refuses both reparse points and device paths.
    let current = std::env::current_exe().unwrap().canonicalize().unwrap();
    let path = current.to_str().unwrap();
    let current = std::path::Path::new(path.strip_prefix(r"\\?\").unwrap_or(path));
    assert!(!missing_program(current.to_str().unwrap()));
    let missing = current.with_file_name("arem-check-not-installed-test-f71fc2.exe");
    let action = ItemAction::Launch {
        program: missing.display().to_string(),
        args: vec![],
        working_dir: None,
        admin: false,
        hidden: false,
        for_each: false,
    };
    let mut out = vec![];
    check_action("id", &action, &mut out);
    assert_eq!(
        out,
        vec![Finding::Missing("id".into(), missing.display().to_string())]
    );
}
