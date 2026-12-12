//! One short-lived cache per popup. Only indices cross the pipe. The Explorer
//! thread retains ownership of the HMENU until the final command or dismissal.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::sync::mpsc;

use crate::{inspection::Ticket, menu_view::MenuModel, settings::Settings};
use arem_core::{MenuContext, NativeMenuItem, ResolvedEntry, ResolvedSubMenu};
use gpui_kit::base::async_util::{Receiver, Sender, unbounded};

pub struct Fetch {
    pub index: usize,
    pub reply: Sender<Vec<NativeMenuItem>>,
}

pub struct Branches {
    context: RefCell<MenuContext>,
    settings: Settings,
    queue: RefCell<VecDeque<usize>>,
    active: Cell<Option<usize>>,
    remaining: RefCell<BTreeSet<usize>>,
    closed: Cell<bool>,
    dirty: Cell<bool>,
    send: mpsc::Sender<Fetch>,
    ticket: Option<Ticket>,
}

impl PartialEq for Branches {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

pub fn collect(menu: &ResolvedSubMenu, indices: &mut Vec<usize>) {
    if !menu.enabled {
        return;
    }
    if let Some(index) = menu.deferred_index {
        indices.push(index);
    } else {
        // A native rule can wrap one or more branches in a synthetic group.
        for entry in &menu.children {
            if let ResolvedEntry::SubMenu(child) = entry {
                collect(child, indices);
            }
        }
    }
}

impl Branches {
    pub fn new(
        settings: Settings,
        context: MenuContext,
        send: mpsc::Sender<Fetch>,
        ticket: Option<Ticket>,
    ) -> Self {
        Self {
            settings,
            queue: RefCell::default(),
            active: Cell::default(),
            remaining: RefCell::new(
                context
                    .native_items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| (item.deferred && item.enabled).then_some(i))
                    .collect(),
            ),
            context: RefCell::new(context),
            closed: Cell::default(),
            dirty: Cell::default(),
            send,
            ticket,
        }
    }

    // The Explorer thread services requests serially. Leave everything except
    // its current call here so a new hover/search can replace the remaining work.
    pub fn plan(&self, indices: Vec<usize>) -> bool {
        let remaining = self.remaining.borrow();
        let mut queue = self.queue.borrow_mut();
        queue.clear();
        if self.closed.get() {
            return false;
        }
        let mut seen = BTreeSet::new();
        queue.extend(
            indices
                .into_iter()
                .filter(|index| remaining.contains(index) && seen.insert(*index)),
        );
        !queue.is_empty()
    }

    pub fn can_search(&self) -> bool {
        !self.closed.get() && !self.remaining.borrow().is_empty()
    }

    pub fn clear(&self) {
        self.queue.borrow_mut().clear();
    }

    pub fn close(&self) {
        self.closed.set(true);
        self.clear();
    }

    pub fn next(&self) -> Option<(usize, Receiver<Vec<NativeMenuItem>>)> {
        if self.active.get().is_some() {
            return None;
        }
        let index = self.queue.borrow().front().copied()?;
        let (reply, receive) = unbounded();
        if self.send.send(Fetch { index, reply }).is_err() {
            self.close();
            return None;
        }
        self.active.set(Some(index));
        Some((index, receive))
    }

    pub fn pending(&self) -> bool {
        !self.queue.borrow().is_empty()
    }

    pub fn merge(&self, index: usize, items: Vec<NativeMenuItem>) -> bool {
        if self.closed.get() || self.active.get() != Some(index) {
            return false;
        }
        self.active.set(None);
        let mut queue = self.queue.borrow_mut();
        if queue.front() == Some(&index) {
            queue.pop_front();
        } else {
            // A new plan can still need the in-flight branch later.
            queue.retain(|i| *i != index);
        }
        drop(queue);
        let mut ctx = self.context.borrow_mut();
        self.remaining.borrow_mut().remove(&index);
        if ctx.native_items[index].children != items {
            ctx.native_items[index].children = items;
            self.dirty.set(true);
        }
        if let Some(ticket) = &self.ticket {
            ticket.refresh(&ctx);
        }
        true
    }

    pub fn resolve_changes(&self) -> Option<MenuModel> {
        if self.closed.get() || !self.dirty.take() {
            return None;
        }
        let ctx = self.context.borrow();
        Some(MenuModel::from_shell(&self.settings, &ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{NativeItemRule, NativeOperation};

    fn sample() -> MenuContext {
        let mut ctx = MenuContext::sample_file();
        ctx.native_items = (0..5)
            .map(|i| NativeMenuItem {
                title: format!("Branch {i}"),
                enabled: i != 3,
                deferred: i != 4,
                ..Default::default()
            })
            .collect();
        ctx
    }

    #[test]
    fn explicit_request_replaces_search_backlog_behind_one_slow_branch() {
        let (send, requests) = mpsc::channel();
        let branches = Branches::new(Settings::default(), sample(), send, None);
        assert!(branches.plan(vec![3, 4, 999, 0, 1, 2]));
        let (index, first) = branches.next().unwrap();
        assert_eq!(index, 0);
        let slow = requests.try_recv().unwrap();
        assert_eq!(slow.index, 0);
        assert!(branches.plan(vec![2]));
        assert!(branches.next().is_none());
        assert!(requests.try_recv().is_err());
        slow.reply.try_send(vec![]).unwrap();
        assert!(branches.merge(index, first.try_recv().unwrap()));
        assert!(branches.resolve_changes().is_none());
        assert_eq!(branches.next().unwrap().0, 2);
        assert_eq!(requests.try_recv().unwrap().index, 2);
        assert!(branches.merge(2, vec![]));
        assert!(!branches.pending());
        assert!(!branches.plan(vec![0, 2]));
        assert!(branches.plan(vec![1]));
        branches.clear();
        assert!(branches.next().is_none());
    }

    #[test]
    fn replanning_does_not_duplicate_work_or_rebuild_for_each_reply() {
        let (send, _requests) = mpsc::channel();
        let branches = Branches::new(Settings::default(), sample(), send, None);
        let child = |i| {
            vec![NativeMenuItem {
                command_id: i,
                title: format!("Child {i}"),
                ..Default::default()
            }]
        };
        assert!(branches.plan(vec![0, 1]));
        assert_eq!(branches.next().unwrap().0, 0);
        assert!(branches.plan(vec![1, 0]));
        assert!(branches.merge(0, child(10)));
        assert_eq!(branches.next().unwrap().0, 1);
        assert!(branches.merge(1, child(11)));
        assert!(!branches.pending());
        let model = branches.resolve_changes().unwrap();
        assert_eq!(model.menu.filter_flat("child").len(), 2);
        assert!(branches.resolve_changes().is_none());
        assert!(branches.plan(vec![2]));
        assert_eq!(branches.next().unwrap().0, 2);
        branches.close();
        assert!(!branches.merge(2, child(12)));
        assert!(!branches.plan(vec![2]));
        assert!(branches.resolve_changes().is_none());
    }

    #[test]
    fn repeated_indices_and_a_closed_pipe_cannot_leave_pending_work() {
        let (send, requests) = mpsc::channel();
        let branches = Branches::new(Settings::default(), sample(), send, None);
        assert!(branches.can_search());
        assert!(branches.plan(vec![0, 0]));
        assert_eq!(branches.next().unwrap().0, 0);
        assert!(branches.merge(0, vec![]));
        assert!(!branches.pending());
        drop(requests);
        assert!(branches.plan(vec![1, 2]));
        assert!(branches.next().is_none());
        assert!(!branches.pending());
        assert!(!branches.can_search());
    }

    #[test]
    fn automatic_scene_survives_loading_a_third_party_submenu_and_shift_restores_layout() {
        for (extension, shift, developer) in [
            ("txt", false, false),
            ("rs", false, true),
            ("txt", true, true),
            ("rs", true, true),
        ] {
            let mut settings = Settings::default();
            settings.core.behavior.menu_scene = arem_core::MenuScene::Auto;
            let mut ctx = MenuContext::sample_file();
            ctx.paths = vec![format!(r"C:\test\sample.{extension}")];
            ctx.shift_down = shift;
            ctx.native_items = vec![NativeMenuItem {
                title: "Cloud".into(),
                deferred: true,
                ..Default::default()
            }];
            let (send, _receive) = mpsc::channel();
            let initial = MenuModel::from_shell(&settings, &ctx);
            let branches = Branches::new(settings, ctx, send, None);
            assert!(branches.plan(vec![0]));
            let (index, _pending) = branches.next().unwrap();
            assert!(branches.merge(
                index,
                vec![NativeMenuItem {
                    title: "Send to device".into(),
                    command_id: 88,
                    ..Default::default()
                }]
            ));
            let updated = branches.resolve_changes().unwrap();
            let commands = updated.menu.filter_flat("Send to device");
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0].breadcrumb, ["Cloud"]);
            assert!(matches!(
                commands[0].origin,
                arem_core::ResolvedOrigin::Native { command_id: 88, .. }
            ));
            for model in [initial, updated] {
                let root = |id| {
                    model.menu.entries.iter().any(|row| match row {
                        ResolvedEntry::Action(a) => a.id == id,
                        ResolvedEntry::SubMenu(sub) => sub.id == id,
                        _ => false,
                    })
                };
                assert_eq!(root("arem.scene.more"), !shift);
                assert_eq!(root("terminal-here"), developer);
                assert_eq!(root("goto"), !developer || shift);
            }
            assert!(!branches.can_search());
        }
    }

    #[test]
    fn grouped_submenu_is_loaded_once_and_reuses_the_original_parent_for_search_rules() {
        let mut settings = Settings::default();
        settings.core.native_rules = vec![
            NativeItemRule {
                find: Vec::new(),
                id: "group".into(),
                enabled: true,
                title: Some("Tools".into()),
                verb: None,
                parent_path: Some(vec![]),
                condition: Default::default(),
                operation: NativeOperation::MoveToSubmenu {
                    submenu_title: "Extras".into(),
                    submenu_icon: None,
                },
            },
            NativeItemRule {
                find: Vec::new(),
                id: "rename-child".into(),
                enabled: true,
                title: Some("Test entry".into()),
                verb: None,
                parent_path: Some(vec!["Tools".into()]),
                condition: Default::default(),
                operation: NativeOperation::Rename {
                    new_title: "Renamed child".into(),
                    new_icon: None,
                },
            },
        ];
        let mut ctx = MenuContext::sample_file();
        ctx.native_items = vec![NativeMenuItem {
            title: "Tools".into(),
            deferred: true,
            ..Default::default()
        }];
        let (send, receive) = mpsc::channel();
        let recorder = crate::inspection::Recorder::default();
        let (reply, _result) = crate::popup::PopupReply::new(921);
        let request = std::sync::Arc::downgrade(&reply.ticket);
        let capture = recorder.arm();
        let capture_ticket = recorder.begin(request.clone(), &ctx);
        let root = MenuModel::new(&settings, &ctx);
        let branches = Branches::new(settings, ctx, send, capture_ticket);
        let mut indices = vec![];
        for item in &root.menu.entries {
            if let ResolvedEntry::SubMenu(menu) = item {
                collect(menu, &mut indices);
            }
        }
        assert_eq!(indices, [0]);
        assert!(branches.plan(indices));
        let (_, pending) = branches.next().unwrap();
        assert!(branches.next().is_none());
        assert!(branches.pending());
        receive
            .recv()
            .unwrap()
            .reply
            .try_send(vec![NativeMenuItem {
                title: "Test entry".into(),
                command_id: 42,
                ..Default::default()
            }])
            .unwrap();
        assert!(branches.merge(0, pending.try_recv().unwrap()));
        let merged = branches.resolve_changes().unwrap();
        assert!(!branches.pending());
        assert!(!branches.can_search());
        assert!(!branches.plan(vec![0]));
        let found = merged.menu.filter_flat("renamed child");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].breadcrumb, ["Extras", "Tools"]);
        assert!(recorder.finish(&request));
        let raw = capture.take().unwrap();
        assert_eq!(raw.native_items[0].children[0].title, "Test entry");
    }
}
