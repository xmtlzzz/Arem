//! Single-owner request state shared by the GPUI popup and the Win32 runtime.
//!
//! A `PopupTicket` is the only place that decides whether a menu was shown
//! before its first-show deadline, whether it was cancelled, and which reply
//! closes the request. Keeping it renderer-neutral prevents two processes (or
//! two popups in one process) from answering the same Explorer request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use arem_core::{IpcResponse, ItemAction, NativeMenuItem, ResolvedOrigin};
use arem_win::pipe::{BranchLoader, PopupCancellation};

/// Leave time for the reply to reach the Explorer hook before its two-minute deadline.
pub const REQUEST_LIFETIME: Duration = Duration::from_secs(110);
/// Cold windows have a separate budget. Leave time for transport before the
/// Explorer watchdog fires, even when the GPUI executor never polls the event.
pub const FIRST_SHOW: Duration = Duration::from_millis(1_200);

/// One lazy Explorer branch request. The completion callback is injectable so
/// the GPUI side can keep awaiting its async channel while the Win32 side can
/// deliver synchronously, without this crate depending on an async runtime.
pub struct BranchFetch {
    pub index: usize,
    reply: Option<Box<dyn FnOnce(Vec<NativeMenuItem>) + Send>>,
}

impl BranchFetch {
    pub fn new(index: usize, reply: impl FnOnce(Vec<NativeMenuItem>) + Send + 'static) -> Self {
        Self {
            index,
            reply: Some(Box::new(reply)),
        }
    }

    /// Completes the fetch exactly once. Dropping an undelivered fetch simply
    /// closes the caller's receiver.
    pub fn deliver(mut self, items: Vec<NativeMenuItem>) {
        if let Some(reply) = self.reply.take() {
            reply(items);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Presentation {
    Visible(Instant),
    Expired,
    Cancelled,
}

pub struct PopupTicket {
    request_id: u64,
    cancel: Option<PopupCancellation>,
    first_deadline: Instant,
    deadline: Instant,
    // The UI and the pipe worker must agree which side won the first-show race.
    presentation: OnceLock<Presentation>,
    pub build_time: OnceLock<crate::diagnostics::BuildTime>,
    branches: OnceLock<Mutex<mpsc::Receiver<BranchFetch>>>,
}

impl PopupTicket {
    pub fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(PopupCancellation::is_cancelled)
    }

    pub fn acknowledge(&self) -> bool {
        matches!(
            self.presentation.get_or_init(|| {
                if Instant::now() >= self.first_deadline {
                    Presentation::Expired
                } else if self
                    .cancel
                    .as_ref()
                    .is_some_and(|owner| !owner.mark_shown())
                {
                    Presentation::Cancelled
                } else {
                    Presentation::Visible(Instant::now())
                }
            }),
            Presentation::Visible(_)
        )
    }

    pub fn shown_at(&self) -> Option<Instant> {
        match self.presentation.get() {
            Some(Presentation::Visible(at)) => Some(*at),
            _ => None,
        }
    }

    pub fn pending(&self) -> bool {
        if self.presentation.get().is_none()
            && (Instant::now() >= self.first_deadline || self.cancelled())
        {
            self.expire();
        }
        self.presentation.get().is_none()
    }

    pub fn expire(&self) {
        let _ = self.presentation.get_or_init(|| {
            if self.cancelled() {
                Presentation::Cancelled
            } else {
                Presentation::Expired
            }
        });
    }

    pub fn closed(&self) -> IpcResponse {
        let request_id = self.request_id;
        if matches!(self.presentation.get(), Some(Presentation::Expired)) && !self.cancelled() {
            IpcResponse::FallbackNative {
                request_id,
                reason: "Arem menu did not appear in time".into(),
            }
        } else {
            IpcResponse::Dismissed { request_id }
        }
    }

    pub fn first_deadline(&self) -> Instant {
        self.first_deadline
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Installs the lazy-branch queue exactly once. Returns `false` when a
    /// previous popup already installed one for this ticket.
    pub fn set_branch_requests(&self, receiver: mpsc::Receiver<BranchFetch>) -> bool {
        self.branches.set(Mutex::new(receiver)).is_ok()
    }

    pub fn wait(
        &self,
        receiver: &mpsc::Receiver<IpcResponse>,
        stopping: &AtomicBool,
    ) -> IpcResponse {
        self.wait_with_submenus(receiver, stopping, &mut |_| vec![])
    }

    pub fn wait_with_submenus(
        &self,
        receiver: &mpsc::Receiver<IpcResponse>,
        stopping: &AtomicBool,
        load: &mut BranchLoader<'_>,
    ) -> IpcResponse {
        loop {
            if stopping.load(Ordering::Acquire) || Instant::now() >= self.deadline {
                self.expire();
                return self.closed();
            }
            let deadline = if self.pending() {
                self.first_deadline
            } else if self.shown_at().is_some() {
                self.deadline
            } else {
                return self.closed();
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if self.shown_at().is_some()
                && !self.cancelled()
                && let Some(requests) = self.branches.get()
                && let Ok(fetch) = requests
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .try_recv()
            {
                if let Ok(response) = receiver.try_recv() {
                    return response;
                }
                let index = fetch.index;
                fetch.deliver(load(index));
                continue;
            }
            let interval = if self.branches.get().is_some() {
                16
            } else {
                50
            };
            match receiver.recv_timeout(remaining.min(Duration::from_millis(interval))) {
                Ok(response) => return response,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return self.closed(),
            }
        }
    }
}

pub struct PopupReply {
    pub ticket: Arc<PopupTicket>,
    sender: Option<mpsc::SyncSender<IpcResponse>>,
}

impl PopupReply {
    pub fn new(request_id: u64) -> (Self, mpsc::Receiver<IpcResponse>) {
        Self::with_timeout(request_id, FIRST_SHOW)
    }

    pub fn with_timeout(
        request_id: u64,
        first_show: Duration,
    ) -> (Self, mpsc::Receiver<IpcResponse>) {
        let now = Instant::now();
        let (sender, receiver) = mpsc::sync_channel(1);
        (
            Self {
                ticket: Arc::new(PopupTicket {
                    request_id,
                    cancel: PopupCancellation::open(request_id),
                    first_deadline: now + first_show,
                    deadline: now + REQUEST_LIFETIME,
                    presentation: OnceLock::new(),
                    build_time: OnceLock::new(),
                    branches: OnceLock::new(),
                }),
                sender: Some(sender),
            },
            receiver,
        )
    }

    pub fn deadline(&self) -> Instant {
        self.ticket.deadline
    }

    pub fn pending(&self) -> bool {
        self.ticket.pending()
    }

    pub fn fallback(self, reason: impl Into<String>) {
        self.finish(|request_id| IpcResponse::FallbackNative {
            request_id,
            reason: reason.into(),
        });
    }

    /// Completes the request exactly once. Dropping the reply also completes it
    /// with the ticket's terminal response, so a forgotten popup never hangs.
    pub fn finish(mut self, response: impl FnOnce(u64) -> IpcResponse) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(response(self.ticket.request_id));
        }
    }
}

impl Drop for PopupReply {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(self.ticket.closed());
        }
    }
}

#[derive(Debug)]
pub enum MenuActivation {
    Custom {
        rule_id: String,
        title: String,
        action: ItemAction,
    },
    Native {
        command_id: u32,
        title: String,
    },
    Dismissed,
}

impl MenuActivation {
    pub fn from_origin(origin: &ResolvedOrigin, title: &str) -> Self {
        match origin {
            ResolvedOrigin::Custom { rule_id, action } => Self::Custom {
                rule_id: rule_id.clone(),
                title: title.to_owned(),
                action: action.clone(),
            },
            ResolvedOrigin::Native { command_id, .. } => Self::Native {
                command_id: *command_id,
                title: title.to_owned(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_completes_exactly_once_and_closed_returns_dismissal() {
        let (reply, receiver) = PopupReply::new(41);
        reply.finish(|request_id| IpcResponse::InvokeNative {
            request_id,
            command_id: 8,
        });
        assert_eq!(
            receiver.recv().unwrap(),
            IpcResponse::InvokeNative {
                request_id: 41,
                command_id: 8
            }
        );
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn dropped_reply_answers_once_and_late_acknowledgement_is_rejected() {
        let (reply, receiver) = PopupReply::new(42);
        drop(reply);
        assert_eq!(
            receiver.recv().unwrap(),
            IpcResponse::Dismissed { request_id: 42 }
        );
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn first_show_timeout_expires_before_any_acknowledgement() {
        let (reply, receiver) = PopupReply::with_timeout(43, Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
        assert!(!reply.pending());
        assert!(!reply.ticket.acknowledge());
        assert_eq!(reply.ticket.shown_at(), None);
        assert!(matches!(
            reply.ticket.wait(&receiver, &AtomicBool::new(false)),
            IpcResponse::FallbackNative { request_id: 43, .. }
        ));
    }

    #[test]
    fn branch_fetch_delivers_exactly_once() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let fetch = BranchFetch::new(7, move |items| {
            sender.send(items).unwrap();
        });
        assert_eq!(fetch.index, 7);
        fetch.deliver(vec![NativeMenuItem {
            title: "child".into(),
            ..Default::default()
        }]);
        assert_eq!(receiver.try_recv().unwrap()[0].title, "child");
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
