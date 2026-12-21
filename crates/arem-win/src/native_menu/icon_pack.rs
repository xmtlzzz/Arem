//! Local icon pack storage for the Win32 native menu renderer.
//!
//! Mirrors the contract and resource limits in `docs/icon-packs.md` and
//! `crates/arem-app/src/icon_cache/pack.rs`: pack and key validation, variant
//! selection, per-file/per-pack budgets, symlink/reparse rejection, PNG/ICO
//! dimension checks, strict SVG token filtering, and 48x48 RGBA rasterization.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use super::icons::DecodedRgba;

/// Largest single pack file read or decoded (`256 KiB`).
pub const MAX_ICON_PACK_FILE_BYTES: usize = 256 * 1024;
/// Largest total input and decoded pixel payload retained per pack variant (`8 MiB`).
pub const MAX_ICON_PACK_BYTES: usize = 8 * 1024 * 1024;
/// Largest number of directory entries inspected while loading one pack.
pub const MAX_ICON_PACK_DIRECTORY_ENTRIES: usize = 512;
/// Largest number of icon keys loaded from one pack variant.
pub const MAX_ICON_PACK_KEYS: usize = 128;
/// Longest valid pack name or icon key in UTF-8 bytes.
pub const MAX_ICON_PACK_NAME_BYTES: usize = 96;
/// Largest accepted PNG edge in pixels.
pub const MAX_ICON_PACK_PNG_DIMENSION: u32 = 512;
/// Largest accepted number of frames in one ICO file.
pub const MAX_ICON_PACK_ICO_FRAMES: u16 = 32;
/// Square edge length used when rasterizing SVG pack icons.
pub const ICON_PACK_SVG_SIZE: u32 = 48;
/// Smallest accepted configured menu icon size in logical pixels.
pub const MIN_NATIVE_ICON_SIZE: u8 = 12;
/// Largest accepted configured menu icon size in logical pixels.
pub const MAX_NATIVE_ICON_SIZE: u8 = 20;
/// Default configured menu icon size in logical pixels.
pub const DEFAULT_NATIVE_ICON_SIZE: u8 = 16;

/// Active local icon pack configuration for the Win32 native renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeIconPack {
    /// Folder name under `%APPDATA%\Arem\icons` (empty disables the pack).
    pub name: String,
    /// Whether dark variant files (`.dark`) are selected over `.light`.
    pub dark: bool,
    /// Requested menu icon edge length in logical pixels, clamped to `12..=20`.
    pub icon_size: u8,
}

impl Default for NativeIconPack {
    fn default() -> Self {
        Self {
            name: String::new(),
            dark: false,
            icon_size: DEFAULT_NATIVE_ICON_SIZE,
        }
    }
}

impl NativeIconPack {
    /// Creates a configuration; [`Self::icon_size_clamped`] applies the range limit.
    pub fn new(name: impl Into<String>, dark: bool, icon_size: u8) -> Self {
        Self {
            name: name.into(),
            dark,
            icon_size: icon_size.clamp(MIN_NATIVE_ICON_SIZE, MAX_NATIVE_ICON_SIZE),
        }
    }

    /// Icon edge length limited to the same `12..=20` range as GPUI's `ParsedTheme`.
    pub fn icon_size_clamped(&self) -> u8 {
        self.icon_size
            .clamp(MIN_NATIVE_ICON_SIZE, MAX_NATIVE_ICON_SIZE)
    }

    /// Trimmed folder name used for validation and directory lookup.
    pub fn trimmed_name(&self) -> &str {
        self.name.trim()
    }

    /// Whether a non-empty pack folder name is configured.
    pub fn is_active(&self) -> bool {
        !self.trimmed_name().is_empty()
    }
}

/// Decoded pack icon records for one pack name and light/dark variant.
#[derive(Clone, Debug, Default)]
pub struct NativeIconPackImages {
    images: BTreeMap<String, Arc<DecodedRgba>>,
}

impl NativeIconPackImages {
    /// Number of loaded icon keys.
    pub fn len(&self) -> usize {
        self.images.len()
    }

    /// Whether no icon key decoded successfully.
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// Loaded keys in sorted order.
    pub fn keys<'a>(&'a self) -> impl Iterator<Item = &'a str> + 'a {
        self.images.keys().map(String::as_str)
    }

    /// Direct lookup by a lowercase canonical key.
    pub fn get(&self, key: &str) -> Option<&Arc<DecodedRgba>> {
        self.images.get(key)
    }

    /// Looks up an icon key with the same case folding and native verb fallback as GPUI.
    pub fn lookup(&self, key: &str) -> Option<&Arc<DecodedRgba>> {
        let key = key.trim().to_ascii_lowercase();
        self.images.get(&key).or_else(|| {
            let command = arem_core::context::native_command(&key)?;
            self.images.get(command.icon)
        })
    }

    /// Total retained pixel bytes (`width * height * 4` for every decoded icon).
    pub fn pixel_bytes(&self) -> usize {
        self.images.values().map(|icon| icon.rgba.len()).sum()
    }
}

/// Default local icon pack root (`%APPDATA%\Arem\icons`).
pub fn default_icon_pack_root() -> PathBuf {
    arem_core::default_config_path().with_file_name("icons")
}

/// Returns `true` for a valid pack folder name or icon key.
///
/// Rules are single components: non-empty, at most 96 UTF-8 bytes, and only
/// Unicode alphanumeric characters plus `-` and `_`.
pub fn valid_icon_pack_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_ICON_PACK_NAME_BYTES
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

/// Loads a local icon pack from `root/<name>` for the requested light/dark variant.
///
/// The scan stops at 512 directory entries, 128 loaded keys, 256 KiB per file,
/// and 8 MiB each of input and decoded pixel bytes. Reparse points, symlinks,
/// and non-regular files are skipped before any file is opened.
pub fn load_native_icon_pack_in(root: &Path, name: &str, dark: bool) -> NativeIconPackImages {
    let name = name.trim();
    let mut images = BTreeMap::new();
    if !valid_icon_pack_name(name) {
        return NativeIconPackImages { images };
    }
    let directory = root.join(name);
    if !plain_directory(root) || !plain_directory(&directory) {
        return NativeIconPackImages { images };
    }
    let Ok(files) = fs::read_dir(&directory) else {
        return NativeIconPackImages { images };
    };
    let mut candidates: Vec<(String, bool, usize, String, PathBuf)> = Vec::new();
    for file in files.take(MAX_ICON_PACK_DIRECTORY_ENTRIES).flatten() {
        let display = file.file_name().to_string_lossy().into_owned();
        let lowered = display.to_ascii_lowercase();
        let Some((stem, extension)) = lowered.rsplit_once('.') else {
            continue;
        };
        let Some(rank) = ["svg", "png", "ico"]
            .iter()
            .position(|ext| *ext == extension)
        else {
            continue;
        };
        let opposite = if dark { ".light" } else { ".dark" };
        if stem.ends_with(opposite) {
            continue;
        }
        let variant = if dark { ".dark" } else { ".light" };
        let key = stem.strip_suffix(variant).unwrap_or(stem).to_owned();
        candidates.push((
            key.clone(),
            key.as_str() == stem,
            rank,
            display,
            file.path(),
        ));
    }
    candidates.sort_unstable();
    let mut input = 0usize;
    let mut pixels = 0usize;
    for (key, _, rank, _display, path) in candidates {
        if images.len() >= MAX_ICON_PACK_KEYS || input >= MAX_ICON_PACK_BYTES {
            break;
        }
        if !valid_icon_pack_name(&key) {
            continue;
        }
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_file() || reparse_point(&meta) {
            continue;
        }
        if meta.len() > MAX_ICON_PACK_FILE_BYTES as u64 {
            continue;
        }
        let Ok(handle) = fs::File::open(&path) else {
            continue;
        };
        let mut bytes = Vec::new();
        if handle
            .take(MAX_ICON_PACK_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        if bytes.len() > MAX_ICON_PACK_FILE_BYTES {
            continue;
        }
        input += bytes.len();
        if input > MAX_ICON_PACK_BYTES {
            continue;
        }
        if images.contains_key(&key) {
            continue;
        }
        let Some(decoded) = decode_pack_icon(rank, &bytes) else {
            continue;
        };
        if pixels.saturating_add(decoded.rgba.len()) > MAX_ICON_PACK_BYTES {
            break;
        }
        pixels += decoded.rgba.len();
        images.insert(key, Arc::new(decoded));
    }
    NativeIconPackImages { images }
}

/// Loads a pack from the default `%APPDATA%\Arem\icons` root.
pub fn load_native_icon_pack(pack: &NativeIconPack) -> NativeIconPackImages {
    load_native_icon_pack_in(&default_icon_pack_root(), pack.trimmed_name(), pack.dark)
}

/// One directory entry's identity and metadata for cache revalidation.
#[derive(Hash)]
struct PackDirectoryEntryStamp {
    name: String,
    len: u64,
    modified: Option<(u64, u32)>,
    is_file: bool,
    reparse: bool,
}

/// Metadata fingerprint used to reuse a cached pack variant only while unchanged.
///
/// Recomputing this walks at most 512 directory entries without opening files, so
/// reporting the same popup settings again can validate the cache cheaply while
/// edits, additions, removals, or replacement by a reparse point trigger a reload.
pub(crate) fn icon_pack_stamp(root: &Path, name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    let name = name.trim();
    let directory = root.join(name);
    let valid_name = valid_icon_pack_name(name);
    let root_plain = plain_directory(root);
    let directory_plain = valid_name && plain_directory(&directory);
    root_plain.hash(&mut hasher);
    directory_plain.hash(&mut hasher);
    name.hash(&mut hasher);
    if root_plain
        && directory_plain
        && let Ok(files) = fs::read_dir(&directory)
    {
        let mut entries: Vec<PackDirectoryEntryStamp> = Vec::new();
        for file in files.take(MAX_ICON_PACK_DIRECTORY_ENTRIES).flatten() {
            let display = file.file_name().to_string_lossy().into_owned();
            let path = file.path();
            let (len, modified, is_file, reparse) =
                path.symlink_metadata()
                    .map_or((0, None, false, false), |meta| {
                        let modified = meta
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                            .map(|duration| (duration.as_secs(), duration.subsec_nanos()));
                        (meta.len(), modified, meta.is_file(), reparse_point(&meta))
                    });
            entries.push(PackDirectoryEntryStamp {
                name: display,
                len,
                modified,
                is_file,
                reparse,
            });
        }
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        entries.hash(&mut hasher);
    }
    hasher.finish()
}

fn decode_pack_icon(rank: usize, bytes: &[u8]) -> Option<DecodedRgba> {
    match rank {
        0 => decode_svg_rgba(bytes),
        1 => decode_png_rgba(bytes),
        2 => decode_ico_rgba(bytes),
        _ => None,
    }
}

fn decode_svg_rgba(bytes: &[u8]) -> Option<DecodedRgba> {
    let text = std::str::from_utf8(bytes).ok()?.to_ascii_lowercase();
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
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let width = size.width();
    let height = size.height();
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let target = ICON_PACK_SVG_SIZE as f32;
    let scale = (target / width).min(target / height);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let translate_x = (target - width * scale) * 0.5;
    let translate_y = (target - height * scale) * 0.5;
    let transform =
        resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, translate_x, translate_y);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(ICON_PACK_SVG_SIZE, ICON_PACK_SVG_SIZE)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let rgba = pixmap.take_demultiplied();
    let expected = (ICON_PACK_SVG_SIZE as usize)
        .checked_mul(ICON_PACK_SVG_SIZE as usize)?
        .checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }
    Some(DecodedRgba {
        width: ICON_PACK_SVG_SIZE,
        height: ICON_PACK_SVG_SIZE,
        rgba,
    })
}

fn decode_png_rgba(data: &[u8]) -> Option<DecodedRgba> {
    check_png(data)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let width = info.width;
    let height = info.height;
    if width == 0
        || height == 0
        || width > MAX_ICON_PACK_PNG_DIMENSION
        || height > MAX_ICON_PACK_PNG_DIMENSION
        || info.bit_depth != png::BitDepth::Eight
    {
        return None;
    }
    let bytes_per_pixel = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return None,
    };
    let width_px = width as usize;
    let height_px = height as usize;
    let row_bytes = width_px.checked_mul(bytes_per_pixel)?;
    if info.line_size < row_bytes {
        return None;
    }
    let required = info.line_size.checked_mul(height_px)?;
    if buffer.len() < required {
        return None;
    }
    let mut rgba = Vec::with_capacity(width_px.checked_mul(height_px)?.checked_mul(4)?);
    for row in buffer[..required].chunks_exact(info.line_size) {
        for pixel in row[..row_bytes].chunks_exact(bytes_per_pixel) {
            match info.color_type {
                png::ColorType::Rgba => rgba.extend_from_slice(pixel),
                png::ColorType::Rgb => {
                    rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
                }
                png::ColorType::GrayscaleAlpha => {
                    rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
                }
                png::ColorType::Grayscale => {
                    rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], 255]);
                }
                png::ColorType::Indexed => return None,
            }
        }
    }
    Some(DecodedRgba {
        width,
        height,
        rgba,
    })
}

fn decode_ico_rgba(data: &[u8]) -> Option<DecodedRgba> {
    check_ico(data)?;
    let count = u16::from_le_bytes(data.get(4..6)?.try_into().ok()?) as usize;
    let entries = data.get(6..6 + count * 16)?;
    let mut frames: Vec<(u32, u32, &[u8])> = Vec::with_capacity(count);
    for entry in entries.as_chunks::<16>().0 {
        let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let end = offset.checked_add(size)?;
        let payload = data.get(offset..end)?;
        let (width, height) = if payload.starts_with(b"\x89PNG") {
            (
                u32::from_be_bytes(payload.get(16..20)?.try_into().ok()?),
                u32::from_be_bytes(payload.get(20..24)?.try_into().ok()?),
            )
        } else {
            (
                u32::from_le_bytes(payload.get(4..8)?.try_into().ok()?),
                (u32::from_le_bytes(payload.get(8..12)?.try_into().ok()?) / 2).max(1),
            )
        };
        frames.push((width, height, payload));
    }
    frames.sort_by_key(|frame| {
        let edge = frame.0.max(frame.1);
        (
            edge.abs_diff(ICON_PACK_SVG_SIZE),
            u32::MAX.saturating_sub(edge),
        )
    });
    for (width, height, payload) in frames {
        let decoded = if payload.starts_with(b"\x89PNG") {
            decode_png_rgba(payload)
        } else {
            crate::icon::extract_icon_resource_raw_rgba(payload, width.max(height)).and_then(
                |icon| {
                    let expected = (icon.width as usize)
                        .checked_mul(icon.height as usize)?
                        .checked_mul(4)?;
                    (icon.rgba.len() == expected).then_some(DecodedRgba {
                        width: icon.width,
                        height: icon.height,
                        rgba: icon.rgba,
                    })
                },
            )
        };
        if let Some(decoded) = decoded {
            return Some(decoded);
        }
    }
    None
}

fn plain_directory(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| meta.is_dir() && !reparse_point(&meta))
}

fn reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

// Check dimensions before asking the PNG/ICO decoder to allocate a pixel buffer.
// An ICO directory's one-byte dimensions need not match the enclosed PNG/DIB.
fn check_png(data: &[u8]) -> Option<()> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let width = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
    ((1..=MAX_ICON_PACK_PNG_DIMENSION).contains(&width)
        && (1..=MAX_ICON_PACK_PNG_DIMENSION).contains(&height))
    .then_some(())
}

fn check_ico(data: &[u8]) -> Option<()> {
    if !data.starts_with(&[0, 0, 1, 0]) {
        return None;
    }
    let count = u16::from_le_bytes(data.get(4..6)?.try_into().ok()?);
    if !(1..=MAX_ICON_PACK_ICO_FRAMES).contains(&count) {
        return None;
    }
    for entry in data.get(6..6 + count as usize * 16)?.as_chunks::<16>().0 {
        let offset = u32::from_le_bytes(entry[12..].try_into().ok()?) as usize;
        let payload = data.get(offset..)?;
        if payload.starts_with(b"\x89PNG") {
            check_png(payload)?;
        } else {
            let header = u32::from_le_bytes(payload.get(..4)?.try_into().ok()?);
            let width = u32::from_le_bytes(payload.get(4..8)?.try_into().ok()?);
            let height = u32::from_le_bytes(payload.get(8..12)?.try_into().ok()?);
            if header < 40 || !(1..=256).contains(&width) || !(1..=512).contains(&height) {
                return None;
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    struct TempPack {
        root: PathBuf,
    }

    impl TempPack {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock after the Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "arem-native-pack-{}-{label}-{unique}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("Ocean")).expect("create temporary icon pack");
            Self { root }
        }

        fn pack_dir(&self) -> PathBuf {
            self.root.join("Ocean")
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            fs::write(self.pack_dir().join(name), bytes).expect("write temporary pack file");
        }

        fn load(&self, dark: bool) -> NativeIconPackImages {
            load_native_icon_pack_in(&self.root, "Ocean", dark)
        }
    }

    impl Drop for TempPack {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn colored_svg(color: &str, note: &str) -> Vec<u8> {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><!-- {note} --><rect width="48" height="48" fill="{color}"/></svg>"#
        )
        .into_bytes()
    }

    fn rgba_at(icon: &DecodedRgba, x: u32, y: u32) -> &[u8] {
        let index = ((y * icon.width + x) * 4) as usize;
        &icon.rgba[index..index + 4]
    }

    fn dib_ico() -> Vec<u8> {
        let width = 16u32;
        let height = 16u32;
        let xor_bytes = (width * height * 4) as usize;
        let mask_stride = (width.div_ceil(32) * 4) as usize;
        let and_bytes = mask_stride * height as usize;
        let payload_len = 40 + xor_bytes + and_bytes;
        let mut data = Vec::new();
        data.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        data.push(width as u8);
        data.push(height as u8);
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&32u16.to_le_bytes());
        data.extend_from_slice(&(payload_len as u32).to_le_bytes());
        data.extend_from_slice(&22u32.to_le_bytes());
        data.extend_from_slice(&40u32.to_le_bytes());
        data.extend_from_slice(&(width as i32).to_le_bytes());
        data.extend_from_slice(&((height * 2) as i32).to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&32u16.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&(xor_bytes as u32).to_le_bytes());
        data.extend_from_slice(&[0u8; 16]);
        for _ in 0..width * height {
            data.extend_from_slice(&[0, 0, 255, 255]);
        }
        let total_len = data.len() + and_bytes;
        data.resize(total_len, 0);
        data
    }

    #[test]
    fn sample_ocean_pack_switches_variants_and_resolves_aliases() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/icons");
        let light = load_native_icon_pack_in(&root, "Ocean", false);
        let dark = load_native_icon_pack_in(&root, "Ocean", true);
        assert_eq!(light.len(), 2);
        assert_eq!(dark.len(), 2);
        let light_copy = light.get("copy").expect("light copy icon");
        let dark_copy = dark.get("copy").expect("dark copy icon");
        assert_ne!(light_copy.rgba, dark_copy.rgba);
        let light_folder = light.get("folder").expect("shared folder icon");
        let dark_folder = dark.get("folder").expect("shared folder icon");
        assert_eq!(light_folder.rgba, dark_folder.rgba);
        assert_eq!((light_copy.width, light_copy.height), (48, 48));
        assert!(light_copy.rgba.iter().any(|byte| *byte != 0));
        assert!(Arc::ptr_eq(
            light.lookup("CopyAsPath").expect("verb alias lookup"),
            light_copy
        ));
        assert!(light.lookup("../copy").is_none());
        assert!(light.lookup("auto").is_none());

        let mut cache = super::super::icons::NativeIconCache::new();
        cache.set_icon_pack_at(&root, NativeIconPack::new("Ocean", true, 16));
        assert!(cache.pack_icon("CopyAsPath").is_some());
        let copy = cache.pack_icon("copy").expect("copy");
        let alias = cache.pack_icon("CopyAsPath").expect("copy alias");
        assert!(Arc::ptr_eq(&copy, &alias));
        assert!(cache.pack_icon("auto").is_none());
        assert!(cache.pack_icon("../copy").is_none());
        assert!(cache.pack_icon("").is_none());

        let native = arem_core::MenuIconData::from_rgba(1, 1, &[10, 20, 30, 255]).expect("native");
        let packed = cache
            .resolve(
                &arem_core::MenuIconRef {
                    key: Some("copy".into()),
                    native: Some(native.clone()),
                    ..Default::default()
                },
                None,
                16,
                crate::native_menu::Color::rgb(200, 200, 200),
            )
            .expect("pack icon wins over native bitmap");
        assert_eq!(packed.rgba.as_slice(), dark_copy.rgba.as_slice());
        let automatic = cache
            .resolve(
                &arem_core::MenuIconRef {
                    key: Some("auto".into()),
                    native: Some(native),
                    ..Default::default()
                },
                None,
                16,
                crate::native_menu::Color::rgb(200, 200, 200),
            )
            .expect("auto keeps the native Explorer icon");
        assert_eq!((automatic.width, automatic.height), (1, 1));
        assert_eq!(automatic.rgba, vec![10, 20, 30, 255]);
    }

    #[test]
    fn valid_names_keys_and_icon_size_clamp_match_the_pack_contract() {
        let too_long = "a".repeat(MAX_ICON_PACK_NAME_BYTES + 1);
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
            "a b",
            too_long.as_str(),
        ] {
            assert!(!valid_icon_pack_name(invalid), "{invalid:?}");
        }
        assert!(valid_icon_pack_name("蓝-2_pack"));
        let max_long = "a".repeat(MAX_ICON_PACK_NAME_BYTES);
        assert!(valid_icon_pack_name(&max_long));
        let mut pack = NativeIconPack::new("Ocean", false, 1);
        assert_eq!(pack.icon_size_clamped(), MIN_NATIVE_ICON_SIZE);
        pack.icon_size = 99;
        assert_eq!(pack.icon_size_clamped(), MAX_NATIVE_ICON_SIZE);
        pack.icon_size = 17;
        assert_eq!(pack.icon_size_clamped(), 17);
        assert!(pack.is_active());
        pack.name = "   ".into();
        assert!(!pack.is_active());
        assert_eq!(pack.trimmed_name(), "");
    }

    #[test]
    fn decodes_real_png_and_ico_assets_and_rejects_oversized_headers() {
        let png = include_bytes!("../../../../assets/arem-taskbar.png");
        let ico = include_bytes!("../../../../assets/arem-taskbar.ico");
        let decoded_png = decode_png_rgba(png).expect("real PNG asset decodes");
        assert!(decoded_png.width > 0 && decoded_png.height > 0);
        assert_eq!(
            decoded_png.rgba.len(),
            decoded_png.width as usize * decoded_png.height as usize * 4
        );
        assert!(decoded_png.rgba.iter().any(|byte| *byte != 0));

        let decoded_ico = decode_ico_rgba(ico).expect("real ICO asset decodes");
        assert!(decoded_ico.width > 0 && decoded_ico.height > 0);
        assert_eq!(
            decoded_ico.rgba.len(),
            decoded_ico.width as usize * decoded_ico.height as usize * 4
        );
        assert!(decoded_ico.rgba.iter().any(|byte| *byte != 0));

        // A DIB/BMP ICO frame uses the Win32 resource decoder path.
        let dib = dib_ico();
        let decoded_dib = decode_ico_rgba(&dib).expect("DIB ICO frame decodes");
        assert_eq!((decoded_dib.width, decoded_dib.height), (16, 16));
        assert_eq!(decoded_dib.rgba.len(), 16 * 16 * 4);
        assert!(
            decoded_dib
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] > 0 && pixel[0] > 0)
        );

        let mut oversized_png = png.to_vec();
        oversized_png[16..20].copy_from_slice(&513u32.to_be_bytes());
        assert!(decode_png_rgba(&oversized_png).is_none());
        assert!(decode_ico_rgba(&dib[..20]).is_none());
        let mut bad_ico = dib.clone();
        bad_ico[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_ico_rgba(&bad_ico).is_none());
    }

    #[test]
    fn flow_example_png_then_ico_priority_and_bad_files_do_not_mask_lower_priority() {
        let pack = TempPack::new("priority");
        let png = include_bytes!("../../../../assets/arem-taskbar.png");
        let ico = include_bytes!("../../../../assets/arem-taskbar.ico");
        let expected_png = decode_png_rgba(png).expect("PNG asset");
        let expected_ico = decode_ico_rgba(ico).expect("ICO asset");

        pack.write("copy.png", png);
        pack.write("copy.ico", ico);
        pack.write("copy.svg", &colored_svg("#FF0000", "valid svg"));
        let loaded = pack.load(false);
        let copy = loaded.get("copy").expect("svg winner");
        assert_eq!(
            (copy.width, copy.height),
            (ICON_PACK_SVG_SIZE, ICON_PACK_SVG_SIZE)
        );
        assert_eq!(rgba_at(copy, 24, 24), &[255, 0, 0, 255]);
        assert_eq!(loaded.pixel_bytes(), copy.rgba.len());

        // A corrupt SVG must not mask the valid PNG.
        pack.write("copy.svg", b"not an svg");
        let loaded = pack.load(false);
        assert_eq!(
            loaded.get("copy").expect("png fallback").rgba.as_slice(),
            expected_png.rgba.as_slice()
        );

        // An oversized file is skipped before decoding and still does not mask PNG.
        let oversized = vec![b'x'; MAX_ICON_PACK_FILE_BYTES + 1];
        pack.write("copy.svg", &oversized);
        let loaded = pack.load(false);
        assert_eq!(
            loaded.get("copy").expect("png fallback").rgba.as_slice(),
            expected_png.rgba.as_slice()
        );

        // A >512x512 PNG must not mask the valid ICO.
        let mut oversized_png = png.to_vec();
        oversized_png[16..20].copy_from_slice(&513u32.to_be_bytes());
        pack.write("copy.png", &oversized_png);
        let loaded = pack.load(false);
        assert_eq!(
            loaded.get("copy").expect("ico fallback").rgba.as_slice(),
            expected_ico.rgba.as_slice()
        );

        // A distinct DIB ICO frame proves the ICO fallback path independently.
        pack.write("copy.ico", &dib_ico());
        let loaded = pack.load(false);
        let dib = loaded.get("copy").expect("DIB ico fallback");
        assert_eq!((dib.width, dib.height), (16, 16));
        assert!(rgba_at(dib, 8, 8)[3] > 0);

        // Skip non-regular entries and ignore unsupported image extensions.
        fs::create_dir(pack.pack_dir().join("dir.svg")).expect("directory candidate");
        pack.write("photo.jpg", png);
        let loaded = pack.load(false);
        assert_eq!(loaded.keys().collect::<Vec<_>>(), vec!["copy"]);
    }

    #[test]
    fn rejects_external_svg_tokens_and_path_traversal_pack_names() {
        let pack = TempPack::new("svg-security");
        let png = include_bytes!("../../../../assets/arem-taskbar.png");
        let expected_png = decode_png_rgba(png).expect("PNG asset");
        for token in [
            "href",
            "<!doctype",
            "<!entity",
            "<script",
            "<filter",
            "@import",
        ] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><desc>{token}</desc><rect width="48" height="48" fill="#FF0000"/></svg>"##
            );
            pack.write("copy.svg", svg.as_bytes());
            pack.write("copy.png", png);
            let loaded = pack.load(false);
            let copy = loaded.get("copy").expect("PNG remains after rejected SVG");
            assert_eq!(
                copy.rgba.as_slice(),
                expected_png.rgba.as_slice(),
                "SVG token {token:?} must be rejected"
            );
            let svg_only = decode_svg_rgba(svg.as_bytes());
            assert!(svg_only.is_none(), "SVG token {token:?} must be rejected");
        }

        pack.write("copy.png", png);
        for invalid in [
            "../Ocean",
            "..",
            ".",
            "C:\\icons",
            "a/b",
            "a\\b",
            "Ocean.svg",
        ] {
            assert!(
                load_native_icon_pack_in(&pack.root, invalid, false).is_empty(),
                "{invalid}"
            );
        }
        // Reading the real pack with a traversal prefix must fail instead of escaping root.
        assert!(load_native_icon_pack_in(&pack.root, "..", false).is_empty());
    }

    #[test]
    fn cache_reloads_variant_pack_and_changed_files_without_stale_icons() {
        let pack = TempPack::new("cache");
        pack.write("copy.light.svg", &colored_svg("#0000FF", "light-blue"));
        pack.write("copy.dark.svg", &colored_svg("#FF0000", "dark-red"));
        pack.write("copy.svg", &colored_svg("#FF00FF", "generic-magenta"));
        pack.write("folder.svg", &colored_svg("#00AA00", "shared"));

        let root = pack.root.clone();
        let mut cache = super::super::icons::NativeIconCache::new();
        cache.set_icon_pack_at(&root, NativeIconPack::new("Ocean", false, 16));
        let light_copy = cache.pack_icon("copy").expect("light copy");
        assert_eq!(rgba_at(&light_copy, 24, 24), &[0, 0, 255, 255]);
        let light_folder = cache.pack_icon("folder").expect("shared folder");
        assert_eq!(rgba_at(&light_folder, 24, 24), &[0, 170, 0, 255]);

        cache.set_icon_pack_at(&root, NativeIconPack::new("Ocean", true, 20));
        let dark_copy = cache.pack_icon("copy").expect("dark copy");
        assert_eq!(rgba_at(&dark_copy, 24, 24), &[255, 0, 0, 255]);
        let dark_folder = cache.pack_icon("folder").expect("shared folder");
        assert_eq!(rgba_at(&dark_folder, 24, 24), &[0, 170, 0, 255]);

        // Rewriting a file and reloading the same config drops stale pixels.
        pack.write(
            "copy.dark.svg",
            &colored_svg("#FFFF00", "dark-yellow-longer-note"),
        );
        cache.reload_icon_pack();
        let reloaded = cache.pack_icon("copy").expect("reloaded copy");
        assert_eq!(rgba_at(&reloaded, 24, 24), &[255, 255, 0, 255]);

        // Reporting the same config again revalidates metadata and sees edits too.
        pack.write(
            "copy.dark.svg",
            &colored_svg("#00FFFF", "dark-cyan-even-longer-note"),
        );
        cache.set_icon_pack_at(&root, NativeIconPack::new("Ocean", true, 20));
        let revalidated = cache.pack_icon("copy").expect("revalidated copy");
        assert_eq!(rgba_at(&revalidated, 24, 24), &[0, 255, 255, 255]);

        cache.set_icon_pack_at(&root, NativeIconPack::new("Missing", false, 16));
        assert!(cache.pack_icon("copy").is_none());
        cache.set_icon_pack_at(&root, NativeIconPack::new("../Ocean", false, 16));
        assert!(cache.pack_icon("copy").is_none());
    }

    #[test]
    fn shared_pack_cache_is_bounded_across_packs() {
        let pack = TempPack::new("bounded");
        for index in 0..6 {
            fs::create_dir(pack.root.join(format!("Pack{index}"))).expect("pack directory");
            fs::write(
                pack.root.join(format!("Pack{index}")).join("copy.svg"),
                colored_svg("#123456", &format!("pack {index}")),
            )
            .expect("pack icon");
        }
        let shared = Arc::new(super::super::icons::SharedIconCache::new());
        let mut cache = super::super::icons::NativeIconCache::from_shared(Arc::clone(&shared));
        for index in 0..6 {
            cache.set_icon_pack_at(
                &pack.root,
                NativeIconPack::new(format!("Pack{index}"), false, 16),
            );
            assert!(cache.pack_icon("copy").is_some());
        }
        let stats = shared.stats();
        assert!(stats.icon_packs <= super::super::icons::SHARED_ICON_PACK_CAP);
        assert!(stats.bytes <= super::super::icons::SHARED_ICON_CACHE_MAX_BYTES);
        assert_eq!(stats.icon_packs, super::super::icons::SHARED_ICON_PACK_CAP);
        shared.clear();
        assert_eq!(shared.stats().entries(), 0);
        cache.clear();
    }
}
