//! Tiny append-only log file (`%APPDATA%\Glint\glint.log`), no dependencies.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

/// The file is restarted when it grows past this size.
const MAX_SIZE: u64 = 256 * 1024;

pub fn init(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let too_big = fs::metadata(path).map(|m| m.len() > MAX_SIZE).unwrap_or(false);
    let file = if too_big { File::create(path) } else { OpenOptions::new().create(true).append(true).open(path) };
    if let Ok(f) = file {
        let _ = LOG.set(Mutex::new(f));
    }
}

pub fn write(args: fmt::Arguments<'_>) {
    let line = format!("{} {args}\n", timestamp());
    #[cfg(debug_assertions)]
    eprint!("{line}");
    if let Some(Ok(mut f)) = LOG.get().map(Mutex::lock) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// `YYYY-MM-DD HH:MM:SSZ` (UTC), computed without any date library.
fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil_from_days(days as i64);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates() {
        assert_eq!(super::civil_from_days(0), (1970, 1, 1));
        assert_eq!(super::civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(super::civil_from_days(20_513), (2026, 3, 1));
    }
}
