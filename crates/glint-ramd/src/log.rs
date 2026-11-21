//! Minimal logging: stderr in a console, a small file next to the executable
//! when running as a service.
//!
//! The file lives in the install directory (`Program Files\Glint`), which only
//! administrators can write: a SYSTEM process must never write to a location a
//! normal user controls (link-following attacks).

use std::fmt;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const MAX_LEN: u64 = 256 * 1024;

static TO_FILE: AtomicBool = AtomicBool::new(false);
static LOCK: Mutex<()> = Mutex::new(());

macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}

pub fn to_file() {
    TO_FILE.store(true, Ordering::Relaxed);
}

pub fn write(args: fmt::Arguments<'_>) {
    if !TO_FILE.load(Ordering::Relaxed) {
        eprintln!("{args}");
        return;
    }
    let Some(path) = std::env::current_exe().ok().map(|p| p.with_file_name("glint-ramd.log")) else { return };
    let _guard = LOCK.lock();
    let truncate = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LEN);
    let file = OpenOptions::new().create(true).write(true).append(!truncate).truncate(truncate).open(path);
    if let Ok(mut f) = file {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "[{secs}] {args}");
    }
}
