//! Explicit, file-backed menu fragments. Only references belong to config.toml.
use super::Settings;
use arem_core::{MenuItemRule, NativeItemRule, RuleKind, default_config_path};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::Path,
    sync::Arc,
};

const EXAMPLE: &str = include_str!("../../../../examples/batch-copy.toml");

const MAX_MODULES: usize = 32;
const MAX_FILE: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MenuModule {
    pub file: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(skip)]
    data: Option<Arc<Fragment>>,
}

fn enabled() -> bool {
    true
}

#[derive(Default, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Fragment {
    items: Vec<MenuItemRule>,
    native_rules: Vec<NativeItemRule>,
}

impl MenuModule {
    pub fn create_example(root: &Path) -> Result<Self, String> {
        let directory = root.join("imports");
        fs::create_dir_all(&directory).map_err(|err| err.to_string())?;
        if is_link(&fs::symlink_metadata(&directory).map_err(|e| e.to_string())?) {
            return Err("The imports folder cannot be a link".into());
        }
        let file = "batch-copy.toml";
        let path = directory.join(file);
        fs::File::create_new(&path)
            .and_then(|mut f| f.write_all(EXAMPLE.as_bytes()))
            .map_err(|e| format!("{}\n{e}", path.display()))?;
        Ok(Self::new(file.into()))
    }

    pub fn new(file: String) -> Self {
        Self {
            file,
            enabled: true,
            data: None,
        }
    }

    pub fn counts(&self) -> (usize, usize) {
        self.data
            .as_ref()
            .map_or((0, 0), |m| (m.items.len(), m.native_rules.len()))
    }

    fn read(&self, root: &Path) -> Result<Fragment, String> {
        let text = self.source_text(root)?;
        let fragment: Fragment =
            toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        if fragment.items.is_empty() && fragment.native_rules.is_empty() {
            return Err("Expected [[items]] or [[native_rules]]".into());
        }
        Ok(fragment)
    }

    pub(super) fn source_text(&self, root: &Path) -> Result<String, String> {
        let directory = root.join("imports");
        let path = directory.join(&self.file);
        for entry in [&directory, &path] {
            let meta = fs::symlink_metadata(entry).map_err(|e| e.to_string())?;
            if is_link(&meta) || (entry == &path && !meta.is_file()) {
                return Err("Expected a local file under imports without links".into());
            }
        }
        let mut text = String::new();
        fs::File::open(path)
            .and_then(|f| f.take(MAX_FILE + 1).read_to_string(&mut text))
            .map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_FILE {
            return Err("Module exceeds 256 KiB".into());
        }
        Ok(text)
    }
}

pub(super) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn valid_filename(file: &str) -> bool {
    let Some((stem, ext)) = file.rsplit_once('.') else {
        return false;
    };
    let device = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    ext.eq_ignore_ascii_case("toml")
        && !device.is_empty()
        && file.trim() == file
        && file.len() <= 240
        && file
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-".contains(c))
        && !matches!(device.as_str(), "AUX" | "CON" | "PRN" | "NUL")
        && !["COM", "LPT"].iter().any(|prefix| {
            device
                .strip_prefix(prefix)
                .is_some_and(|n| matches!(n, "¹" | "²" | "³") || n.parse::<u32>().is_ok())
        })
}

pub(super) fn items_in<'a>(
    items: &'a [MenuItemRule],
    visit: &mut impl FnMut(&'a MenuItemRule) -> Result<(), String>,
) -> Result<(), String> {
    for item in items {
        visit(item)?;
        items_in(&item.children, visit)?;
    }
    Ok(())
}

impl Settings {
    pub(super) fn load_modules(&mut self, root: &Path) -> Result<(), String> {
        if self.imports.len() > MAX_MODULES {
            return Err("Maximum 32 menu modules".into());
        }
        let mut seen = HashSet::new();
        for module in &mut self.imports {
            if !valid_filename(&module.file) || !seen.insert(module.file.to_lowercase()) {
                return Err(format!(
                    "Invalid or duplicate module filename: {}",
                    module.file
                ));
            }
            module.data = if module.enabled {
                Some(Arc::new(
                    module
                        .read(root)
                        .map_err(|e| format!("imports/{}\n{e}", module.file))?,
                ))
            } else {
                None
            };
        }
        self.validate_ids()
    }

    fn validate_ids(&self) -> Result<(), String> {
        if !self.imports.iter().any(|m| m.enabled) {
            return Ok(());
        }
        let mut items = HashSet::new();
        items_in(&self.core.items, &mut |i| {
            items.insert(i.id.as_str());
            Ok(())
        })?;
        let mut rules: HashSet<_> = self
            .core
            .native_rules
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        for module in &self.imports {
            let Some(fragment) = &module.data else {
                continue;
            };
            let validate = |id: &str, condition: &arem_core::MatchCondition| {
                if let Some(expr) = condition
                    .where_expr
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                {
                    arem_core::eval_where(expr, &arem_core::MenuContext::default())
                        .map_err(|e| format!("{} / {id}: {e}", module.file))?;
                }
                Ok::<_, String>(())
            };
            items_in(&fragment.items, &mut |i| {
                if i.id.trim().is_empty()
                    || i.id.starts_with("arem.")
                    || i.id.starts_with("native:")
                    || !items.insert(&i.id)
                {
                    return Err(format!(
                        "{}: invalid or duplicate item id {:?}",
                        module.file, i.id
                    ));
                }
                if i.kind == RuleKind::Item && i.action.is_none() {
                    return Err(format!("{}: missing action for {}", module.file, i.id));
                }
                if let Some(action) = &i.action {
                    crate::folders::validate(action)
                        .map_err(|e| format!("{} / {}: {e}", module.file, i.id))?;
                    action
                        .validate_creation()
                        .map_err(|e| format!("{} / {}: {e}", module.file, i.id))?;
                }
                validate(&i.id, &i.condition)
            })?;
            for rule in &fragment.native_rules {
                arem_core::validate_native_find(&rule.find)
                    .map_err(|e| format!("{} / {}: {e}", module.file, rule.id))?;
                validate(&rule.id, &rule.condition)?;
                if rule.id.trim().is_empty() || !rules.insert(&rule.id) {
                    return Err(format!(
                        "{}: invalid or duplicate rule id {:?}",
                        module.file, rule.id
                    ));
                }
            }
        }
        Ok(())
    }

    /// Replacing a draft is transactional. A failed load leaves the previous snapshot intact.
    pub fn with_modules(&self, imports: Vec<MenuModule>) -> Result<Self, String> {
        let mut next = self.clone();
        next.imports = imports;
        next.load_modules(default_config_path().parent().unwrap())?;
        Ok(next)
    }

    pub(super) fn check_modules_before_save(&self, root: &Path) -> Result<(), String> {
        if self.imports.is_empty() {
            return Ok(());
        }
        let mut checked = self.clone();
        checked.load_modules(root)?;
        if self.imports != checked.imports {
            return Err(
                "模块已更改，请先刷新模块。 / Modules changed. Refresh modules first.".into(),
            );
        }
        Ok(())
    }

    /// Resolve only from the reviewed snapshot. Never open a file while showing a popup.
    pub fn expanded(&self) -> Cow<'_, Self> {
        if !self.imports.iter().any(|m| m.data.is_some()) {
            return Cow::Borrowed(self);
        }
        let mut merged = self.clone();
        for module in std::mem::take(&mut merged.imports) {
            if let Some(fragment) = module.data {
                merged.core.items.extend(fragment.items.iter().cloned());
                merged
                    .core
                    .native_rules
                    .extend(fragment.native_rules.iter().cloned());
            }
        }
        Cow::Owned(merged)
    }

    pub fn rule_source(&self, id: &str) -> Option<&str> {
        self.imports
            .iter()
            .find(|m| {
                m.data
                    .as_ref()
                    .is_some_and(|f| f.native_rules.iter().any(|r| r.id == id))
            })
            .map(|m| m.file.as_str())
    }
}

#[cfg(test)]
mod tests;
