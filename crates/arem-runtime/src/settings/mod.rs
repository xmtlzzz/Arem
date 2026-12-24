use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use arem_core::{
    AremConfig, ItemAction, MenuItemRule, UiLocale, default_config_path,
    default_nilesoft_config_for,
};
use serde::{Deserialize, Serialize};

use crate::message::{RuntimeMessage, RuntimeText as Text};
mod history;
mod modules;
pub use history::History;
pub use modules::{ImportApplyResult, ImportConflict, ImportItemKind, ImportPreview, MenuModule};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub folders: std::sync::Arc<crate::folders::Index>,
    pub imports: Vec<MenuModule>,
    pub core: AremConfig,
    pub appearance: Appearance,
    pub subtitles: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuDensity {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

impl MenuDensity {
    pub fn is_standard(&self) -> bool {
        *self == Self::Standard
    }

    /// Logical row-height delta relative to `Appearance::item_height`.
    pub fn row_height_delta(self) -> f32 {
        match self {
            Self::Compact => -4.0,
            Self::Standard => 0.0,
            Self::Comfortable => 4.0,
        }
    }

    /// Default vertical gap between menu rows in logical pixels.
    pub fn default_row_gap(self) -> f32 {
        match self {
            Self::Compact => 1.0,
            Self::Standard => 2.0,
            Self::Comfortable => 4.0,
        }
    }
}

pub const DEFAULT_SUBMENU_DELAY_MS: u32 = 150;
pub const MAX_SUBMENU_DELAY_MS: u32 = 600;

fn default_submenu_delay_ms() -> u32 {
    DEFAULT_SUBMENU_DELAY_MS
}

fn is_default_submenu_delay_ms(delay: &u32) -> bool {
    *delay == DEFAULT_SUBMENU_DELAY_MS
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon_pack: String,
    pub icon_variant: IconVariant,
    pub icon_size: u8,
    pub opacity: Option<f32>,
    pub corner_radius: Option<f32>,
    pub item_height: f32,
    pub menu_max_width: f32,
    pub shadow: bool,
    /// Opt-in display density (`compact` / `standard` / `comfortable`).
    #[serde(default, skip_serializing_if = "MenuDensity::is_standard")]
    pub density: MenuDensity,
    /// Mouse hover delay before expanding a submenu (`0..=600 ms`). Keyboard always expands immediately.
    #[serde(
        default = "default_submenu_delay_ms",
        skip_serializing_if = "is_default_submenu_delay_ms"
    )]
    pub submenu_delay_ms: u32,
    /// Optional vertical row spacing override in logical pixels (`0.0..=8.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_spacing: Option<f32>,
    /// Opt-in multi-source icon breakdown and missing-icon preview in Studio.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icon_source_preview: bool,
}

impl Appearance {
    /// Effective row height after applying display density and clamping to readable bounds.
    pub fn effective_item_height(&self) -> f32 {
        (self.item_height + self.density.row_height_delta()).clamp(24.0, 56.0)
    }

    /// Effective vertical spacing between menu rows in logical pixels.
    pub fn effective_row_gap(&self) -> f32 {
        self.row_spacing
            .unwrap_or_else(|| self.density.default_row_gap())
            .clamp(0.0, 8.0)
    }

    /// Effective mouse hover expand delay in milliseconds (`0..=600`).
    pub fn effective_submenu_delay_ms(&self) -> u32 {
        self.submenu_delay_ms.min(MAX_SUBMENU_DELAY_MS)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconVariant {
    #[default]
    Auto,
    Light,
    Dark,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            icon_pack: String::new(),
            icon_variant: IconVariant::Auto,
            icon_size: 16,
            opacity: None,
            corner_radius: None,
            item_height: 32.0,
            menu_max_width: 432.0,
            shadow: true,
            density: MenuDensity::Standard,
            submenu_delay_ms: DEFAULT_SUBMENU_DELAY_MS,
            row_spacing: None,
            icon_source_preview: false,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AppFields {
    imports: Vec<MenuModule>,
    #[serde(rename = "theme")]
    appearance: Appearance,
    subtitles: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::preset(UiLocale::ZhCn)
    }
}

impl Settings {
    pub fn preset(locale: UiLocale) -> Self {
        fn set_app_icons(rules: &mut [MenuItemRule]) {
            for rule in rules {
                if matches!(rule.action, Some(ItemAction::Launch { .. })) {
                    rule.icon = Some("auto".into());
                }
                set_app_icons(&mut rule.children);
            }
        }
        let mut core = default_nilesoft_config_for(locale);
        set_app_icons(&mut core.items);
        Self {
            core,
            folders: Default::default(),
            imports: Vec::new(),
            appearance: Appearance::default(),
            subtitles: BTreeMap::new(),
        }
    }

    /// Explicit new-document defaults for first launch and Studio's reset command.
    /// Deserialization and error recovery keep the conservative GPUI default.
    pub fn new_config(locale: UiLocale) -> Self {
        let mut settings = Self::preset(locale);
        settings.core.behavior.native_renderer = arem_core::NativeRendererMode::Enabled;
        settings.core.theme.follow_system_font_size = true;
        settings
    }

    pub fn load() -> Result<Self, RuntimeMessage> {
        Self::read_file(&default_config_path(), true)
    }

    pub fn read_file(path: &std::path::Path, allow_missing: bool) -> Result<Self, RuntimeMessage> {
        match fs::read_to_string(path) {
            Ok(text) => {
                Self::from_toml_in(&text, path.parent().unwrap_or(std::path::Path::new(".")))
            }
            Err(err) if allow_missing && err.kind() == io::ErrorKind::NotFound => {
                // Older versions omitted native_renderer when saving GPUI.
                Ok(Self::new_config(UiLocale::ZhCn))
            }
            Err(err) => Err(err.to_string().into()),
        }
        .map_err(|err| {
            RuntimeMessage::bilingual(|locale| format!("{}\n{}", path.display(), err.get(locale)))
        })
    }

    pub fn from_toml(text: &str) -> Result<Self, RuntimeMessage> {
        Self::from_toml_in(text, default_config_path().parent().unwrap())
    }

    pub(crate) fn from_toml_in(text: &str, root: &std::path::Path) -> Result<Self, RuntimeMessage> {
        let core = AremConfig::from_toml_str(text).map_err(|err| err.to_string())?;
        validate_rules(&core)?;
        let fields: AppFields = toml::from_str(text).map_err(|err| err.to_string())?;
        let appearance = fields.appearance;
        let dimensions = [
            core.theme.font_size,
            core.theme.min_width,
            appearance.item_height,
            appearance.menu_max_width,
        ];
        if dimensions
            .into_iter()
            .chain(appearance.opacity)
            .chain(appearance.corner_radius)
            .chain(appearance.row_spacing)
            .any(|metric| !metric.is_finite())
        {
            return Err(Text::InvalidThemeNumbers.into());
        }
        let mut settings = Self {
            core,
            folders: Default::default(),
            imports: fields.imports,
            appearance,
            subtitles: fields.subtitles,
        };
        settings.load_modules(root)?;
        Ok(settings)
    }

    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        // The existing core reader ignores the Studio fields in the same document.
        let mut config = toml::Table::try_from(&self.core)?;
        if !self.imports.is_empty() {
            config.insert("imports".into(), toml::Value::try_from(&self.imports)?);
        }
        if let Some(toml::Value::Table(theme)) = config.get_mut("theme") {
            theme.extend(toml::Table::try_from(&self.appearance)?);
        }
        if !self.subtitles.is_empty() {
            config.insert("subtitles".into(), toml::Value::try_from(&self.subtitles)?);
        }
        toml::to_string_pretty(&config)
    }

    pub fn reset_theme_and_interaction(&mut self) {
        self.core.theme = arem_core::ThemeConfig::from_preset(arem_core::ThemePreset::NilesoftDark);
        self.core.theme.follow_system_font_size = true;
        self.appearance = Appearance::default();
    }

    pub fn save(&self) -> Result<Option<String>, String> {
        self.save_at(&default_config_path())
    }

    fn save_at(&self, path: &std::path::Path) -> Result<Option<String>, String> {
        validate_rules(&self.core)?;
        let text = self.to_toml().map_err(|err| err.to_string())?;
        let parent = path
            .parent()
            .expect("default config has a parent directory");
        self.check_modules_before_save(parent)?;
        self.save_with_history(path, &text)
    }
}

const LOW_INTEGRITY_WRITE_HINT: &str = "当前进程处于 Windows 低完整性级别 (Low Integrity Level)，系统禁止写入配置目录；请使用独立构建目录（如 scripts/dev-studio.ps1 或设置 CARGO_TARGET_DIR）重新运行，或清除可执行文件的 Low 完整性标签。 / Running at Windows Low Integrity Level blocks writing to %APPDATA%\\Arem; build/run with an external CARGO_TARGET_DIR (e.g. scripts/dev-studio.ps1) or clear the Low integrity label.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteStage {
    Prepare,
    Replace,
}

impl WriteStage {
    fn description(self) -> &'static str {
        match self {
            Self::Prepare => "failed to prepare temporary file",
            Self::Replace => "failed to replace target file",
        }
    }
}

fn is_access_denied(err: &io::Error) -> bool {
    err.raw_os_error() == Some(5) || err.kind() == io::ErrorKind::PermissionDenied
}

fn format_write_error(
    path: &std::path::Path,
    stage: WriteStage,
    err: &io::Error,
    low_integrity: bool,
) -> String {
    let mut message = format!("{}\n{}: {err}", path.display(), stage.description());
    if low_integrity && is_access_denied(err) {
        message.push('\n');
        message.push_str(LOW_INTEGRITY_WRITE_HINT);
    }
    message
}

fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap();
    let save = || -> Result<(), (WriteStage, io::Error)> {
        fs::create_dir_all(parent).map_err(|err| (WriteStage::Prepare, err))?;
        let (temp, mut file) = loop {
            let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let temp = parent.join(format!(".arem-studio-{}-{serial}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(file) => break (temp, file),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err((WriteStage::Prepare, err)),
            }
        };
        let written = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|err| (WriteStage::Prepare, err));
        drop(file);
        let result = written.and_then(|()| {
            replace_file(&temp, path, bytes).map_err(|err| (WriteStage::Replace, err))
        });
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    };
    save().map_err(|(stage, err)| {
        let low_integrity = is_access_denied(&err) && arem_win::is_low_integrity_process();
        format_write_error(path, stage, &err, low_integrity)
    })
}

#[cfg(not(windows))]
fn replace_file(temp: &std::path::Path, path: &std::path::Path, _bytes: &[u8]) -> io::Result<()> {
    fs::rename(temp, path)
}

#[cfg(windows)]
fn replace_file(temp: &std::path::Path, path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    use std::thread;
    use std::time::Duration;

    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    const BACKOFF_MS: [u64; 6] = [15, 30, 50, 80, 120, 180];

    // A directory target (for example a failed backup path) is never replaceable.
    // Fail immediately without retries or in-place fallback.
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot replace a directory",
        ));
    }

    let clear_readonly = || {
        if let Ok(meta) = fs::symlink_metadata(path)
            && meta.file_type().is_file()
            && meta.permissions().readonly()
        {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = fs::set_permissions(path, permissions);
        }
    };

    let mut last_err = None;
    for attempt in 0..=BACKOFF_MS.len() {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(BACKOFF_MS[attempt - 1]));
        }
        match fs::rename(temp, path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                let code = err.raw_os_error().unwrap_or_default();
                if !matches!(code, ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION) {
                    return Err(err);
                }
                clear_readonly();
                last_err = Some(err);
            }
        }
    }

    let err = last_err.expect("at least one rename attempt failed");
    if err.raw_os_error() == Some(ACCESS_DENIED)
        && fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
    {
        // A reader may hold the target without FILE_SHARE_DELETE. Overwrite in place
        // as a last resort; a genuine ACL denial fails to open and is propagated.
        let fallback = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.sync_all()
            });
        return match fallback {
            Ok(()) => {
                let _ = fs::remove_file(temp);
                Ok(())
            }
            Err(fallback_err) => Err(fallback_err),
        };
    }
    Err(err)
}

fn validate_rules(core: &AremConfig) -> Result<(), String> {
    modules::items_in(&core.items, &mut |item| {
        if let Some(action) = &item.action {
            crate::folders::validate(action)
                .map_err(|e| format!("{} / {}: {e}", item.id, item.title))?;
            action
                .validate_creation()
                .map_err(|e| format!("{} / {}: {e}", item.id, item.title))?;
        }
        Ok(())
    })?;
    for quick in &core.quick_actions {
        if let arem_core::QuickActionTarget::Custom(action) = &quick.target {
            crate::folders::validate(action).map_err(|e| format!("{}: {e}", quick.id))?;
            action
                .validate_creation()
                .map_err(|e| format!("{}: {e}", quick.id))?;
        }
    }
    for rule in &core.native_rules {
        arem_core::validate_native_find(&rule.find)
            .map_err(|e| format!("{} / find: {e}", rule.id))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_install_uses_native_but_existing_files_keep_their_mode() {
        use arem_core::NativeRendererMode::{Enabled, Off, TrialLocalFiles};
        let dir = std::env::temp_dir().join(format!("arem-first-run-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        assert!(Settings::read_file(&path, false).is_err());
        let mut fresh = Settings::read_file(&path, true).unwrap();
        assert!(!path.exists());
        assert_eq!(fresh, Settings::new_config(UiLocale::ZhCn));
        assert_eq!(
            Settings::new_config(UiLocale::EnUs)
                .core
                .behavior
                .native_renderer,
            Enabled
        );
        assert_eq!(fresh.core.behavior.native_renderer, Enabled);
        for mode in [Enabled, TrialLocalFiles, Off] {
            fresh.core.behavior.native_renderer = mode;
            fs::write(&path, fresh.to_toml().unwrap()).unwrap();
            let loaded = Settings::read_file(&path, true).unwrap();
            assert_eq!(loaded.core.behavior.native_renderer, mode);
        }
        for text in ["", "[behavior]\n", "[behavior]\nnative_renderer = \"off\""] {
            fs::write(&path, text).unwrap();
            assert_eq!(
                Settings::read_file(&path, true)
                    .unwrap()
                    .core
                    .behavior
                    .native_renderer,
                Off
            );
        }
        fs::write(&path, "[behavior").unwrap();
        assert!(Settings::read_file(&path, true).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn preset_uses_app_icons_and_loading_preserves_explicit_icons() {
        let mut settings = Settings::preset(UiLocale::EnUs);
        for id in ["terminal-folder", "terminal-here", "vscode"] {
            let rule = settings
                .core
                .items
                .iter_mut()
                .find(|rule| rule.id == id)
                .unwrap();
            assert_eq!(rule.icon.as_deref(), Some("auto"));
            rule.icon = Some("folder".into());
        }
        assert_eq!(
            Settings::from_toml(&settings.to_toml().unwrap()).unwrap(),
            settings
        );
    }

    #[test]
    fn studio_settings_round_trip_in_a_core_compatible_document() {
        let mut settings = Settings::default();
        settings.appearance.opacity = Some(0.81);
        settings.appearance.corner_radius = Some(0.0);
        settings.appearance.menu_max_width = 510.0;
        settings.appearance.icon_pack = "Ocean".into();
        settings.appearance.icon_variant = IconVariant::Light;
        settings.appearance.icon_size = 18;
        settings
            .subtitles
            .insert("terminal-here".into(), "@sel.dir".into());
        let text = settings.to_toml().unwrap();
        assert_eq!(Settings::from_toml(&text).unwrap(), settings);
        assert_eq!(AremConfig::from_toml_str(&text).unwrap(), settings.core);
    }

    #[test]
    fn fresh_configs_and_theme_resets_follow_system_font_size() {
        let fresh = Settings::new_config(UiLocale::ZhCn);
        assert!(fresh.core.theme.follow_system_font_size);
        let mut reset = Settings::preset(UiLocale::ZhCn);
        assert!(!reset.core.theme.follow_system_font_size);
        reset.reset_theme_and_interaction();
        assert!(reset.core.theme.follow_system_font_size);
        let legacy = Settings::from_toml("[theme]\nfont_size = 15.0").unwrap();
        assert!(!legacy.core.theme.follow_system_font_size);
    }

    #[test]
    fn write_error_diagnostics_distinguish_stage_and_low_integrity() {
        let path = std::path::Path::new(r"C:\Users\demo\AppData\Roaming\Arem\config.toml");
        let denied = io::Error::from_raw_os_error(5);
        let denied_kind = io::Error::new(io::ErrorKind::PermissionDenied, "denied");
        let other = io::Error::from_raw_os_error(32);

        let prepare = format_write_error(path, WriteStage::Prepare, &denied, true);
        assert!(prepare.contains(r"C:\Users\demo\AppData\Roaming\Arem\config.toml"));
        assert!(prepare.contains("prepare temporary file"));
        assert!(prepare.contains("os error 5"));
        assert!(prepare.contains("Low Integrity Level"));
        assert!(prepare.contains("CARGO_TARGET_DIR"));

        let replace = format_write_error(path, WriteStage::Replace, &denied_kind, true);
        assert!(replace.contains("replace target file"));
        assert!(replace.contains("Low Integrity Level"));
        assert!(replace.contains("scripts/dev-studio.ps1"));

        let no_low_integrity = format_write_error(path, WriteStage::Replace, &denied, false);
        assert!(!no_low_integrity.contains("Low Integrity Level"));
        assert!(!no_low_integrity.contains("CARGO_TARGET_DIR"));

        let other_error = format_write_error(path, WriteStage::Prepare, &other, true);
        assert!(!other_error.contains("Low Integrity Level"));
        assert!(!other_error.contains("CARGO_TARGET_DIR"));
    }
}
