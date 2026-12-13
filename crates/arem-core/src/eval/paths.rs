//! Lexical Windows path handling shared by menu evaluation, launch plans and Explorer capture.
//! Never resolve a drive mapping or touch the file system while evaluating a selection.

use std::collections::HashSet;

use crate::MenuContext;

const SEPS: [char; 2] = ['\\', '/'];

/// Return the root and the path without its UNC marker.
fn unc_parts(path: &str) -> Option<(&str, &str)> {
    let tail = path.strip_prefix(SEPS)?.strip_prefix(SEPS)?;
    let tail = if let Some(tail) = tail.strip_prefix('?') {
        let tail = tail.strip_prefix(SEPS)?;
        if !tail.get(..3)?.eq_ignore_ascii_case("UNC") {
            return None;
        }
        tail[3..].strip_prefix(SEPS)?
    } else {
        tail
    };
    let (server, rest) = tail.split_once(SEPS)?;
    let share = rest.split(SEPS).next()?;
    if [server, share]
        .iter()
        .any(|part| matches!(*part, "" | "." | ".."))
    {
        return None;
    }
    Some((&path[..path.len() - rest.len() + share.len()], tail))
}

/// The server and share prefix, including any extended UNC marker, without a trailing slash.
pub fn unc_root(path: &str) -> Option<&str> {
    unc_parts(path).map(|(root, _)| root)
}

/// Drive-letter root including the separator, preserving any extended path prefix.
pub fn drive_root(path: &str) -> Option<&str> {
    let bare = path.strip_prefix(r"\\?\").unwrap_or(path);
    match bare.as_bytes() {
        [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic() => {
            Some(&path[..path.len() - bare.len() + 3])
        }
        _ => None,
    }
}

pub(super) fn path_root(path: &str) -> Option<&str> {
    drive_root(path).or_else(|| unc_root(path))
}

/// Join a relative descendant without replacing the drive or walking up.
/// This is formatting only, never an authorization check on a filesystem path.
pub(super) fn join(base: &str, child: &str) -> Option<String> {
    if path_root(base).is_none()
        || child.contains([':', '\0'])
        || child
            .split(SEPS)
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    Some(format!(
        r"{}\{}",
        base.trim_end_matches(SEPS),
        child.replace('/', "\\")
    ))
}

/// Containing directory of an item. A drive or share root is its own working directory.
pub(crate) fn path_directory(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(SEPS);
    let root = path_root(path);
    if root.is_none()
        && path
            .strip_prefix(SEPS)
            .is_some_and(|tail| tail.starts_with(SEPS))
    {
        return None;
    }
    if root.is_some_and(|root| trimmed.len() <= root.len()) {
        return root;
    }
    let split = trimmed.rfind(SEPS)?;
    if split == 0 {
        return path.get(..1);
    }
    let parent = trimmed[..split].trim_end_matches(SEPS);
    if root.is_some_and(|root| parent.len() < root.len()) {
        return root;
    }
    (!parent.is_empty()).then_some(parent)
}

pub(crate) fn file_name(path: &str) -> &str {
    let name = path
        .trim_end_matches(SEPS)
        .rsplit(SEPS)
        .next()
        .unwrap_or_default();
    if name.len() == 2 && name.ends_with(':') {
        ""
    } else {
        name
    }
}

/// A background click has one location for network tests but still has zero selected paths.
/// Include an empty location if even the background is unknown so all() returns false.
pub(super) fn locations(ctx: &MenuContext) -> impl Iterator<Item = &str> {
    ctx.paths.iter().map(String::as_str).chain(
        ctx.paths
            .is_empty()
            .then(|| ctx.directory.as_deref().unwrap_or_default()),
    )
}

pub(super) fn selected_root(ctx: &MenuContext) -> &str {
    locations(ctx)
        .next()
        .and_then(path_root)
        .unwrap_or_default()
}

/// Use the actual item path even when Explorer supplied a search or library folder.
pub(super) fn selected_parent(ctx: &MenuContext) -> &str {
    locations(ctx)
        .next()
        .and_then(path_directory)
        .unwrap_or_default()
}

pub(super) fn directory_lines(ctx: &MenuContext) -> String {
    let mut seen = HashSet::new();
    ctx.paths
        .iter()
        .filter_map(|path| path_directory(path))
        .filter(|dir| seen.insert(dir.replace('/', "\\").to_lowercase()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Encode absolute Windows paths only. A UNC server goes in the authority,
/// while the colon in a drive prefix stays literal. Strip extended prefixes.
pub(super) fn file_uri(path: &str) -> String {
    let (mut uri, tail) = if let Some(root) = drive_root(path) {
        let drive = &root[root.len() - 3..root.len() - 1];
        (format!("file:///{drive}/"), &path[root.len()..])
    } else if let Some((_, tail)) = unc_parts(path) {
        ("file://".to_owned(), tail)
    } else {
        return String::new();
    };
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in tail.bytes() {
        match byte {
            b'/' | b'\\' => uri.push('/'),
            b'-' | b'.' | b'_' | b'~' => uri.push(byte as char),
            b if b.is_ascii_alphanumeric() => uri.push(b as char),
            b => {
                uri.push('%');
                uri.push(HEX[usize::from(b >> 4)] as char);
                uri.push(HEX[usize::from(b & 15)] as char);
            }
        }
    }
    uri
}

/// Fallback for views without a folder PIDL. Never infer a working directory from
/// just the first item in a selection across different folders.
pub fn common_directory(paths: &[String]) -> Option<&str> {
    let (first, rest) = paths.split_first()?;
    let dir = path_directory(first)?;
    rest.iter()
        .all(|path| path_directory(path) == Some(dir))
        .then_some(dir)
}

pub(crate) fn selected_directory(ctx: &MenuContext) -> &str {
    ctx.directory
        .as_deref()
        .filter(|dir| !dir.is_empty())
        .or_else(|| common_directory(&ctx.paths))
        .unwrap_or_default()
}
