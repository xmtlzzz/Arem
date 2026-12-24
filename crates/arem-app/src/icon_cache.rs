use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arem_core::{IconSourceKind, ItemAction, MenuIconData, MenuIconRef, ResolvedOrigin};
use gpui_kit::{
    App, Asset, Global, Image, ImageFormat, Img, ObjectFit, Styled, StyledImage, Window, hash, img,
    px,
};

mod pack;
#[allow(unused_imports)]
pub(crate) use pack::{
    IconPack, PackAudit, PackIconIssue, PackIssueReason, audit_pack, audit_pack_in,
};

type PixelKey = (u32, u32, u64);

const CUSTOM_ICON_MAX_BYTES: u64 = 4 * 1024 * 1024;
const NATIVE_ICON_MAX_DIMENSION: u32 = 1024;

#[derive(Default)]
struct NativeIcons {
    images: HashMap<PixelKey, Option<Arc<Image>>>,
    order: VecDeque<PixelKey>,
}

const ICON_LIMIT: usize = 128;

impl NativeIcons {
    // At most 64 source icons per native menu. Keep two full sets, with no
    // allocation or reordering on the usual (per redraw) cache-hit path.
    fn insert(&mut self, key: PixelKey, image: Option<Arc<Image>>) -> Option<Arc<Image>> {
        self.order.push_back(key);
        self.images.insert(key, image);
        if self.order.len() > ICON_LIMIT {
            return self.images.remove(&self.order.pop_front()?).flatten();
        }
        None
    }
}

pub(crate) fn release_native_icons(cx: &mut App) {
    let cache = std::mem::take(cx.default_global::<NativeIcons>());
    for image in cache.images.into_values().flatten() {
        image.remove_asset(cx);
    }
}

impl Global for NativeIcons {}

pub(crate) fn native_icon(data: &MenuIconData, cx: &mut App) -> Option<Arc<Image>> {
    let key = (data.width, data.height, hash(&data.rgba_base64));
    let cache = cx.default_global::<NativeIcons>();
    if let Some(image) = cache.images.get(&key) {
        return image.clone();
    }
    let image = image_from_rgba(data);
    if let Some(old) = cache.insert(key, image.clone()) {
        cx.defer(move |cx| old.remove_asset(cx));
    }
    image
}

pub(crate) fn automatic_icon(icon: Option<&str>) -> bool {
    icon.is_none_or(|icon| icon.trim().is_empty() || icon.trim().eq_ignore_ascii_case("auto"))
}

/// Side-effect-free check for a local custom icon file before GPUI attempts a
/// load. UNC and device paths are rejected without touching the network.
pub fn custom_file_icon_valid(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || trimmed.contains("://")
    {
        return false;
    }
    let path = Path::new(trimmed);
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    if !["png", "ico", "svg", "exe", "dll"]
        .iter()
        .any(|supported| extension.eq_ignore_ascii_case(supported))
    {
        return false;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.file_type().is_file()
        || metadata.len() == 0
        || metadata.len() > CUSTOM_ICON_MAX_BYTES
    {
        return false;
    }
    fs::File::open(path).is_ok()
}

/// Renderer-neutral provenance of one menu icon after applying fallbacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconResolutionSummary {
    pub source: IconSourceKind,
    pub fell_back_to_original: bool,
    pub missing_target: Option<String>,
}

/// Classify an icon reference against the active pack without touching GPUI.
pub fn resolve_icon_summary(icon: &MenuIconRef, pack_keys: &[String]) -> IconResolutionSummary {
    let key = icon
        .key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let Some(key) = key else {
        return IconResolutionSummary {
            source: fallback_source(icon, false),
            fell_back_to_original: false,
            missing_target: None,
        };
    };
    if MenuIconRef::is_file_path(key) {
        if custom_file_icon_valid(key) {
            return IconResolutionSummary {
                source: IconSourceKind::CustomFile,
                fell_back_to_original: false,
                missing_target: None,
            };
        }
        return IconResolutionSummary {
            source: fallback_source(icon, true),
            fell_back_to_original: true,
            missing_target: Some(key.to_owned()),
        };
    }
    let automatic = key.eq_ignore_ascii_case("auto");
    let pack_active = !pack_keys.is_empty();
    if pack_active && !automatic && pack_has_key(pack_keys, key) {
        return IconResolutionSummary {
            source: IconSourceKind::IconPack,
            fell_back_to_original: false,
            missing_target: None,
        };
    }
    let fell_back = pack_active && !automatic;
    IconResolutionSummary {
        source: fallback_source(icon, false),
        fell_back_to_original: fell_back,
        missing_target: fell_back.then(|| key.to_owned()),
    }
}

fn fallback_source(icon: &MenuIconRef, missing_file: bool) -> IconSourceKind {
    if missing_file {
        return if icon.native.is_some() {
            IconSourceKind::Native
        } else if icon
            .launch_program
            .as_deref()
            .is_some_and(|program| !program.trim().is_empty())
        {
            IconSourceKind::AppInferred
        } else {
            IconSourceKind::BuiltIn
        };
    }
    if icon
        .launch_program
        .as_deref()
        .is_some_and(|program| !program.trim().is_empty())
    {
        return IconSourceKind::AppInferred;
    }
    if icon.native.is_some() {
        return IconSourceKind::Native;
    }
    match icon
        .key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(key) if !key.eq_ignore_ascii_case("auto") => IconSourceKind::BuiltIn,
        _ => IconSourceKind::None,
    }
}

fn pack_has_key(pack_keys: &[String], key: &str) -> bool {
    let key = key.trim().to_ascii_lowercase();
    pack_keys.iter().any(|pack| pack.eq_ignore_ascii_case(&key))
        || arem_core::context::native_command(&key).is_some_and(|command| {
            pack_keys
                .iter()
                .any(|pack| pack.eq_ignore_ascii_case(command.icon))
        })
}

pub(crate) fn launch_icon(
    origin: &ResolvedOrigin,
    icon: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<Image>> {
    match origin {
        ResolvedOrigin::Custom {
            action: ItemAction::Launch { program, .. },
            ..
        } if automatic_icon(icon) => executable_icon(program, window, cx),
        _ => None,
    }
}

pub(crate) fn executable_icon(
    program: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<Image>> {
    let program = program.trim();
    let extension = Path::new(program).extension()?;
    if !["exe", "cmd", "bat", "lnk"]
        .iter()
        .any(|supported| extension.eq_ignore_ascii_case(supported))
    {
        return None;
    }
    // GPUI shares pending and completed loads across views and redraws each subscriber.
    window
        .use_asset::<ExecutableIcon>(&program.to_owned(), cx)
        .flatten()
}

pub(crate) fn menu_icon(image: impl Into<gpui_kit::ImageSource>) -> Img {
    img(image)
        .size(px(16.))
        .object_fit(ObjectFit::Contain)
        .flex_shrink_0()
}

pub(crate) fn app_icon_img(image: impl Into<gpui_kit::ImageSource>, size: f32) -> Img {
    img(image)
        .size(px(size))
        .object_fit(ObjectFit::Contain)
        .flex_shrink_0()
}

pub(crate) fn app_icon(spec: &str, window: &mut Window, cx: &mut App) -> Option<Arc<Image>> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    window
        .use_asset::<AppIconAsset>(&spec.to_owned(), cx)
        .flatten()
}

// VS Code places its command shim in bin/ beside the application directory.
fn vscode_executable(program: &Path) -> Option<PathBuf> {
    if !program.file_name()?.eq_ignore_ascii_case("code.cmd") {
        return None;
    }
    let launcher = if program.components().count() == 1 && !program.is_file() {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(program))
            .find(|path| path.is_file())?
    } else {
        program.to_path_buf()
    };
    let bin = launcher.parent()?;
    if !bin.file_name()?.eq_ignore_ascii_case("bin") || !launcher.is_file() {
        return None;
    }
    let executable = bin.parent()?.join("Code.exe");
    executable.is_file().then_some(executable)
}

pub(crate) struct ExecutableIcon;

impl Asset for ExecutableIcon {
    type Source = String;
    type Output = Option<Arc<Image>>;

    fn load(program: String, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_executor().spawn(async move {
            let data = vscode_executable(Path::new(&program))
                .and_then(|exe| arem_win::extract_path_icon_rgba(&exe.to_string_lossy(), 24))
                .or_else(|| arem_win::extract_path_icon_rgba(&program, 24))?;
            image_from_rgba(&data)
        })
    }
}

pub(crate) struct AppIconAsset;

impl Asset for AppIconAsset {
    type Source = String;
    type Output = Option<Arc<Image>>;

    fn load(spec: String, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_executor().spawn(async move {
            let data = arem_win::extract_icon_spec_rgba(&spec, 24)?;
            image_from_rgba(&data)
        })
    }
}

fn image_from_rgba(data: &MenuIconData) -> Option<Arc<Image>> {
    if data.width == 0
        || data.height == 0
        || data.width > NATIVE_ICON_MAX_DIMENSION
        || data.height > NATIVE_ICON_MAX_DIMENSION
    {
        return None;
    }
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Bmp,
        encode_bmp(data)?,
    )))
}

fn encode_bmp(data: &MenuIconData) -> Option<Vec<u8>> {
    const DIB_SIZE: u32 = 56;
    const PIXEL_OFFSET: u32 = 14 + DIB_SIZE;
    const BI_BITFIELDS: u32 = 3;

    let width = i32::try_from(data.width).ok()?;
    let height = i32::try_from(data.height).ok()?;
    let pixels = data.decode_rgba()?;
    let expected = (data.width as usize)
        .checked_mul(data.height as usize)?
        .checked_mul(4)?;
    if expected == 0 || pixels.len() != expected {
        return None;
    }
    let pixel_bytes = u32::try_from(pixels.len()).ok()?;
    let file_size = PIXEL_OFFSET.checked_add(pixel_bytes)?;

    // The V3 channel masks keep the fourth byte as alpha in GPUI's BMP decoder.
    let mut bytes = Vec::with_capacity(file_size as usize);
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&file_size.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&PIXEL_OFFSET.to_le_bytes());
    bytes.extend_from_slice(&DIB_SIZE.to_le_bytes());
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&(-height).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(&BI_BITFIELDS.to_le_bytes());
    bytes.extend_from_slice(&pixel_bytes.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    for mask in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000] {
        bytes.extend_from_slice(&mask.to_le_bytes());
    }
    for &[r, g, b, a] in pixels.as_chunks::<4>().0 {
        bytes.extend_from_slice(&[b, g, r, a]);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_native_icons_have_a_fixed_retention_limit() {
        let mut cache = NativeIcons::default();
        for n in 0..ICON_LIMIT * 4 {
            cache.insert((16, 16, n as u64), None);
        }
        assert_eq!(cache.images.len(), ICON_LIMIT);
        assert_eq!(cache.order.len(), ICON_LIMIT);
        assert!(!cache.images.contains_key(&(16, 16, 0)));
        assert!(cache.order.iter().all(|key| cache.images.contains_key(key)));
    }

    #[test]
    fn encodes_top_down_bgra_and_preserves_alpha_in_gpui() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 127, 0, 0, 255, 32, 20, 30, 40, 0];
        let bgra = [0, 0, 255, 255, 0, 255, 0, 127, 255, 0, 0, 32, 40, 30, 20, 0];
        let data = MenuIconData::from_rgba(2, 2, &rgba).unwrap();
        let image = image_from_rgba(&data).unwrap();
        let bmp = image.bytes();
        assert_eq!(image.format(), ImageFormat::Bmp);
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(&bmp[2..6], &86u32.to_le_bytes());
        assert_eq!(&bmp[10..14], &70u32.to_le_bytes());
        assert_eq!(&bmp[14..18], &56u32.to_le_bytes());
        assert_eq!(&bmp[18..22], &2i32.to_le_bytes());
        assert_eq!(&bmp[22..26], &(-2i32).to_le_bytes());
        assert_eq!(&bmp[26..30], &[1, 0, 32, 0]);
        assert_eq!(&bmp[30..34], &3u32.to_le_bytes());
        assert_eq!(&bmp[34..38], &16u32.to_le_bytes());
        assert_eq!(&bmp[66..70], &0xff00_0000u32.to_le_bytes());
        assert_eq!(bmp[70..], bgra);
        let decoded = image
            .to_image_data(gpui_kit::SvgRenderer::new(Arc::new(())))
            .unwrap();
        assert_eq!(decoded.as_bytes(0), Some(bgra.as_slice()));
    }

    #[test]
    fn custom_file_validation_rejects_unc_unsupported_empty_and_oversized_paths() {
        let root = std::env::temp_dir().join(format!(
            "arem-custom-icons-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        let valid = root.join("icon.png");
        fs::write(&valid, b"\x01\x02\x03").unwrap();
        assert!(custom_file_icon_valid(valid.to_str().unwrap()));

        let empty = root.join("empty.png");
        fs::write(&empty, b"").unwrap();
        assert!(!custom_file_icon_valid(empty.to_str().unwrap()));

        let unsupported = root.join("icon.txt");
        fs::write(&unsupported, b"\x01\x02\x03").unwrap();
        assert!(!custom_file_icon_valid(unsupported.to_str().unwrap()));

        let oversized = root.join("oversized.png");
        fs::write(&oversized, vec![0u8; CUSTOM_ICON_MAX_BYTES as usize + 1]).unwrap();
        assert!(!custom_file_icon_valid(oversized.to_str().unwrap()));

        let directory = root.join("folder.png");
        fs::create_dir(&directory).unwrap();
        assert!(!custom_file_icon_valid(directory.to_str().unwrap()));

        assert!(!custom_file_icon_valid(r"\\server\share\icon.png"));
        assert!(!custom_file_icon_valid("//server/share/icon.png"));
        assert!(!custom_file_icon_valid(""));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_custom_file_falls_back_to_the_native_original() {
        let target = r"C:\missing\custom.png";
        let native = MenuIconData::from_rgba(1, 1, &[255, 255, 255, 255]).unwrap();
        let icon = MenuIconRef {
            key: Some(target.into()),
            native: Some(native),
            launch_program: None,
        };
        let summary = resolve_icon_summary(&icon, &[]);
        assert_eq!(summary.source, IconSourceKind::Native);
        assert!(summary.fell_back_to_original);
        assert_eq!(summary.missing_target.as_deref(), Some(target));

        let inferred = MenuIconRef {
            key: Some(target.into()),
            native: None,
            launch_program: Some("app.exe".into()),
        };
        assert_eq!(
            resolve_icon_summary(&inferred, &[]).source,
            IconSourceKind::AppInferred
        );
        assert_eq!(
            resolve_icon_summary(
                &MenuIconRef {
                    key: Some(target.into()),
                    ..Default::default()
                },
                &[],
            )
            .source,
            IconSourceKind::BuiltIn
        );
    }

    #[test]
    fn summary_distinguishes_pack_builtin_app_and_native_sources() {
        let pack = ["copy".to_owned()];
        let semantic = MenuIconRef {
            key: Some("copy".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_icon_summary(&semantic, &pack).source,
            IconSourceKind::IconPack
        );
        assert_eq!(
            resolve_icon_summary(&semantic, &[]).source,
            IconSourceKind::BuiltIn
        );
        assert_eq!(
            resolve_icon_summary(
                &MenuIconRef {
                    key: Some("CopyAsPath".into()),
                    ..Default::default()
                },
                &pack,
            )
            .source,
            IconSourceKind::IconPack
        );
        let missed = resolve_icon_summary(&semantic, &["folder".to_owned()]);
        assert_eq!(missed.source, IconSourceKind::BuiltIn);
        assert!(missed.fell_back_to_original);
        assert_eq!(missed.missing_target.as_deref(), Some("copy"));

        let launch = MenuIconRef {
            key: Some("auto".into()),
            launch_program: Some("app.exe".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_icon_summary(&launch, &[]).source,
            IconSourceKind::AppInferred
        );
        let native = MenuIconRef {
            native: MenuIconData::from_rgba(1, 1, &[1, 2, 3, 4]),
            ..Default::default()
        };
        assert_eq!(
            resolve_icon_summary(&native, &[]).source,
            IconSourceKind::Native
        );
        assert_eq!(
            resolve_icon_summary(&MenuIconRef::default(), &[]).source,
            IconSourceKind::None
        );
    }

    #[test]
    fn oversized_or_corrupt_native_bitmaps_never_become_images() {
        let oversized =
            MenuIconData::from_rgba(2048, 1, &[0; 2048 * 4]).expect("valid RGBA payload");
        assert!(image_from_rgba(&oversized).is_none());
        let corrupt = MenuIconData {
            width: 1,
            height: 1,
            rgba_base64: "not-base64".into(),
        };
        assert!(image_from_rgba(&corrupt).is_none());
    }
}
