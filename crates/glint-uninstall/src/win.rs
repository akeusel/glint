//! Win32 plumbing for the uninstaller.

use std::ffi::OsString;
use std::iter::once;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use glint_core::app;
use glint_core::i18n::{Lang, Language};
use glint_core::ram_proto::SERVICE_NAME;
use windows_sys::core::{GUID, PWSTR};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, MAX_PATH, S_OK};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, RegDeleteTreeW, HKEY_CURRENT_USER};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDCBF_CANCEL_BUTTON, TDCBF_OK_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_VERIFICATION_FLAG_CHECKED,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_Programs, FOLDERID_RoamingAppData, FOLDERID_UserProgramFiles, SHGetKnownFolderPath,
    ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, RegisterWindowMessageW, SW_HIDE};

/// Argument of the elevated helper that removes the RAM service.
pub const REMOVE_SERVICE_FLAG: &str = "--remove-ram-service";
/// `DELETE` standard access right.
const DELETE: u32 = 0x0001_0000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ID_UNINSTALL: i32 = 100;

/// DLLs loaded at run time come from System32 only (the temporary copy runs
/// from `%TEMP%`).
pub fn restrict_dll_search() {
    use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
    // SAFETY: process-wide flag, set before any dynamic load.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut p: PWSTR = null_mut();
    // SAFETY: out-parameter; the string is freed with CoTaskMemFree.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut p) };
    let path = (hr == S_OK).then(|| {
        // SAFETY: SHGetKnownFolderPath returns a NUL-terminated string.
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(p, len) }))
    });
    // SAFETY: allocated by the shell (null is accepted).
    unsafe { CoTaskMemFree(p.cast()) };
    path
}

/// Every location Glint uses, from the shell (never from environment
/// variables, which another process could have tampered with).
pub struct Paths {
    /// `%LOCALAPPDATA%\Programs\Glint`.
    pub install: Option<PathBuf>,
    /// `%APPDATA%\Glint`.
    pub data: Option<PathBuf>,
    /// Start-menu `Programs` folder.
    pub programs: Option<PathBuf>,
}

impl Paths {
    pub fn resolve() -> Self {
        Self {
            install: known_folder(&FOLDERID_UserProgramFiles).map(|p| p.join(app::DIR_NAME)),
            data: known_folder(&FOLDERID_RoamingAppData).map(|p| p.join(app::DIR_NAME)),
            programs: known_folder(&FOLDERID_Programs),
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

// ---------------------------------------------------------------- dialogs --

struct Dialog<'a> {
    instruction: &'a str,
    content: &'a str,
    /// Custom primary button (`None`: a single OK button).
    action: Option<&'a str>,
    checkbox: Option<(&'a str, bool)>,
}

/// Shows a task dialog with Glint's icon. Returns (button id, checkbox state).
fn task_dialog(d: &Dialog<'_>) -> (i32, bool) {
    let title = wide("Glint");
    let instruction = wide(d.instruction);
    let content = wide(d.content);
    let action = d.action.map(wide);
    let check = d.checkbox.map(|(t, _)| wide(t));
    let buttons: Vec<TASKDIALOG_BUTTON> =
        action.iter().map(|a| TASKDIALOG_BUTTON { nButtonID: ID_UNINSTALL, pszButtonText: a.as_ptr() }).collect();

    // SAFETY: plain data; every pointer set below outlives the call.
    let mut cfg: TASKDIALOGCONFIG = unsafe { zeroed() };
    cfg.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
    // SAFETY: handle of this exe, which carries the icon resource 1.
    cfg.hInstance = unsafe { GetModuleHandleW(null()) };
    cfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
    if d.checkbox.is_some_and(|(_, on)| on) {
        cfg.dwFlags |= TDF_VERIFICATION_FLAG_CHECKED;
    }
    cfg.dwCommonButtons = if action.is_some() { TDCBF_CANCEL_BUTTON } else { TDCBF_OK_BUTTON };
    cfg.pszWindowTitle = title.as_ptr();
    cfg.Anonymous1.pszMainIcon = 1 as _; // MAKEINTRESOURCE(1): the app icon
    cfg.pszMainInstruction = instruction.as_ptr();
    cfg.pszContent = content.as_ptr();
    cfg.cButtons = buttons.len() as u32;
    cfg.pButtons = buttons.as_ptr();
    cfg.nDefaultButton = if action.is_some() { ID_UNINSTALL } else { 0 };
    cfg.pszVerificationText = check.as_ref().map_or(null(), |c| c.as_ptr());

    let (mut button, mut checked) = (0i32, 0i32);
    // SAFETY: `cfg` is fully initialized; out-parameters are valid.
    let hr = unsafe { TaskDialogIndirect(&cfg, &mut button, null_mut(), &mut checked) };
    if hr != S_OK {
        return (0, false);
    }
    (button, checked != 0)
}

/// Asks for confirmation. `Some(purge)` to proceed, `None` if cancelled.
pub fn confirm(l: Lang, service: bool, purge: bool) -> Option<bool> {
    let mut content = String::from(l.tr(
        "Glint will be removed from this computer. Your devices' lighting will go back to its original settings.",
        "Glint sera supprimé de cet ordinateur. L'éclairage de vos appareils reviendra à ses réglages d'origine.",
    ));
    if service {
        content.push_str(l.tr(
            "\n\nThe RAM lighting service will be removed as well: Windows will ask for permission.",
            "\n\nLe service d'éclairage de la RAM sera aussi retiré : Windows demandera une autorisation.",
        ));
    }
    let (button, purge) = task_dialog(&Dialog {
        instruction: l.tr("Uninstall Glint?", "Désinstaller Glint ?"),
        content: &content,
        action: Some(l.tr("Uninstall", "Désinstaller")),
        checkbox: Some((
            l.tr("Also delete my settings (colors, effects)", "Supprimer aussi mes réglages (couleurs, effets)"),
            purge,
        )),
    });
    (button == ID_UNINSTALL).then_some(purge)
}

pub fn done(l: Lang, problems: &[&str]) {
    let (instruction, content) = if problems.is_empty() {
        (
            l.tr("Glint has been uninstalled.", "Glint a été désinstallé."),
            String::from(l.tr("Thank you for using Glint.", "Merci d'avoir utilisé Glint.")),
        )
    } else {
        (
            l.tr("Glint was uninstalled, with some issues.", "Glint a été désinstallé, avec des réserves."),
            problems.join("\n"),
        )
    };
    task_dialog(&Dialog { instruction, content: &content, action: None, checkbox: None });
}

// -------------------------------------------------------------- processes --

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

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: owned, valid handle.
        unsafe { CloseHandle(self.0) };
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

/// Runs this exe elevated with `arg` and waits for it. False if refused or failed.
pub fn run_elevated(arg: &str) -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let file = wide(&me.to_string_lossy());
    let verb = wide("runas");
    let params = wide(arg);
    // SAFETY: plain data; strings outlive the call.
    let mut sei: SHELLEXECUTEINFOW = unsafe { zeroed() };
    sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    sei.lpVerb = verb.as_ptr();
    sei.lpFile = file.as_ptr();
    sei.lpParameters = params.as_ptr();
    sei.nShow = SW_HIDE;
    // SAFETY: `sei` is initialized; the process handle is closed below.
    unsafe {
        if ShellExecuteExW(&mut sei) == 0 || sei.hProcess.is_null() {
            return false; // includes "the user said no"
        }
        let process = Owned(sei.hProcess);
        WaitForSingleObject(process.0, 60_000);
        let mut code = 1u32;
        GetExitCodeProcess(process.0, &mut code);
        code == 0
    }
}

// ---------------------------------------------------------------- service --

struct Sc(isize);

impl Sc {
    fn open(access: u32) -> Option<Self> {
        // SAFETY: local SCM, default database.
        let h = unsafe { OpenSCManagerW(null(), null(), access) };
        (!h.is_null()).then(|| Self(h as isize))
    }

    fn service(&self, access: u32) -> Option<Sc> {
        let name = wide(SERVICE_NAME);
        // SAFETY: valid SCM handle and name.
        let h = unsafe { OpenServiceW(self.0 as _, name.as_ptr(), access) };
        (!h.is_null()).then(|| Sc(h as isize))
    }
}

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: owned SCM/service handle.
        unsafe { CloseServiceHandle(self.0 as _) };
    }
}

pub fn ram_service_installed() -> bool {
    Sc::open(SC_MANAGER_CONNECT).and_then(|scm| scm.service(SERVICE_QUERY_STATUS)).is_some()
}

/// Elevated: stops and deletes the RAM service, then its folder in Program Files.
pub fn remove_ram_service() -> bool {
    let Some(scm) = Sc::open(SC_MANAGER_CONNECT) else { return false };
    if let Some(svc) = scm.service(SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE) {
        // SAFETY: valid service handle; `status` is an out-parameter.
        unsafe {
            let mut status: SERVICE_STATUS = zeroed();
            ControlService(svc.0 as _, SERVICE_CONTROL_STOP, &mut status);
            let deadline = Instant::now() + Duration::from_secs(10);
            while QueryServiceStatus(svc.0 as _, &mut status) != 0
                && status.dwCurrentState != SERVICE_STOPPED
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            if DeleteService(svc.0 as _) == 0 {
                return false;
            }
        }
    }
    let Some(dir) = known_folder(&FOLDERID_ProgramFiles).map(|p| p.join(app::DIR_NAME)) else { return false };
    for _ in 0..20 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    false
}

// --------------------------------------------------------------- registry --

/// Removes the autostart and "Installed apps" entries and the shortcut.
pub fn remove_registration(programs: Option<&Path>) {
    let run_key = wide(app::RUN_KEY);
    let run_value = wide(app::RUN_VALUE);
    let uninstall_key = wide(app::UNINSTALL_KEY);
    // SAFETY: NUL-terminated strings; missing keys/values are not an error here.
    unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, run_key.as_ptr(), run_value.as_ptr());
        RegDeleteTreeW(HKEY_CURRENT_USER, uninstall_key.as_ptr());
    }
    if let Some(p) = programs {
        let _ = std::fs::remove_file(p.join(app::SHORTCUT_NAME));
    }
}

// -------------------------------------------------------------- self-delete --

/// Prefix of the private folder the temporary copy runs from.
pub const TEMP_DIR_PREFIX: &str = "glint-uninstall-";

/// A fresh, private folder in `%TEMP%` for the temporary copy. Created by us
/// just now (`create_dir` fails if it exists), so nobody could have planted a
/// DLL next to the exe.
pub fn private_temp_dir() -> Option<PathBuf> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.subsec_nanos();
    let dir = std::env::temp_dir().join(format!("{TEMP_DIR_PREFIX}{}-{nanos:08x}", std::process::id()));
    std::fs::create_dir(&dir).ok()?;
    Some(dir)
}

/// The temporary copy cannot delete itself while it runs: a hidden `cmd`
/// removes it and its folder a moment after it exits.
pub fn delete_self_if_temp() {
    let (Ok(me), Some(tmp)) = (std::env::current_exe(), std::env::temp_dir().canonicalize().ok()) else { return };
    let Some(dir) = me.parent() else { return };
    let ours = dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(TEMP_DIR_PREFIX))
        && dir.canonicalize().is_ok_and(|d| d.parent() == Some(tmp.as_path()));
    if !ours {
        return;
    }
    let mut sys = [0u16; MAX_PATH as usize];
    // SAFETY: buffer of MAX_PATH characters.
    let n = unsafe { GetSystemDirectoryW(sys.as_mut_ptr(), sys.len() as u32) } as usize;
    if n == 0 || n >= sys.len() {
        return;
    }
    let system = PathBuf::from(OsString::from_wide(&sys[..n]));
    let ping = system.join("PING.EXE");
    let script = format!(
        "\"{}\" -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        ping.display(),
        me.display(),
        dir.display()
    );
    let _ = std::process::Command::new(system.join("cmd.exe"))
        .args(["/d", "/c"])
        // cmd strips one outer pair of quotes from a /c line: add it.
        .raw_arg(format!("\"{script}\""))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
