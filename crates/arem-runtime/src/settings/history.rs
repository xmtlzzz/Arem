//! Bounded Studio edits, recovery snapshots and relocatable local exports.
use super::{Settings, atomic_write, modules, validate_rules};
use crate::message::{RuntimeMessage, RuntimeText as Text};
use arem_core::{UiLocale, default_config_path};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_EDITS: usize = 32;
const PREVIOUS: &str = "config.previous.toml";
const LAST_GOOD: &str = "config.last-good.toml";

#[derive(Default)]
pub struct History {
    undo: VecDeque<Settings>,
    redo: VecDeque<Settings>,
    /// Opaque caller-owned gesture id. `arem-app` converts GPUI `EntityId`
    /// values with `as_u64()` so this crate stays renderer-neutral.
    pub control: Option<u64>,
    last: Option<(u64, Instant)>,
    recovery: Option<Settings>,
}

impl History {
    pub fn edit(&mut self, draft: &mut Settings, edit: impl FnOnce(&mut Settings)) {
        let now = Instant::now();
        if self.last.is_some_and(|(control, when)| {
            Some(control) == self.control && now.duration_since(when) < Duration::from_millis(650)
        }) {
            // Reuse the snapshot from the first event of a typing or slider gesture.
            edit(draft);
            self.last = self.control.map(|id| (id, now));
            return;
        }
        let before = draft.clone();
        edit(draft);
        if *draft == before {
            return;
        }
        self.last = self.control.map(|id| (id, now));
        self.redo.clear();
        self.undo.push_front(before);
        self.undo.truncate(MAX_EDITS);
    }

    pub fn checkpoint(&mut self) {
        self.last = None;
        self.recovery = None;
    }

    pub fn mark_recovery(&mut self, draft: &Settings) {
        self.recovery = Some(draft.clone());
    }

    pub fn is_recovery(&self, draft: &Settings) -> bool {
        self.recovery
            .as_ref()
            .is_some_and(|saved| saved.same_config(draft))
    }

    pub fn can_step(&self, undo: bool) -> bool {
        if undo {
            !self.undo.is_empty()
        } else {
            !self.redo.is_empty()
        }
    }

    pub fn step(&mut self, draft: &mut Settings, undo: bool) -> bool {
        let (from, to) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(mut next) = from.pop_front() else {
            return false;
        };
        // Folder scans are live data. Never roll them back with an edit.
        next.folders = draft.folders.clone();
        to.push_front(std::mem::replace(draft, next));
        self.last = None;
        true
    }
}

impl Settings {
    fn same_config(&self, other: &Self) -> bool {
        self.core == other.core
            && self.appearance == other.appearance
            && self.imports == other.imports
            && self.subtitles == other.subtitles
    }

    pub fn changes(&self, applied: &Self, locale: UiLocale) -> String {
        let new = &self.core;
        let old = &applied.core;
        let mut changes = Vec::new();
        for (changed, label) in [
            (new.enabled != old.enabled, Text::EnableArem),
            (new.behavior != old.behavior, Text::MenuBehavior),
            (
                new.theme != old.theme || self.appearance != applied.appearance,
                Text::ThemeTab,
            ),
        ] {
            if changed {
                changes.push(label.get(locale).to_owned());
            }
        }
        for (changed, label, before, after) in [
            (
                new.items != old.items || self.subtitles != applied.subtitles,
                Text::ItemsTab,
                old.items.len(),
                new.items.len(),
            ),
            (
                new.native_rules != old.native_rules,
                Text::NativeTab,
                old.native_rules.len(),
                new.native_rules.len(),
            ),
            (
                new.quick_actions != old.quick_actions,
                Text::QuickActions,
                old.quick_actions.len(),
                new.quick_actions.len(),
            ),
            (
                self.imports != applied.imports,
                Text::Modules,
                applied.imports.len(),
                self.imports.len(),
            ),
        ] {
            if changed {
                let title = label.get(locale);
                changes.push(if before == after {
                    title.to_owned()
                } else {
                    format!("{title} {before} → {after}")
                });
            }
        }
        if changes.is_empty() {
            return Text::NoChanges.get(locale).to_owned();
        }
        format!("{} · {}", Text::Unsaved.get(locale), changes.join(" · "))
    }

    pub(super) fn save_with_history(
        &self,
        path: &Path,
        text: &str,
    ) -> Result<Option<String>, String> {
        let root = path.parent().unwrap();
        let backup = root.join(PREVIOUS);
        let latest = root.join(LAST_GOOD);
        // Preserve original comments and formatting. A broken file must never
        // displace a working copy, even when recovering after a failed startup.
        match fs::read(path) {
            Ok(bytes) if bytes != text.as_bytes() => {
                let valid = std::str::from_utf8(&bytes)
                    .is_ok_and(|old| Settings::from_toml_in(old, root).is_ok());
                let dest = if valid {
                    backup
                } else {
                    root.join("config.invalid.toml")
                };
                atomic_write(&dest, &bytes)?;
            }
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.to_string()),
            _ => {}
        }
        atomic_write(path, text.as_bytes())?;
        // A missing/broken external module must not make recovery impossible.
        // Inline reviewed enabled fragments in the independent rescue copy.
        let rescue = self
            .expanded()
            .to_toml()
            .map_err(|e| e.to_string())
            .and_then(|snapshot| atomic_write(&latest, snapshot.as_bytes()));
        Ok(rescue.err())
    }

    pub fn recover() -> Result<Self, RuntimeMessage> {
        Self::recover_at(&default_config_path())
    }

    pub(crate) fn recover_at(path: &Path) -> Result<Self, RuntimeMessage> {
        let root = path.parent().unwrap();
        if let Ok(current) = Self::read_file(path, false) {
            // On the first save there is no previous file. Keep the reviewed
            // module references instead of silently replacing them with items.
            return Self::read_file(&root.join(PREVIOUS), false).or(Ok(current));
        }
        Self::read_file(&root.join(LAST_GOOD), false)
            .or_else(|err| Self::read_file(&root.join(PREVIOUS), false).map_err(|_| err))
    }

    pub fn export_bundle(&self) -> Result<PathBuf, String> {
        self.export_at(default_config_path().parent().unwrap())
    }

    fn export_at(&self, root: &Path) -> Result<PathBuf, String> {
        validate_rules(&self.core)?;
        self.check_modules_before_save(root)?;
        let exports = root.join("exports");
        fs::create_dir_all(&exports).map_err(|e| e.to_string())?;
        if modules::is_link(&fs::symlink_metadata(&exports).map_err(|e| e.to_string())?) {
            return Err("Expected a local exports directory without links".into());
        }
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = exports.join(format!("Arem-{id}"));
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let write = || -> Result<(), String> {
            if !self.imports.is_empty() {
                let imports = dir.join("imports");
                fs::create_dir(&imports).map_err(|e| e.to_string())?;
                for module in &self.imports {
                    let text = module
                        .source_text(root)
                        .map_err(|e| format!("imports/{}\n{e}", module.file))?;
                    atomic_write(&imports.join(&module.file), text.as_bytes())?;
                }
            }
            let text = self.to_toml().map_err(|e| e.to_string())?;
            let check = Self::from_toml_in(&text, &dir)
                .map_err(|e| e.get(self.core.behavior.locale).to_string())?;
            if !self.same_config(&check) {
                return Err("Modules changed. Refresh modules first.".into());
            }
            atomic_write(&dir.join("config.toml"), text.as_bytes())
        };
        if let Err(error) = write() {
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
        Ok(dir)
    }
}

#[cfg(test)]
mod tests;
