//! Small Win32 helpers: wide strings, registry, single instance, shell, dialogs.

use std::cell::Cell;
use std::io;
use std::iter::once;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr::{null, null_mut};

use glint_core::Rgb;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HWND};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Glint";
const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

/// Copies `s` into a fixed, NUL-terminated UTF-16 buffer (truncating).
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    let max = dst.len().saturating_sub(1);
    for (slot, c) in dst.iter_mut().zip(s.encode_utf16()).take(max) {
        *slot = c;
        n += 1;
    }
    if let Some(end) = dst.get_mut(n) {
        *end = 0;
    }
}

/// Lets a GUI-subsystem exe print to the console it was started from.
pub fn attach_console() {
    // SAFETY: no pointers involved; failure (no parent console) is harmless.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Holds the single-instance mutex for the process lifetime.
pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// `None` if another Glint tray instance is already running in this session.
pub fn single_instance() -> Option<InstanceGuard> {
    let name = wide(r"Local\Glint.SingleInstance.6f1c2a");
    // SAFETY: `name` is NUL-terminated.
    let h = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if h.is_null() {
        return None;
    }
    let guard = InstanceGuard(h);
    (!already).then_some(guard)
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by `open_key`.
        unsafe { RegCloseKey(self.0) };
    }
}

fn open_key(root: HKEY, sub: &str, access: u32) -> io::Result<Key> {
    let mut key: HKEY = null_mut();
    let sub = wide(sub);
    // SAFETY: valid NUL-terminated string and out-pointer.
    let err = unsafe { RegOpenKeyExW(root, sub.as_ptr(), 0, access, &mut key) };
    if err == ERROR_SUCCESS {
        Ok(Key(key))
    } else {
        Err(io::Error::from_raw_os_error(err as i32))
    }
}

fn get_string(key: &Key, name: &str) -> Option<String> {
    let name = wide(name);
    let (mut ty, mut size) = (0u32, 0u32);
    // SAFETY: first call only queries the size; second fills a buffer of that size.
    unsafe {
        if RegQueryValueExW(key.0, name.as_ptr(), null(), &mut ty, null_mut(), &mut size) != ERROR_SUCCESS
            || ty != REG_SZ
        {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut bytes = (buf.len() * 2) as u32;
        if RegQueryValueExW(key.0, name.as_ptr(), null(), &mut ty, buf.as_mut_ptr().cast(), &mut bytes) != ERROR_SUCCESS
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

/// Motherboard model from SMBIOS, e.g. "Z790 AORUS PRO X WIFI7".
pub fn board_name() -> Option<String> {
    let key = open_key(HKEY_LOCAL_MACHINE, BIOS_KEY, KEY_QUERY_VALUE).ok()?;
    get_string(&key, "BaseBoardProduct").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn autostart_command() -> io::Result<String> {
    Ok(format!("\"{}\"", std::env::current_exe()?.display()))
}

pub fn autostart_enabled() -> bool {
    let Ok(key) = open_key(HKEY_CURRENT_USER, RUN_KEY, KEY_QUERY_VALUE) else { return false };
    match (get_string(&key, RUN_VALUE), autostart_command()) {
        (Some(v), Ok(cmd)) => v.eq_ignore_ascii_case(&cmd),
        _ => false,
    }
}

pub fn set_autostart(on: bool) -> io::Result<()> {
    let key = open_key(HKEY_CURRENT_USER, RUN_KEY, KEY_SET_VALUE)?;
    let name = wide(RUN_VALUE);
    // SAFETY: valid key, NUL-terminated strings; data length includes the NUL.
    let err = unsafe {
        if on {
            let data = wide(&autostart_command()?);
            RegSetValueExW(key.0, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
        } else {
            RegDeleteValueW(key.0, name.as_ptr())
        }
    };
    if err == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(err as i32))
    }
}

/// Opens a file with its associated program, falling back to Notepad.
pub fn open_file(path: &Path) {
    let file = wide(&path.to_string_lossy());
    let open = wide("open");
    // SAFETY: all strings are NUL-terminated and outlive the calls.
    unsafe {
        let r = ShellExecuteW(null_mut(), open.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL);
        if r as isize <= 32 {
            let notepad = wide("notepad.exe");
            let arg = wide(&format!("\"{}\"", path.display()));
            ShellExecuteW(null_mut(), open.as_ptr(), notepad.as_ptr(), arg.as_ptr(), null(), SW_SHOWNORMAL);
        }
    }
}

thread_local! {
    /// The 16 "custom colors" slots of the color dialog, kept for the session.
    static CUSTOM_COLORS: Cell<[u32; 16]> = const { Cell::new([0x00FF_FFFF; 16]) };
}

/// Native Windows color picker. `None` if cancelled.
pub fn choose_color(owner: HWND, initial: Rgb) -> Option<Rgb> {
    let mut custom = CUSTOM_COLORS.with(Cell::get);
    // COLORREF is 0x00BBGGRR.
    let to_ref = |c: Rgb| u32::from(c.r) | u32::from(c.g) << 8 | u32::from(c.b) << 16;
    // SAFETY: the struct is fully initialised and `custom` outlives the modal call.
    let picked = unsafe {
        let mut cc: CHOOSECOLORW = zeroed();
        cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = owner;
        cc.rgbResult = to_ref(initial);
        cc.lpCustColors = custom.as_mut_ptr();
        cc.Flags = CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR;
        (ChooseColorW(&mut cc) != 0).then_some(cc.rgbResult)
    };
    CUSTOM_COLORS.with(|c| c.set(custom));
    picked.map(|v| Rgb::new(v as u8, (v >> 8) as u8, (v >> 16) as u8))
}

#[cfg(test)]
mod tests {
    #[test]
    fn copy_wide_truncates_and_terminates() {
        let mut buf = [0xFFFFu16; 4];
        super::copy_wide(&mut buf, "abcdef");
        assert_eq!(buf, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        super::copy_wide(&mut buf, "x");
        assert_eq!(&buf[..2], &[b'x' as u16, 0]);
    }
}
