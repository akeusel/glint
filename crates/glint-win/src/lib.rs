//! Win32 plumbing shared by `Glint-Setup.exe` and `uninstall.exe`.
//!
//! Every location comes from the shell (known folders), never from
//! environment variables, which another process could have tampered with.

#![cfg(windows)]

use std::ffi::OsString;
use std::io;
use std::iter::once;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use glint_core::app;
use glint_core::i18n::{Lang, Language};
use glint_core::ram_proto::SERVICE_NAME;
use windows_sys::core::{GUID, PWSTR};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, S_OK};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, INFINITE,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_Programs, FOLDERID_RoamingAppData,
    FOLDERID_UserProgramFiles, SHGetKnownFolderPath, ShellExecuteExW, KF_FLAG_DONT_VERIFY, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, RegisterWindowMessageW, SW_HIDE};

/// `DELETE` standard access right.
const DELETE: u32 = 0x0001_0000;
/// Service of the PawnIO driver the RAM service depends on.
const PAWNIO_SERVICE: &str = "PawnIO";
/// Argument of the elevated helper (installer and uninstaller) that removes
/// the RAM service.
pub const REMOVE_RAM_SERVICE_FLAG: &str = "--remove-ram-service";

/// DLLs loaded at run time come from System32 only: the installer runs from
/// the Downloads folder and the uninstaller's copy from `%TEMP%`, where
/// anybody could have dropped a `version.dll`.
pub fn restrict_dll_search() {
    use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
    // SAFETY: process-wide flag, set before any dynamic load.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

/// NUL-terminated UTF-16 of a path.
pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(once(0)).collect()
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut p: PWSTR = null_mut();
    // DONT_VERIFY: the path even if the folder does not exist yet; on a new
    // PC, %LOCALAPPDATA%\Programs only appears with the first per-user app.
    // SAFETY: out-parameter; the string is freed with CoTaskMemFree.
    let hr = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, null_mut(), &mut p) };
    let path = (hr == S_OK).then(|| {
        // SAFETY: SHGetKnownFolderPath returns a NUL-terminated string.
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(p, len) }))
    });
    // SAFETY: allocated by the shell (null is accepted).
    unsafe { CoTaskMemFree(p.cast()) };
    path
}

/// Every location Glint uses.
pub struct Paths {
    /// `%LOCALAPPDATA%\Programs\Glint`: the app, per user, no admin rights.
    pub install: Option<PathBuf>,
    /// `%APPDATA%\Glint`: settings, device inventory, log.
    pub data: Option<PathBuf>,
    /// Start-menu `Programs` folder.
    pub programs: Option<PathBuf>,
    /// `C:\Program Files\Glint`: the RAM service, writable by administrators only.
    pub service: Option<PathBuf>,
}

impl Paths {
    /// `winget.exe`, by full path, if the App Installer is present.
    pub fn winget() -> Option<PathBuf> {
        known_folder(&FOLDERID_LocalAppData).map(|p| p.join(r"Microsoft\WindowsApps\winget.exe")).filter(|p| p.exists())
    }

    pub fn resolve() -> Self {
        Self {
            install: known_folder(&FOLDERID_UserProgramFiles).map(|p| p.join(app::DIR_NAME)),
            data: known_folder(&FOLDERID_RoamingAppData).map(|p| p.join(app::DIR_NAME)),
            programs: known_folder(&FOLDERID_Programs),
            service: known_folder(&FOLDERID_ProgramFiles).map(|p| p.join(app::DIR_NAME)),
        }
    }
}

/// The language the user chose in Glint (`config.toml`), else Windows'.
pub fn lang(data: Option<&Path>) -> Lang {
    const MAX_CONFIG: u64 = 1 << 20;
    let choice = data
        .map(|d| d.join("config.toml"))
        .filter(|f| std::fs::metadata(f).is_ok_and(|m| m.len() <= MAX_CONFIG))
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map_or(Language::System, |text| Language::from_config_text(&text));
    // SAFETY: no arguments.
    choice.resolve(Lang::from_langid(unsafe { GetUserDefaultUILanguage() }))
}

// -------------------------------------------------------------- processes --

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: owned, valid handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// Asks the tray to quit (it hands lighting back to the firmware), then ends
/// whatever still runs from the install folder (e.g. the settings window).
pub fn stop_glint(install: Option<&Path>) {
    let class = wide(app::TRAY_CLASS);
    let quit = wide(app::QUIT_MESSAGE);
    // SAFETY: NUL-terminated strings; posting a registered message is harmless.
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, RegisterWindowMessageW(quit.as_ptr()), 0, 0);
        }
    }
    let Some(install) = install else { return };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let running = processes_in(install);
        if running.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            for h in running {
                // SAFETY: handle opened with PROCESS_TERMINATE.
                unsafe {
                    TerminateProcess(h.0, 0);
                    WaitForSingleObject(h.0, 2000);
                }
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Processes whose executable lives under `dir` (this one excluded).
fn processes_in(dir: &Path) -> Vec<Owned> {
    let me = std::process::id();
    let prefix = dir.to_string_lossy().to_lowercase();
    let mut out = Vec::new();
    // SAFETY: snapshot handle closed by `Owned`; entries are plain data.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let snap = Owned(snap);
        let mut e: PROCESSENTRY32W = zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap.0, &mut e);
        while ok != 0 {
            if e.th32ProcessID != me {
                let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
                let h = OpenProcess(access, 0, e.th32ProcessID);
                if !h.is_null() {
                    let h = Owned(h);
                    let mut buf = [0u16; 1024];
                    let mut len = buf.len() as u32;
                    if QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0 {
                        let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
                        if path.starts_with(&prefix) && path[prefix.len()..].starts_with('\\') {
                            out.push(h);
                        }
                    }
                }
            }
            ok = Process32NextW(snap.0, &mut e);
        }
    }
    out
}

/// How an elevated helper ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevated {
    /// Ran and returned this exit code.
    Exited(u32),
    /// The user declined the UAC prompt (or it could not be shown).
    Declined,
}

/// Runs this exe elevated with `args` and waits for it.
///
/// The exe may live in a folder the user can write to (Downloads, `%TEMP%`):
/// it is held open without write or delete sharing until the elevated process
/// has ended, so nothing can swap it between the prompt and the start.
pub fn run_elevated(args: &str) -> Elevated {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let Ok(me) = std::env::current_exe() else { return Elevated::Declined };
    let Ok(_lock) = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&me) else {
        return Elevated::Declined;
    };
    let file = wide_path(&me);
    let verb = wide("runas");
    let params = wide(args);
    // SAFETY: plain data; strings outlive the call.
    let mut sei: SHELLEXECUTEINFOW = unsafe { zeroed() };
    sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    sei.lpVerb = verb.as_ptr();
    sei.lpFile = file.as_ptr();
    sei.lpParameters = params.as_ptr();
    sei.nShow = SW_HIDE;
    // SAFETY: `sei` is initialized; the process handle is closed by `Owned`.
    unsafe {
        if ShellExecuteExW(&mut sei) == 0 || sei.hProcess.is_null() {
            return Elevated::Declined;
        }
        let process = Owned(sei.hProcess);
        // The helpers end on their own (bounded service stop, file writes).
        WaitForSingleObject(process.0, INFINITE);
        let mut code = 1u32;
        GetExitCodeProcess(process.0, &mut code);
        Elevated::Exited(code)
    }
}

// ---------------------------------------------------------------- service --

/// An owned Service Control Manager or service handle.
pub struct Sc(SC_HANDLE);

impl Sc {
    /// Opens the local Service Control Manager.
    pub fn open(access: u32) -> Option<Self> {
        // SAFETY: local SCM, default database.
        let h = unsafe { OpenSCManagerW(null(), null(), access) };
        Self::own(h)
    }

    /// Takes ownership of a handle from `OpenSCManagerW`, `OpenServiceW` or
    /// `CreateServiceW`; `None` if it is null.
    pub fn own(h: SC_HANDLE) -> Option<Self> {
        (!h.is_null()).then_some(Self(h))
    }

    /// The raw handle, for calls this type does not wrap.
    pub fn raw(&self) -> SC_HANDLE {
        self.0
    }

    /// Opens one service through this SCM handle.
    pub fn service(&self, name: &str, access: u32) -> Option<Sc> {
        let name = wide(name);
        // SAFETY: valid SCM handle and name.
        Self::own(unsafe { OpenServiceW(self.0, name.as_ptr(), access) })
    }

    /// Stops this service and waits (up to 10 s) until it has.
    pub fn stop(&self) {
        // SAFETY: valid service handle; `status` is an out-parameter.
        unsafe {
            let mut status: SERVICE_STATUS = zeroed();
            ControlService(self.0, SERVICE_CONTROL_STOP, &mut status);
            let deadline = Instant::now() + Duration::from_secs(10);
            while QueryServiceStatus(self.0, &mut status) != 0
                && status.dwCurrentState != SERVICE_STOPPED
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: owned SCM/service handle.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn service_exists(name: &str) -> bool {
    Sc::open(SC_MANAGER_CONNECT).and_then(|scm| scm.service(name, SERVICE_QUERY_STATUS)).is_some()
}

/// Whether Glint's RAM service is installed.
pub fn ram_service_installed() -> bool {
    service_exists(SERVICE_NAME)
}

/// Whether the PawnIO driver, which the RAM service needs, is installed.
pub fn pawnio_installed() -> bool {
    service_exists(PAWNIO_SERVICE)
}

/// Elevated: stops and deletes the RAM service, then its folder in Program Files.
pub fn remove_ram_service() -> bool {
    let Some(scm) = Sc::open(SC_MANAGER_CONNECT) else { return false };
    if let Some(svc) = scm.service(SERVICE_NAME, SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE) {
        svc.stop();
        // SAFETY: valid service handle.
        if unsafe { DeleteService(svc.0) } == 0 {
            return false;
        }
    }
    let Some(dir) = Paths::resolve().service else { return false };
    remove_dir_patiently(&dir)
}

/// Removes `dir` and its content, retrying for a few seconds: the exes that
/// just exited may hold their files for a moment.
pub fn remove_dir_patiently(dir: &Path) -> bool {
    for _ in 0..20 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return true,
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    false
}

// --------------------------------------------------------------- registry --

fn check(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// Reads a `REG_SZ` value under `HKEY_CURRENT_USER`.
pub fn reg_string(key: &str, value: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(value));
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: valid strings and buffer; `size` is in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (status == 0).then(|| {
        let len = (size as usize / 2).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
    })
}

/// Writes a `REG_SZ` value under `HKEY_CURRENT_USER`, creating the key.
pub fn reg_set_string(key: &str, value: &str, data: &str) -> io::Result<()> {
    let (key, value, data) = (wide(key), wide(value), wide(data));
    // SAFETY: valid strings; the size includes the terminating NUL.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    })
}

/// Writes a `REG_DWORD` value under `HKEY_CURRENT_USER`, creating the key.
pub fn reg_set_dword(key: &str, value: &str, data: u32) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: valid strings; `data` outlives the call.
    check(unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_DWORD, (&data as *const u32).cast(), 4)
    })
}

/// Deletes a value under `HKEY_CURRENT_USER` (a missing one is fine).
pub fn reg_delete_value(key: &str, value: &str) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: NUL-terminated strings.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => check(status),
    }
}

/// The version recorded in the "Installed apps" entry, if Glint is installed.
pub fn installed_version() -> Option<String> {
    reg_string(app::UNINSTALL_KEY, "DisplayVersion")
}

/// Whether Glint starts with Windows.
pub fn autostart_enabled() -> bool {
    reg_string(app::RUN_KEY, app::RUN_VALUE).is_some()
}

/// Removes the autostart and "Installed apps" entries and the shortcut.
pub fn remove_registration(programs: Option<&Path>) {
    let _ = reg_delete_value(app::RUN_KEY, app::RUN_VALUE);
    let uninstall_key = wide(app::UNINSTALL_KEY);
    // SAFETY: NUL-terminated string; a missing key is not an error here.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, uninstall_key.as_ptr()) };
    if let Some(p) = programs {
        let _ = std::fs::remove_file(p.join(app::SHORTCUT_NAME));
    }
}

// ----------------------------------------------------------------- hashing --

/// SHA-256 of `data` (Windows CNG).
pub fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let len = u32::try_from(data.len()).map_err(|_| io::Error::other("input too large"))?;
    let mut out = [0u8; 32];
    // SAFETY: input and output buffers are valid for the given lengths.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), len, out.as_mut_ptr(), 32) };
    if status != 0 {
        return Err(io::Error::other(format!("BCryptHash failed ({status:#x})")));
    }
    Ok(out)
}

/// Lower-case hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sha256_matches_the_standard_vector() {
        let h = super::sha256(b"abc").unwrap();
        assert_eq!(super::hex(&h), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
