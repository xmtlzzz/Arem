//! Index explicit roots off the UI thread. Each live menu keeps the same
//! immutable directory snapshot, including while Explorer adds native rows.
use std::collections::{BTreeMap, BTreeSet};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{AppState, Settings};
use arem_core::{
    ItemAction, MenuItemRule, ResolvedAction, ResolvedEntry, ResolvedOrigin, ResolvedSubMenu,
    RuleKind, UiLocale,
};
use gpui_kit::{App, Context, Entity};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW,
};
use windows::core::PCWSTR;

pub type Index = BTreeMap<String, Vec<String>>;
const MAX_ROOTS: usize = 12;
const MAX_CHILDREN: usize = 32;
const MAX_ENTRIES: usize = 512;

pub fn validate(action: &ItemAction) -> Result<(), &'static str> {
    if let ItemAction::BrowseFolder { path } = action
        && !valid_path(path)
    {
        return Err("请选择绝对盘符路径 / Choose an absolute drive path");
    }
    Ok(())
}

fn valid_path(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
        && !path[3..].contains([':', '\0', '*', '?', '"', '<', '>', '|'])
        && !path[3..]
            .split(['\\', '/'])
            .any(|s| matches!(s, "." | ".."))
}

fn roots(items: &[MenuItemRule], out: &mut BTreeSet<String>) {
    for item in items.iter().filter(|i| i.enabled) {
        if out.len() >= MAX_ROOTS {
            break;
        }
        match item.kind {
            RuleKind::SubMenu => roots(&item.children, out),
            RuleKind::Item => {
                if let Some(ItemAction::BrowseFolder { path }) = &item.action
                    && valid_path(path)
                {
                    out.insert(path.clone());
                }
            }
            _ => {}
        }
    }
}

fn scan(dir: &str) -> Vec<String> {
    let mut names = Vec::new();
    if !valid_path(dir) {
        return names;
    }
    let root = [dir.as_bytes()[0] as u16, b':' as u16, b'\\' as u16, 0];
    // DRIVE_FIXED. Never enumerate mapped network drives or removable media.
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 {
        return names;
    }
    let path = Path::new(dir);
    for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let Ok(info) = ancestor.symlink_metadata() else {
            return names;
        };
        if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return names;
        }
    }
    let Ok(entries) = path.read_dir() else {
        return names;
    };
    let skip = (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT).0;
    for entry in entries.take(MAX_ENTRIES).flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir()
            && meta.file_attributes() & skip == 0
            && let Ok(name) = entry.file_name().into_string()
        {
            names.push(name);
        }
    }
    names.sort_by_cached_key(|name| name.to_lowercase());
    names.truncate(MAX_CHILDREN);
    names
}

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
    pub(super) fn refresh_folders(&mut self, preview: bool, cx: &mut Context<Self>) {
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
        let work = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|path| {
                    let names = scan(&path);
                    (path, names)
                })
                .collect()
        });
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

pub fn populate(entries: &mut [ResolvedEntry], settings: &Settings, custom: &mut BTreeSet<String>) {
    for entry in entries {
        match entry {
            ResolvedEntry::SubMenu(group) => populate(&mut group.children, settings, custom),
            ResolvedEntry::Action(row) => {
                let ResolvedOrigin::Custom {
                    action: ItemAction::BrowseFolder { path },
                    ..
                } = &row.origin
                else {
                    continue;
                };
                let names = settings.folders.get(path);
                let mut open = row.clone();
                let zh = settings.core.behavior.locale == UiLocale::ZhCn;
                open.title = if zh {
                    "打开此目录"
                } else {
                    "Open this folder"
                }
                .into();
                open.enabled = valid_path(path);
                let mut children = vec![ResolvedEntry::Action(open)];
                if let Some(names) = names.filter(|n| !n.is_empty()) {
                    children.push(ResolvedEntry::Separator);
                    for (index, name) in names.iter().enumerate() {
                        let id = format!("arem.folder.{}.{index}", row.id);
                        let path = Path::new(path).join(name).to_string_lossy().into_owned();
                        children.push(ResolvedEntry::Action(ResolvedAction {
                            id: id.clone(),
                            title: name.clone(),
                            icon: Some("folder".into()),
                            native_icon: None,
                            enabled: true,
                            checked: false,
                            breadcrumb: Vec::new(),
                            origin: ResolvedOrigin::Custom {
                                rule_id: id,
                                action: ItemAction::BrowseFolder { path },
                            },
                        }));
                    }
                }
                custom.insert(row.id.clone());
                *entry = ResolvedEntry::SubMenu(ResolvedSubMenu {
                    id: row.id.clone(),
                    title: row.title.clone(),
                    icon: row.icon.clone(),
                    native_icon: None,
                    deferred_index: None,
                    enabled: valid_path(path),
                    children,
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_view::MenuModel;
    use arem_core::{ExecutionOutcome, MenuContext, execute_custom_action};
    use std::fs;

    #[test]
    fn folder_paths_reject_relative_network_and_device_targets() {
        for path in [
            "",
            "C:folder",
            r"C:\a\..\b",
            r"\\server\share",
            r"\\?\C:\bad",
            "file:///test",
            "C:/a:stream",
        ] {
            assert!(validate(&ItemAction::BrowseFolder { path: path.into() }).is_err());
        }
        assert!(valid_path(r"C:\我的文件\@env.TEMP"));
    }

    #[test]
    fn indexed_children_remain_literal_searchable_and_out_of_toml() {
        let dir = std::env::temp_dir().join(format!("Arem dirs {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for name in ["zulu", "Alpha", "@env.PATH"] {
            fs::create_dir(dir.join(name)).unwrap();
        }
        fs::write(dir.join("file.txt"), b"not a folder").unwrap();
        let root = dir.to_str().unwrap().to_owned();
        let original = scan(&root);
        assert_eq!(original, ["@env.PATH", "Alpha", "zulu"]);
        let mut settings = Settings::from_toml(
            r#"
            [[items]]
            id="folders"
            title="Projects"
            action={type="browse_folder",path='C:\Root'}
        "#,
        )
        .unwrap();
        settings.core.items[0].action = Some(ItemAction::BrowseFolder { path: root.clone() });
        settings.folders = Arc::new(Index::from([(root.clone(), original)]));
        let saved = settings.to_toml().unwrap();
        assert!(!saved.contains("Alpha"));
        let ctx = MenuContext::sample_file();
        let old = MenuModel::new(&settings, &ctx);
        let action = old.menu.filter_flat("Projects @env.PATH").pop().unwrap();
        assert_eq!(action.title, "@env.PATH");
        let ResolvedOrigin::Custom { action, .. } = action.origin else {
            panic!()
        };
        assert_eq!(
            execute_custom_action(&action, &ctx, None).unwrap(),
            ExecutionOutcome::FolderRequested(dir.join("@env.PATH").to_string_lossy().into_owned())
        );
        fs::remove_dir(dir.join("Alpha")).unwrap();
        settings.folders = Arc::new(Index::from([(root.clone(), scan(&root))]));
        assert!(
            MenuModel::new(&settings, &ctx)
                .menu
                .filter_flat("Projects Alpha")
                .is_empty()
        );
        assert_eq!(old.menu.filter_flat("Projects Alpha").len(), 1);
        fs::remove_file(dir.join("file.txt")).unwrap();
        for name in ["zulu", "@env.PATH"] {
            fs::remove_dir(dir.join(name)).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
        assert!(scan(&root).is_empty());
    }
}
