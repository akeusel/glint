//! Corsair DDR5 RGB memory protocol (Dominator Titanium / Platinum, Vengeance).
//!
//! Each stick carries a microcontroller at `0x18 + slot`. Glint uses three
//! operations, all volatile (nothing is ever stored on the stick):
//!
//! 1. **Identify** (reads only): registers `0x43` / `0x44` hold fixed values.
//! 2. **Read the info block**: select it (`0x61`), rewind (`0x21`), read 32
//!    bytes from `0x40`, and compare with the controller's CRC-8 (`0x42`). The
//!    block gives vendor, product id, firmware and protocol version.
//! 3. **Direct colors** (protocol 4+): one frame
//!    `[led count, (R G B) × leds, CRC-8]`, sent as SMBus block writes of
//!    32 bytes to `0x31`, then the rest to `0x32`.
//!
//! CRC-8 is the SMBus PEC polynomial (x⁸ + x² + x + 1, init 0, no reflection).

use glint_core::ram_proto::{self, Model, CORSAIR_VID};

use crate::policy::{reg, RGB_ADDRESSES};
use crate::{Error, Result, Smbus};

const ID_1_VALUES: [u8; 3] = [0x1A, 0x1B, 0x1C];
const ID_2_VALUES: [u8; 3] = [0x01, 0x03, 0x04];
const INFO_LEN: usize = 32;
const BLOCK_MAX: usize = 32;
/// Direct mode appeared with protocol version 4.
const MIN_PROTOCOL: u8 = 4;

/// One detected stick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stick {
    pub address: u8,
    pub pid: u16,
    pub model: &'static Model,
    pub protocol: u8,
    /// major, minor, build.
    pub firmware: (u8, u8, u16),
}

pub fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |mut crc, &b| {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
        }
        crc
    })
}

/// Whether a Corsair RGB controller answers at `addr`. Reads only.
pub fn identify(bus: &mut impl Smbus, addr: u8) -> bool {
    let mut reads = |r, values: &[u8]| bus.read_byte_data(addr, r).is_ok_and(|v| values.contains(&v));
    RGB_ADDRESSES.contains(&addr) && reads(reg::ID_1, &ID_1_VALUES) && reads(reg::ID_2, &ID_2_VALUES)
}

/// Reads and validates the info block of an identified controller.
///
/// Refuses anything that is not a supported Corsair DDR5 kit with a direct
/// mode, or whose block fails its CRC: Glint never guesses.
pub fn read_info(bus: &mut impl Smbus, addr: u8) -> Result<Stick> {
    bus.write_byte_data(addr, reg::SELECT_DEVICE_INFO, 0)?;
    bus.write_byte_data(addr, reg::BINARY_START, 0)?;
    let mut info = [0u8; INFO_LEN];
    for b in &mut info {
        *b = bus.read_byte_data(addr, reg::BINARY_DATA)?;
    }
    let crc = bus.read_byte_data(addr, reg::CHECKSUM)?;
    if crc != crc8(&info) {
        return Err(Error::protocol(format!("RAM {addr:#04x}: info block CRC mismatch")));
    }
    let vid = u16::from_le_bytes([info[0], info[1]]);
    let pid = u16::from_le_bytes([info[2], info[3]]);
    if vid != CORSAIR_VID {
        return Err(Error::Unsupported(format!("RAM {addr:#04x}: vendor {vid:#06x}")));
    }
    let model =
        ram_proto::model(pid).ok_or_else(|| Error::Unsupported(format!("RAM {addr:#04x}: product {pid:#06x}")))?;
    let protocol = info[28];
    if protocol < MIN_PROTOCOL {
        return Err(Error::Unsupported(format!("RAM {addr:#04x}: protocol {protocol} has no direct mode")));
    }
    let firmware = (info[9], info[8], u16::from_le_bytes([info[10], info[11]]));
    Ok(Stick { address: addr, pid, model, protocol, firmware })
}

/// Shows `rgb` (`3 × leds` bytes, LED 0 at the top) on the stick.
pub fn write_colors(bus: &mut impl Smbus, stick: &Stick, rgb: &[u8]) -> Result<()> {
    let leds = usize::from(stick.model.leds);
    if rgb.len() != leds * 3 {
        return Err(Error::protocol(format!("{} colors for {leds} LEDs", rgb.len() / 3)));
    }
    let mut frame = [0u8; 2 + ram_proto::MAX_LEDS * 3];
    let len = 2 + leds * 3;
    frame[0] = stick.model.leds;
    for (i, c) in rgb.as_chunks::<3>().0.iter().enumerate() {
        let slot = if stick.model.reversed { leds - 1 - i } else { i };
        frame[1 + slot * 3..4 + slot * 3].copy_from_slice(c);
    }
    frame[len - 1] = crc8(&frame[..len - 1]);
    let first = len.min(BLOCK_MAX);
    bus.write_block_data(stick.address, reg::COLOR_BLOCK_1, &frame[..first])?;
    if len > first {
        bus.write_block_data(stick.address, reg::COLOR_BLOCK_2, &frame[first..len])?;
    }
    Ok(())
}

/// Finds every supported stick, in address order (= slot order).
pub fn detect(bus: &mut impl Smbus, mut on_skip: impl FnMut(u8, Error)) -> Vec<Stick> {
    let mut out = Vec::new();
    for addr in RGB_ADDRESSES {
        if !identify(bus, addr) {
            continue;
        }
        match read_info(bus, addr) {
            Ok(s) => out.push(s),
            Err(e) => on_skip(addr, e),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockBus, MockStick};

    #[test]
    fn crc8_matches_smbus_pec() {
        assert_eq!(crc8(b"123456789"), 0xF4); // CRC-8/SMBUS check value
        assert_eq!(crc8(&[]), 0);
    }

    #[test]
    fn detects_and_validates_sticks() {
        let mut bus = MockBus::new([MockStick::titanium(0x19), MockStick::titanium(0x1B)]);
        let mut skipped = Vec::new();
        let sticks = detect(&mut bus, |a, _| skipped.push(a));
        assert_eq!(sticks.iter().map(|s| s.address).collect::<Vec<_>>(), [0x19, 0x1B]);
        assert_eq!(sticks[0].model.leds, 12);
        assert_eq!(sticks[0].firmware, (1, 2, 0x0304));
        assert!(skipped.is_empty());
        assert!(bus.policy_violations.is_empty());
    }

    #[test]
    fn rejects_bad_crc_old_protocol_and_unknown_products() {
        let mut bad_crc = MockStick::titanium(0x18);
        bad_crc.corrupt_crc = true;
        let mut old = MockStick::titanium(0x19);
        old.info[28] = 3;
        let mut ddr4 = MockStick::titanium(0x1A);
        ddr4.info[2..4].copy_from_slice(&0x0200u16.to_le_bytes());
        let mut bus = MockBus::new([bad_crc, old, ddr4]);
        let mut skipped = Vec::new();
        assert!(detect(&mut bus, |a, _| skipped.push(a)).is_empty());
        assert_eq!(skipped, [0x18, 0x19, 0x1A]);
    }

    #[test]
    fn color_frame_layout() {
        let mut bus = MockBus::new([MockStick::titanium(0x19)]);
        let stick = read_info(&mut bus, 0x19).unwrap();
        let rgb: Vec<u8> = (0..12u8).flat_map(|i| [i, 0x80 | i, 0xF0 | i]).collect();
        write_colors(&mut bus, &stick, &rgb).unwrap();
        let s = &bus.sticks[0];
        let frame = [s.block_1.clone(), s.block_2.clone()].concat();
        assert_eq!(s.block_1.len(), 32);
        assert_eq!(frame.len(), 38);
        assert_eq!(frame[0], 12);
        // Titanium is reversed: LED 0 (top) is the last slot of the frame.
        assert_eq!(&frame[34..37], &[0, 0x80, 0xF0]);
        assert_eq!(&frame[1..4], &[11, 0x8B, 0xFB]);
        assert_eq!(frame[37], crc8(&frame[..37]));
        assert!(write_colors(&mut bus, &stick, &rgb[..33]).is_err(), "wrong LED count");
        assert!(bus.policy_violations.is_empty());
    }
}
