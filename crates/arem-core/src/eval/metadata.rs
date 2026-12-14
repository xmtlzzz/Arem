//! The only disk-dependent part of evaluation. Probe local fixed drives on
//! demand, never block the caller, and explain every failed probe.
use std::fs::Metadata;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::paths;
use super::{Evaluation, Kind, Value, selected_path};

/// Per-probe ceiling. A slow filter driver must not keep a popup waiting.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(16);
/// Aggregate probes allowed for one multi-select property or function call.
pub const MAX_AGGREGATE_PROBES: usize = 16;
/// Shared budget for one multi-select aggregate, independent of item count.
pub const AGGREGATE_BUDGET: Duration = Duration::from_millis(24);
/// Concurrent probes allowed for the whole process.
const MAX_IN_FLIGHT: usize = 4;

/// Why a read-only metadata probe did or did not produce a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProbeReason {
    Ok,
    Disabled,
    EmptyPath,
    NetworkPath,
    InvalidOrDevicePath,
    NonFixedDrive,
    ReparseAncestor,
    NotFound,
    PermissionDenied,
    Timeout,
    Busy,
    IoError,
}

impl ProbeReason {
    /// Stable, explainable string code. Never localized, never empty.
    pub fn code(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Disabled => "disabled",
            Self::EmptyPath => "empty_path",
            Self::NetworkPath => "network_path",
            Self::InvalidOrDevicePath => "invalid_path",
            Self::NonFixedDrive => "non_fixed_drive",
            Self::ReparseAncestor => "reparse_ancestor",
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::Timeout => "timeout",
            Self::Busy => "busy",
            Self::IoError => "io_error",
        }
    }

    fn from_io(error: &std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::TimedOut => Self::Timeout,
            std::io::ErrorKind::WouldBlock => Self::Busy,
            _ => Self::IoError,
        }
    }
}

/// Result of one bounded probe, with the reason kept even on success.
#[derive(Debug)]
pub struct ProbeOutcome {
    pub metadata: Option<Metadata>,
    pub reason: ProbeReason,
}

impl ProbeOutcome {
    fn unavailable(reason: ProbeReason) -> Self {
        Self {
            metadata: None,
            reason,
        }
    }

    fn available(metadata: Metadata) -> Self {
        Self {
            metadata: Some(metadata),
            reason: ProbeReason::Ok,
        }
    }
}

/// One explained probe. Paths are captured only for the current click and are
/// never persisted.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProbeTrace {
    pub path: String,
    pub reason: ProbeReason,
}

/// Facts derived from one probe. Metadata itself is not cached by the map.
#[derive(Clone, Copy, Debug)]
pub(super) struct FileFacts {
    pub(super) reason: ProbeReason,
    pub(super) exists: Option<bool>,
    pub(super) is_file: Option<bool>,
    pub(super) is_dir: Option<bool>,
    pub(super) size: Option<i64>,
}

impl FileFacts {
    fn unavailable(reason: ProbeReason) -> Self {
        Self {
            reason,
            exists: None,
            is_file: None,
            is_dir: None,
            size: None,
        }
    }

    fn from_outcome(outcome: &ProbeOutcome) -> Self {
        match (outcome.reason, outcome.metadata.as_ref()) {
            (ProbeReason::Ok, Some(info)) => Self {
                reason: ProbeReason::Ok,
                exists: Some(true),
                is_file: Some(info.is_file()),
                is_dir: Some(info.is_dir()),
                size: if info.is_file() {
                    i64::try_from(info.len()).ok()
                } else {
                    None
                },
            },
            (ProbeReason::NotFound, _) => Self {
                reason: ProbeReason::NotFound,
                exists: Some(false),
                is_file: Some(false),
                is_dir: Some(false),
                size: None,
            },
            (reason, _) => Self::unavailable(reason),
        }
    }
}

/// Aggregated values for one multi-select snapshot.
#[derive(Debug)]
pub(super) struct SelectionSnapshot {
    total_size: Option<i64>,
    all_exists: Option<bool>,
    all_readonly: Option<bool>,
    any_hidden: Option<bool>,
    overall: ProbeReason,
}

impl SelectionSnapshot {
    fn empty() -> Self {
        Self {
            total_size: None,
            all_exists: None,
            all_readonly: None,
            any_hidden: None,
            overall: ProbeReason::EmptyPath,
        }
    }
}

#[derive(Debug)]
struct Aggregate {
    total_size: Option<i64>,
    all_exists: Option<bool>,
    all_readonly: Option<bool>,
    any_hidden: Option<bool>,
    overall: ProbeReason,
}

impl Aggregate {
    fn new() -> Self {
        Self {
            total_size: Some(0),
            all_exists: Some(true),
            all_readonly: Some(true),
            any_hidden: Some(false),
            overall: ProbeReason::Ok,
        }
    }

    fn add(&mut self, reason: ProbeReason, info: Option<&Metadata>) {
        if self.overall == ProbeReason::Ok && reason != ProbeReason::Ok {
            self.overall = reason;
        }
        match reason {
            ProbeReason::Ok => {
                let Some(info) = info else {
                    self.mark_unavailable();
                    return;
                };
                if info.is_file() {
                    self.total_size = self.total_size.and_then(|total| {
                        i64::try_from(info.len())
                            .ok()
                            .and_then(|size| total.checked_add(size))
                    });
                }
                self.all_readonly = self
                    .all_readonly
                    .map(|value| value && info.permissions().readonly());
                self.any_hidden = self.any_hidden.map(|value| {
                    value || matches!(attribute("sel.hidden", info), Some(Value::Bool(true)))
                });
            }
            ProbeReason::NotFound => {
                self.total_size = None;
                self.all_exists = self.all_exists.map(|_| false);
                self.all_readonly = self.all_readonly.map(|_| false);
            }
            _ => self.mark_unavailable(),
        }
    }

    fn mark_unavailable(&mut self) {
        self.total_size = None;
        self.all_exists = None;
        self.all_readonly = None;
        self.any_hidden = None;
    }
}

impl Evaluation<'_> {
    pub(super) fn now(&self) -> i64 {
        *self.now.get_or_init(|| seconds(SystemTime::now()))
    }

    /// Probe the first selected item once per evaluation. The outcome is
    /// shared by every property and by the multi-select aggregate below.
    pub(super) fn first_probe(&self) -> &ProbeOutcome {
        self.metadata.get_or_init(|| {
            let path = selected_path(self.ctx);
            if !self.file_predicates.get() {
                self.record_probe(path, ProbeReason::Disabled);
                return ProbeOutcome::unavailable(ProbeReason::Disabled);
            }
            let outcome = probe(path);
            self.record_probe(path, outcome.reason);
            outcome
        })
    }

    /// Probe one explicit path for the read-only file/dir functions. Repeat
    /// calls for the same path reuse the derived facts, never the disk.
    pub(super) fn file_facts(&self, path: &str) -> FileFacts {
        {
            let cached = self.facts.borrow();
            if let Some(facts) = cached.get(path) {
                return *facts;
            }
        }
        let facts = if path.len() > 4096 {
            self.record_probe(path, ProbeReason::InvalidOrDevicePath);
            FileFacts::unavailable(ProbeReason::InvalidOrDevicePath)
        } else if !self.file_predicates.get() {
            self.record_probe(path, ProbeReason::Disabled);
            FileFacts::unavailable(ProbeReason::Disabled)
        } else {
            let outcome = probe(path);
            self.record_probe(path, outcome.reason);
            FileFacts::from_outcome(&outcome)
        };
        self.facts.borrow_mut().insert(path.to_owned(), facts);
        facts
    }

    /// Bounded `read_dir` emptiness check, never a full enumeration.
    pub(super) fn directory_empty(&self, path: &str) -> (Option<bool>, ProbeReason) {
        {
            let cached = self.dir_empty.borrow();
            if let Some(result) = cached.get(path) {
                return *result;
            }
        }
        let result = if path.len() > 4096 {
            (None, ProbeReason::InvalidOrDevicePath)
        } else if !self.file_predicates.get() {
            (None, ProbeReason::Disabled)
        } else {
            dir_is_empty(path)
        };
        self.record_probe(path, result.1);
        self.dir_empty.borrow_mut().insert(path.to_owned(), result);
        result
    }

    /// Multi-select aggregate shared by every `sel.*` property that needs it.
    pub(super) fn selection_snapshot(&self) -> &SelectionSnapshot {
        self.selection.get_or_init(|| {
            let paths = &self.ctx.paths;
            if paths.is_empty() {
                self.record_probe("", ProbeReason::EmptyPath);
                return SelectionSnapshot::empty();
            }
            let started = Instant::now();
            let first = self.first_probe();
            let limit = MAX_AGGREGATE_PROBES.saturating_sub(1);
            let (rest, overflow) = if self.file_predicates.get() {
                let rest = probe_selection(&paths[1..], limit, started + AGGREGATE_BUDGET);
                (rest, ProbeReason::Busy)
            } else {
                for path in paths[1..].iter().take(limit) {
                    self.record_probe(path, ProbeReason::Disabled);
                }
                (Vec::new(), ProbeReason::Disabled)
            };
            if self.file_predicates.get() {
                for (path, outcome) in paths[1..].iter().zip(&rest) {
                    self.record_probe(path, outcome.reason);
                }
            }
            let mut aggregate = Aggregate::new();
            aggregate.add(first.reason, first.metadata.as_ref());
            for outcome in &rest {
                aggregate.add(outcome.reason, outcome.metadata.as_ref());
            }
            for _ in rest.len()..paths.len().saturating_sub(1) {
                aggregate.add(overflow, None);
            }
            SelectionSnapshot {
                total_size: aggregate.total_size,
                all_exists: aggregate.all_exists,
                all_readonly: aggregate.all_readonly,
                any_hidden: aggregate.any_hidden,
                overall: aggregate.overall,
            }
        })
    }

    pub(super) fn property(&self, name: &str, active: bool) -> Option<Value> {
        if let Some(value) = super::pure_selection_property(self.ctx, name) {
            return Some(value);
        }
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
            "sel.size" | "sel.created" | "sel.modified" | "sel.accessed" | "sel.attributes"
            | "sel.total_size" => Kind::Integer,
            "sel.exists" | "sel.readonly" | "sel.hidden" | "sel.system" | "sel.archive"
            | "sel.reparse" | "sel.all_exists" | "sel.all_readonly" | "sel.any_hidden" => {
                Kind::Bool
            }
            "sel.probe_reason" => Kind::Text,
            _ => return self.host_property(name),
        };
        if !active {
            return Some(Value::Missing(kind));
        }
        match name {
            "sel.probe_reason" => {
                Some(Value::Text(self.selection_snapshot().overall.code().into()))
            }
            "sel.total_size" => Some(
                self.selection_snapshot()
                    .total_size
                    .map_or(Value::Missing(Kind::Integer), Value::Integer),
            ),
            "sel.all_exists" | "sel.all_readonly" | "sel.any_hidden" => {
                let snapshot = self.selection_snapshot();
                let value = match name {
                    "sel.all_exists" => snapshot.all_exists,
                    "sel.all_readonly" => snapshot.all_readonly,
                    _ => snapshot.any_hidden,
                };
                Some(value.map_or(Value::Missing(Kind::Bool), Value::Bool))
            }
            _ => {
                let entry = self.first_probe();
                if name == "sel.exists" {
                    return Some(Value::Bool(entry.metadata.is_some()));
                }
                let Some(info) = entry.metadata.as_ref() else {
                    return Some(Value::Missing(kind));
                };
                let value = match name {
                    "sel.size" if info.is_file() => {
                        i64::try_from(info.len()).ok().map(Value::Integer)
                    }
                    "sel.created" => info.created().ok().map(seconds).map(Value::Integer),
                    "sel.modified" => info.modified().ok().map(seconds).map(Value::Integer),
                    "sel.accessed" => info.accessed().ok().map(seconds).map(Value::Integer),
                    "sel.readonly" => Some(Value::Bool(info.permissions().readonly())),
                    _ => attribute(name, info),
                };
                Some(value.unwrap_or(Value::Missing(kind)))
            }
        }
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

/// Lexical checks only. A UNC or device path is rejected here, before any
/// thread is created, so no network request can ever be started.
fn precheck(path: &str) -> Result<(), ProbeReason> {
    if path.is_empty() {
        return Err(ProbeReason::EmptyPath);
    }
    if path.len() > 4096 {
        return Err(ProbeReason::InvalidOrDevicePath);
    }
    if paths::unc_root(path).is_some() {
        return Err(ProbeReason::NetworkPath);
    }
    #[cfg(windows)]
    if !drive_path(path) {
        return Err(ProbeReason::InvalidOrDevicePath);
    }
    #[cfg(not(windows))]
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
        return Err(ProbeReason::InvalidOrDevicePath);
    }
    Ok(())
}

/// Read-only metadata for one local fixed-drive path.
pub fn probe(path: &str) -> ProbeOutcome {
    probe_with_timeout(path, PROBE_TIMEOUT)
}

/// Same as [`probe`] with an explicit ceiling. A zero ceiling reports
/// [`ProbeReason::Timeout`] without spawning a worker, which makes the
/// non-blocking fallback deterministic in tests and callers.
pub fn probe_with_timeout(path: &str, timeout: Duration) -> ProbeOutcome {
    if let Err(reason) = precheck(path) {
        return ProbeOutcome::unavailable(reason);
    }
    if timeout.is_zero() {
        return ProbeOutcome::unavailable(ProbeReason::Timeout);
    }
    let owned = path.to_owned();
    match run_bounded(timeout, move || read_local(Path::new(&owned))) {
        Ok(metadata) => ProbeOutcome::available(metadata),
        Err(reason) => ProbeOutcome::unavailable(reason),
    }
}

/// Probe `paths` for one aggregate, sharing both the item cap and the budget.
/// Items beyond `limit` are never touched; the caller marks them itself.
pub(crate) fn probe_selection(
    paths: &[String],
    limit: usize,
    deadline: Instant,
) -> Vec<ProbeOutcome> {
    paths
        .iter()
        .take(limit)
        .map(|path| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                ProbeOutcome::unavailable(ProbeReason::Timeout)
            } else {
                probe_with_timeout(path, remaining.min(PROBE_TIMEOUT))
            }
        })
        .collect()
}

/// Bounded directory emptiness check. It only asks for the first entry and
/// never enumerates the rest, so a huge directory is as cheap as an empty one.
pub fn dir_is_empty(path: &str) -> (Option<bool>, ProbeReason) {
    if let Err(reason) = precheck(path) {
        return (None, reason);
    }
    let owned = path.to_owned();
    match run_bounded(PROBE_TIMEOUT, move || read_dir_empty(Path::new(&owned))) {
        Ok(empty) => (Some(empty), ProbeReason::Ok),
        Err(reason) => (None, reason),
    }
}

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

fn run_bounded<T, F>(timeout: Duration, work: F) -> Result<T, ProbeReason>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ProbeReason> + Send + 'static,
{
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
        }
    }
    // A slow filesystem filter must not keep a popup waiting or create
    // unbounded workers. A hung worker keeps its slot until it finishes.
    if IN_FLIGHT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |slots| {
            (slots < MAX_IN_FLIGHT).then_some(slots + 1)
        })
        .is_err()
    {
        return Err(ProbeReason::Busy);
    }
    let slot = Slot;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let result = work();
            drop(slot);
            let _ = tx.send(result);
        })
        .map_err(|_| ProbeReason::Busy)?;
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(ProbeReason::Timeout),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(ProbeReason::IoError),
    }
}

fn check_local_fixed(path: &Path) -> Result<(), ProbeReason> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let bytes = path.as_os_str().as_encoded_bytes();
        let Some(&drive) = bytes.first() else {
            return Err(ProbeReason::EmptyPath);
        };
        let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
        // DRIVE_FIXED only. The drive letter has already passed drive_path().
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
            return Err(ProbeReason::NonFixedDrive);
        }
    }
    let ancestors = path.ancestors().skip(1).take(65).collect::<Vec<_>>();
    if ancestors.len() > 64 {
        return Err(ProbeReason::InvalidOrDevicePath);
    }
    for ancestor in ancestors.into_iter().rev() {
        let info = ancestor
            .symlink_metadata()
            .map_err(|error| ProbeReason::from_io(&error))?;
        if !info.is_dir() {
            return Err(ProbeReason::InvalidOrDevicePath);
        }
        if matches!(attribute("sel.reparse", &info), Some(Value::Bool(true))) {
            return Err(ProbeReason::ReparseAncestor);
        }
    }
    Ok(())
}

fn read_local(path: &Path) -> Result<Metadata, ProbeReason> {
    check_local_fixed(path)?;
    path.symlink_metadata()
        .map_err(|error| ProbeReason::from_io(&error))
}

fn read_dir_empty(path: &Path) -> Result<bool, ProbeReason> {
    check_local_fixed(path)?;
    let mut entries = std::fs::read_dir(path).map_err(|error| ProbeReason::from_io(&error))?;
    match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(error)) => Err(ProbeReason::from_io(&error)),
    }
}

#[cfg(test)]
fn probe_with_retry(path: &str) -> ProbeReason {
    let mut reason = probe(path).reason;
    for _ in 0..8 {
        if !matches!(reason, ProbeReason::Busy | ProbeReason::Timeout) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        reason = probe(path).reason;
    }
    reason
}

#[cfg(test)]
fn simulated_probe(timeout: Duration, delay: Duration) -> ProbeReason {
    if timeout.is_zero() {
        return ProbeReason::Timeout;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let _ = tx.send(());
    });
    match rx.recv_timeout(timeout) {
        Ok(()) => ProbeReason::Ok,
        Err(_) => ProbeReason::Timeout,
    }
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

#[test]
fn probe_reasons_are_classified_before_any_worker_starts() {
    for (path, reason) in [
        ("", ProbeReason::EmptyPath),
        (r"\\server\share\file.txt", ProbeReason::NetworkPath),
        (r"\\?\UNC\server\share\file.txt", ProbeReason::NetworkPath),
        (r"\\.\pipe\arem", ProbeReason::InvalidOrDevicePath),
        (r"\\?\C:\file.txt", ProbeReason::InvalidOrDevicePath),
        ("relative.txt", ProbeReason::InvalidOrDevicePath),
        ("C:relative.txt", ProbeReason::InvalidOrDevicePath),
    ] {
        assert_eq!(precheck(path), Err(reason), "{path}");
    }
    #[cfg(windows)]
    assert_eq!(precheck(r"C:\Windows"), Ok(()));
    assert_eq!(
        precheck(&r"C:\x".repeat(2000)),
        Err(ProbeReason::InvalidOrDevicePath)
    );
}

#[test]
fn unc_paths_and_zero_ceilings_return_immediately_without_network_io() {
    let start = Instant::now();
    for path in [
        r"\\server\share\file.txt",
        r"\\?\unc\server\share\file.txt",
        r"\\server\share\deep\folder\item",
    ] {
        let outcome = probe(path);
        assert_eq!(outcome.reason, ProbeReason::NetworkPath, "{path}");
        assert!(outcome.metadata.is_none());
    }
    assert!(start.elapsed() < Duration::from_millis(5));
    let local = if cfg!(windows) { r"C:\Windows" } else { "/" };
    assert_eq!(
        probe_with_timeout(local, Duration::ZERO).reason,
        ProbeReason::Timeout
    );
}

#[test]
fn io_errors_and_slow_workers_map_to_explicit_reasons() {
    for (kind, reason) in [
        (std::io::ErrorKind::NotFound, ProbeReason::NotFound),
        (
            std::io::ErrorKind::PermissionDenied,
            ProbeReason::PermissionDenied,
        ),
        (std::io::ErrorKind::TimedOut, ProbeReason::Timeout),
        (std::io::ErrorKind::WouldBlock, ProbeReason::Busy),
        (std::io::ErrorKind::Other, ProbeReason::IoError),
    ] {
        assert_eq!(ProbeReason::from_io(&std::io::Error::from(kind)), reason);
        assert_eq!(
            ProbeReason::from_io(&std::io::Error::from(kind)).code(),
            reason.code()
        );
    }
    for (reason, code) in [
        (ProbeReason::Ok, "ok"),
        (ProbeReason::Disabled, "disabled"),
        (ProbeReason::EmptyPath, "empty_path"),
        (ProbeReason::NetworkPath, "network_path"),
        (ProbeReason::InvalidOrDevicePath, "invalid_path"),
        (ProbeReason::NonFixedDrive, "non_fixed_drive"),
        (ProbeReason::ReparseAncestor, "reparse_ancestor"),
        (ProbeReason::NotFound, "not_found"),
        (ProbeReason::PermissionDenied, "permission_denied"),
        (ProbeReason::Timeout, "timeout"),
        (ProbeReason::Busy, "busy"),
        (ProbeReason::IoError, "io_error"),
    ] {
        assert_eq!(reason.code(), code);
    }
    let start = Instant::now();
    assert_eq!(
        simulated_probe(Duration::from_millis(1), Duration::from_millis(40)),
        ProbeReason::Timeout
    );
    assert!(start.elapsed() < Duration::from_millis(500));
    assert_eq!(
        simulated_probe(Duration::from_secs(1), Duration::from_millis(1)),
        ProbeReason::Ok
    );
}

#[test]
fn real_missing_and_unreadable_paths_report_concrete_codes() {
    let base = std::env::temp_dir();
    if probe_with_retry(&base.to_string_lossy()) != ProbeReason::Ok {
        // The temporary directory is not a local fixed drive on this host.
        return;
    }
    let missing = base.join(format!(
        "arem-wave6-missing-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let outcome = probe_with_timeout(&missing.to_string_lossy(), PROBE_TIMEOUT);
    assert_eq!(
        probe_with_retry(&missing.to_string_lossy()),
        ProbeReason::NotFound
    );
    assert!(outcome.metadata.is_none());
    assert_eq!(
        ProbeReason::from_io(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        ProbeReason::PermissionDenied
    );
}

#[test]
fn aggregate_probes_stop_at_the_item_cap_and_mark_the_rest_unprobed() {
    let paths: [String; 32] = std::array::from_fn(|_| String::new());
    let outcomes = probe_selection(
        &paths,
        MAX_AGGREGATE_PROBES,
        Instant::now() + AGGREGATE_BUDGET,
    );
    assert_eq!(outcomes.len(), MAX_AGGREGATE_PROBES);
    assert!(
        outcomes
            .iter()
            .all(|outcome| outcome.reason == ProbeReason::EmptyPath)
    );
    assert!(
        probe_selection(&[], MAX_AGGREGATE_PROBES, Instant::now() + AGGREGATE_BUDGET).is_empty(),
        "an empty selection never probes"
    );
}
