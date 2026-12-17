//! The local pipe that Glint (unprivileged) uses to reach the service.
//!
//! * One pipe instance, created with `FILE_FLAG_FIRST_PIPE_INSTANCE`: nobody can
//!   squat the name while the service runs, and only one client is served.
//! * Remote clients are rejected; the DACL lets SYSTEM, administrators and the
//!   interactive user read and write messages, but not create instances.
//! * Requests are parsed strictly (see `glint_core::ram_proto`). A client can
//!   never name an SMBus address or register.

use std::io;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::time::Duration;

use glint_core::ram_proto::{self, Request, Status, MAX_MESSAGE, PIPE_NAME, VERSION};
use glint_smbus::Smbus;
use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForMultipleObjects, INFINITE};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::ram::Ram;
use crate::sys::{wide, Handle};

/// SYSTEM and administrators: full control. Interactive users: read, write
/// data and attributes (for message mode), no instance creation.
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12018b;;;IU)";
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);
/// A client that connects but does not complete the handshake within this
/// time is disconnected, so it cannot hold the only pipe instance.
const HELLO_TIMEOUT: Duration = Duration::from_secs(30);

/// Serves clients until `stop` is signalled. `on_wake` runs before each request
/// (used to forward power events).
pub fn serve<B: Smbus>(ram: &mut Ram<B>, stop: HANDLE, mut on_wake: impl FnMut(&mut Ram<B>)) -> io::Result<()> {
    let pipe = create_pipe()?;
    // SAFETY: manual-reset, unnamed event.
    let event = Handle(unsafe { CreateEventW(null(), 1, 0, null()) });
    if event.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    let io = Io { pipe: pipe.0, event: event.0, stop };
    log!("listening on {PIPE_NAME}");
    loop {
        match io.connect() {
            Ok(true) => {}
            Ok(false) => return Ok(()), // stopping
            Err(e) => {
                log!("connect failed: {e}");
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        }
        let stopping = session(&io, ram, &mut on_wake);
        // SAFETY: valid pipe handle; drops the client, keeps the instance.
        unsafe { DisconnectNamedPipe(io.pipe) };
        if stopping {
            return Ok(());
        }
    }
}

/// Handles one client. Returns true when the service is stopping.
fn session<B: Smbus>(io: &Io, ram: &mut Ram<B>, on_wake: &mut impl FnMut(&mut Ram<B>)) -> bool {
    let mut req = [0u8; MAX_MESSAGE];
    let mut reply = [0u8; 64];
    let mut greeted = false;
    loop {
        // Glint itself stays connected and silent while the lighting is
        // static, so only a client that never says hello is timed out.
        let timeout = (!greeted).then_some(HELLO_TIMEOUT);
        let n = match io.read(&mut req, timeout) {
            Ok(Some(n)) => n,
            Ok(None) => return true,
            Err(_) => return false, // client left, never said hello, or oversized message
        };
        on_wake(ram);
        let len = match Request::decode(&req[..n]) {
            Some(Request::Hello { version }) => {
                greeted = version == VERSION;
                reply[0] = if greeted { Status::Ok } else { Status::VersionMismatch } as u8;
                reply[1..3].copy_from_slice(&VERSION.to_le_bytes());
                3
            }
            Some(Request::Inventory) if greeted => match ram.inventory() {
                Ok(sticks) => ram_proto::encode_inventory(Status::Ok, &sticks, &mut reply),
                Err(status) => ram_proto::encode_inventory(status, &[], &mut reply),
            },
            Some(Request::SetColors { stick, rgb }) if greeted => {
                reply[0] = ram.set_colors(stick, rgb) as u8;
                1
            }
            _ => {
                reply[0] = Status::BadRequest as u8;
                1
            }
        };
        match io.write(&reply[..len]) {
            Ok(true) => {}
            Ok(false) => return true,
            Err(_) => return false,
        }
    }
}

fn create_pipe() -> io::Result<Handle> {
    let sddl = wide(PIPE_SDDL);
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: valid NUL-terminated SDDL; `sd` is freed with LocalFree below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let name = wide(PIPE_NAME);
    let buf = MAX_MESSAGE as u32 * 2;
    // SAFETY: valid name and security attributes for the duration of the call.
    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            buf,
            buf,
            0,
            &sa,
        )
    };
    let err = io::Error::last_os_error();
    // SAFETY: allocated by ConvertStringSecurityDescriptor...; no longer used.
    unsafe { LocalFree(sd) };
    if h == INVALID_HANDLE_VALUE {
        return Err(err);
    }
    Ok(Handle(h))
}

/// Overlapped pipe I/O that can be interrupted by the stop event.
struct Io {
    pipe: HANDLE,
    event: HANDLE,
    stop: HANDLE,
}

impl Io {
    /// Waits for a client. `Ok(false)`: stop requested.
    fn connect(&self) -> io::Result<bool> {
        let mut ov = self.overlapped();
        // SAFETY: `ov` outlives the operation (completed or cancelled in `wait`).
        if unsafe { ConnectNamedPipe(self.pipe, &mut ov) } == 0 {
            // SAFETY: no arguments; reads the calling thread's last error.
            match unsafe { GetLastError() } {
                ERROR_PIPE_CONNECTED => return Ok(true),
                ERROR_IO_PENDING => {}
                e => return Err(io::Error::from_raw_os_error(e as i32)),
            }
        }
        Ok(self.wait(&ov, None)?.is_some())
    }

    /// A timeout is an error (`TimedOut`).
    fn read(&self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<Option<usize>> {
        let mut ov = self.overlapped();
        // SAFETY: `buf` and `ov` outlive the operation.
        let ok = unsafe { ReadFile(self.pipe, buf.as_mut_ptr(), buf.len() as u32, null_mut(), &mut ov) };
        // SAFETY: no arguments; reads the calling thread's last error.
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        self.wait(&ov, timeout)
    }

    /// `Ok(false)`: stop requested.
    fn write(&self, data: &[u8]) -> io::Result<bool> {
        let mut ov = self.overlapped();
        // SAFETY: `data` and `ov` outlive the operation.
        let ok = unsafe { WriteFile(self.pipe, data.as_ptr(), data.len() as u32, null_mut(), &mut ov) };
        // SAFETY: no arguments; reads the calling thread's last error.
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        match self.wait(&ov, Some(REPLY_TIMEOUT)) {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn overlapped(&self) -> OVERLAPPED {
        // SAFETY: plain data; a zeroed OVERLAPPED is the documented initial state.
        let mut ov: OVERLAPPED = unsafe { zeroed() };
        ov.hEvent = self.event;
        // SAFETY: valid event handle.
        unsafe { ResetEvent(self.event) };
        ov
    }

    /// Waits for the operation. `Ok(None)`: stop requested (the operation is
    /// cancelled). A timeout is an error.
    fn wait(&self, ov: &OVERLAPPED, timeout: Option<Duration>) -> io::Result<Option<usize>> {
        let handles = [self.event, self.stop];
        let ms = timeout.map_or(INFINITE, |t| t.as_millis() as u32);
        // SAFETY: both handles are valid for the call.
        let w = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) };
        let mut n = 0u32;
        if w != WAIT_OBJECT_0 {
            // Stop or timeout: cancel and wait until the kernel is done with `ov`.
            // SAFETY: `ov` belongs to an operation on `self.pipe`.
            unsafe {
                CancelIoEx(self.pipe, ov);
                GetOverlappedResult(self.pipe, ov, &mut n, 1);
            }
            return if w == WAIT_OBJECT_0 + 1 { Ok(None) } else { Err(io::ErrorKind::TimedOut.into()) };
        }
        // SAFETY: the operation completed.
        if unsafe { GetOverlappedResult(self.pipe, ov, &mut n, 0) } == 0 {
            // SAFETY: no arguments; reads the calling thread's last error.
            let e = unsafe { GetLastError() };
            if e == ERROR_MORE_DATA {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "oversized request"));
            }
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        Ok(Some(n as usize))
    }
}
