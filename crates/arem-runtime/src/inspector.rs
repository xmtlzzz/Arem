//! Thread-safe, renderer-neutral one-shot inspector slot.
//!
//! Studio's local `inspection::Recorder` is intentionally UI-thread bound
//! (`Rc`/`RefCell`). The Win32 runtime cannot borrow that state, so this slot
//! keeps only a bounded, path-free snapshot behind a `Mutex` and publishes the
//! arm deadline through an `AtomicU64` that a pipe probe can read without
//! touching the slot lock. Nothing is retained in the background: taking,
//! cancelling or expiring the capture drops the snapshot immediately.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arem_core::MenuContext;

pub const ARM_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
enum Recording {
    #[default]
    Idle,
    Armed {
        deadline: Instant,
    },
    Active {
        snapshot: MenuContext,
        deadline: Instant,
    },
}

/// Shared one-shot capture slot. Cloning shares the same recording.
#[derive(Clone)]
pub struct RuntimeInspectorSlot {
    recording: Arc<Mutex<Recording>>,
    armed_until_ms: Arc<AtomicU64>,
    timeout: Duration,
}

impl Default for RuntimeInspectorSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeInspectorSlot {
    pub fn new() -> Self {
        Self::with_timeout(ARM_TIMEOUT)
    }

    /// The default timeout is [`ARM_TIMEOUT`]; tests use a shorter one.
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            recording: Arc::default(),
            armed_until_ms: Arc::default(),
            timeout,
        }
    }

    /// Deadline flag suitable for sharing with an IPC probe thread.
    pub fn armed_until_flag(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.armed_until_ms)
    }

    pub fn is_armed(&self) -> bool {
        let now = Instant::now();
        let mut recording = self.lock();
        let deadline = match &*recording {
            Recording::Armed { deadline } => Some(*deadline),
            _ => None,
        };
        match deadline {
            Some(deadline) if now < deadline => true,
            Some(_) => {
                *recording = Recording::Idle;
                self.armed_until_ms.store(0, Ordering::Release);
                false
            }
            None => false,
        }
    }

    /// Starts a new capture and returns a guard that disarms the slot when the
    /// caller stops waiting. Taking or cancelling the snapshot wins over the
    /// guard, so dropping it never erases a completed capture.
    pub fn arm(&self) -> RuntimeInspectorCapture {
        let deadline = Instant::now() + self.timeout;
        *self.lock() = Recording::Armed { deadline };
        let millis = self.timeout.as_millis() as u64;
        self.armed_until_ms
            .store(now_unix_ms().saturating_add(millis), Ordering::Release);
        RuntimeInspectorCapture { slot: self.clone() }
    }

    /// Records the first menu captured after `arm()`. Returns `false` when the
    /// slot was not armed or already holds a capture, so one arm produces at
    /// most one snapshot.
    pub fn record_if_armed(&self, context: &MenuContext) -> bool {
        let now = Instant::now();
        let mut recording = self.lock();
        let deadline = match &*recording {
            Recording::Armed { deadline } => *deadline,
            _ => return false,
        };
        if now >= deadline {
            *recording = Recording::Idle;
            self.armed_until_ms.store(0, Ordering::Release);
            return false;
        }
        *recording = Recording::Active {
            snapshot: context.clone(),
            deadline,
        };
        // From now on a probe must not suppress icons for a second recording.
        self.armed_until_ms.store(0, Ordering::Release);
        true
    }

    /// Merges newly populated deferred branches into the active snapshot. Never
    /// issues additional Shell queries and never revives an expired capture.
    pub fn refresh_if_active(&self, context: &MenuContext) {
        let now = Instant::now();
        let mut recording = self.lock();
        let expired = matches!(&*recording, Recording::Active { deadline, .. } if now >= *deadline);
        if expired {
            *recording = Recording::Idle;
            return;
        }
        if let Recording::Active { snapshot, .. } = &mut *recording {
            for (dst, src) in snapshot.native_items.iter_mut().zip(&context.native_items) {
                if dst.deferred && dst.children.is_empty() && !src.children.is_empty() {
                    dst.children.clone_from(&src.children);
                }
            }
        }
    }

    /// Takes the one and only snapshot. A second call always returns `None`.
    pub fn take_snapshot(&self) -> Option<MenuContext> {
        let now = Instant::now();
        let mut recording = self.lock();
        let expired = matches!(&*recording, Recording::Active { deadline, .. } if now >= *deadline);
        if expired {
            *recording = Recording::Idle;
            return None;
        }
        match std::mem::take(&mut *recording) {
            Recording::Active { snapshot, .. } => Some(snapshot),
            other => {
                *recording = other;
                None
            }
        }
    }

    /// Cancels the pending capture and clears the public arm deadline.
    pub fn cancel(&self) {
        *self.lock() = Recording::Idle;
        self.armed_until_ms.store(0, Ordering::Release);
    }

    fn disarm_if_armed(&self) {
        let mut recording = self.lock();
        if matches!(&*recording, Recording::Armed { .. }) {
            *recording = Recording::Idle;
            self.armed_until_ms.store(0, Ordering::Release);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Recording> {
        self.recording
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Disarms the slot only if no menu was captured while the guard was alive.
pub struct RuntimeInspectorCapture {
    slot: RuntimeInspectorSlot,
}

impl Drop for RuntimeInspectorCapture {
    fn drop(&mut self) {
        self.slot.disarm_if_armed();
    }
}

/// Reads an arm flag without locking the recording.
pub fn is_armed_flag(armed_until_ms: &AtomicU64) -> bool {
    armed_until_ms.load(Ordering::Acquire) > now_unix_ms()
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::NativeMenuItem;

    fn context(child: &str) -> MenuContext {
        MenuContext {
            native_items: vec![NativeMenuItem {
                deferred: true,
                title: "Tools".into(),
                children: if child.is_empty() {
                    Vec::new()
                } else {
                    vec![NativeMenuItem {
                        title: child.into(),
                        ..Default::default()
                    }]
                },
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn one_arm_produces_one_snapshot_and_late_refreshes_are_ignored() {
        let slot = RuntimeInspectorSlot::new();
        assert!(!slot.is_armed());
        assert!(!slot.record_if_armed(&context("first")));
        let capture = slot.arm();
        assert!(is_armed_flag(slot.armed_until_flag().as_ref()));
        assert!(slot.record_if_armed(&context("")));
        // The public flag is cleared as soon as the capture starts.
        assert!(!is_armed_flag(slot.armed_until_flag().as_ref()));
        slot.refresh_if_active(&context("merged"));
        slot.refresh_if_active(&context("late"));
        let snapshot = slot.take_snapshot().unwrap();
        assert_eq!(snapshot.native_items[0].children[0].title, "merged");
        assert!(slot.take_snapshot().is_none());
        assert!(!slot.record_if_armed(&context("second")));
        drop(capture);
        assert!(!slot.is_armed());
    }

    #[test]
    fn expired_arm_drops_everything_and_clears_the_public_flag() {
        let slot = RuntimeInspectorSlot::with_timeout(Duration::from_millis(5));
        let _capture = slot.arm();
        std::thread::sleep(Duration::from_millis(10));
        assert!(!slot.is_armed());
        assert!(!is_armed_flag(slot.armed_until_flag().as_ref()));
        assert!(!slot.record_if_armed(&context("late")));
        assert!(slot.take_snapshot().is_none());
    }

    #[test]
    fn armed_guard_drop_cancels_but_cancel_and_take_clear_the_slot() {
        let slot = RuntimeInspectorSlot::new();
        {
            let _capture = slot.arm();
        }
        assert!(!slot.is_armed());
        assert!(!is_armed_flag(slot.armed_until_flag().as_ref()));

        let _capture = slot.arm();
        slot.cancel();
        assert!(!slot.is_armed());
        assert!(!is_armed_flag(slot.armed_until_flag().as_ref()));
        assert!(!slot.record_if_armed(&context("cancelled")));

        let capture = slot.arm();
        assert!(slot.record_if_armed(&context("kept")));
        slot.cancel();
        drop(capture);
        assert!(slot.take_snapshot().is_none());
    }

    #[test]
    fn active_snapshot_itself_expires() {
        let slot = RuntimeInspectorSlot::with_timeout(Duration::from_millis(5));
        let _capture = slot.arm();
        assert!(slot.record_if_armed(&context("temporary")));
        std::thread::sleep(Duration::from_millis(10));
        slot.refresh_if_active(&context("must not merge"));
        assert!(slot.take_snapshot().is_none());
    }
}
