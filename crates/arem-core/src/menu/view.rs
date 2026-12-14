//! Renderer-agnostic presentation contract shared by GPUI and Win32 menu surfaces.
//!
//! Both renderers consume [`MenuView`] derived from [`MenuEngine::resolve`] so rule matching,
//! enabled/checked states, icon references, quick-bar buttons, deferred submenus, and action
//! identities stay in one place without duplicating the rule engine.

use crate::config::ItemAction;
use crate::context::MenuIconData;

use super::{
    ResolvedAction, ResolvedEntry, ResolvedMenu, ResolvedOrigin, ResolvedQuickAction,
    ResolvedSubMenu,
};

/// Provenance category of a rendered menu icon (shared across GPUI, Win32, and Studio preview).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconSourceKind {
    /// Icon supplied by an active user icon pack (`%APPDATA%\Arem\icons\<pack>`).
    IconPack,
    /// Explicit local image/icon file path referenced by a rule.
    CustomFile,
    /// Automatically extracted executable icon from a custom `Launch` target.
    AppInferred,
    /// Captured Explorer native `HMENU` bitmap.
    Native,
    /// Bundled Arem semantic built-in SVG/glyph icon.
    BuiltIn,
    /// No icon resolved.
    None,
}

/// Icon reference resolved with the same precedence across GPUI and Win32 renderers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuIconRef {
    /// Semantic or icon-pack key (explicit icon, native verb fallback, or `"folder"` for submenus).
    pub key: Option<String>,
    /// Captured Explorer RGBA bitmap when present.
    pub native: Option<MenuIconData>,
    /// Executable path hint when a custom `Launch` action requests automatic executable icon lookup.
    pub launch_program: Option<String>,
}

impl MenuIconRef {
    /// Returns `true` when `key` looks like an explicit filesystem icon path rather than a semantic key.
    pub fn is_file_path(key: &str) -> bool {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        trimmed.contains('\\')
            || trimmed.contains('/')
            || trimmed.contains(':')
            || lower.ends_with(".ico")
            || lower.ends_with(".png")
            || lower.ends_with(".svg")
            || lower.ends_with(".exe")
            || lower.ends_with(".dll")
    }

    /// Classifies the primary icon source using the shared renderer precedence.
    pub fn source_kind(&self, pack_has_key: bool, custom_file_valid: bool) -> IconSourceKind {
        let key = self.key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        if let Some(key) = key {
            if Self::is_file_path(key) {
                if custom_file_valid {
                    return IconSourceKind::CustomFile;
                }
            } else if !key.eq_ignore_ascii_case("auto") && pack_has_key {
                return IconSourceKind::IconPack;
            }
        }
        if self
            .launch_program
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
        {
            return IconSourceKind::AppInferred;
        }
        if self.native.is_some() {
            return IconSourceKind::Native;
        }
        if let Some(key) = key
            && !key.eq_ignore_ascii_case("auto")
            && !Self::is_file_path(key)
        {
            return IconSourceKind::BuiltIn;
        }
        IconSourceKind::None
    }
}

/// Action dispatch identity decoupled from executable command strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuCommandRef {
    /// Native Explorer `HMENU` command ID and optional canonical verb.
    Native {
        command_id: u32,
        verb: Option<String>,
    },
    /// Custom Arem rule ID (resolved against the active [`ResolvedMenu`] on activation).
    Custom { rule_id: String },
}

impl MenuCommandRef {
    pub fn from_origin(origin: &ResolvedOrigin) -> Self {
        match origin {
            ResolvedOrigin::Native { command_id, verb } => Self::Native {
                command_id: *command_id,
                verb: verb.clone(),
            },
            ResolvedOrigin::Custom { rule_id, .. } => Self::Custom {
                rule_id: rule_id.clone(),
            },
        }
    }
}

/// One activatable command registered in [`MenuView::actions`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuActionBinding {
    pub id: String,
    pub title: String,
    pub command: MenuCommandRef,
    pub from_quick_bar: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuQuickButton {
    pub id: String,
    pub title: String,
    pub icon: MenuIconRef,
    pub enabled: bool,
    pub command: Option<MenuCommandRef>,
    /// Zero-based index into [`MenuView::actions`] when enabled and invocable.
    pub binding_index: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuActionRow {
    pub id: String,
    pub title: String,
    pub icon: MenuIconRef,
    pub enabled: bool,
    pub checked: bool,
    pub command: MenuCommandRef,
    /// Zero-based index into [`MenuView::actions`] when enabled inside an active branch.
    pub binding_index: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSubMenuRow {
    pub id: String,
    pub title: String,
    pub icon: MenuIconRef,
    pub enabled: bool,
    /// Original root submenu index awaiting on-demand expansion from Explorer.
    pub deferred_index: Option<usize>,
    pub children: Vec<MenuViewItem>,
}

impl MenuSubMenuRow {
    /// Whether this submenu can be expanded by a native Win32 or GPUI surface.
    pub fn is_expandable(&self) -> bool {
        self.enabled && (!self.children.is_empty() || self.deferred_index.is_some())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuViewItem {
    Action(MenuActionRow),
    SubMenu(MenuSubMenuRow),
    Separator,
}

/// Complete renderer-agnostic presentation tree extracted from a [`ResolvedMenu`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuView {
    pub quick_actions: Vec<MenuQuickButton>,
    pub items: Vec<MenuViewItem>,
    pub search_enabled: bool,
    /// Dense table of enabled, invocable leaf & quick-bar actions.
    pub actions: Vec<MenuActionBinding>,
}

impl MenuView {
    pub fn from_resolved(menu: &ResolvedMenu) -> Self {
        let mut actions = Vec::new();
        let quick_actions = menu
            .quick_actions
            .iter()
            .map(|quick| build_quick(quick, &mut actions))
            .collect();
        let items = build_entries(&menu.entries, true, &mut actions);
        Self {
            quick_actions,
            items,
            search_enabled: menu.search_enabled,
            actions,
        }
    }

    /// Projects a dynamically loaded submenu branch into view items and appends bindings.
    pub fn project_branch(&mut self, entries: &[ResolvedEntry]) -> Vec<MenuViewItem> {
        build_entries(entries, true, &mut self.actions)
    }

    /// Resolves a Win32 one-based command ID (`0` is reserved for menu cancellation).
    pub fn binding(&self, one_based_id: usize) -> Option<&MenuActionBinding> {
        self.actions.get(one_based_id.checked_sub(1)?)
    }

    /// Looks up an activatable binding by its resolved action ID.
    pub fn find_by_action_id(&self, id: &str) -> Option<&MenuActionBinding> {
        self.actions.iter().find(|binding| binding.id == id)
    }

    /// Lists all enabled deferred submenu indices still awaiting lazy expansion.
    pub fn deferred_submenus(&self) -> Vec<usize> {
        fn collect(items: &[MenuViewItem], out: &mut Vec<usize>) {
            for item in items {
                let MenuViewItem::SubMenu(sub) = item else {
                    continue;
                };
                if !sub.enabled {
                    continue;
                }
                if let Some(index) = sub.deferred_index {
                    out.push(index);
                } else {
                    collect(&sub.children, out);
                }
            }
        }
        let mut out = Vec::new();
        collect(&self.items, &mut out);
        out
    }
}

fn is_automatic_icon(icon: Option<&str>) -> bool {
    icon.map(str::trim)
        .is_none_or(|value| value.is_empty() || value.eq_ignore_ascii_case("auto"))
}

fn action_icon_ref(action: &ResolvedAction) -> MenuIconRef {
    let native_verb = match &action.origin {
        ResolvedOrigin::Native { verb, .. } => verb.as_deref(),
        ResolvedOrigin::Custom { .. } => None,
    };
    let launch_program = match &action.origin {
        ResolvedOrigin::Custom {
            action: ItemAction::Launch { program, .. },
            ..
        } if is_automatic_icon(action.icon.as_deref()) && !program.trim().is_empty() => {
            Some(program.clone())
        }
        _ => None,
    };
    MenuIconRef {
        key: action.icon.as_deref().or(native_verb).map(str::to_owned),
        native: action.native_icon.clone(),
        launch_program,
    }
}

fn submenu_icon_ref(sub: &ResolvedSubMenu) -> MenuIconRef {
    MenuIconRef {
        key: Some(sub.icon.as_deref().unwrap_or("folder").to_owned()),
        native: sub.native_icon.clone(),
        launch_program: None,
    }
}

fn build_quick(
    quick: &ResolvedQuickAction,
    actions: &mut Vec<MenuActionBinding>,
) -> MenuQuickButton {
    let command = quick.origin.as_ref().map(MenuCommandRef::from_origin);
    let binding_index = if quick.enabled {
        command.as_ref().map(|cmd| {
            let index = actions.len();
            actions.push(MenuActionBinding {
                id: quick.id.clone(),
                title: quick.title.clone(),
                command: cmd.clone(),
                from_quick_bar: true,
            });
            index
        })
    } else {
        None
    };
    MenuQuickButton {
        id: quick.id.clone(),
        title: quick.title.clone(),
        icon: MenuIconRef {
            key: quick.icon.clone(),
            native: None,
            launch_program: None,
        },
        enabled: quick.enabled,
        command,
        binding_index,
    }
}

fn build_entries(
    entries: &[ResolvedEntry],
    active: bool,
    actions: &mut Vec<MenuActionBinding>,
) -> Vec<MenuViewItem> {
    entries
        .iter()
        .map(|entry| match entry {
            ResolvedEntry::Separator => MenuViewItem::Separator,
            ResolvedEntry::Action(action) => {
                let command = MenuCommandRef::from_origin(&action.origin);
                let binding_index = if active && action.enabled {
                    let index = actions.len();
                    actions.push(MenuActionBinding {
                        id: action.id.clone(),
                        title: action.title.clone(),
                        command: command.clone(),
                        from_quick_bar: false,
                    });
                    Some(index)
                } else {
                    None
                };
                MenuViewItem::Action(MenuActionRow {
                    id: action.id.clone(),
                    title: action.title.clone(),
                    icon: action_icon_ref(action),
                    enabled: action.enabled,
                    checked: action.checked,
                    command,
                    binding_index,
                })
            }
            ResolvedEntry::SubMenu(sub) => MenuViewItem::SubMenu(MenuSubMenuRow {
                id: sub.id.clone(),
                title: sub.title.clone(),
                icon: submenu_icon_ref(sub),
                enabled: sub.enabled,
                deferred_index: sub.deferred_index,
                children: build_entries(&sub.children, active && sub.enabled, actions),
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MenuContext, MenuEngine, NativeMenuItem, UiLocale, default_nilesoft_config_for};

    #[test]
    fn shared_view_maps_native_custom_quick_bar_and_deferred_submenus() {
        let config = default_nilesoft_config_for(UiLocale::ZhCn);
        let mut ctx = MenuContext::sample_file_for(UiLocale::ZhCn);
        ctx.native_items.push(NativeMenuItem {
            deferred: true,
            command_id: 0,
            title: "7-Zip".into(),
            raw_title: "7-Zip".into(),
            enabled: true,
            ..Default::default()
        });
        let resolved = MenuEngine::resolve(&config, &ctx, None);
        let view = MenuView::from_resolved(&resolved);

        assert_eq!(view.search_enabled, resolved.search_enabled);
        assert_eq!(view.quick_actions.len(), resolved.quick_actions.len());
        assert!(view.binding(0).is_none());

        let copy_path = view
            .find_by_action_id("copy-full-path")
            .expect("nested custom action binding");
        assert_eq!(
            copy_path.command,
            MenuCommandRef::Custom {
                rule_id: "copy-full-path".into()
            }
        );
        assert!(!copy_path.from_quick_bar);

        let deferred = view.deferred_submenus();
        assert_eq!(deferred.len(), 1);
        let deferred_row = view.items.iter().find_map(|item| match item {
            MenuViewItem::SubMenu(sub) if sub.deferred_index.is_some() => Some(sub),
            _ => None,
        });
        assert!(deferred_row.expect("deferred submenu row").is_expandable());
    }

    #[test]
    fn disabled_parent_submenu_prevents_child_action_bindings() {
        let resolved = ResolvedMenu {
            entries: vec![ResolvedEntry::SubMenu(ResolvedSubMenu {
                deferred_index: None,
                id: "disabled-group".into(),
                title: "Disabled".into(),
                icon: None,
                native_icon: None,
                enabled: false,
                children: vec![ResolvedEntry::Action(ResolvedAction {
                    id: "native:99".into(),
                    title: "Child".into(),
                    icon: None,
                    native_icon: None,
                    enabled: true,
                    checked: false,
                    origin: ResolvedOrigin::Native {
                        command_id: 99,
                        verb: None,
                    },
                    breadcrumb: Vec::new(),
                })],
            })],
            ..Default::default()
        };
        let view = MenuView::from_resolved(&resolved);
        assert!(view.actions.is_empty());
        let MenuViewItem::SubMenu(sub) = &view.items[0] else {
            panic!("expected submenu");
        };
        assert!(!sub.is_expandable());
        let MenuViewItem::Action(child) = &sub.children[0] else {
            panic!("expected child action");
        };
        assert_eq!(child.binding_index, None);
    }

    #[test]
    fn launch_actions_expose_program_hint_for_automatic_icons_only() {
        let make = |icon: Option<&str>| ResolvedAction {
            id: "term".into(),
            title: "Terminal".into(),
            icon: icon.map(str::to_owned),
            native_icon: None,
            enabled: true,
            checked: false,
            origin: ResolvedOrigin::Custom {
                rule_id: "term".into(),
                action: ItemAction::Launch {
                    program: "wt.exe".into(),
                    args: Vec::new(),
                    working_dir: None,
                    admin: false,
                    hidden: false,
                    for_each: false,
                },
            },
            breadcrumb: Vec::new(),
        };
        assert_eq!(
            action_icon_ref(&make(Some("auto")))
                .launch_program
                .as_deref(),
            Some("wt.exe")
        );
        assert_eq!(
            action_icon_ref(&make(None)).launch_program.as_deref(),
            Some("wt.exe")
        );
        assert_eq!(
            action_icon_ref(&make(Some("terminal"))).launch_program,
            None
        );
    }
}
