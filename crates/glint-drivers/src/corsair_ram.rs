//! Corsair DDR5 RAM, through the `glint-ramd` service.
//!
//! The SMBus needs administrator rights, so Glint never opens it: it asks the
//! service over a local pipe (see `glint_core::ram_proto`). One device, one
//! zone per stick. Without the service, this driver simply finds nothing.

use std::io;
use std::iter::once;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::time::Duration;

use glint_core::ram_proto::{self, Request, Status, StickInfo, CORSAIR_VID, MAX_MESSAGE, PIPE_NAME, VERSION};
use glint_core::{Device, Error, FrameCache, Led, Result, Rgb, Zone};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, GENERIC_READ, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    GetNamedPipeServerSessionId, SetNamedPipeHandleState, TransactNamedPipe, PIPE_READMODE_MESSAGE,
};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::DeviceKey;

/// Detection may scan the bus: allow it some time.
const INVENTORY_TIMEOUT: Duration = Duration::from_secs(5);
/// A frame waits at most for the SMBus mutex and the service's rate limit.
const FRAME_TIMEOUT: Duration = Duration::from_millis(500);

struct Handle(HANDLE);

// SAFETY: kernel object handles are process-wide and usable from any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned, valid handle.
        unsafe { CloseHandle(self.0) };
    }
}

fn os_error(code: u32) -> Error {
    Error::Io(io::Error::from_raw_os_error(code as i32))
}

pub struct CorsairRam {
    key: DeviceKey,
    name: &'static str,
    zones: Vec<Zone>,
    sticks: Vec<StickInfo>,
    pipe: Handle,
    event: Handle,
    cache: FrameCache,
    req: [u8; MAX_MESSAGE],
    reply: [u8; 64],
}

impl CorsairRam {
    /// Connects to the service. `Ok(None)`: no service, or no usable RAM.
    pub fn open() -> Result<Option<Self>> {
        let Some(pipe) = connect()? else { return Ok(None) };
        // SAFETY: manual-reset, unnamed event.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(Error::Io(io::Error::last_os_error()));
        }
        let mut ram = Self {
            key: DeviceKey { vid: CORSAIR_VID, pid: 0 },
            name: "",
            zones: Vec::new(),
            sticks: Vec::new(),
            pipe,
            event: Handle(event),
            cache: FrameCache::new(0),
            req: [0; MAX_MESSAGE],
            reply: [0; 64],
        };
        let hello = ram.transact(Request::Hello { version: VERSION }, INVENTORY_TIMEOUT)?;
        if hello.first() != Some(&(Status::Ok as u8)) {
            return Err(Error::Unsupported("RAM service version mismatch: reinstall Glint".into()));
        }
        let reply = ram.transact(Request::Inventory, INVENTORY_TIMEOUT)?;
        let sticks = match ram_proto::decode_inventory(reply) {
            Some((Status::Ok, s)) if !s.is_empty() => s,
            Some((Status::Unavailable | Status::Ok, _)) => return Ok(None),
            Some((status, _)) => return Err(Error::protocol(format!("RAM service: {status:?}"))),
            None => return Err(Error::protocol("RAM service sent a malformed inventory")),
        };
        let model = ram_proto::model(sticks[0].pid);
        ram.name = model.map_or("Corsair DDR5", |m| m.name);
        ram.key.pid = sticks[0].pid;
        ram.zones = layout(&sticks);
        ram.cache = FrameCache::new(sticks.iter().map(|s| usize::from(s.leds)).sum());
        ram.sticks = sticks;
        Ok(Some(ram))
    }

    pub fn key(&self) -> DeviceKey {
        self.key
    }

    fn transact(&mut self, req: Request<'_>, timeout: Duration) -> Result<&[u8]> {
        let len = req.encode(&mut self.req);
        // SAFETY: plain data; a zeroed OVERLAPPED is the documented initial state.
        let mut ov: OVERLAPPED = unsafe { zeroed() };
        ov.hEvent = self.event.0;
        let mut n = 0u32;
        // SAFETY: buffers and `ov` outlive the operation (completed or
        // cancelled below before returning).
        unsafe {
            ResetEvent(self.event.0);
            let ok = TransactNamedPipe(
                self.pipe.0,
                self.req.as_ptr().cast(),
                len as u32,
                self.reply.as_mut_ptr().cast(),
                self.reply.len() as u32,
                null_mut(),
                &mut ov,
            );
            if ok == 0 {
                let e = GetLastError();
                if e != ERROR_IO_PENDING {
                    return Err(os_error(e));
                }
            }
            let wait = WaitForSingleObject(self.event.0, timeout.as_millis() as u32);
            if wait != WAIT_OBJECT_0 {
                let failure = if wait == WAIT_TIMEOUT { Error::Timeout } else { Error::Io(io::Error::last_os_error()) };
                // The transfer may still be in flight: cancel it and wait until
                // the kernel is done with `ov` and the buffers.
                CancelIoEx(self.pipe.0, &ov);
                GetOverlappedResult(self.pipe.0, &ov, &mut n, 1);
                return Err(failure);
            }
            if GetOverlappedResult(self.pipe.0, &ov, &mut n, 0) == 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
        }
        Ok(&self.reply[..n as usize])
    }

    fn send_stick(&mut self, index: usize, colors: &[Rgb]) -> Result<()> {
        let mut rgb = [0u8; ram_proto::MAX_LEDS * 3];
        for (dst, c) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(colors) {
            *dst = [c.r, c.g, c.b];
        }
        let req = Request::SetColors { stick: index as u8, rgb: &rgb[..colors.len() * 3] };
        match self.transact(req, FRAME_TIMEOUT)?.first().copied().and_then(Status::from_u8) {
            Some(Status::Ok) => Ok(()),
            Some(Status::Busy) => Err(Error::Timeout),
            other => Err(Error::protocol(format!("RAM stick {}: {other:?}", index + 1))),
        }
    }
}

/// Opens the pipe; `None` when the service is not running.
fn connect() -> Result<Option<Handle>> {
    let name: Vec<u16> = PIPE_NAME.encode_utf16().chain(once(0)).collect();
    // SECURITY_IDENTIFICATION: whoever serves the pipe may identify us but
    // never impersonate us.
    // SAFETY: NUL-terminated name.
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        // SAFETY: trivially safe.
        return match unsafe { GetLastError() } {
            ERROR_FILE_NOT_FOUND => Ok(None),
            ERROR_PIPE_BUSY => Err(Error::Unsupported("the RAM service is serving another client".into())),
            e => Err(os_error(e)),
        };
    }
    let pipe = Handle(h);
    // Services run in session 0: anything else is an impostor.
    let mut session = u32::MAX;
    // SAFETY: valid pipe handle, plain out-parameter.
    if unsafe { GetNamedPipeServerSessionId(pipe.0, &mut session) } == 0 || session != 0 {
        return Err(Error::Forbidden("the RAM pipe is not served by a system service".into()));
    }
    let mode = PIPE_READMODE_MESSAGE;
    // SAFETY: valid pipe handle; only the read mode is changed.
    if unsafe { SetNamedPipeHandleState(pipe.0, &mode, null(), null()) } == 0 {
        return Err(Error::Io(io::Error::last_os_error()));
    }
    Ok(Some(pipe))
}

/// Sticks stand side by side: one column per stick, LED 0 at the top.
fn layout(sticks: &[StickInfo]) -> Vec<Zone> {
    let cols = sticks.len().saturating_sub(1).max(1) as f32;
    sticks
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let x = if sticks.len() > 1 { i as f32 / cols } else { 0.5 };
            let rows = usize::from(s.leds).saturating_sub(1).max(1) as f32;
            let leds = (0..usize::from(s.leds)).map(|j| Led::new(x, j as f32 / rows)).collect();
            Zone::new(format!("DIMM {}", i + 1), leds)
        })
        .collect()
}

impl Device for CorsairRam {
    fn name(&self) -> &str {
        self.name
    }

    fn zones(&self) -> &[Zone] {
        &self.zones
    }

    fn write(&mut self, colors: &[Rgb]) -> Result<()> {
        let expected: usize = self.sticks.iter().map(|s| usize::from(s.leds)).sum();
        if colors.len() != expected {
            return Err(Error::protocol(format!("RAM: {} colors for {expected} LEDs", colors.len())));
        }
        let mut start = 0;
        for i in 0..self.sticks.len() {
            let range = start..start + usize::from(self.sticks[i].leds);
            start = range.end;
            if self.cache.changed(colors, range.clone()) {
                if let Err(e) = self.send_stick(i, &colors[range]) {
                    self.cache.invalidate();
                    return Err(e);
                }
            }
        }
        self.cache.commit(colors);
        Ok(())
    }

    fn invalidate(&mut self) {
        self.cache.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_column_per_stick() {
        let z = layout(&[StickInfo { pid: 0x0800, leds: 12 }; 2]);
        assert_eq!(z.len(), 2);
        assert_eq!(z[1].name, "DIMM 2");
        assert_eq!(z[0].leds[0], Led::new(0.0, 0.0));
        assert_eq!(z[1].leds[11], Led::new(1.0, 1.0));
    }
}
