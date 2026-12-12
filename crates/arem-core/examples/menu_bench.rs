//! Offline timings for the core menu pipeline. See docs/bench.md.

use std::hint::black_box;
use std::time::Instant;

use arem_core::{
    IpcRequest, MenuContext, MenuEngine, MenuIconData, NativeItemRule, NativeMenuItem,
    NativeOperation, UiLocale, default_nilesoft_config, read_frame, write_frame,
};

const WARMUP: usize = 20;
const SAMPLES: usize = 300;

fn measure<T>(name: &str, mut run: impl FnMut() -> T) -> T {
    // Consume the result before stopping the clock. Drop it outside the interval.
    let mut timed = || {
        let start = Instant::now();
        let output = black_box(run());
        (start.elapsed().as_nanos(), output)
    };
    let (first, result) = timed();
    for _ in 0..WARMUP {
        timed();
    }
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        samples.push(timed().0);
    }
    samples.sort_unstable();
    let us = |ns: u128| ns as f64 / 1000.0;
    let percentile = |p: usize| us(samples[(SAMPLES * p).div_ceil(100) - 1]);
    println!(
        "{name:<22} {:>10.2} {:>10.2} {:>10.2}",
        us(first),
        percentile(50),
        percentile(95)
    );
    result
}

// Synthetic extension menus with a mix of Chinese, English and dynamic labels.
// Each provider has 32 actions, with 60 icons in the expanded tree.
const GROUPS: [(&str, [&str; 2], &str); 5] = [
    ("压缩工具", ["7-Zip", "Bandizip"], "压缩为“资料包"),
    ("传输与云盘", ["复制到", "移动到"], "项目文件夹"),
    ("编辑器", ["Open with Code", "Open with Cursor"], "工作区"),
    ("图片处理", ["调整大小", "转换格式"], "导出预设"),
    (
        "开发工具",
        ["TortoiseGit", "TortoiseSVN"],
        "切换分支 release-",
    ),
];

fn long_context(deferred: bool) -> MenuContext {
    let mut ctx = MenuContext::sample_multi_select_for(UiLocale::ZhCn);
    let folder = ctx.directory.as_deref().unwrap();
    ctx.paths = (1..=100)
        .map(|n| format!(r"{folder}\项目交付文档 第 {n:03} 版.pdf"))
        .collect();
    let icon = MenuIconData::from_rgba(16, 16, &[0x80; 16 * 16 * 4]).unwrap();
    let mut id = 0x2000;
    for (_, providers, prefix) in GROUPS {
        for provider in providers {
            let mut submenu = NativeMenuItem {
                title: provider.into(),
                raw_title: provider.into(),
                deferred,
                icon_rgba: Some(icon.clone()),
                ..Default::default()
            };
            if !deferred {
                for n in 1..=32 {
                    id += 1;
                    let suffix = if prefix.starts_with("压缩") {
                        ".zip”"
                    } else {
                        ""
                    };
                    let title = format!("{prefix}{n:02}{suffix}");
                    submenu.children.push(NativeMenuItem {
                        command_id: id,
                        raw_title: title.clone(),
                        title,
                        enabled: n % 11 != 0,
                        icon_rgba: (n <= 5).then(|| icon.clone()),
                        ..Default::default()
                    });
                }
            }
            ctx.native_items.push(submenu);
        }
    }
    ctx
}

fn group_rules(root_only: bool) -> impl Iterator<Item = NativeItemRule> {
    GROUPS
        .into_iter()
        .map(move |(name, [a, b], prefix)| NativeItemRule {
            id: format!("group-{name}"),
            enabled: true,
            title: None,
            verb: None,
            find: vec![
                format!("{a}*"),
                format!("{b}*"),
                format!("{prefix}*"),
                "!*32*".into(),
            ],
            parent_path: root_only.then(Vec::new),
            condition: Default::default(),
            operation: NativeOperation::MoveToSubmenu {
                submenu_title: name.into(),
                submenu_icon: None,
            },
        })
}

fn main() {
    println!("Arem core | first call per stage | {WARMUP} warmup | {SAMPLES} warm samples");
    println!("stage                    first_us     p50_us     p95_us");
    let cfg = default_nilesoft_config();
    let file = MenuContext::sample_file_for(UiLocale::ZhCn);
    let deferred = long_context(true);
    let full = long_context(false);
    for (label, ctx) in [
        ("resolve/file", &file),
        ("resolve/deferred", &deferred),
        ("resolve/expanded", &full),
    ] {
        measure(label, || {
            MenuEngine::resolve(black_box(&cfg), black_box(ctx), None)
        });
    }
    let grouped = |label, root_only| {
        let mut grouped_cfg = cfg.clone();
        grouped_cfg.native_rules.extend(group_rules(root_only));
        measure(label, || {
            MenuEngine::resolve(black_box(&grouped_cfg), black_box(&full), None)
        })
    };
    let menu = grouped("resolve/find-root", true);
    let hits = measure("search/group+title", || {
        black_box(&menu).filter_flat(black_box("传输 项目"))
    });
    assert_eq!(hits.len(), 64, "group and title must both match");
    let stress = grouped("resolve/find-all", false);
    let nested = stress.filter_flat("传输 项目");
    assert_eq!(
        nested.iter().filter(|a| a.breadcrumb.len() == 3).count(),
        62
    );

    let rows = |ctx: &MenuContext| {
        ctx.native_items
            .iter()
            .map(|item| 1 + item.children.len())
            .sum::<usize>()
    };
    println!(
        "rows file={} deferred={} expanded={} search_hits={}",
        rows(&file),
        rows(&deferred),
        rows(&full),
        hits.len()
    );
    for (label, context) in [("deferred", deferred), ("expanded", full)] {
        let request = IpcRequest::ShowContextMenu {
            request_id: 1,
            context,
        };
        let frame = measure(&format!("encode/{label}"), || {
            let mut bytes = Vec::new();
            write_frame(&mut bytes, black_box(&request)).unwrap();
            bytes
        });
        let decoded: IpcRequest = measure(&format!("decode/{label}"), || {
            read_frame(black_box(frame.as_slice())).unwrap()
        });
        assert_eq!(decoded, request);
        println!("{label} frame_bytes={}", frame.len());
    }
}
