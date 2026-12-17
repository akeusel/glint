//! The elevated half of the installer: installs or updates the RAM service.
//!
//! Runs as `Glint-Setup.exe --install-ram-service` after a UAC prompt, takes
//! no other argument and reads nothing but its own payload. What it sets up
//! matches the hardening the service was reviewed with:
//!
//! * `C:\Program Files\Glint`: writable by administrators only, since a
//!   service must never run from a folder a normal user can modify;
//! * the PawnIO module checked against the pinned SHA-256 (the service checks
//!   it again every time it starts);
//! * quoted binary path, restart on failure, only two privileges, its own
//!   service SID.

use std::io;
use std::mem::zeroed;
use std::path::Path;
use std::ptr::{null, null_mut};

use glint_core::ram_proto::SERVICE_NAME;
use glint_win::{wide, Paths, Sc};
use windows_sys::Win32::Foundation::ERROR_SERVICE_ALREADY_RUNNING;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CreateServiceW, StartServiceW, SC_ACTION, SC_ACTION_NONE,
    SC_ACTION_RESTART, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
    SERVICE_CONFIG_SERVICE_SID_INFO, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW,
    SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_SID_INFO, SERVICE_WIN32_OWN_PROCESS,
};

use crate::payload;

pub const INSTALL_FLAG: &str = "--install-ram-service";

/// Exit codes of the elevated helper, so the window can say what went wrong.
pub mod code {
    pub const OK: u32 = 0;
    pub const FAILED: u32 = 1;
    pub const NO_PAWNIO: u32 = 2;
    pub const BAD_MODULE: u32 = 3;
}

const DISPLAY_NAME: &str = "Glint RAM";
const DESCRIPTION: &str = "RAM lighting for Glint. The only privileged part of Glint; no network access.";
const PRIVILEGES: &str = "SeChangeNotifyPrivilege\0SeCreateGlobalPrivilege\0";
const SERVICE_SID_TYPE_UNRESTRICTED: u32 = 1;
const EXE: &str = "glint-ramd.exe";
const MODULE: &str = "SmbusI801.bin";
const MODULE_SHA256: &str = include_str!("../../../third_party/pawnio/SmbusI801.bin.sha256");

/// Installs or updates the service. Returns one of [`code`].
pub fn install() -> u32 {
    if !glint_win::pawnio_installed() {
        return code::NO_PAWNIO;
    }
    let (Ok(exe), Ok(module)) = (payload::RAM_SERVICE.unpack(), payload::PAWNIO_MODULE.unpack()) else {
        return code::BAD_MODULE;
    };
    let Ok(digest) = glint_win::sha256(&module).map(|d| glint_win::hex(&d)) else {
        return code::BAD_MODULE;
    };
    if !MODULE_SHA256.trim().eq_ignore_ascii_case(&digest) {
        return code::BAD_MODULE;
    }
    match setup(&exe, &module) {
        Ok(()) => code::OK,
        Err(_) => code::FAILED,
    }
}

fn setup(exe: &[u8], module: &[u8]) -> io::Result<()> {
    let dir = Paths::resolve().service.ok_or_else(|| io::Error::other("no Program Files folder"))?;
    let scm = Sc::open(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE).ok_or_else(io::Error::last_os_error)?;

    // An existing service is stopped and reconfigured, never deleted and
    // recreated: a deleted service lingers until every handle to it closes.
    let existing = scm.service(SERVICE_NAME, SERVICE_ALL_ACCESS);
    if let Some(svc) = &existing {
        svc.stop();
    }
    let result = update(&scm, existing, &dir, exe, module);
    if result.is_err() {
        // Whatever failed, never leave a previously working service stopped.
        if let Some(svc) = scm.service(SERVICE_NAME, SERVICE_ALL_ACCESS) {
            // SAFETY: valid service handle, no arguments.
            unsafe { StartServiceW(svc.raw(), 0, null()) };
        }
    }
    result
}

/// Writes the files, then creates or reconfigures the service and starts it.
fn update(scm: &Sc, existing: Option<Sc>, dir: &Path, exe: &[u8], module: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    write_patiently(&dir.join(EXE), exe)?;
    write_patiently(&dir.join(MODULE), module)?;

    let path = wide(&format!("\"{}\"", dir.join(EXE).display()));
    let display = wide(DISPLAY_NAME);
    let svc = match existing {
        Some(svc) => {
            // SAFETY: valid service handle; null leaves a setting unchanged.
            let ok = unsafe {
                ChangeServiceConfigW(
                    svc.raw(),
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    path.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    display.as_ptr(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            svc
        }
        None => {
            let name = wide(SERVICE_NAME);
            // SAFETY: valid SCM handle and strings; LocalSystem account.
            let h = unsafe {
                CreateServiceW(
                    scm.raw(),
                    name.as_ptr(),
                    display.as_ptr(),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    path.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                )
            };
            Sc::own(h).ok_or_else(io::Error::last_os_error)?
        }
    };
    configure(&svc)?;

    // SAFETY: valid service handle, no arguments.
    if unsafe { StartServiceW(svc.raw(), 0, null()) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_SERVICE_ALREADY_RUNNING as i32) {
            return Err(e);
        }
    }
    Ok(())
}

/// Description, restart on failure, minimal privileges, own service SID.
fn configure(svc: &Sc) -> io::Result<()> {
    let h = svc.raw();
    let mut description = wide(DESCRIPTION);
    let desc = SERVICE_DESCRIPTIONW { lpDescription: description.as_mut_ptr() };

    let mut actions = [
        SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5_000 },
        SC_ACTION { Type: SC_ACTION_RESTART, Delay: 30_000 },
        SC_ACTION { Type: SC_ACTION_NONE, Delay: 0 },
    ];
    // SAFETY: plain data.
    let mut failure: SERVICE_FAILURE_ACTIONSW = unsafe { zeroed() };
    failure.dwResetPeriod = 86_400;
    failure.cActions = actions.len() as u32;
    failure.lpsaActions = actions.as_mut_ptr();

    let mut privileges = wide(PRIVILEGES); // double NUL-terminated list
    let privs = SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: privileges.as_mut_ptr() };
    let sid = SERVICE_SID_INFO { dwServiceSidType: SERVICE_SID_TYPE_UNRESTRICTED };

    let settings: [(u32, *const std::ffi::c_void); 4] = [
        (SERVICE_CONFIG_DESCRIPTION, (&desc as *const SERVICE_DESCRIPTIONW).cast()),
        (SERVICE_CONFIG_FAILURE_ACTIONS, (&failure as *const SERVICE_FAILURE_ACTIONSW).cast()),
        (SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, (&privs as *const SERVICE_REQUIRED_PRIVILEGES_INFOW).cast()),
        (SERVICE_CONFIG_SERVICE_SID_INFO, (&sid as *const SERVICE_SID_INFO).cast()),
    ];
    for (level, info) in settings {
        // SAFETY: valid handle; each structure matches its level and every
        // buffer it points to outlives the call.
        if unsafe { ChangeServiceConfig2W(h, level, info) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Writes `data` to `path` through a temporary file, retrying for a few
/// seconds: the service's exe may stay locked a moment after it stopped.
fn write_patiently(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, data)?;
    let mut last = None;
    for _ in 0..40 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = std::fs::remove_file(&tmp);
    Err(last.unwrap_or_else(|| io::Error::other("rename failed")))
}
