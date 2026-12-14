//! Local, opt-in icon packs. Neither rule text nor expanded shell values are
//! interpreted as paths. Image loading runs on the background executor; the
//! bounded audit API is synchronous so Studio can cache and display issues.
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::{
    App, Asset, DevicePixels, Global, Image, ImageFormat, Img, RenderImage, Size, SvgRenderer,
    SvgSize, Window,
};

use super::menu_icon;
use crate::theme::ParsedTheme;
use arem_runtime::settings::Appearance;

const MAX_FILE: usize = 256 * 1024;
const MAX_PACK: usize = 8 * 1024 * 1024;
type Images = BTreeMap<String, Arc<RenderImage>>;

/// Why a pack file (or the pack itself) cannot provide a usable icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackIssueReason {
    /// The pack directory does not exist or is not a plain local directory.
    PackMissing,
    /// The pack name (or an icon file key) contains unsupported characters.
    InvalidPackName,
    /// The pack directory exists but contains no usable icon.
    EmptyPack,
    /// The file is not a decodable SVG/PNG/ICO or uses an unsupported format.
    CorruptOrUnsupportedFile,
    /// The file is a reparse point, not a regular file, or exceeds the size budget.
    OversizedOrUnsafeFile,
}

/// One unusable file discovered while auditing a pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackIconIssue {
    pub file: String,
    pub key: Option<String>,
    pub reason: PackIssueReason,
}

/// Result of scanning a pack without ever emitting a placeholder bitmap.
#[derive(Clone, Debug, Default)]
pub struct PackAudit {
    pub loaded_keys: Vec<String>,
    pub issues: Vec<PackIconIssue>,
}

#[derive(Clone, Hash, Eq, PartialEq)]
pub(crate) struct IconPack {
    name: String,
    dark: bool,
}

#[derive(Default)]
struct RecentPacks(VecDeque<IconPack>);
impl Global for RecentPacks {}

impl IconPack {
    pub fn new(appearance: &Appearance, theme: ParsedTheme) -> Option<Self> {
        let name = appearance.icon_pack.trim();
        valid_name(name).then(|| Self {
            name: name.to_owned(),
            dark: theme.dark_icons(appearance.icon_variant),
        })
    }

    pub fn reload(&self, cx: &mut App) {
        for dark in [true, false] {
            cx.remove_asset::<Self>(&Self {
                dark,
                ..self.clone()
            });
        }
        cx.refresh_windows();
    }

    pub fn images(&self, window: &mut Window, cx: &mut App) -> Option<Arc<Images>> {
        // Retain both variants of the saved and draft packs, including failed
        // loads. Editing a pack name in Studio should not grow the cache forever.
        let recent = &mut cx.default_global::<RecentPacks>().0;
        if !recent.contains(self) {
            recent.push_back(self.clone());
            if recent.len() > 4
                && let Some(old) = recent.pop_front()
            {
                cx.remove_asset::<Self>(&old);
            }
        }
        window.use_asset::<Self>(self, cx)
    }

    pub fn icon(&self, key: &str, window: &mut Window, cx: &mut App) -> Option<Img> {
        let images = self.images(window, cx)?;
        lookup(&images, key).cloned().map(menu_icon)
    }

    fn read(&self, root: &Path, renderer: &SvgRenderer) -> Images {
        self.scan(root, renderer).0
    }

    /// Scan the pack and keep only successfully decoded images. Every unusable
    /// file is reported in the audit instead of becoming a black placeholder.
    fn scan(&self, root: &Path, renderer: &SvgRenderer) -> (Images, PackAudit) {
        let mut images = Images::new();
        let mut audit = PackAudit::default();
        if !valid_name(&self.name) {
            audit.issues.push(PackIconIssue {
                file: self.name.clone(),
                key: None,
                reason: PackIssueReason::InvalidPackName,
            });
            return (images, audit);
        }
        let directory = root.join(&self.name);
        if !plain_directory(root) || !plain_directory(&directory) {
            audit.issues.push(PackIconIssue {
                file: directory.display().to_string(),
                key: None,
                reason: PackIssueReason::PackMissing,
            });
            return (images, audit);
        }
        let Ok(files) = fs::read_dir(&directory) else {
            audit.issues.push(PackIconIssue {
                file: self.name.clone(),
                key: None,
                reason: PackIssueReason::PackMissing,
            });
            return (images, audit);
        };
        let mut candidates = Vec::new();
        for file in files.take(512).flatten() {
            let display = file.file_name().to_string_lossy().into_owned();
            let name = display.to_ascii_lowercase();
            let Some((stem, extension)) = name.rsplit_once('.') else {
                continue;
            };
            let Some(rank) = ["svg", "png", "ico"]
                .iter()
                .position(|ext| *ext == extension)
            else {
                if matches!(
                    extension,
                    "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "avif" | "tif" | "tiff" | "jxl"
                ) {
                    audit.issues.push(PackIconIssue {
                        file: display,
                        key: None,
                        reason: PackIssueReason::CorruptOrUnsupportedFile,
                    });
                }
                continue;
            };
            let opposite = if self.dark { ".light" } else { ".dark" };
            if stem.ends_with(opposite) {
                continue;
            }
            let variant = if self.dark { ".dark" } else { ".light" };
            let key = stem.strip_suffix(variant).unwrap_or(stem).to_owned();
            candidates.push((
                key.clone(),
                key.as_str() == stem,
                rank,
                display,
                file.path(),
            ));
        }
        // A variant wins over the generic file, then SVG > PNG > ICO. A bad
        // file must not mask a usable lower priority replacement.
        candidates.sort_unstable();
        let mut input = 0usize;
        let mut pixels = 0usize;
        for (key, _, _, file, path) in candidates {
            if images.len() >= 128 || input >= MAX_PACK {
                break;
            }
            if !valid_name(&key) {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::InvalidPackName,
                });
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::CorruptOrUnsupportedFile,
                });
                continue;
            };
            if !meta.is_file() || reparse_point(&meta) {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::OversizedOrUnsafeFile,
                });
                continue;
            }
            if meta.len() > MAX_FILE as u64 {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::OversizedOrUnsafeFile,
                });
                continue;
            }
            let Ok(handle) = fs::File::open(&path) else {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::CorruptOrUnsupportedFile,
                });
                continue;
            };
            let mut bytes = Vec::new();
            if handle
                .take(MAX_FILE as u64 + 1)
                .read_to_end(&mut bytes)
                .is_err()
            {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::CorruptOrUnsupportedFile,
                });
                continue;
            }
            if bytes.len() > MAX_FILE {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::OversizedOrUnsafeFile,
                });
                continue;
            }
            input += bytes.len();
            if input > MAX_PACK {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::OversizedOrUnsafeFile,
                });
                continue;
            }
            let Some(image) = decode(&path, bytes, renderer) else {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::CorruptOrUnsupportedFile,
                });
                continue;
            };
            if images.contains_key(&key) {
                continue;
            }
            let decoded = image.as_bytes(0).map_or(0, <[u8]>::len);
            if pixels.saturating_add(decoded) > MAX_PACK {
                audit.issues.push(PackIconIssue {
                    file,
                    key: Some(key),
                    reason: PackIssueReason::OversizedOrUnsafeFile,
                });
                break;
            }
            pixels += decoded;
            images.insert(key, image);
        }
        audit.issues.sort_by_key(|issue| issue.file.clone());
        audit.loaded_keys = images.keys().cloned().collect();
        if images.is_empty() && audit.issues.is_empty() {
            audit.issues.push(PackIconIssue {
                file: directory.display().to_string(),
                key: None,
                reason: PackIssueReason::EmptyPack,
            });
        }
        (images, audit)
    }
}

/// Audit one pack folder. Only decodable icons appear in `loaded_keys`.
pub fn audit_pack_in(root: &Path, pack_name: &str, dark: bool) -> PackAudit {
    let pack = IconPack {
        name: pack_name.trim().to_owned(),
        dark,
    };
    let renderer = SvgRenderer::new(Arc::new(()));
    pack.scan(root, &renderer).1
}

/// Audit the pack selected by `appearance` under `%APPDATA%\Arem\icons`.
pub fn audit_pack(appearance: &Appearance, dark: bool) -> PackAudit {
    let root = arem_core::default_config_path()
        .parent()
        .unwrap_or(Path::new("."))
        .join("icons");
    audit_pack_in(&root, &appearance.icon_pack, dark)
}

impl Asset for IconPack {
    type Source = Self;
    type Output = Arc<Images>;

    fn load(pack: Self, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        cx.background_executor().spawn(async move {
            let root = arem_core::default_config_path().with_file_name("icons");
            Arc::new(pack.read(&root, &renderer))
        })
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 96
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

fn plain_directory(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| meta.is_dir() && !reparse_point(&meta))
}

#[cfg(windows)]
fn reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

#[cfg(not(windows))]
fn reparse_point(meta: &fs::Metadata) -> bool {
    meta.is_symlink()
}

fn lookup<'a>(images: &'a Images, key: &str) -> Option<&'a Arc<RenderImage>> {
    let key = key.trim().to_ascii_lowercase();
    images.get(&key).or_else(|| {
        let command = arem_core::context::native_command(&key)?;
        images.get(command.icon)
    })
}

fn decode(path: &Path, bytes: Vec<u8>, renderer: &SvgRenderer) -> Option<Arc<RenderImage>> {
    let format = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "svg" => {
            let text = std::str::from_utf8(&bytes).ok()?.to_ascii_lowercase();
            if [
                "href",
                "<!doctype",
                "<!entity",
                "<script",
                "<filter",
                "@import",
            ]
            .iter()
            .any(|token| text.contains(token))
            {
                return None;
            }
            let tree = renderer.parse_svg(&bytes).ok()?;
            let square = Size::new(DevicePixels(48), DevicePixels(48));
            return renderer
                .render_parsed(&tree, SvgSize::ExactSize(square))
                .ok();
        }
        "png" => {
            check_png(&bytes)?;
            ImageFormat::Png
        }
        "ico" => {
            check_ico(&bytes)?;
            ImageFormat::Ico
        }
        _ => return None,
    };
    Image::from_bytes(format, bytes)
        .to_image_data(renderer.clone())
        .ok()
}

// Check dimensions before asking GPUI to allocate a pixel buffer. An ICO
// directory's one-byte dimensions need not match the enclosed PNG/DIB.
fn check_png(data: &[u8]) -> Option<()> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let w = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
    ((1..=512).contains(&w) && (1..=512).contains(&h)).then_some(())
}

fn check_ico(data: &[u8]) -> Option<()> {
    if !data.starts_with(&[0, 0, 1, 0]) {
        return None;
    }
    let count = u16::from_le_bytes(data.get(4..6)?.try_into().ok()?);
    if !(1..=32).contains(&count) {
        return None;
    }
    for entry in data.get(6..6 + count as usize * 16)?.as_chunks::<16>().0 {
        let offset = u32::from_le_bytes(entry[12..].try_into().ok()?) as usize;
        let payload = data.get(offset..)?;
        if payload.starts_with(b"\x89PNG") {
            check_png(payload)?;
        } else {
            let header = u32::from_le_bytes(payload.get(..4)?.try_into().ok()?);
            let w = u32::from_le_bytes(payload.get(4..8)?.try_into().ok()?);
            let h = u32::from_le_bytes(payload.get(8..12)?.try_into().ok()?);
            if header < 40 || !(1..=256).contains(&w) || !(1..=512).contains(&h) {
                return None;
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{ThemeConfig, ThemePreset};
    use arem_runtime::settings::IconVariant;

    fn pack(dark: bool) -> IconPack {
        IconPack {
            name: "Ocean".to_owned(),
            dark,
        }
    }

    #[test]
    fn sample_pack_switches_on_background_and_defaults_to_shared_art() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/icons");
        let renderer = SvgRenderer::new(Arc::new(()));
        let light = pack(false).read(&root, &renderer);
        let dark = pack(true).read(&root, &renderer);
        assert_ne!(light["copy"].as_bytes(0), dark["copy"].as_bytes(0));
        assert_eq!(light["folder"].as_bytes(0), dark["folder"].as_bytes(0));
        assert!(Arc::ptr_eq(
            lookup(&light, "CopyAsPath").unwrap(),
            &light["copy"]
        ));
        assert!(lookup(&dark, "../copy").is_none());
        assert!(lookup(&dark, "auto").is_none());
    }

    #[test]
    fn valid_pack_names_are_single_components_and_variants_can_be_pinned() {
        for invalid in [
            "",
            ".",
            "..",
            "../a",
            "a\\b",
            "C:",
            "a.b",
            "\\server",
            "http://host",
            &"a".repeat(97),
        ] {
            assert!(!valid_name(invalid));
        }
        assert!(valid_name("蓝-2_pack"));
        let mut appearance = Appearance::default();
        for (preset, dark) in [
            (ThemePreset::LightFluent, false),
            (ThemePreset::DarkFluent, true),
        ] {
            let theme = ParsedTheme::new(&ThemeConfig::from_preset(preset), &appearance);
            assert!(IconPack::new(&Appearance::default(), theme).is_none());
            appearance.icon_pack = "Ocean".into();
            appearance.icon_variant = IconVariant::Auto;
            assert!(IconPack::new(&appearance, theme).unwrap().dark == dark);
            appearance.icon_variant = IconVariant::Light;
            assert!(!IconPack::new(&appearance, theme).unwrap().dark);
            appearance.icon_variant = IconVariant::Dark;
            assert!(IconPack::new(&appearance, theme).unwrap().dark);
        }
    }

    #[test]
    fn decodes_real_png_and_ico_and_skips_bad_variants() {
        let root = std::env::temp_dir().join(format!(
            "arem-icons-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("Ocean");
        fs::create_dir(&path).unwrap();
        let ico = include_bytes!("../../../../assets/arem-taskbar.ico");
        let png = include_bytes!("../../../../assets/arem-taskbar.png");
        fs::write(path.join("copy.dark.ico"), ico).unwrap();
        fs::write(path.join("copy.dark.svg"), b"invalid").unwrap();
        fs::write(path.join("user.PNG"), png).unwrap();
        fs::write(path.join("user.dark.png"), vec![0; MAX_FILE + 1]).unwrap();
        fs::write(path.join("ignored.light.png"), png).unwrap();
        let images = pack(true).read(&root, &SvgRenderer::new(Arc::new(())));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(images.len(), 2);
        assert!(images.contains_key("copy"));
        assert!(images.contains_key("user"));
    }

    #[test]
    fn rejects_unbounded_rasters_and_external_svg_references() {
        let mut png = include_bytes!("../../../../assets/arem-taskbar.png").to_vec();
        png[16..20].copy_from_slice(&513u32.to_be_bytes());
        assert!(check_png(&png).is_none());
        let mut ico = include_bytes!("../../../../assets/arem-taskbar.ico").to_vec();
        ico[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(check_ico(&ico).is_none());
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="local.png"/></svg>"#;
        assert!(
            decode(
                Path::new("copy.svg"),
                svg.to_vec(),
                &SvgRenderer::new(Arc::new(()))
            )
            .is_none()
        );
    }

    #[test]
    fn audit_reports_corrupt_oversized_and_missing_packs_without_placeholder_icons() {
        let root = std::env::temp_dir().join(format!(
            "arem-icons-audit-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("Ocean");
        fs::create_dir(&path).unwrap();
        let png = include_bytes!("../../../../assets/arem-taskbar.png");
        fs::write(path.join("copy.png"), png).unwrap();
        fs::write(path.join("broken.png"), b"not a png").unwrap();
        fs::write(path.join("unsafe.jpg"), png).unwrap();
        fs::write(path.join("huge.svg"), vec![b'x'; MAX_FILE + 1]).unwrap();
        fs::create_dir(root.join("Empty")).unwrap();

        let renderer = SvgRenderer::new(Arc::new(()));
        let (images, audit) = pack(false).scan(&root, &renderer);
        assert_eq!(images.len(), 1);
        assert!(images.contains_key("copy"));
        assert_eq!(audit.loaded_keys, vec!["copy".to_owned()]);
        assert!(audit.issues.iter().any(|issue| {
            issue.file == "broken.png" && issue.reason == PackIssueReason::CorruptOrUnsupportedFile
        }));
        assert!(audit.issues.iter().any(|issue| {
            issue.file == "unsafe.jpg" && issue.reason == PackIssueReason::CorruptOrUnsupportedFile
        }));
        assert!(audit.issues.iter().any(|issue| {
            issue.file == "huge.svg" && issue.reason == PackIssueReason::OversizedOrUnsafeFile
        }));
        assert!(
            images
                .values()
                .all(|image| image.as_bytes(0).is_some_and(|bytes| !bytes.is_empty()))
        );

        let public = audit_pack_in(&root, "Ocean", false);
        assert_eq!(public.loaded_keys, audit.loaded_keys);
        let empty = audit_pack_in(&root, "Empty", false);
        assert!(empty.loaded_keys.is_empty());
        assert_eq!(empty.issues.len(), 1);
        assert_eq!(empty.issues[0].reason, PackIssueReason::EmptyPack);
        let missing = audit_pack_in(&root, "Absent", false);
        assert!(missing.loaded_keys.is_empty());
        assert_eq!(missing.issues.len(), 1);
        assert_eq!(missing.issues[0].reason, PackIssueReason::PackMissing);
        let invalid = audit_pack_in(&root, "../Escape", false);
        assert_eq!(invalid.issues.len(), 1);
        assert_eq!(invalid.issues[0].reason, PackIssueReason::InvalidPackName);
        fs::remove_dir_all(&root).unwrap();
    }
}
