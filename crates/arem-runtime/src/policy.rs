//! Renderer-neutral menu policy: enablement, exclusions and bypass keys.
//!
//! Both the GPUI dispatcher and the Win32-only runtime consult this exact type,
//! so a bypass decision never depends on which renderer happens to be loaded.

use std::sync::Arc;

use arem_core::{BehaviorConfig, EscapeKey, IconSkipManifest, MenuContext, QuickActionTarget};

use crate::settings::Settings;

/// Immutable policy snapshot published whenever settings change.
pub struct MenuPolicy {
    pub enabled: bool,
    pub settings: Arc<Settings>,
    pub behavior: BehaviorConfig,
    pub lazy_submenus: bool,
    pub icon_skip: Option<IconSkipManifest>,
}

impl MenuPolicy {
    pub fn new(settings: &Settings, generation: u64) -> Self {
        Self::from_shared(Arc::new(settings.clone()), generation)
    }

    pub(crate) fn from_shared(settings: Arc<Settings>, generation: u64) -> Self {
        let icon_pack_active = !settings.appearance.icon_pack.trim().is_empty();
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
}
