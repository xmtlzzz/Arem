//! Bounded, in-memory measurements. Never retain paths, menu titles or commands.
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use arem_core::{IpcResponse, MenuContext, UiLocale, context::MenuCaptureStats};

const LIMIT: usize = 128;
static HISTORY: Mutex<History> = Mutex::new(History {
    samples: VecDeque::new(),
    fallback: None,
    nilesoft: None,
    submenus: 0,
});

#[derive(Default)]
struct History {
    samples: VecDeque<[u64; 5]>,
    fallback: Option<&'static str>,
    nilesoft: Option<bool>,
    submenus: u32,
}

pub struct Request {
    received: Instant,
    capture: Option<MenuCaptureStats>,
    delivery_us: Option<u64>,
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
        }
    }

    pub fn finish(self, visible: Option<Instant>, response: IpcResponse) -> IpcResponse {
        let mut history = HISTORY.lock().unwrap_or_else(PoisonError::into_inner);
        history.record(self, visible, &response);
        response
    }
}

impl History {
    fn record(&mut self, request: Request, visible: Option<Instant>, response: &IpcResponse) {
        if let IpcResponse::FallbackNative { reason, .. } = response {
            self.fallback = Some(match reason.as_str() {
                "Arem menu did not appear in time" => "timeout",
                "The source process or window is excluded" => "excluded",
                "Arem resolved an empty menu" => "empty",
                "Arem is disabled" => "paused",
                "The native menu bypass key is pressed" => "key",
                _ => "unavailable",
            });
        }
        let Some(data) = request.capture else { return };
        self.nilesoft = Some(data.nilesoft_loaded);
        self.submenus = data.initialized_submenus;
        let (Some(at), Some(delivery)) = (visible, request.delivery_us) else {
            return;
        };
        let ui_us = at.saturating_duration_since(request.received).as_micros() as u64;
        if self.samples.len() == LIMIT {
            self.samples.pop_front();
        }
        self.samples
            .push_back([data.probe_us, data.total_us, data.icons_us, delivery, ui_us]);
    }

    fn percentiles(&self, column: usize) -> (u64, u64) {
        let mut values: Vec<_> = self.samples.iter().map(|s| s[column]).collect();
        values.sort_unstable();
        let percentile = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
        (percentile(50), percentile(95))
    }
}

pub fn summary(locale: UiLocale) -> Vec<String> {
    let history = HISTORY.lock().unwrap_or_else(PoisonError::into_inner);
    let zh = locale == UiLocale::ZhCn;
    let mut rows = Vec::new();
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
    if history.samples.is_empty() {
        rows.push(if zh { "使用新版组件在文件夹里打开右键菜单，关闭后点刷新查看耗时。" } else { "Open and close a folder menu with the updated extension, then refresh to see timings." }.into());
        return rows;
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
        ]
    } else {
        [
            "Service probe",
            "Capture including icons",
            "Of which icons",
            "Request delivery (estimated)",
            "Receipt to visible window",
        ]
    };
    for (index, label) in labels.iter().enumerate() {
        let (p50, p95) = history.percentiles(index);
        rows.push(format!(
            "{label}    {:.2} / {:.2}",
            p50 as f64 / 1000.0,
            p95 as f64 / 1000.0
        ));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn samples_are_bounded_and_exclude_time_spent_choosing_an_action() {
        let mut history = History::default();
        let now = Instant::now();
        for i in 0..=LIMIT {
            let sample = Request {
                received: now,
                capture: Some(MenuCaptureStats::default()),
                delivery_us: Some(250),
            };
            history.record(
                sample,
                Some(now + Duration::from_micros(i as u64)),
                &IpcResponse::Dismissed { request_id: 1 },
            );
        }
        assert_eq!(history.samples.len(), LIMIT);
        assert_eq!(history.percentiles(3), (250, 250));
        assert_eq!(history.percentiles(4), (64, 122));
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
}
