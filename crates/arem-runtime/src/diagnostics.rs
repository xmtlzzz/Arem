//! Bounded, in-memory measurements. Never retain paths, menu titles or commands.
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arem_core::{IconCaptureStats, IpcResponse, MenuContext, UiLocale, context::MenuCaptureStats};

const LIMIT: usize = 128;
pub const COOLDOWN_REASON: &str = "Arem is recovering from repeated display failures";
const RETRY_AFTER: Duration = Duration::from_secs(30);
const FAILURE_LIMIT: u8 = 3;
// This may overlap Explorer capture or precede the first request entirely.
// Keep it separate from per-request sums, including after a GPU reattach.
static STARTUP: OnceLock<[Duration; 3]> = OnceLock::new();

pub fn record_startup(platform: Duration, launch: Duration, components: Duration) {
    let _ = STARTUP.set([platform, launch, components]);
}

static HISTORY: Mutex<History> = Mutex::new(History {
    samples: VecDeque::new(),
    fallback: None,
    nilesoft: None,
    submenus: 0,
    last_icons: None,
    native_displays: 0,
    gpui_displays: 0,
    native_fallbacks: 0,
    last_native_fallback: None,
    native_fallback_reasons: BTreeMap::new(),
    last_probe_start_unix_us: None,
    last_shell_phases_us: None,
    recovery: Recovery {
        failures: 0,
        until: None,
        trips: 0,
    },
});

#[derive(Default)]
struct Recovery {
    failures: u8,
    until: Option<Instant>,
    trips: u64,
}

impl Recovery {
    fn remaining(&self, now: Instant) -> Duration {
        self.until
            .map(|t| t.saturating_duration_since(now))
            .unwrap_or_default()
    }

    fn observe(&mut self, now: Instant, shown: bool, reason: Option<&str>) {
        if !self.remaining(now).is_zero() {
            return;
        }
        if shown {
            self.failures = 0;
        } else if matches!(reason, Some("timeout" | "unavailable")) {
            self.failures += 1;
            if self.failures == FAILURE_LIMIT {
                self.failures = 0;
                self.trips += 1;
                self.until = Some(now + RETRY_AFTER);
            }
        }
    }
}

pub fn cooling_down() -> bool {
    !HISTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .recovery
        .remaining(Instant::now())
        .is_zero()
}

pub fn retry_now() {
    let mut h = HISTORY.lock().unwrap_or_else(PoisonError::into_inner);
    h.recovery.until = None;
    h.recovery.failures = 0;
}

#[derive(Clone, Copy)]
pub struct BuildTime {
    pub start: Instant,
    pub end: Instant,
    pub cold: bool,
}

struct Sample {
    values: [Option<u64>; 10],
    cold: Option<bool>,
}

#[derive(Default)]
struct History {
    samples: VecDeque<Sample>,
    recovery: Recovery,
    fallback: Option<&'static str>,
    nilesoft: Option<bool>,
    submenus: u32,
    last_icons: Option<(IconCaptureStats, u64)>,
    native_displays: u64,
    gpui_displays: u64,
    native_fallbacks: u64,
    last_native_fallback: Option<&'static str>,
    native_fallback_reasons: BTreeMap<&'static str, u64>,
    last_probe_start_unix_us: Option<u64>,
    last_shell_phases_us: Option<[u64; 4]>,
}

/// Which renderer produced a displayed menu. Never contains paths or titles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RendererKind {
    #[default]
    Gpui,
    Win32Native,
}

pub struct Request {
    received: Instant,
    capture: Option<MenuCaptureStats>,
    delivery_us: Option<u64>,
    build: Option<BuildTime>,
    renderer: RendererKind,
}

impl Request {
    pub fn start(context: &MenuContext) -> Self {
        let received = Instant::now();
        let capture = context.capture.as_deref().copied();
        // Only this estimate spans processes. Reject clock changes and
        // missing timestamps instead of recording them as fast transfers.
        let delivery_us = capture.and_then(|data| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_micros() as u64;
            now.checked_sub(data.sent_unix_us)
                .filter(|us| *us <= 10_000_000)
        });
        Self {
            received,
            capture,
            delivery_us,
            build: None,
            renderer: RendererKind::Gpui,
        }
    }

    pub fn with_build(mut self, build: Option<BuildTime>) -> Self {
        self.build = build;
        self
    }

    pub fn with_renderer(mut self, renderer: RendererKind) -> Self {
        self.renderer = renderer;
        self
    }

    pub fn finish(self, visible: Option<Instant>, response: IpcResponse) -> IpcResponse {
        let mut history = HISTORY.lock().unwrap_or_else(PoisonError::into_inner);
        history.record(self, visible, &response);
        response
    }
}

pub fn record_bypass(reason: &str) {
    HISTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .fallback = Some(reason_code(reason));
}

/// Records one bounded, path-free pre-display native fallback reason code.
pub fn record_native_fallback(reason: &'static str) {
    HISTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .record_native_fallback(reason);
}

pub fn last_native_fallback_code() -> Option<&'static str> {
    HISTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .last_native_fallback
}

fn reason_code(reason: &str) -> &'static str {
    match reason {
        "Arem menu did not appear in time" => "timeout",
        "The source process or window is excluded" => "excluded",
        "Arem resolved an empty menu" => "empty",
        "Arem is disabled" => "paused",
        "The native menu bypass key is pressed" => "key",
        COOLDOWN_REASON => "cooldown",
        _ => "unavailable",
    }
}

impl History {
    fn record_native_fallback(&mut self, reason: &'static str) {
        self.native_fallbacks = self.native_fallbacks.saturating_add(1);
        self.last_native_fallback = Some(reason);
        let count = self.native_fallback_reasons.entry(reason).or_default();
        *count = count.saturating_add(1);
    }

    fn record(&mut self, request: Request, visible: Option<Instant>, response: &IpcResponse) {
        let reason = if let IpcResponse::FallbackNative { reason, .. } = response {
            Some(reason_code(reason))
        } else {
            None
        };
        self.recovery
            .observe(Instant::now(), visible.is_some(), reason);
        if reason.is_some() && reason != Some("cooldown") {
            self.fallback = reason;
        }
        if visible.is_some() {
            // Every visible display invalidates the previous probe timestamp,
            // even if this display lacks a capture or valid delivery.
            self.last_probe_start_unix_us = None;
            self.last_shell_phases_us = None;
            match request.renderer {
                RendererKind::Gpui => {
                    self.gpui_displays = self.gpui_displays.saturating_add(1);
                }
                RendererKind::Win32Native => {
                    self.native_displays = self.native_displays.saturating_add(1);
                }
            }
        }
        let Some(data) = request.capture else { return };
        if visible.is_some() {
            self.last_shell_phases_us = data.shell_phases_us;
        }
        self.nilesoft = Some(data.nilesoft_loaded);
        self.submenus = data.initialized_submenus;
        if let Some(icon_stats) = data.icon_stats {
            self.last_icons = Some((icon_stats, data.icons_us));
        }
        let (Some(at), Some(delivery)) = (visible, request.delivery_us) else {
            return;
        };
        let ui_us = at.saturating_duration_since(request.received).as_micros() as u64;
        if self.samples.len() == LIMIT {
            self.samples.pop_front();
        }
        let micros = |end: Instant, start| end.saturating_duration_since(start).as_micros() as u64;
        let total = data
            .probe_us
            .saturating_add(data.total_us)
            .saturating_add(delivery)
            .saturating_add(ui_us);
        // sent_unix_us is taken after capture ends, while probe_us and total_us
        // are monotonic durations; subtracting them approximates probe start.
        // It omits gaps between ping/capture/send and clock-source grain or
        // truncation (so it can be slightly late), and wall-clock adjustments
        // still affect it. Underflow or a missing timestamp must not reuse an
        // older sample's value.
        self.last_probe_start_unix_us =
            estimate_probe_start_unix_us(data.sent_unix_us, data.probe_us, data.total_us);
        self.samples.push_back(Sample {
            values: [
                Some(data.probe_us),
                Some(data.total_us),
                Some(data.icons_us),
                Some(delivery),
                Some(ui_us),
                data.initialization_us,
                request.build.map(|b| micros(b.start, request.received)),
                request.build.map(|b| micros(b.end, b.start)),
                request.build.map(|b| micros(at, b.end)),
                Some(total),
            ],
            cold: request.build.map(|b| b.cold),
        });
    }

    fn percentiles(&self, column: usize, cold: Option<bool>) -> Option<(usize, u64, u64)> {
        let mut values: Vec<_> = self
            .samples
            .iter()
            .filter(|s| cold.is_none() || s.cold == cold)
            .filter_map(|s| s.values[column])
            .collect();
        if values.is_empty() {
            return None;
        }
        values.sort_unstable();
        let percentile = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
        Some((values.len(), percentile(50), percentile(95)))
    }
}

fn estimate_probe_start_unix_us(sent_unix_us: u64, probe_us: u64, total_us: u64) -> Option<u64> {
    sent_unix_us
        .checked_sub(probe_us)
        .and_then(|us| us.checked_sub(total_us))
        .filter(|us| *us != 0)
}

fn format_probe_start_row(unix_us: u64) -> String {
    format!("AremProbeStartUs {unix_us}")
}

fn format_shell_phases_row(phases: [u64; 4]) -> String {
    format!(
        "AremShellPhasesUs {} {} {} {}",
        phases[0], phases[1], phases[2], phases[3]
    )
}

fn summary_with(locale: UiLocale, include_probe_start: bool) -> Vec<String> {
    let history = HISTORY.lock().unwrap_or_else(PoisonError::into_inner);
    render_summary(&history, locale, include_probe_start)
}

pub fn summary(locale: UiLocale) -> Vec<String> {
    summary_with(locale, false)
}

/// IPC `--menu-timings` view; keeps the probe timestamp out of Studio.
pub(crate) fn ipc_summary(locale: UiLocale) -> Vec<String> {
    summary_with(locale, true)
}

fn render_summary(history: &History, locale: UiLocale, include_probe_start: bool) -> Vec<String> {
    let zh = locale == UiLocale::ZhCn;
    let mut rows = Vec::new();
    if let Some(parts) = STARTUP.get() {
        let [platform, launch, components] = parts.map(|d| d.as_secs_f64() * 1000.);
        rows.push(if zh {
            format!("本进程首次图形启动（毫秒）· 平台 {platform:.2} · 图形启动 {launch:.2} · 组件 {components:.2}")
        } else {
            format!("Initial UI startup (ms) · platform {platform:.2} · graphics launch {launch:.2} · components {components:.2}")
        });
    }
    let recovery = &history.recovery;
    if recovery.trips > 0 {
        let trips = recovery.trips;
        let seconds = recovery.remaining(Instant::now()).as_secs_f64().ceil() as u64;
        rows.push(if zh {
            format!("连续显示失败后自动放行 {trips} 次 · 距下次尝试 {seconds} 秒")
        } else {
            format!(
                "Automatic bypass periods after display failures · {trips} · Retry in {seconds}s"
            )
        });
    }
    if let Some(reason) = history.fallback {
        let (cn, en) = match reason {
            "timeout" => ("菜单显示超时", "Menu display timed out"),
            "excluded" => ("命中排除列表", "Matched an exclusion"),
            "empty" => ("没有可显示的菜单项", "No menu entries"),
            "paused" => ("已暂停接管", "Arem is paused"),
            "key" => ("按下了绕过键", "Bypass key pressed"),
            _ => ("菜单窗口不可用", "Menu window unavailable"),
        };
        rows.push(if zh {
            format!("应用最近一次放行 · {cn}")
        } else {
            format!("Last app fallback · {en}")
        });
    }
    if let Some(loaded) = history.nilesoft {
        let n = history.submenus;
        rows.push(if zh {
            format!(
                "最近一次采集初始化了 {n} 个子菜单 · {}",
                if loaded {
                    "同时检测到 Nilesoft Shell"
                } else {
                    "未检测到 Nilesoft Shell"
                }
            )
        } else {
            format!(
                "Last capture initialized {n} submenus · Nilesoft Shell {}",
                if loaded { "detected" } else { "not detected" }
            )
        });
    }
    if let Some((icons, icons_us)) = history.last_icons {
        let kib = icons.image_bytes as f64 / 1024.0;
        let ms = icons_us as f64 / 1000.0;
        rows.push(format_icon_summary(zh, icons, kib, ms));
    }
    rows.extend(history.renderer_rows(zh));
    if include_probe_start && let Some(phases) = history.last_shell_phases_us {
        rows.push(format_shell_phases_row(phases));
    }
    if history.samples.is_empty() {
        rows.push(if zh { "使用新版组件在文件夹里打开右键菜单，关闭后点刷新查看耗时。" } else { "Open and close a folder menu with the updated extension, then refresh to see timings." }.into());
        return rows;
    }
    if let Some(latest) = history.samples.back() {
        let ms = |i: usize| {
            latest.values[i]
                .map(|us| format!("{:.2}", us as f64 / 1000.))
                .unwrap_or_else(|| "—".into())
        };
        let (capture, queue, model, window, total) = (ms(1), ms(6), ms(7), ms(8), ms(9));
        rows.push(if zh {
            format!("上次显示（毫秒）· 采集 {capture} · 排队 {queue} · 构建 {model} · 显示 {window} · 总计约 {total}")
        } else {
            format!("Last display (ms) · capture {capture} · queue {queue} · model {model} · display {window} · estimated total {total}")
        });
    }
    let n = history.samples.len();
    rows.push(if zh {
        format!("最近 {n} 次显示 · 中位数 / P95（毫秒）")
    } else {
        format!("Last {n} displays · median / P95 (ms)")
    });
    let labels = if zh {
        [
            "服务探测",
            "菜单采集（含图标）",
            "其中图标耗时",
            "请求传输（估算）",
            "收到请求至窗口可见",
            "采集中的系统与扩展初始化",
            "请求排队与配置准备",
            "规则解析与菜单构建",
            "构建完成至窗口可见",
            "探测至窗口可见（估算）",
            "  新建窗口",
            "  已有窗口",
        ]
    } else {
        [
            "Service probe",
            "Capture including icons",
            "Of which icons",
            "Request delivery (estimated)",
            "Receipt to visible window",
            "Shell and extension initialization within capture",
            "Queue and settings preparation",
            "Rules and menu model",
            "Model ready to visible window",
            "Probe to visible window (estimated)",
            "  No existing windows",
            "  Existing windows",
        ]
    };
    for (index, label) in labels.iter().enumerate() {
        let cold = match index {
            10 => Some(true),
            11 => Some(false),
            _ => None,
        };
        let Some((count, p50, p95)) = history.percentiles(index.min(9), cold) else {
            continue;
        };
        rows.push(format!(
            "{label}    {:.2} / {:.2}   (n={count})",
            p50 as f64 / 1000.0,
            p95 as f64 / 1000.0
        ));
    }
    if include_probe_start && let Some(unix_us) = history.last_probe_start_unix_us {
        rows.push(format_probe_start_row(unix_us));
    }
    rows
}

fn native_fallback_label(reason: &'static str) -> (&'static str, &'static str) {
    match reason {
        "inspector_armed" => ("Studio 检查器已就绪", "Studio inspector armed"),
        "screen_reader" => ("读屏软件已启用", "Screen reader active"),
        "icon_pack" => ("自定义图标包", "Custom icon pack"),
        "unsupported_theme" => ("主题需要 GPUI 绘制", "Theme requires GPUI"),
        "unsupported_scene" => ("场景不在小范围试用内", "Scene outside the trial scope"),
        "empty_menu" => ("菜单为空", "Empty resolved menu"),
        "window_init_failed" => ("原生窗口初始化失败", "Native window initialization failed"),
        "native_off" => ("Win32 渲染未启用", "Win32 renderer is off"),
        "compat_unavailable" => ("兼容渲染器不可用", "Compatibility renderer unavailable"),
        "taskbar" => ("任务栏菜单回退", "Taskbar menu fallback"),
        _ => ("其他原因", "Other reason"),
    }
}

impl History {
    fn renderer_rows(&self, zh: bool) -> Vec<String> {
        if self.native_displays == 0 && self.native_fallbacks == 0 {
            return Vec::new();
        }
        let native = self.native_displays;
        let gpui = self.gpui_displays;
        let fallbacks = self.native_fallbacks;
        let mut rows = vec![if zh {
            format!(
                "渲染器统计 · Win32 原生 {native} 次 · GPUI {gpui} 次 · 展示前回退 {fallbacks} 次"
            )
        } else {
            format!(
                "Renderer usage · Win32 native {native} · GPUI {gpui} · pre-display fallbacks {fallbacks}"
            )
        }];
        if let Some(reason) = self.last_native_fallback {
            let (cn, en) = native_fallback_label(reason);
            let count = self
                .native_fallback_reasons
                .get(reason)
                .copied()
                .unwrap_or(0);
            rows.push(if zh {
                format!("最近展示前回退 · {cn}（{count} 次）")
            } else {
                format!("Last pre-display fallback · {en} ({count})")
            });
        }
        rows
    }
}

fn format_icon_summary(zh: bool, icons: IconCaptureStats, kib: f64, ms: f64) -> String {
    let skip_part = if icons.skipped_builtin > 0 {
        if zh {
            format!(" · 跳过内置 {}", icons.skipped_builtin)
        } else {
            format!(" · skipped_builtin {}", icons.skipped_builtin)
        }
    } else if icons.would_skip_builtin > 0 {
        if zh {
            format!(" · 可跳过内置 {}", icons.would_skip_builtin)
        } else {
            format!(" · would_skip {}", icons.would_skip_builtin)
        }
    } else {
        String::new()
    };
    if zh {
        format!(
            "上次图标采集 · 候选 {} · 转换 {} · 失败 {} · 超预算 {}{skip_part} · {kib:.1} KiB · 耗时 {ms:.2} ms",
            icons.candidates, icons.converted, icons.failed, icons.budget_capped
        )
    } else {
        format!(
            "Last icon capture · candidates {} · converted {} · failed {} · capped {}{skip_part} · {kib:.1} KiB · {ms:.2} ms",
            icons.candidates, icons.converted, icons.failed, icons.budget_capped
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn three_display_failures_bypass_then_retry_without_counting_manual_bypasses() {
        let mut r = Recovery::default();
        let t = Instant::now();
        for reason in ["key", "excluded", "paused", "empty", "cooldown"] {
            r.observe(t, false, Some(reason));
        }
        assert_eq!(r.failures, 0);
        r.observe(t, false, Some("unavailable"));
        r.observe(t, true, None);
        assert_eq!(r.failures, 0);
        for reason in ["timeout", "timeout", "unavailable"] {
            assert!(r.remaining(t).is_zero());
            r.observe(t, false, Some(reason));
        }
        assert_eq!(r.remaining(t), RETRY_AFTER);
        r.observe(t + Duration::from_secs(5), false, Some("timeout"));
        assert!(r.remaining(t + RETRY_AFTER).is_zero());
        assert_eq!(r.trips, 1);
        assert_eq!(r.failures, 0);
    }

    #[test]
    fn sample_totals_exclude_overlapping_phases_and_split_cold_and_warm() {
        let mut h = History::default();
        let now = Instant::now();
        let us = Duration::from_micros;
        for (cold, duration) in [(true, 400), (false, 200)] {
            h.record(
                Request {
                    received: now,
                    capture: Some(MenuCaptureStats {
                        probe_us: 7,
                        total_us: 50,
                        initialization_us: Some(20),
                        icons_us: 15,
                        ..Default::default()
                    }),
                    delivery_us: Some(3),
                    build: Some(BuildTime {
                        start: now + us(10),
                        end: now + us(60),
                        cold,
                    }),
                    renderer: RendererKind::Gpui,
                },
                Some(now + us(duration)),
                &IpcResponse::Dismissed { request_id: 1 },
            );
        }
        assert_eq!(h.percentiles(9, Some(true)), Some((1, 460, 460)));
        assert_eq!(h.percentiles(9, Some(false)), Some((1, 260, 260)));
        assert_eq!(h.percentiles(7, None), Some((2, 50, 50)));
        assert_eq!(h.percentiles(8, None), Some((2, 140, 340)));
    }

    #[test]
    fn samples_are_bounded_and_exclude_time_spent_choosing_an_action() {
        let mut history = History::default();
        let now = Instant::now();
        for i in 0..=LIMIT {
            let sample = Request {
                received: now,
                capture: Some(MenuCaptureStats::default()),
                delivery_us: Some(250),
                build: None,
                renderer: RendererKind::Gpui,
            };
            history.record(
                sample,
                Some(now + Duration::from_micros(i as u64)),
                &IpcResponse::Dismissed { request_id: 1 },
            );
        }
        assert_eq!(history.samples.len(), LIMIT);
        assert_eq!(history.percentiles(3, None), Some((LIMIT, 250, 250)));
        assert_eq!(history.percentiles(4, None), Some((LIMIT, 64, 122)));
        assert_eq!(history.percentiles(5, None), None);
    }

    #[test]
    fn fallback_is_not_counted_as_a_shown_menu() {
        let mut history = History::default();
        history.record(
            Request::start(&MenuContext::default()),
            None,
            &IpcResponse::FallbackNative {
                request_id: 2,
                reason: "Arem menu did not appear in time".into(),
            },
        );
        assert!(history.samples.is_empty());
        assert_eq!(history.fallback, Some("timeout"));
    }

    #[test]
    fn icon_capture_summary_records_counts_and_skips_legacy_hooks() {
        let mut history = History::default();
        let now = Instant::now();
        history.record(
            Request {
                received: now,
                capture: Some(MenuCaptureStats {
                    icons_us: 1200,
                    icon_stats: None,
                    ..Default::default()
                }),
                delivery_us: Some(10),
                build: None,
                renderer: RendererKind::Gpui,
            },
            Some(now + Duration::from_micros(50)),
            &IpcResponse::Dismissed { request_id: 1 },
        );
        assert_eq!(history.last_icons, None);

        let stats = IconCaptureStats {
            candidates: 18,
            converted: 15,
            failed: 2,
            budget_capped: 1,
            skipped_builtin: 0,
            would_skip_builtin: 0,
            image_bytes: 15 * 1024,
        };
        history.record(
            Request {
                received: now,
                capture: Some(MenuCaptureStats {
                    icons_us: 2350,
                    icon_stats: Some(stats),
                    ..Default::default()
                }),
                delivery_us: Some(10),
                build: None,
                renderer: RendererKind::Gpui,
            },
            Some(now + Duration::from_micros(50)),
            &IpcResponse::Dismissed { request_id: 2 },
        );
        assert_eq!(history.last_icons, Some((stats, 2350)));
        let en = format_icon_summary(false, stats, 15.0, 2.35);
        assert!(en.contains("candidates 18"));
        assert!(en.contains("converted 15"));
        assert!(en.contains("failed 2"));
        assert!(en.contains("capped 1"));
        assert!(en.contains("15.0 KiB"));
        assert!(!en.contains("skipped_builtin"));

        let skipped = IconCaptureStats {
            skipped_builtin: 4,
            ..stats
        };
        assert!(format_icon_summary(false, skipped, 11.0, 1.4).contains("skipped_builtin 4"));
        assert!(format_icon_summary(true, skipped, 11.0, 1.4).contains("跳过内置 4"));
        let observed = IconCaptureStats {
            would_skip_builtin: 3,
            ..stats
        };
        assert!(format_icon_summary(false, observed, 15.0, 2.3).contains("would_skip 3"));
        assert!(format_icon_summary(true, observed, 15.0, 2.3).contains("可跳过内置 3"));
    }

    #[test]
    fn probe_start_estimate_uses_checked_subtraction_and_rejects_invalid_values() {
        assert_eq!(
            estimate_probe_start_unix_us(1_700_000_000_000_000, 120, 300),
            Some(1_699_999_999_999_580)
        );
        assert_eq!(estimate_probe_start_unix_us(0, 0, 0), None);
        assert_eq!(estimate_probe_start_unix_us(100, 101, 0), None);
        assert_eq!(estimate_probe_start_unix_us(100, 99, 2), None);
        assert_eq!(estimate_probe_start_unix_us(100, 50, 50), None);
        assert_eq!(
            estimate_probe_start_unix_us(u64::MAX, 0, 1),
            Some(u64::MAX - 1)
        );
    }

    #[test]
    fn latest_probe_start_clears_on_every_visible_display_without_valid_delivery() {
        let mut history = History::default();
        let now = Instant::now();
        let show = |capture: Option<MenuCaptureStats>, delivery_us: Option<u64>| Request {
            received: now,
            capture,
            delivery_us,
            build: None,
            renderer: RendererKind::Gpui,
        };
        let visible = Some(now + Duration::from_micros(50));
        let response = IpcResponse::Dismissed { request_id: 1 };
        let valid = MenuCaptureStats {
            sent_unix_us: 1_700_000_000_000_000,
            probe_us: 120,
            total_us: 300,
            ..Default::default()
        };

        history.record(show(Some(valid), Some(10)), visible, &response);
        assert_eq!(
            history.last_probe_start_unix_us,
            Some(1_699_999_999_999_580)
        );
        assert_eq!(
            format_probe_start_row(history.last_probe_start_unix_us.unwrap()),
            "AremProbeStartUs 1699999999999580"
        );

        history.record(show(None, None), visible, &response);
        assert_eq!(history.last_probe_start_unix_us, None);

        history.record(show(Some(valid), Some(10)), visible, &response);
        assert_eq!(
            history.last_probe_start_unix_us,
            Some(1_699_999_999_999_580)
        );
        history.record(show(Some(valid), None), visible, &response);
        assert_eq!(history.last_probe_start_unix_us, None);

        history.record(show(Some(valid), Some(10)), visible, &response);
        history.record(
            show(
                Some(MenuCaptureStats {
                    sent_unix_us: 100,
                    probe_us: 99,
                    total_us: 2,
                    ..Default::default()
                }),
                Some(10),
            ),
            visible,
            &response,
        );
        assert_eq!(history.last_probe_start_unix_us, None);
        assert!(
            !render_summary(&history, UiLocale::EnUs, true)
                .iter()
                .any(|row| row.starts_with("AremProbeStartUs "))
        );
    }

    #[test]
    fn only_ipc_summary_appends_probe_start_row() {
        let mut history = History::default();
        let now = Instant::now();
        history.record(
            Request {
                received: now,
                capture: Some(MenuCaptureStats {
                    sent_unix_us: 1_700_000_000_000_000,
                    probe_us: 120,
                    total_us: 300,
                    ..Default::default()
                }),
                delivery_us: Some(10),
                build: None,
                renderer: RendererKind::Gpui,
            },
            Some(now + Duration::from_micros(50)),
            &IpcResponse::Dismissed { request_id: 1 },
        );
        for locale in [UiLocale::EnUs, UiLocale::ZhCn] {
            let studio = render_summary(&history, locale, false);
            assert!(
                !studio
                    .iter()
                    .any(|row| row.starts_with("AremProbeStartUs "))
            );
            let ipc = render_summary(&history, locale, true);
            assert_eq!(ipc.len(), studio.len() + 1);
            assert_eq!(&ipc[..studio.len()], &studio[..]);
            assert_eq!(
                ipc.last().map(String::as_str),
                Some("AremProbeStartUs 1699999999999580")
            );
        }
    }

    #[test]
    fn shell_phases_row_is_ipc_only_decimal_and_clears_stale_samples() {
        let mut history = History::default();
        let now = Instant::now();
        let visible = Some(now + Duration::from_micros(50));
        let response = IpcResponse::Dismissed { request_id: 1 };
        let request = |phases| Request {
            received: now,
            capture: Some(MenuCaptureStats {
                shell_phases_us: phases,
                ..Default::default()
            }),
            delivery_us: Some(10),
            build: None,
            renderer: RendererKind::Gpui,
        };
        history.record(request(Some([11, 22, 33, 44])), visible, &response);
        let ipc = render_summary(&history, UiLocale::EnUs, true);
        let shell_rows: Vec<_> = ipc
            .iter()
            .filter(|row| row.starts_with("AremShellPhasesUs "))
            .collect();
        assert_eq!(shell_rows.len(), 1);
        assert_eq!(shell_rows[0].as_str(), "AremShellPhasesUs 11 22 33 44");
        assert!(!ipc.iter().any(|row| row.contains('\n')));
        for locale in [UiLocale::EnUs, UiLocale::ZhCn] {
            let studio = render_summary(&history, locale, false);
            assert!(
                !studio
                    .iter()
                    .any(|row| row.starts_with("AremShellPhasesUs "))
            );
        }

        history.record(request(None), visible, &response);
        assert!(
            !render_summary(&history, UiLocale::EnUs, true)
                .iter()
                .any(|row| row.starts_with("AremShellPhasesUs "))
        );

        history.record(request(Some([5, 6, 7, 8])), visible, &response);
        history.record(
            Request {
                received: now,
                capture: None,
                delivery_us: None,
                build: None,
                renderer: RendererKind::Gpui,
            },
            visible,
            &response,
        );
        assert!(
            !render_summary(&history, UiLocale::EnUs, true)
                .iter()
                .any(|row| row.starts_with("AremShellPhasesUs "))
        );
    }

    #[test]
    fn renderer_counts_and_native_fallback_summary_use_only_bounded_static_codes() {
        let mut history = History::default();
        let now = Instant::now();
        for renderer in [RendererKind::Win32Native, RendererKind::Gpui] {
            history.record(
                Request {
                    received: now,
                    capture: None,
                    delivery_us: None,
                    build: None,
                    renderer,
                },
                Some(now),
                &IpcResponse::Dismissed { request_id: 1 },
            );
        }
        history.record_native_fallback("unsupported_theme");
        history.record_native_fallback("unsupported_theme");
        history.record_native_fallback("window_init_failed");

        assert_eq!(history.native_displays, 1);
        assert_eq!(history.gpui_displays, 1);
        assert_eq!(history.native_fallbacks, 3);
        assert_eq!(history.last_native_fallback, Some("window_init_failed"));
        assert_eq!(
            history.native_fallback_reasons.get("unsupported_theme"),
            Some(&2)
        );
        assert_eq!(
            history.native_fallback_reasons.get("window_init_failed"),
            Some(&1)
        );

        let zh = history.renderer_rows(true);
        assert_eq!(zh.len(), 2);
        assert!(zh[0].contains("Win32 原生 1 次"));
        assert!(zh[0].contains("GPUI 1 次"));
        assert!(zh[0].contains("展示前回退 3 次"));
        assert!(zh[1].contains("原生窗口初始化失败"));

        let en = history.renderer_rows(false);
        assert_eq!(en.len(), 2);
        assert!(en[0].contains("Win32 native 1"));
        assert!(en[0].contains("GPUI 1"));
        assert!(en[0].contains("pre-display fallbacks 3"));
        assert!(en[1].contains("Native window initialization failed"));

        // The existing summary line shapes remain untouched and byte-compatible.
        assert_eq!(
            native_fallback_label("empty_menu"),
            ("菜单为空", "Empty resolved menu")
        );
    }
}
