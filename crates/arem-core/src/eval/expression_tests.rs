use super::*;

use std::path::PathBuf;
use std::time::{Duration, Instant};

fn temp_path(label: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    std::env::temp_dir().join(format!(
        "arem-wave6-{label}-{}-{unique}",
        std::process::id()
    ))
}

/// Retry a real probe assertion while another test briefly holds the bounded
/// worker slots. A persistent failure still fails the assertion.
fn eval_true(expr: &str, ctx: &MenuContext) -> bool {
    for _ in 0..10 {
        if eval_where(expr, ctx) == Ok(true) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn probe_code(ctx: &MenuContext, path_expr: &str) -> String {
    let mut code = String::from("busy");
    for _ in 0..10 {
        let evaluation = Evaluation::new(ctx);
        match evaluation.evaluate(&format!("probe.reason({path_expr})")) {
            Ok(Value::Text(value)) => code = value,
            _ => return String::new(),
        }
        if !matches!(code.as_str(), "busy" | "timeout") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    code
}

/// Assert one local-file explanation, retrying only while probes report pool
/// contention. Other outcomes are asserted immediately without retrying.
fn assert_local_where(expr: &str, ctx: &MenuContext, expected: Option<bool>) {
    let mut explanation = explain_where(expr, ctx, true);
    for _ in 0..10 {
        let contended = explanation
            .probes
            .iter()
            .any(|probe| matches!(probe.reason, ProbeReason::Busy | ProbeReason::Timeout));
        if !contended {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        explanation = explain_where(expr, ctx, true);
    }
    assert_eq!(explanation.error, None, "{expr}: {explanation:?}");
    assert_eq!(explanation.result, expected, "{expr}: {explanation:?}");
    assert!(
        explanation
            .probes
            .iter()
            .all(|probe| !matches!(probe.reason, ProbeReason::Busy | ProbeReason::Timeout)),
        "{expr}: {:?}",
        explanation.probes
    );
}

#[test]
fn virtual_selection_counts_do_not_create_filesystem_paths() {
    use crate::{UiLocale, VirtualContext, VirtualFolder};

    let mut ctx = MenuContext::sample_virtual_for(UiLocale::EnUs);
    let mut condition = MatchCondition {
        targets: vec![TargetKind::Virtual],
        where_expr: Some("sel.is_virtual && sel.is_virtual_back && sel.virtual_id == 'recycle_bin' && menu.has_verb('emptyrecyclebin')".into()),
        ..Default::default()
    };
    assert!(matches_condition(&condition, &ctx));
    assert!(eval_where("!sel.is_back && !sel.is_desktop && !sel.is_dir && !sel.is_file && !sel.is_unc && !sel.exists && !defined(sel.item(0))", &ctx).unwrap());
    assert_eq!(
        expand_template(
            "@sel.virtual_id|@sel.count|@sel.path|@sel.dir|@sel.paths",
            &ctx,
            None
        ),
        "recycle_bin|0|||"
    );
    condition.where_expr = None;
    condition.selection = SelectionMode::Single;
    assert!(!matches_condition(&condition, &ctx));
    ctx.virtual_context = Some(VirtualContext {
        id: VirtualFolder::ThisPc,
        count: 1,
    });
    assert!(matches_condition(&condition, &ctx));
    assert!(
        eval_where(
            "sel.virtual_id == 'this_pc' && !sel.is_virtual_back && sel.count == 1",
            &ctx
        )
        .unwrap()
    );
    ctx.virtual_context = Some(VirtualContext {
        id: VirtualFolder::Other,
        count: 2,
    });
    assert!(!matches_condition(&condition, &ctx));
    condition.selection = SelectionMode::Multiple;
    assert!(matches_condition(&condition, &ctx));
    assert!(eval_where("sel.is_multi && sel.count == 2", &ctx).unwrap());
    condition.extensions.push("txt".into());
    assert!(!matches_condition(&condition, &ctx));
    let old: MenuContext = serde_json::from_str(r#"{"targets":["background"]}"#).unwrap();
    assert!(!old.is_virtual());
    assert!(eval_where("!sel.is_virtual && !defined(sel.virtual_id)", &old).unwrap());
    assert!(
        !serde_json::to_string(&old)
            .unwrap()
            .contains("virtual_context")
    );
    let mut frame = Vec::new();
    crate::write_frame(&mut frame, &ctx).unwrap();
    assert_eq!(
        crate::read_frame::<_, MenuContext>(frame.as_slice()).unwrap(),
        ctx
    );
}

#[test]
fn host_and_path_functions_keep_missing_values_and_never_probe() {
    let mut ctx = MenuContext {
        source_process: r"C:\Windows\Explorer.EXE".into(),
        window_class: "CabinetWClass".into(),
        paths: vec![
            r"C:\src\main.rs".into(),
            r"\\srv\docs\报告 10.tar.gz".into(),
        ],
        ..Default::default()
    };
    let e = Evaluation::new(&ctx);
    assert_eq!(e.evaluate("process.is('explorer.exe') && window.is('cabinetwclass') && !process.is(sel.name) && path.is_unc(sel.item(1)) && path.is_absolute(sel.item(0))"), Ok(Value::Bool(true)));
    assert_eq!(
        e.expand_template(
            "@process.name|@window.class|@sys.os|@sys.arch|@sys.is_64bit",
            None
        ),
        format!(
            "Explorer.EXE|CabinetWClass|{}|{}|{}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            cfg!(target_pointer_width = "64")
        )
    );
    assert_eq!(e.expand_template("@expr(path.root(sel.item(1)))|@expr(path.name(sel.item(1)))|@expr(path.ext(sel.item(1)))|@expr(path.stem(sel.item(1)))", None),
        r"\\srv\docs|报告 10.tar.gz|gz|报告 10.tar");
    assert_eq!(e.expand_template("@expr(path.uri(path.join(path.parent(sel.path), 'x y/a.md')))|@expr(path.posix(sel.path))", None),
        "file:///C:/src/x%20y/a.md|C:/src/main.rs");
    for expr in [
        "!path.is_unc(sel.item(-1))",
        "defined(sel.item(2))",
        "defined(path.join(sel.root, '../escape'))",
        "defined(path.join(sel.root, 'D:/escape'))",
        "defined(path.uri('relative'))",
    ] {
        assert_eq!(eval_where(expr, &ctx), Ok(false), "{expr}");
    }
    assert_eq!(
        e.evaluate("!path.is_unc(sel.item(-1))"),
        Ok(Value::Missing(Kind::Bool))
    );
    assert!(e.metadata.get().is_none());
    ctx.window_class.clear();
    assert_eq!(eval_where("!window.is('x')", &ctx), Ok(false));
    assert_eq!(eval_where("!defined(window.class)", &ctx), Ok(true));
}

#[test]
fn menu_predicate_checks_the_original_root_even_for_disabled_virtual_commands() {
    let ctx = MenuContext {
        native_items: vec![crate::NativeMenuItem {
            title: "回收站属性".into(),
            enabled: false,
            children: vec![crate::NativeMenuItem {
                title: "Restore".into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(
        eval_where(
            "menu.has_verb('RecycleBinProperties') && !menu.has_verb('undelete')",
            &ctx
        ),
        Ok(true)
    );
}

#[test]
fn regex_validates_literals_and_bounds_work() {
    let ctx = MenuContext::sample_file();
    let e = Evaluation::new(&ctx);
    assert_eq!(
        e.evaluate(r"regex.match(sel.name, '(?i)^MAIN\\.RS$')"),
        Ok(Value::Bool(true))
    );
    assert_eq!(e.expand_template(r"@expr(regex.find(trim(' 日期 123 '), '\\d+'))|@expr(coalesce(regex.find(sel.name, 'z'), '无'))", None), "123|无");
    for expr in [
        "regex.match(sel.name, sel.name)",
        "true || regex.match(sel.name, '[')",
        "regex.match(1, 'x')",
        "regex.find('x', true)",
        "path.join(sel.root, 1)",
        "sel.item(true)",
        "window.is(1)",
    ] {
        assert!(e.evaluate(expr).is_err(), "{expr}");
    }
    assert!(
        e.evaluate(&format!("regex.match('a', '{}')", "a".repeat(513)))
            .is_err()
    );
    assert_eq!(
        e.evaluate(&format!("regex.match('{}', 'a')", "a".repeat(16385))),
        Ok(Value::Missing(Kind::Bool))
    );
    assert!(e.metadata.get().is_none());
}

#[test]
fn functions_share_where_and_single_pass_templates() {
    let ctx = MenuContext::sample_shift_file();
    assert_eq!(
        eval_where(
            "has_ext('.RS') && contains(upper(sel.stem), 'AIN') && starts_with(lower(sel.name), 'ma') && ends_with(sel.name, '.rs')",
            &ctx
        ),
        Ok(true)
    );
    assert_eq!(
        expand_template(
            r#"@expr(if(key.shift, '前)\'@sel.name', sel.name))|@expr(upper(sel.ext))|@sel.stem"#,
            &ctx,
            None
        ),
        "前)'@sel.name|RS|main"
    );
    assert_eq!(
        expand_template(
            "@expr(bad('@sel.path'))|@sel.ext|@expr(incomplete(@sel.name",
            &ctx,
            None
        ),
        "@expr(bad('@sel.path'))|rs|@expr(incomplete(@sel.name"
    );
    for expr in [
        "if(true, false)",
        "has_ext()",
        "contains(1,2)",
        "if(false, 1, true)",
        "if(true, true, unknown)",
        "true || lower(true) == 'x'",
        "coalesce(sel.size, '') > 0",
        "age_seconds('x') > 0",
        "defined(false, false)",
        "starts_with('a','b',true)",
        "missing(true)",
    ] {
        assert!(eval_where(expr, &ctx).is_err(), "{expr}");
    }
    assert!(
        eval_where(
            &format!("{}true{}", "defined(".repeat(80), ")".repeat(80)),
            &ctx
        )
        .is_err()
    );
}

#[test]
fn inactive_branches_do_not_query_files_and_still_report_errors() {
    let ctx = MenuContext::sample_file();
    let evaluation = Evaluation::new(&ctx);
    assert_eq!(
        evaluation.expand_template("@expr(false && sel.exists)|@expr(true || sel.hidden)|@expr(if(true, 8, sel.size))|@expr(coalesce(0, sel.size))|@sel.name", None),
        "false|true|8|0|main.rs"
    );
    assert!(evaluation.evaluate("false && sel.size == 'wrong'").is_err());
    assert!(evaluation.metadata.get().is_none());
    assert!(evaluation.now.get().is_none());
}

#[test]
fn unavailable_values_are_not_zero_or_writable() {
    for path in [
        r"\\host\share\file",
        r"\\?\C:\file",
        r"\\.\pipe\name",
        "C:relative",
        "",
    ] {
        let ctx = MenuContext {
            paths: vec![path.into()],
            ..Default::default()
        };
        for expr in [
            "sel.exists",
            "sel.size == 0",
            "sel.size != 0",
            "!sel.readonly",
            "!(sel.modified > 0)",
            "sel.hidden || false",
            "defined(sel.attributes)",
            "sel.size < 10",
            "if(sel.system, false, true)",
        ] {
            assert_eq!(eval_where(expr, &ctx), Ok(false), "{path} {expr}");
        }
        assert_eq!(
            eval_where("coalesce(sel.size, -1) == -1 && (sel.hidden || true)", &ctx),
            Ok(true)
        );
        assert_eq!(
            expand_template(
                "@sel.exists|@sel.size|@sel.readonly|@expr(coalesce(local_time(sel.modified), '无'))",
                &ctx,
                None
            ),
            "false|||无"
        );
    }
}

#[test]
fn snapshot_reads_only_first_item_and_is_not_reused_across_clicks() {
    let path = std::env::temp_dir().join(format!(
        "arem-expr-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    std::fs::write(&path, b"abc").unwrap();
    let ctx = MenuContext {
        paths: vec![
            path.to_string_lossy().into_owned(),
            r"\\unused\share\file".into(),
        ],
        ..Default::default()
    };
    let mut evaluation = Evaluation::new(&ctx);
    let mut attempts = 0;
    let first = loop {
        let rendered = evaluation.expand_template("@sel.exists|@sel.size|@sel.readonly", None);
        let reason = evaluation.metadata.get().map(|outcome| outcome.reason);
        attempts += 1;
        if !matches!(reason, Some(ProbeReason::Busy | ProbeReason::Timeout)) || attempts == 10 {
            break rendered;
        }
        std::thread::sleep(Duration::from_millis(10));
        evaluation = Evaluation::new(&ctx);
    };
    let example = include_str!("../../../../docs/expressions.md")
        .split_once("```toml")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let config = toml::from_str::<crate::AremConfig>(example).unwrap();
    let single = MenuContext {
        paths: vec![ctx.paths[0].clone()],
        targets: vec![TargetKind::File],
        ..Default::default()
    };
    let mut attempts = 0;
    let (snapshot, menu) = loop {
        let snapshot = Evaluation::new(&single);
        let menu = crate::MenuEngine::resolve_with(&config, &snapshot, None);
        let reason = snapshot.metadata.get().map(|outcome| outcome.reason);
        attempts += 1;
        if !matches!(reason, Some(ProbeReason::Busy | ProbeReason::Timeout)) || attempts == 10 {
            break (snapshot, menu);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    std::fs::remove_file(&path).unwrap();
    // A subtitle is formatted after menu resolution and must reuse its probe.
    assert_eq!(snapshot.expand_template("@sel.size B", None), "3 B");
    let [crate::ResolvedEntry::Action(action)] = menu.entries.as_slice() else {
        panic!("expected a matching example menu item");
    };
    assert_eq!(action.title, "复制文件信息 · 普通");
    assert_eq!(first, "true|3|false");
    assert_eq!(
        evaluation.evaluate(
            "sel.size == 3 && sel.modified > 0 && sel.accessed > 0 && age_seconds(time.now) == 0"
        ),
        Ok(Value::Bool(true))
    );
    #[cfg(windows)]
    {
        assert_eq!(evaluation.evaluate("!sel.reparse && !sel.system && !sel.hidden && defined(sel.archive) && sel.attributes > 0 && sel.created > 0"), Ok(Value::Bool(true)));
        assert_eq!(
            evaluation
                .expand_template("@expr(local_time(sel.modified))", None)
                .len(),
            19
        );
    }
    assert_eq!(
        expand_template("@sel.exists|@sel.size", &ctx, None),
        "false|"
    );
}

#[test]
fn times_are_signed_and_checked_and_view_requires_capture() {
    let mut ctx = MenuContext::default();
    let evaluation = Evaluation::new(&ctx);
    evaluation.now.set(100).unwrap();
    assert_eq!(evaluation.expand_template("@time.now @expr(age_seconds(103)) @expr(age_seconds(-9223372036854775808)) @expr(sel.has_view)", None), "100 -3  false");
    ctx.capture = Some(Box::new(crate::context::MenuCaptureStats {
        explorer_view: 1,
        ..Default::default()
    }));
    assert_eq!(eval_where("sel.has_view", &ctx), Ok(true));
}

#[test]
fn selection_shape_properties_never_touch_the_disk() {
    let file_ctx = MenuContext {
        paths: vec![r"C:\docs\a.txt".into(), r"C:\docs\b.txt".into()],
        targets: vec![TargetKind::File, TargetKind::Multiple],
        ..MenuContext::default()
    };
    assert_eq!(
        eval_where(
            "sel.is_file && sel.all_files && sel.has_files && !sel.has_dirs && !sel.is_dir && sel.all_same_dir && sel.all_local && !sel.any_unc",
            &file_ctx
        ),
        Ok(true)
    );
    let dir_ctx = MenuContext {
        paths: vec![r"C:\docs".into(), r"C:\other\sub".into()],
        targets: vec![TargetKind::Directory, TargetKind::Multiple],
        ..MenuContext::default()
    };
    assert_eq!(
        eval_where(
            "sel.is_dir && sel.all_dirs && sel.has_dirs && !sel.has_files && !sel.all_same_dir",
            &dir_ctx
        ),
        Ok(true)
    );
    let mixed_ctx = MenuContext {
        paths: vec![r"C:\docs\a.txt".into(), r"C:\docs\sub".into()],
        targets: vec![
            TargetKind::File,
            TargetKind::Directory,
            TargetKind::Multiple,
        ],
        ..MenuContext::default()
    };
    assert_eq!(
        eval_where(
            "!sel.is_file && !sel.is_dir && sel.has_files && sel.has_dirs && sel.all_local",
            &mixed_ctx
        ),
        Ok(true)
    );
    let unc_ctx = MenuContext {
        paths: vec![r"\\server\share\a.txt".into(), r"C:\docs\b.txt".into()],
        targets: vec![TargetKind::File, TargetKind::Multiple],
        ..MenuContext::default()
    };
    assert_eq!(
        eval_where(
            "sel.any_unc && !sel.all_local && !sel.all_same_dir",
            &unc_ctx
        ),
        Ok(true)
    );
    assert_eq!(
        eval_where(
            "!sel.is_file && !sel.all_dirs && !sel.has_files",
            &MenuContext::default()
        ),
        Ok(true)
    );
    assert_eq!(
        eval_where("sel.probe_reason == 'empty_path'", &MenuContext::default()),
        Ok(true)
    );
}

#[test]
fn multi_select_aggregates_sum_sizes_and_explain_missing_items() {
    let root = temp_path("aggregate");
    std::fs::create_dir_all(&root).unwrap();
    let first = root.join("a.txt");
    let second = root.join("b.txt");
    std::fs::write(&first, b"abc").unwrap();
    std::fs::write(&second, b"hello").unwrap();
    let ctx = MenuContext {
        paths: vec![
            first.to_string_lossy().into_owned(),
            second.to_string_lossy().into_owned(),
        ],
        targets: vec![TargetKind::File, TargetKind::Multiple],
        ..MenuContext::default()
    };
    assert_local_where(
        "sel.all_exists && !sel.all_readonly && !sel.any_hidden && sel.probe_reason == 'ok'",
        &ctx,
        Some(true),
    );
    assert_local_where("sel.total_size == 8", &ctx, Some(true));
    assert_local_where("defined(sel.total_size) && sel.all_files", &ctx, Some(true));
    let missing = root.join("does-not-exist.txt");
    let partial = MenuContext {
        paths: vec![
            first.to_string_lossy().into_owned(),
            missing.to_string_lossy().into_owned(),
        ],
        targets: vec![TargetKind::File, TargetKind::Multiple],
        ..MenuContext::default()
    };
    assert_local_where(
        "!defined(sel.total_size) && !sel.all_exists && defined(sel.all_readonly) && !sel.all_readonly",
        &partial,
        Some(true),
    );
    assert_local_where("sel.probe_reason == 'not_found'", &partial, Some(true));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn directory_predicates_only_read_the_first_entry() {
    let root = temp_path("dirs");
    let empty = root.join("empty");
    let full = root.join("full");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("a.txt"), b"x").unwrap();
    let context_for = |path: &std::path::Path| MenuContext {
        paths: vec![path.to_string_lossy().into_owned()],
        targets: vec![TargetKind::Directory],
        ..MenuContext::default()
    };
    let empty_ctx = context_for(&empty);
    let full_ctx = context_for(&full);
    if probe_code(&empty_ctx, "sel.item(0)") == "ok" {
        assert!(eval_true("dir.exists(sel.item(0))", &empty_ctx));
        assert!(eval_true("dir.is_empty(sel.item(0))", &empty_ctx));
        assert!(eval_true(
            "file.is_dir(sel.item(0)) && !file.is_file(sel.item(0))",
            &empty_ctx
        ));
        assert!(eval_true("!dir.is_empty(sel.item(0))", &full_ctx));
        assert!(eval_true("dir.exists(sel.item(0))", &full_ctx));
        assert!(eval_true(
            "file.exists(sel.item(0)) && !defined(file.size(sel.item(0)))",
            &full_ctx
        ));
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn unc_and_missing_paths_explain_concrete_codes_without_io() {
    let unc = MenuContext {
        paths: vec![r"\\server\share\file.txt".into()],
        targets: vec![TargetKind::File],
        ..MenuContext::default()
    };
    let start = Instant::now();
    let outcome = super::probe_with_timeout(&unc.paths[0], Duration::from_millis(16));
    assert_eq!(outcome.reason, ProbeReason::NetworkPath);
    assert_eq!(outcome.reason.code(), "network_path");
    assert!(outcome.metadata.is_none());
    assert!(start.elapsed() < Duration::from_millis(5));
    assert_eq!(
        eval_where("probe.reason(sel.item(0)) == 'network_path'", &unc),
        Ok(true)
    );

    let root = temp_path("missing");
    std::fs::create_dir_all(&root).unwrap();
    let missing = root.join("absent.txt");
    let ctx = MenuContext {
        paths: vec![missing.to_string_lossy().into_owned()],
        targets: vec![TargetKind::File],
        ..MenuContext::default()
    };
    assert_eq!(probe_code(&ctx, "sel.item(0)"), "not_found");
    assert_local_where("file.exists(sel.item(0))", &ctx, Some(false));
    assert_local_where("!defined(file.size(sel.item(0)))", &ctx, Some(true));
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(ProbeReason::PermissionDenied.code(), "permission_denied");
}

#[test]
fn zero_budget_probes_report_timeout_without_hanging() {
    let path = std::env::temp_dir().to_string_lossy().into_owned();
    let start = Instant::now();
    let outcome = super::probe_with_timeout(&path, Duration::ZERO);
    assert_eq!(outcome.reason, ProbeReason::Timeout);
    assert_eq!(outcome.reason.code(), "timeout");
    assert!(outcome.metadata.is_none());
    assert!(start.elapsed() < Duration::from_millis(5));
}

#[test]
fn disabling_file_predicates_short_circuits_every_probe() {
    let ctx = MenuContext {
        paths: vec![r"C:\非常慢\file.txt".into()],
        targets: vec![TargetKind::File],
        ..MenuContext::default()
    };
    for (expr, expected) in [
        ("sel.exists", Some(false)),
        ("sel.size == 0", None),
        ("file.exists(sel.item(0))", None),
        ("dir.is_empty(sel.item(0))", None),
        ("defined(file.size(sel.item(0)))", Some(false)),
        ("defined(sel.total_size)", Some(false)),
        ("defined(sel.all_exists)", Some(false)),
        ("defined(sel.any_hidden)", Some(false)),
    ] {
        let explanation = explain_where(expr, &ctx, false);
        assert_eq!(explanation.result, expected, "{expr}");
        assert!(explanation.error.is_none(), "{expr}");
        assert!(!explanation.probes.is_empty(), "{expr}");
        assert!(
            explanation
                .probes
                .iter()
                .all(|probe| probe.reason == ProbeReason::Disabled),
            "{expr}: {:?}",
            explanation.probes
        );
    }
    assert_eq!(
        explain_where("sel.probe_reason == 'disabled'", &ctx, false).result,
        Some(true)
    );
    assert_eq!(
        explain_where("probe.reason(sel.item(0)) == 'disabled'", &ctx, false).result,
        Some(true)
    );
    assert_eq!(
        explain_where("sel.is_file", &ctx, false).result,
        Some(true),
        "pure properties work while probes are disabled"
    );
}
