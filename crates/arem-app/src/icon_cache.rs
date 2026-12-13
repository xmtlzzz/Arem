use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arem_core::{ItemAction, MenuIconData, ResolvedOrigin};
use gpui_kit::{
    App, Asset, Global, Image, ImageFormat, Img, ObjectFit, Styled, StyledImage, Window, hash, img,
    px,
};

mod pack;
pub(crate) use pack::IconPack;

type PixelKey = (u32, u32, u64);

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

fn image_from_rgba(data: &MenuIconData) -> Option<Arc<Image>> {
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
}
