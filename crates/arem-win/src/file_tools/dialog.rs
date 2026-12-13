//! In-memory Win32 dialogs, with no script host, clipboard or temporary files.
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{PCWSTR, w};

use super::{Edit, WinError, wide};

const FIELD: i32 = 100;

pub(super) fn input(edit: Edit) -> Result<Option<String>, WinError> {
    let title = match edit {
        Edit::Extension => "新扩展名 / New extension (txt, .md, tar.gz)",
        Edit::Prefix => "文件名前缀 / Filename prefix",
        Edit::Suffix => "扩展名前的后缀 / Filename suffix",
        Edit::Replace => "替换 原文字|新文字 / Replace old|new",
        Edit::Number => "起始编号 / Start number (001 → 001-…)",
    };
    show(title, None, "预览 / Preview")
}

pub(super) fn confirm(preview: &str, count: usize, skipped: usize) -> Result<bool, WinError> {
    let title = format!("重命名 / Rename {count}  ·  跳过 / Skip {skipped}");
    Ok(show(&title, Some(preview), "重命名 / Rename")?.is_some())
}

pub(super) fn review_hashes(text: &str) -> Result<bool, WinError> {
    Ok(show("SHA-256", Some(text), "复制 / Copy")?.is_some())
}

pub(super) fn error(message: &str) {
    if let Ok(text) = wide(message) {
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                w!("Arem · 文件管理 / File Tools"),
                MB_ICONERROR | MB_SETFOREGROUND,
            )
        };
    }
}

fn show(title: &str, preview: Option<&str>, accept: &str) -> Result<Option<String>, WinError> {
    let review = preview.is_some();
    let (width, height) = if review { (340, 196) } else { (238, 60) };
    // Standard DLGTEMPLATE followed by three DWORD-aligned DLGITEMTEMPLATEs.
    let style = (WS_CAPTION | WS_SYSMENU).0
        | (DS_CENTER | DS_MODALFRAME | DS_SETFONT | DS_SETFOREGROUND) as u32;
    let mut words = vec![
        style as u16,
        (style >> 16) as u16,
        0,
        0,
        3,
        0,
        0,
        width,
        height,
        0,
        0,
    ];
    words.extend(wide(title)?);
    words.push(10);
    words.extend(wide("Segoe UI")?);
    let mut control = |class, id, [x, y, cx, cy]: [u16; 4], flags: u32, label: &str| {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        let style = (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0 | flags;
        words.extend([
            style as u16,
            (style >> 16) as u16,
            0,
            0,
            x,
            y,
            cx,
            cy,
            id,
            0xffff,
            class,
        ]);
        words.extend(label.encode_utf16());
        words.extend([0, 0]);
    };
    let flags = WS_BORDER.0
        | if review {
            (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0
        } else {
            ES_AUTOHSCROLL as u32
        };
    control(
        0x81,
        FIELD as u16,
        [8, 8, width - 16, height - 42],
        flags,
        "",
    );
    control(
        0x80,
        IDOK.0 as u16,
        [width - 158, height - 26, 74, 18],
        if review { 0 } else { BS_DEFPUSHBUTTON as u32 },
        accept,
    );
    control(
        0x80,
        IDCANCEL.0 as u16,
        [width - 80, height - 26, 72, 18],
        if review { BS_DEFPUSHBUTTON as u32 } else { 0 },
        "取消 / Cancel",
    );
    if words.len() % 2 != 0 {
        words.push(0);
    }
    let template: Vec<u32> = words
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| p[0] as u32 | ((p[1] as u32) << 16))
        .collect();
    let mut state = State {
        preview: wide(preview.unwrap_or_default())?,
        input: [0; 513],
    };
    // Modal call, so template, preview and state outlive every callback.
    let result = unsafe {
        DialogBoxIndirectParamW(
            Some(GetModuleHandleW(None)?.into()),
            template.as_ptr().cast(),
            None,
            Some(proc),
            LPARAM((&raw mut state) as isize),
        )
    };
    match result {
        -1 => Err(windows_core::Error::from_thread().into()),
        1 => {
            let len = state
                .input
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(state.input.len());
            Ok(Some(
                String::from_utf16(&state.input[..len])
                    .map_err(|_| WinError::InvalidInput("Invalid Unicode"))?,
            ))
        }
        _ => Ok(None),
    }
}

struct State {
    preview: Vec<u16>,
    input: [u16; 513],
}

unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        if message == WM_INITDIALOG {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0 as _);
            let state = &*(l.0 as *const State);
            if state.preview.len() > 1
                && SetDlgItemTextW(hwnd, FIELD, PCWSTR(state.preview.as_ptr())).is_err()
            {
                let _ = EndDialog(hwnd, 0);
            }
            return 1;
        }
        if message == WM_COMMAND {
            let id = (w.0 & 0xffff) as i32;
            if id == IDOK.0 {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
                if ptr.is_null() {
                    return 0;
                }
                if (&*ptr).preview.len() == 1 {
                    if let Ok(field) = GetDlgItem(Some(hwnd), FIELD)
                        && GetWindowTextLengthW(field) >= 513
                    {
                        let _ = MessageBoxW(
                            Some(hwnd),
                            w!("文本过长 / Text too long"),
                            w!("Arem"),
                            MB_ICONERROR,
                        );
                        return 1;
                    }
                    GetDlgItemTextW(hwnd, FIELD, &mut (*ptr).input);
                }
                let _ = EndDialog(hwnd, 1);
                return 1;
            }
            if id == IDCANCEL.0 {
                let _ = EndDialog(hwnd, 0);
                return 1;
            }
        }
        0
    }
}
