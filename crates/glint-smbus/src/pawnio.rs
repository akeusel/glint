//! Intel i801 SMBus through PawnIO.
//!
//! [PawnIO](https://pawnio.eu) is a signed kernel driver that runs small,
//! sandboxed, signed modules; the `SmbusI801` module drives the chipset's SMBus
//! controller. Glint talks to the device directly with `DeviceIoControl` (no
//! helper DLL to load or hijack). The device only opens for administrators.
//!
//! Every transaction:
//! 1. is checked against [`policy::check`] first,
//! 2. holds the system-wide SMBus mutex shared by RGB and monitoring tools
//!    (HWiNFO, LibreHardwareMonitor, OpenRGB...), so transfers never interleave.

use std::io;
use std::iter::once;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexExW, ReleaseMutex, WaitForSingleObject, MUTEX_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use crate::policy::{self, Access};
use crate::{Error, Result, Smbus};

const DEVICE_PATH: &str = r"\\.\PawnIO";
/// CTL_CODE(0xA1B2, fn, METHOD_BUFFERED, FILE_ANY_ACCESS).
const IOCTL_LOAD_BINARY: u32 = 0xA1B2_2084;
const IOCTL_EXECUTE: u32 = 0xA1B2_2104;
const IOCTL_VERSION: u32 = 0xA1B2_2184;
/// Function names are passed in a fixed, NUL-terminated 32-byte field.
const NAME_LEN: usize = 32;

/// The mutex every SMBus tool on Windows agrees on.
const SMBUS_MUTEX: &str = r"Global\Access_SMBUS.HTP.Method";
const MUTEX_TIMEOUT: Duration = Duration::from_millis(100);

/// Linux-compatible SMBus protocol numbers used by the module.
const SIZE_BYTE_DATA: u64 = 2;
const SIZE_BLOCK_DATA: u64 = 5;
const BLOCK_MAX: usize = 32;

struct Handle(HANDLE);

// SAFETY: kernel object handles are process-wide and usable from any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned, valid handle.
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

fn last_error() -> Error {
    Error::Io(io::Error::last_os_error())
}

/// SHA-256, used to pin the exact PawnIO module Glint was reviewed with.
pub fn sha256(data: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    let len = u32::try_from(data.len()).map_err(|_| Error::protocol("input too large"))?;
    // SAFETY: input and output buffers are valid for the given lengths.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), len, out.as_mut_ptr(), 32) };
    if status != 0 {
        return Err(Error::protocol(format!("BCryptHash failed ({status:#x})")));
    }
    Ok(out)
}

/// An open PawnIO handle with one loaded module.
pub struct PawnIo {
    device: Handle,
}

impl PawnIo {
    /// Opens the driver and loads `module` into a fresh sandbox.
    pub fn open(module: &[u8]) -> Result<Self> {
        let path = wide(DEVICE_PATH);
        // SAFETY: `path` is NUL-terminated and outlives the call.
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            // SAFETY: trivially safe.
            return Err(match unsafe { GetLastError() } {
                ERROR_FILE_NOT_FOUND => Error::Unsupported("the PawnIO driver is not installed".into()),
                ERROR_ACCESS_DENIED => Error::Unsupported("PawnIO requires administrator rights".into()),
                e => Error::Io(io::Error::from_raw_os_error(e as i32)),
            });
        }
        let pio = Self { device: Handle(h) };
        let len = u32::try_from(module.len()).map_err(|_| Error::protocol("module too large"))?;
        // SAFETY: input buffer valid for `len` bytes, no output.
        pio.ioctl(IOCTL_LOAD_BINARY, module.as_ptr(), len, null_mut(), 0)?;
        Ok(pio)
    }

    /// Driver version as `(major << 16) | (minor << 8) | patch`.
    pub fn version(&self) -> Result<u32> {
        let mut v = 0u32;
        self.ioctl(IOCTL_VERSION, null(), 0, (&mut v as *mut u32).cast(), 4)?;
        Ok(v)
    }

    /// Calls a module function with `input` cells, filling `output` cells.
    pub fn execute(&self, name: &str, input: &[u64], output: &mut [u64]) -> Result<()> {
        if name.len() >= NAME_LEN {
            return Err(Error::protocol("function name too long"));
        }
        let mut buf = [0u8; NAME_LEN + 9 * 8];
        if input.len() > 9 {
            return Err(Error::protocol("too many arguments"));
        }
        buf[..name.len()].copy_from_slice(name.as_bytes());
        for (i, v) in input.iter().enumerate() {
            buf[NAME_LEN + i * 8..NAME_LEN + i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        let in_len = (NAME_LEN + input.len() * 8) as u32;
        let out_len = (output.len() * 8) as u32;
        self.ioctl(IOCTL_EXECUTE, buf.as_ptr(), in_len, output.as_mut_ptr().cast(), out_len)
    }

    fn ioctl(&self, code: u32, input: *const u8, in_len: u32, output: *mut u8, out_len: u32) -> Result<()> {
        let mut returned = 0u32;
        // SAFETY: callers pass buffers valid for the stated lengths; the call is
        // synchronous (handle opened without FILE_FLAG_OVERLAPPED).
        let ok = unsafe {
            DeviceIoControl(
                self.device.0,
                code,
                input.cast(),
                in_len,
                output.cast(),
                out_len,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(last_error());
        }
        Ok(())
    }
}

/// PCI identity of the SMBus controller found by the module.
#[derive(Clone, Copy, Debug)]
pub struct Identity {
    pub vendor: u16,
    pub device: u16,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
}

/// The chipset SMBus, restricted by [`policy`].
pub struct I801 {
    pio: PawnIo,
    mutex: Handle,
}

impl I801 {
    /// `module` is the `SmbusI801` PawnIO module binary.
    pub fn open(module: &[u8]) -> Result<Self> {
        let pio = PawnIo::open(module)?;
        Ok(Self { pio, mutex: shared_mutex()? })
    }

    pub fn driver_version(&self) -> Result<u32> {
        self.pio.version()
    }

    pub fn identity(&self) -> Result<Identity> {
        let mut out = [0u64; 3];
        self.pio.execute("ioctl_identity", &[], &mut out)?;
        let ids = out[2];
        Ok(Identity {
            vendor: ids as u16,
            device: (ids >> 16) as u16,
            subsystem_vendor: (ids >> 32) as u16,
            subsystem_device: (ids >> 48) as u16,
        })
    }

    /// Whether the chipset itself blocks writes to the SPD EEPROMs (SPD_WD).
    pub fn spd_write_protected(&self) -> Result<bool> {
        let mut out = [0u64; 1];
        self.pio.execute("ioctl_write_protection", &[], &mut out)?;
        Ok(out[0] != 0)
    }

    fn xfer(&mut self, access: Access, addr: u8, cmd: u8, size: u64, data: &[u64; 5]) -> Result<[u64; 5]> {
        policy::check(access, addr, cmd)?;
        let _lock = BusLock::acquire(&self.mutex)?;
        let read = u64::from(access == Access::Read);
        let input = [u64::from(addr), read, u64::from(cmd), size, data[0], data[1], data[2], data[3], data[4]];
        let mut out = [0u64; 5];
        self.pio.execute("ioctl_smbus_xfer", &input, &mut out)?;
        Ok(out)
    }
}

impl Smbus for I801 {
    fn read_byte_data(&mut self, addr: u8, cmd: u8) -> Result<u8> {
        Ok(self.xfer(Access::Read, addr, cmd, SIZE_BYTE_DATA, &[0; 5])?[0] as u8)
    }

    fn write_byte_data(&mut self, addr: u8, cmd: u8, value: u8) -> Result<()> {
        self.xfer(Access::Write, addr, cmd, SIZE_BYTE_DATA, &[u64::from(value), 0, 0, 0, 0]).map(drop)
    }

    fn write_block_data(&mut self, addr: u8, cmd: u8, data: &[u8]) -> Result<()> {
        if data.is_empty() || data.len() > BLOCK_MAX {
            return Err(Error::protocol(format!("SMBus block of {} bytes", data.len())));
        }
        self.xfer(Access::Write, addr, cmd, SIZE_BLOCK_DATA, &pack_block(data)).map(drop)
    }
}

/// The module's block layout: byte stream `[len, data...]`, little-endian, 8
/// bytes per cell.
fn pack_block(data: &[u8]) -> [u64; 5] {
    let mut cells = [0u64; 5];
    for (i, &b) in once(&(data.len() as u8)).chain(data).enumerate() {
        cells[i / 8] |= u64::from(b) << ((i % 8) * 8);
    }
    cells
}

/// Opens (or creates) the SMBus mutex shared with other tools.
///
/// Created by a SYSTEM service with the default security, the mutex would be
/// unusable by tools running as a mere administrator (HWiNFO...), which would
/// then lose their SMBus coordination. So it gets an explicit DACL: full
/// control for SYSTEM and administrators, wait/release for any signed-in
/// user. Only the rights needed to wait and release are requested.
fn shared_mutex() -> Result<Handle> {
    const SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x100001;;;AU)";
    let sddl = wide(SDDL);
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: valid SDDL; `sd` is freed with LocalFree below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut())
    } == 0
    {
        return Err(last_error());
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let name = wide(SMBUS_MUTEX);
    // SAFETY: valid attributes and name; not initially owned.
    let m = unsafe { CreateMutexExW(&sa, name.as_ptr(), 0, SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE) };
    let err = last_error();
    // SAFETY: allocated by ConvertStringSecurityDescriptor...; no longer used.
    unsafe { LocalFree(sd) };
    if m.is_null() {
        return Err(err);
    }
    Ok(Handle(m))
}

/// Holds the system-wide SMBus mutex.
struct BusLock<'a>(&'a Handle);

impl<'a> BusLock<'a> {
    fn acquire(m: &'a Handle) -> Result<Self> {
        // SAFETY: valid mutex handle.
        match unsafe { WaitForSingleObject(m.0, MUTEX_TIMEOUT.as_millis() as u32) } {
            // An abandoned mutex is still acquired; its previous owner died.
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(m)),
            WAIT_TIMEOUT => Err(Error::Timeout),
            _ => Err(last_error()),
        }
    }
}

impl Drop for BusLock<'_> {
    fn drop(&mut self) {
        // SAFETY: we own the mutex (acquired above on this thread).
        unsafe { ReleaseMutex(self.0 .0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_packing() {
        let data: Vec<u8> = (1..=32).collect();
        let cells = pack_block(&data);
        assert_eq!(cells[0] & 0xFF, 32, "length first");
        assert_eq!((cells[0] >> 8) & 0xFF, 1);
        assert_eq!(cells[4] & 0xFF, 32, "byte 32 of the stream is the last data byte");
        assert_eq!(pack_block(&[0xAB]), [0xAB01, 0, 0, 0, 0]);
    }

    #[test]
    fn sha256_known_vector() {
        let h = sha256(b"abc").unwrap();
        assert_eq!(h[..4], [0xba, 0x78, 0x16, 0xbf]);
    }
}
