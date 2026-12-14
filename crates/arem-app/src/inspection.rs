//! One Explorer menu, explicitly requested by Studio. Only the Studio window
//! owns the snapshot. Late submenu results cannot update another recording.
use crate::popup::PopupTicket;
use arem_core::{MenuContext, NativeMenuItem};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak as Request};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const ARM_TIMEOUT: Duration = Duration::from_secs(60);
type Slot = RefCell<Recording>;
pub(crate) struct Capture {
    slot: Rc<Slot>,
    armed_until_ms: Arc<AtomicU64>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if matches!(&*self.slot.borrow(), Recording::Armed(_)) {
            self.armed_until_ms.store(0, Ordering::Release);
        }
    }
}

enum Recording {
    Armed(Instant),
    Active(Request<PopupTicket>, MenuContext),
    Complete(MenuContext),
    Done,
}

#[derive(Default)]
pub(crate) struct Recorder {
    next: RefCell<Weak<Slot>>,
    current: RefCell<Weak<Slot>>,
    armed_until_ms: Arc<AtomicU64>,
}

pub(crate) struct Ticket(Weak<Slot>);

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(crate) fn is_armed_flag(armed_until_ms: &AtomicU64) -> bool {
    armed_until_ms.load(Ordering::Acquire) > now_unix_ms()
}

impl Recorder {
    pub fn armed_until_flag(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.armed_until_ms)
    }

    pub fn arm(&self) -> Capture {
        let slot = Rc::new(RefCell::new(Recording::Armed(Instant::now())));
        self.next.replace(Rc::downgrade(&slot));
        let deadline = now_unix_ms().saturating_add(ARM_TIMEOUT.as_millis() as u64);
        self.armed_until_ms.store(deadline, Ordering::Release);
        Capture {
            slot,
            armed_until_ms: Arc::clone(&self.armed_until_ms),
        }
    }

    pub fn begin(&self, request: Request<PopupTicket>, ctx: &MenuContext) -> Option<Ticket> {
        let slot = self.next.take().upgrade()?;
        self.armed_until_ms.store(0, Ordering::Release);
        let mut stage = slot.borrow_mut();
        if matches!(&*stage, Recording::Armed(at) if at.elapsed() < ARM_TIMEOUT) {
            *stage = Recording::Active(request, ctx.clone());
            self.current.replace(Rc::downgrade(&slot));
            return Some(Ticket(Rc::downgrade(&slot)));
        }
        None
    }

    pub fn finish(&self, request: &Request<PopupTicket>) -> bool {
        let Some(slot) = self.current.borrow().upgrade() else {
            return false;
        };
        let mut stage = slot.borrow_mut();
        if !matches!(&*stage, Recording::Active(active, _) if active.ptr_eq(request)) {
            return false;
        }
        self.current.take();
        if let Recording::Active(_, ctx) = std::mem::replace(&mut *stage, Recording::Done) {
            *stage = Recording::Complete(ctx);
        }
        true
    }
}

impl Ticket {
    pub fn refresh(&self, ctx: &MenuContext) {
        if let Some(slot) = self.0.upgrade()
            && let Recording::Active(_, snapshot) = &mut *slot.borrow_mut()
        {
            // Merge only newly populated branches. Never issue additional Shell queries.
            for (dst, src) in snapshot.native_items.iter_mut().zip(&ctx.native_items) {
                if dst.deferred && dst.children.is_empty() && !src.children.is_empty() {
                    dst.children.clone_from(&src.children);
                }
            }
        }
    }
}

impl Capture {
    pub fn expired(&self) -> bool {
        matches!(&*self.slot.borrow(), Recording::Armed(at) if at.elapsed() >= ARM_TIMEOUT)
    }

    pub fn take(&self) -> Option<MenuContext> {
        let mut stage = self.slot.borrow_mut();
        if matches!(&*stage, Recording::Complete(_))
            && let Recording::Complete(ctx) = std::mem::replace(&mut *stage, Recording::Done)
        {
            return Some(ctx);
        }
        None
    }
}

pub(crate) struct Row<'a> {
    pub path: Vec<usize>,
    pub item: &'a NativeMenuItem,
    pub parents: Vec<String>,
    pub unique: bool,
}

/// Scope to the exact original parent chain. Avoid suggesting a rule if it
/// would also affect a sibling or an identically named parent elsewhere.
pub(crate) fn rows(ctx: &MenuContext) -> Vec<Row<'_>> {
    fn walk<'a>(
        items: &'a [NativeMenuItem],
        path: &mut Vec<usize>,
        parents: &mut Vec<String>,
        unambiguous: bool,
        out: &mut Vec<Row<'a>>,
    ) {
        use arem_core::context::native_title_key;
        let labels: Vec<_> = items
            .iter()
            .map(|i| native_title_key(&i.display_title()))
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut repeated = std::collections::HashSet::new();
        for label in &labels {
            if !seen.insert(label) {
                repeated.insert(label);
            }
        }
        for (index, item) in items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.is_separator)
        {
            let title = item.display_title();
            let unique =
                unambiguous && !labels[index].is_empty() && !repeated.contains(&labels[index]);
            path.push(index);
            out.push(Row {
                path: path.clone(),
                item,
                parents: parents.clone(),
                unique,
            });
            if !item.children.is_empty() {
                parents.push(title);
                walk(&item.children, path, parents, unique, out);
                parents.pop();
            }
            path.pop();
        }
    }
    let mut out = Vec::new();
    walk(
        &ctx.native_items,
        &mut Vec::new(),
        &mut Vec::new(),
        true,
        &mut out,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::PopupReply;
    fn context() -> MenuContext {
        MenuContext {
            native_items: vec![NativeMenuItem {
                deferred: true,
                title: "Tools".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn single_shot_ignores_late_branches_other_popups_and_closed_studio() {
        let recorder = Recorder::default();
        let (reply, _rx) = PopupReply::new(120);
        let (other, _rx2) = PopupReply::new(121);
        let id = std::sync::Arc::downgrade(&reply.ticket);
        let mut ctx = context();
        assert!(recorder.begin(id.clone(), &ctx).is_none());
        let capture = recorder.arm();
        let ticket = recorder.begin(id.clone(), &ctx).unwrap();
        assert!(
            recorder
                .begin(std::sync::Arc::downgrade(&other.ticket), &ctx)
                .is_none()
        );
        assert!(!recorder.finish(&std::sync::Arc::downgrade(&other.ticket)));
        ctx.native_items[0].children.push(NativeMenuItem {
            title: "Editor".into(),
            ..Default::default()
        });
        ticket.refresh(&ctx);
        assert!(recorder.finish(&id));
        let snap = capture.take().unwrap();
        assert_eq!(snap, ctx);
        assert_eq!(rows(&snap)[1].parents, ["Tools"]);
        assert!(capture.take().is_none());
        let second = recorder.arm();
        assert!(recorder.begin(id.clone(), &context()).is_some());
        ticket.refresh(&ctx);
        assert!(recorder.finish(&id));
        assert_eq!(second.take().unwrap(), context());
        drop(recorder.arm());
        assert!(recorder.begin(id.clone(), &ctx).is_none());
        let expired = recorder.arm();
        assert!(is_armed_flag(&recorder.armed_until_flag()));
        *expired.slot.borrow_mut() = Recording::Armed(Instant::now() - ARM_TIMEOUT);
        assert!(expired.expired());
        assert!(recorder.begin(id, &ctx).is_none());
        assert!(!is_armed_flag(&recorder.armed_until_flag()));
        let dropped = recorder.arm();
        assert!(is_armed_flag(&recorder.armed_until_flag()));
        drop(dropped);
        assert!(!is_armed_flag(&recorder.armed_until_flag()));
    }
    #[test]
    fn duplicate_branch_titles_mark_every_descendant_ambiguous() {
        let mut ctx = context();
        ctx.native_items[0].children.push(NativeMenuItem {
            title: "Editor".into(),
            ..Default::default()
        });
        ctx.native_items.push(ctx.native_items[0].clone());
        assert!(rows(&ctx).iter().all(|row| !row.unique));
    }
}
