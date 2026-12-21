//! Premultiplied alpha RGBA icon compositing, DPI-scaled procedural glyphs, and session caching.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use arem_core::{IconSourceKind, MenuIconData, MenuIconRef};

use super::icon_pack::{
    MAX_ICON_PACK_BYTES, default_icon_pack_root, icon_pack_stamp, load_native_icon_pack_in,
    valid_icon_pack_name,
};
pub use super::icon_pack::{NativeIconPack, NativeIconPackImages};
use super::theme::Color;
use crate::icon::{ExtractedIconRgba, extract_path_icon_raw_rgba, is_unc_network_path};

/// Largest edge accepted for a decoded native/file icon bitmap.
///
/// Bounds memory and rejects corrupt headers before any pixel compositing happens.
pub const MAX_DECODED_ICON_DIMENSION: u32 = 1024;

/// Largest local icon file inspected for a custom `MenuIconRef::key` path (16 MiB).
pub const CUSTOM_ICON_FILE_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Number of ordered attempts produced by [`ResolvedIconSource::plan`] (four sources + `None`).
pub const RESOLVED_ICON_ATTEMPTS: usize = 5;

/// Straight RGBA8 image buffer decoded or rasterized for Win32 menu blitting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedRgba {
    fn expected_len(width: u32, height: u32) -> Option<usize> {
        if width == 0
            || height == 0
            || width > MAX_DECODED_ICON_DIMENSION
            || height > MAX_DECODED_ICON_DIMENSION
        {
            return None;
        }
        (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)
    }

    /// Decodes a `MenuIconData` payload, rejecting zero-sized, oversized, or mismatched buffers.
    ///
    /// A rejected payload never reaches the compositor, so a corrupt Explorer/Shell bitmap can
    /// never be blitted as an opaque black rectangle on a dark menu surface.
    pub fn from_menu_icon(data: &MenuIconData) -> Option<Self> {
        let width = data.width;
        let height = data.height;
        let expected = Self::expected_len(width, height)?;
        let rgba = data.decode_rgba()?;
        (rgba.len() == expected).then_some(Self {
            width,
            height,
            rgba,
        })
    }

    fn from_extracted(icon: ExtractedIconRgba) -> Option<Self> {
        let ExtractedIconRgba {
            width,
            height,
            rgba,
        } = icon;
        let expected = Self::expected_len(width, height)?;
        (rgba.len() == expected).then_some(Self {
            width,
            height,
            rgba,
        })
    }
}

/// Ordered provenance of the pixels a Win32 menu row actually draws.
///
/// The renderer walks these attempts in order and stops at the first drawable source, so a
/// broken custom icon file degrades to the original Explorer bitmap, then to the inferred
/// launch-program icon, then to a semantic glyph, and finally to a clean transparent slot —
/// never to a synthesized opaque black bitmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedIconSource {
    /// Explicit local image/icon file path referenced by a rule.
    CustomFile,
    /// Captured Explorer native `HMENU` RGBA bitmap.
    Native,
    /// Automatically extracted executable icon from a custom `Launch` target.
    LaunchProgram,
    /// Bundled Arem semantic built-in glyph.
    SemanticGlyph(SemanticGlyph),
    /// Nothing drawable: the renderer must leave the icon slot fully transparent.
    None,
}

impl ResolvedIconSource {
    /// Plans the ordered resolution attempts for `icon`, highest priority first.
    ///
    /// `custom_file_valid` must be the outcome of [`custom_icon_file_is_usable`] for a
    /// [`MenuIconRef::is_file_path`] key, or `false` when the caller already attempted that
    /// source. Unused trailing attempts are [`Self::None`].
    pub fn plan(icon: &MenuIconRef, custom_file_valid: bool) -> [Self; RESOLVED_ICON_ATTEMPTS] {
        let key = icon
            .key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        let file_key = key.is_some_and(MenuIconRef::is_file_path);
        let custom = (file_key && custom_file_valid).then_some(Self::CustomFile);
        let native = icon.native.as_ref().map(|_| Self::Native);
        let launch = icon
            .launch_program
            .as_deref()
            .map(str::trim)
            .filter(|program| !program.is_empty())
            .map(|_| Self::LaunchProgram);
        // A file path is never a semantic key: a missing custom file must NOT degrade into the
        // generic `File` glyph (which would mask the real fallback) — it resolves to `None`.
        let glyph = key
            .filter(|key| !MenuIconRef::is_file_path(key))
            .and_then(|key| SemanticGlyph::from_key(Some(key)))
            .map(Self::SemanticGlyph);

        let attempts = [custom, native, launch, glyph].into_iter().flatten();
        let mut plan = [Self::None; RESOLVED_ICON_ATTEMPTS];
        for (slot, source) in plan.iter_mut().zip(attempts) {
            *slot = source;
        }
        plan
    }
}

/// Metadata captured when a custom icon file was last accepted.
///
/// Length plus last-write time is cheap to re-read and catches truncation, replacement, and
/// edits; deletion is caught by the failed metadata query itself.
#[derive(Clone, Copy)]
struct CustomFileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl CustomFileStamp {
    fn matches(self, other: Self) -> bool {
        self.len == other.len && self.modified == other.modified
    }
}

/// Upper bound on how long a validated custom icon file is trusted before its metadata is read
/// again. Kept well under one second so edits and deletions surface on the next redraw.
const CUSTOM_ICON_FILE_RECHECK_TTL: Duration = Duration::from_millis(500);

/// Reads the metadata stamp for a custom icon file, with the same rejections as
/// [`custom_icon_file_is_usable`].
fn custom_icon_file_stamp(path: &str) -> Option<CustomFileStamp> {
    let trimmed = path.trim();
    if trimmed.is_empty() || is_unc_network_path(trimmed) {
        return None;
    }
    let metadata = std::fs::metadata(Path::new(trimmed)).ok()?;
    let len = metadata.len();
    if !metadata.is_file() || len == 0 || len > CUSTOM_ICON_FILE_MAX_BYTES {
        return None;
    }
    Some(CustomFileStamp {
        len,
        modified: metadata.modified().ok(),
    })
}

/// Bounded, side-effect-free check of a custom icon file path before any Win32 extraction.
///
/// Rejects empty paths, directories, zero-byte files, unreadable paths, and files larger than
/// [`CUSTOM_ICON_FILE_MAX_BYTES`] immediately, so a missing or hostile path never reaches the
/// Shell/disk icon extractor.
pub fn custom_icon_file_is_usable(path: &str) -> bool {
    custom_icon_file_stamp(path).is_some()
}

/// Pure provenance classifier for a resolved native/file icon.
///
/// Returns the effective [`IconSourceKind`] the renderer will draw and whether a requested
/// custom icon file was unusable and the resolution fell back to a lower-priority drawable
/// source (the original Explorer bitmap or the inferred launch program).
pub fn classify_native_icon_resolution(
    icon: &MenuIconRef,
    custom_file_valid: bool,
) -> (IconSourceKind, bool) {
    let file_key = icon
        .key
        .as_deref()
        .map(str::trim)
        .is_some_and(MenuIconRef::is_file_path);
    let resolved = ResolvedIconSource::plan(icon, custom_file_valid)
        .into_iter()
        .find(|source| *source != ResolvedIconSource::None);
    match resolved {
        Some(ResolvedIconSource::CustomFile) => (IconSourceKind::CustomFile, false),
        Some(ResolvedIconSource::Native) => (IconSourceKind::Native, file_key),
        Some(ResolvedIconSource::LaunchProgram) => (IconSourceKind::AppInferred, file_key),
        Some(ResolvedIconSource::SemanticGlyph(_)) => (IconSourceKind::BuiltIn, file_key),
        Some(ResolvedIconSource::None) | None => (IconSourceKind::None, false),
    }
}

/// Composites a straight RGBA8 source icon onto a top-down 32-bit BGRA surface using
/// premultiplied bilinear scaling and Porter-Duff `source-over` blending.
///
/// Premultiplying before bilinear interpolation guarantees zero dark halo or black box
/// artifacts around semi-transparent edges on dark, light, and high-contrast surfaces.
#[allow(clippy::too_many_arguments)]
pub fn composite_rgba_icon(
    dst_bgra: &mut [u8],
    dst_width: usize,
    dst_height: usize,
    dst_x: i32,
    dst_y: i32,
    dst_size: u32,
    src_rgba: &[u8],
    src_width: u32,
    src_height: u32,
    opacity: f32,
) {
    composite_rgba_icon_clipped(
        dst_bgra,
        dst_width,
        dst_height,
        dst_x,
        dst_y,
        dst_size,
        src_rgba,
        src_width,
        src_height,
        opacity,
        (0, 0, dst_width as i32, dst_height as i32),
    );
}

/// Same as [`composite_rgba_icon`], restricted to device-pixel clip bounds `(left, top, right, bottom)`.
#[allow(clippy::too_many_arguments)]
pub fn composite_rgba_icon_clipped(
    dst_bgra: &mut [u8],
    dst_width: usize,
    dst_height: usize,
    dst_x: i32,
    dst_y: i32,
    dst_size: u32,
    src_rgba: &[u8],
    src_width: u32,
    src_height: u32,
    opacity: f32,
    clip: (i32, i32, i32, i32),
) {
    if dst_size == 0 || src_width == 0 || src_height == 0 || opacity <= 0.0 {
        return;
    }
    let expected_src = (src_width as usize)
        .saturating_mul(src_height as usize)
        .saturating_mul(4);
    if src_rgba.len() != expected_src || dst_bgra.len() < dst_width * dst_height * 4 {
        return;
    }

    let opacity = opacity.clamp(0.0, 1.0);
    let clip_left = clip.0.max(0);
    let clip_top = clip.1.max(0);
    let clip_right = clip.2.min(dst_width as i32);
    let clip_bottom = clip.3.min(dst_height as i32);
    if clip_left >= clip_right || clip_top >= clip_bottom {
        return;
    }

    let size_i32 = dst_size as i32;
    let start_x = dst_x.max(clip_left);
    let start_y = dst_y.max(clip_top);
    let end_x = (dst_x + size_i32).min(clip_right);
    let end_y = (dst_y + size_i32).min(clip_bottom);
    if start_x >= end_x || start_y >= end_y {
        return;
    }

    let fast_1to1 = src_width == dst_size && src_height == dst_size;
    let scale_x = src_width as f32 / dst_size as f32;
    let scale_y = src_height as f32 / dst_size as f32;

    for py in start_y..end_y {
        let local_y = (py - dst_y) as u32;
        for px in start_x..end_x {
            let local_x = (px - dst_x) as u32;
            let (pr, pg, pb, pa) = if fast_1to1 {
                let idx = ((local_y * src_width + local_x) * 4) as usize;
                premultiply_rgba(
                    src_rgba[idx],
                    src_rgba[idx + 1],
                    src_rgba[idx + 2],
                    src_rgba[idx + 3],
                    opacity,
                )
            } else {
                sample_premultiplied_bilinear(
                    src_rgba,
                    src_width,
                    src_height,
                    (local_x as f32 + 0.5) * scale_x - 0.5,
                    (local_y as f32 + 0.5) * scale_y - 0.5,
                    opacity,
                )
            };

            if pa == 0 {
                continue;
            }
            let dst_idx = ((py as usize) * dst_width + (px as usize)) * 4;
            if pa == 255 {
                dst_bgra[dst_idx] = pb;
                dst_bgra[dst_idx + 1] = pg;
                dst_bgra[dst_idx + 2] = pr;
                dst_bgra[dst_idx + 3] = 255;
            } else {
                let inv_a = 255 - u16::from(pa);
                let db = u16::from(dst_bgra[dst_idx]);
                let dg = u16::from(dst_bgra[dst_idx + 1]);
                let dr = u16::from(dst_bgra[dst_idx + 2]);
                let da = u16::from(dst_bgra[dst_idx + 3]);
                dst_bgra[dst_idx] = (u16::from(pb) + (db * inv_a + 127) / 255).min(255) as u8;
                dst_bgra[dst_idx + 1] = (u16::from(pg) + (dg * inv_a + 127) / 255).min(255) as u8;
                dst_bgra[dst_idx + 2] = (u16::from(pr) + (dr * inv_a + 127) / 255).min(255) as u8;
                dst_bgra[dst_idx + 3] = (u16::from(pa) + (da * inv_a + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn premultiply_rgba(r: u8, g: u8, b: u8, a: u8, opacity: f32) -> (u8, u8, u8, u8) {
    let eff_a = if opacity >= 0.999 {
        u16::from(a)
    } else {
        (f32::from(a) * opacity).round().clamp(0.0, 255.0) as u16
    };
    if eff_a == 0 {
        return (0, 0, 0, 0);
    }
    let pr = ((u16::from(r) * eff_a + 127) / 255) as u8;
    let pg = ((u16::from(g) * eff_a + 127) / 255) as u8;
    let pb = ((u16::from(b) * eff_a + 127) / 255) as u8;
    (pr, pg, pb, eff_a as u8)
}

fn sample_premultiplied_bilinear(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    fx: f32,
    fy: f32,
    opacity: f32,
) -> (u8, u8, u8, u8) {
    let max_x = (src_w - 1) as i32;
    let max_y = (src_h - 1) as i32;
    let x0 = (fx.floor() as i32).clamp(0, max_x);
    let y0 = (fy.floor() as i32).clamp(0, max_y);
    let x1 = (x0 + 1).clamp(0, max_x);
    let y1 = (y0 + 1).clamp(0, max_y);
    let tx = (fx - x0 as f32).clamp(0.0, 1.0);
    let ty = (fy - y0 as f32).clamp(0.0, 1.0);

    let fetch = |x: i32, y: i32| -> [f32; 4] {
        let idx = ((y as u32 * src_w + x as u32) * 4) as usize;
        let a = f32::from(src_rgba[idx + 3]) / 255.0;
        [
            f32::from(src_rgba[idx]) * a,
            f32::from(src_rgba[idx + 1]) * a,
            f32::from(src_rgba[idx + 2]) * a,
            f32::from(src_rgba[idx + 3]),
        ]
    };

    let c00 = fetch(x0, y0);
    let c10 = fetch(x1, y0);
    let c01 = fetch(x0, y1);
    let c11 = fetch(x1, y1);

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let pr = (c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11) * opacity;
    let pg = (c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11) * opacity;
    let pb = (c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11) * opacity;
    let pa = (c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11) * opacity;

    let a_u8 = pa.round().clamp(0.0, 255.0) as u8;
    (
        pr.round().clamp(0.0, f32::from(a_u8)) as u8,
        pg.round().clamp(0.0, f32::from(a_u8)) as u8,
        pb.round().clamp(0.0, f32::from(a_u8)) as u8,
        a_u8,
    )
}

/// Procedural resolution-independent semantic glyphs for quick-bar, chrome, and built-in items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticGlyph {
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    Properties,
    Folder,
    FolderOpen,
    FolderPlus,
    Terminal,
    Code,
    Search,
    File,
    Refresh,
    Undo,
    Redo,
    Settings,
    Link,
    Shield,
    Star,
    Pin,
    Plus,
    Archive,
    Eye,
    Globe,
    Git,
    Play,
    Window,
    Desktop,
    Drive,
    Download,
    ChevronRight,
    ChevronLeft,
    Check,
    Close,
}

impl SemanticGlyph {
    /// Resolves any icon key or Explorer native verb to a semantic glyph.
    pub fn from_key(key: Option<&str>) -> Option<Self> {
        let raw = key?.trim();
        if raw.is_empty() || raw.eq_ignore_ascii_case("auto") {
            return None;
        }
        let lowered = raw.to_ascii_lowercase();
        let canonical =
            arem_core::context::native_command(&lowered).map_or(lowered.as_str(), |cmd| cmd.icon);
        let glyph = match canonical {
            "cut" | "scissors" => Self::Cut,
            "copy" => Self::Copy,
            "paste" | "clipboard" => Self::Paste,
            "rename" | "edit" | "pencil" => Self::Rename,
            "delete" | "trash" => Self::Delete,
            "properties" | "info" => Self::Properties,
            "folder" => Self::Folder,
            "folder-open" => Self::FolderOpen,
            "folder-plus" => Self::FolderPlus,
            "terminal" => Self::Terminal,
            "code" | "braces" => Self::Code,
            "search" => Self::Search,
            "file" | "file-text" | "printer" => Self::File,
            "refresh" | "reload" | "rotate-cw" => Self::Refresh,
            "undo" | "rotate-ccw" => Self::Undo,
            "redo" => Self::Redo,
            "settings" | "wrench" | "palette" | "sort" | "group" | "ellipsis" | "power" => {
                Self::Settings
            }
            "link" | "share" | "external-link" => Self::Link,
            "shield" => Self::Shield,
            "star" | "star-off" => Self::Star,
            "pin" | "pin-off" => Self::Pin,
            "plus" => Self::Plus,
            "archive" | "archive-restore" => Self::Archive,
            "eye" => Self::Eye,
            "globe" | "network" | "cloud" => Self::Globe,
            "git" => Self::Git,
            "play" | "eject" => Self::Play,
            "windows" | "rows" | "columns" | "minimize" => Self::Window,
            "desktop" | "user" | "users" => Self::Desktop,
            "drive" => Self::Drive,
            "download" => Self::Download,
            "chevron" | "chevron-right" => Self::ChevronRight,
            "chevron-left" => Self::ChevronLeft,
            "check" => Self::Check,
            "close" => Self::Close,
            _ => Self::File,
        };
        Some(glyph)
    }
}

/// Rasterizes a crisp anti-aliased semantic glyph in `[0..16]` logical space at any pixel size.
pub fn rasterize_glyph(glyph: SemanticGlyph, size: u32, color: Color) -> DecodedRgba {
    let size = size.max(8);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let inv = 16.0 / size as f32;
    let aa = inv * 0.85;

    for y in 0..size {
        let gy = (y as f32 + 0.5) * inv;
        for x in 0..size {
            let gx = (x as f32 + 0.5) * inv;
            let dist = glyph_sdf(glyph, gx, gy);
            let coverage = ((0.5 * aa - dist) / aa).clamp(0.0, 1.0);
            let alpha = (coverage * f32::from(color.a)).round().clamp(0.0, 255.0) as u8;
            if alpha > 0 {
                let idx = ((y * size + x) * 4) as usize;
                rgba[idx] = color.r;
                rgba[idx + 1] = color.g;
                rgba[idx + 2] = color.b;
                rgba[idx + 3] = alpha;
            }
        }
    }
    DecodedRgba {
        width: size,
        height: size,
        rgba,
    }
}

fn glyph_sdf(glyph: SemanticGlyph, x: f32, y: f32) -> f32 {
    const STROKE: f32 = 0.72;
    match glyph {
        SemanticGlyph::Cut => {
            let r1 = (sd_circle(x, y, 4.6, 11.4, 2.2)).abs() - 0.68;
            let r2 = (sd_circle(x, y, 11.4, 11.4, 2.2)).abs() - 0.68;
            let b1 = sd_segment(x, y, 5.6, 9.6, 12.2, 2.6) - 0.68;
            let b2 = sd_segment(x, y, 10.4, 9.6, 3.8, 2.6) - 0.68;
            r1.min(r2).min(b1).min(b2)
        }
        SemanticGlyph::Copy => {
            let back = sd_rect_outline(x, y, 2.6, 2.6, 10.0, 10.6, 1.0, 0.65);
            let front = sd_rect_outline(x, y, 5.6, 5.2, 13.4, 13.4, 1.0, 0.68);
            // Mask back interior overlapping front to keep clean layering.
            let front_fill = sd_rounded_box(x, y, 9.5, 9.3, 3.7, 3.9, 1.0);
            let clean_back = back.max(-front_fill);
            clean_back.min(front)
        }
        SemanticGlyph::Paste => {
            let board = sd_rect_outline(x, y, 3.2, 3.4, 12.8, 14.0, 1.2, 0.68);
            let clip = sd_rect_outline(x, y, 5.6, 1.8, 10.4, 4.4, 0.7, 0.62);
            let line1 = sd_segment(x, y, 5.6, 7.6, 10.4, 7.6) - 0.58;
            let line2 = sd_segment(x, y, 5.6, 10.4, 9.4, 10.4) - 0.58;
            board.min(clip).min(line1).min(line2)
        }
        SemanticGlyph::Rename => {
            let body = sd_segment(x, y, 4.2, 11.8, 11.6, 4.4) - 1.55;
            let inner = sd_segment(x, y, 4.8, 11.2, 11.0, 5.0) - 0.45;
            let outline = body.max(-inner);
            let tip = sd_segment(x, y, 2.4, 13.6, 4.5, 11.5) - 0.68;
            let cap = sd_segment(x, y, 10.4, 3.2, 12.8, 5.6) - 0.58;
            let under = sd_segment(x, y, 8.2, 13.6, 13.6, 13.6) - 0.58;
            outline.min(tip).min(cap).min(under)
        }
        SemanticGlyph::Delete => {
            let top = sd_segment(x, y, 2.6, 4.2, 13.4, 4.2) - 0.68;
            let handle = sd_rect_outline(x, y, 6.0, 2.0, 10.0, 4.2, 0.5, 0.60);
            let bin = sd_rect_outline(x, y, 3.8, 4.4, 12.2, 13.8, 1.0, 0.68);
            let s1 = sd_segment(x, y, 6.6, 6.8, 6.6, 11.6) - 0.55;
            let s2 = sd_segment(x, y, 9.4, 6.8, 9.4, 11.6) - 0.55;
            top.min(handle).min(bin).min(s1).min(s2)
        }
        SemanticGlyph::Properties => {
            let ring = (sd_circle(x, y, 8.0, 8.0, 5.8)).abs() - 0.70;
            let dot = sd_circle(x, y, 8.0, 5.1, 0.85);
            let stem = sd_segment(x, y, 8.0, 7.4, 8.0, 11.3) - 0.72;
            ring.min(dot).min(stem)
        }
        SemanticGlyph::Folder => {
            let tab = sd_rounded_box(x, y, 5.0, 4.4, 2.6, 1.4, 0.6);
            let body = sd_rounded_box(x, y, 8.0, 9.2, 5.8, 4.0, 1.1);
            let union = tab.min(body);
            union.abs() - 0.66
        }
        SemanticGlyph::FolderOpen => {
            let back = sd_rect_outline(x, y, 2.2, 3.4, 13.2, 12.6, 1.0, 0.65);
            let flap = sd_segment(x, y, 2.4, 12.6, 4.4, 7.4)
                .min(sd_segment(x, y, 4.4, 7.4, 14.0, 7.4))
                .min(sd_segment(x, y, 14.0, 7.4, 12.2, 12.6))
                - 0.65;
            back.min(flap)
        }
        SemanticGlyph::FolderPlus => {
            let folder = glyph_sdf(SemanticGlyph::Folder, x, y);
            let h = sd_segment(x, y, 6.2, 9.4, 9.8, 9.4) - 0.58;
            let v = sd_segment(x, y, 8.0, 7.6, 8.0, 11.2) - 0.58;
            folder.min(h).min(v)
        }
        SemanticGlyph::Terminal => {
            let frame = sd_rect_outline(x, y, 2.0, 2.8, 14.0, 13.2, 1.4, 0.68);
            let a = sd_segment(x, y, 4.6, 6.2, 7.2, 8.2) - 0.65;
            let b = sd_segment(x, y, 4.6, 10.2, 7.2, 8.2) - 0.65;
            let u = sd_segment(x, y, 8.4, 10.2, 11.6, 10.2) - 0.65;
            frame.min(a).min(b).min(u)
        }
        SemanticGlyph::Code => {
            let l1 = sd_segment(x, y, 5.6, 4.8, 2.4, 8.0) - STROKE;
            let l2 = sd_segment(x, y, 2.4, 8.0, 5.6, 11.2) - STROKE;
            let r1 = sd_segment(x, y, 10.4, 4.8, 13.6, 8.0) - STROKE;
            let r2 = sd_segment(x, y, 13.6, 8.0, 10.4, 11.2) - STROKE;
            let slash = sd_segment(x, y, 9.2, 3.6, 6.8, 12.4) - 0.62;
            l1.min(l2).min(r1).min(r2).min(slash)
        }
        SemanticGlyph::Search => {
            let lens = (sd_circle(x, y, 7.0, 7.0, 4.2)).abs() - 0.72;
            let handle = sd_segment(x, y, 10.2, 10.2, 13.8, 13.8) - 0.85;
            lens.min(handle)
        }
        SemanticGlyph::File => {
            let doc = sd_rect_outline(x, y, 3.4, 2.0, 12.6, 14.0, 0.9, 0.66);
            let l1 = sd_segment(x, y, 5.6, 6.0, 10.4, 6.0) - 0.56;
            let l2 = sd_segment(x, y, 5.6, 8.6, 10.4, 8.6) - 0.56;
            let l3 = sd_segment(x, y, 5.6, 11.2, 8.8, 11.2) - 0.56;
            doc.min(l1).min(l2).min(l3)
        }
        SemanticGlyph::Refresh => {
            let ring = (sd_circle(x, y, 8.0, 8.0, 5.0)).abs() - 0.70;
            let gap = sd_rounded_box(x, y, 12.6, 4.4, 2.4, 2.4, 0.2);
            let arc = ring.max(-gap);
            let h1 = sd_segment(x, y, 10.4, 2.4, 13.0, 5.0) - 0.68;
            let h2 = sd_segment(x, y, 13.0, 5.0, 10.0, 5.8) - 0.65;
            arc.min(h1).min(h2)
        }
        SemanticGlyph::Undo => {
            let a1 = sd_segment(x, y, 3.4, 6.4, 6.2, 3.6) - STROKE;
            let a2 = sd_segment(x, y, 3.4, 6.4, 6.2, 9.2) - STROKE;
            let bar = sd_segment(x, y, 3.8, 6.4, 10.4, 6.4) - STROKE;
            let curve = sd_segment(x, y, 10.4, 6.4, 12.6, 8.8)
                .min(sd_segment(x, y, 12.6, 8.8, 10.4, 11.8))
                .min(sd_segment(x, y, 10.4, 11.8, 5.4, 11.8))
                - STROKE;
            a1.min(a2).min(bar).min(curve)
        }
        SemanticGlyph::Redo => glyph_sdf(SemanticGlyph::Undo, 16.0 - x, y),
        SemanticGlyph::Settings => {
            let outer = (sd_circle(x, y, 8.0, 8.0, 4.8)).abs() - 0.75;
            let inner = (sd_circle(x, y, 8.0, 8.0, 2.0)).abs() - 0.62;
            let t1 = sd_segment(x, y, 8.0, 1.8, 8.0, 3.2) - 0.78;
            let t2 = sd_segment(x, y, 8.0, 12.8, 8.0, 14.2) - 0.78;
            let t3 = sd_segment(x, y, 1.8, 8.0, 3.2, 8.0) - 0.78;
            let t4 = sd_segment(x, y, 12.8, 8.0, 14.2, 8.0) - 0.78;
            outer.min(inner).min(t1).min(t2).min(t3).min(t4)
        }
        SemanticGlyph::Link => {
            let a = sd_rect_outline(x, y, 2.2, 5.4, 8.8, 10.6, 2.2, 0.68);
            let b = sd_rect_outline(x, y, 7.2, 5.4, 13.8, 10.6, 2.2, 0.68);
            a.min(b)
        }
        SemanticGlyph::Shield => {
            let s1 = sd_segment(x, y, 8.0, 2.0, 13.0, 4.2) - 0.68;
            let s2 = sd_segment(x, y, 13.0, 4.2, 12.4, 9.4) - 0.68;
            let s3 = sd_segment(x, y, 12.4, 9.4, 8.0, 14.0) - 0.68;
            let s4 = sd_segment(x, y, 8.0, 14.0, 3.6, 9.4) - 0.68;
            let s5 = sd_segment(x, y, 3.6, 9.4, 3.0, 4.2) - 0.68;
            let s6 = sd_segment(x, y, 3.0, 4.2, 8.0, 2.0) - 0.68;
            s1.min(s2).min(s3).min(s4).min(s5).min(s6)
        }
        SemanticGlyph::Star => {
            let pts = [
                (8.0, 2.0),
                (9.8, 6.0),
                (14.0, 6.4),
                (10.8, 9.2),
                (11.8, 13.6),
                (8.0, 11.2),
                (4.2, 13.6),
                (5.2, 9.2),
                (2.0, 6.4),
                (6.2, 6.0),
            ];
            let mut d = f32::INFINITY;
            for i in 0..pts.len() {
                let (x1, y1) = pts[i];
                let (x2, y2) = pts[(i + 1) % pts.len()];
                d = d.min(sd_segment(x, y, x1, y1, x2, y2) - 0.62);
            }
            d
        }
        SemanticGlyph::Pin => {
            let head = sd_segment(x, y, 5.2, 3.2, 10.8, 3.2) - 0.72;
            let body = sd_segment(x, y, 6.0, 3.4, 5.2, 8.2)
                .min(sd_segment(x, y, 10.0, 3.4, 10.8, 8.2))
                .min(sd_segment(x, y, 4.0, 8.6, 12.0, 8.6))
                - 0.66;
            let needle = sd_segment(x, y, 8.0, 8.8, 8.0, 14.0) - 0.68;
            head.min(body).min(needle)
        }
        SemanticGlyph::Plus => {
            let h = sd_segment(x, y, 3.2, 8.0, 12.8, 8.0) - 0.80;
            let v = sd_segment(x, y, 8.0, 3.2, 8.0, 12.8) - 0.80;
            h.min(v)
        }
        SemanticGlyph::Archive => {
            let lid = sd_rect_outline(x, y, 2.0, 2.6, 14.0, 5.6, 0.7, 0.66);
            let box_body = sd_rect_outline(x, y, 3.0, 5.6, 13.0, 13.6, 0.8, 0.66);
            let slot = sd_segment(x, y, 6.2, 8.8, 9.8, 8.8) - 0.62;
            lid.min(box_body).min(slot)
        }
        SemanticGlyph::Eye => {
            let top = sd_segment(x, y, 2.0, 8.0, 8.0, 4.0)
                .min(sd_segment(x, y, 8.0, 4.0, 14.0, 8.0))
                - 0.68;
            let bot = sd_segment(x, y, 2.0, 8.0, 8.0, 12.0)
                .min(sd_segment(x, y, 8.0, 12.0, 14.0, 8.0))
                - 0.68;
            let pupil = sd_circle(x, y, 8.0, 8.0, 1.8);
            top.min(bot).min(pupil)
        }
        SemanticGlyph::Globe => {
            let ring = (sd_circle(x, y, 8.0, 8.0, 5.8)).abs() - 0.68;
            let eq = sd_segment(x, y, 2.4, 8.0, 13.6, 8.0) - 0.56;
            let mer = sd_segment(x, y, 8.0, 2.4, 8.0, 13.6) - 0.56;
            ring.min(eq).min(mer)
        }
        SemanticGlyph::Git => {
            let n1 = (sd_circle(x, y, 4.6, 4.0, 1.7)).abs() - 0.65;
            let n2 = (sd_circle(x, y, 4.6, 12.0, 1.7)).abs() - 0.65;
            let n3 = (sd_circle(x, y, 11.4, 5.6, 1.7)).abs() - 0.65;
            let s1 = sd_segment(x, y, 4.6, 5.8, 4.6, 10.2) - 0.65;
            let s2 = sd_segment(x, y, 11.4, 7.4, 5.6, 11.2) - 0.65;
            n1.min(n2).min(n3).min(s1).min(s2)
        }
        SemanticGlyph::Play => {
            let s1 = sd_segment(x, y, 4.8, 3.0, 12.8, 8.0) - 0.72;
            let s2 = sd_segment(x, y, 12.8, 8.0, 4.8, 13.0) - 0.72;
            let s3 = sd_segment(x, y, 4.8, 13.0, 4.8, 3.0) - 0.72;
            s1.min(s2).min(s3)
        }
        SemanticGlyph::Window => {
            let frame = sd_rect_outline(x, y, 2.2, 2.8, 13.8, 13.2, 1.0, 0.68);
            let bar = sd_segment(x, y, 2.4, 5.8, 13.6, 5.8) - 0.60;
            frame.min(bar)
        }
        SemanticGlyph::Desktop => {
            let screen = sd_rect_outline(x, y, 2.0, 2.6, 14.0, 11.0, 1.0, 0.68);
            let stand = sd_segment(x, y, 8.0, 11.0, 8.0, 13.4) - 0.68;
            let base = sd_segment(x, y, 5.2, 13.6, 10.8, 13.6) - 0.68;
            screen.min(stand).min(base)
        }
        SemanticGlyph::Drive => {
            let body = sd_rect_outline(x, y, 2.2, 5.0, 13.8, 11.6, 1.1, 0.68);
            let led = sd_circle(x, y, 11.0, 8.3, 0.9);
            body.min(led)
        }
        SemanticGlyph::Download => {
            let shaft = sd_segment(x, y, 8.0, 2.6, 8.0, 10.4) - 0.72;
            let l = sd_segment(x, y, 5.0, 7.6, 8.0, 10.6) - 0.72;
            let r = sd_segment(x, y, 11.0, 7.6, 8.0, 10.6) - 0.72;
            let tray = sd_segment(x, y, 3.0, 13.2, 13.0, 13.2) - 0.72;
            shaft.min(l).min(r).min(tray)
        }
        SemanticGlyph::ChevronRight => {
            let a = sd_segment(x, y, 5.8, 3.6, 10.4, 8.0) - 0.78;
            let b = sd_segment(x, y, 10.4, 8.0, 5.8, 12.4) - 0.78;
            a.min(b)
        }
        SemanticGlyph::ChevronLeft => {
            let a = sd_segment(x, y, 10.2, 3.6, 5.6, 8.0) - 0.78;
            let b = sd_segment(x, y, 5.6, 8.0, 10.2, 12.4) - 0.78;
            a.min(b)
        }
        SemanticGlyph::Check => {
            let a = sd_segment(x, y, 3.2, 8.4, 6.6, 11.8) - 0.85;
            let b = sd_segment(x, y, 6.6, 11.8, 13.0, 4.4) - 0.85;
            a.min(b)
        }
        SemanticGlyph::Close => {
            let a = sd_segment(x, y, 4.2, 4.2, 11.8, 11.8) - 0.78;
            let b = sd_segment(x, y, 11.8, 4.2, 4.2, 11.8) - 0.78;
            a.min(b)
        }
    }
}

fn sd_circle(px: f32, py: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((px - cx).hypot(py - cy)) - r
}

fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 0.0 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pax - bax * h).hypot(pay - bay * h)
}

fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - r).max(0.0);
    let qy = (py - cy).abs() - (hy - r).max(0.0);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[allow(clippy::too_many_arguments)]
fn sd_rect_outline(
    px: f32,
    py: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
    half_stroke: f32,
) -> f32 {
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let hx = (right - left) * 0.5;
    let hy = (bottom - top) * 0.5;
    sd_rounded_box(px, py, cx, cy, hx, hy, radius).abs() - half_stroke
}

/// Entry cap for decoded `native` RGBA icons in the bounded shared cache.
pub const SHARED_NATIVE_DECODED_CAP: usize = 128;
/// Entry cap for Shell/disk-extracted program and custom-file icons in the bounded shared cache.
pub const SHARED_PROGRAM_EXTRACTED_CAP: usize = 64;
/// Entry cap for rasterized semantic glyphs in the bounded shared cache.
pub const SHARED_GLYPH_CAP: usize = 128;

/// RGBA payload budget for decoded native icons.
pub const SHARED_NATIVE_DECODED_BYTES: usize = 384 * 1024;
/// RGBA payload budget for extracted program and custom-file icons.
pub const SHARED_PROGRAM_EXTRACTED_BYTES: usize = 192 * 1024;
/// RGBA payload budget for rasterized glyphs.
pub const SHARED_GLYPH_BYTES: usize = 128 * 1024;
/// Entry cap for decoded local icon pack variants in the bounded shared cache.
pub const SHARED_ICON_PACK_CAP: usize = 4;
/// Pixel payload budget for decoded local icon pack variants.
pub const SHARED_ICON_PACK_BYTES: usize = MAX_ICON_PACK_BYTES;

/// Hard upper bound on RGBA payload retained by one shared icon cache (704 KiB native,
/// program, and glyph artifacts plus one 8 MiB icon pack variant budget).
///
/// Entry counts alone cannot bound memory for large icons, so every bucket also enforces
/// a byte budget and evicts in deterministic insertion (FIFO) order.
pub const SHARED_ICON_CACHE_MAX_BYTES: usize = SHARED_NATIVE_DECODED_BYTES
    + SHARED_PROGRAM_EXTRACTED_BYTES
    + SHARED_GLYPH_BYTES
    + SHARED_ICON_PACK_BYTES;

/// Point-in-time occupancy of a [`SharedIconCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IconCacheStats {
    pub native_decoded: usize,
    pub program_extracted: usize,
    pub glyphs: usize,
    pub icon_packs: usize,
    /// RGBA payload bytes retained across all buckets (excluding map overhead).
    pub bytes: usize,
}

impl IconCacheStats {
    pub fn entries(self) -> usize {
        self.native_decoded + self.program_extracted + self.glyphs + self.icon_packs
    }
}

/// Heap footprint of a cached artifact, used to enforce per-bucket byte budgets.
trait CacheFootprint {
    fn footprint_bytes(&self) -> usize;
}

impl CacheFootprint for Arc<DecodedRgba> {
    fn footprint_bytes(&self) -> usize {
        self.rgba.len()
    }
}

impl CacheFootprint for Option<Arc<DecodedRgba>> {
    fn footprint_bytes(&self) -> usize {
        self.as_ref().map_or(0, |icon| icon.rgba.len())
    }
}

/// A Shell/disk extraction result, plus the last metadata validation for a custom icon file.
struct ExtractedIcon {
    decoded: Option<Arc<DecodedRgba>>,
    custom_file: Option<CustomFileValidation>,
}

/// Last successful metadata validation of a custom icon file.
#[derive(Clone, Copy)]
struct CustomFileValidation {
    stamp: CustomFileStamp,
    checked_at: Instant,
}

impl ExtractedIcon {
    /// Serves warm pixels without touching the disk while the validation TTL is fresh.
    fn fresh_custom_file(&self, now: Instant) -> Option<Arc<DecodedRgba>> {
        let validation = self.custom_file?;
        if now.saturating_duration_since(validation.checked_at) < CUSTOM_ICON_FILE_RECHECK_TTL {
            self.decoded.clone()
        } else {
            None
        }
    }

    /// Refreshes the TTL when `stamp` still matches the cached pixels; otherwise asks the
    /// caller to extract again.
    fn revalidated_custom_file(
        &mut self,
        stamp: CustomFileStamp,
        now: Instant,
    ) -> Option<Arc<DecodedRgba>> {
        if !self.custom_file?.stamp.matches(stamp) {
            return None;
        }
        let decoded = self.decoded.clone()?;
        self.custom_file.as_mut()?.checked_at = now;
        Some(decoded)
    }
}

impl CacheFootprint for ExtractedIcon {
    fn footprint_bytes(&self) -> usize {
        self.decoded.as_ref().map_or(0, |icon| icon.rgba.len())
    }
}

/// Insertion-ordered map with hard entry-count and byte caps and deterministic FIFO eviction.
///
/// Hits deliberately do not reorder entries: recency tracking would either allocate on every
/// lookup or scan the order deque on the hot path, while FIFO already keeps every working set
/// smaller than the caps fully resident.
struct BoundedCache<K, V> {
    entries: HashMap<K, V>,
    order: VecDeque<K>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl<K, V> BoundedCache<K, V>
where
    K: Eq + Hash + Clone,
    V: CacheFootprint,
{
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_entries: max_entries.max(1),
            max_bytes,
        }
    }

    fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.entries.get_mut(key)
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        let value = self.entries.remove(key)?;
        self.bytes = self.bytes.saturating_sub(value.footprint_bytes());
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
        }
        Some(value)
    }

    fn insert(&mut self, key: K, value: V) {
        let footprint = value.footprint_bytes();
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(previous.footprint_bytes());
            if let Some(position) = self.order.iter().position(|entry| entry == &key) {
                self.order.remove(position);
            }
        }
        // A single artifact larger than the whole bucket is not cacheable; keep the
        // resident working set instead of evicting it for one oversized entry.
        if footprint > self.max_bytes {
            return;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries || self.bytes + footprint > self.max_bytes)
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.footprint_bytes());
            }
        }
        self.bytes += footprint;
        self.entries.insert(key.clone(), value);
        self.order.push_back(key);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Four bounded buckets of pure CPU pixel artifacts (no GDI/USER/kernel handles).
struct IconCacheStore {
    native_decoded: BoundedCache<(u32, u32, u32, u64), Option<Arc<DecodedRgba>>>,
    program_extracted: BoundedCache<(u64, u32, bool), ExtractedIcon>,
    glyphs: BoundedCache<(SemanticGlyph, u32, Color), Arc<DecodedRgba>>,
    icon_packs: BoundedCache<PackCacheKey, CachedIconPack>,
}

impl IconCacheStore {
    fn new() -> Self {
        Self {
            native_decoded: BoundedCache::new(
                SHARED_NATIVE_DECODED_CAP,
                SHARED_NATIVE_DECODED_BYTES,
            ),
            program_extracted: BoundedCache::new(
                SHARED_PROGRAM_EXTRACTED_CAP,
                SHARED_PROGRAM_EXTRACTED_BYTES,
            ),
            glyphs: BoundedCache::new(SHARED_GLYPH_CAP, SHARED_GLYPH_BYTES),
            icon_packs: BoundedCache::new(SHARED_ICON_PACK_CAP, SHARED_ICON_PACK_BYTES),
        }
    }

    fn clear(&mut self) {
        self.native_decoded.clear();
        self.program_extracted.clear();
        self.glyphs.clear();
        self.icon_packs.clear();
    }

    fn stats(&self) -> IconCacheStats {
        IconCacheStats {
            native_decoded: self.native_decoded.len(),
            program_extracted: self.program_extracted.len(),
            glyphs: self.glyphs.len(),
            icon_packs: self.icon_packs.len(),
            bytes: self.native_decoded.bytes()
                + self.program_extracted.bytes()
                + self.glyphs.bytes()
                + self.icon_packs.bytes(),
        }
    }
}

/// Content fingerprint for a base64 RGBA icon payload.
///
/// Hashing keeps cache keys (`u32` dimensions + encoded length + 64-bit fingerprint) small
/// instead of retaining the multi-kilobyte base64 string. A fingerprint collision would only
/// substitute one already-decoded icon for another; with at most 128 resident entries and a
/// 64-bit SipHash this is not a practical concern.
fn content_fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn native_key(data: &MenuIconData) -> (u32, u32, u32, u64) {
    (
        data.width,
        data.height,
        data.rgba_base64.len() as u32,
        content_fingerprint(data.rgba_base64.as_bytes()),
    )
}

fn extracted_key(source: &str, size: u32, custom_file: bool) -> (u64, u32, bool) {
    // Preserve the case-insensitive identity of the previous session cache without
    // allocating a lowercase `String` on every warm lookup. The tag keeps a program's
    // long-lived negative result from ever standing in for a custom icon at the same path.
    let mut hasher = DefaultHasher::new();
    for byte in source.bytes() {
        hasher.write_u8(byte.to_ascii_lowercase());
    }
    (
        hasher.finish(),
        if size <= 16 { 16 } else { 32 },
        custom_file,
    )
}

fn program_key(program: &str, size: u32) -> (u64, u32, bool) {
    extracted_key(program, size, false)
}

fn custom_file_key(path: &str, size: u32) -> (u64, u32, bool) {
    extracted_key(path, size, true)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PackCacheKey {
    root: PathBuf,
    name: String,
    dark: bool,
}

struct CachedIconPack {
    stamp: u64,
    images: Option<Arc<NativeIconPackImages>>,
}

impl CacheFootprint for CachedIconPack {
    fn footprint_bytes(&self) -> usize {
        self.images
            .as_ref()
            .map_or(0, |images| images.pixel_bytes())
    }
}

/// Thread-safe, bounded cache for decoded native icons, extracted program/custom-file icons,
/// and rasterized semantic glyphs.
///
/// Values are reference-counted CPU pixel buffers only, so caching never holds a GDI, USER,
/// or kernel handle. The process-wide instance returned by [`shared_icon_cache`] backs every
/// warm native popup open; renderers created with `NativeMenuRenderer::new()` use an isolated
/// instance so standalone rendering and unit tests stay deterministic.
pub struct SharedIconCache {
    inner: Mutex<IconCacheStore>,
}

impl Default for SharedIconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedIconCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(IconCacheStore::new()),
        }
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn stats(&self) -> IconCacheStats {
        self.lock().stats()
    }

    fn pack_images(&self, root: &Path, pack: &NativeIconPack) -> Option<Arc<NativeIconPackImages>> {
        let name = pack.trimmed_name().to_owned();
        if !valid_icon_pack_name(&name) {
            return None;
        }
        let key = PackCacheKey {
            root: root.to_path_buf(),
            name: name.clone(),
            dark: pack.dark,
        };
        let stamp = icon_pack_stamp(root, &name);
        {
            let store = self.lock();
            if let Some(cached) = store.icon_packs.get(&key)
                && cached.stamp == stamp
            {
                return cached.images.clone();
            }
        }
        // File reads and image decoding happen outside the cache lock.
        let loaded = load_native_icon_pack_in(root, &name, pack.dark);
        let images = (!loaded.is_empty()).then(|| Arc::new(loaded));
        self.lock().icon_packs.insert(
            key,
            CachedIconPack {
                stamp,
                images: images.clone(),
            },
        );
        images
    }

    fn remove_icon_pack(&self, key: &PackCacheKey) {
        let _ = self.lock().icon_packs.remove(key);
    }

    /// Resolves a `MenuIconRef` with the shared contract precedence:
    /// validated custom icon file -> `native` RGBA -> `launch_program` executable icon ->
    /// semantic procedural glyph -> fallback.
    ///
    /// A `key` pointing at a custom icon file is validated and extracted first, with metadata
    /// rechecked at most once per the custom-file TTL. When the file is missing,
    /// unreadable, oversized, or its Shell extraction fails, resolution falls back to the
    /// original Explorer `native` bitmap and then to the inferred launch program, so the
    /// original icon is preserved and an icon slot is never filled with a synthesized black
    /// box.
    pub fn resolve(
        &self,
        icon: &MenuIconRef,
        fallback: Option<SemanticGlyph>,
        size: u32,
        tint: Color,
    ) -> Option<Arc<DecodedRgba>> {
        let key = icon
            .key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        let custom_path = key.filter(|key| MenuIconRef::is_file_path(key));
        let program = icon
            .launch_program
            .as_deref()
            .map(str::trim)
            .filter(|program| !program.is_empty());

        // Try the highest-priority source first. `custom_file` re-reads metadata only once
        // per TTL, so warm popup redraws never stat the file again.
        if let Some(path) = custom_path
            && let Some(decoded) = self.custom_file(path, size)
        {
            return Some(decoded);
        }

        // The custom file was absent, changed to an unusable file, or failed extraction and
        // must fall back without masking the Explorer bitmap. Plan with `false` so the
        // already-attempted custom source is skipped exactly once.
        for source in ResolvedIconSource::plan(icon, false) {
            let decoded = match source {
                ResolvedIconSource::CustomFile | ResolvedIconSource::None => None,
                ResolvedIconSource::Native => {
                    icon.native.as_ref().and_then(|native| self.native(native))
                }
                ResolvedIconSource::LaunchProgram => {
                    program.and_then(|program| self.program(program, size))
                }
                ResolvedIconSource::SemanticGlyph(glyph) => Some(self.glyph(glyph, size, tint)),
            };
            if let Some(decoded) = decoded {
                return Some(decoded);
            }
        }

        let glyph = fallback?;
        Some(self.glyph(glyph, size, tint))
    }

    pub fn glyph(&self, glyph: SemanticGlyph, size: u32, color: Color) -> Arc<DecodedRgba> {
        let key = (glyph, size.max(8), color);
        {
            let store = self.lock();
            if let Some(cached) = store.glyphs.get(&key) {
                return Arc::clone(cached);
            }
        }
        let rasterized = Arc::new(rasterize_glyph(glyph, key.1, color));
        self.lock().glyphs.insert(key, Arc::clone(&rasterized));
        rasterized
    }

    fn native(&self, data: &MenuIconData) -> Option<Arc<DecodedRgba>> {
        let key = native_key(data);
        {
            let store = self.lock();
            if let Some(cached) = store.native_decoded.get(&key) {
                return cached.clone();
            }
        }
        // Decode outside the lock so another thread never waits on base64 work.
        let decoded = DecodedRgba::from_menu_icon(data).map(Arc::new);
        self.lock().native_decoded.insert(key, decoded.clone());
        decoded
    }

    fn program(&self, program: &str, size: u32) -> Option<Arc<DecodedRgba>> {
        let key = program_key(program, size);
        {
            let store = self.lock();
            if let Some(cached) = store.program_extracted.get(&key) {
                return cached.decoded.clone();
            }
        }
        // Shell/disk extraction is the expensive path; never hold the cache lock across it.
        let decoded = extract_path_icon_raw_rgba(program, key.1)
            .and_then(DecodedRgba::from_extracted)
            .map(Arc::new);
        self.lock().program_extracted.insert(
            key,
            ExtractedIcon {
                decoded: decoded.clone(),
                custom_file: None,
            },
        );
        decoded
    }

    /// Extracts a validated custom icon file through the existing Win32 Shell/disk extractor.
    ///
    /// Successful pixels are retained with a metadata stamp and revalidated after
    /// [`CUSTOM_ICON_FILE_RECHECK_TTL`]. Failures are never cached, so a transient extraction
    /// error or a file replaced later is retried instead of poisoning the path.
    fn custom_file(&self, path: &str, size: u32) -> Option<Arc<DecodedRgba>> {
        self.custom_file_at_with(path, size, Instant::now(), extract_path_icon_raw_rgba)
    }

    fn custom_file_at_with<F>(
        &self,
        path: &str,
        size: u32,
        now: Instant,
        extract: F,
    ) -> Option<Arc<DecodedRgba>>
    where
        F: Fn(&str, u32) -> Option<ExtractedIconRgba>,
    {
        let path = path.trim();
        let key = custom_file_key(path, size);

        {
            let store = self.lock();
            if let Some(decoded) = store
                .program_extracted
                .get(&key)
                .and_then(|entry| entry.fresh_custom_file(now))
            {
                return Some(decoded);
            }
        }

        // TTL expired or no successful extraction yet: re-read metadata outside the lock.
        // Negative results are not cached, so a later redraw can retry.
        let Some(stamp) = custom_icon_file_stamp(path) else {
            self.lock().program_extracted.remove(&key);
            return None;
        };

        // Another handle may have revalidated the same file while this one was reading
        // metadata; refresh its TTL instead of extracting duplicate pixels.
        {
            let mut store = self.lock();
            if let Some(decoded) = store
                .program_extracted
                .get_mut(&key)
                .and_then(|entry| entry.revalidated_custom_file(stamp, now))
            {
                return Some(decoded);
            }
        }

        // Shell/disk extraction is the expensive path; never hold the cache lock across it.
        let Some(decoded) = extract(path, key.1)
            .and_then(DecodedRgba::from_extracted)
            .map(Arc::new)
        else {
            // Drop pixels from a previous version of the file. Keep a concurrently inserted
            // success for the same content so this failure does not evict it.
            let mut store = self.lock();
            if store.program_extracted.get(&key).is_none_or(|entry| {
                entry
                    .custom_file
                    .is_none_or(|validation| !validation.stamp.matches(stamp))
            }) {
                store.program_extracted.remove(&key);
            }
            return None;
        };

        self.lock().program_extracted.insert(
            key,
            ExtractedIcon {
                decoded: Some(Arc::clone(&decoded)),
                custom_file: Some(CustomFileValidation {
                    stamp,
                    checked_at: now,
                }),
            },
        );
        Some(decoded)
    }

    fn lock(&self) -> MutexGuard<'_, IconCacheStore> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Returns the process-wide bounded icon cache reused by every warm native popup open.
pub fn shared_icon_cache() -> Arc<SharedIconCache> {
    static PROCESS_ICON_CACHE: OnceLock<Arc<SharedIconCache>> = OnceLock::new();
    Arc::clone(PROCESS_ICON_CACHE.get_or_init(|| Arc::new(SharedIconCache::new())))
}

/// Renderer-facing icon cache wrapping a [`SharedIconCache`].
///
/// [`Self::new`] creates an isolated cache (deterministic for unit tests), while
/// [`Self::shared`] reuses the process-wide instance for warm popup opens.
pub struct NativeIconCache {
    cache: Arc<SharedIconCache>,
    pack: NativeIconPack,
    pack_root: PathBuf,
    loaded_pack: Option<LoadedIconPack>,
}

struct LoadedIconPack {
    key: PackCacheKey,
    images: Option<Arc<NativeIconPackImages>>,
}

impl Default for NativeIconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeIconCache {
    fn from_cache(cache: Arc<SharedIconCache>) -> Self {
        Self {
            cache,
            pack: NativeIconPack::default(),
            pack_root: default_icon_pack_root(),
            loaded_pack: None,
        }
    }

    /// Isolated cache used by standalone renderers and deterministic tests.
    pub fn new() -> Self {
        Self::from_cache(Arc::new(SharedIconCache::new()))
    }

    /// Process-wide cache shared by every native popup warm open.
    pub fn shared() -> Self {
        Self::from_cache(shared_icon_cache())
    }

    /// Wraps an explicit cache, for renderers and tests that need an isolated shared instance.
    pub fn from_shared(cache: Arc<SharedIconCache>) -> Self {
        Self::from_cache(cache)
    }

    pub fn stats(&self) -> IconCacheStats {
        self.cache.stats()
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.loaded_pack = None;
    }

    /// Configures the active local icon pack under the configured root
    /// (`%APPDATA%\Arem\icons` unless [`Self::set_icon_pack_at`] was used).
    ///
    /// The next lookup revalidates the pack metadata, so a settings reload picks up
    /// changed names, variants, dark mode, or edited pack files.
    pub fn set_icon_pack(&mut self, pack: NativeIconPack) {
        self.pack = pack;
        self.loaded_pack = None;
    }

    /// Configures an explicit pack root (used by tests and embedded callers).
    pub fn set_icon_pack_at(&mut self, root: impl AsRef<Path>, pack: NativeIconPack) {
        self.pack_root = root.as_ref().to_path_buf();
        self.pack = pack;
        self.loaded_pack = None;
    }

    /// Active icon pack configuration.
    pub fn icon_pack(&self) -> &NativeIconPack {
        &self.pack
    }

    /// Forces the active pack variant to be decoded again from disk.
    pub fn reload_icon_pack(&mut self) {
        if let Some(key) = self.pack_cache_key() {
            self.cache.remove_icon_pack(&key);
        }
        self.loaded_pack = None;
    }

    fn pack_cache_key(&self) -> Option<PackCacheKey> {
        let name = self.pack.trimmed_name();
        if !valid_icon_pack_name(name) {
            return None;
        }
        Some(PackCacheKey {
            root: self.pack_root.clone(),
            name: name.to_owned(),
            dark: self.pack.dark,
        })
    }

    fn ensure_pack(&mut self) -> Option<Arc<NativeIconPackImages>> {
        if !self.pack.is_active() {
            return None;
        }
        let key = self.pack_cache_key()?;
        if let Some(loaded) = &self.loaded_pack
            && loaded.key == key
        {
            return loaded.images.clone();
        }
        let images = self.cache.pack_images(&self.pack_root, &self.pack);
        self.loaded_pack = Some(LoadedIconPack {
            key,
            images: images.clone(),
        });
        images
    }

    /// Resolves one configured icon pack key (`"auto"` intentionally skips the pack).
    pub fn pack_icon(&mut self, key: &str) -> Option<Arc<DecodedRgba>> {
        let key = key.trim();
        if key.is_empty() || key.eq_ignore_ascii_case("auto") {
            return None;
        }
        let images = self.ensure_pack()?;
        images.lookup(key).cloned()
    }

    /// Resolves a `MenuIconRef` with the shared contract precedence:
    /// icon pack key -> validated custom icon file -> `native` RGBA ->
    /// `launch_program` executable icon -> semantic procedural glyph -> fallback.
    pub fn resolve(
        &mut self,
        icon: &MenuIconRef,
        fallback: Option<SemanticGlyph>,
        size: u32,
        tint: Color,
    ) -> Option<Arc<DecodedRgba>> {
        if let Some(key) = icon.key.as_deref()
            && let Some(decoded) = self.pack_icon(key)
        {
            return Some(decoded);
        }
        self.cache.resolve(icon, fallback, size, tint)
    }

    pub fn glyph(&mut self, glyph: SemanticGlyph, size: u32, color: Color) -> Arc<DecodedRgba> {
        self.cache.glyph(glyph, size, color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::time::{Duration, Instant, SystemTime};

    fn probe_icon(tag: u8) -> ExtractedIconRgba {
        ExtractedIconRgba {
            width: 2,
            height: 2,
            rgba: vec![tag; 16],
        }
    }

    struct TempIconFile {
        dir: PathBuf,
        path: PathBuf,
    }

    impl TempIconFile {
        fn new(label: &str, bytes: &[u8]) -> Self {
            let unique = SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after the Unix epoch")
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "arem-native-icon-{}-{label}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temporary icon directory");
            let path = dir.join("icon.png");
            std::fs::write(&path, bytes).expect("write temporary icon");
            Self { dir, path }
        }

        fn path(&self) -> &str {
            self.path.to_str().expect("UTF-8 temporary path")
        }

        fn write(&self, bytes: &[u8]) {
            std::fs::write(&self.path, bytes).expect("rewrite temporary icon");
        }

        fn remove(&self) {
            std::fs::remove_file(&self.path).expect("remove temporary icon");
        }
    }

    impl Drop for TempIconFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn custom_file_recheck_ttl_stays_within_one_second() {
        assert!(CUSTOM_ICON_FILE_RECHECK_TTL <= Duration::from_secs(1));
    }

    #[test]
    fn custom_file_validation_serves_warm_pixels_then_rechecks_metadata_after_ttl() {
        let file = TempIconFile::new("ttl", b"first");
        let cache = SharedIconCache::new();
        let start = Instant::now();
        let extractions = Cell::new(0u32);
        let extract = |path: &str, _size: u32| -> Option<ExtractedIconRgba> {
            extractions.set(extractions.get() + 1);
            let tag = std::fs::read(path).ok()?.first().copied()?;
            Some(probe_icon(tag))
        };

        let first = cache
            .custom_file_at_with(file.path(), 16, start, extract)
            .expect("first extraction");
        assert_eq!(first.rgba[0], b'f');
        assert_eq!(extractions.get(), 1);

        // A rewrite inside the TTL is deliberately invisible: no metadata read or extraction.
        file.write(b"second");
        let warm_at = start + Duration::from_millis(100);
        let warm = cache
            .custom_file_at_with(file.path(), 16, warm_at, extract)
            .expect("warm pixels");
        assert_eq!(warm.rgba[0], b'f');
        assert_eq!(extractions.get(), 1, "warm redraws must not touch the disk");
        assert!(
            Arc::ptr_eq(&first, &warm),
            "warm redraws must reuse the cached pixels"
        );

        // At the TTL boundary the length changed, so the pixels are extracted again.
        let recheck_at = start + CUSTOM_ICON_FILE_RECHECK_TTL;
        let refreshed = cache
            .custom_file_at_with(file.path(), 16, recheck_at, extract)
            .expect("revalidated pixels");
        assert_eq!(refreshed.rgba[0], b's');
        assert_eq!(extractions.get(), 2);

        // A successful revalidation restarts the TTL window.
        let still_warm_at = recheck_at + Duration::from_millis(100);
        let still_warm = cache
            .custom_file_at_with(file.path(), 16, still_warm_at, extract)
            .expect("refreshed TTL");
        assert_eq!(still_warm.rgba[0], b's');
        assert_eq!(extractions.get(), 2);
        assert!(
            Arc::ptr_eq(&refreshed, &still_warm),
            "a metadata revalidation must refresh the cached pixels, not replace them"
        );

        // Deletion is picked up after the TTL, drops the stale pixels, and falls through.
        file.remove();
        let deleted_at = recheck_at + CUSTOM_ICON_FILE_RECHECK_TTL;
        assert!(
            cache
                .custom_file_at_with(file.path(), 16, deleted_at, extract)
                .is_none()
        );
        assert_eq!(extractions.get(), 2);
    }

    #[test]
    fn custom_file_extraction_failure_retries_and_ignores_program_negative_cache() {
        let file = TempIconFile::new("retry", b"retry");
        let cache = SharedIconCache::new();
        let now = Instant::now();
        let path = file.path();

        // `program()` keeps negative entries until eviction; the same path and size must not
        // make the custom file appear permanently broken.
        cache.lock().program_extracted.insert(
            program_key(path, 16),
            ExtractedIcon {
                decoded: None,
                custom_file: None,
            },
        );

        let extractions = Cell::new(0u32);
        let extract = |_: &str, _: u32| -> Option<ExtractedIconRgba> {
            extractions.set(extractions.get() + 1);
            (extractions.get() > 1).then(|| probe_icon(0x2A))
        };

        let failed = cache.custom_file_at_with(path, 16, now, extract);
        assert!(
            failed.is_none(),
            "a first extraction failure must fall through to the native source"
        );
        assert_eq!(extractions.get(), 1);
        assert_eq!(
            cache.stats().program_extracted,
            1,
            "the failed custom attempt must not be cached"
        );

        let retried = cache
            .custom_file_at_with(path, 16, now, extract)
            .expect("the next redraw must retry extraction");
        assert_eq!(retried.rgba[0], 0x2A);
        assert_eq!(extractions.get(), 2);

        // Success is cached for warm redraws.
        assert!(cache.custom_file_at_with(path, 16, now, extract).is_some());
        assert_eq!(extractions.get(), 2);
        assert_eq!(cache.stats().program_extracted, 2);
    }

    #[test]
    fn deleted_custom_file_after_ttl_falls_back_to_native_icon() {
        let file = TempIconFile::new("deleted", b"stale");
        let cache = SharedIconCache::new();
        let now = Instant::now();

        let initial = |_: &str, _: u32| -> Option<ExtractedIconRgba> { Some(probe_icon(9)) };
        let stale = cache
            .custom_file_at_with(file.path(), 16, now, initial)
            .expect("initial custom icon");
        assert_eq!(stale.rgba[0], 9);

        file.remove();
        let must_not_extract = |_: &str, _: u32| -> Option<ExtractedIconRgba> {
            panic!("a deleted custom file must not be extracted")
        };
        let deleted = cache.custom_file_at_with(
            file.path(),
            16,
            now + CUSTOM_ICON_FILE_RECHECK_TTL,
            must_not_extract,
        );
        assert!(deleted.is_none());
        assert_eq!(
            cache.stats().program_extracted,
            0,
            "deleted custom pixels and their stamp must be evicted"
        );

        let native_pixels = [0x30u8, 0xB0, 0xFF, 0xFF].repeat(4);
        let native = MenuIconData::from_rgba(2, 2, &native_pixels).expect("native probe icon");
        let resolved = cache
            .resolve(
                &MenuIconRef {
                    key: Some(file.path().to_owned()),
                    native: Some(native),
                    launch_program: None,
                },
                None,
                16,
                Color::rgb(240, 240, 240),
            )
            .expect("native fallback after custom deletion");

        assert_eq!(resolved.rgba, native_pixels);
        assert_eq!(cache.stats().program_extracted, 0);
    }

    #[test]
    fn decoded_rgba_raw_path_matches_menu_icon_and_rejects_invalid_buffers() {
        let rgba: Vec<u8> = (0..16).collect();
        let decoded = DecodedRgba::from_extracted(ExtractedIconRgba {
            width: 2,
            height: 2,
            rgba: rgba.clone(),
        })
        .expect("valid raw icon");
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.rgba, rgba);

        let menu = MenuIconData::from_rgba(2, 2, &rgba).expect("valid menu icon");
        let from_menu = DecodedRgba::from_menu_icon(&menu).expect("valid menu decode");
        assert_eq!(decoded, from_menu);

        let transparent = vec![0u8; 16];
        let decoded = DecodedRgba::from_extracted(ExtractedIconRgba {
            width: 2,
            height: 2,
            rgba: transparent,
        })
        .expect("valid transparent icon");
        assert!(decoded.rgba.iter().all(|&byte| byte == 0));

        for (width, height, len) in [
            (0, 2, 0),
            (2, 0, 0),
            (MAX_DECODED_ICON_DIMENSION + 1, 1, 0),
            (1, MAX_DECODED_ICON_DIMENSION + 1, 0),
            (2, 2, 15),
            (2, 2, 17),
        ] {
            assert!(
                DecodedRgba::from_extracted(ExtractedIconRgba {
                    width,
                    height,
                    rgba: vec![0; len],
                })
                .is_none(),
                "{width}x{height} with {len} bytes must be rejected"
            );
        }
    }
}
