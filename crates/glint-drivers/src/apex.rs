//! SteelSeries Apex Pro TKL Gen 3 (wired) – per-key RGB.
//!
//! One feature report per frame: `[0x00, 0x40, n, (key, r, g, b) × n]`.
//! Key ids are HID keyboard usage codes. Protocol notes:
//! `docs/protocols/steelseries-apex.md`.
//!
//! This driver never selects/saves profiles; it only streams volatile colors.

use glint_core::{Device, Error, FrameCache, Led, Result, Rgb, Zone};
use glint_hid::{Hid, HidInfo};

pub const VID: u16 = 0x1038;
pub const PIDS: &[u16] = &[0x1642];

const INTERFACE: u8 = 1;
const CMD_INIT: u8 = 0x4B;
const CMD_DIRECT: u8 = 0x40;
const CMD_ONBOARD: u8 = 0x41;
const HEADER: usize = 3;

/// `(HID usage, x, y)` in key units on a TKL ISO/ANSI board (17.25 × 5).
/// Both the ISO keys (0x32, 0x64) and the ANSI backslash (0x31) are listed:
/// ids absent from the physical board are simply ignored by the firmware.
#[rustfmt::skip]
const KEYS: &[(u8, f32, f32)] = &[
    // Function row
    (0x29, 0.0, 0.0), (0x3A, 2.0, 0.0), (0x3B, 3.0, 0.0), (0x3C, 4.0, 0.0), (0x3D, 5.0, 0.0),
    (0x3E, 6.5, 0.0), (0x3F, 7.5, 0.0), (0x40, 8.5, 0.0), (0x41, 9.5, 0.0),
    (0x42, 11.0, 0.0), (0x43, 12.0, 0.0), (0x44, 13.0, 0.0), (0x45, 14.0, 0.0),
    (0x46, 15.25, 0.0), (0x47, 16.25, 0.0), (0xFB, 17.25, 0.0),
    // Number row
    (0x35, 0.0, 1.0), (0x1E, 1.0, 1.0), (0x1F, 2.0, 1.0), (0x20, 3.0, 1.0), (0x21, 4.0, 1.0),
    (0x22, 5.0, 1.0), (0x23, 6.0, 1.0), (0x24, 7.0, 1.0), (0x25, 8.0, 1.0), (0x26, 9.0, 1.0),
    (0x27, 10.0, 1.0), (0x2D, 11.0, 1.0), (0x2E, 12.0, 1.0), (0x2A, 13.5, 1.0),
    (0x49, 15.25, 1.0), (0x4A, 16.25, 1.0), (0x4B, 17.25, 1.0),
    // Top letter row
    (0x2B, 0.25, 2.0), (0x14, 1.5, 2.0), (0x1A, 2.5, 2.0), (0x08, 3.5, 2.0), (0x15, 4.5, 2.0),
    (0x17, 5.5, 2.0), (0x1C, 6.5, 2.0), (0x18, 7.5, 2.0), (0x0C, 8.5, 2.0), (0x12, 9.5, 2.0),
    (0x13, 10.5, 2.0), (0x2F, 11.5, 2.0), (0x30, 12.5, 2.0), (0x31, 13.75, 2.0), (0x28, 13.75, 2.5),
    (0x4C, 15.25, 2.0), (0x4D, 16.25, 2.0), (0x4E, 17.25, 2.0),
    // Home row
    (0x39, 0.4, 3.0), (0x04, 1.75, 3.0), (0x16, 2.75, 3.0), (0x07, 3.75, 3.0), (0x09, 4.75, 3.0),
    (0x0A, 5.75, 3.0), (0x0B, 6.75, 3.0), (0x0D, 7.75, 3.0), (0x0E, 8.75, 3.0), (0x0F, 9.75, 3.0),
    (0x33, 10.75, 3.0), (0x34, 11.75, 3.0), (0x32, 12.75, 3.0),
    // Bottom letter row
    (0xE1, 0.1, 4.0), (0x64, 1.25, 4.0), (0x1D, 2.25, 4.0), (0x1B, 3.25, 4.0), (0x06, 4.25, 4.0),
    (0x19, 5.25, 4.0), (0x05, 6.25, 4.0), (0x11, 7.25, 4.0), (0x10, 8.25, 4.0), (0x36, 9.25, 4.0),
    (0x37, 10.25, 4.0), (0x38, 11.25, 4.0), (0xE5, 13.0, 4.0), (0x52, 16.25, 4.0),
    // Space row
    (0xE0, 0.1, 5.0), (0xE3, 1.4, 5.0), (0xE2, 2.6, 5.0), (0x2C, 6.5, 5.0), (0xE6, 10.4, 5.0),
    (0xE7, 11.6, 5.0), (0xF0, 12.8, 5.0), (0xE4, 14.0, 5.0),
    (0x50, 15.25, 5.0), (0x51, 16.25, 5.0), (0x4F, 17.25, 5.0),
];
const WIDTH: f32 = 17.25;
const HEIGHT: f32 = 5.0;

pub struct Apex<H: Hid> {
    hid: H,
    zones: Vec<Zone>,
    cache: FrameCache,
    pkt: Vec<u8>,
}

impl<H: Hid> Apex<H> {
    pub fn open(mut hid: H) -> Result<Self> {
        let capacity = hid.info().feature_len.saturating_sub(HEADER) / 4;
        if capacity < KEYS.len() {
            return Err(Error::Unsupported(format!(
                "feature report too small ({} bytes) for {} keys",
                hid.info().feature_len,
                KEYS.len()
            )));
        }
        hid.send_feature(&[0x00, CMD_INIT])?;
        let leds = KEYS.iter().map(|&(_, x, y)| Led::new(x / WIDTH, y / HEIGHT)).collect();
        Ok(Self {
            hid,
            zones: vec![Zone::new("Keyboard", leds)],
            cache: FrameCache::new(KEYS.len()),
            pkt: Vec::with_capacity(HEADER + KEYS.len() * 4),
        })
    }
}

impl<H: Hid> Device for Apex<H> {
    fn name(&self) -> &str {
        "SteelSeries Apex Pro TKL Gen 3"
    }

    fn zones(&self) -> &[Zone] {
        &self.zones
    }

    fn write(&mut self, colors: &[Rgb]) -> Result<()> {
        if colors.len() != KEYS.len() {
            return Err(Error::protocol("Apex: frame size mismatch"));
        }
        if !self.cache.any_changed(colors) {
            return Ok(());
        }
        self.pkt.clear();
        self.pkt.extend_from_slice(&[0x00, CMD_DIRECT, KEYS.len() as u8]);
        for (&(key, ..), c) in KEYS.iter().zip(colors) {
            self.pkt.extend_from_slice(&[key, c.r, c.g, c.b]);
        }
        match self.hid.send_feature(&self.pkt) {
            Ok(()) => {
                self.cache.commit(colors);
                Ok(())
            }
            Err(e) => {
                self.cache.invalidate();
                Err(e)
            }
        }
    }

    fn invalidate(&mut self) {
        self.cache.invalidate();
    }

    fn release(&mut self) -> Result<()> {
        if self.hid.info().output_len == 0 {
            return Ok(());
        }
        self.hid.write(&[0x00, CMD_ONBOARD])
    }
}

/// The lighting collection: interface 1, largest feature report.
pub fn select(infos: &[HidInfo]) -> Option<&HidInfo> {
    infos.iter().filter(|i| i.interface == Some(INTERFACE) && i.feature_len > HEADER).max_by_key(|i| i.feature_len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_hid::mock::MockHid;

    #[test]
    fn key_table_is_sane() {
        let mut ids: Vec<u8> = KEYS.iter().map(|k| k.0).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), KEYS.len(), "duplicate key id");
        assert!(KEYS.iter().all(|&(_, x, y)| (0.0..=WIDTH).contains(&x) && (0.0..=HEIGHT).contains(&y)));
    }

    #[test]
    fn sends_one_packet_per_changed_frame() {
        let hid = MockHid::new(MockHid::info(0, 65, 643));
        let mut k = Apex::open(hid).unwrap();
        assert_eq!(&k.hid.features[0][..2], &[0x00, CMD_INIT]);
        assert_eq!(k.hid.features[0].len(), 643);

        let mut frame = vec![Rgb::new(1, 2, 3); k.led_count()];
        k.write(&frame).unwrap();
        let p = k.hid.features.last().unwrap();
        assert_eq!(&p[..7], &[0x00, CMD_DIRECT, KEYS.len() as u8, 0x29, 1, 2, 3]);
        assert_eq!(k.hid.features.len(), 2);

        k.write(&frame).unwrap();
        assert_eq!(k.hid.features.len(), 2, "unchanged frame is not sent");
        frame[0] = Rgb::WHITE;
        k.write(&frame).unwrap();
        assert_eq!(k.hid.features.len(), 3);

        k.release().unwrap();
        assert_eq!(&k.hid.writes[0][..2], &[0x00, CMD_ONBOARD]);
    }

    #[test]
    fn rejects_too_small_reports() {
        let hid = MockHid::new(MockHid::info(0, 0, 65));
        assert!(matches!(Apex::open(hid), Err(Error::Unsupported(_))));
    }
}
