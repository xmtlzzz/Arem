//! One framed request and response per connection on a local, byte-mode named pipe.

use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use arem_core::{
    IpcRequest, IpcResponse, NativeMenuItem, ipc::SubmenuReply, read_frame, write_frame,
};

pub type BranchLoader<'a> = dyn FnMut(usize) -> Vec<NativeMenuItem> + 'a;
type Handler = dyn Fn(IpcRequest, &mut BranchLoader<'_>) -> IpcResponse + Send + Sync;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND,
    ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    HLOCAL, LocalFree, SetLastError, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE,
    FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    NMPWAIT_NOWAIT, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    PeekNamedPipe, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, INFINITE, OpenEventW, OpenProcessToken,
    ResetEvent, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, MWMO_NONE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PeekMessageW, QS_MOUSEBUTTON,
    QS_SENDMESSAGE, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_NCLBUTTONDOWN, WM_NCMBUTTONDOWN,
    WM_NCRBUTTONDOWN, WM_RBUTTONDOWN,
};
use windows_core::{BOOL, Error, PCWSTR, PWSTR};

use crate::{WinError, raw_handle, take_handle, wide};

const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(5);
const BUFFER_BYTES: u32 = 64 * 1024;
// Two overlapping menus can wait for the UI and still leave room for a control request.
const INSTANCE_COUNT: u32 = 3;
const POPUP_WARM_HINT_NAME: PCWSTR =
    windows_core::w!("Local\\Arem.PopupWarmHint.v1.{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}");

windows_core::link!(
    "advapi32.dll" "system" fn ConvertSidToStringSidW(sid: *mut core::ffi::c_void, string_sid: *mut PWSTR) -> BOOL
);
windows_core::link!(
    "advapi32.dll" "system" fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: PCWSTR,
        string_sd_revision: u32,
        security_descriptor: *mut PSECURITY_DESCRIPTOR,
        security_descriptor_size: *mut u32,
    ) -> BOOL
);

const SDDL_REVISION_1: u32 = 1;

struct Stop {
    requested: AtomicBool,
    event: OwnedHandle,
}

pub struct PipeListener {
    name: Vec<u16>,
    first: OwnedHandle,
}

pub struct PipeServer {
    stop: Arc<Stop>,
    workers: Vec<JoinHandle<()>>,
    _popup_watchdog: OwnedHandle,
}

struct LocalString(PWSTR);

impl LocalString {
    fn text(&self) -> io::Result<String> {
        unsafe { self.0.to_string() }.map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }
}

impl Drop for LocalString {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0.0.cast()))) };
        }
    }
}

struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }
}

fn current_user_sid_string() -> io::Result<LocalString> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(win_io_error)?;
    let token = unsafe { take_handle(token) };

    let mut needed = 0;
    let _ = unsafe { GetTokenInformation(raw_handle(&token), TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return Err(io::Error::other(
            "GetTokenInformation returned no TokenUser size",
        ));
    }
    // usize words keep the buffer aligned for TOKEN_USER and its embedded SID.
    let mut buffer = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    let mut returned = 0;
    unsafe {
        GetTokenInformation(
            raw_handle(&token),
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut returned,
        )
    }
    .map_err(win_io_error)?;
    if (returned as usize) < size_of::<TOKEN_USER>() {
        return Err(io::Error::other(
            "GetTokenInformation returned a short TokenUser",
        ));
    }
    // SAFETY: the buffer is aligned and GetTokenInformation filled it with TOKEN_USER.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    if user.User.Sid.is_invalid() {
        return Err(io::Error::other("current process token has no user SID"));
    }
    let mut sid = PWSTR::null();
    if !unsafe { ConvertSidToStringSidW(user.User.Sid.0, &mut sid) }.as_bool() {
        return Err(last_io_error());
    }
    Ok(LocalString(sid))
}

fn current_user_security_descriptor() -> io::Result<SecurityDescriptor> {
    let sid = current_user_sid_string()?.text()?;
    let sddl = format!("D:P(A;;GA;;;{sid})");
    let mut wide_sddl: Vec<u16> = sddl.encode_utf16().collect();
    wide_sddl.push(0);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    if !unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide_sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    }
    .as_bool()
    {
        return Err(last_io_error());
    }
    if descriptor.is_invalid() {
        return Err(io::Error::other(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW returned null",
        ));
    }
    Ok(SecurityDescriptor(descriptor))
}

fn create_instance(name: &[u16], first: bool) -> io::Result<OwnedHandle> {
    let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let descriptor = current_user_security_descriptor()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0.0,
        bInheritHandle: BOOL(0),
    };
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            INSTANCE_COUNT,
            BUFFER_BYTES,
            BUFFER_BYTES,
            0,
            Some(&attributes as *const SECURITY_ATTRIBUTES),
        )
    };
    if handle.is_invalid() {
        // Capture GetLastError before dropping the descriptor calls LocalFree.
        let err = last_io_error();
        drop(descriptor);
        return Err(err);
    }
    drop(descriptor);
    Ok(unsafe { take_handle(handle) })
}

impl PipeListener {
    /// Accepts a bounded number of concurrent requests. A partial startup is
    /// rolled back by dropping the server and joining any workers already started.
    pub fn serve(
        self,
        handler: impl Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    ) -> Result<PipeServer, WinError> {
        self.serve_with_submenus(move |request, _| handler(request))
    }

    pub fn serve_with_submenus(
        self,
        handler: impl Fn(IpcRequest, &mut BranchLoader<'_>) -> IpcResponse + Send + Sync + 'static,
    ) -> Result<PipeServer, WinError> {
        let mut server = PipeServer {
            stop: Arc::new(Stop {
                requested: AtomicBool::new(false),
                event: manual_event()?,
            }),
            workers: Vec::new(),
            _popup_watchdog: named_event(&watchdog_name(std::process::id()))?,
        };
        // A popup may wait for a user's choice for minutes. Keep one worker
        // available for control traffic instead of queuing more popup waits.
        let menu_slots = [const { Mutex::new(()) }; (INSTANCE_COUNT - 1) as usize];
        let handler: Arc<Handler> = Arc::new(move |request, load: &mut BranchLoader<'_>| {
            let IpcRequest::ShowContextMenu { request_id, .. } = &request else {
                return handler(request, load);
            };
            let Some(_slot) = menu_slots.iter().find_map(|slot| slot.try_lock().ok()) else {
                return IpcResponse::FallbackNative {
                    request_id: *request_id,
                    reason: "Arem is busy showing other menus".into(),
                };
            };
            handler(request, load)
        });
        let mut pipes = vec![self.first];
        for _ in 1..INSTANCE_COUNT {
            pipes.push(create_instance(&self.name, false)?);
        }
        for pipe in pipes {
            let mut stream = PipeStream::new(pipe)?;
            let stop = server.stop.clone();
            let handler = handler.clone();
            server.workers.push(
                thread::Builder::new()
                    .name("arem-pipe".into())
                    .spawn(move || serve(&mut stream, &stop, &*handler))?,
            );
        }
        Ok(server)
    }
}

impl PipeServer {
    /// Atomically claims the first instance before UI startup. None means another
    /// server already owns the pipe, even if all its workers are busy.
    pub fn try_bind(pipe_name: &str) -> Result<Option<PipeListener>, WinError> {
        let name = wide(pipe_name)?;
        match create_instance(&name, true) {
            Ok(first) => Ok(Some(PipeListener { name, first })),
            Err(err) if is_code(&err, ERROR_PIPE_BUSY) => Ok(None),
            Err(err) if is_code(&err, ERROR_ACCESS_DENIED) => {
                // FIRST_PIPE_INSTANCE also reports access denied for an existing pipe.
                if unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), NMPWAIT_NOWAIT) }.as_bool()
                    || is_code(&last_io_error(), ERROR_SEM_TIMEOUT)
                {
                    Ok(None)
                } else {
                    Err(err.into())
                }
            }
            Err(err) => Err(err.into()),
        }
    }

    pub fn start(
        pipe_name: &str,
        handler: impl Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    ) -> Result<Self, WinError> {
        Self::try_bind(pipe_name)?
            .ok_or(WinError::Unavailable("Arem pipe is already in use"))?
            .serve(handler)
    }

    /// Cancels pending I/O on all instances and waits for active handlers to return.
    pub fn shutdown(&mut self) {
        self.stop.requested.store(true, Ordering::Release);
        let _ = unsafe { SetEvent(raw_handle(&self.stop.event)) };
        for thread in self.workers.drain(..) {
            if thread.join().is_err() {
                tracing::error!("Arem pipe handler panicked");
            }
        }
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve(stream: &mut PipeStream, stop: &Arc<Stop>, handler: &Handler) {
    stream.stop = Some(Arc::clone(stop));
    while !stop.requested.load(Ordering::Acquire) {
        stream.deadline = None;
        let pipe = raw_handle(&stream.pipe);
        match stream.transfer(|overlapped| unsafe { ConnectNamedPipe(pipe, Some(overlapped)) }) {
            Ok(_) => {}
            Err(err) if is_code(&err, ERROR_PIPE_CONNECTED) => {}
            Err(err) if is_code(&err, ERROR_NO_DATA) => {
                let _ = unsafe { DisconnectNamedPipe(pipe) };
                continue;
            }
            Err(err) => {
                if !stop.requested.load(Ordering::Acquire) {
                    tracing::warn!(error = %err, "Arem pipe accept failed");
                }
                break;
            }
        }
        if !stop.requested.load(Ordering::Acquire)
            && let Err(err) = serve_request(stream, stop, handler)
        {
            tracing::debug!(error = %err, "Arem pipe request ended");
        }
        let _ = unsafe { DisconnectNamedPipe(pipe) };
    }
}

fn serve_request(stream: &mut PipeStream, stop: &Stop, handler: &Handler) -> io::Result<()> {
    stream.deadline = Some(Instant::now() + SERVER_IO_TIMEOUT);
    let request = read_frame(&mut *stream)?;
    if stop.requested.load(Ordering::Acquire) {
        return Err(stopped());
    }
    // Keep the cancellation event alive until the handler opens its own handle.
    // If the client already left while its frame was being decoded, skip dispatch.
    let popup = if let IpcRequest::ShowContextMenu { request_id, .. } = &request {
        let popup = PopupCancellation::open(*request_id);
        unsafe { PeekNamedPipe(raw_handle(&stream.pipe), None, 0, None, None, None) }
            .map_err(win_io_error)?;
        popup
    } else {
        None
    };
    let session = match &request {
        IpcRequest::ShowContextMenu {
            request_id,
            context,
        } => Some((
            *request_id,
            context
                .native_items
                .iter()
                .map(|item| item.deferred && item.enabled)
                .collect::<Vec<_>>(),
        )),
        _ => None,
    };
    let mut session = session;
    let response = handler(request, &mut |index| {
        let Some((request_id, allowed)) = &mut session else {
            return Vec::new();
        };
        if !allowed.get_mut(index).is_some_and(std::mem::take) {
            return Vec::new();
        }
        stream.deadline = Some(Instant::now() + SERVER_IO_TIMEOUT);
        let result = write_frame(
            &mut *stream,
            &IpcResponse::Expand {
                request_id: *request_id,
                index,
            },
        )
        .and_then(|_| read_frame::<_, SubmenuReply>(&mut *stream));
        match result {
            Ok(reply) if reply.request_id == *request_id && reply.index == index => reply.items,
            _ => {
                allowed.fill(false);
                Vec::new()
            }
        }
    });
    drop(popup);
    if stop.requested.load(Ordering::Acquire) {
        return Err(stopped());
    }
    stream.deadline = Some(Instant::now() + SERVER_IO_TIMEOUT);
    write_frame(&mut *stream, &response)?;

    // A client closes its handle after reading the reply. Waiting for that close with
    // overlapped I/O bounds the time a peer can hold a pipe instance open.
    match stream.receive(&mut [0]) {
        // A zero-byte write can also produce a successful zero-byte read. Only a
        // disconnected pipe is safe to flush without blocking.
        Err(err) if disconnected(&err) => match stream.flush() {
            Err(err) if disconnected(&err) => Ok(()),
            result => result,
        },
        Err(err) => Err(err),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "one request per pipe connection",
        )),
    }
}

pub struct PipeClient;

impl PipeClient {
    /// Applies a single timeout to connecting, sending the request, and reading the response.
    pub fn request(
        pipe_name: &str,
        req: &IpcRequest,
        timeout_ms: u32,
    ) -> Result<IpcResponse, WinError> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        Self::request_with_deadlines(pipe_name, req, deadline, Some(deadline), None, None)
    }

    /// Connects within `connect_timeout_ms` (fast fail when daemon is absent),
    /// then waits up to `response_timeout_ms` (`None` = wait until daemon replies or disconnects).
    pub fn request_with_timeouts(
        pipe_name: &str,
        req: &IpcRequest,
        connect_timeout_ms: u32,
        response_timeout_ms: Option<u32>,
    ) -> Result<IpcResponse, WinError> {
        let connect_deadline =
            Instant::now() + Duration::from_millis(u64::from(connect_timeout_ms));
        let response_deadline =
            response_timeout_ms.map(|ms| Instant::now() + Duration::from_millis(u64::from(ms)));
        Self::request_with_deadlines(
            pipe_name,
            req,
            connect_deadline,
            response_deadline,
            None,
            None,
        )
    }

    /// Bounds the time from connection to the first visible popup. Older servers
    /// cannot acknowledge display, so retain their normal response deadline.
    pub fn request_popup(
        pipe_name: &str,
        req: &IpcRequest,
        connect_timeout_ms: u32,
        first_show_timeout_ms: u32,
        response_timeout_ms: u32,
    ) -> Result<IpcResponse, WinError> {
        Self::request_popup_with_submenus(
            pipe_name,
            req,
            connect_timeout_ms,
            first_show_timeout_ms,
            response_timeout_ms,
            None,
        )
    }

    pub fn request_popup_with_submenus(
        pipe_name: &str,
        req: &IpcRequest,
        connect_timeout_ms: u32,
        first_show_timeout_ms: u32,
        response_timeout_ms: u32,
        load: Option<&mut BranchLoader<'_>>,
    ) -> Result<IpcResponse, WinError> {
        if !matches!(req, IpcRequest::ShowContextMenu { .. }) {
            return Err(WinError::InvalidInput("expected a popup request"));
        }
        let now = Instant::now();
        Self::request_with_deadlines(
            pipe_name,
            req,
            now + Duration::from_millis(connect_timeout_ms.into()),
            Some(now + Duration::from_millis(response_timeout_ms.into())),
            Some(Duration::from_millis(first_show_timeout_ms.into())),
            load,
        )
    }

    fn request_with_deadlines(
        pipe_name: &str,
        req: &IpcRequest,
        connect_deadline: Instant,
        response_deadline: Option<Instant>,
        first_show_timeout: Option<Duration>,
        mut load: Option<&mut BranchLoader<'_>>,
    ) -> Result<IpcResponse, WinError> {
        let name = wide(pipe_name)?;
        let connect_deadline =
            response_deadline.map_or(connect_deadline, |d| d.min(connect_deadline));
        let pipe = loop {
            let wait_ms = remaining_ms(connect_deadline).max(NMPWAIT_NOWAIT);
            let available = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), wait_ms) };
            let attempt = if available.as_bool() {
                open_pipe(&name)
            } else {
                Err(last_io_error())
            };
            match attempt {
                Ok(pipe) => break pipe,
                Err(err) if is_code(&err, ERROR_SEM_TIMEOUT) => return Err(timed_out().into()),
                Err(err)
                    if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY]
                        .into_iter()
                        .any(|code| is_code(&err, code)) =>
                {
                    let left = connect_deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(timed_out().into());
                    }
                    thread::sleep(left.min(Duration::from_millis(5)));
                }
                Err(err) => return Err(err.into()),
            }
        };
        let mut stream = PipeStream::new(pipe)?;
        if let IpcRequest::ShowContextMenu { request_id, .. } = req {
            stream.popup_wait = Some(PopupWait::new(
                raw_handle(&stream.pipe),
                *request_id,
                first_show_timeout,
            )?);
        }
        let write_limit = Instant::now() + SERVER_IO_TIMEOUT;
        stream.deadline = Some(response_deadline.map_or(write_limit, |d| d.min(write_limit)));
        let result = write_frame(&mut stream, req).and_then(|()| {
            stream.deadline = response_deadline;
            let mut seen = std::collections::HashSet::new();
            loop {
                let response = read_frame(&mut stream)?;
                let IpcResponse::Expand { request_id, index } = response else { return Ok(response); };
                let Some(loader) = load.as_mut() else { return Err(io::ErrorKind::InvalidData.into()); };
                if !matches!(req, IpcRequest::ShowContextMenu { request_id: id, context }
                    if *id == request_id && context.native_items.get(index).is_some_and(|item| item.enabled && item.deferred))
                    || !seen.insert(index)
                    || !stream.popup_wait.as_ref().is_some_and(PopupWait::was_shown)
                { return Err(io::ErrorKind::InvalidData.into()); }
                let items = loader(index);
                write_frame(&mut stream, &SubmenuReply {request_id, index, items})?;
            }
        });
        if first_show_timeout.is_some()
            && matches!(result, Err(_) | Ok(IpcResponse::FallbackNative { .. }))
            && let Some(wait) = &stream.popup_wait
            && let IpcRequest::ShowContextMenu { request_id, .. } = req
        {
            let clicked = wait.cancel.as_ref().is_some_and(signalled);
            if result.is_err()
                && let Some(cancel) = &wait.cancel
            {
                let _ = unsafe { SetEvent(raw_handle(cancel)) };
            }
            // A failure before display falls back to Explorer. Once the user
            // saw or dismissed the menu, a second menu would be surprising.
            if clicked || wait.was_shown() {
                return Ok(IpcResponse::Dismissed {
                    request_id: *request_id,
                });
            }
        }
        Ok(result?)
    }
}

fn open_pipe(name: &[u16]) -> io::Result<OwnedHandle> {
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    }
    .map_err(win_io_error)?;
    Ok(unsafe { take_handle(handle) })
}

fn manual_event() -> windows_core::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
    Ok(unsafe { take_handle(handle) })
}

fn named_event(name: &[u16]) -> windows_core::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) }?;
    Ok(unsafe { take_handle(handle) })
}

fn open_event(name: &[u16]) -> Option<OwnedHandle> {
    let handle =
        unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) }.ok()?;
    Some(unsafe { take_handle(handle) })
}

fn signalled(event: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(raw_handle(event), 0) == WAIT_OBJECT_0 }
}

pub struct PopupWarmHint(OwnedHandle);

impl PopupWarmHint {
    pub fn listen() -> Option<Self> {
        listen_pcwstr(POPUP_WARM_HINT_NAME)
    }

    pub fn signal() {
        signal_pcwstr(POPUP_WARM_HINT_NAME);
    }

    pub fn wait(&self, timeout_ms: u32) -> bool {
        match unsafe { WaitForSingleObject(raw_handle(&self.0), timeout_ms) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            _ => {
                thread::sleep(Duration::from_millis(u64::from(timeout_ms.min(100))));
                false
            }
        }
    }

    #[cfg(test)]
    fn listen_named(name: &[u16]) -> Option<Self> {
        debug_assert_eq!(name.last(), Some(&0));
        listen_pcwstr(PCWSTR(name.as_ptr()))
    }
}

fn listen_pcwstr(name: PCWSTR) -> Option<PopupWarmHint> {
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let handle = unsafe { CreateEventW(None, true, false, name) }.ok()?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        drop(unsafe { take_handle(handle) });
        return None;
    }
    Some(PopupWarmHint(unsafe { take_handle(handle) }))
}

fn signal_pcwstr(name: PCWSTR) {
    let Ok(handle) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, name) }) else {
        return;
    };
    let event = unsafe { take_handle(handle) };
    let _ = unsafe { SetEvent(raw_handle(&event)) };
}

#[cfg(test)]
fn signal_named(name: &[u16]) {
    debug_assert_eq!(name.last(), Some(&0));
    signal_pcwstr(PCWSTR(name.as_ptr()));
}

fn watchdog_name(server: u32) -> Vec<u16> {
    format!(r"Local\Arem.PopupWatchdogV1.{server}")
        .encode_utf16()
        .chain([0])
        .collect()
}

fn shown_event_name(server: u32, request: u64) -> Vec<u16> {
    format!(r"Local\Arem.PopupShown.{server}.{request}")
        .encode_utf16()
        .chain([0])
        .collect()
}

// One request per connection. A separate, session-local event lets Explorer
// cancel a menu while the normal response read is still pending. Older peers
// without the event can continue to use the same pipe frames.
fn cancel_event_name(server: u32, request: u64) -> Vec<u16> {
    format!(r"Local\Arem.PopupCancel.{server}.{request}")
        .encode_utf16()
        .chain([0])
        .collect()
}

pub struct PopupCancellation {
    cancel: OwnedHandle,
    shown: Option<OwnedHandle>,
}

impl PopupCancellation {
    pub fn open(request: u64) -> Option<Self> {
        let server = std::process::id();
        let cancel = open_event(&cancel_event_name(server, request))?;
        let name = shown_event_name(server, request);
        let shown = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) }
            .ok()
            .map(|handle| unsafe { take_handle(handle) });
        Some(Self { cancel, shown })
    }

    pub fn is_cancelled(&self) -> bool {
        signalled(&self.cancel)
    }

    /// Called after native placement succeeds. False means the caller must
    /// immediately hide the popup because its client has already given up.
    pub fn mark_shown(&self) -> bool {
        if self.is_cancelled() {
            return false;
        }
        if let Some(shown) = &self.shown
            && unsafe { SetEvent(raw_handle(shown)) }.is_err()
        {
            return false;
        }
        !self.is_cancelled()
    }
}

struct PopupWait {
    cancel: Option<OwnedHandle>,
    first_show: Option<(OwnedHandle, Instant)>,
}

impl PopupWait {
    fn new(
        pipe: HANDLE,
        request: u64,
        first_show_timeout: Option<Duration>,
    ) -> windows_core::Result<Self> {
        let mut server = 0;
        if unsafe { GetNamedPipeServerProcessId(pipe, &mut server) }.is_err() {
            return Ok(Self {
                cancel: None,
                first_show: None,
            });
        }
        Self::for_server(server, request, first_show_timeout)
    }

    fn for_server(
        server: u32,
        request: u64,
        first_show_timeout: Option<Duration>,
    ) -> windows_core::Result<Self> {
        let cancel = named_event(&cancel_event_name(server, request));
        if let Some(timeout) = first_show_timeout
            && open_event(&watchdog_name(server)).is_some()
        {
            return Ok(Self {
                cancel: Some(cancel?),
                first_show: Some((
                    named_event(&shown_event_name(server, request))?,
                    Instant::now() + timeout,
                )),
            });
        }
        Ok(Self {
            cancel: cancel.ok(),
            first_show: None,
        })
    }

    fn was_shown(&self) -> bool {
        self.first_show
            .as_ref()
            .is_some_and(|(event, _)| signalled(event))
    }

    fn timeout(&self, timeout: u32) -> u32 {
        if let Some((event, deadline)) = &self.first_show
            && !signalled(event)
        {
            return timeout.min(remaining_ms(*deadline));
        }
        timeout
    }

    fn service_messages(&self) {
        // Only this thread's window messages are visible here. The popup and
        // its submenus belong to a different process. A queued button down
        // on the waiting Explorer thread therefore counts as an outside click.
        let mut msg = MSG::default();
        unsafe {
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            if let Some(cancel) = &self.cancel {
                for id in [
                    WM_LBUTTONDOWN,
                    WM_RBUTTONDOWN,
                    WM_MBUTTONDOWN,
                    WM_NCLBUTTONDOWN,
                    WM_NCRBUTTONDOWN,
                    WM_NCMBUTTONDOWN,
                ] {
                    if PeekMessageW(&mut msg, None, id, id, PM_NOREMOVE).as_bool()
                        && msg.message == id
                    {
                        let _ = SetEvent(raw_handle(cancel));
                        break;
                    }
                }
            }
        }
    }
}

struct PipeStream {
    pipe: OwnedHandle,
    event: OwnedHandle,
    stop: Option<Arc<Stop>>,
    deadline: Option<Instant>,
    popup_wait: Option<PopupWait>,
}

impl PipeStream {
    fn new(pipe: OwnedHandle) -> windows_core::Result<Self> {
        Ok(Self {
            pipe,
            event: manual_event()?,
            stop: None,
            deadline: None,
            popup_wait: None,
        })
    }

    fn transfer(
        &mut self,
        submit: impl FnOnce(*mut OVERLAPPED) -> windows_core::Result<()>,
    ) -> io::Result<usize> {
        if self.timeout() == 0 {
            return Err(timed_out());
        }
        let pipe = raw_handle(&self.pipe);
        let event = raw_handle(&self.event);
        unsafe { ResetEvent(event) }.map_err(win_io_error)?;
        let mut overlapped = OVERLAPPED {
            hEvent: event,
            ..OVERLAPPED::default()
        };
        let overlapped = &raw mut overlapped;
        let mut bytes = 0;
        if let Err(err) = submit(overlapped) {
            let err = win_io_error(err);
            if !is_code(&err, ERROR_IO_PENDING) {
                return Err(err);
            }
            if let Err(err) = self.wait(event) {
                // Both the buffer and OVERLAPPED stay live until cancellation completes.
                let _ = unsafe { CancelIoEx(pipe, Some(overlapped)) };
                let _ = unsafe { GetOverlappedResult(pipe, overlapped, &mut bytes, true) };
                return Err(err);
            }
        }
        unsafe { GetOverlappedResult(pipe, overlapped, &mut bytes, false) }
            .map_err(win_io_error)?;
        Ok(bytes as usize)
    }

    fn timeout(&self) -> u32 {
        let timeout = self.deadline.map_or(INFINITE, remaining_ms);
        self.popup_wait
            .as_ref()
            .map_or(timeout, |popup| popup.timeout(timeout))
    }

    fn wait(&self, event: HANDLE) -> io::Result<()> {
        let timeout = self.timeout();
        let result = if let Some(stop) = &self.stop {
            // Check the I/O event first so a completed operation can be retired normally.
            unsafe { WaitForMultipleObjects(&[event, raw_handle(&stop.event)], false, timeout) }
        } else if let Some(popup) = &self.popup_wait {
            // Explorer is waiting inside a menu call on its window thread.
            // Service synchronous sends and foreground changes, leaving posted
            // commands and input to Explorer's own loop after the menu returns.
            loop {
                popup.service_messages();
                // Windows can also queue internal activation events without
                // a corresponding sent message. Check periodically when idle.
                const IDLE_CHECK_MS: u32 = 500;
                let timeout = self.timeout();
                let result = unsafe {
                    MsgWaitForMultipleObjectsEx(
                        Some(&[event]),
                        timeout.min(IDLE_CHECK_MS),
                        QS_SENDMESSAGE | QS_MOUSEBUTTON,
                        // A click stays queued for Explorer. Wake on new messages
                        // only, otherwise this would spin on that same click.
                        MWMO_NONE,
                    )
                };
                if result.0 != WAIT_OBJECT_0.0 + 1
                    && !(result == WAIT_TIMEOUT && self.timeout() > 0)
                {
                    break result;
                }
                if self.timeout() == 0 {
                    break WAIT_TIMEOUT;
                }
            }
        } else {
            unsafe { WaitForSingleObject(event, timeout) }
        };
        match result {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err(timed_out()),
            WAIT_FAILED => Err(last_io_error()),
            _ => Err(stopped()),
        }
    }

    fn receive(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let pipe = raw_handle(&self.pipe);
        self.transfer(|overlapped| unsafe { ReadFile(pipe, Some(bytes), None, Some(overlapped)) })
    }
}

impl Read for PipeStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        match self.receive(bytes) {
            Err(err) if disconnected(&err) => Ok(0),
            result => result,
        }
    }
}

impl Write for PipeStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let pipe = raw_handle(&self.pipe);
        self.transfer(|overlapped| unsafe { WriteFile(pipe, Some(bytes), None, Some(overlapped)) })
    }

    fn flush(&mut self) -> io::Result<()> {
        unsafe { FlushFileBuffers(raw_handle(&self.pipe)) }.map_err(win_io_error)
    }
}

fn remaining_ms(deadline: Instant) -> u32 {
    let left = deadline.saturating_duration_since(Instant::now());
    left.as_nanos()
        .div_ceil(1_000_000)
        .min(u128::from(INFINITE - 1)) as u32
}

fn is_code(error: &io::Error, code: WIN32_ERROR) -> bool {
    error.raw_os_error() == Some(code.0 as i32)
}

fn disconnected(error: &io::Error) -> bool {
    [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA]
        .into_iter()
        .any(|code| is_code(error, code))
}

fn last_io_error() -> io::Error {
    io::Error::last_os_error()
}

fn win_io_error(error: Error) -> io::Error {
    let code = error.code().0 as u32;
    if code & 0xffff_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}

fn stopped() -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionAborted,
        "Arem pipe is shutting down",
    )
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "Arem pipe request timed out")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::sync::mpsc;
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, GetAce,
        GetAclInformation, GetSecurityDescriptorDacl, IsValidAcl, IsValidSecurityDescriptor,
        IsValidSid, PSID,
    };
    use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    use windows::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
    use windows::Win32::System::Threading::GetProcessHandleCount;

    windows_core::link!(
        "advapi32.dll" "system" fn GetSecurityInfo(
            handle: HANDLE,
            object_type: i32,
            security_info: u32,
            sid_owner: *mut PSID,
            sid_group: *mut PSID,
            dacl: *mut *mut ACL,
            sacl: *mut *mut ACL,
            security_descriptor: *mut PSECURITY_DESCRIPTOR,
        ) -> u32
    );

    fn assert_single_current_user_ace(descriptor: PSECURITY_DESCRIPTOR) -> u32 {
        assert!(!descriptor.is_invalid());
        assert!(unsafe { IsValidSecurityDescriptor(descriptor) }.as_bool());
        let mut present = BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut defaulted = BOOL(0);
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
            .unwrap();
        assert!(present.as_bool());
        assert!(!defaulted.as_bool());
        assert!(!dacl.is_null());
        assert!(unsafe { IsValidAcl(dacl) }.as_bool());
        let mut info = ACL_SIZE_INFORMATION::default();
        unsafe {
            GetAclInformation(
                dacl,
                (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        }
        .unwrap();
        assert_eq!(info.AceCount, 1);
        let mut ace = std::ptr::null_mut::<c_void>();
        unsafe { GetAce(dacl, 0, &mut ace) }.unwrap();
        // SAFETY: GetAce returns an ACCESS_ALLOWED_ACE inside the valid DACL.
        let ace = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        assert_eq!(u32::from(ace.Header.AceType), ACCESS_ALLOWED_ACE_TYPE);
        assert_eq!(ace.Header.AceFlags, 0);
        let sid = PSID(std::ptr::addr_of!(ace.SidStart).cast_mut().cast());
        assert!(unsafe { IsValidSid(sid) }.as_bool());
        let mut sid_text = PWSTR::null();
        assert!(unsafe { ConvertSidToStringSidW(sid.0, &mut sid_text) }.as_bool());
        let sid_text = LocalString(sid_text);
        let expected = current_user_sid_string().unwrap().text().unwrap();
        assert_eq!(sid_text.text().unwrap(), expected);
        ace.Mask
    }

    fn process_handle_count() -> u32 {
        let mut count = 0;
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.unwrap();
        count
    }

    #[test]
    fn pipe_security_descriptor_allows_only_current_user() {
        let descriptor = current_user_security_descriptor().unwrap();
        assert_eq!(assert_single_current_user_ace(descriptor.0), GENERIC_ALL.0);
    }

    #[test]
    fn security_descriptor_construction_releases_handles_and_memory() {
        let before = process_handle_count();
        for _ in 0..2048 {
            let descriptor = current_user_security_descriptor().unwrap();
            assert!(unsafe { IsValidSecurityDescriptor(descriptor.0) }.as_bool());
            drop(descriptor);
        }
        let after = process_handle_count();
        assert!(
            after <= before + 128,
            "handle count grew from {before} to {after}"
        );

        let name = wide(format!(r"\\.\pipe\arem-test-{}-leak", std::process::id())).unwrap();
        for _ in 0..64 {
            let pipe = create_instance(&name, true).unwrap();
            drop(pipe);
        }
        // A leaked instance would keep the name alive and reject first-instance creation.
        let pipe = create_instance(&name, true).unwrap();
        drop(pipe);
    }

    #[test]
    fn created_pipe_uses_the_current_user_only_dacl() {
        let name = format!(r"\\.\pipe\arem-test-{}-dacl", std::process::id());
        let wide_name = wide(&name).unwrap();
        let pipe = create_instance(&wide_name, true).unwrap();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let error = unsafe {
            GetSecurityInfo(
                raw_handle(&pipe),
                6, // SE_KERNEL_OBJECT
                4, // DACL_SECURITY_INFORMATION
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(error, 0);
        let descriptor = SecurityDescriptor(descriptor);
        // Named pipes map generic all to the file-specific full control mask.
        assert_eq!(
            assert_single_current_user_ace(descriptor.0),
            FILE_ALL_ACCESS.0
        );
        drop(pipe);
    }

    #[test]
    fn restricted_pipe_round_trips_and_releases_its_name() {
        let name = format!(r"\\.\pipe\arem-test-{}-dacl-ipc", std::process::id());
        let mut server = PipeServer::start(&name, |request| match request {
            IpcRequest::Ping { .. } => IpcResponse::Pong {
                lazy_submenus: false,
                version: "test".into(),
                enabled: true,
                icon_skip: None,
                file_policy: None,
            },
            _ => IpcResponse::Ack,
        })
        .unwrap();
        assert!(matches!(
            PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 1000),
            Ok(IpcResponse::Pong { enabled: true, .. })
        ));
        server.shutdown();
        let listener = PipeServer::try_bind(&name).unwrap();
        assert!(listener.is_some());
    }

    fn popup(request_id: u64) -> IpcRequest {
        IpcRequest::ShowContextMenu {
            request_id,
            context: arem_core::MenuContext::sample_file(),
        }
    }

    fn unique_warm_hint_name(tag: &str) -> Vec<u16> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(
            r"Local\Arem.PopupWarmHintTest.{}.{id}.{tag}",
            std::process::id()
        )
        .encode_utf16()
        .chain([0])
        .collect()
    }

    #[test]
    fn popup_warm_hint_is_not_signalled_before_signal() {
        let name = unique_warm_hint_name("untriggered");
        let hint = PopupWarmHint::listen_named(&name).unwrap();
        assert!(!hint.wait(0));
        assert!(!hint.wait(10));
    }

    #[test]
    fn popup_warm_hint_rejects_an_existing_event() {
        let name = unique_warm_hint_name("conflict");
        let hint = PopupWarmHint::listen_named(&name).unwrap();
        assert!(PopupWarmHint::listen_named(&name).is_none());
        assert!(!hint.wait(0));
    }

    #[test]
    fn popup_warm_hint_signal_wakes_the_listener() {
        let name = unique_warm_hint_name("wake");
        let hint = PopupWarmHint::listen_named(&name).unwrap();
        assert!(!hint.wait(0));
        signal_named(&name);
        assert!(hint.wait(1000));
    }

    #[test]
    fn popup_warm_hint_releases_its_name_on_drop() {
        let name = unique_warm_hint_name("release");
        let hint = PopupWarmHint::listen_named(&name).unwrap();
        drop(hint);
        assert!(PopupWarmHint::listen_named(&name).is_some());
    }

    #[test]
    fn submenu_round_trip_runs_once_on_the_original_client_thread() {
        let name = format!(r"\\.\pipe\arem-branches-{}", std::process::id());
        let _server = PipeServer::try_bind(&name)
            .unwrap()
            .unwrap()
            .serve_with_submenus(|req, load| {
                let IpcRequest::ShowContextMenu { request_id, .. } = req else {
                    panic!()
                };
                let cancel = PopupCancellation::open(request_id).unwrap();
                assert!(cancel.mark_shown());
                assert!(load(999).is_empty());
                assert!(load(1).is_empty());
                let items = load(0);
                assert!(load(0).is_empty());
                IpcResponse::InvokeNative {
                    request_id,
                    command_id: items[0].command_id,
                }
            })
            .unwrap();
        let mut req = popup(9701);
        let IpcRequest::ShowContextMenu { context, .. } = &mut req else {
            panic!()
        };
        context.native_items = vec![
            NativeMenuItem {
                deferred: true,
                ..Default::default()
            },
            NativeMenuItem {
                deferred: true,
                enabled: false,
                ..Default::default()
            },
        ];
        let origin = thread::current().id();
        let mut calls = 0;
        let response = PipeClient::request_popup_with_submenus(
            &name,
            &req,
            500,
            1500,
            3000,
            Some(&mut |index| {
                assert_eq!(thread::current().id(), origin);
                calls += 1;
                assert_eq!(index, 0);
                vec![NativeMenuItem {
                    command_id: 771,
                    ..Default::default()
                }]
            }),
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            response,
            IpcResponse::InvokeNative {
                request_id: 9701,
                command_id: 771
            }
        );
    }

    #[test]
    fn two_pending_popups_allow_control_requests_and_cancel_independently() {
        let name = format!(r"\\.\pipe\arem-test-{}-concurrent", std::process::id());
        let (entered, pending) = mpsc::channel();
        let _server = PipeServer::start(&name, move |req| match req {
            IpcRequest::ShowContextMenu { request_id, .. } => {
                let cancel = PopupCancellation::open(request_id).unwrap();
                assert!(cancel.mark_shown());
                entered.send(request_id).unwrap();
                let _ = unsafe { WaitForSingleObject(raw_handle(&cancel.cancel), 3000) };
                IpcResponse::Dismissed { request_id }
            }
            IpcRequest::Ping { .. } => IpcResponse::Pong {
                lazy_submenus: false,
                version: "test".into(),
                enabled: true,
                icon_skip: None,
                file_policy: None,
            },
            _ => IpcResponse::Ack,
        })
        .unwrap();
        thread::scope(|scope| {
            let request = |id| PipeClient::request_popup(&name, &popup(id), 500, 1500, 5000);
            let first = scope.spawn(move || request(6001));
            let second = scope.spawn(move || request(6002));
            for _ in 0..2 {
                pending.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            assert!(matches!(
                PipeClient::request_popup(&name, &popup(6000), 500, 500, 1000),
                Ok(IpcResponse::FallbackNative {
                    request_id: 6000,
                    ..
                })
            ));
            assert!(matches!(
                PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 500),
                Ok(IpcResponse::Pong { .. })
            ));
            assert_eq!(
                PipeClient::request(&name, &IpcRequest::OpenStudio, 500).unwrap(),
                IpcResponse::Ack
            );
            assert!(PipeServer::try_bind(&name).unwrap().is_none());
            let cancel = |id| {
                let event = named_event(&cancel_event_name(std::process::id(), id)).unwrap();
                unsafe { SetEvent(raw_handle(&event)) }.unwrap();
            };
            cancel(6001);
            assert_eq!(
                first.join().unwrap().unwrap(),
                IpcResponse::Dismissed { request_id: 6001 }
            );
            assert!(!PopupCancellation::open(6002).unwrap().is_cancelled());
            cancel(6002);
            assert_eq!(
                second.join().unwrap().unwrap(),
                IpcResponse::Dismissed { request_id: 6002 }
            );
        });
    }

    #[test]
    fn first_show_watchdog_requires_support_on_both_sides() {
        // No process owns PID zero, so it cannot advertise the new protocol.
        let legacy = PopupWait::for_server(0, 6006, Some(Duration::ZERO)).unwrap();
        assert!(legacy.cancel.is_some());
        assert_eq!(legacy.timeout(5000), 5000);

        let name = format!(r"\\.\pipe\arem-test-{}-legacy", std::process::id());
        let _server = PipeServer::start(&name, |_| {
            let cancel = PopupCancellation::open(6007).unwrap();
            assert!(cancel.shown.is_none());
            assert!(cancel.mark_shown());
            IpcResponse::Dismissed { request_id: 6007 }
        })
        .unwrap();
        assert_eq!(
            PipeClient::request_with_timeouts(&name, &popup(6007), 500, Some(1000)).unwrap(),
            IpcResponse::Dismissed { request_id: 6007 }
        );
        assert!(matches!(
            PipeClient::request_popup(&name, &popup(6008), 500, 0, 5000),
            Err(WinError::Io(err)) if err.kind() == io::ErrorKind::TimedOut
        ));
    }

    #[test]
    fn startup_and_busy_servers_keep_exclusive_ownership_until_shutdown() {
        let name = format!(r"\\.\pipe\arem-test-{}-busy", std::process::id());
        let listener = PipeServer::try_bind(&name).unwrap().unwrap();
        assert!(PipeServer::try_bind(&name).unwrap().is_none());
        let mut server = listener.serve(|_| IpcResponse::Ack).unwrap();
        let mut clients = Vec::new();
        for _ in 0..INSTANCE_COUNT {
            let mut client = PipeStream::new(open_pipe(&wide(&name).unwrap()).unwrap()).unwrap();
            client.write_all(&[1]).unwrap();
            clients.push(client);
        }
        assert!(PipeServer::try_bind(&name).unwrap().is_none());
        let start = Instant::now();
        let result = PipeClient::request_with_timeouts(
            &name,
            &IpcRequest::Ping { popup: None },
            3000,
            Some(50),
        );
        assert!(matches!(result, Err(WinError::Io(err)) if err.kind() == io::ErrorKind::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(2));
        server.shutdown();
        assert!(start.elapsed() < Duration::from_secs(2));
        for mut client in clients {
            assert_eq!(client.read(&mut [0]).unwrap(), 0);
        }
        let _replacement = PipeServer::start(&name, |_| IpcResponse::Ack).unwrap();
        assert_eq!(
            PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 1000).unwrap(),
            IpcResponse::Ack
        );
    }

    #[test]
    fn first_show_timeout_cancels_a_late_popup_even_after_client_exit() {
        let name = format!(r"\\.\pipe\arem-test-{}-late", std::process::id());
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let (sent, received) = mpsc::channel();
        let _server = PipeServer::start(&name, move |_| {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(3));
            let cancel = PopupCancellation::open(6003).unwrap();
            sent.send((cancel.is_cancelled(), cancel.mark_shown()))
                .unwrap();
            IpcResponse::Ack
        })
        .unwrap();
        let start = Instant::now();
        let response = PipeClient::request_popup(&name, &popup(6003), 500, 200, 5000);
        release.send(()).unwrap();
        assert!(
            matches!(response, Err(WinError::Io(err)) if err.kind() == io::ErrorKind::TimedOut)
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(
            received.recv_timeout(Duration::from_secs(1)).unwrap(),
            (true, false)
        );
    }

    #[test]
    fn shown_popup_outlives_first_deadline_and_suppresses_late_fallback() {
        let name = format!(r"\\.\pipe\arem-test-{}-shown", std::process::id());
        let _server = PipeServer::start(&name, move |req| {
            let IpcRequest::ShowContextMenu { request_id, .. } = req else {
                unreachable!()
            };
            let cancel = PopupCancellation::open(request_id).unwrap();
            assert!(cancel.mark_shown());
            if request_id == 6004 {
                thread::sleep(Duration::from_millis(350));
            } else {
                let _ = unsafe { WaitForSingleObject(raw_handle(&cancel.cancel), 2000) };
            }
            IpcResponse::InvokeNative {
                request_id,
                command_id: 8,
            }
        })
        .unwrap();
        assert_eq!(
            PipeClient::request_popup(&name, &popup(6004), 500, 200, 3000).unwrap(),
            IpcResponse::InvokeNative {
                request_id: 6004,
                command_id: 8
            }
        );
        assert_eq!(
            PipeClient::request_popup(&name, &popup(6005), 500, 200, 400).unwrap(),
            IpcResponse::Dismissed { request_id: 6005 }
        );
    }

    #[test]
    fn named_pipe_round_trip() {
        let name = format!(r"\\.\pipe\arem-test-{}", std::process::id());
        let mut server = PipeServer::start(&name, |request| match request {
            IpcRequest::Ping { .. } => IpcResponse::Pong {
                lazy_submenus: false,
                version: "test".into(),
                enabled: true,
                icon_skip: None,
                file_policy: None,
            },
            IpcRequest::ShowContextMenu {
                request_id,
                context,
            } => {
                assert!(context.shift_down);
                IpcResponse::FallbackNative {
                    request_id,
                    reason: context.source_process,
                }
            }
            _ => IpcResponse::Ack,
        })
        .unwrap();
        assert_eq!(
            PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 2_000).unwrap(),
            IpcResponse::Pong {
                lazy_submenus: false,
                version: "test".into(),
                enabled: true,
                icon_skip: None,
                file_policy: None,
            }
        );
        let payload = "预览".repeat(BUFFER_BYTES as usize / 2);
        let request = IpcRequest::ShowContextMenu {
            request_id: 81,
            context: arem_core::MenuContext {
                source_process: payload.clone(),
                ..arem_core::MenuContext::sample_shift_file()
            },
        };
        assert_eq!(
            PipeClient::request(&name, &request, 2_000).unwrap(),
            IpcResponse::FallbackNative {
                request_id: 81,
                reason: payload
            }
        );
        server.shutdown();
        assert!(
            matches!(PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 20), Err(WinError::Io(err)) if err.kind() == io::ErrorKind::TimedOut)
        );
    }

    #[test]
    fn outside_click_cancels_only_its_popup_without_consuming_the_click() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            PM_REMOVE, PostThreadMessageW, WM_RBUTTONUP,
        };
        const REQUEST: u64 = 4488;
        let name = format!(r"\\.\pipe\arem-test-{}-outside", std::process::id());
        let thread = unsafe { GetCurrentThreadId() };
        let mut msg = MSG::default();
        unsafe {
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            PostThreadMessageW(thread, WM_RBUTTONUP, WPARAM(0), LPARAM(0)).unwrap();
        }
        let _server = PipeServer::start(&name, move |_| {
            let cancel = PopupCancellation::open(REQUEST).unwrap();
            assert!(!cancel.is_cancelled());
            unsafe {
                PostThreadMessageW(thread, WM_LBUTTONDOWN, WPARAM(0), LPARAM(0)).unwrap();
                assert_eq!(
                    WaitForSingleObject(raw_handle(&cancel.cancel), 1500),
                    WAIT_OBJECT_0
                );
            }
            IpcResponse::Dismissed {
                request_id: REQUEST,
            }
        })
        .unwrap();
        let request = IpcRequest::ShowContextMenu {
            request_id: REQUEST,
            context: arem_core::MenuContext::sample_file(),
        };
        let result = PipeClient::request_with_timeouts(&name, &request, 500, Some(2500));
        for id in [WM_RBUTTONUP, WM_LBUTTONDOWN] {
            assert!(unsafe { PeekMessageW(&mut msg, None, id, id, PM_REMOVE) }.as_bool());
            assert_eq!(msg.message, id);
        }
        assert_eq!(
            result.unwrap(),
            IpcResponse::Dismissed {
                request_id: REQUEST
            }
        );
        assert!(PopupCancellation::open(REQUEST).is_none());
    }

    #[test]
    fn popup_wait_services_sent_messages_and_preserves_posted_commands() {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
            PostMessageW, SMTO_BLOCK, SendMessageTimeoutW, WINDOW_EX_STYLE, WM_COMMAND, WM_NULL,
            WS_CHILD,
        };
        use windows_core::w;

        // Stand in for the Explorer UI thread while the app owns the popup.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_CHILD,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .unwrap();
        let raw = window.0 as isize;
        let name = format!(r"\\.\pipe\arem-test-{}-popup-wait", std::process::id());
        let _server = PipeServer::start(&name, move |_| {
            let hwnd = HWND(raw as _);
            let responded = unsafe {
                PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(17), LPARAM(0)).unwrap();
                SendMessageTimeoutW(hwnd, WM_NULL, WPARAM(0), LPARAM(0), SMTO_BLOCK, 750, None)
            };
            IpcResponse::Pong {
                lazy_submenus: false,
                version: String::new(),
                enabled: responded.0 != 0,
                icon_skip: None,
                file_policy: None,
            }
        })
        .unwrap();
        let request = IpcRequest::ShowContextMenu {
            request_id: 9,
            context: arem_core::MenuContext::sample_shift_file(),
        };
        let result = PipeClient::request_with_timeouts(&name, &request, 500, Some(2500));
        let mut msg = MSG::default();
        let posted =
            unsafe { PeekMessageW(&mut msg, Some(window), WM_COMMAND, WM_COMMAND, PM_REMOVE) };
        unsafe { DestroyWindow(window) }.unwrap();
        assert!(matches!(
            result,
            Ok(IpcResponse::Pong { enabled: true, .. })
        ));
        assert!(posted.as_bool());
        assert_eq!(msg.wParam.0, 17);
    }

    #[test]
    fn times_out_waiting_for_a_response() {
        let name = format!(r"\\.\pipe\arem-test-{}-timeout", std::process::id());
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let _server = PipeServer::start(&name, move |_| {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(3));
            IpcResponse::Ack
        })
        .unwrap();
        let response = PipeClient::request(&name, &IpcRequest::Ping { popup: None }, 100);
        release.send(()).unwrap();
        assert!(
            matches!(response, Err(WinError::Io(err)) if err.kind() == io::ErrorKind::TimedOut)
        );
    }

    #[test]
    fn shuts_down_with_an_incomplete_request() {
        let name = format!(r"\\.\pipe\arem-test-{}-incomplete", std::process::id());
        let mut server = PipeServer::start(&name, |_| IpcResponse::Ack).unwrap();
        let mut client = PipeStream::new(open_pipe(&wide(&name).unwrap()).unwrap()).unwrap();
        client.write_all(&[1]).unwrap();
        let start = Instant::now();
        server.shutdown();
        assert!(start.elapsed() < SERVER_IO_TIMEOUT);
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
    }
}
