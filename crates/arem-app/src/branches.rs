//! One short-lived cache per popup. Only indices cross the pipe. The Explorer
//! thread retains ownership of the HMENU until the final command or dismissal.
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::mpsc;

use crate::{menu_view::MenuModel, settings::Settings};
use arem_core::{MenuContext, NativeMenuItem, ResolvedEntry, ResolvedSubMenu};

pub struct Fetch {
    pub index: usize,
    pub reply: mpsc::Sender<Vec<NativeMenuItem>>,
}

pub struct Branches {
    context: RefCell<MenuContext>,
    settings: Settings,
    requested: RefCell<BTreeSet<usize>>,
    loaded: RefCell<BTreeSet<usize>>,
    send: mpsc::Sender<Fetch>,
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
    pub fn new(settings: &Settings, context: &MenuContext, send: mpsc::Sender<Fetch>) -> Self {
        Self {
            context: RefCell::new(context.clone()),
            settings: settings.clone(),
            requested: RefCell::default(),
            loaded: RefCell::default(),
            send,
        }
    }

    pub fn request(&self, index: usize) -> Option<mpsc::Receiver<Vec<NativeMenuItem>>> {
        if !self
            .context
            .borrow()
            .native_items
            .get(index)
            .is_some_and(|item| item.deferred && item.enabled)
            || !self.requested.borrow_mut().insert(index)
        {
            return None;
        }
        let (reply, receive) = mpsc::channel();
        self.send.send(Fetch { index, reply }).ok()?;
        Some(receive)
    }

    pub fn pending(&self, index: usize) -> bool {
        !self.loaded.borrow().contains(&index)
    }

    pub fn merge(&self, index: usize, items: Vec<NativeMenuItem>) -> MenuModel {
        let mut ctx = self.context.borrow_mut();
        ctx.native_items[index].children = items;
        self.loaded.borrow_mut().insert(index);
        let mut model = MenuModel::new(&self.settings, &ctx);
        crate::notepad::resolve_editor(&ctx, &mut model.menu);
        model
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{NativeItemRule, NativeOperation};

    #[test]
    fn grouped_submenu_is_loaded_once_and_reuses_the_original_parent_for_search_rules() {
        let mut settings = Settings::default();
        settings.core.native_rules = vec![
            NativeItemRule {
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
        let branches = Branches::new(&settings, &ctx, send);
        let root = MenuModel::new(&settings, &ctx);
        let mut indices = vec![];
        for item in &root.menu.entries {
            if let ResolvedEntry::SubMenu(menu) = item {
                collect(menu, &mut indices);
            }
        }
        assert_eq!(indices, [0]);
        let pending = branches.request(0).unwrap();
        assert!(branches.request(0).is_none());
        assert!(branches.pending(0));
        receive
            .recv()
            .unwrap()
            .reply
            .send(vec![NativeMenuItem {
                title: "Test entry".into(),
                command_id: 42,
                ..Default::default()
            }])
            .unwrap();
        let merged = branches.merge(0, pending.recv().unwrap());
        assert!(!branches.pending(0));
        assert!(branches.request(0).is_none());
        let found = merged.menu.filter_flat("renamed child");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].breadcrumb, ["Extras", "Tools"]);
    }
}
