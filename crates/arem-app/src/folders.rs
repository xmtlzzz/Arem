//! GPUI-side folder coordination.
//!
//! Indexing, path validation, taskbar/folder enumeration and the bounded
//! breadth-first snapshot all live in `arem_runtime::folders`. This module only
//! keeps the `AppState` integration: debounce the next refresh and install the
//! finished immutable index into both the draft and applied settings.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arem_runtime::folders::{Index, roots, scan, snapshot};
use gpui_kit::{App, Context, Entity};

use crate::AppState;

pub fn refresh_if_due(state: &Entity<AppState>, cx: &mut App) {
    if state
        .read(cx)
        .folder_due
        .is_some_and(|when| Instant::now() >= when)
    {
        state.update(cx, |state, cx| state.refresh_folders(false, cx));
    }
}

impl AppState {
    pub(crate) fn refresh_folders(&mut self, preview: bool, cx: &mut Context<Self>) {
        let mut paths = BTreeSet::new();
        if preview {
            roots(&self.draft.expanded().core.items, &mut paths)
        }
        roots(&self.applied.expanded().core.items, &mut paths);
        self.folder_due = None;
        self.folder_refresh = None;
        if paths.is_empty() {
            self.install_folders(Index::default(), cx);
            return;
        }
        let work = cx
            .background_executor()
            .spawn(async move { snapshot(paths, scan) });
        self.folder_refresh = Some(cx.spawn(async move |this, cx| {
            let index = work.await;
            let _ = this.update(cx, |state, cx| {
                state.install_folders(index, cx);
                state.folder_due = Some(Instant::now() + Duration::from_secs(5));
            });
        }));
    }

    fn install_folders(&mut self, index: Index, cx: &mut Context<Self>) {
        if *self.draft.folders == index && *self.applied.folders == index {
            return;
        }
        self.applied.folders = Arc::new(index);
        self.draft.folders = self.applied.folders.clone();
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
    }
}
