//! Gigabyte RGB Fusion 2 USB (ITE IT5702 / IT8297) motherboard controller.
//!
//! Drives the board's own LEDs and its two addressable 5 V headers (where the
//! AIO pump/fans and case fans are usually plugged). Protocol notes:
//! `docs/protocols/gigabyte-fusion2.md`.
//!
//! Safety: this driver never sends the calibration write (0x33) nor the
//! save-to-flash command (0x5E). Everything it does is volatile.

use std::thread::sleep;
use std::time::Duration;

use glint_core::{Device, Error, FrameCache, Led, Result, Rgb, Zone};
use glint_hid::{Hid, HidInfo};

pub const VID: u16 = 0x048D;
pub const PIDS: &[u16] = &[0x5702, 0x8297];

const USAGE_PAGE: u16 = 0xFF89;
const USAGE: u16 = 0x00CC;

const REPORT_ID: u8 = 0xCC;
const PACKET_LEN: usize = 64;

const CMD_INFO: u8 = 0x60;
const CMD_APPLY: u8 = 0x28;
const CMD_BEAT: u8 = 0x31;
const CMD_STRIP_BUILTIN_OFF: u8 = 0x32;
const CMD_LED_COUNT: u8 = 0x34;
const REG_EFFECT_FIRST: u8 = 0x20;
const REG_EFFECT_LAST: u8 = 0x27;

/// Addressable headers D_LED1 / D_LED2.
const STRIP_HEADERS: [u8; 2] = [0x58, 0x59];
/// `0x32` bitmask disabling the built-in effect on both headers.
const STRIPS_DIRECT_MASK: u8 = 0x03;
const LEDS_PER_PACKET: usize = 19;
pub const MAX_STRIP_LEDS: u16 = 1024;

const EFFECT_STATIC: u8 = 0x01;

/// One non-addressable LED driven through an effect register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnboardLed {
    pub name: &'static str,
    /// LED index 0..=7 → register `0x20 + index`, zone bit `1 << index`.
    pub index: u8,
}

const fn led(name: &'static str, index: u8) -> OnboardLed {
    OnboardLed { name, index }
}

/// Board-specific onboard LEDs (from the board name in SMBIOS).
pub fn onboard_layout(board: Option<&str>) -> &'static [OnboardLed] {
    const Z790_AORUS_PRO_X: &[OnboardLed] = &[led("Cache I/O", 0), led("Cache I/O (bas)", 3), led("LED_C", 4)];
    const GENERIC: &[OnboardLed] =
        &[led("LED 1", 0), led("LED 2", 1), led("LED 3", 2), led("LED 4", 3), led("LED 5", 4), led("LED 8", 7)];

    match board.map(str::to_ascii_uppercase) {
        Some(b) if b.contains("Z790 AORUS PRO X") => Z790_AORUS_PRO_X,
        _ => GENERIC,
    }
}

/// Where each color channel goes inside a 3-byte LED slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteOrder {
    r: usize,
    g: usize,
    b: usize,
}

impl ByteOrder {
    /// WS2812-style default.
    pub const GRB: ByteOrder = ByteOrder { r: 1, g: 0, b: 2 };

    /// Decodes a calibration word: byte0 = blue slot, byte1 = green, byte2 = red.
    pub fn from_calibration(cal: u32) -> Option<Self> {
        let [b, g, r, hi] = cal.to_le_bytes().map(usize::from);
        let valid = hi == 0 && r < 3 && g < 3 && b < 3 && r != g && g != b && r != b;
        valid.then_some(Self { r, g, b })
    }

    #[inline]
    fn put(self, slot: &mut [u8], c: Rgb) {
        slot[self.r] = c.r;
        slot[self.g] = c.g;
        slot[self.b] = c.b;
    }
}

/// Controller identity read at startup (command 0x60).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerInfo {
    pub product: String,
    pub firmware: [u8; 4],
    pub chip_id: u32,
    pub strip_order: [ByteOrder; 2],
}

impl ControllerInfo {
    const UNKNOWN: ControllerInfo =
        ControllerInfo { product: String::new(), firmware: [0; 4], chip_id: 0, strip_order: [ByteOrder::GRB; 2] };

    pub fn parse(buf: &[u8]) -> Result<Self> {
        if buf.len() < PACKET_LEN || buf[0] != REPORT_ID {
            return Err(Error::protocol("Fusion2: malformed info report"));
        }
        let u32_at = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
        let name = &buf[12..40];
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        let order = |o| ByteOrder::from_calibration(u32_at(o)).unwrap_or(ByteOrder::GRB);
        Ok(Self {
            product: String::from_utf8_lossy(&name[..end]).trim().to_owned(),
            firmware: [buf[4], buf[5], buf[6], buf[7]],
            chip_id: u32_at(56),
            strip_order: [order(44), order(48)],
        })
    }
}

/// Encodes a strip length into the controller's size classes.
fn led_count_class(n: usize) -> u8 {
    match n {
        0..=32 => 0,
        33..=64 => 1,
        65..=256 => 2,
        257..=512 => 3,
        _ => 4,
    }
}

pub struct Fusion2<H: Hid> {
    hid: H,
    name: String,
    info: ControllerInfo,
    zones: Vec<Zone>,
    strips: [usize; 2],
    onboard: &'static [OnboardLed],
    cache: FrameCache,
    pkt: [u8; PACKET_LEN],
}

impl<H: Hid> Fusion2<H> {
    /// Takes control of the controller. `strip_leds` = LEDs on D_LED1 / D_LED2.
    pub fn open(hid: H, strip_leds: [u16; 2], onboard: &'static [OnboardLed]) -> Result<Self> {
        let strips = strip_leds.map(|n| usize::from(n.min(MAX_STRIP_LEDS)));
        let mut dev = Self {
            hid,
            name: String::new(),
            info: ControllerInfo::UNKNOWN,
            zones: Vec::new(),
            strips,
            onboard,
            cache: FrameCache::default(),
            pkt: [0; PACKET_LEN],
        };

        dev.command(&[CMD_INFO, 0x00])?;
        let mut buf = [0u8; PACKET_LEN];
        let n = dev.hid.get_feature(REPORT_ID, &mut buf)?;
        dev.info = ControllerInfo::parse(&buf[..n])?;
        dev.name = match dev.info.product.as_str() {
            "" => "Gigabyte RGB Fusion 2".to_owned(),
            p => format!("Gigabyte RGB Fusion 2 ({p})"),
        };

        // Clear stored onboard effects so only what we draw is shown.
        for reg in REG_EFFECT_FIRST..=REG_EFFECT_LAST {
            dev.command(&[reg])?;
        }
        dev.command(&[CMD_APPLY, 0xFF])?;
        dev.command(&[CMD_BEAT, 0x00])?;
        dev.command(&[CMD_LED_COUNT, led_count_class(strips[0]) | led_count_class(strips[1]) << 4])?;
        dev.command(&[CMD_STRIP_BUILTIN_OFF, STRIPS_DIRECT_MASK])?;
        sleep(Duration::from_millis(50));

        for (i, &n) in strips.iter().enumerate() {
            if n > 0 {
                dev.zones.push(Zone::linear(format!("ARGB {}", i + 1), n));
            }
        }
        let count = onboard.len().max(1) as f32;
        for (i, l) in onboard.iter().enumerate() {
            dev.zones.push(Zone::single(l.name, Led::new((i as f32 + 0.5) / count, 0.5)));
        }
        dev.cache = FrameCache::new(dev.led_count());
        Ok(dev)
    }

    pub fn info(&self) -> &ControllerInfo {
        &self.info
    }

    /// Sends `[0xCC, bytes…]` as a 64-byte feature report.
    fn command(&mut self, bytes: &[u8]) -> Result<()> {
        self.pkt = [0; PACKET_LEN];
        self.pkt[0] = REPORT_ID;
        self.pkt[1..=bytes.len()].copy_from_slice(bytes);
        self.hid.send_feature(&self.pkt)
    }

    fn write_strip(&mut self, header: usize, colors: &[Rgb], offset: usize) -> Result<()> {
        let order = self.info.strip_order[header];
        for (chunk_idx, chunk) in colors.chunks(LEDS_PER_PACKET).enumerate() {
            let start = offset + chunk_idx * LEDS_PER_PACKET;
            if !self.cache.changed_at(start, chunk) {
                continue;
            }
            let byte_offset = (chunk_idx * LEDS_PER_PACKET * 3) as u16;
            self.pkt = [0; PACKET_LEN];
            self.pkt[0] = REPORT_ID;
            self.pkt[1] = STRIP_HEADERS[header];
            self.pkt[2..4].copy_from_slice(&byte_offset.to_le_bytes());
            self.pkt[4] = (chunk.len() * 3) as u8;
            for (slot, &c) in self.pkt[5..].chunks_exact_mut(3).zip(chunk) {
                order.put(slot, c);
            }
            self.hid.send_feature(&self.pkt)?;
        }
        Ok(())
    }

    fn write_onboard(&mut self, colors: &[Rgb], offset: usize) -> Result<()> {
        let mut mask = 0u32;
        for (i, (l, &c)) in self.onboard.iter().zip(colors).enumerate() {
            if !self.cache.changed_at(offset + i, &[c]) {
                continue;
            }
            let zone = 1u32 << l.index;
            self.pkt = [0; PACKET_LEN];
            self.pkt[0] = REPORT_ID;
            self.pkt[1] = REG_EFFECT_FIRST + l.index;
            self.pkt[2..6].copy_from_slice(&zone.to_le_bytes());
            self.pkt[11] = EFFECT_STATIC;
            self.pkt[12] = 0xFF; // max brightness
            self.pkt[14] = c.b;
            self.pkt[15] = c.g;
            self.pkt[16] = c.r;
            self.hid.send_feature(&self.pkt)?;
            mask |= zone;
        }
        if mask != 0 {
            let m = mask.to_le_bytes();
            self.command(&[CMD_APPLY, m[0], m[1], m[2], m[3]])?;
        }
        Ok(())
    }
}

impl<H: Hid> Device for Fusion2<H> {
    fn name(&self) -> &str {
        &self.name
    }

    fn zones(&self) -> &[Zone] {
        &self.zones
    }

    fn write(&mut self, colors: &[Rgb]) -> Result<()> {
        if colors.len() != self.strips[0] + self.strips[1] + self.onboard.len() {
            return Err(Error::protocol("Fusion2: frame size mismatch"));
        }
        if !self.cache.any_changed(colors) {
            return Ok(());
        }
        let res = (|| {
            let mut off = 0;
            for h in 0..2 {
                let n = self.strips[h];
                self.write_strip(h, &colors[off..off + n], off)?;
                off += n;
            }
            self.write_onboard(&colors[off..], off)
        })();
        match res {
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
        // Re-enable the firmware's own strip effects.
        self.command(&[CMD_STRIP_BUILTIN_OFF, 0x00])
    }
}

/// Picks the vendor lighting collection among the device's interfaces.
pub fn select(infos: &[HidInfo]) -> Option<&HidInfo> {
    infos
        .iter()
        .find(|i| i.usage_page == USAGE_PAGE && i.usage == USAGE)
        .or_else(|| infos.iter().find(|i| i.feature_len >= PACKET_LEN))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_hid::mock::MockHid;

    fn info_report() -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[0] = REPORT_ID;
        r[4..8].copy_from_slice(&[2, 0, 8, 1]);
        r[12..17].copy_from_slice(b"IT57\0");
        r[44..48].copy_from_slice(&0x0001_0002u32.to_le_bytes()); // GRB
        r[48..52].copy_from_slice(&0x0000_0102u32.to_le_bytes()); // RGB
        r[56..60].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        r
    }

    fn open(strips: [u16; 2]) -> Fusion2<MockHid> {
        let mut hid = MockHid::new(MockHid::info(0, 0, 64));
        hid.feature_replies.push_back(info_report());
        Fusion2::open(hid, strips, onboard_layout(Some("Z790 AORUS PRO X WIFI7"))).unwrap()
    }

    #[test]
    fn parses_info_and_byte_orders() {
        let i = ControllerInfo::parse(&info_report()).unwrap();
        assert_eq!(i.product, "IT57");
        assert_eq!(i.firmware, [2, 0, 8, 1]);
        assert_eq!(i.chip_id, 0xDEAD_BEEF);
        assert_eq!(i.strip_order, [ByteOrder::GRB, ByteOrder { r: 0, g: 1, b: 2 }]);
        assert_eq!(ByteOrder::from_calibration(0), None);
        assert_eq!(ByteOrder::from_calibration(0x0100_0102), None);
    }

    #[test]
    fn init_sequence() {
        let d = open([40, 0]);
        let cmds: Vec<(u8, u8)> = d.hid.features.iter().map(|p| (p[1], p[2])).collect();
        assert_eq!(cmds[0], (CMD_INFO, 0));
        let regs: Vec<(u8, u8)> = (0x20u8..=0x27).map(|r| (r, 0)).collect();
        assert_eq!(&cmds[1..9], &regs[..]);
        assert_eq!(cmds[9], (CMD_APPLY, 0xFF));
        assert_eq!(cmds[10], (CMD_BEAT, 0));
        assert_eq!(cmds[11], (CMD_LED_COUNT, 0x01)); // 40 LEDs → class 1, header 2 → class 0
        assert_eq!(cmds[12], (CMD_STRIP_BUILTIN_OFF, 0x03));
        assert!(d.hid.features.iter().all(|p| p.len() == 64 && p[0] == REPORT_ID));
        assert!(!d.hid.features.iter().any(|p| p[1] == 0x33 || p[1] == 0x5E), "never touch flash");
        assert_eq!(d.zones().len(), 1 + 3);
        assert_eq!(d.led_count(), 43);
    }

    #[test]
    fn strip_packets_are_chunked_and_diffed() {
        let mut d = open([40, 0]);
        let before = d.hid.features.len();
        let mut frame = vec![Rgb::new(1, 2, 3); 43];
        d.write(&frame).unwrap();
        let sent: Vec<_> = d.hid.features[before..].to_vec();
        // 40 LEDs → 3 strip packets (19+19+2), 3 onboard effects, 1 apply.
        assert_eq!(sent.len(), 3 + 3 + 1);
        let p = &sent[0];
        assert_eq!((p[1], u16::from_le_bytes([p[2], p[3]]), p[4]), (0x58, 0, 57));
        assert_eq!(&p[5..8], &[2, 1, 3], "GRB order");
        let p = &sent[2];
        assert_eq!((u16::from_le_bytes([p[2], p[3]]), p[4]), (38 * 3, 6));
        let e = &sent[3];
        assert_eq!((e[1], e[2], e[11], e[12]), (0x20, 0x01, EFFECT_STATIC, 0xFF));
        assert_eq!(&e[14..17], &[3, 2, 1], "effect color is BGR");
        let a = &sent[6];
        assert_eq!(&a[1..6], &[CMD_APPLY, 0x19, 0, 0, 0], "bits 0, 3, 4");

        // Same frame again: nothing sent.
        let before = d.hid.features.len();
        d.write(&frame).unwrap();
        assert_eq!(d.hid.features.len(), before);

        // One LED in the 2nd chunk changes: exactly one packet.
        frame[20] = Rgb::WHITE;
        d.write(&frame).unwrap();
        assert_eq!(d.hid.features.len(), before + 1);
        assert_eq!(u16::from_le_bytes([d.hid.features[before][2], d.hid.features[before][3]]), 19 * 3);
    }

    #[test]
    fn failure_forces_full_resend() {
        let mut d = open([19, 0]);
        let frame = vec![Rgb::WHITE; 22];
        d.hid.fail = true;
        assert!(d.write(&frame).is_err());
        d.hid.fail = false;
        let before = d.hid.features.len();
        d.write(&frame).unwrap();
        assert_eq!(d.hid.features.len() - before, 1 + 3 + 1);
    }

    #[test]
    fn led_count_classes() {
        assert_eq!([0, 32, 33, 64, 65, 256, 257, 512, 513].map(led_count_class), [0, 0, 1, 1, 2, 2, 3, 3, 4]);
    }
}
