//! Local, opt-in icon packs. Neither rule text nor expanded shell values are
//! interpreted as paths. No filesystem work takes place on the redraw thread.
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
        let mut images = Images::new();
        let directory = root.join(&self.name);
        if !plain_directory(root) || !plain_directory(&directory) {
            return images;
        }
        let Ok(files) = fs::read_dir(directory) else {
            return images;
        };
        let mut candidates = Vec::new();
        for file in files.take(512).flatten() {
            let name = file.file_name().to_string_lossy().to_ascii_lowercase();
            let Some((stem, extension)) = name.rsplit_once('.') else {
                continue;
            };
            let Some(rank) = ["svg", "png", "ico"]
                .iter()
                .position(|ext| *ext == extension)
            else {
                continue;
            };
            let variant = if self.dark { ".dark" } else { ".light" };
            let key = stem.strip_suffix(variant).unwrap_or(stem);
            if valid_name(key) {
                candidates.push((key.to_owned(), key == stem, rank, file.path()));
            }
        }
        // A variant wins over the generic file, then SVG > PNG > ICO. A bad
        // file must not mask a usable lower priority replacement.
        candidates.sort_unstable();
        let mut input = 0;
        let mut pixels = 0;
        for (key, _, _, path) in candidates {
            if images.len() >= 128 || input >= MAX_PACK {
                break;
            }
            if images.contains_key(&key) {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !meta.is_file() || reparse_point(&meta) || meta.len() > MAX_FILE as u64 {
                continue;
            }
            let Ok(file) = fs::File::open(&path) else {
                continue;
            };
            let mut bytes = Vec::new();
            if file
                .take(MAX_FILE as u64 + 1)
                .read_to_end(&mut bytes)
                .is_err()
            {
                continue;
            }
            input += bytes.len();
            if bytes.len() > MAX_FILE || input > MAX_PACK {
                continue;
            }
            let Some(image) = decode(&path, bytes, renderer) else {
                continue;
            };
            pixels += image.as_bytes(0).map_or(0, <[u8]>::len);
            if pixels > MAX_PACK {
                break;
            }
            images.insert(key, image);
        }
        images
    }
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
}
