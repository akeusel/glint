//! Win32 HID backend: `cfgmgr32` for enumeration, `hid.dll` for reports,
//! overlapped `ReadFile`/`WriteFile` for interrupt transfers with timeouts.

use std::io;
use std::iter::once;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::time::Duration;

use glint_core::{Error, Result};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
    CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetFeature, HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
    HIDP_CAPS, HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::{pad, parse_path_ids, Hid, HidInfo};

const WRITE_TIMEOUT: Duration = Duration::from_millis(1000);

struct Handle(HANDLE);

// SAFETY: a file/event handle is a process-wide kernel object reference; it can
// be used from any thread. We never share it without `&mut` access.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and it is valid (checked at creation).
        unsafe { CloseHandle(self.0) };
    }
}

fn last_error() -> Error {
    Error::Io(io::Error::last_os_error())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

/// Lists every present HID collection of `vid:pid`.
pub fn enumerate(vid: u16, pid: u16) -> Result<Vec<HidInfo>> {
    let mut out = Vec::new();
    for path in hid_interface_paths()? {
        let Some((v, p, interface)) = parse_path_ids(&path) else { continue };
        if v != vid || p != pid {
            continue;
        }
        // Collections owned exclusively by the OS (keyboard/mouse input) may
        // refuse even a query handle: skip them, they carry no lighting.
        let Ok(handle) = open(&path, 0, false) else { continue };
        let Ok(caps) = caps(&handle) else { continue };
        out.push(HidInfo {
            path,
            vid,
            pid,
            interface,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            input_len: caps.InputReportByteLength.into(),
            output_len: caps.OutputReportByteLength.into(),
            feature_len: caps.FeatureReportByteLength.into(),
        });
    }
    Ok(out)
}

fn hid_interface_paths() -> Result<Vec<String>> {
    // SAFETY: plain out-parameter calls; buffers are sized by the API itself.
    unsafe {
        let mut guid: GUID = zeroed();
        HidD_GetHidGuid(&mut guid);
        loop {
            let mut len = 0u32;
            let cr = CM_Get_Device_Interface_List_SizeW(&mut len, &guid, null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
            if cr != CR_SUCCESS {
                return Err(Error::protocol(format!("CM_Get_Device_Interface_List_Size failed ({cr})")));
            }
            let mut buf = vec![0u16; len as usize];
            let cr = CM_Get_Device_Interface_ListW(
                &guid,
                null(),
                buf.as_mut_ptr(),
                len,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            );
            if cr == CR_BUFFER_SMALL {
                continue; // a device arrived between the two calls
            }
            if cr != CR_SUCCESS {
                return Err(Error::protocol(format!("CM_Get_Device_Interface_List failed ({cr})")));
            }
            return Ok(buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect());
        }
    }
}

fn open(path: &str, access: u32, overlapped: bool) -> Result<Handle> {
    let path = wide(path);
    let flags = if overlapped { FILE_FLAG_OVERLAPPED } else { 0 };
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let h = unsafe {
        CreateFileW(path.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, flags, null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        Err(last_error())
    } else {
        Ok(Handle(h))
    }
}

fn caps(h: &Handle) -> Result<HIDP_CAPS> {
    // SAFETY: preparsed data is freed on every path after use.
    unsafe {
        let mut pp: PHIDP_PREPARSED_DATA = 0;
        if HidD_GetPreparsedData(h.0, &mut pp) == 0 {
            return Err(last_error());
        }
        let mut caps: HIDP_CAPS = zeroed();
        let status = HidP_GetCaps(pp, &mut caps);
        HidD_FreePreparsedData(pp);
        if status != HIDP_STATUS_SUCCESS {
            return Err(Error::protocol(format!("HidP_GetCaps failed ({status:#x})")));
        }
        Ok(caps)
    }
}

/// An open HID collection.
pub struct HidDevice {
    info: HidInfo,
    handle: Handle,
    event: Handle,
    scratch: Vec<u8>,
}

impl HidDevice {
    pub fn open(info: &HidInfo) -> Result<Self> {
        let handle = open(&info.path, GENERIC_READ | GENERIC_WRITE, true)?;
        // SAFETY: manual-reset, initially non-signalled, unnamed event.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(last_error());
        }
        Ok(Self { info: info.clone(), handle, event: Handle(event), scratch: Vec::with_capacity(info.feature_len) })
    }

    /// Runs one overlapped transfer and waits for it (or cancels it on timeout).
    ///
    /// # Safety
    /// `ptr..ptr+len` must be valid for the whole call (reads: writable).
    unsafe fn transfer(&mut self, write: bool, ptr: *mut u8, len: u32, timeout: Duration) -> Result<Option<usize>> {
        let h = self.handle.0;
        let mut ov: OVERLAPPED = unsafe { zeroed() };
        ov.hEvent = self.event.0;
        unsafe { ResetEvent(self.event.0) };
        let ok = unsafe {
            if write {
                WriteFile(h, ptr, len, null_mut(), &mut ov)
            } else {
                ReadFile(h, ptr, len, null_mut(), &mut ov)
            }
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(Error::Io(io::Error::from_raw_os_error(err as i32)));
            }
        }
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let wait = unsafe { WaitForSingleObject(self.event.0, ms) };
        let mut n = 0u32;
        if wait != WAIT_OBJECT_0 {
            let failure = (wait != WAIT_TIMEOUT).then(last_error);
            // Whatever happened, the transfer may still be in flight: cancel it
            // and wait until the kernel is done with `ov` and the buffer.
            unsafe {
                CancelIoEx(h, &ov);
                GetOverlappedResult(h, &ov, &mut n, 1);
            }
            return failure.map_or(Ok(None), Err);
        }
        if unsafe { GetOverlappedResult(h, &ov, &mut n, 0) } == 0 {
            return Err(last_error());
        }
        Ok(Some(n as usize))
    }
}

impl Hid for HidDevice {
    fn info(&self) -> &HidInfo {
        &self.info
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<()> {
        let buf = pad(&mut self.scratch, report, self.info.feature_len, "feature")?;
        // SAFETY: `buf` is valid for `buf.len()` bytes.
        if unsafe { HidD_SetFeature(self.handle.0, buf.as_ptr().cast(), buf.len() as u32) } == 0 {
            return Err(last_error());
        }
        Ok(())
    }

    fn get_feature(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize> {
        let len = self.info.feature_len;
        if len == 0 {
            return Err(Error::Unsupported("collection has no feature report".into()));
        }
        self.scratch.clear();
        self.scratch.resize(len, 0);
        self.scratch[0] = report_id;
        // SAFETY: `scratch` is valid and writable for `len` bytes.
        if unsafe { HidD_GetFeature(self.handle.0, self.scratch.as_mut_ptr().cast(), len as u32) } == 0 {
            return Err(last_error());
        }
        let n = len.min(buf.len());
        buf[..n].copy_from_slice(&self.scratch[..n]);
        Ok(n)
    }

    fn write(&mut self, report: &[u8]) -> Result<()> {
        let len = self.info.output_len;
        let mut buf = std::mem::take(&mut self.scratch);
        let res = pad(&mut buf, report, len, "output").map(|b| b.len()).and_then(|n| {
            // SAFETY: `buf` lives until the transfer completes or is cancelled.
            unsafe { self.transfer(true, buf.as_mut_ptr(), n as u32, WRITE_TIMEOUT) }
        });
        self.scratch = buf;
        match res? {
            Some(_) => Ok(()),
            None => Err(Error::Timeout),
        }
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>> {
        // SAFETY: `buf` is borrowed mutably for the whole call.
        unsafe { self.transfer(false, buf.as_mut_ptr(), buf.len() as u32, timeout) }
    }
}
