//! Win32 icon and menu bitmap extraction to straight RGBA8.

use std::ffi::OsString;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Mutex;

use arem_core::MenuIconData;
use windows::Win32::Foundation::{HANDLE, MAX_PATH, RPC_E_CHANGED_MODE, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BitBlt, COLOR_BTNFACE, COLOR_MENU,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, GdiFlush, GetDC, GetDIBits,
    GetObjectW, GetSysColor, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFileAttributesW, INVALID_FILE_ATTRIBUTES, MAXIMUM_REPARSE_DATA_BUFFER_SIZE, OPEN_EXISTING,
    SearchPathW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::SystemServices::IO_REPARSE_TAG_APPEXECLINK;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_FLAGS, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CopyImage, CreateIconFromResourceEx, GetIconInfo, HBMMENU_CALLBACK, HBMMENU_POPUP_MINIMIZE,
    HICON, ICONINFO, IMAGE_BITMAP, LR_CREATEDIBSECTION, LR_DEFAULTCOLOR, PrivateExtractIconsW,
};
use windows_core::{Owned, PCWSTR, w};

use crate::{dialog::StaApartment, raw_handle, take_handle, wide};

const MAX_MENU_BITMAP_DIMENSION: i32 = 128;
const MAX_SHELL_ICON_DIMENSION: i32 = 256;
const MAX_PATH_UNITS: usize = 32_768;
const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
static SHELL_EXTRACT_LOCK: Mutex<()> = Mutex::new(());

/// Straight RGBA8 pixels extracted from a Shell/disk icon without base64 conversion.
pub(crate) struct ExtractedIconRgba {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

impl ExtractedIconRgba {
    fn into_menu_icon(self) -> Option<MenuIconData> {
        MenuIconData::from_rgba(self.width, self.height, &self.rgba)
    }
}

pub fn extract_path_icon_rgba(path: &str, size: u32) -> Option<MenuIconData> {
    extract_path_icon_raw_rgba(path, size)?.into_menu_icon()
}

/// Extracts an icon from an Explorer-style icon location (`path[,index]`, a
/// bare file extension, or a command name) without loading code or handlers.
pub fn extract_icon_spec_rgba(spec: &str, size: u32) -> Option<MenuIconData> {
    let spec = spec.trim();
    if spec.is_empty() || spec.contains(['\0', '\r', '\n']) || spec.contains("%1") {
        return None;
    }
    if is_bare_file_extension(spec) {
        let synthetic = format!("arem-ext{spec}");
        return extract_path_icon_raw_rgba(&synthetic, size)?.into_menu_icon();
    }
    let (path, index) = parse_icon_spec(spec)?;
    let path = expand_env_vars(&path)?;
    let is_dll = Path::new(&path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"));
    if index.is_some() || is_dll {
        if !Path::new(&path).is_file() {
            return None;
        }
        let index = index.unwrap_or(0);
        if let Some(icon) = extract_indexed_icon_raw_rgba(&path, index, size) {
            return icon.into_menu_icon();
        }
        if is_dll {
            // A DLL without embedded icons must not fall back to the generic
            // gray DLL icon from SHGetFileInfoW.
            return None;
        }
        return extract_path_icon_raw_rgba(&path, size)?.into_menu_icon();
    }
    extract_path_icon_raw_rgba(&path, size)?.into_menu_icon()
}

fn is_bare_file_extension(spec: &str) -> bool {
    spec.starts_with('.') && (2..=32).contains(&spec.len()) && !spec.contains(['\\', '/', ','])
}

fn parse_icon_spec(spec: &str) -> Option<(String, Option<i32>)> {
    let spec = spec.trim();
    if spec.is_empty() || spec.contains(['\0', '\r', '\n']) || spec.contains("%1") {
        return None;
    }
    if spec.starts_with("@{") {
        return None;
    }
    let spec = spec.strip_prefix('@').unwrap_or(spec).trim();
    if spec.is_empty() {
        return None;
    }
    let (path, index) = match spec.rsplit_once(',') {
        Some((path, suffix)) => match suffix.trim().parse::<i32>() {
            Ok(index) => (path.trim(), Some(index)),
            Err(_) => (spec, None),
        },
        None => (spec, None),
    };
    let path = path.trim();
    let path = if let Some(inner) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
        inner
    } else if path.contains('"') {
        return None;
    } else {
        path
    };
    if path.is_empty() {
        return None;
    }
    Some((path.to_owned(), index))
}

/// Expands `%VAR%` names with the current process environment. Unknown names,
/// leftover placeholders, newlines/NUL, and UNC/device paths are rejected.
pub(crate) fn expand_env_vars(input: &str) -> Option<String> {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        output.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('%')?;
        let name = &after[..end];
        if name.is_empty() {
            return None;
        }
        output.push_str(&std::env::var(name).ok()?);
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    if has_unexpanded_placeholder(&output)
        || output.contains(['\0', '\r', '\n'])
        || is_unc_network_path(&output)
    {
        return None;
    }
    Some(output)
}

fn has_unexpanded_placeholder(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            return false;
        };
        if end > 0 {
            return true;
        }
        rest = &after[end + 1..];
    }
    false
}

fn extract_indexed_icon_raw_rgba(path: &str, index: i32, size: u32) -> Option<ExtractedIconRgba> {
    let encoded = wide(path).ok()?;
    let mut filename = [0u16; 260];
    if encoded.len() > filename.len() {
        return None;
    }
    filename[..encoded.len()].copy_from_slice(&encoded);
    let _guard = SHELL_EXTRACT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _apartment = match StaApartment::initialize() {
        Ok(apartment) => Some(apartment),
        Err(error) if error.code() == RPC_E_CHANGED_MODE => None, // COM is already initialized.
        Err(_) => return None,
    };
    let desired = size.clamp(16, 64) as i32;
    let mut icons = [HICON::default()];
    let count = unsafe {
        PrivateExtractIconsW(
            &filename,
            index,
            desired,
            desired,
            Some(&mut icons[..]),
            None,
            0,
        )
    };
    let hicon = icons[0];
    if count == 0 || count == u32::MAX || hicon.is_invalid() {
        return None;
    }
    let icon = unsafe { Owned::new(hicon) };
    icon_to_rgba(*icon)
}

pub(crate) fn extract_path_icon_raw_rgba(path: &str, size: u32) -> Option<ExtractedIconRgba> {
    // Never touch a UNC/network path here: this runs on the warm popup host
    // thread and an offline share would block the menu synchronously.
    if is_unc_network_path(path) {
        return None;
    }
    let input = wide(path).ok()?;
    let path = Path::new(path);
    let exists = path.exists();
    let resolved = if !exists && path.file_name() == Some(path.as_os_str()) {
        search_path(&input, path.extension().is_none())
    } else {
        None
    };
    let existing_path = exists.then_some(input.as_slice()).or(resolved.as_deref());
    let is_batch = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    });
    let executable = existing_path
        .filter(|_| is_batch)
        .and_then(batch_executable);

    // Serialize Shell COM / SHGetFileInfoW extraction so concurrent callers never race on
    // shell32's lazy process-wide system image list initialization.
    let _guard = SHELL_EXTRACT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let _apartment = match StaApartment::initialize() {
        Ok(apartment) => Some(apartment),
        Err(error) if error.code() == RPC_E_CHANGED_MODE => None, // COM is already initialized.
        Err(_) => return None,
    };
    let flags = SHGFI_ICON
        | if size <= 16 {
            SHGFI_SMALLICON
        } else {
            SHGFI_LARGEICON
        };
    let extract =
        |path: &[u16], flags| shell_icon(path, flags).and_then(|icon| icon_to_rgba(*icon));
    if let Some((aumid, target)) = existing_path.and_then(read_app_exec_link)
        && let Some(icon) = apps_folder_icon_rgba(&aumid, size)
            .or_else(|| wide(target).ok().and_then(|target| extract(&target, flags)))
    {
        return Some(icon);
    }
    [executable.as_deref(), existing_path]
        .into_iter()
        .flatten()
        .find_map(|path| extract(path, flags))
        .or_else(|| {
            if resolved.is_none() {
                path.extension()?;
            }
            let fallback = resolved.as_deref().unwrap_or(&input);
            extract(fallback, flags | SHGFI_USEFILEATTRIBUTES)
        })
}

pub(crate) fn is_unc_network_path(path: &str) -> bool {
    // Forward-slash share paths (`//server/share`) and UNC/device paths (`\\`)
    // are network/device namespaces. `\\?\C:\...` is a local drive verbatim
    // path and stays eligible for normal icon extraction.
    if path.starts_with("//") {
        return true;
    }
    let Some(rest) = path.strip_prefix(r"\\") else {
        return false;
    };
    let Some(verbatim) = rest.strip_prefix(r"?\").or_else(|| rest.strip_prefix("?/")) else {
        return true;
    };
    let bytes = verbatim.as_bytes();
    let verbatim_local_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    !verbatim_local_drive
}

/// Converts one RT_ICON-format payload (DIB or PNG compressed) to straight RGBA8.
///
/// The `HICON` is wrapped in `Owned` so `DestroyIcon` runs on every success and
/// early-return path, keeping GDI/USER handle counts flat across decodes.
pub(crate) fn extract_icon_resource_raw_rgba(
    payload: &[u8],
    size: u32,
) -> Option<ExtractedIconRgba> {
    let desired = i32::try_from(size).ok()?.clamp(16, 256);
    let icon = unsafe {
        Owned::new(
            CreateIconFromResourceEx(
                payload,
                true,
                0x0003_0000,
                desired,
                desired,
                LR_DEFAULTCOLOR,
            )
            .ok()?,
        )
    };
    icon_to_rgba(*icon)
}

fn parse_app_exec_link(buffer: &[u8]) -> Option<(String, String)> {
    let (header, data) = buffer.split_at_checked(8)?;
    let tag = u32::from_le_bytes(header[..4].try_into().ok()?);
    if tag != IO_REPARSE_TAG_APPEXECLINK {
        return None;
    }
    let data_length = usize::from(u16::from_le_bytes(header[4..6].try_into().ok()?));
    let (units, remainder) = data.get(4..data_length)?.as_chunks::<2>(); // Skip the version.
    if !remainder.is_empty() {
        return None;
    }
    let utf16: Vec<_> = units.iter().copied().map(u16::from_le_bytes).collect();
    let mut fields = utf16.split_inclusive(|&unit| unit == 0);
    fields.next()?; // Package family name.
    let aumid = fields.next()?.strip_suffix(&[0])?;
    let target = fields.next()?.strip_suffix(&[0])?;
    if aumid.is_empty() || target.is_empty() {
        return None;
    }
    Some((
        String::from_utf16(aumid).ok()?,
        String::from_utf16(target).ok()?,
    ))
}

fn read_app_exec_link(path: &[u16]) -> Option<(String, String)> {
    let path = PCWSTR(path.as_ptr());
    let attributes = unsafe { GetFileAttributesW(path) };
    if attributes == INVALID_FILE_ATTRIBUTES || attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
        return None;
    }

    let handle = unsafe {
        take_handle(
            CreateFileW(
                path,
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
            .ok()?,
        )
    };
    let mut buffer = [0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize];
    let mut returned = 0;
    unsafe {
        DeviceIoControl(
            raw_handle(&handle),
            FSCTL_GET_REPARSE_POINT,
            None,
            0,
            Some(buffer.as_mut_ptr().cast()),
            buffer.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    parse_app_exec_link(buffer.get(..returned as usize)?)
}

fn apps_folder_icon_rgba(aumid: &str, size: u32) -> Option<ExtractedIconRgba> {
    let path = wide(format!(r"shell:AppsFolder\{aumid}")).ok()?;
    let factory = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(path.as_ptr()), None)
    }
    .ok()?;
    let size = (size as i32).clamp(16, 64);
    let bitmap = unsafe {
        Owned::new(
            factory
                .GetImage(
                    SIZE { cx: size, cy: size },
                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                )
                .ok()?,
        )
    };
    unsafe { hbitmap_to_raw_rgba(*bitmap) }
}

fn batch_executable(path: &[u16]) -> Option<Vec<u16>> {
    let path = OsString::from_wide(path.strip_suffix(&[0])?);
    let script = Path::new(&path);
    let sibling = script.with_extension("exe");
    if sibling.is_file() {
        return wide(sibling).ok();
    }
    // Installers such as VS Code place command wrappers in a bin subdirectory.
    let bin = script.parent()?;
    if !bin.file_name()?.eq_ignore_ascii_case("bin") {
        return None;
    }
    let executable = bin.parent()?.join(sibling.file_name()?);
    executable
        .is_file()
        .then(|| wide(executable).ok())
        .flatten()
}

fn search_path(name: &[u16], extensionless: bool) -> Option<Vec<u16>> {
    let extension = if extensionless {
        w!(".exe")
    } else {
        PCWSTR::null()
    };
    let mut path = vec![0u16; MAX_PATH as usize];
    let search = |buffer: &mut [u16]| unsafe {
        SearchPathW(
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            extension,
            Some(buffer),
            None,
        ) as usize
    };
    let mut len = search(&mut path);
    if len >= path.len() && len <= MAX_PATH_UNITS {
        path.resize(len, 0);
        len = search(&mut path);
    }
    if len == 0 || len >= path.len() {
        return None;
    }
    path.truncate(len + 1);
    Some(path)
}

fn shell_icon(path: &[u16], flags: SHGFI_FLAGS) -> Option<Owned<HICON>> {
    let mut info = SHFILEINFOW::default();
    let result = unsafe {
        SHGetFileInfoW(
            PCWSTR(path.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    // An icon returned by SHGetFileInfoW belongs to the caller. Owned calls DestroyIcon.
    let icon = unsafe { Owned::new(info.hIcon) };
    (result != 0 && !icon.is_invalid()).then_some(icon)
}

fn icon_to_rgba(icon: HICON) -> Option<ExtractedIconRgba> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    // GetIconInfo returns owned copies. Owned calls DeleteObject on each bitmap.
    let color = unsafe { Owned::new(info.hbmColor) };
    let mask = unsafe { Owned::new(info.hbmMask) };

    let monochrome = color.is_invalid();
    let bitmap = if monochrome { *mask } else { *color };
    let (width, bitmap_height) = bitmap_size(bitmap)?;
    let height = if monochrome {
        bitmap_height / 2
    } else {
        bitmap_height
    };
    if !dimensions_fit(width, height, MAX_SHELL_ICON_DIMENSION)
        || (monochrome && bitmap_height % 2 != 0)
    {
        return None;
    }
    let dc = ScreenDc::acquire()?;
    let mut bgra = read_bgra(dc.0, bitmap, width, bitmap_height)?;
    if monochrome {
        // A monochrome icon stores the AND mask above the XOR (color) mask.
        let mut xor_pixels = bgra.split_off(bgra.len() / 2);
        apply_and_mask(&mut xor_pixels, &bgra);
        bgra = xor_pixels;
    } else if !has_alpha(&bgra) {
        if bitmap_size(*mask)? != (width, height) {
            return None;
        }
        let and_pixels = read_bgra(dc.0, *mask, width, height)?;
        apply_and_mask(&mut bgra, &and_pixels);
    }
    encode_rgba(width, height, bgra)
}

/// Converts a Win32 menu item `HBITMAP` to straight RGBA8 `MenuIconData`.
///
/// # Safety
/// The caller must keep a valid `hbmp` live and prevent concurrent drawing or DC selection changes.
pub unsafe fn hbitmap_to_rgba(hbmp: HBITMAP) -> Option<MenuIconData> {
    // SAFETY: forwards the caller's documented handle liveness and ownership contract.
    unsafe { hbitmap_to_raw_rgba(hbmp) }.and_then(ExtractedIconRgba::into_menu_icon)
}

/// Reuses one lazily acquired screen DC for menu item bitmaps within one traversal.
///
/// Keep this reader on the menu's owning thread for a single `capture_level` traversal and drop
/// it when that traversal finishes. It retains neither bitmap handles nor converted icons.
#[derive(Default)]
pub struct MenuBitmapReader {
    dc: Option<ScreenDc>,
    _thread: PhantomData<Rc<()>>,
}

impl MenuBitmapReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Converts a Win32 menu item `HBITMAP` to straight RGBA8 `MenuIconData`.
    ///
    /// # Safety
    /// The caller must keep a valid `hbmp` live and prevent concurrent drawing or DC selection changes.
    pub unsafe fn hbitmap_to_rgba(&mut self, hbmp: HBITMAP) -> Option<MenuIconData> {
        // SAFETY: forwards the caller's documented handle liveness and ownership contract.
        unsafe { self.hbitmap_to_raw_rgba(hbmp) }.and_then(ExtractedIconRgba::into_menu_icon)
    }

    unsafe fn hbitmap_to_raw_rgba(&mut self, hbmp: HBITMAP) -> Option<ExtractedIconRgba> {
        // GDI can sign-extend a valid handle. Compare the stock values as unsigned.
        if hbmp.is_invalid()
            || hbmp == HBMMENU_CALLBACK
            || (1..=HBMMENU_POPUP_MINIMIZE.0 as usize).contains(&(hbmp.0 as usize))
        {
            return None;
        }
        let bitmap = bitmap_info(hbmp)?;
        let (width, height) = (bitmap.bmWidth, bitmap.bmHeight.unsigned_abs() as i32);
        if !dimensions_fit(width, height, MAX_MENU_BITMAP_DIMENSION) {
            return None;
        }
        let dc = self.screen_dc()?.0;
        let mut bgra = read_bgra(dc, hbmp, width, height)
            .filter(|pixels| pixels.iter().any(|&byte| byte != 0))
            .or_else(|| blit_to_bgra(dc, hbmp, width, height))?;
        if bitmap.bmBitsPixel == 32 && has_alpha(&bgra) {
            unpremultiply_menu_pixels(&mut bgra);
        } else {
            apply_legacy_bitmap_alpha(&mut bgra, width as usize);
        }
        encode_rgba(width, height, bgra)
    }

    fn screen_dc(&mut self) -> Option<&ScreenDc> {
        if self.dc.is_none() {
            self.dc = ScreenDc::acquire();
        }
        self.dc.as_ref()
    }
}

unsafe fn hbitmap_to_raw_rgba(hbmp: HBITMAP) -> Option<ExtractedIconRgba> {
    let mut reader = MenuBitmapReader::new();
    // SAFETY: forwards the caller's documented handle liveness and ownership contract.
    unsafe { reader.hbitmap_to_raw_rgba(hbmp) }
}

fn bitmap_size(bitmap: HBITMAP) -> Option<(i32, i32)> {
    let info = bitmap_info(bitmap)?;
    Some((info.bmWidth, info.bmHeight))
}

fn bitmap_info(bitmap: HBITMAP) -> Option<BITMAP> {
    let mut info = BITMAP::default();
    let size = size_of::<BITMAP>() as i32;
    let copied =
        unsafe { GetObjectW(bitmap.into(), size, Some((&mut info as *mut BITMAP).cast())) };
    (copied == size).then_some(info)
}

fn dimensions_fit(width: i32, height: i32, max: i32) -> bool {
    (1..=max).contains(&width) && (1..=max).contains(&height)
}

struct ScreenDc(HDC);

#[cfg(test)]
thread_local! {
    static SCREEN_DC_ACQUIRES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_screen_dc_acquires() {
    SCREEN_DC_ACQUIRES.with(|count| count.set(0));
}

#[cfg(test)]
fn screen_dc_acquires() -> usize {
    SCREEN_DC_ACQUIRES.with(|count| count.get())
}

impl ScreenDc {
    fn acquire() -> Option<Self> {
        #[cfg(test)]
        SCREEN_DC_ACQUIRES.with(|count| count.set(count.get() + 1));
        let dc = unsafe { GetDC(None) };
        (!dc.is_invalid()).then(|| Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.0) };
    }
}

struct BitmapDc {
    handle: HDC,
    previous_bitmap: HGDIOBJ,
}

impl BitmapDc {
    fn acquire(reference: HDC, bitmap: HBITMAP) -> Option<Self> {
        let handle = unsafe { CreateCompatibleDC(Some(reference)) };
        if handle.is_invalid() {
            return None;
        }
        let previous_bitmap = unsafe { SelectObject(handle, bitmap.into()) };
        let dc = Self {
            handle,
            previous_bitmap,
        };
        (!previous_bitmap.is_invalid()).then_some(dc)
    }
}

impl Drop for BitmapDc {
    fn drop(&mut self) {
        unsafe {
            if !self.previous_bitmap.is_invalid() {
                SelectObject(self.handle, self.previous_bitmap);
            }
            let _ = DeleteDC(self.handle);
        }
    }
}

fn bgra_bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (width * height * 4) as u32,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn read_bgra(dc: HDC, bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u8>> {
    let mut info = bgra_bitmap_info(width, height);
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let copied = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    (copied == height).then_some(pixels)
}

fn blit_to_bgra(dc: HDC, bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u8>> {
    let source_copy;
    let source = if let Some(source) = BitmapDc::acquire(dc, bitmap) {
        source
    } else {
        // A bitmap may already be selected in the menu owner's DC.
        let copy =
            unsafe { CopyImage(HANDLE(bitmap.0), IMAGE_BITMAP, 0, 0, LR_CREATEDIBSECTION) }.ok()?;
        source_copy = unsafe { Owned::new(HBITMAP(copy.0)) };
        BitmapDc::acquire(dc, *source_copy)?
    };
    let mut bits = std::ptr::null_mut();
    let copy = unsafe {
        Owned::new(
            CreateDIBSection(
                Some(dc),
                &bgra_bitmap_info(width, height),
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )
            .ok()?,
        )
    };
    let bits = NonNull::new(bits.cast::<u8>())?;
    let target = BitmapDc::acquire(dc, *copy)?;
    unsafe {
        BitBlt(
            target.handle,
            0,
            0,
            width,
            height,
            Some(source.handle),
            0,
            0,
            SRCCOPY,
        )
        .ok()?;
        GdiFlush().ok().ok()?;
        Some(std::slice::from_raw_parts(bits.as_ptr(), (width * height * 4) as usize).to_vec())
    }
}

fn has_alpha(pixels: &[u8]) -> bool {
    pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0)
}

fn apply_legacy_bitmap_alpha(bgra: &mut [u8], width: usize) {
    let (pixels, _) = bgra.as_chunks_mut::<4>();
    let [blue, green, red, _] = pixels[0];
    let color = u32::from_le_bytes([red, green, blue, 0]);
    let background = [blue, green, red];
    let corners = [width - 1, pixels.len() - width, pixels.len() - 1];
    // Use a legacy color key only when all corners agree and the bitmap has a foreground.
    let keyed = [
        unsafe { GetSysColor(COLOR_MENU) },
        unsafe { GetSysColor(COLOR_BTNFACE) },
        0x00FF_00FF,
    ]
    .contains(&color)
        && corners
            .iter()
            .all(|&corner| pixels[corner][..3] == background)
        && pixels.iter().any(|pixel| pixel[..3] != background);
    for pixel in pixels {
        if keyed && pixel[..3] == background {
            *pixel = [0; 4];
        } else {
            pixel[3] = 255;
        }
    }
}

fn apply_and_mask(pixels: &mut [u8], mask: &[u8]) {
    let (pixels, _) = pixels.as_chunks_mut::<4>();
    let (mask, _) = mask.as_chunks::<4>();
    for (pixel, mask_pixel) in pixels.iter_mut().zip(mask) {
        pixel[3] = if mask_pixel[0] == 0 { 255 } else { 0 };
    }
}

fn unpremultiply_menu_pixels(pixels: &mut [u8]) {
    // Menu bitmaps use premultiplied alpha for GDI blending. Preserve straight
    // colors from producers that supply a channel above alpha.
    let (pixels, _) = pixels.as_chunks_mut::<4>();
    if pixels.iter().any(|pixel| {
        let alpha = pixel[3];
        pixel[0] > alpha || pixel[1] > alpha || pixel[2] > alpha
    }) {
        return;
    }
    for pixel in pixels {
        let alpha = u16::from(pixel[3]);
        if (1..255).contains(&alpha) {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha) as u8;
            }
        }
    }
}

fn encode_rgba(width: i32, height: i32, mut pixels: Vec<u8>) -> Option<ExtractedIconRgba> {
    let width = u32::try_from(width).ok().filter(|&width| width > 0)?;
    let height = u32::try_from(height).ok().filter(|&height| height > 0)?;
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if pixels.len() != expected {
        return None;
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(ExtractedIconRgba {
        width,
        height,
        rgba: pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateCompatibleBitmap, CreateSolidBrush, FillRect, SetPixelV,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, CreateIconIndirect, HBMMENU_SYSTEM, LR_DEFAULTCOLOR,
    };
    use windows_core::BOOL;

    fn dib(pixels: &[[u8; 4]; 16 * 16]) -> Owned<HBITMAP> {
        let mut bits = null_mut();
        let bitmap = unsafe {
            CreateDIBSection(
                None,
                &bgra_bitmap_info(16, 16),
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )
            .unwrap()
        };
        let bitmap = unsafe { Owned::new(bitmap) };
        assert!(!bits.is_null());
        unsafe { std::slice::from_raw_parts_mut(bits.cast(), pixels.len()) }
            .copy_from_slice(pixels);
        bitmap
    }

    #[test]
    fn extracts_a_notepad_icon_from_a_bare_command() {
        let icon = extract_path_icon_rgba("notepad.exe", 16).expect("Notepad icon");
        let pixels = icon.decode_rgba().unwrap();
        assert_eq!(pixels.len(), (icon.width * icon.height * 4) as usize);
        assert!(has_alpha(&pixels));
    }

    #[test]
    fn raw_extraction_matches_menu_icon_payload_in_rgba_byte_order() {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        };

        struct ThreadDpiAwareness(DPI_AWARENESS_CONTEXT);

        impl ThreadDpiAwareness {
            fn enter() -> Self {
                Self(unsafe {
                    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
                })
            }
        }

        impl Drop for ThreadDpiAwareness {
            fn drop(&mut self) {
                if !self.0.0.is_null() {
                    unsafe {
                        SetThreadDpiAwarenessContext(self.0);
                    }
                }
            }
        }

        let _dpi = ThreadDpiAwareness::enter();
        let raw = extract_path_icon_raw_rgba("notepad.exe", 16).expect("Notepad raw icon");
        let icon = extract_path_icon_rgba("notepad.exe", 16).expect("Notepad menu icon");
        assert_eq!((icon.width, icon.height), (raw.width, raw.height));
        assert_eq!(raw.rgba.len(), (raw.width * raw.height * 4) as usize);
        assert!(has_alpha(&raw.rgba));
        assert_eq!(icon.decode_rgba().unwrap(), raw.rgba);
    }

    #[test]
    fn rejects_invalid_paths_before_shell_extraction() {
        assert!(extract_path_icon_raw_rgba("", 16).is_none());
        assert!(extract_path_icon_raw_rgba("bad\0path.exe", 16).is_none());
    }

    #[test]
    fn rejects_unc_and_network_paths_without_touching_the_filesystem() {
        for path in [
            r"\\server\share\tool.exe",
            r"\\server\share\folder",
            r"//server/share/tool.exe",
            r"//?/C:/Windows/System32/notepad.exe",
            r"\\?\UNC\server\share\tool.exe",
            r"\\.\pipe\missing.exe",
        ] {
            assert!(is_unc_network_path(path), "{path}");
            assert!(
                extract_path_icon_raw_rgba(path, 16).is_none(),
                "UNC path must be skipped: {path}"
            );
        }
        for path in [
            r"C:\Windows\System32\notepad.exe",
            r"C:/Windows/System32/notepad.exe",
            r"\\?\C:\Windows\System32\notepad.exe",
            r"\\?\C:/Windows/System32/notepad.exe",
            r"D:\Work\report.txt",
            "notepad.exe",
        ] {
            assert!(!is_unc_network_path(path), "{path}");
        }
        // Local drive extraction, including the extension-only fallback, is unchanged.
        assert!(extract_path_icon_raw_rgba(r"C:\Windows\System32\notepad.exe", 16).is_some());
        assert!(extract_path_icon_raw_rgba("arem-nonexistent-local-test.exe", 16).is_some());
    }

    #[test]
    fn parses_app_exec_link_fields_and_rejects_invalid_buffers() {
        let package = "Arem.Example_abc123";
        let aumid = "Arem.Example_abc123!App";
        let target = r"C:\Program Files\WindowsApps\示例\example.exe";
        let mut data = 3u32.to_le_bytes().to_vec();
        for field in [package, aumid, target] {
            for unit in field.encode_utf16().chain([0]) {
                data.extend_from_slice(&unit.to_le_bytes());
            }
        }
        let data_length = data.len() as u16;
        let mut buffer = IO_REPARSE_TAG_APPEXECLINK.to_le_bytes().to_vec();
        buffer.extend_from_slice(&data_length.to_le_bytes());
        buffer.extend_from_slice(&[0, 0]);
        buffer.extend_from_slice(&data);

        assert_eq!(
            parse_app_exec_link(&buffer),
            Some((aumid.to_owned(), target.to_owned()))
        );
        for length in 0..buffer.len() {
            assert!(parse_app_exec_link(&buffer[..length]).is_none());
        }
        let mut wrong_tag = buffer.clone();
        wrong_tag[0] = 0;
        assert!(parse_app_exec_link(&wrong_tag).is_none());
        buffer.truncate(buffer.len() - 2);
        buffer[4..6].copy_from_slice(&(data_length - 2).to_le_bytes());
        assert!(parse_app_exec_link(&buffer).is_none());
    }

    #[test]
    fn extracts_a_terminal_icon_distinct_from_the_generic_exe_icon() {
        if search_path(&wide("wt.exe").unwrap(), false).is_none() {
            eprintln!("SearchPathW could not find wt.exe for the icon comparison.");
            return;
        }
        let terminal = extract_path_icon_rgba("wt.exe", 24).expect("Windows Terminal icon");
        let generic = extract_path_icon_rgba("arem-nonexistent-generic-test.exe", 24)
            .expect("generic executable icon");
        assert_ne!(
            terminal.decode_rgba().unwrap(),
            generic.decode_rgba().unwrap()
        );
    }

    #[test]
    fn extracts_icons_for_installed_terminal_and_code_commands() {
        for command in ["wt.exe", "code.cmd"] {
            let Some(resolved) = search_path(&wide(command).unwrap(), false) else {
                eprintln!("SearchPathW could not find {command} for the icon test.");
                continue;
            };
            let icon = extract_path_icon_rgba(command, 16).expect(command);
            assert!(has_alpha(&icon.decode_rgba().unwrap()));
            if command == "code.cmd" {
                let script = OsString::from_wide(resolved.strip_suffix(&[0]).unwrap());
                let bin = Path::new(&script).parent().unwrap();
                let executable = bin.parent().unwrap().join("Code.exe");
                if bin
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
                    && executable.is_file()
                {
                    assert_eq!(
                        Some(icon),
                        extract_path_icon_rgba(executable.to_str().unwrap(), 16)
                    );
                }
            }
        }
    }

    #[test]
    fn converts_a_dib_to_straight_top_down_rgba() {
        let mut bgra = [[64, 32, 16, 128]; 16 * 16];
        bgra[0] = [0, 0, 0, 0];
        bgra[15 * 16] = [1, 20, 180, 255];
        let bitmap = dib(&bgra);
        let screen = ScreenDc::acquire().unwrap();
        let _selected = BitmapDc::acquire(screen.0, *bitmap).unwrap();
        let icon = unsafe { hbitmap_to_rgba(*bitmap) }.unwrap();
        assert_eq!((icon.width, icon.height), (16, 16));
        let mut expected = [[32, 64, 128, 128]; 16 * 16];
        expected[0] = [0, 0, 0, 0];
        expected[15 * 16] = [180, 20, 1, 255];
        assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
        assert_eq!(
            blit_to_bgra(screen.0, *bitmap, 16, 16).unwrap(),
            bgra.as_flattened()
        );
    }

    #[test]
    fn converts_a_compatible_ddb_and_preserves_a_legacy_color_key() {
        let screen = ScreenDc::acquire().unwrap();
        let bitmap = unsafe { Owned::new(CreateCompatibleBitmap(screen.0, 16, 16)) };
        assert!(!bitmap.is_invalid());
        let mut copied = {
            let paint = BitmapDc::acquire(screen.0, *bitmap).unwrap();
            let magenta = unsafe { Owned::new(CreateSolidBrush(COLORREF(0x00FF_00FF))) };
            let rect = RECT {
                left: 0,
                top: 0,
                right: 16,
                bottom: 16,
            };
            assert_ne!(unsafe { FillRect(paint.handle, &rect, *magenta) }, 0);
            assert!(unsafe { SetPixelV(paint.handle, 1, 2, COLORREF(0x0056_3412)) }.as_bool());
            assert!(unsafe { GdiFlush() }.as_bool());
            blit_to_bgra(screen.0, *bitmap, 16, 16).expect("copy from a selected DDB")
        };
        let icon = unsafe { hbitmap_to_rgba(*bitmap) }.unwrap();
        assert_eq!((icon.width, icon.height), (16, 16));
        let mut expected = [[0; 4]; 16 * 16];
        expected[2 * 16 + 1] = [0x12, 0x34, 0x56, 255];
        assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());

        apply_legacy_bitmap_alpha(&mut copied, 16);
        assert_eq!(
            encode_rgba(16, 16, copied).and_then(ExtractedIconRgba::into_menu_icon),
            Some(icon)
        );
    }

    #[test]
    fn converts_opaque_black_ddbs_at_legacy_color_depths() {
        for depth in [1, 4, 8, 16, 24] {
            let bits = vec![0u8; (16 * 16 * depth / 8) as usize];
            let bitmap =
                unsafe { Owned::new(CreateBitmap(16, 16, 1, depth, Some(bits.as_ptr().cast()))) };
            let icon =
                unsafe { hbitmap_to_rgba(*bitmap) }.unwrap_or_else(|| panic!("{depth}-bit DDB"));
            assert_eq!(
                icon.decode_rgba().unwrap(),
                [0, 0, 0, 255].repeat(16 * 16),
                "{depth}-bit DDB"
            );
        }
    }

    #[test]
    fn treats_a_dib_with_unused_alpha_as_opaque() {
        let mut bgra = [[12, 34, 56, 0]; 16 * 16];
        bgra[0] = [0, 0, 0, 0];
        let bitmap = dib(&bgra);
        let icon = unsafe { hbitmap_to_rgba(*bitmap) }.unwrap();
        let pixels = icon.decode_rgba().unwrap();
        assert_eq!(&pixels[..8], &[0, 0, 0, 255, 56, 34, 12, 255]);
    }

    #[test]
    fn rejects_null_and_sentinel_menu_bitmaps() {
        for bitmap in [HBITMAP::default(), HBMMENU_CALLBACK, HBMMENU_SYSTEM] {
            assert!(unsafe { hbitmap_to_rgba(bitmap) }.is_none());
        }
    }

    #[test]
    fn menu_bitmap_reader_reuses_one_screen_dc_across_a_traversal() {
        let first = dib(&[[10, 20, 30, 255]; 16 * 16]);
        let second = dib(&[[40, 50, 60, 255]; 16 * 16]);
        reset_screen_dc_acquires();
        let mut reader = MenuBitmapReader::new();
        assert_eq!(screen_dc_acquires(), 0);

        let first_icon = unsafe { reader.hbitmap_to_rgba(*first) }.unwrap();
        assert_eq!(screen_dc_acquires(), 1);
        let second_icon = unsafe { reader.hbitmap_to_rgba(*second) }.unwrap();
        assert_eq!(screen_dc_acquires(), 1);

        assert_eq!(
            first_icon.decode_rgba().unwrap(),
            [30, 20, 10, 255].repeat(16 * 16)
        );
        assert_eq!(
            second_icon.decode_rgba().unwrap(),
            [60, 50, 40, 255].repeat(16 * 16)
        );
    }

    #[test]
    fn menu_bitmap_reader_keeps_consecutive_bitmap_colors_distinct() {
        let red = dib(&[[0, 0, 255, 255]; 16 * 16]);
        let blue = dib(&[[255, 0, 0, 255]; 16 * 16]);
        let mut reader = MenuBitmapReader::new();

        let first = unsafe { reader.hbitmap_to_rgba(*red) }.unwrap();
        let second = unsafe { reader.hbitmap_to_rgba(*blue) }.unwrap();
        let third = unsafe { reader.hbitmap_to_rgba(*red) }.unwrap();

        assert_eq!(
            first.decode_rgba().unwrap(),
            [255, 0, 0, 255].repeat(16 * 16)
        );
        assert_eq!(
            second.decode_rgba().unwrap(),
            [0, 0, 255, 255].repeat(16 * 16)
        );
        assert_eq!(third, first);
    }

    #[test]
    fn menu_bitmap_reader_invalid_inputs_do_not_create_resources() {
        reset_screen_dc_acquires();
        let mut reader = MenuBitmapReader::new();
        for bitmap in [HBITMAP::default(), HBMMENU_CALLBACK, HBMMENU_SYSTEM] {
            assert!(unsafe { reader.hbitmap_to_rgba(bitmap) }.is_none());
        }
        assert!(unsafe { hbitmap_to_rgba(HBMMENU_CALLBACK) }.is_none());
        assert_eq!(screen_dc_acquires(), 0);

        let mut bits = null_mut();
        let oversized = unsafe {
            Owned::new(
                CreateDIBSection(
                    None,
                    &bgra_bitmap_info(129, 1),
                    DIB_RGB_COLORS,
                    &mut bits,
                    None,
                    0,
                )
                .unwrap(),
            )
        };
        assert!(unsafe { reader.hbitmap_to_rgba(*oversized) }.is_none());
        assert_eq!(screen_dc_acquires(), 0);

        let valid = dib(&[[1, 2, 3, 255]; 16 * 16]);
        assert!(unsafe { reader.hbitmap_to_rgba(*valid) }.is_some());
        assert_eq!(screen_dc_acquires(), 1);
    }

    #[test]
    fn preserves_straight_colors_and_alpha_from_an_icon_resource() {
        // RT_ICON data starts with a DIB header and stores the AND rows after the BGRA image.
        let mut resource = [0u32; 10 + 16 * 16 + 16];
        resource[..4].copy_from_slice(&[40, 16, 32, (32 << 16) | 1]);
        resource[10..10 + 16 * 16].fill(u32::from_le_bytes([32, 64, 96, 128]));
        let resource =
            unsafe { std::slice::from_raw_parts(resource.as_ptr().cast(), size_of_val(&resource)) };
        let icon = unsafe {
            Owned::new(
                CreateIconFromResourceEx(resource, true, 0x0003_0000, 16, 16, LR_DEFAULTCOLOR)
                    .unwrap(),
            )
        };
        let icon = icon_to_rgba(*icon).unwrap();
        assert_eq!((icon.width, icon.height), (16, 16));
        let expected = [96u8, 64, 32, 128].repeat(16 * 16);
        assert_eq!(icon.rgba, expected);
        assert_eq!(
            icon.into_menu_icon().unwrap().decode_rgba().unwrap(),
            expected
        );
    }

    #[test]
    fn uses_the_legacy_and_mask_for_an_icon_with_unused_alpha() {
        let bgr = dib(&[[12, 34, 56, 0]; 16 * 16]);
        let and_bits = [[0x80u8, 0]; 16];
        let mask = unsafe { CreateBitmap(16, 16, 1, 1, Some(and_bits.as_ptr().cast())) };
        assert!(!mask.is_invalid());
        let mask = unsafe { Owned::new(mask) };
        let info = ICONINFO {
            fIcon: BOOL(1),
            hbmColor: *bgr,
            hbmMask: *mask,
            ..Default::default()
        };
        let icon = unsafe { Owned::new(CreateIconIndirect(&info).unwrap()) };
        let pixels = icon_to_rgba(*icon).unwrap().rgba;
        assert_eq!(&pixels[..8], &[56, 34, 12, 0, 56, 34, 12, 255]);
    }

    #[test]
    fn encode_rgba_preserves_alpha_and_rejects_invalid_buffers() {
        let bgra: [u8; 16] = [10, 20, 30, 0, 1, 2, 3, 128, 4, 5, 6, 255, 7, 8, 9, 64];
        let expected: [u8; 16] = [30, 20, 10, 0, 3, 2, 1, 128, 6, 5, 4, 255, 9, 8, 7, 64];
        let raw = encode_rgba(2, 2, bgra.to_vec()).expect("valid BGRA buffer");
        assert_eq!((raw.width, raw.height), (2, 2));
        assert_eq!(raw.rgba.as_slice(), expected.as_slice());
        let icon = raw.into_menu_icon().expect("valid menu icon");
        assert_eq!((icon.width, icon.height), (2, 2));
        assert_eq!(icon.decode_rgba().unwrap().as_slice(), expected.as_slice());

        assert!(encode_rgba(0, 2, vec![]).is_none());
        assert!(encode_rgba(2, 2, vec![0; 15]).is_none());
        assert!(encode_rgba(-2, 2, vec![0; 16]).is_none());
    }

    #[test]
    fn rejects_icons_and_menu_bitmaps_beyond_their_dimension_limits() {
        assert!(dimensions_fit(256, 256, MAX_SHELL_ICON_DIMENSION));
        assert!(!dimensions_fit(257, 1, MAX_SHELL_ICON_DIMENSION));
        assert!(!dimensions_fit(1, 257, MAX_SHELL_ICON_DIMENSION));
        assert!(dimensions_fit(128, 128, MAX_MENU_BITMAP_DIMENSION));
        assert!(!dimensions_fit(129, 1, MAX_MENU_BITMAP_DIMENSION));
        assert!(!dimensions_fit(1, 129, MAX_MENU_BITMAP_DIMENSION));

        let mut bits = null_mut();
        let oversized_bitmap = unsafe {
            Owned::new(
                CreateDIBSection(
                    None,
                    &bgra_bitmap_info(129, 1),
                    DIB_RGB_COLORS,
                    &mut bits,
                    None,
                    0,
                )
                .unwrap(),
            )
        };
        assert!(unsafe { hbitmap_to_rgba(*oversized_bitmap) }.is_none());

        let mut bits = null_mut();
        let color = unsafe {
            Owned::new(
                CreateDIBSection(
                    None,
                    &bgra_bitmap_info(257, 1),
                    DIB_RGB_COLORS,
                    &mut bits,
                    None,
                    0,
                )
                .unwrap(),
            )
        };
        let mask_bits = [0u8; 34];
        let mask =
            unsafe { Owned::new(CreateBitmap(257, 1, 1, 1, Some(mask_bits.as_ptr().cast()))) };
        let info = ICONINFO {
            fIcon: BOOL(1),
            hbmColor: *color,
            hbmMask: *mask,
            ..Default::default()
        };
        let oversized_icon = unsafe { Owned::new(CreateIconIndirect(&info).unwrap()) };
        assert!(icon_to_rgba(*oversized_icon).is_none());
    }

    #[test]
    fn parses_icon_spec_paths_quotes_and_indices() {
        assert_eq!(
            parse_icon_spec(r#""C:\Program Files\App\app.exe",0"#),
            Some((r"C:\Program Files\App\app.exe".to_owned(), Some(0)))
        );
        assert_eq!(
            parse_icon_spec(r#""C:\Program Files\App\app.exe",-102"#),
            Some((r"C:\Program Files\App\app.exe".to_owned(), Some(-102)))
        );
        assert_eq!(
            parse_icon_spec(r"C:\Windows\System32\imageres.dll,-102"),
            Some((r"C:\Windows\System32\imageres.dll".to_owned(), Some(-102)))
        );
        assert_eq!(
            parse_icon_spec(r"C:\Program Files\A,B\app.exe"),
            Some((r"C:\Program Files\A,B\app.exe".to_owned(), None))
        );
        assert_eq!(
            parse_icon_spec(r"C:\Program Files\A,B\app.exe,3"),
            Some((r"C:\Program Files\A,B\app.exe".to_owned(), Some(3)))
        );
        assert_eq!(
            parse_icon_spec(r"%SystemRoot%\System32\imageres.dll,-102"),
            Some((r"%SystemRoot%\System32\imageres.dll".to_owned(), Some(-102)))
        );
        assert!(parse_icon_spec("").is_none());
        assert!(parse_icon_spec("  ").is_none());
        assert!(parse_icon_spec(r#"C:\app.exe,"%1""#).is_none());
        assert!(parse_icon_spec("%1").is_none());
        assert!(parse_icon_spec("C:\\app\0.exe").is_none());
        assert!(parse_icon_spec("C:\\app\n.exe").is_none());
    }

    #[test]
    fn expands_environment_variables_and_rejects_unresolved_or_unc_paths() {
        let root = std::env::var("SystemRoot").expect("SystemRoot environment variable");
        assert_eq!(
            expand_env_vars(r"%SystemRoot%\System32"),
            Some(format!(r"{root}\System32"))
        );
        assert_eq!(
            expand_env_vars(r"%systemroot%\System32"),
            Some(format!(r"{root}\System32"))
        );
        assert!(expand_env_vars(r"%NO_SUCH_AREM_VAR%\tool.exe").is_none());
        assert!(expand_env_vars(r"%SystemRoot%\%NO_SUCH_AREM_VAR%").is_none());
        assert!(expand_env_vars(r"\\server\share\tool.exe").is_none());
        assert!(expand_env_vars("//server/share/tool.exe").is_none());
        assert!(expand_env_vars(r"\\?\UNC\server\share\tool.exe").is_none());
    }

    #[test]
    fn extracts_file_type_command_and_indexed_dll_icon_specs() {
        let extension = extract_icon_spec_rgba(".txt", 16).expect("file type icon");
        assert!(has_alpha(&extension.decode_rgba().unwrap()));
        let command = extract_icon_spec_rgba("notepad.exe", 16).expect("command icon");
        assert!(has_alpha(&command.decode_rgba().unwrap()));
        let indexed = extract_icon_spec_rgba(r"%SystemRoot%\System32\imageres.dll,-102", 16)
            .expect("indexed DLL icon");
        assert!(has_alpha(&indexed.decode_rgba().unwrap()));
    }

    #[test]
    fn rejects_unc_and_malformed_icon_specs() {
        for spec in [
            r"\\server\share\tool.exe",
            r"\\server\share\tool.exe,0",
            "//server/share/tool.exe",
            "",
            "   ",
            "C:\\bad\0path.exe",
            "C:\\bad\npath.exe",
            r#""C:\Program Files\App\app.exe","%1""#,
            r"C:\does-not-exist\app.exe,0",
        ] {
            assert!(extract_icon_spec_rgba(spec, 16).is_none(), "{spec:?}");
        }
    }
}
