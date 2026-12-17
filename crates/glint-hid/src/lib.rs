//! Thin HID transport.
//!
//! Drivers are generic over the [`Hid`] trait so their packet logic is unit-tested
//! against [`mock::MockHid`] without hardware. On Windows, [`HidDevice`] talks to
//! `hid.dll` directly: no hidapi, no C toolchain, no background threads.
//!
//! Every report is zero-padded to the exact length the device declares in its
//! report descriptor, which is what Windows requires (a wrong length makes the
//! call fail or, on some keyboards, stalls the control pipe).

use std::time::Duration;

use glint_core::Result;

#[cfg(any(test, feature = "mock"))]
pub mod mock;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{enumerate, HidDevice};

/// One HID top-level collection, as enumerated by the OS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidInfo {
    /// OS device path, used to open the collection.
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    /// USB interface number (`MI_xx`), if the device is composite.
    pub interface: Option<u8>,
    pub usage_page: u16,
    pub usage: u16,
    /// Report lengths in bytes, report ID included. 0 = not supported.
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
}

/// Raw access to one HID collection. `report[0]` is always the report ID
/// (0 for devices that do not use report IDs).
pub trait Hid: Send {
    fn info(&self) -> &HidInfo;

    /// `HidD_SetFeature` – padded to `feature_len`.
    fn send_feature(&mut self, report: &[u8]) -> Result<()>;

    /// `HidD_GetFeature` for `report_id`; fills `buf`, returns the byte count.
    fn get_feature(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize>;

    /// Output report (interrupt OUT / `WriteFile`) – padded to `output_len`.
    fn write(&mut self, report: &[u8]) -> Result<()>;

    /// Reads one input report. `Ok(None)` on timeout.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>>;
}

impl<H: Hid + ?Sized> Hid for Box<H> {
    fn info(&self) -> &HidInfo {
        (**self).info()
    }
    fn send_feature(&mut self, report: &[u8]) -> Result<()> {
        (**self).send_feature(report)
    }
    fn get_feature(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize> {
        (**self).get_feature(report_id, buf)
    }
    fn write(&mut self, report: &[u8]) -> Result<()> {
        (**self).write(report)
    }
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>> {
        (**self).read(buf, timeout)
    }
}

/// Copies `report` into `scratch`, zero-padded to `len`.
pub(crate) fn pad<'a>(scratch: &'a mut Vec<u8>, report: &[u8], len: usize, kind: &str) -> Result<&'a [u8]> {
    use glint_core::Error;
    if len == 0 {
        return Err(Error::Unsupported(format!("collection has no {kind} report")));
    }
    if report.len() > len {
        return Err(Error::protocol(format!("{kind} report of {} bytes exceeds {len}", report.len())));
    }
    scratch.clear();
    scratch.extend_from_slice(report);
    scratch.resize(len, 0);
    Ok(scratch)
}

/// Extracts `(vid, pid, interface)` from a HID device path such as
/// `\\?\hid#vid_046d&pid_c08b&mi_01&col02#...`.
pub fn parse_path_ids(path: &str) -> Option<(u16, u16, Option<u8>)> {
    let lower = path.to_ascii_lowercase();
    let hex_after = |tag: &str, digits: usize| -> Option<u32> {
        let i = lower.find(tag)? + tag.len();
        u32::from_str_radix(lower.get(i..i + digits)?, 16).ok()
    };
    let vid = hex_after("vid_", 4)? as u16;
    let pid = hex_after("pid_", 4)? as u16;
    let interface = hex_after("&mi_", 2).map(|v| v as u8);
    Some((vid, pid, interface))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_paths() {
        let p = r"\\?\HID#VID_046D&PID_C08B&MI_01&Col02#7&2f1b4c1a&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(parse_path_ids(p), Some((0x046D, 0xC08B, Some(1))));
        let p = r"\\?\hid#vid_048d&pid_5702#6&2698ec6e&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(parse_path_ids(p), Some((0x048D, 0x5702, None)));
        assert_eq!(parse_path_ids("garbage"), None);
    }

    #[test]
    fn pads_reports() {
        let mut s = Vec::new();
        assert_eq!(pad(&mut s, &[1, 2], 4, "x").unwrap(), &[1, 2, 0, 0]);
        assert!(pad(&mut s, &[1, 2, 3], 2, "x").is_err());
        assert!(pad(&mut s, &[1], 0, "x").is_err());
    }
}
