//! Renderer-neutral menu policy: enablement, exclusions and bypass keys.
//!
//! Both the GPUI dispatcher and the Win32-only runtime consult this exact type,
//! so a bypass decision never depends on which renderer happens to be loaded.

use std::sync::Arc;

use arem_core::{
    BehaviorConfig, EscapeKey, IconSkipManifest, MenuContext, MenuItemRule, NativeRendererMode,
    QuickActionTarget, RuleKind, ipc::PopupFilePolicy,
};

use crate::settings::Settings;

/// Immutable policy snapshot published whenever settings change.
pub struct MenuPolicy {
    pub enabled: bool,
    pub settings: Arc<Settings>,
    pub behavior: BehaviorConfig,
    pub lazy_submenus: bool,
    pub icon_skip: Option<IconSkipManifest>,
    pub file_policy: Option<PopupFilePolicy>,
}

impl MenuPolicy {
    pub fn new(settings: &Settings, generation: u64) -> Self {
        Self::from_shared(Arc::new(settings.clone()), generation)
    }

    pub(crate) fn from_shared(settings: Arc<Settings>, generation: u64) -> Self {
        let icon_pack_active = !settings.appearance.icon_pack.trim().is_empty();
        let file_policy = popup_file_policy(&settings);
        Self {
            enabled: settings.core.enabled,
            behavior: settings.core.behavior.clone(),
            // A non-standard quick action may depend on a nested command before
            // any branch has been opened. In that case send the complete tree.
            lazy_submenus: !settings.core.behavior.show_quick_actions
                || settings
                    .core
                    .quick_actions
                    .iter()
                    .filter(|quick| quick.enabled)
                    .all(|quick| match &quick.target {
                        QuickActionTarget::NativeVerb(verb) => matches!(
                            verb.to_ascii_lowercase().as_str(),
                            "cut" | "copy" | "paste" | "rename" | "delete" | "properties"
                        ),
                        _ => true,
                    }),
            icon_skip: IconSkipManifest::build(&settings.core, generation, icon_pack_active, false),
            file_policy,
            settings,
        }
    }

    pub fn fallback(&self, context: &MenuContext) -> Option<&'static str> {
        if !self.enabled {
            return Some("Arem is disabled");
        }
        if self.behavior.excludes(context) {
            return Some("The source process or window is excluded");
        }
        let pressed = match self.behavior.escape_key {
            EscapeKey::Win => context.win_down,
            EscapeKey::CtrlShift => context.ctrl_down && context.shift_down,
            EscapeKey::Shift => context.shift_down,
            EscapeKey::Alt => context.alt_down,
            EscapeKey::None => false,
        };
        pressed.then_some("The native menu bypass key is pressed")
    }
}

fn popup_file_policy(settings: &Settings) -> Option<PopupFilePolicy> {
    let behavior = &settings.core.behavior;
    if behavior.fast_menu_extensions.is_empty() && behavior.light_icon_extensions.is_empty() {
        return None;
    }
    if behavior.native_renderer != NativeRendererMode::Enabled || !behavior.show_native_items {
        return None;
    }
    let fast_menu_extensions = if behavior.fast_menu_extensions.is_empty() {
        Vec::new()
    } else {
        let expanded = settings.expanded();
        if has_enabled_custom_items(&expanded.core.items) {
            sanitize_extensions(&behavior.fast_menu_extensions)
                .into_iter()
                .filter(|extension| {
                    // Reuse the custom-first matcher with a synthetic filename so
                    // extensions owned by that menu never use the fast placeholder.
                    let virtual_name = format!("arem-popup.{extension}");
                    !behavior.custom_first_matches(std::path::Path::new(&virtual_name))
                })
                .collect()
        } else {
            Vec::new()
        }
    };
    let light_icon_extensions = sanitize_extensions(&behavior.light_icon_extensions);
    if fast_menu_extensions.is_empty() && light_icon_extensions.is_empty() {
        None
    } else {
        Some(PopupFilePolicy {
            fast_menu_extensions,
            light_icon_extensions,
        })
    }
}

fn has_enabled_custom_items(items: &[MenuItemRule]) -> bool {
    items.iter().any(|item| {
        item.enabled
            && match item.kind {
                RuleKind::Item => item.action.is_some(),
                RuleKind::SubMenu => has_enabled_custom_items(&item.children),
                RuleKind::Separator => false,
            }
    })
}

const MAX_POPUP_EXTENSIONS: usize = 32;
const MAX_POPUP_EXTENSION_BYTES: usize = 16;

fn sanitize_extensions(configured: &[String]) -> Vec<String> {
    let mut extensions: Vec<String> = Vec::new();
    for value in configured {
        let trimmed = value.trim();
        let extension = trimmed.strip_prefix('.').unwrap_or(trimmed);
        // The allowlist also rejects wildcards, path separators and non-ASCII bytes.
        if extension.is_empty()
            || extension.len() > MAX_POPUP_EXTENSION_BYTES
            || !extension
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            continue;
        }
        let extension = extension.to_ascii_lowercase();
        if extensions.iter().any(|existing| existing == &extension) {
            continue;
        }
        extensions.push(extension);
        if extensions.len() == MAX_POPUP_EXTENSIONS {
            break;
        }
    }
    extensions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_checks_enablement_and_the_configured_combination() {
        let mut settings = Settings::default();
        let mut context = MenuContext::sample_shift_file();
        settings.core.behavior.escape_key = EscapeKey::CtrlShift;
        assert_eq!(MenuPolicy::new(&settings, 1).fallback(&context), None);
        context.ctrl_down = true;
        assert!(MenuPolicy::new(&settings, 1).fallback(&context).is_some());
        settings.core.behavior.escape_key = EscapeKey::None;
        assert_eq!(MenuPolicy::new(&settings, 1).fallback(&context), None);
        settings.core.enabled = false;
        assert!(MenuPolicy::new(&settings, 1).fallback(&context).is_some());
    }

    #[test]
    fn exclusions_are_applied_before_dispatch_and_survive_studio_round_trip() {
        let mut settings = Settings::default();
        settings
            .core
            .behavior
            .excluded_window_classes
            .push("WorkerW".into());
        settings
            .core
            .behavior
            .excluded_processes
            .push("skip.exe".into());
        let settings = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
        let policy = MenuPolicy::new(&settings, 1);
        let mut context = MenuContext::sample_file();
        assert_eq!(policy.fallback(&context), None);
        context.window_class = "WorkerW".into();
        assert!(policy.fallback(&context).is_some());
        context.window_class.clear();
        context.source_process = "skip.exe".into();
        assert!(policy.fallback(&context).is_some());
    }

    fn popup_policy_settings() -> Settings {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = NativeRendererMode::Enabled;
        settings.core.behavior.show_native_items = true;
        settings
    }

    #[test]
    fn popup_file_policy_filters_fast_extensions_claimed_by_custom_first() {
        let mut settings = popup_policy_settings();
        settings.core.behavior.fast_menu_extensions =
            vec![".TXT".into(), "md".into(), "png".into(), "log".into()];
        settings.core.behavior.custom_first_extensions = vec!["txt".into(), "png".into()];
        settings.core.behavior.light_icon_extensions =
            vec!["TXT".into(), "png".into(), "pdf".into()];

        let policy = popup_file_policy(&settings).expect("light icons keep the policy present");
        assert_eq!(policy.fast_menu_extensions, ["md", "log"]);
        assert_eq!(policy.light_icon_extensions, ["txt", "png", "pdf"]);
    }

    #[test]
    fn popup_file_policy_keeps_fast_extensions_when_custom_first_is_unset() {
        let mut settings = popup_policy_settings();
        settings.core.behavior.fast_menu_extensions = vec!["txt".into(), "md".into()];

        let policy = popup_file_policy(&settings).unwrap();
        assert_eq!(policy.fast_menu_extensions, ["txt", "md"]);
        assert!(policy.light_icon_extensions.is_empty());
    }

    #[test]
    fn popup_file_policy_falls_back_when_custom_first_claims_all_fast_extensions() {
        let mut settings = popup_policy_settings();
        settings.core.behavior.fast_menu_extensions = vec!["txt".into(), ".PNG".into()];
        settings.core.behavior.custom_first_extensions = vec!["txt".into(), "png".into()];

        assert_eq!(popup_file_policy(&settings), None);

        settings.core.behavior.light_icon_extensions = vec![".PNG".into()];
        let policy = popup_file_policy(&settings).expect("light icons remain eligible");
        assert!(policy.fast_menu_extensions.is_empty());
        assert_eq!(policy.light_icon_extensions, ["png"]);
    }
}
