//! Editable configuration and TOML persistence.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AremConfig {
    pub enabled: bool,
    pub behavior: BehaviorConfig,
    pub theme: ThemeConfig,
    pub quick_actions: Vec<QuickAction>,
    pub items: Vec<MenuItemRule>,
    pub native_rules: Vec<NativeItemRule>,
}

impl Default for AremConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            behavior: BehaviorConfig::default(),
            theme: ThemeConfig::default(),
            quick_actions: Vec::new(),
            items: Vec::new(),
            native_rules: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UiLocale {
    #[default]
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    pub locale: UiLocale,
    pub escape_key: EscapeKey,
    #[serde(skip_serializing_if = "MenuScene::is_off")]
    pub menu_scene: MenuScene,
    #[serde(skip_serializing_if = "TaskbarMode::is_off")]
    pub taskbar_menu: TaskbarMode,
    /// Opt-in modifier-key taskbar groups (`Shift`/`Alt`/`Ctrl` on blank taskbar).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub taskbar_modifier_groups: bool,
    /// Read-only disk/directory file predicates in `where` expressions. Disable to
    /// short-circuit all extended file/dir probes immediately with zero disk I/O.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub file_predicates: bool,
    /// Opt-in renderer experiment. Defaults to the existing GPUI surface.
    #[serde(skip_serializing_if = "NativeRendererMode::is_off")]
    pub native_renderer: NativeRendererMode,
    pub show_quick_actions: bool,
    /// Suppress unedited root commands already available in the quick bar.
    pub compact_quick_actions: bool,
    pub show_native_items: bool,
    /// Opt-in policy for skipping Explorer bitmap/owner-draw conversion on native
    /// commands whose visual display is provably replaced by a bundled built-in icon.
    #[serde(skip_serializing_if = "IconSkipMode::is_off")]
    pub icon_skip_mode: IconSkipMode,
    /// File extensions (optional leading dot) eligible for the fast root placeholder menu.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fast_menu_extensions: Vec<String>,
    /// File extensions (optional leading dot) eligible to skip unchecked owner-draw icons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub light_icon_extensions: Vec<String>,
    /// File extensions (optional leading dot) that show a custom-first menu.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_first_extensions: Vec<String>,
    #[serde(skip_serializing_if = "crate::menu::apps::HiddenMenus::is_empty")]
    pub hidden_menus: crate::menu::apps::HiddenMenus,
    pub enable_search: bool,
    /// Executable names, matched against the source process basename.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_processes: Vec<String>,
    /// Exact class names of the top-level menu owner window.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_window_classes: Vec<String>,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            locale: UiLocale::ZhCn,
            escape_key: EscapeKey::Win,
            menu_scene: MenuScene::Off,
            taskbar_menu: TaskbarMode::Off,
            taskbar_modifier_groups: false,
            file_predicates: true,
            native_renderer: NativeRendererMode::Off,
            show_quick_actions: true,
            compact_quick_actions: false,
            show_native_items: true,
            icon_skip_mode: IconSkipMode::Off,
            fast_menu_extensions: Vec::new(),
            light_icon_extensions: Vec::new(),
            custom_first_extensions: Vec::new(),
            hidden_menus: Default::default(),
            enable_search: true,
            excluded_processes: Vec::new(),
            excluded_window_classes: Vec::new(),
        }
    }
}

/// Optional presentation of the configured Explorer menu. Shift restores its
/// original layout, unless the host has already selected Windows' native menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuScene {
    #[default]
    Off,
    Auto,
    Development,
    Daily,
    Minimal,
}

impl MenuScene {
    fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

/// Controls whether Explorer skips bitmap/owner-draw icon extraction for native
/// commands guaranteed to render with a bundled built-in icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconSkipMode {
    /// Always capture all icons (default safe baseline).
    #[default]
    Off,
    /// Compute the safe manifest and count `would_skip_builtin`, while still performing full capture.
    ObserveOnly,
    /// Skip icon bitmap/owner-draw conversion for manifest-approved built-in commands.
    Enabled,
}

impl IconSkipMode {
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarMode {
    #[default]
    Off,
    CtrlRightClick,
    RightClick,
}

impl TaskbarMode {
    fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

/// Optional Win32 native renderer. `Off` keeps the default GPUI path and never
/// serializes the key, so older configuration files remain byte-compatible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeRendererMode {
    #[default]
    Off,
    /// Limited real right-click trial: single local `.txt` file or local folder.
    TrialLocalFiles,
    /// Local filesystem scenes (any single file, folder, drive, blank
    /// folder/desktop space, and multi-selection), virtual folder contexts, and
    /// lexically validated UNC network paths. Local icon packs render natively;
    /// transparent/Acrylic/Mica themes and opacity render natively; display-time
    /// safety fallbacks remain for screen readers and unsupported scenes.
    Enabled,
}

impl NativeRendererMode {
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "heic", "avif",
];
const ARCHIVE_EXTENSIONS: &[&str] = &["zip", "rar", "7z", "tar", "gz", "bz2", "xz"];
const DOCUMENT_EXTENSIONS: &[&str] = &[
    "txt", "md", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "rtf",
];

/// Whether `extension` (without a leading dot) belongs to the static whitelist
/// of a built-in file group (`:images`, `:archives`, `:documents`), matched
/// ASCII-case-insensitively. Unknown groups never match.
pub fn extension_in_group(group: &str, extension: &str) -> bool {
    let whitelist = if group.eq_ignore_ascii_case("images") {
        IMAGE_EXTENSIONS
    } else if group.eq_ignore_ascii_case("archives") {
        ARCHIVE_EXTENSIONS
    } else if group.eq_ignore_ascii_case("documents") {
        DOCUMENT_EXTENSIONS
    } else {
        return false;
    };
    whitelist
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(extension))
}

impl BehaviorConfig {
    /// Whether `path` has one of the configured extensions or group tokens.
    ///
    /// Legacy entries are exact extensions with an optional single leading dot;
    /// matching preserves Unicode-aware case folding and never treats wildcards
    /// or paths as patterns. A leading colon selects one of the built-in,
    /// wildcard-free file groups (`:images`, `:archives`, `:documents`), matched
    /// ASCII-case-insensitively. Unknown or dotted group tokens are rejected.
    /// Windows file names cannot contain `:`, so group tokens never collide with
    /// real file extensions. The feature stays disabled while
    /// `custom_first_extensions` is empty (the default).
    pub fn custom_first_matches(&self, path: &std::path::Path) -> bool {
        let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
            return false;
        };
        if extension.is_empty() {
            return false;
        }

        // Only non-ASCII extensions need Unicode lowercasing; ASCII paths stay
        // allocation-free on the hot path.
        let extension_lower = (!extension.is_ascii()).then(|| extension.to_lowercase());

        self.custom_first_extensions.iter().any(|configured| {
            let configured = configured.trim();

            // A leading colon selects a built-in file group. Reject dotted or
            // unknown group names instead of treating them as legacy extensions.
            if let Some(group) = configured.strip_prefix(':') {
                if group.contains('.') {
                    return false;
                }
                return extension_in_group(group, extension);
            }

            // Legacy exact extension entry: optional single leading dot, no
            // wildcards, with Unicode-aware folding for non-ASCII extensions.
            let configured = configured.strip_prefix('.').unwrap_or(configured);
            if configured.is_empty()
                || configured.starts_with(':')
                || configured.contains(['*', '?'])
            {
                return false;
            }
            if configured.is_ascii() && extension_lower.is_none() {
                return configured.eq_ignore_ascii_case(extension);
            }
            let configured_lower = configured.to_lowercase();
            match extension_lower.as_deref() {
                Some(extension_lower) => configured_lower == extension_lower,
                None => configured_lower.eq_ignore_ascii_case(extension),
            }
        })
    }

    /// Whether the opt-in `:multi` token is present. Multi-selection
    /// custom-first is disabled by default and never makes `:multi` behave as
    /// a file extension or enable single-file/single-folder custom-first.
    pub fn custom_first_multi_enabled(&self) -> bool {
        self.custom_first_extensions
            .iter()
            .any(|configured| configured.trim().eq_ignore_ascii_case(":multi"))
    }

    /// Missing capture data (including older hooks) never matches an exclusion.
    pub fn excludes(&self, ctx: &crate::context::MenuContext) -> bool {
        fn listed(names: &[String], actual: &str) -> bool {
            let actual = actual.trim();
            !actual.is_empty()
                && names
                    .iter()
                    .any(|name| name.trim().eq_ignore_ascii_case(actual))
        }

        let process = ctx
            .source_process
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        listed(&self.excluded_processes, process)
            || listed(&self.excluded_window_classes, &ctx.window_class)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscapeKey {
    #[default]
    Win,
    CtrlShift,
    Shift,
    Alt,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "ThemeOverrides")]
pub struct ThemeConfig {
    pub preset: ThemePreset,
    pub backdrop: BackdropStyle,
    pub rounded_corners: bool,
    pub background: String,
    pub foreground: String,
    pub muted: String,
    pub accent: String,
    pub hover: String,
    pub border: String,
    pub font_size: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_system_font_size: bool,
    pub min_width: f32,
}

#[derive(Deserialize)]
struct ThemeOverrides {
    #[serde(default)]
    preset: ThemePreset,
    backdrop: Option<BackdropStyle>,
    rounded_corners: Option<bool>,
    background: Option<String>,
    foreground: Option<String>,
    muted: Option<String>,
    accent: Option<String>,
    hover: Option<String>,
    border: Option<String>,
    font_size: Option<f32>,
    follow_system_font_size: Option<bool>,
    min_width: Option<f32>,
}

impl From<ThemeOverrides> for ThemeConfig {
    fn from(overrides: ThemeOverrides) -> Self {
        let base = Self::from_preset(overrides.preset);
        Self {
            backdrop: overrides.backdrop.unwrap_or(base.backdrop),
            rounded_corners: overrides.rounded_corners.unwrap_or(base.rounded_corners),
            background: overrides.background.unwrap_or(base.background),
            foreground: overrides.foreground.unwrap_or(base.foreground),
            muted: overrides.muted.unwrap_or(base.muted),
            accent: overrides.accent.unwrap_or(base.accent),
            hover: overrides.hover.unwrap_or(base.hover),
            border: overrides.border.unwrap_or(base.border),
            font_size: overrides.font_size.unwrap_or(base.font_size),
            follow_system_font_size: overrides
                .follow_system_font_size
                .unwrap_or(base.follow_system_font_size),
            min_width: overrides.min_width.unwrap_or(base.min_width),
            ..base
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self::from_preset(ThemePreset::default())
    }
}

impl ThemeConfig {
    pub fn from_preset(preset: ThemePreset) -> Self {
        let (backdrop, [background, foreground, muted, accent, hover, border]) = match preset {
            ThemePreset::DarkFluent | ThemePreset::Custom => (
                BackdropStyle::Acrylic,
                [
                    "#202020", "#F5F5F5", "#AAAAAA", "#60CDFF", "#383838", "#454545",
                ],
            ),
            ThemePreset::LightFluent => (
                BackdropStyle::Mica,
                [
                    "#FAFAFA", "#202020", "#595959", "#0067C0", "#ECECEC", "#DADADA",
                ],
            ),
            ThemePreset::NilesoftDark => (
                BackdropStyle::Solid,
                [
                    "#242424", "#EFEFEF", "#B0B0B0", "#73A8FF", "#363636", "#494949",
                ],
            ),
            ThemePreset::MidnightGlass => (
                BackdropStyle::Acrylic,
                [
                    "#151927", "#EEF1FF", "#A9B3D5", "#A9A0FF", "#2A3047", "#424A66",
                ],
            ),
        };
        Self {
            preset,
            backdrop,
            rounded_corners: true,
            background: background.into(),
            foreground: foreground.into(),
            muted: muted.into(),
            accent: accent.into(),
            hover: hover.into(),
            border: border.into(),
            font_size: 14.0,
            follow_system_font_size: false,
            min_width: 256.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    DarkFluent,
    LightFluent,
    NilesoftDark,
    MidnightGlass,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropStyle {
    #[default]
    Acrylic,
    Mica,
    Transparent,
    Solid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAction {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub condition: MatchCondition,
    pub target: QuickActionTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickActionTarget {
    NativeVerb(String),
    Custom(ItemAction),
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItemRule {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub icon: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub kind: RuleKind,
    #[serde(default)]
    pub position: MenuPosition,
    #[serde(default)]
    pub condition: MatchCondition,
    pub action: Option<ItemAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<MenuItemRule>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    #[default]
    Item,
    #[serde(rename = "submenu")]
    SubMenu,
    Separator,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuPosition {
    Top,
    #[default]
    Middle,
    Bottom,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchCondition {
    /// An empty list matches all target kinds.
    pub targets: Vec<TargetKind>,
    /// If specified, every selected path must have one of these extensions.
    pub extensions: Vec<String>,
    pub selection: SelectionMode,
    pub where_expr: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    File,
    Directory,
    Background,
    Desktop,
    Taskbar,
    Drive,
    /// Non-filesystem Shell selections and folder backgrounds.
    Virtual,
    Multiple,
    #[default]
    Any,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    #[default]
    Any,
    Single,
    Multiple,
    SameExtension,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemAction {
    BrowseFolder {
        path: String,
    },
    CreateFile {
        name: String,
        #[serde(default)]
        content: String,
    },
    CreateFolder {
        name: String,
    },
    Launch {
        program: String,
        #[serde(default)]
        args: Vec<String>,
        working_dir: Option<String>,
        #[serde(default)]
        admin: bool,
        #[serde(default)]
        hidden: bool,
        #[serde(default)]
        for_each: bool,
    },
    CopyText {
        template: String,
    },
    OpenUrl {
        url: String,
    },
    ShellCommand {
        script: String,
        #[serde(default)]
        shell: ShellKind,
        #[serde(default)]
        keep_open: bool,
        #[serde(default)]
        admin: bool,
    },
    Builtin {
        command: BuiltinCommand,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellKind {
    #[default]
    #[serde(rename = "powershell")]
    PowerShell,
    Cmd,
    WindowsTerminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinCommand {
    OpenStudio,
    ReloadConfig,
    ToggleHiddenFiles,
    ToggleFileExtensions,
    ChangeExtension,
    AddFilePrefix,
    AddFileSuffix,
    ReplaceFileText,
    NumberFiles,
    CopyToFolder,
    MoveToFolder,
    OpenShortcutLocation,
    FileSha256,
    SelectAll,
    SelectNone,
    InvertSelection,
    ToggleDesktop,
    MinimizeAll,
    UndoMinimizeAll,
    CascadeWindows,
    ShowWindowsStacked,
    ShowWindowsSideBySide,
    RestartExplorer,
    CopyPaths,
    CopyPosixPaths,
    CopyFileNames,
    OpenConfigDir,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeItemRule {
    pub id: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// The canonical verb takes precedence when the shell provides one.
    pub verb: Option<String>,
    /// An exact display title, also used as a fallback for a missing verb.
    pub title: Option<String>,
    /// Optional whole-title globs on the normalized original display label.
    /// A nonempty list requires a positive match and no leading `!` veto, in
    /// addition to the legacy verb/title selector if either is specified.
    /// `*` matches any sequence, `?` one Unicode scalar. Backslash quotes
    /// `*`, `?`, `!` or another backslash. Invalid or oversized lists never match.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub find: Vec<String>,
    /// Full original parent path, from the root. Each component is a display
    /// title or "verb:NAME". Omit for all levels, use [] for root commands only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_path: Option<Vec<String>>,
    #[serde(default)]
    pub condition: MatchCondition,
    pub operation: NativeOperation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NativeOperation {
    Hide,
    Rename {
        new_title: String,
        new_icon: Option<String>,
    },
    MoveToSubmenu {
        submenu_title: String,
        submenu_icon: Option<String>,
    },
    PromoteToTop,
    PinToBottom,
    /// The original title of a unique sibling in the same section.
    PlaceBefore {
        title: String,
    },
    PlaceAfter {
        title: String,
    },
    AddSeparator {
        position: SeparatorPosition,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeparatorPosition {
    Before,
    After,
    Both,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path}: {source}")]
    ParseFile {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error(transparent)]
    Parse(#[from] toml::de::Error),
    #[error(transparent)]
    Serialize(#[from] toml::ser::Error),
}

pub fn default_config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Arem")
        .join("config.toml")
}

pub fn load_or_default() -> Result<AremConfig, ConfigError> {
    AremConfig::load_or_default()
}

pub fn load_from_path(path: impl AsRef<Path>) -> Result<AremConfig, ConfigError> {
    AremConfig::load_from_path(path)
}

pub fn save_to_path(config: &AremConfig, path: impl AsRef<Path>) -> Result<(), ConfigError> {
    config.save_to_path(path)
}

pub fn save_default(config: &AremConfig) -> Result<(), ConfigError> {
    config.save_default()
}

pub fn to_toml_pretty(config: &AremConfig) -> Result<String, ConfigError> {
    config.to_toml_pretty()
}

pub fn from_toml_str(text: &str) -> Result<AremConfig, ConfigError> {
    AremConfig::from_toml_str(text)
}

impl AremConfig {
    /// Loads the user's configuration or uses the built-in preset when there is no file.
    pub fn load_or_default() -> Result<Self, ConfigError> {
        match Self::load_from_path(default_config_path()) {
            Err(ConfigError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                Ok(crate::presets::default_nilesoft_config())
            }
            result => result,
        }
    }

    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let text = fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.into(),
            source,
        })?;
        toml::from_str(&text).map_err(|source| ConfigError::ParseFile {
            path: path.into(),
            source,
        })
    }

    pub fn save_to_path(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        let path = path.as_ref();
        let text = self.to_toml_pretty()?;
        save_atomically(path, text.as_bytes()).map_err(|source| ConfigError::Io {
            path: path.into(),
            source,
        })
    }

    pub fn save_default(&self) -> Result<(), ConfigError> {
        self.save_to_path(default_config_path())
    }

    pub fn to_toml_pretty(&self) -> Result<String, ConfigError> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn from_toml_str(text: &str) -> Result<Self, ConfigError> {
        Ok(toml::from_str(text)?)
    }
}

fn save_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let (temp, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".arem-config-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preset_round_trips_through_toml() {
        let config = crate::default_nilesoft_config();
        assert!(config.behavior.compact_quick_actions);
        let text = config.to_toml_pretty().unwrap();
        assert_eq!(AremConfig::from_toml_str(&text).unwrap(), config);
    }

    #[test]
    fn legacy_rules_and_hook_contexts_need_no_new_fields() {
        let config = AremConfig::from_toml_str(
            r#"
            [behavior]
            show_native_items = true
            [[native_rules]]
            id = "hide-copy"
            verb = "copy"
            operation = { type = "hide" }
            "#,
        )
        .unwrap();
        let ctx: crate::MenuContext =
            serde_json::from_str(r#"{"source_process":"explorer.exe"}"#).unwrap();
        assert!(ctx.window_class.is_empty());
        assert!(!config.behavior.compact_quick_actions);
        assert!(!config.behavior.excludes(&ctx));
        assert_eq!(config.native_rules[0].parent_path, None);
        assert!(config.native_rules[0].find.is_empty());
        let text = config.to_toml_pretty().unwrap();
        assert!(!text.contains("find ="));
        assert!(!text.contains("parent_path"));
        assert!(!text.contains("excluded_"));
    }

    #[test]
    fn exclusions_match_exact_executable_names_or_window_classes() {
        let config = AremConfig::from_toml_str(
            r#"
            [behavior]
            excluded_processes = [" Explorer.EXE ", ""]
            excluded_window_classes = ["Progman", " "]
            "#,
        )
        .unwrap();
        assert_eq!(
            AremConfig::from_toml_str(&config.to_toml_pretty().unwrap()).unwrap(),
            config
        );
        let mut ctx = crate::MenuContext::default();
        assert!(!config.behavior.excludes(&ctx));
        ctx.source_process = r"C:\Windows\explorer.exe".into();
        assert!(config.behavior.excludes(&ctx));
        ctx.source_process = "other-explorer.exe".into();
        ctx.window_class = "ProgmanHelper".into();
        assert!(!config.behavior.excludes(&ctx));
        ctx.window_class = "PROGMAN".into();
        assert!(config.behavior.excludes(&ctx));
    }

    #[test]
    fn partial_theme_inherits_its_preset() {
        let config =
            AremConfig::from_toml_str("[theme]\npreset = 'light_fluent'\nfont_size = 16.0")
                .unwrap();
        assert!(config.enabled);
        assert_eq!(config.theme.backdrop, BackdropStyle::Mica);
        assert_eq!(config.theme.font_size, 16.0);
        assert!(!config.theme.follow_system_font_size);
        assert_eq!(
            config.theme.background,
            ThemeConfig::from_preset(ThemePreset::LightFluent).background
        );
    }

    #[test]
    fn follow_system_font_size_is_optional_and_round_trips_only_when_enabled() {
        let legacy =
            AremConfig::from_toml_str("[theme]\npreset = 'dark_fluent'\nfont_size = 15.0").unwrap();
        assert!(!legacy.theme.follow_system_font_size);
        let legacy_text = legacy.to_toml_pretty().unwrap();
        assert!(!legacy_text.contains("follow_system_font_size"));

        let mut followed = legacy.clone();
        followed.theme.follow_system_font_size = true;
        let text = followed.to_toml_pretty().unwrap();
        assert!(text.contains("follow_system_font_size = true"));
        let parsed = AremConfig::from_toml_str(&text).unwrap();
        assert!(parsed.theme.follow_system_font_size);
        assert_eq!(parsed, followed);
        assert_eq!(parsed.theme.font_size, 15.0);
    }

    #[test]
    fn native_renderer_defaults_off_and_only_writes_the_experiment_key_when_enabled() {
        let legacy = AremConfig::from_toml_str("[behavior]\nshow_native_items = true\n").unwrap();
        assert_eq!(legacy.behavior.native_renderer, NativeRendererMode::Off);
        assert!(legacy.behavior.native_renderer.is_off());
        let text = legacy.to_toml_pretty().unwrap();
        assert!(!text.contains("native_renderer"));

        let mut trial = legacy.clone();
        trial.behavior.native_renderer = NativeRendererMode::TrialLocalFiles;
        assert!(!trial.behavior.native_renderer.is_off());
        let text = trial.to_toml_pretty().unwrap();
        assert!(text.contains("native_renderer = \"trial_local_files\""));
        assert_eq!(AremConfig::from_toml_str(&text).unwrap(), trial);
    }

    #[test]
    fn native_renderer_enabled_round_trips_without_breaking_older_values() {
        // A pre-0.2.3 file keeps its exact meaning and stays byte-clean.
        let trial =
            AremConfig::from_toml_str("[behavior]\nnative_renderer = \"trial_local_files\"\n")
                .unwrap();
        assert_eq!(
            trial.behavior.native_renderer,
            NativeRendererMode::TrialLocalFiles
        );

        let mut enabled = trial.clone();
        enabled.behavior.native_renderer = NativeRendererMode::Enabled;
        assert!(!enabled.behavior.native_renderer.is_off());
        let text = enabled.to_toml_pretty().unwrap();
        assert!(text.contains("native_renderer = \"enabled\""));
        assert!(!text.contains("trial_local_files"));
        assert_eq!(AremConfig::from_toml_str(&text).unwrap(), enabled);

        // `off` remains accepted for hand-written files even though it is never
        // written by Arem itself.
        let off = AremConfig::from_toml_str("[behavior]\nnative_renderer = \"off\"\n").unwrap();
        assert_eq!(off.behavior.native_renderer, NativeRendererMode::Off);
        assert!(!off.to_toml_pretty().unwrap().contains("native_renderer"));
    }

    #[test]
    fn popup_extension_lists_are_optional_and_round_trip_under_behavior() {
        let legacy = AremConfig::from_toml_str("[behavior]\nshow_native_items = true\n").unwrap();
        assert!(legacy.behavior.fast_menu_extensions.is_empty());
        assert!(legacy.behavior.light_icon_extensions.is_empty());
        assert!(legacy.behavior.custom_first_extensions.is_empty());
        let legacy_text = legacy.to_toml_pretty().unwrap();
        assert!(!legacy_text.contains("fast_menu_extensions"));
        assert!(!legacy_text.contains("light_icon_extensions"));
        assert!(!legacy_text.contains("custom_first_extensions"));

        let configured = AremConfig::from_toml_str(
            r#"
            [behavior]
            fast_menu_extensions = [".TXT", "md", "*.exe"]
            light_icon_extensions = [".pdf", "PNG"]
            custom_first_extensions = [".TXT", "md", "*.exe"]
            "#,
        )
        .unwrap();
        assert_eq!(
            configured.behavior.fast_menu_extensions,
            [".TXT", "md", "*.exe"]
        );
        assert_eq!(configured.behavior.light_icon_extensions, [".pdf", "PNG"]);
        assert_eq!(
            configured.behavior.custom_first_extensions,
            [".TXT", "md", "*.exe"]
        );
        let text = configured.to_toml_pretty().unwrap();
        assert!(text.contains("fast_menu_extensions"));
        assert!(text.contains("light_icon_extensions"));
        assert!(text.contains("custom_first_extensions"));
        assert_eq!(AremConfig::from_toml_str(&text).unwrap(), configured);
    }

    #[test]
    fn custom_first_matches_only_exact_file_extensions() {
        let mut behavior = BehaviorConfig::default();
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes.txt")));
        behavior.custom_first_extensions = vec![
            ".TXT".into(),
            " md ".into(),
            "*.exe".into(),
            "t?t".into(),
            "a/b".into(),
            String::new(),
            ".".into(),
        ];
        assert!(behavior.custom_first_matches(Path::new(r"C:\notes.txt")));
        assert!(behavior.custom_first_matches(Path::new(r"C:\NOTES.TXT")));
        assert!(behavior.custom_first_matches(Path::new("notes.TxT")));
        assert!(behavior.custom_first_matches(Path::new(r"C:\notes.md")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes.exe")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes.tot")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes.txt.bak")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes.")));
        assert!(!behavior.custom_first_matches(Path::new("")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\folder.txt\file")));
    }

    #[test]
    fn custom_first_groups_are_disabled_by_default() {
        let behavior = BehaviorConfig::default();
        assert!(behavior.custom_first_extensions.is_empty());
        for path in ["photo.png", "archive.zip", "document.pdf"] {
            assert!(
                !behavior.custom_first_matches(Path::new(path)),
                "default config matched {path}"
            );
        }
    }

    #[test]
    fn custom_first_groups_match_static_whitelists_case_insensitively() {
        let behavior = BehaviorConfig {
            custom_first_extensions: vec![" :IMAGES ".into()],
            ..BehaviorConfig::default()
        };
        for name in [
            "a.png", "a.JPG", "a.jpeg", "a.WebP", "a.gif", "a.bmp", "a.tif", "a.tiff", "a.heic",
            "a.avif",
        ] {
            assert!(behavior.custom_first_matches(Path::new(name)), "{name}");
        }
        for name in ["a.zip", "a.txt", "a.svg", "a", "a.", "a.png.bak"] {
            assert!(!behavior.custom_first_matches(Path::new(name)), "{name}");
        }

        let behavior = BehaviorConfig {
            custom_first_extensions: vec![":ArChIvEs".into()],
            ..BehaviorConfig::default()
        };
        for name in [
            "a.zip", "a.RAR", "a.7z", "a.tar", "a.gz", "a.bz2", "a.xz", "a.tar.gz",
        ] {
            assert!(behavior.custom_first_matches(Path::new(name)), "{name}");
        }
        for name in ["a.png", "a.txt", "a.zst", "a.tar.gz.bak"] {
            assert!(!behavior.custom_first_matches(Path::new(name)), "{name}");
        }

        let behavior = BehaviorConfig {
            custom_first_extensions: vec!["\t:DOCUMENTS ".into()],
            ..BehaviorConfig::default()
        };
        for name in [
            "a.txt", "a.MD", "a.pdf", "a.doc", "a.docx", "a.xls", "a.xlsx", "a.ppt", "a.pptx",
            "a.csv", "a.rtf",
        ] {
            assert!(behavior.custom_first_matches(Path::new(name)), "{name}");
        }
        for name in ["a.png", "a.zip", "a.json", "a.html"] {
            assert!(!behavior.custom_first_matches(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn custom_first_groups_reject_unknown_dotted_and_invalid_tokens() {
        let behavior = BehaviorConfig {
            custom_first_extensions: vec![
                ":unknown".into(),
                ":image".into(),
                ":png".into(),
                ":images.".into(),
                ":.images".into(),
                ".:images".into(),
                ":images.png".into(),
                ":documents.extra".into(),
                ":".into(),
                ": images".into(),
            ],
            ..BehaviorConfig::default()
        };
        for name in [
            "a.unknown",
            "a.image",
            "a.png",
            "a.images",
            "a.images.png",
            "a.txt",
            "a.extra",
            "a.",
            "a",
        ] {
            assert!(!behavior.custom_first_matches(Path::new(name)), "{name}");
        }

        // A plain legacy entry still matches its exact extension; the colon is
        // what opts into group syntax.
        let behavior = BehaviorConfig {
            custom_first_extensions: vec!["images".into()],
            ..BehaviorConfig::default()
        };
        assert!(behavior.custom_first_matches(Path::new("a.images")));
        assert!(!behavior.custom_first_matches(Path::new("a.png")));
    }

    #[test]
    fn custom_first_multi_is_an_explicit_opt_in_and_never_matches_extensions() {
        let default = BehaviorConfig::default();
        assert!(!default.custom_first_multi_enabled());
        for (value, expected) in [
            (":multi", true),
            (" \t:MULTI ", true),
            (":multi_unique", false),
            (":mult", false),
            ("multi", false),
            (".multi", false),
            (":multi.zip", false),
            (":folders", false),
            (":slow", false),
            ("", false),
        ] {
            let behavior = BehaviorConfig {
                custom_first_extensions: vec![value.into()],
                ..BehaviorConfig::default()
            };
            assert_eq!(behavior.custom_first_multi_enabled(), expected, "{value:?}");
        }
        let behavior = BehaviorConfig {
            custom_first_extensions: vec![":multi".into(), ".TXT".into()],
            ..BehaviorConfig::default()
        };
        assert!(behavior.custom_first_multi_enabled());
        assert!(behavior.custom_first_matches(Path::new(r"C:\notes.txt")));
        assert!(!behavior.custom_first_matches(Path::new(r"C:\notes.multi")));
        let only_multi = BehaviorConfig {
            custom_first_extensions: vec![" :MULTI ".into()],
            ..BehaviorConfig::default()
        };
        for name in ["notes.txt", "photo.png", "archive.zip", "data.multi"] {
            assert!(!only_multi.custom_first_matches(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn custom_first_groups_combine_with_legacy_extensions_and_unicode() {
        let behavior = BehaviorConfig {
            custom_first_extensions: vec![
                " :Images ".into(),
                " md ".into(),
                ".TXT".into(),
                "ä".into(),
                "\u{212A}".into(),
                "*.exe".into(),
                "t?t".into(),
            ],
            ..BehaviorConfig::default()
        };
        assert!(behavior.custom_first_matches(Path::new("photo.HEIC")));
        assert!(behavior.custom_first_matches(Path::new("notes.md")));
        assert!(behavior.custom_first_matches(Path::new("readme.TXT")));
        assert!(behavior.custom_first_matches(Path::new("datei.Ä")));
        assert!(behavior.custom_first_matches(Path::new("file.K")));
        assert!(!behavior.custom_first_matches(Path::new("notes.exe")));
        assert!(!behavior.custom_first_matches(Path::new("notes.tot")));
        assert!(!behavior.custom_first_matches(Path::new("notes.json")));
        assert!(!behavior.custom_first_matches(Path::new("notes.zip")));
    }

    #[test]
    fn saves_and_replaces_config_without_hiding_read_errors() {
        let dir = std::env::temp_dir().join(format!("arem-config-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut config = crate::default_nilesoft_config();
        config.save_to_path(&path).unwrap();
        config.enabled = false;
        config.save_to_path(&path).unwrap();
        assert_eq!(AremConfig::load_from_path(&path).unwrap(), config);
        fs::write(&path, "invalid = [").unwrap();
        assert!(matches!(
            AremConfig::load_from_path(&path),
            Err(ConfigError::ParseFile { .. })
        ));
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
