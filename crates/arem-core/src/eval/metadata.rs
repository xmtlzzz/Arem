//! The only disk-dependent part of evaluation. Probe a single selected item on demand.
use std::fs::Metadata;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{Evaluation, Kind, Value, selected_path};

impl Evaluation<'_> {
    pub(super) fn now(&self) -> i64 {
        *self.now.get_or_init(|| seconds(SystemTime::now()))
    }

    pub(super) fn property(&self, name: &str, active: bool) -> Option<Value> {
        let kind = match name {
            "sel.is_virtual" => return Some(Value::Bool(self.ctx.is_virtual())),
            "sel.is_virtual_back" => {
                return Some(Value::Bool(
                    self.ctx.virtual_context.is_some_and(|v| v.count == 0),
                ));
            }
            "sel.virtual_id" => {
                return Some(
                    self.ctx
                        .virtual_context
                        .map_or(Value::Missing(Kind::Text), |v| {
                            Value::Text(v.id.as_str().into())
                        }),
                );
            }
            "time.now" => return Some(Value::Integer(self.now())),
            "sel.size" | "sel.created" | "sel.modified" | "sel.accessed" | "sel.attributes" => {
                Kind::Integer
            }
            "sel.exists" | "sel.readonly" | "sel.hidden" | "sel.system" | "sel.archive"
            | "sel.reparse" => Kind::Bool,
            _ => return self.host_property(name),
        };
        if !active {
            return Some(Value::Missing(kind));
        }
        let entry = self.metadata.get_or_init(|| probe(selected_path(self.ctx)));
        if name == "sel.exists" {
            return Some(Value::Bool(entry.is_some()));
        }
        let Some(info) = entry else {
            return Some(Value::Missing(kind));
        };
        let value = match name {
            "sel.size" if info.is_file() => i64::try_from(info.len()).ok().map(Value::Integer),
            "sel.created" => info.created().ok().map(seconds).map(Value::Integer),
            "sel.modified" => info.modified().ok().map(seconds).map(Value::Integer),
            "sel.accessed" => info.accessed().ok().map(seconds).map(Value::Integer),
            "sel.readonly" => Some(Value::Bool(info.permissions().readonly())),
            _ => attribute(name, info),
        };
        Some(value.unwrap_or(Value::Missing(kind)))
    }
}

fn seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => {
            -(error.duration().as_secs() as i64) - i64::from(error.duration().subsec_nanos() != 0)
        }
    }
}

#[cfg(windows)]
fn attribute(name: &str, info: &Metadata) -> Option<Value> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let flags = info.file_attributes();
    let bit = match name {
        "sel.attributes" => return Some(Value::Integer(flags.into())),
        "sel.hidden" => FILE_ATTRIBUTE_HIDDEN,
        "sel.archive" => FILE_ATTRIBUTE_ARCHIVE,
        "sel.system" => FILE_ATTRIBUTE_SYSTEM,
        "sel.reparse" => FILE_ATTRIBUTE_REPARSE_POINT,
        _ => return None,
    };
    Some(Value::Bool(flags & bit != 0))
}

#[cfg(not(windows))]
fn attribute(_: &str, _: &Metadata) -> Option<Value> {
    None
}

#[cfg(windows)]
pub(super) fn local_time(seconds: i64) -> Option<String> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx,
    };
    let ticks = u64::try_from(seconds.checked_add(11_644_473_600)?)
        .ok()?
        .checked_mul(10_000_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // Null time zone selects the user's current Windows time zone.
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
    ))
}

#[cfg(not(windows))]
pub(super) fn local_time(_: i64) -> Option<String> {
    None
}

#[cfg(any(windows, test))]
fn drive_path(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
        && !path[3..].contains([':', '\0', '?', '*', '"', '<', '>', '|'])
        && path[3..].split(['/', '\\']).all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            !part.ends_with(['.', ' '])
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !stem
                    .strip_prefix("COM")
                    .or_else(|| stem.strip_prefix("LPT"))
                    .is_some_and(|tail| {
                        matches!(tail.as_bytes(), [b'0'..=b'9']) || matches!(tail, "¹" | "²" | "³")
                    })
        })
}

fn probe(path: &str) -> Option<Metadata> {
    if path.is_empty() || path.len() > 4096 {
        return None;
    }
    #[cfg(windows)]
    if !drive_path(path) {
        return None;
    }
    #[cfg(not(windows))]
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
        return None;
    }

    // A slow filesystem filter must not keep a popup waiting, or create unbounded workers.
    static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
        }
    }
    IN_FLIGHT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < 4).then_some(n + 1)
        })
        .ok()?;
    let slot = Slot;
    let path = path.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let result = read_local(Path::new(&path));
            drop(slot);
            let _ = tx.send(result);
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(16)).ok().flatten()
}

fn read_local(path: &Path) -> Option<Metadata> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let drive = path.as_os_str().as_encoded_bytes()[0];
        let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
        // DRIVE_FIXED only. The drive letter has already passed drive_path().
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
            return None;
        }
    }
    let ancestors = path.ancestors().skip(1).take(65).collect::<Vec<_>>();
    if ancestors.len() > 64 {
        return None;
    }
    for ancestor in ancestors.into_iter().rev() {
        let info = ancestor.symlink_metadata().ok()?;
        if !info.is_dir() || matches!(attribute("sel.reparse", &info), Some(Value::Bool(true))) {
            return None;
        }
    }
    path.symlink_metadata().ok()
}

#[test]
fn reject_devices_streams_and_relative_paths_before_spawning() {
    assert!(drive_path(r"C:\中文\company.txt"));
    assert!(drive_path("d:/com20/file.md"));
    for path in [
        r"\\host\dir",
        r"\\?\C:\a",
        r"\\.\PhysicalDrive0",
        r"C:\aux.doc",
        r"D:\NUL",
        r"C:\x\lpt².log",
        r"E:\com2 .txt",
        r"F:\file:stream",
        r"D:\..\a",
        "C:relative",
        "C:/x\0y",
        "C:/path./x",
    ] {
        assert!(!drive_path(path), "{path}");
    }
}
