//! Optional Studio discovery. Only query registrations, never instantiate COM
//! handlers or load executables, icon resources or indirect localized strings.
use std::path::Path;

use super::{HKEY_CLASSES_ROOT, KEY_QUERY_VALUE, KEY_READ, Key, PCWSTR, PWSTR, REG_MULTI_SZ, w};
use arem_core::{context::native_display_title, menu::apps::Scope};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RegEnumKeyExW};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuCatalogEntry {
    pub scope: Scope,
    pub title: String,
    pub icon_hint: Option<String>,
}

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

fn key_string(key: &Key, name: PCWSTR) -> Option<String> {
    String::from_utf16(&key.read_string(name).ok()??).ok()
}

fn class(path: &str) -> Option<Key> {
    Key::open_at(HKEY_CLASSES_ROOT, path, KEY_QUERY_VALUE).ok()?
}

fn sanitize_icon_hint(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty()
        || text.chars().count() > 512
        || text.contains(['\0', '\r', '\n'])
        || text.contains("%1")
    {
        return None;
    }
    let candidate = text.strip_prefix('"').unwrap_or(text);
    if crate::icon::is_unc_network_path(candidate) || crate::icon::is_unc_network_path(text) {
        return None;
    }
    if let Some(expanded) = crate::icon::expand_env_vars(candidate)
        && crate::icon::is_unc_network_path(&expanded)
    {
        return None;
    }
    Some(text.to_owned())
}

fn parse_command_executable(command: &str) -> Option<String> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    let executable = if let Some(rest) = command.strip_prefix('"') {
        let end = rest.find('"')?;
        rest[..end].trim()
    } else {
        let mut executable = None;
        let boundaries = command
            .char_indices()
            .filter_map(|(index, ch)| ch.is_whitespace().then_some(index))
            .chain(std::iter::once(command.len()));
        for end in boundaries {
            let candidate = command[..end].trim_end();
            if has_command_extension(candidate) {
                executable = Some(candidate);
                break;
            }
        }
        executable.or_else(|| command.split_whitespace().next())?
    };
    if executable.is_empty() || is_wrapper_executable(executable) {
        return None;
    }
    Some(executable.to_owned())
}

fn has_command_extension(token: &str) -> bool {
    Path::new(token)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["exe", "cmd", "bat", "com", "lnk"]
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

fn is_wrapper_executable(path: &str) -> bool {
    let Some(name) = Path::new(path).file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    ["rundll32.exe", "wscript.exe", "cscript.exe", "mshta.exe"]
        .iter()
        .any(|wrapper| name.eq_ignore_ascii_case(wrapper))
}

fn clsid_from_value(value: &str) -> Option<String> {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(value);
    let inner = value.strip_prefix('{')?.strip_suffix('}')?;
    let bytes = inner.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    let valid = bytes.iter().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            *byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    });
    valid.then_some(value.to_owned())
}

fn local_registry_path(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() || raw.contains(['\0', '\r', '\n']) {
        return None;
    }
    let expanded = crate::icon::expand_env_vars(raw)?;
    if crate::icon::is_unc_network_path(&expanded) {
        return None;
    }
    Some(expanded)
}

fn known_handler_executables(name: &str) -> &'static [&'static str] {
    match name.trim().to_ascii_lowercase().as_str() {
        "7-zip" => &["7zFM.exe", "7zG.exe"],
        "winrar" => &["WinRAR.exe"],
        "aabdzctx" => &["Bandizip.exe", "Bandizip64.exe"],
        "filesyncex" => &["OneDrive.exe"],
        "yunshellext" | "yunshellexplorercommand" => &["BaiduNetdisk.exe", "baidunetdisk.exe"],
        "quarkclouddrive.contextmenuext" => &["QuarkCloudDrive.exe"],
        "hrshell" | "hrshredshell" => &["HipsMain.exe", "HipsTray.exe", "Huorong.exe"],
        "anotepad++64" | "anotepad++" => &["notepad++.exe"],
        "git_gui" | "git_shell" => &[
            "git-bash.exe",
            "git-cmd.exe",
            r"mingw64\share\git\git-for-windows.ico",
            r"cmd\git-gui.exe",
        ],
        "vscode" => &["Code.exe"],
        _ => &[],
    }
}

fn sibling_handler_icon_hint(name: &str, dll_path: &str) -> Option<String> {
    let executables = known_handler_executables(name);
    if executables.is_empty() {
        return None;
    }
    let dll = Path::new(dll_path);
    let parent = dll.parent()?;
    for directory in [Some(parent), parent.parent()].into_iter().flatten() {
        for executable in executables {
            let candidate = directory.join(executable);
            if candidate.is_file()
                && let Some(path) = candidate.to_str()
                && let Some(hint) = sanitize_icon_hint(path)
            {
                return Some(hint);
            }
        }
    }
    None
}

fn app_path_icon_hint(executable: &str) -> Option<String> {
    let path = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{executable}");
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Ok(Some(key)) = Key::open_at(root, &path, KEY_QUERY_VALUE) else {
            continue;
        };
        let Some(raw) = key_string(&key, PCWSTR::null()) else {
            continue;
        };
        let Some(expanded) = local_registry_path(&raw) else {
            continue;
        };
        if Path::new(&expanded).is_file()
            && let Some(hint) = sanitize_icon_hint(&expanded)
        {
            return Some(hint);
        }
    }
    None
}

fn app_path_handler_icon_hint(name: &str) -> Option<String> {
    for executable in known_handler_executables(name) {
        let file_name = executable.rsplit(['\\', '/']).next().unwrap_or(executable);
        if !Path::new(file_name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        {
            continue;
        }
        if let Some(hint) = app_path_icon_hint(file_name) {
            return Some(hint);
        }
    }
    None
}

fn handler_icon_hint(handler_path: &str, name: &str) -> Option<String> {
    let clsid = class(handler_path)
        .and_then(|key| key_string(&key, PCWSTR::null()))
        .and_then(|value| clsid_from_value(&value))
        .or_else(|| clsid_from_value(name));
    let dll_path = clsid.and_then(|clsid| {
        class(&format!(r"CLSID\{clsid}\InprocServer32"))
            .and_then(|key| key_string(&key, PCWSTR::null()))
            .and_then(|raw| local_registry_path(&raw))
    });
    if let Some(dll_path) = dll_path.as_deref()
        && Path::new(dll_path).is_file()
        && let Some(hint) = sibling_handler_icon_hint(name, dll_path)
    {
        return Some(hint);
    }
    if let Some(hint) = app_path_handler_icon_hint(name) {
        return Some(hint);
    }
    let dll_path = dll_path?;
    if Path::new(&dll_path).is_file() {
        return sanitize_icon_hint(&dll_path);
    }
    None
}

fn shell_icon_hint(entry_path: &str) -> Option<String> {
    if let Some(key) = class(entry_path)
        && let Some(raw) = key_string(&key, w!("Icon"))
        && let Some(hint) = sanitize_icon_hint(&raw)
    {
        return Some(hint);
    }
    let command = class(&format!(r"{entry_path}\command"))?;
    let raw = key_string(&command, PCWSTR::null())?;
    let executable = parse_command_executable(&raw)?;
    sanitize_icon_hint(&executable)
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

fn collect(root: &str, scope: Scope, result: &mut Vec<MenuCatalogEntry>) {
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
            let entry_path = format!(r"{path}\{name}");
            if let Some(caption) = registered_caption(&name) {
                let icon_hint = if suffix == "shell" {
                    shell_icon_hint(&entry_path).or_else(|| app_path_handler_icon_hint(&name))
                } else {
                    handler_icon_hint(&entry_path, &name)
                };
                result.push(MenuCatalogEntry {
                    scope,
                    title: caption.to_owned(),
                    icon_hint,
                });
            } else if suffix == "shell"
                && let Some(k) = class(&entry_path)
                && k.read_raw(w!("LegacyDisable")).is_ok_and(|v| v.is_none())
                && k.read_raw(w!("ProgrammaticAccessOnly"))
                    .is_ok_and(|v| v.is_none())
                && let Some(text) = label(&k, w!("MUIVerb")).or_else(|| label(&k, PCWSTR::null()))
                && arem_core::context::infer_verb(&text).is_none()
            {
                result.push(MenuCatalogEntry {
                    scope,
                    title: text,
                    icon_hint: shell_icon_hint(&entry_path),
                });
            }
        }
    }
}

fn new_types(result: &mut Vec<MenuCatalogEntry>) {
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
            result.push(MenuCatalogEntry {
                scope: Scope::New,
                title: name,
                icon_hint: Some(ext.clone()),
            });
        }
    }
}

pub fn candidates() -> Vec<MenuCatalogEntry> {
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
    fn parses_command_executable_paths_and_ignores_wrapper_stubs() {
        assert_eq!(
            parse_command_executable(r#""C:\Program Files\App\app.exe" "%1""#),
            Some(r"C:\Program Files\App\app.exe".to_owned())
        );
        assert_eq!(
            parse_command_executable(r"C:\Windows\System32\notepad.exe %1"),
            Some(r"C:\Windows\System32\notepad.exe".to_owned())
        );
        assert_eq!(
            parse_command_executable(r"C:\Program Files\App\app.exe %1"),
            Some(r"C:\Program Files\App\app.exe".to_owned())
        );
        assert_eq!(
            parse_command_executable("code.cmd %1"),
            Some("code.cmd".to_owned())
        );
        for command in [
            r"rundll32.exe shell32.dll,OpenAs_RunDLL %1",
            r#"wscript.exe "C:\script.js" "%1""#,
            r#"cscript.exe //nologo "C:\script.js""#,
            r#"mshta.exe "C:\page.hta" "%1""#,
            r#""C:\Windows\System32\rundll32.exe" shell32.dll,OpenAs_RunDLL %1"#,
            "",
            "   ",
        ] {
            assert_eq!(parse_command_executable(command), None, "{command}");
        }
    }

    #[test]
    fn sanitizes_icon_hints_and_rejects_unsafe_values() {
        assert_eq!(
            sanitize_icon_hint(r"%SystemRoot%\System32\imageres.dll,-102"),
            Some(r"%SystemRoot%\System32\imageres.dll,-102".to_owned())
        );
        assert_eq!(
            sanitize_icon_hint(r#""C:\Program Files\App\app.exe",0"#),
            Some(r#""C:\Program Files\App\app.exe",0"#.to_owned())
        );
        for bad in [
            "",
            "   ",
            "%1",
            r#"C:\app.exe "%1""#,
            "C:\\app\n.exe",
            "C:\\app\0.exe",
            r"\\server\share\app.exe",
            r#""\\server\share\app.exe",0"#,
            "//server/share/app.exe",
        ] {
            assert_eq!(sanitize_icon_hint(bad), None, "{bad:?}");
        }
        assert_eq!(sanitize_icon_hint(&"a".repeat(513)), None);
    }

    #[test]
    fn extracts_and_validates_wrapped_clsid_values() {
        let clsid = "{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";
        assert_eq!(clsid_from_value(clsid), Some(clsid.to_owned()));
        assert_eq!(
            clsid_from_value(&format!("  {clsid}  ")),
            Some(clsid.to_owned())
        );
        assert_eq!(
            clsid_from_value(&format!(r#""{clsid}""#)),
            Some(clsid.to_owned())
        );
        for bad in [
            "",
            "not-a-clsid",
            "{not-a-guid}",
            "86ca1aa0-34aa-4e8b-a509-50c905bae2a2",
            "{86ca1aa0-34aa-4e8b-a509-50c905bae2a2",
        ] {
            assert_eq!(clsid_from_value(bad), None, "{bad:?}");
        }
    }

    #[test]
    #[ignore = "read-only local Explorer registration inventory"]
    fn local_menu_inventory() {
        let t = std::time::Instant::now();
        let entries = candidates();
        for scope in [Scope::Files, Scope::Background, Scope::New] {
            let keys: std::collections::BTreeSet<_> = entries
                .iter()
                .filter(|entry| entry.scope == scope)
                .map(|entry| arem_core::menu::apps::key(scope, &entry.title))
                .collect();
            eprintln!("{scope:?}: {} candidates", keys.len());
        }
        eprintln!("scan {:?}", t.elapsed());
    }
}
