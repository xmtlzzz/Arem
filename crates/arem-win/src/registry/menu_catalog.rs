//! Optional Studio discovery. Only query registrations, never instantiate COM
//! handlers or load executables, icon resources or indirect localized strings.
use super::{HKEY_CLASSES_ROOT, KEY_QUERY_VALUE, KEY_READ, Key, PCWSTR, PWSTR, REG_MULTI_SZ, w};
use arem_core::{context::native_display_title, menu::apps::Scope};
use windows::Win32::System::Registry::RegEnumKeyExW;

fn label(key: &Key, name: PCWSTR) -> Option<String> {
    let text = String::from_utf16(&key.read_string(name).ok()??).ok()?;
    let text = text.trim();
    if text.is_empty()
        || text.len() > 256
        || text.starts_with('@')
        || text.contains(['\\', '/', '%', '\n', '\r'])
    {
        return None;
    }
    Some(native_display_title(text))
}

fn class(path: &str) -> Option<Key> {
    Key::open_at(HKEY_CLASSES_ROOT, path, KEY_QUERY_VALUE).ok()?
}

fn registered_caption(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "aabdzctx" => "Bandizip",
        "7-zip" => "7-Zip",
        "winrar" => "WinRAR",
        "hrshell" | "hrshredshell" => "使用火绒安全进行杀毒",
        "yunshellext" | "yunshellexplorercommand" => "上传到百度网盘",
        "filesyncex" => "Move to OneDrive",
        "quarkclouddrive.contextmenuext" => "上传到夸克网盘",
        "anotepad++64" | "anotepad++" => "Edit with Notepad++",
        "git_gui" | "git_shell" => "Git Bash Here",
        "vscode" => "Open with Code",
        _ => return None,
    })
}

fn collect(root: &str, scope: Scope, result: &mut Vec<(Scope, String)>) {
    for suffix in [r"shellex\ContextMenuHandlers", "shell"] {
        let path = format!(r"{root}\{suffix}");
        let Ok(Some(parent)) = Key::open_at(HKEY_CLASSES_ROOT, &path, KEY_READ) else {
            continue;
        };
        for index in 0..256 {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            if unsafe {
                RegEnumKeyExW(
                    parent.0,
                    index,
                    Some(PWSTR(buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .is_err()
            {
                break;
            }
            let name = String::from_utf16_lossy(&buf[..len as usize]);
            if let Some(caption) = registered_caption(&name) {
                result.push((scope, caption.to_owned()));
            } else if suffix == "shell"
                && let Some(k) = class(&format!(r"{path}\{name}"))
                && k.read_raw(w!("LegacyDisable")).is_ok_and(|v| v.is_none())
                && k.read_raw(w!("ProgrammaticAccessOnly"))
                    .is_ok_and(|v| v.is_none())
                && let Some(text) = label(&k, w!("MUIVerb")).or_else(|| label(&k, PCWSTR::null()))
                && arem_core::context::infer_verb(&text).is_none()
            {
                result.push((scope, text));
            }
        }
    }
}

fn new_types(result: &mut Vec<(Scope, String)>) {
    // Explorer's own short list avoids enumerating thousands of file classes.
    let Ok(Some(cache)) = Key::open(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Discardable\PostSetup\ShellNew",
        KEY_QUERY_VALUE,
    ) else {
        return;
    };
    let Ok(Some(raw)) = cache.read_raw(w!("Classes")) else {
        return;
    };
    if raw.kind != REG_MULTI_SZ.0 || raw.bytes.len() > 65536 || raw.bytes.len() % 2 != 0 {
        return;
    }
    let wide: Vec<_> = raw
        .bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    for item in wide
        .split(|c| *c == 0)
        .take_while(|s| !s.is_empty())
        .take(128)
    {
        let ext = String::from_utf16_lossy(item);
        if !ext.starts_with('.')
            || ext.len() > 96
            || ext.contains(['\\', '/'])
            || matches!(ext.as_str(), ".lnk" | ".library-ms")
        {
            continue;
        }
        let Some(id) = class(&ext).and_then(|k| label(&k, PCWSTR::null())) else {
            continue;
        };
        let name = class(&format!(r"{ext}\ShellNew"))
            .and_then(|k| label(&k, w!("MenuText")))
            .or_else(|| class(&id).and_then(|k| label(&k, PCWSTR::null())));
        if let Some(name) = name {
            result.push((Scope::New, name));
        }
    }
}

pub fn candidates() -> Vec<(Scope, String)> {
    let mut result = Vec::new();
    for root in ["*", "AllFilesystemObjects", "Directory", "Drive", "Folder"] {
        collect(root, Scope::Files, &mut result);
    }
    for root in [r"Directory\Background", "DesktopBackground"] {
        collect(root, Scope::Background, &mut result);
    }
    new_types(&mut result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_never_offers_our_handler_or_guesses_unknown_guids() {
        assert!(registered_caption("Arem").is_none());
        assert!(registered_caption(super::super::AREM_COM_CLSID).is_none());
        assert_eq!(registered_caption(" FileSyncEx"), Some("Move to OneDrive"));
    }
    #[test]
    #[ignore = "read-only local Explorer registration inventory"]
    fn local_menu_inventory() {
        let t = std::time::Instant::now();
        let entries = candidates();
        for scope in [Scope::Files, Scope::Background, Scope::New] {
            let keys: std::collections::BTreeSet<_> = entries
                .iter()
                .filter(|(s, _)| *s == scope)
                .map(|(_, title)| arem_core::menu::apps::key(scope, title))
                .collect();
            eprintln!("{scope:?}: {} candidates", keys.len());
        }
        eprintln!("scan {:?}", t.elapsed());
    }
}
