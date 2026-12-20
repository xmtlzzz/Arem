//! Explicit, file-backed menu fragments. Only references belong to config.toml.
use super::{Settings, validate_rules};
use crate::message::RuntimeMessage;
use arem_core::{MenuItemRule, NativeItemRule, RuleKind, default_config_path};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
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
pub struct MenuModule {
    pub file: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(skip)]
    data: Option<Arc<Fragment>>,
}

/// The kind of imported entry a [`ImportConflict`] refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImportItemKind {
    CustomItem,
    NativeRule,
    Module,
}

/// A non-destructive warning about an incoming entry that would shadow a local
/// entry (or a sibling in the same incoming fragment).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportConflict {
    pub kind: ImportItemKind,
    pub id: String,
    pub local_label: String,
    pub incoming_label: String,
}

/// A parsed, validated and conflict-annotated import fragment. Nothing in the
/// current [`Settings`] is modified while this value exists.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportPreview {
    pub items: Vec<MenuItemRule>,
    pub native_rules: Vec<NativeItemRule>,
    pub modules: Vec<MenuModule>,
    pub conflicts: Vec<ImportConflict>,
}

/// The outcome of selectively merging a preview. `next` is always a fresh
/// value; the receiver is never mutated.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportApplyResult {
    pub next: Settings,
    pub added_items: usize,
    pub added_native_rules: usize,
    pub added_modules: usize,
    pub skipped_conflicts: Vec<ImportConflict>,
}

impl ImportPreview {
    pub fn has_conflict(&self, kind: ImportItemKind, id: &str) -> bool {
        self.conflicts
            .iter()
            .any(|conflict| conflict.kind == kind && conflict.id == id)
    }

    /// Top-level item IDs whose whole subtree is free of conflicts.
    pub fn selectable_item_ids(&self) -> HashSet<String> {
        self.items
            .iter()
            .filter(|item| !item_has_conflict(self, item))
            .map(|item| item.id.clone())
            .collect()
    }

    pub fn selectable_native_ids(&self) -> HashSet<String> {
        self.native_rules
            .iter()
            .filter(|rule| !self.has_conflict(ImportItemKind::NativeRule, &rule.id))
            .map(|rule| rule.id.clone())
            .collect()
    }

    pub fn selectable_modules(&self) -> HashSet<String> {
        self.modules
            .iter()
            .filter(|module| !self.has_conflict(ImportItemKind::Module, &module.file))
            .map(|module| module.file.clone())
            .collect()
    }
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

    pub(crate) fn loaded_items(&self) -> Option<&[MenuItemRule]> {
        self.data.as_ref().map(|fragment| fragment.items.as_slice())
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

/// A fragment and a full Arem document are both accepted. Unknown top-level
/// sections are ignored so a complete `config.toml` can be previewed as-is.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ImportDocument {
    items: Vec<MenuItemRule>,
    native_rules: Vec<NativeItemRule>,
    imports: Vec<MenuModule>,
}

fn item_label(item: &MenuItemRule) -> String {
    let title = item.title.trim();
    if title.is_empty() {
        item.id.clone()
    } else {
        title.to_owned()
    }
}

fn native_label(rule: &NativeItemRule) -> String {
    if let Some(title) = rule
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        return title.to_owned();
    }
    if let Some(verb) = rule
        .verb
        .as_deref()
        .map(str::trim)
        .filter(|verb| !verb.is_empty())
    {
        return verb.to_owned();
    }
    if !rule.find.is_empty() {
        return rule.find.join(", ");
    }
    rule.id.clone()
}

fn walk_items<'a>(items: &'a [MenuItemRule], visit: &mut impl FnMut(&'a MenuItemRule)) {
    for item in items {
        visit(item);
        walk_items(&item.children, visit);
    }
}

fn collect_item_ids(
    items: &[MenuItemRule],
    ids: &mut HashSet<String>,
    labels: &mut HashMap<String, String>,
) {
    walk_items(items, &mut |item| {
        ids.insert(item.id.clone());
        labels
            .entry(item.id.clone())
            .or_insert_with(|| item_label(item));
    });
}

fn record_occurrence(occurrences: &mut Vec<(String, Vec<String>)>, id: &str, label: String) {
    if let Some((_, labels)) = occurrences.iter_mut().find(|(seen, _)| seen == id) {
        labels.push(label);
    } else {
        occurrences.push((id.to_owned(), vec![label]));
    }
}

fn record_item_occurrences(items: &[MenuItemRule], occurrences: &mut Vec<(String, Vec<String>)>) {
    walk_items(items, &mut |item| {
        record_occurrence(occurrences, &item.id, item_label(item));
    });
}

fn item_has_conflict(preview: &ImportPreview, item: &MenuItemRule) -> bool {
    let mut conflicted = false;
    walk_items(std::slice::from_ref(item), &mut |child| {
        if preview.has_conflict(ImportItemKind::CustomItem, &child.id) {
            conflicted = true;
        }
    });
    conflicted
}

fn validate_where(id: &str, condition: &arem_core::MatchCondition) -> Result<(), String> {
    if let Some(expr) = condition
        .where_expr
        .as_deref()
        .filter(|expr| !expr.trim().is_empty())
    {
        arem_core::eval_where(expr, &arem_core::MenuContext::default())
            .map_err(|err| format!("{id}: {err}"))?;
    }
    Ok(())
}

fn validate_import_items(items: &[MenuItemRule]) -> Result<(), String> {
    items_in(items, &mut |item| {
        if item.id.trim().is_empty()
            || item.id.starts_with("arem.")
            || item.id.starts_with("native:")
        {
            return Err(format!("Invalid item id {:?}", item.id));
        }
        if item.kind == RuleKind::Item && item.action.is_none() {
            return Err(format!("Missing action for {}", item.id));
        }
        if let Some(action) = &item.action {
            crate::folders::validate(action).map_err(|err| format!("{}: {err}", item.id))?;
            action
                .validate_creation()
                .map_err(|err| format!("{}: {err}", item.id))?;
        }
        validate_where(&item.id, &item.condition)
    })
}

fn validate_import_native_rules(rules: &[NativeItemRule]) -> Result<(), String> {
    for rule in rules {
        if rule.id.trim().is_empty() {
            return Err(format!("Invalid native rule id {:?}", rule.id));
        }
        arem_core::validate_native_find(&rule.find)
            .map_err(|err| format!("{} / find: {err}", rule.id))?;
        validate_where(&rule.id, &rule.condition)?;
    }
    Ok(())
}

fn module_fragment(module: &MenuModule, root: &Path) -> Result<Option<Arc<Fragment>>, String> {
    if let Some(fragment) = &module.data {
        return Ok(Some(Arc::clone(fragment)));
    }
    if module.enabled {
        return module
            .read(root)
            .map(|fragment| Some(Arc::new(fragment)))
            .map_err(|err| format!("imports/{}\n{err}", module.file));
    }
    Ok(None)
}

fn module_contents_are_unique(module: &MenuModule) -> Result<(), String> {
    let Some(fragment) = &module.data else {
        return Ok(());
    };
    let mut item_ids = HashSet::new();
    items_in(&fragment.items, &mut |item| {
        if !item_ids.insert(item.id.as_str()) {
            return Err(format!("duplicate item id {:?}", item.id));
        }
        Ok(())
    })
    .map_err(|err| format!("{}: {err}", module.file))?;
    let mut rule_ids = HashSet::new();
    for rule in &fragment.native_rules {
        if !rule_ids.insert(rule.id.as_str()) {
            return Err(format!("{}: duplicate rule id {:?}", module.file, rule.id));
        }
    }
    Ok(())
}

fn first_item_collision(
    items: &[MenuItemRule],
    local: &HashMap<String, String>,
) -> Option<(String, String)> {
    let mut found = None;
    walk_items(items, &mut |item| {
        if found.is_none() {
            found = local
                .get(&item.id)
                .map(|label| (item.id.clone(), label.clone()));
        }
    });
    found
}

fn push_conflict(
    conflicts: &mut Vec<ImportConflict>,
    keys: &mut HashSet<(ImportItemKind, String)>,
    conflict: ImportConflict,
) {
    if keys.insert((conflict.kind, conflict.id.clone())) {
        conflicts.push(conflict);
    }
}

fn preview_conflict(
    preview: &ImportPreview,
    kind: ImportItemKind,
    id: &str,
) -> Option<ImportConflict> {
    preview
        .conflicts
        .iter()
        .find(|conflict| conflict.kind == kind && conflict.id == id)
        .cloned()
}

fn module_content_conflict(
    file: &str,
    fragment: Option<&Fragment>,
    item_labels: &HashMap<String, String>,
    native_labels: &HashMap<String, String>,
) -> Option<ImportConflict> {
    let fragment = fragment?;
    let local_label = if let Some((id, label)) = first_item_collision(&fragment.items, item_labels)
    {
        format!("{label} ({id})")
    } else {
        let (rule, label) = fragment
            .native_rules
            .iter()
            .find_map(|rule| native_labels.get(&rule.id).map(|label| (rule, label)))?;
        format!("{label} ({})", rule.id)
    };
    Some(ImportConflict {
        kind: ImportItemKind::Module,
        id: file.to_owned(),
        local_label,
        incoming_label: file.to_owned(),
    })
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

    /// Parse a menu fragment or a complete Arem document without changing this
    /// configuration. Nothing is written to disk.
    pub fn preview_import_toml(&self, toml_text: &str) -> Result<ImportPreview, RuntimeMessage> {
        self.preview_import_toml_in(toml_text, default_config_path().parent().unwrap())
    }

    /// Like [`Self::preview_import_toml`], resolving `[[imports]]` files
    /// relative to `root` instead of the live configuration directory.
    pub fn preview_import_toml_in(
        &self,
        toml_text: &str,
        root: &Path,
    ) -> Result<ImportPreview, RuntimeMessage> {
        let document: ImportDocument = toml::from_str(toml_text.trim_start_matches('\u{feff}'))
            .map_err(|err| err.to_string())?;
        if document.items.is_empty()
            && document.native_rules.is_empty()
            && document.imports.is_empty()
        {
            return Err("Expected [[items]], [[native_rules]] or [[imports]]".into());
        }
        let check = arem_core::AremConfig {
            items: document.items.clone(),
            native_rules: document.native_rules.clone(),
            ..Default::default()
        };
        validate_rules(&check).map_err(|err| err.to_string())?;
        validate_import_items(&document.items).map_err(|err| err.to_string())?;
        validate_import_native_rules(&document.native_rules).map_err(|err| err.to_string())?;

        let mut conflicts = Vec::new();
        let mut keys = HashSet::new();
        let local_modules: HashMap<String, String> = self
            .imports
            .iter()
            .map(|module| (module.file.to_lowercase(), module.file.clone()))
            .collect();
        let mut incoming_modules: HashMap<String, String> = HashMap::new();
        let mut modules = Vec::with_capacity(document.imports.len());
        for module in document.imports {
            if !valid_filename(&module.file) {
                return Err(format!("Invalid module filename: {}", module.file).into());
            }
            let key = module.file.to_lowercase();
            let conflict = local_modules.get(&key).map_or_else(
                || {
                    incoming_modules.get(&key).map(|first| ImportConflict {
                        kind: ImportItemKind::Module,
                        id: module.file.clone(),
                        local_label: first.clone(),
                        incoming_label: module.file.clone(),
                    })
                },
                |local| {
                    Some(ImportConflict {
                        kind: ImportItemKind::Module,
                        id: module.file.clone(),
                        local_label: local.clone(),
                        incoming_label: module.file.clone(),
                    })
                },
            );
            // A known filename conflict never needs the file to exist: it can
            // never be selected or merged anyway.
            let data = if conflict.is_some() {
                None
            } else {
                module_fragment(&module, root).map_err(|err| err.to_string())?
            };
            let loaded = MenuModule {
                file: module.file,
                enabled: module.enabled,
                data,
            };
            if let Some(fragment) = &loaded.data {
                validate_import_items(&fragment.items)
                    .map_err(|err| format!("imports/{}: {err}", loaded.file))?;
                validate_import_native_rules(&fragment.native_rules)
                    .map_err(|err| format!("imports/{}: {err}", loaded.file))?;
            }
            module_contents_are_unique(&loaded).map_err(|err| err.to_string())?;
            if let Some(conflict) = conflict {
                push_conflict(&mut conflicts, &mut keys, conflict);
            } else {
                incoming_modules.insert(key, loaded.file.clone());
            }
            modules.push(loaded);
        }

        // Local IDs cover the main config plus every reviewed module snapshot.
        let mut local_item_labels = HashMap::new();
        collect_item_ids(
            &self.core.items,
            &mut HashSet::new(),
            &mut local_item_labels,
        );
        let mut local_native_labels: HashMap<String, String> = self
            .core
            .native_rules
            .iter()
            .map(|rule| (rule.id.clone(), native_label(rule)))
            .collect();
        for module in &self.imports {
            let fragment = module_fragment(module, root).map_err(|err| err.to_string())?;
            if let Some(fragment) = fragment {
                collect_item_ids(&fragment.items, &mut HashSet::new(), &mut local_item_labels);
                for rule in &fragment.native_rules {
                    local_native_labels
                        .entry(rule.id.clone())
                        .or_insert_with(|| native_label(rule));
                }
            }
        }

        // Every incoming entry, including nested children and module contents,
        // participates in duplicate detection.
        let mut item_occurrences = Vec::new();
        record_item_occurrences(&document.items, &mut item_occurrences);
        let mut native_occurrences = Vec::new();
        for rule in &document.native_rules {
            record_occurrence(&mut native_occurrences, &rule.id, native_label(rule));
        }
        for module in &modules {
            if let Some(fragment) = &module.data {
                record_item_occurrences(&fragment.items, &mut item_occurrences);
                for rule in &fragment.native_rules {
                    record_occurrence(&mut native_occurrences, &rule.id, native_label(rule));
                }
            }
        }

        for (id, labels) in &item_occurrences {
            let incoming = labels.first().cloned().unwrap_or_default();
            if let Some(local) = local_item_labels.get(id) {
                push_conflict(
                    &mut conflicts,
                    &mut keys,
                    ImportConflict {
                        kind: ImportItemKind::CustomItem,
                        id: id.clone(),
                        local_label: local.clone(),
                        incoming_label: incoming,
                    },
                );
            } else if labels.len() > 1 {
                push_conflict(
                    &mut conflicts,
                    &mut keys,
                    ImportConflict {
                        kind: ImportItemKind::CustomItem,
                        id: id.clone(),
                        local_label: incoming,
                        incoming_label: labels[1].clone(),
                    },
                );
            }
        }
        for (id, labels) in &native_occurrences {
            let incoming = labels.first().cloned().unwrap_or_default();
            if let Some(local) = local_native_labels.get(id) {
                push_conflict(
                    &mut conflicts,
                    &mut keys,
                    ImportConflict {
                        kind: ImportItemKind::NativeRule,
                        id: id.clone(),
                        local_label: local.clone(),
                        incoming_label: incoming,
                    },
                );
            } else if labels.len() > 1 {
                push_conflict(
                    &mut conflicts,
                    &mut keys,
                    ImportConflict {
                        kind: ImportItemKind::NativeRule,
                        id: id.clone(),
                        local_label: incoming,
                        incoming_label: labels[1].clone(),
                    },
                );
            }
        }

        // A module is atomic: a local collision inside its contents must block
        // the whole file rather than producing a half-merged configuration.
        for module in &modules {
            let Some(fragment) = &module.data else {
                continue;
            };
            let native_hit = fragment.native_rules.iter().find_map(|rule| {
                local_native_labels
                    .get(&rule.id)
                    .map(|label| (rule.id.clone(), label.clone()))
            });
            if let Some((_id, local_label)) =
                first_item_collision(&fragment.items, &local_item_labels).or(native_hit)
            {
                push_conflict(
                    &mut conflicts,
                    &mut keys,
                    ImportConflict {
                        kind: ImportItemKind::Module,
                        id: module.file.clone(),
                        local_label,
                        incoming_label: module.file.clone(),
                    },
                );
            }
        }

        Ok(ImportPreview {
            items: document.items,
            native_rules: document.native_rules,
            modules,
            conflicts,
        })
    }

    /// Merge only selected, conflict-free entries into a fresh clone.
    pub fn apply_import_selection(
        &self,
        preview: &ImportPreview,
        selected_items: &HashSet<String>,
        selected_native: &HashSet<String>,
        selected_modules: &HashSet<String>,
    ) -> ImportApplyResult {
        self.apply_import_selection_in(
            preview,
            selected_items,
            selected_native,
            selected_modules,
            default_config_path().parent().unwrap(),
        )
    }

    /// Like [`Self::apply_import_selection`], loading any not-yet-reviewed
    /// selected module relative to `root`.
    pub fn apply_import_selection_in(
        &self,
        preview: &ImportPreview,
        selected_items: &HashSet<String>,
        selected_native: &HashSet<String>,
        selected_modules: &HashSet<String>,
        root: &Path,
    ) -> ImportApplyResult {
        let mut next = self.clone();
        let mut item_ids = HashSet::new();
        let mut item_labels = HashMap::new();
        collect_item_ids(&next.core.items, &mut item_ids, &mut item_labels);
        let mut native_ids = HashSet::new();
        let mut native_labels = HashMap::new();
        for rule in &next.core.native_rules {
            native_ids.insert(rule.id.clone());
            native_labels
                .entry(rule.id.clone())
                .or_insert_with(|| native_label(rule));
        }
        let mut module_files: HashSet<String> = next
            .imports
            .iter()
            .map(|module| module.file.to_lowercase())
            .collect();
        for module in &next.imports {
            if let Some(fragment) = &module.data {
                collect_item_ids(&fragment.items, &mut item_ids, &mut item_labels);
                for rule in &fragment.native_rules {
                    native_ids.insert(rule.id.clone());
                    native_labels
                        .entry(rule.id.clone())
                        .or_insert_with(|| native_label(rule));
                }
            }
        }

        let mut skipped_conflicts = Vec::new();
        let mut skipped_keys = HashSet::new();
        let mut added_items = 0;
        for item in &preview.items {
            if !selected_items.contains(&item.id) {
                continue;
            }
            let mut children = Vec::new();
            walk_items(std::slice::from_ref(item), &mut |child| {
                children.push((child.id.clone(), item_label(child)));
            });
            let mut conflicts = Vec::new();
            for (id, label) in &children {
                if let Some(conflict) = preview_conflict(preview, ImportItemKind::CustomItem, id) {
                    conflicts.push(conflict);
                } else if item_ids.contains(id) {
                    conflicts.push(ImportConflict {
                        kind: ImportItemKind::CustomItem,
                        id: id.clone(),
                        local_label: item_labels.get(id).cloned().unwrap_or_default(),
                        incoming_label: label.clone(),
                    });
                }
            }
            let mut first_labels: HashMap<String, String> = HashMap::new();
            for (id, label) in &children {
                if let Some(first) = first_labels.get(id) {
                    conflicts.push(ImportConflict {
                        kind: ImportItemKind::CustomItem,
                        id: id.clone(),
                        local_label: first.clone(),
                        incoming_label: label.clone(),
                    });
                } else {
                    first_labels.insert(id.clone(), label.clone());
                }
            }
            if conflicts.is_empty() {
                next.core.items.push(item.clone());
                for (id, label) in children {
                    item_ids.insert(id.clone());
                    item_labels.entry(id).or_insert(label);
                }
                added_items += 1;
            } else {
                for conflict in conflicts {
                    push_conflict(&mut skipped_conflicts, &mut skipped_keys, conflict);
                }
            }
        }

        let mut added_native_rules = 0;
        for rule in &preview.native_rules {
            if !selected_native.contains(&rule.id) {
                continue;
            }
            let mut conflict = preview_conflict(preview, ImportItemKind::NativeRule, &rule.id);
            if conflict.is_none() && native_ids.contains(&rule.id) {
                conflict = Some(ImportConflict {
                    kind: ImportItemKind::NativeRule,
                    id: rule.id.clone(),
                    local_label: native_labels.get(&rule.id).cloned().unwrap_or_default(),
                    incoming_label: native_label(rule),
                });
            }
            if let Some(conflict) = conflict {
                push_conflict(&mut skipped_conflicts, &mut skipped_keys, conflict);
                continue;
            }
            next.core.native_rules.push(rule.clone());
            native_ids.insert(rule.id.clone());
            native_labels.insert(rule.id.clone(), native_label(rule));
            added_native_rules += 1;
        }

        let mut added_modules = 0;
        for module in &preview.modules {
            if !selected_modules.contains(&module.file) {
                continue;
            }
            let mut conflict = preview_conflict(preview, ImportItemKind::Module, &module.file);
            if conflict.is_none() && module_files.contains(&module.file.to_lowercase()) {
                conflict = Some(ImportConflict {
                    kind: ImportItemKind::Module,
                    id: module.file.clone(),
                    local_label: module.file.clone(),
                    incoming_label: module.file.clone(),
                });
            }
            if let Some(conflict) = conflict {
                push_conflict(&mut skipped_conflicts, &mut skipped_keys, conflict);
                continue;
            }
            let mut data = module.data.clone();
            if data.is_none() && module.enabled {
                data = match module.read(root) {
                    Ok(fragment) => Some(Arc::new(fragment)),
                    Err(_) => {
                        push_conflict(
                            &mut skipped_conflicts,
                            &mut skipped_keys,
                            ImportConflict {
                                kind: ImportItemKind::Module,
                                id: module.file.clone(),
                                local_label: String::new(),
                                incoming_label: module.file.clone(),
                            },
                        );
                        continue;
                    }
                };
            }
            if let Some(conflict) =
                module_content_conflict(&module.file, data.as_deref(), &item_labels, &native_labels)
            {
                push_conflict(&mut skipped_conflicts, &mut skipped_keys, conflict);
                continue;
            }
            if let Some(fragment) = &data {
                collect_item_ids(&fragment.items, &mut item_ids, &mut item_labels);
                for rule in &fragment.native_rules {
                    native_ids.insert(rule.id.clone());
                    native_labels
                        .entry(rule.id.clone())
                        .or_insert_with(|| native_label(rule));
                }
            }
            module_files.insert(module.file.to_lowercase());
            next.imports.push(MenuModule {
                file: module.file.clone(),
                enabled: module.enabled,
                data,
            });
            added_modules += 1;
        }

        ImportApplyResult {
            next,
            added_items,
            added_native_rules,
            added_modules,
            skipped_conflicts,
        }
    }
}

#[cfg(test)]
mod tests;
