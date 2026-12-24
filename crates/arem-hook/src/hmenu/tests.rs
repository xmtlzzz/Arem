use super::icon::{
    DrawItemStruct, MeasureItemStruct, MenuCaptureScratch, ODA_DRAWENTIRE, ODT_MENU,
    capture_drawn_icon, copy_icon_columns, owner_draw_height, row_icon,
};
use super::*;
use std::mem::size_of;

use arem_core::context::{IconCaptureStats, infer_verb};
use arem_core::{IconSkipManifest, IconSkipMode, NativeMenuItem};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS,
    FillRect, GetPixel, HBITMAP, RestoreDC, SetPixelV,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetMenuItemInfoW, HBMMENU_CALLBACK, HMENU, IsMenu, MENUITEMINFOW, MF_BYPOSITION, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MFS_GRAYED, MFT_OWNERDRAW, MFT_STRING,
    MIIM_BITMAP, MIIM_DATA, MIIM_FTYPE, MIIM_STATE, RegisterClassW, SetMenuItemBitmaps,
    SetMenuItemInfoW, UnregisterClassW, WINDOW_EX_STYLE, WM_DRAWITEM, WM_INITMENUPOPUP,
    WM_MEASUREITEM, WNDCLASSW, WS_POPUP,
};
use windows_core::{Owned, PCWSTR, w};

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

const LAZY_ICON_ID: u32 = 103;
const DRAW_ITEM_DATA: usize = 0x2345;

struct MenuOwner {
    hwnd: HWND,
    instance: HINSTANCE,
    class_name: PCWSTR,
}

impl MenuOwner {
    fn new(class_name: PCWSTR) -> Self {
        let instance = HINSTANCE(unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap().0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(menu_owner_proc),
            hInstance: instance,
            lpszClassName: class_name,
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassW(&class) }, 0);
        let mut owner = Self {
            hwnd: HWND::default(),
            instance,
            class_name,
        };
        owner.hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .unwrap();
        owner
    }
}

impl Drop for MenuOwner {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
            let _ = UnregisterClassW(self.class_name, Some(self.instance));
        }
    }
}

unsafe extern "system" fn menu_owner_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INITMENUPOPUP if lparam.0 == 0 => {
            attach_lazy_icon(HMENU(wparam.0 as _));
            LRESULT(0)
        }
        WM_MEASUREITEM => measure_icon(wparam, lparam),
        WM_DRAWITEM => draw_icon(wparam, lparam),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn attach_lazy_icon(menu: HMENU) {
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_DATA,
        ..Default::default()
    };
    if unsafe { GetMenuItemInfoW(menu, LAZY_ICON_ID, false, &mut info) }.is_ok() {
        info.fMask = MIIM_BITMAP;
        info.hbmpItem = HBITMAP(info.dwItemData as _);
        let _ = unsafe { SetMenuItemInfoW(menu, LAZY_ICON_ID, false, &info) };
    }
}

fn measure_icon(wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(measure) = (unsafe { (lparam.0 as *mut MeasureItemStruct).as_mut() }) else {
        return LRESULT(0);
    };
    if measure.control_type != ODT_MENU
        || measure.control_id != 0
        || wparam.0 != 0
        || measure.item_width != 0
        || measure.item_height != 0
        || measure.item_data != DRAW_ITEM_DATA
    {
        return LRESULT(0);
    }
    (measure.item_width, measure.item_height) = match measure.item_id {
        101 => (24, 20),
        102 => (350, 40),
        104..=108 => (240, 24),
        _ => return LRESULT(0),
    };
    LRESULT(1)
}

fn draw_icon(wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(draw) = (unsafe { (lparam.0 as *const DrawItemStruct).as_ref() }) else {
        return LRESULT(0);
    };
    let (width, height, x) = match draw.item_id {
        101 => (24, 20, 1),
        102 => (280, 32, 5),
        104..=108 => (240, 24, 12),
        _ => return LRESULT(0),
    };
    if draw.control_type != ODT_MENU
        || draw.control_id != 0
        || wparam.0 != 0
        || draw.item_action != ODA_DRAWENTIRE
        || draw.item_state != 0
        || draw.item_data != DRAW_ITEM_DATA
        || !unsafe { IsMenu(HMENU(draw.menu.0)) }.as_bool()
        || (
            draw.rect.left,
            draw.rect.top,
            draw.rect.right,
            draw.rect.bottom,
        ) != (0, 0, width, height)
    {
        return LRESULT(0);
    }
    unsafe {
        if draw.item_id == 107 {
            return LRESULT(1);
        }
        if draw.item_id == 108 {
            // Simulate an extension accidentally popping our saved state.
            let _ = RestoreDC(draw.dc, -1);
            return LRESULT(1);
        }
        if (104..=106).contains(&draw.item_id) {
            // The shell draws the menu background, an optional icon after
            // 12 px of padding, and the start of the command label.
            let background = Owned::new(CreateSolidBrush(COLORREF(0x002c_2c2c)));
            let foreground = Owned::new(CreateSolidBrush(COLORREF(0x00d7_7800)));
            // Explorer can leave a transparent border outside the painted
            // background, including on rows with no icon at all.
            let panel = RECT {
                left: if draw.item_id == 106 { 0 } else { 3 },
                top: if draw.item_id == 104 { 3 } else { 0 },
                ..draw.rect
            };
            FillRect(draw.dc, &panel, *background);
            let label = RECT {
                left: 48,
                top: 4,
                right: 92,
                bottom: 20,
            };
            FillRect(draw.dc, &label, *foreground);
            if draw.item_id != 104 {
                let icon = RECT {
                    left: x,
                    top: 0,
                    right: x + height,
                    bottom: height,
                };
                FillRect(draw.dc, &icon, *foreground);
                let _ = SetPixelV(draw.dc, x + height - 1, 12, COLORREF(0x0000_00ff));
            }
            return LRESULT(1);
        }
        let y = 1;
        let _ = SetPixelV(draw.dc, x, y, COLORREF(0x00C0_6020));
        let _ = SetPixelV(draw.dc, x + 1, y, COLORREF(0));
        // Paint the antialiased edge of a red stroke at 50 percent coverage.
        let matte = GetPixel(draw.dc, x + 2, y).0;
        let blended = 0x80 + ((matte & 0x00FE_FEFE) >> 1);
        let _ = SetPixelV(draw.dc, x + 2, y, COLORREF(blended));
        if draw.item_id == 102 {
            // Model a row label starting immediately after the icon square.
            let _ = SetPixelV(draw.dc, x + height, y, COLORREF(0x0000_FFFF));
        }
    }
    LRESULT(1)
}

#[test]
fn captures_real_menu_tree_with_flags_mnemonics_and_verbs() {
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(menu.0, MF_STRING, 100, w!("&Open")).unwrap();
        AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null()).unwrap();
        AppendMenuW(menu.0, MF_STRING | MF_GRAYED, 101, w!("Properties(&R)")).unwrap();
        AppendMenuW(
            submenu.0,
            MF_STRING | MF_CHECKED,
            102,
            w!("复制(&C)\tCtrl+C"),
        )
        .unwrap();
        AppendMenuW(menu.0, MF_POPUP, submenu.0.0 as usize, w!("新建（&W）")).unwrap();
    }
    // DestroyMenu on the parent also destroys its owned submenu.
    std::mem::forget(submenu);

    assert_eq!(
        unsafe { capture_hmenu(menu.0, HWND::default()) },
        vec![
            NativeMenuItem {
                command_id: 100,
                title: "Open".into(),
                raw_title: "&Open".into(),
                verb: Some("open".into()),
                ..Default::default()
            },
            NativeMenuItem {
                enabled: false,
                is_separator: true,
                ..Default::default()
            },
            NativeMenuItem {
                command_id: 101,
                title: "Properties(R)".into(),
                raw_title: "Properties(&R)".into(),
                verb: Some("properties".into()),
                enabled: false,
                ..Default::default()
            },
            NativeMenuItem {
                title: "新建（W）".into(),
                raw_title: "新建（&W）".into(),
                verb: Some("new".into()),
                children: vec![NativeMenuItem {
                    command_id: 102,
                    title: "复制(C)".into(),
                    raw_title: "复制(&C)\tCtrl+C".into(),
                    verb: Some("copy".into()),
                    checked: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
        ]
    );
}

#[test]
fn captured_localized_commands_share_the_resolver_and_keep_their_original_ids() {
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(menu.0, MF_STRING, 41, w!("切り取り(&T)\tCtrl+X")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 42, w!("복사（&C）…")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 43, w!("&EINFÜGEN\tStrg+V")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 44, w!("Пере&именовать\tF2")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 45, w!("&Eliminar")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 46, w!("P&ROPRIÉTÉS …")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 47, w!("Delete (1)")).unwrap();
    }
    let ctx = arem_core::MenuContext {
        native_items: unsafe { capture_hmenu(menu.0, HWND::default()) },
        ..arem_core::MenuContext::sample_file()
    };
    assert_eq!(ctx.native_items[6].verb, None);
    let resolved =
        arem_core::MenuEngine::resolve(&arem_core::default_nilesoft_config(), &ctx, None);
    assert_eq!(resolved.quick_actions.len(), 6);
    for (index, action) in resolved.quick_actions.iter().enumerate() {
        assert!(action.enabled);
        assert!(
            matches!(action.origin, Some(arem_core::ResolvedOrigin::Native {command_id, ..}) if command_id == index as u32 + 41)
        );
    }
}

#[test]
fn hiding_share_and_quick_access_preserves_permissions_and_favorites() {
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let access = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(menu.0, MF_STRING, 101, w!("&Share…")).unwrap();
        AppendMenuW(access.0, MF_STRING, 102, w!("特定用户…")).unwrap();
        AppendMenuW(
            menu.0,
            MF_POPUP,
            access.0.0 as usize,
            w!("授予访问权限(&G)"),
        )
        .unwrap();
        std::mem::forget(access);
        AppendMenuW(menu.0, MF_STRING, 103, w!("固定到快速访问")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 104, w!("添加到收藏夹")).unwrap();
    }
    let ctx = arem_core::MenuContext {
        native_items: unsafe { capture_hmenu(menu.0, HWND::default()) },
        ..arem_core::MenuContext::sample_file()
    };
    let mut config = arem_core::default_nilesoft_config();
    config.items.clear();
    for rule in &mut config.native_rules {
        if matches!(rule.id.as_str(), "hide-share" | "hide-quick-access-pin") {
            rule.enabled = true;
        }
    }
    let resolved = arem_core::MenuEngine::resolve(&config, &ctx, None);
    let rows = resolved.filter_flat("");
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["native:102", "native:104"]
    );
    assert_eq!(rows[0].path_label(), "授予访问权限(G) › 特定用户…");
}

#[test]
fn infers_common_explorer_verbs_from_english_and_chinese_titles() {
    for (titles, verb) in [
        (&["Paste", "粘贴(P)", "貼上（P）"][..], "paste"),
        (
            &[
                "Open file location (I)",
                "打开文件所在的位置",
                "開啟檔案位置",
            ][..],
            "openlocation",
        ),
        (
            &[
                "Run as administrator",
                "以管理员身份运行",
                "以系統管理員身分執行",
            ][..],
            "runas",
        ),
        (
            &["Copy as path", "复制文件地址", "複製為路徑"][..],
            "copyaspath",
        ),
        (
            &["Pin to Quick access", "固定到快速访问", "釘選到快速存取"][..],
            "pintohome",
        ),
        (
            &["Add to Favorites", "添加到收藏夹", "加入我的最愛"][..],
            "addtofavorites",
        ),
        (&["Share", "共享", "共用"][..], "share"),
        (&["Create shortcut", "创建快捷方式", "建立捷徑"][..], "link"),
        (
            &["Restore previous versions", "还原以前的版本", "還原舊版"][..],
            "restore",
        ),
        (
            &["Give access to", "授予访问权限", "授與存取權"][..],
            "giveaccessto",
        ),
        (
            &[
                "Troubleshoot compatibility…",
                "兼容性疑难解答",
                "相容性疑難排解",
            ][..],
            "wrench",
        ),
        (&["Refresh", "刷新", "重新整理"][..], "refresh"),
        (&["View", "查看", "檢視"][..], "eye"),
    ] {
        for title in titles {
            assert_eq!(infer_verb(title), Some(verb), "{title}");
        }
    }
}

#[test]
fn rejects_invalid_menu_and_limits_total_items() {
    assert!(unsafe { capture_hmenu(HMENU::default(), HWND::default()) }.is_empty());
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    for _ in 0..MAX_ITEMS + 1 {
        unsafe { AppendMenuW(menu.0, MF_STRING, 1, w!("&Open")) }.unwrap();
    }
    assert_eq!(
        unsafe { capture_hmenu(menu.0, HWND::default()) }.len(),
        MAX_ITEMS
    );
}

fn menu_bitmap(bgra: [u8; 4]) -> Owned<HBITMAP> {
    let dib_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 16,
            biHeight: -16,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = unsafe {
        Owned::new(CreateDIBSection(None, &dib_info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap())
    };
    assert!(!bits.is_null());
    unsafe { std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), 16 * 16) }.fill(bgra);
    bitmap
}

#[test]
fn capture_metrics_include_initialization_and_keep_all_commands() {
    let owner = MenuOwner::new(w!("AremCaptureTimingTest"));
    let parent = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let child = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(child.0, MF_STRING, 123, w!("Copy")).unwrap();
        AppendMenuW(parent.0, MF_POPUP, child.0.0 as usize, w!("Tools")).unwrap();
    }
    std::mem::forget(child);
    let (items, stats, _) = unsafe { capture_timed(parent.0, owner.hwnd, false) };
    assert_eq!(items[0].children[0].command_id, 123);
    assert_eq!(stats.initialized_submenus, 1);
    assert!(stats.icons_us + stats.initialization_us.unwrap() <= stats.total_us);
    let (root, stats, mut session) = unsafe { capture_timed(parent.0, owner.hwnd, true) };
    assert!(root[0].deferred && root[0].children.is_empty());
    assert_eq!(stats.initialized_submenus, 0);
    assert!(!session.valid_command(123));
    assert_eq!(session.expand(0), items[0].children);
    assert!(session.expand(0).is_empty());
    assert!(session.valid_command(123));
    let info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_STATE,
        fState: MFS_GRAYED,
        ..Default::default()
    };
    unsafe { SetMenuItemInfoW(parent.0, 0, true, &info) }.unwrap();
    assert!(!session.valid_command(123));
}

#[test]
fn initializes_the_root_popup_before_capturing_lazy_icons() {
    let owner = MenuOwner::new(w!("AremMenuInitTestWindow"));
    let bitmap = menu_bitmap([5, 30, 60, 255]);
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_DATA,
        dwItemData: (*bitmap).0 as usize,
        ..Default::default()
    };
    unsafe {
        AppendMenuW(menu.0, MF_STRING, LAZY_ICON_ID as usize, w!("Lazy icon")).unwrap();
        SetMenuItemInfoW(menu.0, LAZY_ICON_ID, false, &info).unwrap();
    }
    let before = unsafe { capture_hmenu(menu.0, HWND::default()) };
    assert!(before[0].icon_rgba.is_none());

    let items = unsafe { capture_hmenu(menu.0, owner.hwnd) };
    let icon = items[0].icon_rgba.as_ref().expect("lazy root menu bitmap");
    assert_eq!((icon.width, icon.height), (16, 16));
    assert_eq!(
        icon.decode_rgba().unwrap(),
        [60, 30, 5, 255].repeat(16 * 16)
    );
}

#[test]
fn captures_checked_and_unchecked_bitmaps_when_hbmp_item_is_null() {
    let unchecked = menu_bitmap([5, 30, 60, 255]);
    let checked = menu_bitmap([45, 15, 1, 255]);
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    for (position, state) in [MF_STRING, MF_STRING | MF_CHECKED].into_iter().enumerate() {
        unsafe {
            AppendMenuW(menu.0, state, position + 1, w!("Checkmark icon")).unwrap();
            SetMenuItemBitmaps(
                menu.0,
                position as u32,
                MF_BYPOSITION,
                Some(*unchecked),
                Some(*checked),
            )
            .unwrap();
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                ..Default::default()
            };
            GetMenuItemInfoW(menu.0, position as u32, true, &mut info).unwrap();
            assert!(info.hbmpItem.is_invalid());
        }
    }
    let items = unsafe { capture_hmenu(menu.0, HWND::default()) };
    assert_eq!(items.len(), 2);
    for (item, expected) in items.iter().zip([[60, 30, 5, 255], [1, 15, 45, 255]]) {
        let icon = item.icon_rgba.as_ref().expect("checkmark bitmap");
        assert_eq!((icon.width, icon.height), (16, 16));
        assert_eq!(icon.decode_rgba().unwrap(), expected.repeat(16 * 16));
    }
}

#[test]
fn measures_callback_icons_and_crops_full_owner_drawn_rows() {
    let owner = MenuOwner::new(w!("AremMenuDrawTestWindow"));
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    for (position, (bitmap, kind)) in [
        (HBMMENU_CALLBACK, MFT_STRING),
        (HBITMAP::default(), MFT_OWNERDRAW),
    ]
    .into_iter()
    .enumerate()
    {
        let info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: kind,
            hbmpItem: bitmap,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        };
        unsafe {
            AppendMenuW(menu.0, MF_STRING, 101 + position, w!("Drawn icon")).unwrap();
            SetMenuItemInfoW(menu.0, position as u32, true, &info).unwrap();
        }
    }

    let items = unsafe { capture_hmenu(menu.0, owner.hwnd) };
    assert_eq!(items.len(), 2);
    for (item, (width, height, left)) in items.into_iter().zip([(24, 20, 1), (32, 32, 0)]) {
        let icon = item.icon_rgba.expect("owner-drawn menu icon");
        assert_eq!((icon.width, icon.height), (width, height));
        let mut expected = vec![[0; 4]; (width * height) as usize];
        let start = (width + left) as usize;
        expected[start..start + 3].copy_from_slice(&[
            [32, 96, 192, 255],
            [0, 0, 0, 255],
            [255, 0, 0, 128],
        ]);
        assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
    }
}

#[test]
fn alpha_in_the_row_label_does_not_suppress_legacy_icon_recovery() {
    let mut pixels = vec![[0; 4]; 280 * 32];
    for (y, row) in pixels.as_chunks_mut::<280>().0.iter_mut().enumerate() {
        row[63] = [y as u8, 100, 200, 0];
        row[64..].fill([255; 4]);
    }
    let gutter = copy_icon_columns(&pixels, 280, 64);
    assert_eq!(gutter.len(), 64 * 32);
    assert!(gutter.iter().all(|pixel| pixel[3] == 0));
    assert_eq!(gutter.last(), Some(&[31, 100, 200, 0]));
    assert_eq!(copy_icon_columns(&pixels, 280, 280), pixels);
}

#[test]
fn owner_draw_canvas_fits_the_scaled_system_icon() {
    for measured in [0, 3, 6, 16, 24] {
        assert_eq!(owner_draw_height(measured, 24), 24);
    }
    assert_eq!(owner_draw_height(40, 16), 32);
    assert_eq!(owner_draw_height(16, 48), 48);
}

#[test]
fn centers_inset_icons_without_erasing_solid_icons_on_transparent_rows() {
    let mut pixels = vec![[0; 4]; 160 * 24];
    let blue = [0, 120, 215, 255];
    for row in pixels.as_chunks_mut::<160>().0 {
        row[3..27].fill(blue);
    }
    let icon = row_icon(pixels, 160, 24).unwrap();
    assert_eq!(icon.decode_rgba().unwrap(), [blue; 24 * 24].as_flattened());

    let mut pixels = vec![[0; 4]; 160 * 24];
    for row in pixels.as_chunks_mut::<160>().0 {
        row[3..].fill([240, 240, 240, 255]);
        row[16..32].fill(blue);
    }
    let icon = row_icon(pixels, 160, 24).unwrap();
    let mut expected = [[0; 4]; 24 * 24];
    for row in expected.as_chunks_mut::<24>().0 {
        row[4..20].fill(blue);
    }
    assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
}

#[test]
fn reuses_only_clean_matching_owner_draw_surfaces() {
    let owner = MenuOwner::new(w!("AremMenuCanvasTestWindow"));
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let capture = |id, scratch: &mut MenuCaptureScratch| {
        let info = MENUITEMINFOW {
            wID: id,
            fType: MFT_OWNERDRAW,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        };
        capture_drawn_icon(menu.0, owner.hwnd, &info, scratch)
    };
    let mut scratch = MenuCaptureScratch::default();
    let first = capture(105, &mut scratch).unwrap();
    let dc = scratch.canvas.as_ref().unwrap().dc.handle;
    assert!(capture(107, &mut scratch).is_none(), "stale pixels");
    assert_eq!(scratch.canvas.as_ref().unwrap().dc.handle, dc);
    assert_eq!(capture(105, &mut scratch).unwrap(), first);
    assert!(capture(108, &mut scratch).is_none());
    assert!(scratch.canvas.is_none(), "kept a DC after RestoreDC failed");
    assert_eq!(capture(105, &mut scratch).unwrap(), first);
    assert_eq!(capture(102, &mut scratch).unwrap().width, 32);
    let canvas = scratch.canvas.as_ref().unwrap();
    assert_eq!((canvas.width, canvas.height), (280, 32));
}

#[test]
fn skips_empty_gutters_and_preserves_both_edges_of_padded_shell_icons() {
    let owner = MenuOwner::new(w!("AremPaddedMenuTestWindow"));
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    for id in 104..=106 {
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        };
        if id == 106 {
            info.fMask |= MIIM_BITMAP;
            info.hbmpItem = HBMMENU_CALLBACK;
        }
        unsafe {
            AppendMenuW(menu.0, MF_STRING, id, w!("Menu item")).unwrap();
            SetMenuItemInfoW(menu.0, id as u32, false, &info).unwrap();
        }
    }
    let items = unsafe { capture_hmenu(menu.0, owner.hwnd) };
    assert_eq!(items.len(), 3);
    assert!(
        items[0].icon_rgba.is_none(),
        "plain background hid the fallback icon"
    );
    let mut expected = [[0, 120, 215, 255]; 24 * 24];
    expected[12 * 24 + 23] = [255, 0, 0, 255];
    for item in &items[1..] {
        let icon = item.icon_rgba.as_ref().expect("padded shell icon");
        assert_eq!((icon.width, icon.height), (24, 24));
        assert_eq!(icon.decode_rgba().unwrap(), expected.as_flattened());
    }
}

#[test]
fn captures_real_menu_bitmap_icons_with_a_tree_wide_budget() {
    let bitmap = menu_bitmap([50, 25, 10, 128]);
    let item_info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        hbmpItem: *bitmap,
        ..Default::default()
    };

    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(submenu.0, MF_STRING, 1, w!("Nested item")).unwrap();
        SetMenuItemInfoW(submenu.0, 0, true, &item_info).unwrap();
        AppendMenuW(menu.0, MF_POPUP, submenu.0.0 as usize, w!("Submenu")).unwrap();
    }
    std::mem::forget(submenu);
    for position in 1..MAX_ITEMS - 1 {
        unsafe {
            AppendMenuW(menu.0, MF_STRING, position + 1, w!("Item")).unwrap();
            SetMenuItemInfoW(menu.0, position as u32, true, &item_info).unwrap();
        }
    }

    let items = unsafe { capture_hmenu(menu.0, HWND::default()) };
    assert_eq!(items.len() + items[0].children.len(), MAX_ITEMS);
    let icon = items[0].children[0]
        .icon_rgba
        .as_ref()
        .expect("submenu icon");
    assert_eq!((icon.width, icon.height), (16, 16));
    assert_eq!(
        icon.decode_rgba().unwrap(),
        [20, 50, 100, 128].repeat(16 * 16)
    );
    assert!(
        items[1..MAX_ICONS]
            .iter()
            .all(|item| item.icon_rgba.is_some())
    );
    assert!(
        items[MAX_ICONS..]
            .iter()
            .all(|item| item.icon_rgba.is_none())
    );
}

#[test]
fn icon_capture_telemetry_tracks_text_only_mixed_and_budget_capped_menus() {
    // 1. Plain text-only menu: zero icon candidates and zero image bytes.
    let plain = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(plain.0, MF_STRING, 1, w!("Open")).unwrap();
        AppendMenuW(plain.0, MF_SEPARATOR, 0, None).unwrap();
        AppendMenuW(plain.0, MF_STRING, 2, w!("Properties")).unwrap();
    }
    let (plain_items, plain_stats, _) = unsafe { capture_timed(plain.0, HWND::default(), false) };
    assert_eq!(plain_items.len(), 3);
    assert_eq!(
        plain_stats.icon_stats,
        Some(IconCaptureStats {
            candidates: 0,
            converted: 0,
            failed: 0,
            budget_capped: 0,
            skipped_builtin: 0,
            would_skip_builtin: 0,
            image_bytes: 0,
        })
    );

    // 2. Mixed owner-draw menu (1 failed plain background + 2 converted 24x24 icons).
    let owner = MenuOwner::new(w!("AremIconTelemetryMixedWindow"));
    let mixed = Menu(unsafe { CreatePopupMenu() }.unwrap());
    for id in 104..=106 {
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        };
        if id == 106 {
            info.fMask |= MIIM_BITMAP;
            info.hbmpItem = HBMMENU_CALLBACK;
        }
        unsafe {
            AppendMenuW(mixed.0, MF_STRING, id, w!("Menu item")).unwrap();
            SetMenuItemInfoW(mixed.0, id as u32, false, &info).unwrap();
        }
    }
    let (mixed_items, mixed_stats, _) = unsafe { capture_timed(mixed.0, owner.hwnd, false) };
    let mixed_icon_stats = mixed_stats.icon_stats.expect("icon telemetry present");
    assert_eq!(mixed_icon_stats.candidates, 3);
    assert_eq!(mixed_icon_stats.converted, 2);
    assert_eq!(mixed_icon_stats.failed, 1);
    assert_eq!(mixed_icon_stats.budget_capped, 0);
    assert_eq!(mixed_icon_stats.image_bytes, 2 * 24 * 24 * 4);
    assert_eq!(
        mixed_items.iter().filter(|i| i.icon_rgba.is_some()).count(),
        2
    );

    // 3. Icon-dense menu exceeding MAX_ICONS budget.
    let bitmap = menu_bitmap([50, 25, 10, 128]);
    let item_info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        hbmpItem: *bitmap,
        ..Default::default()
    };
    let dense = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let total_rows = MAX_ICONS + 10;
    for pos in 0..total_rows {
        unsafe {
            AppendMenuW(dense.0, MF_STRING, pos + 1, w!("Dense")).unwrap();
            SetMenuItemInfoW(dense.0, pos as u32, true, &item_info).unwrap();
        }
    }
    let (dense_items, dense_stats, _) = unsafe { capture_timed(dense.0, HWND::default(), false) };
    let dense_icon_stats = dense_stats.icon_stats.expect("icon telemetry present");
    assert_eq!(dense_items.len(), total_rows);
    assert_eq!(dense_icon_stats.candidates, total_rows as u32);
    assert_eq!(dense_icon_stats.converted, MAX_ICONS as u32);
    assert_eq!(dense_icon_stats.failed, 0);
    assert_eq!(dense_icon_stats.budget_capped, 10);
    assert_eq!(dense_icon_stats.image_bytes, MAX_ICONS as u64 * 16 * 16 * 4);
    assert_eq!(
        dense_icon_stats.candidates,
        dense_icon_stats.converted
            + dense_icon_stats.failed
            + dense_icon_stats.budget_capped
            + dense_icon_stats.skipped_builtin
    );
}

#[test]
fn builtin_icon_skip_observes_and_skips_only_unique_leaf_manifest_verbs() {
    let bitmap = menu_bitmap([10, 80, 200, 255]);
    let set_bmp = |menu: HMENU, id: u32| {
        let info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: *bitmap,
            ..Default::default()
        };
        unsafe { SetMenuItemInfoW(menu, id, false, &info).unwrap() };
    };

    let build_sample_menu = || {
        let root = Menu(unsafe { CreatePopupMenu() }.unwrap());
        let sub = unsafe { CreatePopupMenu() }.unwrap();
        unsafe {
            // Nested child with verb "cut" inside submenu must NEVER be skipped.
            AppendMenuW(sub, MF_STRING, 601, w!("&Cut")).unwrap();
            set_bmp(sub, 601);

            // Unique top-level manifest verbs: Cut (501) & Copy (502, disabled).
            AppendMenuW(root.0, MF_STRING, 501, w!("剪切(&T)")).unwrap();
            set_bmp(root.0, 501);
            AppendMenuW(root.0, MF_STRING | MF_GRAYED, 502, w!("&Copy")).unwrap();
            set_bmp(root.0, 502);

            // Duplicate verb/title "Delete" (503, 504): ambiguity must prevent skipping BOTH.
            AppendMenuW(root.0, MF_STRING, 503, w!("&Delete")).unwrap();
            set_bmp(root.0, 503);
            AppendMenuW(root.0, MF_STRING, 504, w!("删除(&D)")).unwrap();
            set_bmp(root.0, 504);

            // Checked item "Paste" (505): keep=true in MenuEngine, must NOT be skipped.
            AppendMenuW(root.0, MF_STRING | MF_CHECKED, 505, w!("&Paste")).unwrap();
            set_bmp(root.0, 505);

            // Third-party items (Notepad++, Bandizip): must ALWAYS retain full icon.
            AppendMenuW(root.0, MF_STRING, 506, w!("Edit with Notepad++")).unwrap();
            set_bmp(root.0, 506);
            AppendMenuW(root.0, MF_STRING, 507, w!("Bandizip")).unwrap();
            set_bmp(root.0, 507);

            // Submenu whose title happens to match a manifest verb ("Properties"): never skip.
            AppendMenuW(root.0, MF_POPUP, sub.0 as usize, w!("&Properties")).unwrap();
            let sub_info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                hbmpItem: *bitmap,
                ..Default::default()
            };
            SetMenuItemInfoW(root.0, 7, true, &sub_info).unwrap();
        }
        root
    };

    let make_manifest = |mode| IconSkipManifest {
        generation: 5,
        mode,
        verbs: vec![
            "copy".into(),
            "cut".into(),
            "delete".into(),
            "paste".into(),
            "properties".into(),
        ],
    };

    let owner = MenuOwner::new(w!("AremIconSkipTestWindow"));

    // 1. Baseline (no manifest / legacy): all 9 bitmaps converted.
    let m_base = build_sample_menu();
    let (base_items, base_stats, _) =
        unsafe { capture_timed_with_policy(m_base.0, owner.hwnd, false, None) };
    let base_icons = base_stats.icon_stats.unwrap();
    assert_eq!(base_icons.candidates, 9);
    assert_eq!(base_icons.converted, 9);
    assert_eq!(base_icons.skipped_builtin, 0);
    assert_eq!(base_icons.would_skip_builtin, 0);

    // 2. ObserveOnly: counts 2 eligible rows (Cut, Copy), yet output is 100% identical to baseline.
    let m_obs = build_sample_menu();
    let obs_manifest = make_manifest(IconSkipMode::ObserveOnly);
    let (obs_items, obs_stats, _) =
        unsafe { capture_timed_with_policy(m_obs.0, owner.hwnd, false, Some(&obs_manifest)) };
    let obs_icons = obs_stats.icon_stats.unwrap();
    assert_eq!(obs_items, base_items);
    assert_eq!(obs_icons.candidates, 9);
    assert_eq!(obs_icons.converted, 9);
    assert_eq!(obs_icons.skipped_builtin, 0);
    assert_eq!(obs_icons.would_skip_builtin, 2);

    // 3. Enabled: skips ONLY Cut (101) and Copy (102); keeps commands, enabled states, duplicates,
    // checked, third-party icons, submenu icon, and nested Cut child icon intact.
    let m_skip = build_sample_menu();
    let skip_manifest = make_manifest(IconSkipMode::Enabled);
    let (skip_items, skip_stats, budget) =
        unsafe { capture_timed_with_policy(m_skip.0, owner.hwnd, false, Some(&skip_manifest)) };
    let skip_icons = skip_stats.icon_stats.unwrap();
    assert_eq!(skip_icons.candidates, 9);
    assert_eq!(skip_icons.converted, 7);
    assert_eq!(skip_icons.skipped_builtin, 2);
    assert_eq!(skip_icons.would_skip_builtin, 0);
    assert_eq!(
        skip_icons.candidates,
        skip_icons.converted
            + skip_icons.failed
            + skip_icons.budget_capped
            + skip_icons.skipped_builtin
    );
    // Command IDs, enabled states, titles, verbs, and valid_command remain 100% intact.
    assert_eq!(skip_items[0].command_id, 501);
    assert!(skip_items[0].enabled);
    assert_eq!(skip_items[0].icon_rgba, None);
    assert!(budget.valid_command(501));
    assert_eq!(skip_items[1].command_id, 502);
    assert!(!skip_items[1].enabled);
    assert_eq!(skip_items[1].icon_rgba, None);
    assert!(!budget.valid_command(502));
    // Duplicates (103, 104), checked (105), Notepad++ (106), Bandizip (107), submenu & nested child all kept!
    for (idx, item) in skip_items.iter().enumerate().take(8).skip(2) {
        assert!(
            item.icon_rgba.is_some(),
            "item {idx} ({}) must retain original icon",
            item.title
        );
    }
    assert!(skip_items[7].children[0].icon_rgba.is_some());
}

#[test]
fn fast_deferred_root_uses_placeholder_and_eager_expand_after_init() {
    let owner = MenuOwner::new(w!("AremDeferredRootExpandTestWindow"));
    let bitmap = menu_bitmap([5, 30, 60, 255]);
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let data = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_DATA,
        dwItemData: (*bitmap).0 as usize,
        ..Default::default()
    };
    unsafe {
        AppendMenuW(submenu.0, MF_STRING, 124, w!("Nested")).unwrap();
        AppendMenuW(menu.0, MF_POPUP, submenu.0.0 as usize, w!("Tools")).unwrap();
        AppendMenuW(menu.0, MF_STRING, LAZY_ICON_ID as usize, w!("Lazy icon")).unwrap();
        SetMenuItemInfoW(menu.0, LAZY_ICON_ID, false, &data).unwrap();
    }
    std::mem::forget(submenu);

    let (placeholder, stats, mut session) =
        unsafe { capture_timed_with_file_options(menu.0, owner.hwnd, true, None, true, false) };
    assert_eq!(
        placeholder,
        vec![NativeMenuItem {
            deferred: true,
            title: "System menu".into(),
            ..Default::default()
        }]
    );
    assert!(stats.deferred_root);
    assert!(!stats.light_icons);
    assert_eq!(stats.initialization_us, Some(0));
    assert_eq!(stats.initialized_submenus, 0);
    assert_eq!(stats.icons_us, 0);

    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        ..Default::default()
    };
    unsafe { GetMenuItemInfoW(menu.0, LAZY_ICON_ID, false, &mut info) }.unwrap();
    assert!(
        info.hbmpItem.is_invalid(),
        "fast capture must not send WM_INITMENUPOPUP"
    );

    assert!(session.expand(1).is_empty());
    let items = session.expand(0);
    assert_eq!(items.len(), 2);
    assert!(!items[0].deferred);
    assert_eq!(items[0].title, "Tools");
    assert_eq!(items[0].children.len(), 1);
    assert_eq!(items[0].children[0].command_id, 124);
    assert!(!items[0].children[0].deferred);
    assert_eq!(items[1].command_id, LAZY_ICON_ID);
    let icon = items[1]
        .icon_rgba
        .as_ref()
        .expect("expand initialized the root and captured its icon");
    assert_eq!(
        icon.decode_rgba().unwrap(),
        [60, 30, 5, 255].repeat(16 * 16)
    );
    assert!(session.valid_command(124));
    assert!(session.valid_command(LAZY_ICON_ID));
    assert!(session.expand(0).is_empty());
}

#[test]
fn deferred_root_expand_rejects_stale_owner_and_destroyed_menu() {
    let owner = MenuOwner::new(w!("AremDeferredRootStaleTestWindow"));
    let live = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe { AppendMenuW(live.0, MF_STRING, 1, w!("Open")).unwrap() };
    let (placeholder, stats, mut session) = unsafe {
        capture_timed_with_file_options(live.0, HWND::default(), false, None, true, false)
    };
    assert_eq!(placeholder.len(), 1);
    assert!(stats.deferred_root);
    assert!(session.expand(0).is_empty());
    assert!(session.expand(0).is_empty());

    let stale = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe { AppendMenuW(stale.0, MF_STRING, 1, w!("Open")).unwrap() };
    let handle = stale.0;
    let (_, _, mut session) =
        unsafe { capture_timed_with_file_options(handle, owner.hwnd, false, None, true, false) };
    let _ = unsafe { DestroyMenu(handle) };
    std::mem::forget(stale);
    assert!(session.expand(0).is_empty());
    assert!(session.expand(0).is_empty());
}

#[test]
fn light_mode_skips_unchecked_owner_draw_and_keeps_bitmaps_and_checked() {
    let owner = MenuOwner::new(w!("AremLightModeInitialTestWindow"));
    let bitmap = menu_bitmap([5, 30, 60, 255]);
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let set_item = |position: u32, info: MENUITEMINFOW| {
        unsafe { SetMenuItemInfoW(menu.0, position, true, &info).unwrap() };
    };
    unsafe {
        AppendMenuW(menu.0, MF_STRING, 101, w!("Unchecked callback")).unwrap();
        AppendMenuW(menu.0, MF_STRING, 102, w!("Unchecked owner draw")).unwrap();
        AppendMenuW(
            menu.0,
            MF_STRING | MF_CHECKED,
            102,
            w!("Checked owner draw"),
        )
        .unwrap();
        AppendMenuW(menu.0, MF_STRING, 201, w!("Owner draw bitmap")).unwrap();
    }
    set_item(
        0,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_STRING,
            hbmpItem: HBMMENU_CALLBACK,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    set_item(
        1,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            hbmpItem: HBITMAP::default(),
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    set_item(
        2,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            hbmpItem: HBITMAP::default(),
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    set_item(
        3,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            hbmpItem: *bitmap,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );

    let (baseline_items, _, _) = unsafe { capture_timed(menu.0, owner.hwnd, false) };
    assert!(baseline_items.iter().all(|item| item.icon_rgba.is_some()));

    let (items, stats, _) =
        unsafe { capture_timed_with_file_options(menu.0, owner.hwnd, false, None, false, true) };
    assert_eq!(items.len(), 4);
    assert!(stats.light_icons);
    assert!(!stats.deferred_root);
    assert!(items[0].icon_rgba.is_none());
    assert!(items[1].icon_rgba.is_none());
    assert!(items[2].checked);
    assert!(items[2].icon_rgba.is_some());
    let icon = items[3]
        .icon_rgba
        .as_ref()
        .expect("real HBITMAP icon must be preserved");
    assert_eq!((icon.width, icon.height), (16, 16));
    assert_eq!(
        icon.decode_rgba().unwrap(),
        [60, 30, 5, 255].repeat(16 * 16)
    );
    let icon_stats = stats.icon_stats.expect("icon telemetry");
    assert_eq!(icon_stats.candidates, 2);
    assert_eq!(icon_stats.converted, 2);
    assert_eq!(icon_stats.failed, 0);
    assert_eq!(icon_stats.budget_capped, 0);
    assert_eq!(icon_stats.skipped_builtin, 0);
}

#[test]
fn light_mode_applies_to_deferred_root_and_lazy_submenu_expansion() {
    let owner = MenuOwner::new(w!("AremLightModeDeferredTestWindow"));
    let set_item = |menu: HMENU, position: u32, info: MENUITEMINFOW| {
        unsafe { SetMenuItemInfoW(menu, position, true, &info).unwrap() };
    };

    let root = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let submenu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    let submenu_handle = submenu.0;
    unsafe {
        AppendMenuW(submenu_handle, MF_STRING, 101, w!("Unchecked callback")).unwrap();
        AppendMenuW(
            submenu_handle,
            MF_STRING | MF_CHECKED,
            102,
            w!("Checked owner draw"),
        )
        .unwrap();
        AppendMenuW(root.0, MF_POPUP, submenu_handle.0 as usize, w!("Lazy")).unwrap();
    }
    set_item(
        submenu_handle,
        0,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_STRING,
            hbmpItem: HBMMENU_CALLBACK,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    set_item(
        submenu_handle,
        1,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            hbmpItem: HBITMAP::default(),
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    std::mem::forget(submenu);

    let (initial, stats, mut session) =
        unsafe { capture_timed_with_file_options(root.0, owner.hwnd, true, None, false, true) };
    assert!(stats.light_icons);
    assert!(!stats.deferred_root);
    assert_eq!(initial.len(), 1);
    assert!(initial[0].deferred && initial[0].children.is_empty());
    let children = session.expand(0);
    assert_eq!(children.len(), 2);
    assert!(children[0].icon_rgba.is_none());
    assert!(children[1].checked);
    assert!(children[1].icon_rgba.is_some());
    assert!(session.valid_command(102));

    let fast = Menu(unsafe { CreatePopupMenu() }.unwrap());
    unsafe {
        AppendMenuW(fast.0, MF_STRING, 101, w!("Unchecked callback")).unwrap();
        AppendMenuW(
            fast.0,
            MF_STRING | MF_CHECKED,
            102,
            w!("Checked owner draw"),
        )
        .unwrap();
    }
    set_item(
        fast.0,
        0,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_STRING,
            hbmpItem: HBMMENU_CALLBACK,
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    set_item(
        fast.0,
        1,
        MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_DATA,
            fType: MFT_OWNERDRAW,
            hbmpItem: HBITMAP::default(),
            dwItemData: DRAW_ITEM_DATA,
            ..Default::default()
        },
    );
    let (placeholder, stats, mut session) =
        unsafe { capture_timed_with_file_options(fast.0, owner.hwnd, false, None, true, true) };
    assert_eq!(placeholder.len(), 1);
    assert!(placeholder[0].deferred);
    assert!(stats.deferred_root && stats.light_icons);
    let items = session.expand(0);
    assert_eq!(items.len(), 2);
    assert!(items[0].icon_rgba.is_none());
    assert!(items[1].checked);
    assert!(items[1].icon_rgba.is_some());
}

// Isolate the cost of reading a real, already populated HMENU. This excludes
// Explorer enumeration, callbacks for owner-drawn icons and popup rendering.
#[test]
#[ignore = "release-mode Win32 menu capture benchmark"]
fn measure_menu_capture() {
    let owner = MenuOwner::new(w!("AremMenuCaptureBenchmark"));
    let menu = Menu(unsafe { CreatePopupMenu() }.unwrap());
    for i in 0..96 {
        let title = format!("External command {i} (&X)\tCtrl+X\0");
        let wide: Vec<_> = title.encode_utf16().collect();
        unsafe { AppendMenuW(menu.0, MF_STRING, i + 1, PCWSTR(wide.as_ptr())).unwrap() };
    }
    let mut times = Vec::with_capacity(1000);
    for i in 0..1050 {
        let (items, stats, budget) = unsafe { capture_timed(menu.0, owner.hwnd, false) };
        if i == 0 {
            assert_eq!(items.len(), 96);
            assert!(budget.valid_command(96));
        }
        if i >= 50 {
            times.push(stats.total_us);
        }
    }
    times.sort_unstable();
    eprintln!(
        "96-row HMENU, n=1000 p50={}us p95={}us",
        times[499], times[949]
    );
}
