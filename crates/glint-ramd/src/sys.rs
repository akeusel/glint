//! Small Win32 helpers: DLL search hardening, wide strings, owned handles.

use std::iter::once;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

/// DLLs loaded at run time come from System32 only (DLL planting).
pub fn restrict_dll_search() {
    use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
    // SAFETY: process-wide flag, set before any dynamic load.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

/// Owned kernel handle.
pub struct Handle(pub HANDLE);

// SAFETY: kernel object handles are process-wide and usable from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: owned, valid handle.
            unsafe { CloseHandle(self.0) };
        }
    }
}
