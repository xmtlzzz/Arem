//! Flicker-free offscreen 32-bit top-down BGRA `DIBSection` renderer with strict GDI RAII.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use arem_core::MenuViewItem;
use windows::Win32::Foundation::{LPARAM, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, EnumFontFamiliesExW, FW_NORMAL, GdiFlush, GetDC,
    GetTextExtentPoint32W, HBITMAP, HDC, HFONT, HGDIOBJ, IntersectClipRect, LOGFONTW,
    OUT_DEFAULT_PRECIS, ReleaseDC, RestoreDC, SRCCOPY, SaveDC, SelectObject, SetBkMode,
    SetTextColor, TEXTMETRICW, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SPI_SETNONCLIENTMETRICS,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows_core::PCWSTR;

use crate::WinError;

use super::icon_pack::NativeIconPack;
use super::icons::{NativeIconCache, SemanticGlyph, composite_rgba_icon_clipped};
use super::layout::{RectF, dpi_scale, scale_px};
use super::state::{ActiveSelection, NativeMenuState, column_divider_x};
use super::theme::{Color, NativeMenuPalette};

/// Retained offscreen drawing DIBs strictly larger than 1 MiB are released when the warm host
/// stays idle after hiding.
pub(super) const LARGE_SURFACE_BYTES: usize = 1024 * 1024;

fn surface_byte_len(width: i32, height: i32) -> Option<usize> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    width.checked_mul(height)?.checked_mul(4)
}

/// RAII guard restoring the previously selected GDI object before leaving scope.
struct SelectedGdiObject {
    dc: HDC,
    previous: HGDIOBJ,
}

impl SelectedGdiObject {
    fn select(dc: HDC, object: HGDIOBJ) -> Option<Self> {
        let previous = unsafe { SelectObject(dc, object) };
        (!previous.is_invalid()).then_some(Self { dc, previous })
    }
}

impl Drop for SelectedGdiObject {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.previous);
        }
    }
}

/// RAII wrapper around an owned GDI `HFONT`.
struct OwnedFont(HFONT);

impl OwnedFont {
    fn create(pixel_height: i32) -> Result<Self, WinError> {
        let height = pixel_height.max(8);
        let face = system_menu_font_face();
        let font = unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                PCWSTR(face.as_ptr()),
            )
        };
        if font.is_invalid() {
            return Err(WinError::Unavailable("CreateFontW failed"));
        }
        Ok(Self(font))
    }

    fn handle(&self) -> HGDIOBJ {
        HGDIOBJ(self.0.0)
    }
}

static SYSTEM_MENU_FONT_GENERATION: AtomicU64 = AtomicU64::new(1);
static SYSTEM_MENU_FONT_CACHE: Mutex<Option<(u64, Arc<[u16]>)>> = Mutex::new(None);

fn system_menu_font_generation() -> u64 {
    SYSTEM_MENU_FONT_GENERATION.load(Ordering::Acquire)
}

/// Invalidates the cached shell menu font so the next resolution re-queries Windows and
/// renderers rebuild their GDI font handles.
pub(super) fn invalidate_system_menu_font_cache() {
    SYSTEM_MENU_FONT_GENERATION.fetch_add(1, Ordering::AcqRel);
    let mut cache = SYSTEM_MENU_FONT_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *cache = None;
}

/// Whether a `WM_SETTINGCHANGE` `wParam` can affect the system menu font.
pub(super) fn should_refresh_menu_font_on_setting_change(wp: usize) -> bool {
    wp == 0 || wp == SPI_SETNONCLIENTMETRICS.0 as usize
}

/// Resolves the shell menu font through an invalidatable cache. Non-Chinese Windows 11 may
/// not have the CJK supplemental face, while the system menu metric always names a font
/// that is actually installed. Hot paths only acquire the cache lock, never Win32 APIs.
fn system_menu_font_face() -> Arc<[u16]> {
    let generation = system_menu_font_generation();
    let mut cache = SYSTEM_MENU_FONT_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some((cached_generation, face)) = cache.as_ref()
        && *cached_generation == generation
    {
        return Arc::clone(face);
    }
    let face: Arc<[u16]> = query_system_menu_font_face()
        .or_else(|| {
            font_family_installed("Microsoft YaHei UI").then(|| "Microsoft YaHei UI".to_owned())
        })
        .unwrap_or_else(|| "Segoe UI".to_owned())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<u16>>()
        .into();
    *cache = Some((generation, Arc::clone(&face)));
    face
}

fn query_system_menu_font_face() -> Option<String> {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            size_of::<NONCLIENTMETRICSW>() as u32,
            Some((&raw mut metrics).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !ok {
        return None;
    }
    menu_font_face_from_units(&metrics.lfMenuFont.lfFaceName)
}

fn menu_font_face_from_units(units: &[u16]) -> Option<String> {
    let len = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    let face = String::from_utf16(&units[..len]).ok()?;
    let face = face.trim();
    (!face.is_empty()).then(|| face.to_owned())
}

fn font_family_installed(face: &str) -> bool {
    let mut logfont = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    let capacity = logfont.lfFaceName.len().saturating_sub(1);
    let wide: Vec<u16> = face.encode_utf16().take(capacity).collect();
    logfont.lfFaceName[..wide.len()].copy_from_slice(&wide);
    let dc = unsafe { GetDC(None) };
    if dc.is_invalid() {
        return false;
    }
    let mut found = false;
    unsafe {
        let _ = EnumFontFamiliesExW(
            dc,
            &logfont,
            Some(enum_font_family_found),
            LPARAM((&raw mut found) as isize),
            0,
        );
        let _ = ReleaseDC(None, dc);
    }
    found
}

unsafe extern "system" fn enum_font_family_found(
    _logfont: *const LOGFONTW,
    _textmetric: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    if let Some(found) = unsafe { (lparam.0 as *mut bool).as_mut() } {
        *found = true;
    }
    0
}

impl Drop for OwnedFont {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0.0));
        }
    }
}

/// Owned offscreen 32-bit top-down BGRA `DIBSection` bound to a memory `HDC`.
///
/// Guarantees deterministic GDI cleanup in strict reverse selection order:
/// deselect bitmap -> `DeleteObject(HBITMAP)` -> `DeleteDC(HDC)`.
pub struct OffscreenSurface {
    width: i32,
    height: i32,
    byte_len: usize,
    dc: HDC,
    bitmap: HBITMAP,
    previous_bitmap: HGDIOBJ,
    bits: NonNull<u8>,
}

impl OffscreenSurface {
    pub fn new(width: i32, height: i32) -> Result<Self, WinError> {
        if width <= 0 || height <= 0 {
            return Err(WinError::InvalidInput(
                "surface dimensions must be positive",
            ));
        }
        let Some((byte_len, image_size)) = surface_byte_len(width, height)
            .and_then(|len| u32::try_from(len).ok().map(|size| (len, size)))
        else {
            return Err(WinError::InvalidInput(
                "surface dimensions overflow DIB byte size",
            ));
        };
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(WinError::Unavailable("CreateCompatibleDC failed"));
        }

        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: image_size,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut raw_bits = std::ptr::null_mut();
        let bitmap = match unsafe {
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut raw_bits, None, 0)
        } {
            Ok(bmp) if !bmp.is_invalid() => bmp,
            Ok(_) => {
                unsafe {
                    let _ = DeleteDC(dc);
                }
                return Err(WinError::Unavailable("CreateDIBSection returned null"));
            }
            Err(err) => {
                unsafe {
                    let _ = DeleteDC(dc);
                }
                return Err(err.into());
            }
        };

        let Some(bits) = NonNull::new(raw_bits.cast::<u8>()) else {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(dc);
            }
            return Err(WinError::Unavailable(
                "CreateDIBSection returned null pixel buffer",
            ));
        };

        let previous_bitmap = unsafe { SelectObject(dc, HGDIOBJ(bitmap.0)) };
        if previous_bitmap.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(dc);
            }
            return Err(WinError::Unavailable(
                "SelectObject failed for offscreen DIB",
            ));
        }

        Ok(Self {
            width,
            height,
            byte_len,
            dc,
            bitmap,
            previous_bitmap,
            bits,
        })
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// Total byte size of the top-down 32-bit BGRA pixel buffer.
    pub(super) fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// Flushes pending GDI commands and returns a read-only BGRA32 top-down slice.
    pub fn pixels(&self) -> &[u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits.as_ptr(), self.byte_len)
        }
    }

    /// Flushes pending GDI commands and returns a mutable BGRA32 top-down slice.
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits.as_ptr(), self.byte_len)
        }
    }

    /// Samples the RGB color at device pixel `(x, y)` (returning opaque `Color::rgb`).
    pub fn pixel_rgb(&self, x: i32, y: i32) -> Option<Color> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        let pixels = self.pixels();
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        Some(Color::rgb(pixels[idx + 2], pixels[idx + 1], pixels[idx]))
    }

    /// Single-blit submission to a window paint `HDC` (`WM_PAINT`).
    pub fn blit_to(&self, target_dc: HDC) -> Result<(), WinError> {
        unsafe {
            BitBlt(
                target_dc,
                0,
                0,
                self.width,
                self.height,
                Some(self.dc),
                0,
                0,
                SRCCOPY,
            )?;
        }
        Ok(())
    }
}

impl Drop for OffscreenSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.previous_bitmap.is_invalid() {
                let _ = SelectObject(self.dc, self.previous_bitmap);
            }
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

struct FontCache {
    dpi: u32,
    font_size_tenths: u32,
    face_generation: u64,
    normal: OwnedFont,
    small: OwnedFont,
}

/// Reusable offscreen menu renderer caching DPI-scaled ClearType fonts, DIBSurface, and icons.
pub struct NativeMenuRenderer {
    surface: Option<OffscreenSurface>,
    fonts: Option<FontCache>,
    icons: NativeIconCache,
    #[cfg(test)]
    render_calls: usize,
    #[cfg(test)]
    paint_calls: usize,
}

impl Default for NativeMenuRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeMenuRenderer {
    pub fn new() -> Self {
        Self {
            surface: None,
            fonts: None,
            icons: NativeIconCache::new(),
            #[cfg(test)]
            render_calls: 0,
            #[cfg(test)]
            paint_calls: 0,
        }
    }

    /// Renderer that reuses the process-wide bounded icon cache, so warm native popup opens
    /// never re-decode native RGBA, re-extract Shell/disk program icons, or re-rasterize glyphs.
    pub fn with_shared_icons() -> Self {
        Self {
            surface: None,
            fonts: None,
            icons: NativeIconCache::shared(),
            #[cfg(test)]
            render_calls: 0,
            #[cfg(test)]
            paint_calls: 0,
        }
    }

    /// Renderer backed by an explicit icon cache, for isolated shared instances in tests.
    pub fn with_icon_cache(icons: NativeIconCache) -> Self {
        Self {
            surface: None,
            fonts: None,
            icons,
            #[cfg(test)]
            render_calls: 0,
            #[cfg(test)]
            paint_calls: 0,
        }
    }

    /// Applies the active local icon pack configuration under `%APPDATA%\Arem\icons`.
    pub fn set_icon_pack(&mut self, pack: NativeIconPack) {
        self.icons.set_icon_pack(pack);
    }

    /// Applies an explicit local icon pack root (used by tests and embedded callers).
    pub fn set_icon_pack_at(&mut self, root: impl AsRef<std::path::Path>, pack: NativeIconPack) {
        self.icons.set_icon_pack_at(root, pack);
    }

    /// Reloads the active icon pack variant from disk.
    pub fn reload_icon_pack(&mut self) {
        self.icons.reload_icon_pack();
    }

    pub fn surface(&self) -> Option<&OffscreenSurface> {
        self.surface.as_ref()
    }

    pub fn icon_cache_mut(&mut self) -> &mut NativeIconCache {
        &mut self.icons
    }

    /// Prepares only the lightweight DPI-scaled GDI font cache for the hidden warm host.
    /// Does not allocate the offscreen DIB surface or make anything visible.
    pub(super) fn prewarm_fonts(&mut self, dpi: u32, font_size: f32) -> Result<(), WinError> {
        self.ensure_fonts(dpi.max(96), font_size)
    }

    #[cfg(test)]
    pub(super) fn reset_frame_counters(&mut self) {
        self.render_calls = 0;
        self.paint_calls = 0;
    }

    #[cfg(test)]
    pub(super) fn note_paint(&mut self) {
        self.paint_calls += 1;
    }

    #[cfg(test)]
    pub(super) fn render_count(&self) -> usize {
        self.render_calls
    }

    #[cfg(test)]
    pub(super) fn paint_count(&self) -> usize {
        self.paint_calls
    }

    #[cfg(test)]
    pub(super) fn font_cache_key(&self) -> Option<(u32, u32)> {
        self.fonts
            .as_ref()
            .map(|fonts| (fonts.dpi, fonts.font_size_tenths))
    }

    /// Drops only the retained drawing DIB; cleanup runs through `OffscreenSurface::drop` and
    /// cached fonts, icons, and the hidden window stay warm.
    pub(super) fn discard_surface(&mut self) {
        self.surface = None;
    }

    /// Drops cached GDI fonts so the next render rebuilds them from the current system font.
    pub(super) fn invalidate_font_cache(&mut self) {
        self.fonts = None;
    }

    /// Renders the complete menu frame into the internal offscreen `DIBSection` at `dpi`.
    pub fn render(
        &mut self,
        state: &NativeMenuState,
        dpi: u32,
    ) -> Result<&OffscreenSurface, WinError> {
        let dpi = dpi.max(96);
        let scale = dpi_scale(dpi);
        let palette = *state.palette();
        let layout = state.layout();

        let width = scale_px(layout.size.0, dpi).max(1);
        let height = scale_px(layout.size.1, dpi).max(1);

        self.ensure_surface(width, height)?;
        self.ensure_fonts(dpi, palette.font_size)?;

        let surface = self.surface.as_mut().expect("surface ensured");
        let fonts = self.fonts.as_ref().expect("fonts ensured");
        let full_clip = (0, 0, width, height);

        // Phase 1: Fill background, frame border, chrome shapes, hover pills, and alpha icons.
        {
            let pixels = surface.pixels_mut();
            fill_solid(pixels, width as usize, height as usize, palette.background);
            let border_px = if palette.high_contrast {
                scale_px(2.0, dpi).max(2)
            } else {
                1
            };
            draw_frame_border(
                pixels,
                width as usize,
                height as usize,
                border_px,
                palette.border,
            );

            // Quick-action toolbar shapes & icons.
            if state.quick_bar_visible() {
                let total = state.view().quick_actions.len();
                let icon_px = scale_px(palette.icon_size, dpi).max(12) as u32;
                let pill_radius = if palette.rounded_corners && !palette.high_contrast {
                    4.0 * scale
                } else {
                    0.0
                };

                for (idx, quick) in state.view().quick_actions.iter().enumerate() {
                    let Some(rect) = layout.quick_button_rect(idx, total) else {
                        continue;
                    };
                    let px_rect = rect_to_px(rect, scale);
                    let selected =
                        quick.enabled && state.selection() == Some(ActiveSelection::QuickBar(idx));
                    if selected {
                        fill_rounded_rect(
                            pixels,
                            width as usize,
                            height as usize,
                            px_rect,
                            pill_radius,
                            palette.quick_hover,
                            full_clip,
                        );
                        if palette.high_contrast {
                            stroke_rect_px(
                                pixels,
                                width as usize,
                                height as usize,
                                px_rect,
                                1,
                                palette.border,
                                full_clip,
                            );
                        }
                    }

                    let tint = if !quick.enabled {
                        palette.disabled
                    } else if selected {
                        palette.hover_foreground
                    } else {
                        palette.foreground
                    };
                    let opacity = if quick.enabled { 1.0 } else { 0.42 };
                    if let Some(decoded) =
                        self.icons
                            .resolve(&quick.icon, Some(SemanticGlyph::File), icon_px, tint)
                    {
                        let ix = px_rect.0 + ((px_rect.2 - px_rect.0) - icon_px as i32) / 2;
                        let iy = px_rect.1 + ((px_rect.3 - px_rect.1) - icon_px as i32) / 2;
                        composite_rgba_icon_clipped(
                            pixels,
                            width as usize,
                            height as usize,
                            ix,
                            iy,
                            icon_px,
                            &decoded.rgba,
                            decoded.width,
                            decoded.height,
                            opacity,
                            full_clip,
                        );
                    }
                }

                // Bottom divider under quick bar.
                let div_y = scale_px(layout.quick_bar_rect.bottom() - 2.0, dpi);
                let x0 = scale_px(layout.quick_bar_rect.x + 2.0, dpi);
                let x1 = scale_px(layout.quick_bar_rect.right() - 2.0, dpi);
                draw_hline(
                    pixels,
                    width as usize,
                    height as usize,
                    x0,
                    x1,
                    div_y,
                    palette.separator,
                    full_clip,
                );
            }

            // Search box chrome & search icon.
            if state.search_box_visible() {
                let srect = rect_to_px(layout.search_bar_rect, scale);
                let radius = if palette.rounded_corners && !palette.high_contrast {
                    5.0 * scale
                } else {
                    0.0
                };
                fill_rounded_rect(
                    pixels,
                    width as usize,
                    height as usize,
                    srect,
                    radius,
                    palette.surface_elevated,
                    full_clip,
                );
                let border_color = if state.search_active() || !state.ime_composition().is_empty() {
                    palette.accent
                } else {
                    palette.border
                };
                stroke_rect_px(
                    pixels,
                    width as usize,
                    height as usize,
                    srect,
                    if palette.high_contrast { 2 } else { 1 },
                    border_color,
                    full_clip,
                );
                let icon_px = scale_px((palette.icon_size - 2.0).max(12.0), dpi) as u32;
                let glyph = self
                    .icons
                    .glyph(SemanticGlyph::Search, icon_px, palette.muted);
                let ix = srect.0 + scale_px(7.0, dpi);
                let iy = srect.1 + ((srect.3 - srect.1) - icon_px as i32) / 2;
                composite_rgba_icon_clipped(
                    pixels,
                    width as usize,
                    height as usize,
                    ix,
                    iy,
                    icon_px,
                    &glyph.rgba,
                    glyph.width,
                    glyph.height,
                    1.0,
                    full_clip,
                );
            }

            // Submenu breadcrumb header chrome.
            if state.breadcrumb_visible() {
                let brect = rect_to_px(layout.breadcrumb_rect, scale);
                if state.breadcrumb_hovered() {
                    let radius = if palette.rounded_corners && !palette.high_contrast {
                        4.0 * scale
                    } else {
                        0.0
                    };
                    fill_rounded_rect(
                        pixels,
                        width as usize,
                        height as usize,
                        brect,
                        radius,
                        palette.hover,
                        full_clip,
                    );
                }
                let icon_px = scale_px(13.0, dpi).max(10) as u32;
                let glyph = self.icons.glyph(
                    SemanticGlyph::ChevronLeft,
                    icon_px,
                    if state.breadcrumb_hovered() {
                        palette.hover_foreground
                    } else {
                        palette.muted
                    },
                );
                let ix = brect.0 + scale_px(4.0, dpi);
                let iy = brect.1 + ((brect.3 - brect.1) - icon_px as i32) / 2;
                composite_rgba_icon_clipped(
                    pixels,
                    width as usize,
                    height as usize,
                    ix,
                    iy,
                    icon_px,
                    &glyph.rgba,
                    glyph.width,
                    glyph.height,
                    1.0,
                    full_clip,
                );
                let div_y = scale_px(layout.breadcrumb_rect.bottom() + 1.5, dpi);
                draw_hline(
                    pixels,
                    width as usize,
                    height as usize,
                    brect.0 + 2,
                    brect.2 - 2,
                    div_y,
                    palette.separator,
                    full_clip,
                );
            }

            // Multi-column vertical dividers.
            let content_clip = rect_to_px(layout.content_rect, scale);
            for col_idx in 1..layout.columns.len() {
                if let Some(div_x_logical) = column_divider_x(layout, col_idx) {
                    let dx = scale_px(div_x_logical, dpi);
                    draw_vline(
                        pixels,
                        width as usize,
                        height as usize,
                        dx,
                        content_clip.1 + 2,
                        content_clip.3 - 2,
                        palette.separator,
                        content_clip,
                    );
                }
            }

            // Menu rows (highlights, separators, icons, checkmarks, submenu chevrons).
            paint_rows_pixels(
                pixels,
                width as usize,
                height as usize,
                state,
                &palette,
                dpi,
                content_clip,
                &mut self.icons,
            );
        }

        // Phase 2: ClearType text via GDI DrawTextW on the same offscreen DC.
        let mut ime_underline: Option<(i32, i32, i32, Color)> = None;
        unsafe {
            let dc = surface.dc();
            SetBkMode(dc, TRANSPARENT);

            // Search box text + IME composition preview.
            if state.search_box_visible() {
                let srect = rect_to_px(layout.search_bar_rect, scale);
                let text_left = srect.0 + scale_px(26.0, dpi);
                let text_right = srect.2 - scale_px(6.0, dpi);
                let text_top = srect.1 + 1;
                let text_bottom = srect.3 - 1;
                let _font_guard = SelectedGdiObject::select(dc, fonts.normal.handle());

                if state.query().is_empty() && state.ime_composition().is_empty() {
                    let placeholder = "搜索菜单…";
                    draw_text_line(
                        dc,
                        placeholder,
                        RECT {
                            left: text_left,
                            top: text_top,
                            right: text_right,
                            bottom: text_bottom,
                        },
                        palette.muted,
                        false,
                    );
                } else {
                    let mut cursor_x = text_left;
                    if !state.query().is_empty() {
                        let query_w = measure_text_px(dc, state.query());
                        draw_text_line(
                            dc,
                            state.query(),
                            RECT {
                                left: cursor_x,
                                top: text_top,
                                right: text_right,
                                bottom: text_bottom,
                            },
                            palette.foreground,
                            false,
                        );
                        cursor_x = (cursor_x + query_w).min(text_right);
                    }
                    if !state.ime_composition().is_empty() && cursor_x < text_right {
                        let comp_w = measure_text_px(dc, state.ime_composition());
                        let comp_color = palette.accent;
                        draw_text_line(
                            dc,
                            state.ime_composition(),
                            RECT {
                                left: cursor_x,
                                top: text_top,
                                right: text_right,
                                bottom: text_bottom,
                            },
                            comp_color,
                            false,
                        );
                        let end_x = (cursor_x + comp_w).min(text_right);
                        let line_y = text_bottom - scale_px(3.0, dpi).max(2);
                        ime_underline = Some((cursor_x, end_x, line_y, comp_color));
                    }
                }
            }

            // Submenu breadcrumb text.
            if state.breadcrumb_visible() {
                let brect = rect_to_px(layout.breadcrumb_rect, scale);
                let _font_guard = SelectedGdiObject::select(dc, fonts.small.handle());
                let trail: Vec<&str> = state
                    .submenu_stack()
                    .iter()
                    .map(|l| l.title.as_str())
                    .collect();
                let label = format!("返回  {}", trail.join(" › "));
                let color = if state.breadcrumb_hovered() {
                    palette.hover_foreground
                } else {
                    palette.muted
                };
                draw_text_line(
                    dc,
                    &label,
                    RECT {
                        left: brect.0 + scale_px(20.0, dpi),
                        top: brect.1,
                        right: brect.2 - scale_px(6.0, dpi),
                        bottom: brect.3,
                    },
                    color,
                    false,
                );
            }

            // Menu items text clipped strictly to content_rect.
            let saved_dc = SaveDC(dc);
            let content_clip = rect_to_px(layout.content_rect, scale);
            IntersectClipRect(
                dc,
                content_clip.0,
                content_clip.1,
                content_clip.2,
                content_clip.3,
            );
            paint_rows_text(dc, state, &palette, dpi, fonts);
            if saved_dc != 0 {
                let _ = RestoreDC(dc, saved_dc);
            }
            // Publish the batched ClearType text into the DIB before the frame is sampled or
            // blitted (including from another thread), matching the pre-cache behavior.
            let _ = GdiFlush();
        }

        // Phase 3: IME composition underline drawn cleanly on top of the ClearType text.
        // `pixels_mut` also flushes before the CPU touches the DIB bits.
        if let Some((x0, x1, y, color)) = ime_underline {
            let pixels = surface.pixels_mut();
            let thickness = scale_px(1.5, dpi).max(1);
            for dy in 0..thickness {
                draw_hline(
                    pixels,
                    width as usize,
                    height as usize,
                    x0,
                    x1,
                    y + dy,
                    color,
                    full_clip,
                );
            }
        }

        #[cfg(test)]
        {
            self.render_calls += 1;
        }
        Ok(self.surface.as_ref().expect("surface present"))
    }

    fn ensure_surface(&mut self, width: i32, height: i32) -> Result<(), WinError> {
        let recreate = self
            .surface
            .as_ref()
            .is_none_or(|s| s.width() != width || s.height() != height);
        if recreate {
            // Drop old surface BEFORE creating new surface to keep peak GDI count minimal.
            self.surface = None;
            self.surface = Some(OffscreenSurface::new(width, height)?);
        }
        Ok(())
    }

    fn ensure_fonts(&mut self, dpi: u32, font_size: f32) -> Result<(), WinError> {
        let tenths = (font_size * 10.0).round() as u32;
        let face_generation = system_menu_font_generation();
        let recreate = self.fonts.as_ref().is_none_or(|f| {
            f.dpi != dpi || f.font_size_tenths != tenths || f.face_generation != face_generation
        });
        if recreate {
            self.fonts = None;
            let normal_px = scale_px(font_size, dpi).max(10);
            let small_px = scale_px((font_size - 2.0).max(10.0), dpi).max(9);
            self.fonts = Some(FontCache {
                dpi,
                font_size_tenths: tenths,
                face_generation,
                normal: OwnedFont::create(normal_px)?,
                small: OwnedFont::create(small_px)?,
            });
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_rows_pixels(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    state: &NativeMenuState,
    palette: &NativeMenuPalette,
    dpi: u32,
    content_clip: (i32, i32, i32, i32),
    icons: &mut NativeIconCache,
) {
    let layout = state.layout();
    let items = state.visible_items();
    if items.is_empty() {
        return;
    }

    let scale = dpi_scale(dpi);
    let icon_px = scale_px(palette.icon_size, dpi).max(12) as u32;
    let chevron_px = scale_px(12.0, dpi).max(10) as u32;
    let pill_radius = if palette.rounded_corners && !palette.high_contrast {
        5.0 * scale
    } else {
        0.0
    };
    for (col_idx, range) in layout.column_ranges(items) {
        let col_rect = rect_to_px(layout.column_rect(col_idx), scale);
        let scroll = if layout.columns.is_empty() {
            state.scroll_offset()
        } else {
            0.0
        };
        for (idx, top, bottom) in layout.clipped_row_device_bounds_iter(
            items,
            range,
            scroll,
            dpi,
            (content_clip.1, content_clip.3),
        ) {
            let item = &items[idx];
            match item {
                MenuViewItem::Separator => {
                    let mid_y = (top + bottom) / 2;
                    let inset = scale_px(8.0, dpi);
                    draw_hline(
                        pixels,
                        width,
                        height,
                        col_rect.0 + inset,
                        col_rect.2 - inset,
                        mid_y,
                        palette.separator,
                        content_clip,
                    );
                }
                MenuViewItem::Action(row) => {
                    let selected =
                        row.enabled && state.selection() == Some(ActiveSelection::Item(idx));
                    let row_rect = (col_rect.0, top, col_rect.2, bottom);
                    if selected {
                        paint_selection_pill(
                            pixels,
                            width,
                            height,
                            row_rect,
                            pill_radius,
                            palette,
                            dpi,
                            content_clip,
                        );
                    }

                    let icon_x = col_rect.0 + scale_px(8.0, dpi);
                    let icon_y = top + ((bottom - top) - icon_px as i32) / 2;
                    let tint = if !row.enabled {
                        palette.disabled
                    } else if selected {
                        palette.selection_foreground
                    } else {
                        palette.foreground
                    };
                    let opacity = if row.enabled { 1.0 } else { 0.42 };

                    if row.checked {
                        let check_color = if !row.enabled {
                            palette.disabled
                        } else if selected {
                            palette.selection_foreground
                        } else {
                            palette.accent
                        };
                        let check = icons.glyph(SemanticGlyph::Check, icon_px, check_color);
                        composite_rgba_icon_clipped(
                            pixels,
                            width,
                            height,
                            icon_x,
                            icon_y,
                            icon_px,
                            &check.rgba,
                            check.width,
                            check.height,
                            opacity,
                            content_clip,
                        );
                    } else if let Some(decoded) = icons.resolve(&row.icon, None, icon_px, tint) {
                        composite_rgba_icon_clipped(
                            pixels,
                            width,
                            height,
                            icon_x,
                            icon_y,
                            icon_px,
                            &decoded.rgba,
                            decoded.width,
                            decoded.height,
                            opacity,
                            content_clip,
                        );
                    }
                }
                MenuViewItem::SubMenu(sub) => {
                    let enabled = sub.enabled;
                    let selected = enabled && state.selection() == Some(ActiveSelection::Item(idx));
                    let row_rect = (col_rect.0, top, col_rect.2, bottom);
                    if selected {
                        paint_selection_pill(
                            pixels,
                            width,
                            height,
                            row_rect,
                            pill_radius,
                            palette,
                            dpi,
                            content_clip,
                        );
                    }

                    let icon_x = col_rect.0 + scale_px(8.0, dpi);
                    let icon_y = top + ((bottom - top) - icon_px as i32) / 2;
                    let tint = if !enabled {
                        palette.disabled
                    } else if selected {
                        palette.selection_foreground
                    } else {
                        palette.foreground
                    };
                    let opacity = if enabled { 1.0 } else { 0.42 };

                    if let Some(decoded) =
                        icons.resolve(&sub.icon, Some(SemanticGlyph::Folder), icon_px, tint)
                    {
                        composite_rgba_icon_clipped(
                            pixels,
                            width,
                            height,
                            icon_x,
                            icon_y,
                            icon_px,
                            &decoded.rgba,
                            decoded.width,
                            decoded.height,
                            opacity,
                            content_clip,
                        );
                    }

                    let chev_color = if !sub.is_expandable() {
                        palette.disabled
                    } else if selected {
                        palette.selection_foreground
                    } else {
                        palette.muted
                    };
                    let chevron = icons.glyph(SemanticGlyph::ChevronRight, chevron_px, chev_color);
                    let chev_x = col_rect.2 - scale_px(8.0, dpi) - chevron_px as i32;
                    let chev_y = top + ((bottom - top) - chevron_px as i32) / 2;
                    composite_rgba_icon_clipped(
                        pixels,
                        width,
                        height,
                        chev_x,
                        chev_y,
                        chevron_px,
                        &chevron.rgba,
                        chevron.width,
                        chevron.height,
                        1.0,
                        content_clip,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_selection_pill(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    row_rect: (i32, i32, i32, i32),
    radius: f32,
    palette: &NativeMenuPalette,
    dpi: u32,
    clip: (i32, i32, i32, i32),
) {
    let inset_y = scale_px(1.0, dpi).max(1);
    let pill = (
        row_rect.0 + 1,
        row_rect.1 + inset_y,
        row_rect.2 - 1,
        (row_rect.3 - inset_y).max(row_rect.1 + inset_y + 1),
    );
    fill_rounded_rect(pixels, width, height, pill, radius, palette.selection, clip);
    if !palette.high_contrast {
        // Subtle 3px Fluent accent indicator bar on the left edge of the selected row.
        let bar_w = scale_px(3.0, dpi).max(2);
        let bar_inset = scale_px(6.0, dpi).max(3);
        let bar = (
            pill.0 + 1,
            (pill.1 + bar_inset).min((pill.1 + pill.3) / 2),
            pill.0 + 1 + bar_w,
            (pill.3 - bar_inset).max((pill.1 + pill.3) / 2 + 1),
        );
        fill_rounded_rect(
            pixels,
            width,
            height,
            bar,
            bar_w as f32 * 0.5,
            palette.accent,
            clip,
        );
    }
}

fn paint_rows_text(
    dc: HDC,
    state: &NativeMenuState,
    palette: &NativeMenuPalette,
    dpi: u32,
    fonts: &FontCache,
) {
    let layout = state.layout();
    let items = state.visible_items();
    let scale = dpi_scale(dpi);
    let content_px = rect_to_px(layout.content_rect, scale);

    if items.is_empty() {
        let _font_guard = SelectedGdiObject::select(dc, fonts.normal.handle());
        let label = if state.pending_expand().is_some() {
            "正在加载…"
        } else if state.filtering() {
            "无匹配项"
        } else {
            "空菜单"
        };
        draw_text_line(
            dc,
            label,
            RECT {
                left: content_px.0 + scale_px(10.0, dpi),
                top: content_px.1 + scale_px(6.0, dpi),
                right: content_px.2 - scale_px(10.0, dpi),
                bottom: content_px.1 + scale_px(38.0, dpi),
            },
            palette.muted,
            false,
        );
        return;
    }

    let text_left_pad = scale_px(8.0 + palette.icon_size + 10.0, dpi);
    let action_right_pad = scale_px(10.0, dpi);
    let submenu_right_pad = scale_px(24.0, dpi);
    for (col_idx, range) in layout.column_ranges(items) {
        let col_rect = rect_to_px(layout.column_rect(col_idx), scale);
        let scroll = if layout.columns.is_empty() {
            state.scroll_offset()
        } else {
            0.0
        };
        for (idx, top, bottom) in layout.clipped_row_device_bounds_iter(
            items,
            range,
            scroll,
            dpi,
            (content_px.1, content_px.3),
        ) {
            match &items[idx] {
                MenuViewItem::Separator => {}
                MenuViewItem::Action(row) => {
                    let selected =
                        row.enabled && state.selection() == Some(ActiveSelection::Item(idx));
                    let color = if !row.enabled {
                        palette.disabled
                    } else if selected {
                        palette.selection_foreground
                    } else {
                        palette.foreground
                    };
                    let mut title_right = col_rect.2 - action_right_pad;

                    // Draw dimmed breadcrumb trail on the right when filtering nested items.
                    if let Some(crumb) = state.filtered_breadcrumb(idx)
                        && !crumb.is_empty()
                    {
                        let crumb_text = crumb.join(" › ");
                        let _small_guard = SelectedGdiObject::select(dc, fonts.small.handle());
                        let max_crumb = ((col_rect.2 - col_rect.0) / 3).max(scale_px(40.0, dpi));
                        let crumb_w = measure_text_px(dc, &crumb_text).min(max_crumb);
                        let crumb_left =
                            (title_right - crumb_w).max(col_rect.0 + text_left_pad + 30);
                        let crumb_color = if selected && palette.high_contrast {
                            palette.selection_foreground
                        } else {
                            palette.muted
                        };
                        draw_text_line(
                            dc,
                            &crumb_text,
                            RECT {
                                left: crumb_left,
                                top,
                                right: title_right,
                                bottom,
                            },
                            crumb_color,
                            true,
                        );
                        title_right =
                            (crumb_left - scale_px(6.0, dpi)).max(col_rect.0 + text_left_pad);
                    }

                    let _normal_guard = SelectedGdiObject::select(dc, fonts.normal.handle());
                    draw_text_line(
                        dc,
                        &row.title,
                        RECT {
                            left: col_rect.0 + text_left_pad,
                            top,
                            right: title_right,
                            bottom,
                        },
                        color,
                        false,
                    );
                }
                MenuViewItem::SubMenu(sub) => {
                    let selected =
                        sub.enabled && state.selection() == Some(ActiveSelection::Item(idx));
                    let color = if !sub.enabled {
                        palette.disabled
                    } else if selected {
                        palette.selection_foreground
                    } else {
                        palette.foreground
                    };
                    let _normal_guard = SelectedGdiObject::select(dc, fonts.normal.handle());
                    draw_text_line(
                        dc,
                        &sub.title,
                        RECT {
                            left: col_rect.0 + text_left_pad,
                            top,
                            right: col_rect.2 - submenu_right_pad,
                            bottom,
                        },
                        color,
                        false,
                    );
                }
            }
        }
    }
}

const STACK_UTF16_CAPACITY: usize = 256;

/// Runs `f` with the full UTF-16 encoding of `text`, using a fixed stack buffer for short
/// strings and falling back to a complete heap buffer (never truncated) for longer strings.
fn with_utf16<R>(text: &str, f: impl FnOnce(&mut [u16]) -> R) -> R {
    let mut stack = [0u16; STACK_UTF16_CAPACITY];
    let mut len = 0usize;
    let mut units = text.encode_utf16();
    let mut overflow = None;
    for unit in units.by_ref() {
        if len == STACK_UTF16_CAPACITY {
            overflow = Some(unit);
            break;
        }
        stack[len] = unit;
        len += 1;
    }
    if let Some(unit) = overflow {
        let mut heap = Vec::with_capacity(text.len());
        heap.extend_from_slice(&stack[..len]);
        heap.push(unit);
        heap.extend(units);
        return f(&mut heap);
    }
    f(&mut stack[..len])
}

fn draw_text_line(dc: HDC, text: &str, mut rect: RECT, color: Color, align_right: bool) {
    if rect.right <= rect.left || rect.bottom <= rect.top || text.is_empty() {
        return;
    }
    let mut flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
    flags |= if align_right { DT_RIGHT } else { DT_LEFT };
    with_utf16(text, |wide| unsafe {
        SetTextColor(dc, color.to_colorref());
        let _ = DrawTextW(dc, wide, &mut rect, flags);
    });
}

fn measure_text_px(dc: HDC, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut size = SIZE::default();
    with_utf16(text, |wide| unsafe {
        if GetTextExtentPoint32W(dc, wide, &mut size).as_bool() {
            size.cx.max(0)
        } else {
            0
        }
    })
}

fn rect_to_px(rect: RectF, scale: f32) -> (i32, i32, i32, i32) {
    let left = (rect.x * scale).round() as i32;
    let top = (rect.y * scale).round() as i32;
    let right = (rect.right() * scale).round() as i32;
    let bottom = (rect.bottom() * scale).round() as i32;
    (left, top, right, bottom)
}

fn fill_solid(pixels: &mut [u8], width: usize, height: usize, color: Color) {
    if width == 0 || height == 0 {
        return;
    }
    let bgra = color.opaque().to_bgra();
    let stride = width * 4;
    let Some(len) = stride.checked_mul(height) else {
        return;
    };
    let Some(pixels) = pixels.get_mut(..len) else {
        return;
    };
    let Some(first_row) = pixels.get_mut(..stride) else {
        return;
    };
    for chunk in first_row.as_chunks_mut::<4>().0 {
        chunk.copy_from_slice(&bgra);
    }
    // Duplicate the first row in exponentially growing blocks (memmove per block) instead
    // of storing the same pixel four bytes at a time.
    let mut filled = 1usize;
    while filled < height {
        let rows = (height - filled).min(filled);
        pixels.copy_within(0..rows * stride, filled * stride);
        filled += rows;
    }
}

fn draw_frame_border(pixels: &mut [u8], width: usize, height: usize, thickness: i32, color: Color) {
    let clip = (0, 0, width as i32, height as i32);
    stroke_rect_px(pixels, width, height, clip, thickness, color, clip);
}

fn stroke_rect_px(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    rect: (i32, i32, i32, i32),
    thickness: i32,
    color: Color,
    clip: (i32, i32, i32, i32),
) {
    let t = thickness.max(1);
    for i in 0..t {
        draw_hline(
            pixels,
            width,
            height,
            rect.0,
            rect.2,
            rect.1 + i,
            color,
            clip,
        );
        draw_hline(
            pixels,
            width,
            height,
            rect.0,
            rect.2,
            rect.3 - 1 - i,
            color,
            clip,
        );
        draw_vline(
            pixels,
            width,
            height,
            rect.0 + i,
            rect.1,
            rect.3,
            color,
            clip,
        );
        draw_vline(
            pixels,
            width,
            height,
            rect.2 - 1 - i,
            rect.1,
            rect.3,
            color,
            clip,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_hline(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    x0: i32,
    x1: i32,
    y: i32,
    color: Color,
    clip: (i32, i32, i32, i32),
) {
    let top = clip.1.max(0);
    let bottom = clip.3.min(height as i32);
    if y < top || y >= bottom {
        return;
    }
    let left = x0.max(clip.0).max(0);
    let right = x1.min(clip.2).min(width as i32);
    if left >= right {
        return;
    }
    let bgra = color.opaque().to_bgra();
    for x in left..right {
        let idx = ((y as usize) * width + (x as usize)) * 4;
        pixels[idx..idx + 4].copy_from_slice(&bgra);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_vline(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y0: i32,
    y1: i32,
    color: Color,
    clip: (i32, i32, i32, i32),
) {
    let left = clip.0.max(0);
    let right = clip.2.min(width as i32);
    if x < left || x >= right {
        return;
    }
    let top = y0.max(clip.1).max(0);
    let bottom = y1.min(clip.3).min(height as i32);
    if top >= bottom {
        return;
    }
    let bgra = color.opaque().to_bgra();
    for y in top..bottom {
        let idx = ((y as usize) * width + (x as usize)) * 4;
        pixels[idx..idx + 4].copy_from_slice(&bgra);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    rect: (i32, i32, i32, i32),
    radius: f32,
    color: Color,
    clip: (i32, i32, i32, i32),
) {
    let left = rect.0.max(clip.0).max(0);
    let top = rect.1.max(clip.1).max(0);
    let right = rect.2.min(clip.2).min(width as i32);
    let bottom = rect.3.min(clip.3).min(height as i32);
    if left >= right || top >= bottom {
        return;
    }
    let bgra = color.opaque().to_bgra();
    if radius <= 0.5 {
        for y in top..bottom {
            for x in left..right {
                let idx = ((y as usize) * width + (x as usize)) * 4;
                pixels[idx..idx + 4].copy_from_slice(&bgra);
            }
        }
        return;
    }
    let rw = (rect.2 - rect.0) as f32;
    let rh = (rect.3 - rect.1) as f32;
    let r = radius.min(rw * 0.5).min(rh * 0.5);
    let cx = rect.0 as f32 + rw * 0.5;
    let cy = rect.1 as f32 + rh * 0.5;
    let hx = rw * 0.5 - r;
    let hy = rh * 0.5 - r;

    for y in top..bottom {
        let py = y as f32 + 0.5;
        let qy = (py - cy).abs() - hy;
        for x in left..right {
            let px = x as f32 + 0.5;
            let qx = (px - cx).abs() - hx;
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let idx = ((y as usize) * width + (x as usize)) * 4;
            if cov >= 0.999 {
                pixels[idx..idx + 4].copy_from_slice(&bgra);
            } else {
                let a = (cov * 255.0).round() as u16;
                let inv = 255 - a;
                pixels[idx] =
                    ((u16::from(color.b) * a + u16::from(pixels[idx]) * inv + 127) / 255) as u8;
                pixels[idx + 1] =
                    ((u16::from(color.g) * a + u16::from(pixels[idx + 1]) * inv + 127) / 255) as u8;
                pixels[idx + 2] =
                    ((u16::from(color.r) * a + u16::from(pixels[idx + 2]) * inv + 127) / 255) as u8;
                pixels[idx + 3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static FONT_CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn utf16_temp_slice_matches_full_encoding_for_short_and_long_text() {
        let capacity = STACK_UTF16_CAPACITY;
        let mut surrogate_exact = "a".repeat(capacity - 2);
        surrogate_exact.push('😀');
        let mut surrogate_crossing = "a".repeat(capacity - 1);
        surrogate_crossing.push('😀');
        let cases = [
            String::new(),
            "a".to_owned(),
            "菜单 🙂".to_owned(),
            "a".repeat(capacity - 1),
            "a".repeat(capacity),
            "a".repeat(capacity + 1),
            surrogate_exact,
            surrogate_crossing,
            "😀".repeat(capacity / 2),
            "😀".repeat(capacity / 2 + 1),
            "中文菜单项测试".repeat(capacity),
            "长中文🙂emoji😀混合".repeat(capacity / 4),
        ];
        for text in cases {
            let expected: Vec<u16> = text.encode_utf16().collect();
            let actual = with_utf16(&text, |units| units.to_vec());
            assert_eq!(actual, expected, "utf16 mismatch for {} bytes", text.len());
            assert_eq!(
                String::from_utf16(&actual).expect("well-formed utf16"),
                text,
                "text must not be truncated or corrupted"
            );
        }
    }

    #[test]
    fn menu_font_face_parses_nul_terminated_utf16_and_rejects_empty_names() {
        let mut units = [0u16; 32];
        for (slot, unit) in units.iter_mut().zip("Segoe UI".encode_utf16()) {
            *slot = unit;
        }
        assert_eq!(
            menu_font_face_from_units(&units).as_deref(),
            Some("Segoe UI")
        );
        assert_eq!(menu_font_face_from_units(&[0u16; 32]), None);

        let mut spaces = [0u16; 32];
        for (slot, unit) in spaces.iter_mut().zip("   ".encode_utf16()) {
            *slot = unit;
        }
        assert_eq!(menu_font_face_from_units(&spaces), None);
        let full: Vec<u16> = "Microsoft YaHei UI".encode_utf16().collect();
        assert_eq!(
            menu_font_face_from_units(&full).as_deref(),
            Some("Microsoft YaHei UI")
        );
    }

    #[test]
    fn system_menu_font_face_is_cached_non_empty_and_nul_terminated() {
        let _guard = FONT_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let face = system_menu_font_face();
        assert!(face.len() >= 2);
        assert_eq!(face.last(), Some(&0));
        assert!(!face[..face.len() - 1].contains(&0));
        let decoded = String::from_utf16(&face[..face.len() - 1]).expect("valid UTF-16 font name");
        assert!(!decoded.trim().is_empty());
        assert!(
            Arc::ptr_eq(&face, &system_menu_font_face()),
            "unchanged generation must reuse the cached font face"
        );
        if let Some(queried) = query_system_menu_font_face() {
            let expected: Vec<u16> = queried.encode_utf16().chain([0]).collect();
            assert_eq!(face.as_ref(), expected.as_slice());
        }
        assert!(font_family_installed(&decoded));
        assert!(!font_family_installed("Arem-Nonexistent-Font-Face-XYZ"));
        assert!(OwnedFont::create(14).is_ok());
    }

    #[test]
    fn invalidating_system_menu_font_cache_re_resolves_nul_terminated_utf16() {
        let _guard = FONT_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let previous = system_menu_font_face();
        invalidate_system_menu_font_cache();
        let refreshed = system_menu_font_face();
        assert!(
            !Arc::ptr_eq(&previous, &refreshed),
            "invalidation must force a fresh font face resolution"
        );
        assert!(refreshed.len() >= 2);
        assert_eq!(refreshed.last(), Some(&0));
        assert!(!refreshed[..refreshed.len() - 1].contains(&0));
        let decoded =
            String::from_utf16(&refreshed[..refreshed.len() - 1]).expect("valid UTF-16 font name");
        assert!(!decoded.trim().is_empty());
        if let Some(queried) = query_system_menu_font_face() {
            let expected: Vec<u16> = queried.encode_utf16().chain([0]).collect();
            assert_eq!(refreshed.as_ref(), expected.as_slice());
        }
    }

    #[test]
    fn setting_change_filter_matches_nonclient_metrics_and_zero_only() {
        assert!(should_refresh_menu_font_on_setting_change(0));
        assert!(should_refresh_menu_font_on_setting_change(
            SPI_SETNONCLIENTMETRICS.0 as usize
        ));
        assert!(!should_refresh_menu_font_on_setting_change(
            SPI_GETNONCLIENTMETRICS.0 as usize
        ));
        assert!(!should_refresh_menu_font_on_setting_change(1));
        assert!(!should_refresh_menu_font_on_setting_change(usize::MAX));
    }

    #[test]
    fn invalidate_font_cache_drops_renderer_fonts_for_rebuild() {
        let _guard = FONT_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut renderer = NativeMenuRenderer::new();
        renderer.prewarm_fonts(144, 14.0).expect("prewarm fonts");
        assert_eq!(renderer.font_cache_key(), Some((144, 140)));
        renderer.invalidate_font_cache();
        assert_eq!(renderer.font_cache_key(), None);
        renderer.prewarm_fonts(144, 14.0).expect("rebuild fonts");
        assert_eq!(renderer.font_cache_key(), Some((144, 140)));
    }
}
