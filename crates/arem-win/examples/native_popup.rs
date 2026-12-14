//! Standalone GDI preview of Arem's resolved menu. See docs/native-prototype.md.
//! No arguments or --smoke paints offscreen. Only --show starts a menu loop.
use std::error::Error;

use arem_core::{
    MenuActionBinding, MenuContext, MenuEngine, MenuView, MenuViewItem, UiLocale,
    default_nilesoft_config,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Owned, w};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Row {
    title: String,
    // Only enabled leaves carry a binding resolved through the shared MenuView contract.
    binding: Option<MenuActionBinding>,
}

// TPM_RETURNCMD reserves zero for cancellation. Use dense, one-based indices
// mapped through the shared MenuView action table instead of Explorer's raw command IDs.
fn build(items: &[MenuViewItem], view: &MenuView, rows: &mut Vec<Row>) -> Result<Owned<HMENU>> {
    let menu = unsafe { Owned::new(CreatePopupMenu()?) };
    for item in items {
        let (title, enabled, checked, binding, child) = match item {
            MenuViewItem::Separator => {
                unsafe { AppendMenuW(*menu, MF_SEPARATOR, 0, None)? };
                continue;
            }
            MenuViewItem::Action(action) => (
                &action.title,
                action.enabled,
                action.checked,
                action
                    .binding_index
                    .and_then(|idx| view.actions.get(idx))
                    .cloned(),
                None,
            ),
            MenuViewItem::SubMenu(sub) => (
                &sub.title,
                sub.is_expandable(),
                false,
                None,
                Some(build(&sub.children, view, rows)?),
            ),
        };
        rows.push(Row {
            title: title.clone(),
            binding,
        });
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_DATA | MIIM_STATE | MIIM_ID,
            fType: MFT_OWNERDRAW,
            dwItemData: rows.len(),
            wID: rows.len().try_into()?,
            ..Default::default()
        };
        if !enabled {
            info.fState |= MFS_DISABLED;
        }
        if checked {
            info.fState |= MFS_CHECKED;
        }
        if let Some(submenu) = &child {
            info.fMask |= MIIM_SUBMENU;
            info.hSubMenu = **submenu;
        }
        unsafe { InsertMenuItemW(*menu, u32::MAX, true, &info)? };
        // On success DestroyMenu(parent) recursively owns the attached submenu.
        if let Some(submenu) = child {
            std::mem::forget(submenu);
        }
    }
    Ok(menu)
}

struct Popup {
    menu: Owned<HMENU>,
    rows: Vec<Row>,
    font: Owned<HFONT>,
    dpi: i32,
}

fn sample() -> Result<Popup> {
    let mut config = default_nilesoft_config();
    // Keep the verbs in the tree when there is no quick-action toolbar.
    config.behavior.show_quick_actions = false;
    let context = MenuContext::sample_file_for(UiLocale::ZhCn);
    let resolved = MenuEngine::resolve(&config, &context, None);
    let view = MenuView::from_resolved(&resolved);
    let mut rows = Vec::new();
    let menu = build(&view.items, &view, &mut rows)?;
    let dpi = unsafe { GetDpiForSystem() } as i32;
    let font = unsafe {
        Owned::new(CreateFontW(
            -scale(14, dpi),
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
            w!("Microsoft YaHei UI"),
        ))
    };
    if font.is_invalid() {
        return Err("CreateFontW failed".into());
    }
    Ok(Popup {
        menu,
        rows,
        font,
        dpi,
    })
}

fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

// Win32_UI_Controls is not enabled in arem-win. Same ABI as arem-hook/hmenu.rs.
#[repr(C)]
#[derive(Default)]
struct MeasureItem {
    kind: u32,
    control: u32,
    id: u32,
    width: u32,
    height: u32,
    data: usize,
}

#[repr(C)]
#[derive(Default)]
struct DrawItem {
    kind: u32,
    control: u32,
    id: u32,
    action: u32,
    state: u32,
    menu: HWND,
    dc: HDC,
    rect: RECT,
    data: usize,
}

const ODT_MENU: u32 = 1;
const ODS_SELECTED: u32 = 1;
const ODS_GRAYED: u32 = 2;
const ODS_DISABLED: u32 = 4;
const ODS_CHECKED: u32 = 8;
const NORMAL: COLORREF = COLORREF(0x00fcfcfc);
const HIGHLIGHT: COLORREF = COLORREF(0x00faeddd);

impl Popup {
    fn row(&self, index: usize) -> Option<&Row> {
        self.rows.get(index.checked_sub(1)?)
    }

    fn paint(&self, item: &DrawItem) -> bool {
        let Some(row) = self.row(item.data) else {
            return false;
        };
        let dc = item.dc;
        let disabled = item.state & (ODS_GRAYED | ODS_DISABLED) != 0;
        let selected = !disabled && item.state & ODS_SELECTED != 0;
        let mut rect = item.rect;
        let mut title: Vec<_> = row.title.encode_utf16().collect();
        let flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return false;
            }
            SetDCBrushColor(dc, if selected { HIGHLIGHT } else { NORMAL });
            let filled = FillRect(dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
            SelectObject(dc, HGDIOBJ(self.font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(if disabled { 0x00949494 } else { 0x00362922 }));
            rect.left += scale(7, self.dpi);
            if item.state & ODS_CHECKED != 0 {
                DrawTextW(dc, &mut ['✓' as u16], &mut rect, flags);
            }
            rect.left += scale(20, self.dpi);
            rect.right -= scale(24, self.dpi);
            let drawn = DrawTextW(dc, &mut title, &mut rect, flags);
            RestoreDC(dc, saved).as_bool() && filled != 0 && drawn != 0
        }
    }
}

unsafe extern "system" fn owner_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // The owner is created and destroyed on this thread within with_owner.
    unsafe {
        let popup = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Popup;
        if let Some(popup) = popup.as_ref()
            && lp.0 != 0
        {
            match msg {
                WM_MEASUREITEM => {
                    let item = &mut *(lp.0 as *mut MeasureItem);
                    if item.kind == ODT_MENU && popup.row(item.data).is_some() {
                        item.width = scale(254, popup.dpi) as u32;
                        item.height = scale(32, popup.dpi) as u32;
                        return LRESULT(1);
                    }
                }
                WM_DRAWITEM => {
                    let item = &*(lp.0 as *const DrawItem);
                    if item.kind == ODT_MENU {
                        return LRESULT(popup.paint(item) as isize);
                    }
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn with_owner(popup: &Popup, run: impl FnOnce(HWND) -> Result<()>) -> Result<()> {
    // Clear the borrowed pointer even if the preview unwinds (e.g. broken stdout).
    struct Owner(HWND);
    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe {
                SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.0);
            }
        }
    }
    unsafe {
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(None)?.into(),
            lpfnWndProc: Some(owner_proc),
            lpszClassName: w!("AremNativePreview"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows_core::Error::from_thread().into());
        }
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("Arem"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(class.hInstance),
            None,
        );
        let result = window.map_err(Into::into).and_then(|hwnd| {
            let _owner = Owner(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, popup as *const Popup as isize);
            run(hwnd)
        });
        UnregisterClassW(class.lpszClassName, Some(class.hInstance))?;
        result
    }
}

fn show(popup: &Popup, hwnd: HWND) -> Result<()> {
    let mut point = POINT::default();
    let choice = unsafe {
        GetCursorPos(&mut point)?;
        let _ = SetForegroundWindow(hwnd);
        TrackPopupMenu(
            *popup.menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
        .0 as usize
    };
    match popup.row(choice) {
        Some(Row {
            title,
            binding: Some(binding),
        }) => println!("selected {} {:?} {title}", binding.id, binding.command),
        _ => println!("no selection"),
    }
    Ok(())
}

mod offscreen {
    use super::*;

    pub fn smoke(popup: &Popup, hwnd: HWND) -> Result<()> {
        let mut measure = MeasureItem {
            kind: ODT_MENU,
            data: 1,
            ..Default::default()
        };
        unsafe {
            let param = LPARAM((&mut measure as *mut MeasureItem) as isize);
            if SendMessageW(hwnd, WM_MEASUREITEM, None, Some(param)).0 != 1 {
                return Err("owner did not measure the row".into());
            }
            let width = measure.width as i32;
            let height = measure.height as i32;
            let bitmap = Owned::new(CreateBitmap(width, height, 1, 32, None));
            if bitmap.is_invalid() {
                return Err("CreateBitmap failed".into());
            }
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("CreateCompatibleDC failed".into());
            }
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            if previous.is_invalid() {
                let _ = DeleteDC(dc);
                return Err("SelectObject failed".into());
            }
            let mut item = DrawItem {
                kind: ODT_MENU,
                dc,
                rect: RECT {
                    right: width,
                    bottom: height,
                    ..Default::default()
                },
                ..Default::default()
            };
            let result = check_tree(hwnd, *popup.menu, &mut item);
            SelectObject(dc, previous);
            let _ = DeleteDC(dc);
            let (painted, submenus) = result?;
            if painted != popup.rows.len() || submenus == 0 {
                return Err("incomplete submenu traversal".into());
            }
            println!(
                "native_popup smoke ok rows={painted} submenus={submenus} row_px={width}x{height} dpi={}",
                popup.dpi
            );
        }
        Ok(())
    }

    fn check_tree(hwnd: HWND, menu: HMENU, item: &mut DrawItem) -> Result<(usize, usize)> {
        let mut painted = 0;
        let mut submenus = 0;
        for pos in 0..unsafe { GetMenuItemCount(Some(menu)) } {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA | MIIM_SUBMENU | MIIM_ID,
                ..Default::default()
            };
            unsafe { GetMenuItemInfoW(menu, pos as u32, true, &mut info)? };
            if info.fType.contains(MFT_SEPARATOR) {
                continue;
            }
            if !info.fType.contains(MFT_OWNERDRAW) {
                return Err("owner-draw flag missing".into());
            }
            if !info.hSubMenu.is_invalid() {
                let (children, nested) = check_tree(hwnd, info.hSubMenu, item)?;
                painted += children;
                submenus += nested + 1;
            } else if info.wID as usize != info.dwItemData {
                return Err("invalid selection mapping".into());
            }
            item.data = info.dwItemData;
            for (state, expected) in [
                (0, NORMAL),
                (ODS_CHECKED, NORMAL),
                (ODS_SELECTED, HIGHLIGHT),
                (ODS_DISABLED | ODS_SELECTED, NORMAL),
            ] {
                item.state = state;
                let param = LPARAM((item as *mut DrawItem) as isize);
                unsafe {
                    if SendMessageW(hwnd, WM_DRAWITEM, None, Some(param)).0 != 1
                        || GetPixel(item.dc, 1, 1) != expected
                    {
                        return Err("GDI row paint failed".into());
                    }
                }
            }
            painted += 1;
        }
        Ok((painted, submenus))
    }
}

fn main() -> Result<()> {
    let run = match std::env::args().nth(1).as_deref() {
        None | Some("--smoke") => offscreen::smoke,
        Some("--show") => show,
        _ => return Err("usage: native_popup [--smoke | --show]".into()),
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE)?;
    }
    let popup = sample()?;
    with_owner(&popup, |hwnd| run(&popup, hwnd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::MenuCommandRef;

    #[test]
    fn native_tree_paints_through_hidden_owner() -> Result<()> {
        let popup = sample()?;
        with_owner(&popup, |hwnd| offscreen::smoke(&popup, hwnd))
    }

    #[test]
    fn native_and_custom_ids_survive_nested_selection() -> Result<()> {
        let popup = sample()?;
        assert!(popup.row(0).is_none());
        let custom = popup
            .rows
            .iter()
            .filter_map(|r| r.binding.as_ref())
            .find(|b| b.id == "copy-full-path")
            .expect("custom copy-full-path binding");
        assert_eq!(
            custom.command,
            MenuCommandRef::Custom {
                rule_id: "copy-full-path".into()
            }
        );
        let native = popup
            .rows
            .iter()
            .filter_map(|r| r.binding.as_ref())
            .find(|b| b.id == "native:4097")
            .expect("native 4097 binding");
        assert!(matches!(
            native.command,
            MenuCommandRef::Native {
                command_id: 4097,
                ..
            }
        ));
        Ok(())
    }
}
