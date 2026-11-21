use std::iter::once;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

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
