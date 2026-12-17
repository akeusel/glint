//! Logitech HID++ 2.0 lighting (wired G502 HERO and friends).
//!
//! Feature indexes are discovered at runtime through the ROOT feature, so the
//! driver works across firmware revisions. Lighting is done through
//! COLOR_LED_EFFECTS (0x8070) when present, otherwise RGB_EFFECTS (0x8071).
//! Protocol notes: `docs/protocols/logitech-hidpp.md`.

use std::time::{Duration, Instant};

use glint_core::{Device, Error, FrameCache, Led, Result, Rgb, Zone};
use glint_hid::{Hid, HidInfo};

pub const VID: u16 = 0x046D;
pub const PIDS: &[u16] = &[0xC08B];

const USAGE_PAGE: u16 = 0xFF00;
const USAGE_LONG: u16 = 0x0002;

const REPORT_SHORT: u8 = 0x10;
const REPORT_LONG: u8 = 0x11;
const LONG_LEN: usize = 20;
/// Wired devices answer on device index 0xFF.
const DEVICE_INDEX: u8 = 0xFF;
/// Our software id (low nibble of the function byte), lets us spot our replies.
const SW_ID: u8 = 0x0B;
const ERROR_FEATURE: u8 = 0xFF;
const HIDPP10_ERROR: u8 = 0x8F;
const TIMEOUT: Duration = Duration::from_millis(300);

const FEAT_ROOT: u8 = 0x00;
const COLOR_LED_EFFECTS: u16 = 0x8070;
const RGB_EFFECTS: u16 = 0x8071;
const ONBOARD_PROFILES: u16 = 0x8100;

const ONBOARD_MODE_DEVICE: u8 = 0x01;
const ONBOARD_MODE_HOST: u8 = 0x02;
const EFFECT_ID_STATIC: u16 = 0x0001;

/// Zones a firmware lists that have no LED on the device, as (PID, location).
/// The G502 HERO reports a "primary" zone, but only its logo lights up.
const PHANTOM_ZONES: &[(u16, u16)] = &[(0xC08B, 0x01)];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Backend {
    /// 0x8070: zone ids + the per-zone index of the "static" effect.
    ColorLed { fi: u8, static_idx: Vec<u8> },
    /// 0x8071.
    Rgb { fi: u8 },
}

pub struct Hidpp<H: Hid> {
    hid: H,
    name: String,
    zones: Vec<Zone>,
    zone_ids: Vec<u8>,
    backend: Backend,
    onboard_fi: Option<u8>,
    cache: FrameCache,
    rx: [u8; 64],
}

/// Raw HID++ 2.0 request/response over the long-report collection.
fn request<H: Hid>(hid: &mut H, rx: &mut [u8; 64], fi: u8, func: u8, params: &[u8]) -> Result<[u8; 16]> {
    let mut p = [0u8; LONG_LEN];
    p[0] = REPORT_LONG;
    p[1] = DEVICE_INDEX;
    p[2] = fi;
    p[3] = func << 4 | SW_ID;
    p[4..4 + params.len()].copy_from_slice(params);
    hid.write(&p)?;

    let deadline = Instant::now() + TIMEOUT;
    let read_len = hid.info().input_len.clamp(LONG_LEN, rx.len());
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        let Some(n) = hid.read(&mut rx[..read_len], left)? else { return Err(Error::Timeout) };
        let r = &rx[..n];
        match r {
            [REPORT_LONG, DEVICE_INDEX, f, fun, data @ ..] if *f == fi && *fun == p[3] && data.len() >= 16 => {
                let mut out = [0u8; 16];
                out.copy_from_slice(&data[..16]);
                return Ok(out);
            }
            [REPORT_LONG, DEVICE_INDEX, ERROR_FEATURE, f, fun, code, ..] if *f == fi && *fun == p[3] => {
                return Err(Error::protocol(format!("HID++ error {code:#04x} (feature {fi:#04x}, fn {func})")));
            }
            [REPORT_SHORT, DEVICE_INDEX, HIDPP10_ERROR, f, fun, code, ..] if *f == fi && *fun == p[3] => {
                return Err(Error::protocol(format!("HID++ 1.0 error {code:#04x}")));
            }
            _ => {} // unrelated notification or stale reply: keep reading
        }
    }
}

fn zone_name(location: u16, index: usize) -> String {
    match location {
        0x01 => "Main".into(),
        0x02 => "Logo".into(),
        0x03 => "Left".into(),
        0x04 => "Right".into(),
        0x05 => "Combined".into(),
        0x06..=0x0B => format!("Group {}", location - 5),
        _ => format!("Zone {}", index + 1),
    }
}

impl<H: Hid> Hidpp<H> {
    pub fn open(hid: H, name: impl Into<String>) -> Result<Self> {
        let mut dev = Self {
            hid,
            name: name.into(),
            zones: Vec::new(),
            zone_ids: Vec::new(),
            backend: Backend::Rgb { fi: 0 },
            onboard_fi: None,
            cache: FrameCache::default(),
            rx: [0; 64],
        };

        let fi_8070 = dev.feature_index(COLOR_LED_EFFECTS)?;
        let fi_8071 = dev.feature_index(RGB_EFFECTS)?;
        dev.onboard_fi = dev.feature_index(ONBOARD_PROFILES)?;

        // Host mode: stop the onboard profile from repainting the LEDs.
        if let Some(fi) = dev.onboard_fi {
            dev.call(fi, 1, &[ONBOARD_MODE_HOST])?;
        }

        let locations: Vec<u16>;
        if let Some(fi) = fi_8070 {
            dev.call(fi, 8, &[0x01, 0x01])?; // setSwControl(on)
            let count = dev.call(fi, 0, &[])?[0];
            let mut static_idx = Vec::new();
            let mut locs = Vec::new();
            for z in 0..count {
                let zi = dev.call(fi, 1, &[z, 0xFF, 0x00])?;
                locs.push(u16::from_be_bytes([zi[1], zi[2]]));
                let effects = zi[3];
                let mut found = None;
                for e in 0..effects {
                    let ei = dev.call(fi, 2, &[z, e, 0x00])?;
                    if u16::from_be_bytes([ei[2], ei[3]]) == EFFECT_ID_STATIC {
                        found = Some(e);
                        break;
                    }
                }
                static_idx.push(found.ok_or_else(|| Error::Unsupported(format!("zone {z} has no static effect")))?);
                dev.zone_ids.push(z);
            }
            locations = locs;
            dev.backend = Backend::ColorLed { fi, static_idx };
        } else if let Some(fi) = fi_8071 {
            dev.call(fi, 5, &[0x01, 0x03, 0x05])?; // take software control
            let info = dev.call(fi, 0, &[0xFF, 0xFF, 0x00])?;
            let count = u16::from_be_bytes([info[1], info[2]]).min(16) as u8;
            dev.zone_ids = (0..count).collect();
            locations = (0..count).map(|z| u16::from(z) + 1).collect();
            dev.backend = Backend::Rgb { fi };
        } else {
            return Err(Error::Unsupported("no HID++ lighting feature".into()));
        }

        // Drop the zones this model does not physically have: they would show
        // up in the UI as controls that change nothing.
        let pid = dev.hid.info().pid;
        let keep: Vec<bool> = locations.iter().map(|&l| !PHANTOM_ZONES.contains(&(pid, l))).collect();
        let mut kept = keep.iter().copied();
        dev.zone_ids.retain(|_| kept.next().unwrap_or(true));
        if let Backend::ColorLed { static_idx, .. } = &mut dev.backend {
            let mut kept = keep.iter().copied();
            static_idx.retain(|_| kept.next().unwrap_or(true));
        }
        let locations: Vec<u16> = locations.into_iter().zip(&keep).filter_map(|(l, &k)| k.then_some(l)).collect();

        let n = locations.len().max(1) as f32;
        dev.zones = locations
            .iter()
            .enumerate()
            .map(|(i, &loc)| Zone::single(zone_name(loc, i), Led::new((i as f32 + 0.5) / n, 0.5)))
            .collect();
        dev.cache = FrameCache::new(dev.zones.len());
        Ok(dev)
    }

    fn call(&mut self, fi: u8, func: u8, params: &[u8]) -> Result<[u8; 16]> {
        request(&mut self.hid, &mut self.rx, fi, func, params)
    }

    fn feature_index(&mut self, feature: u16) -> Result<Option<u8>> {
        let r = self.call(FEAT_ROOT, 0, &feature.to_be_bytes())?;
        Ok((r[0] != 0).then_some(r[0]))
    }

    fn set_zone(&mut self, zone: usize, c: Rgb) -> Result<()> {
        let id = self.zone_ids[zone];
        let mut params = [0u8; 13];
        let (fi, func, len) = match &self.backend {
            Backend::ColorLed { fi, static_idx } => {
                params[..6].copy_from_slice(&[id, static_idx[zone], c.r, c.g, c.b, 0x00]);
                (*fi, 3, 6)
            }
            Backend::Rgb { fi } => {
                // zone, effect index, R, G, B, 0x02, …, byte 12 = 0x01 (volatile)
                params.copy_from_slice(&[id, 0x01, c.r, c.g, c.b, 0x02, 0, 0, 0, 0, 0, 0, 0x01]);
                (*fi, 1, 13)
            }
        };
        let res = self.call(fi, func, &params[..len]);
        match res {
            // Some firmwares skip the ack on fast color writes: not fatal.
            Ok(_) | Err(Error::Timeout) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

impl<H: Hid> Device for Hidpp<H> {
    fn name(&self) -> &str {
        &self.name
    }

    fn zones(&self) -> &[Zone] {
        &self.zones
    }

    fn write(&mut self, colors: &[Rgb]) -> Result<()> {
        if colors.len() != self.zones.len() {
            return Err(Error::protocol("HID++: frame size mismatch"));
        }
        for (z, &c) in colors.iter().enumerate() {
            if self.cache.changed_at(z, &[c]) {
                if let Err(e) = self.set_zone(z, c) {
                    self.cache.invalidate();
                    return Err(e);
                }
            }
        }
        self.cache.commit(colors);
        Ok(())
    }

    fn invalidate(&mut self) {
        self.cache.invalidate();
    }

    fn release(&mut self) -> Result<()> {
        let first = if let Backend::ColorLed { fi, .. } = self.backend {
            self.call(fi, 8, &[0x00, 0x00]).map(drop)
        } else {
            Ok(())
        };
        // Restore onboard mode even if the first step failed.
        let second = match self.onboard_fi {
            Some(fi) => self.call(fi, 1, &[ONBOARD_MODE_DEVICE]).map(drop),
            None => Ok(()),
        };
        first.and(second)
    }
}

/// The long-report vendor collection.
pub fn select(infos: &[HidInfo]) -> Option<&HidInfo> {
    infos.iter().find(|i| i.usage_page == USAGE_PAGE && i.usage == USAGE_LONG && i.output_len >= LONG_LEN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_hid::mock::MockHid;

    /// Fake G502: ROOT at 0, 0x8070 at index 5, 0x8100 at index 9, 2 zones
    /// (primary, logo); the static effect is at index 1.
    fn fake_mouse() -> MockHid {
        fake_mouse_with_pid(0)
    }

    fn fake_mouse_with_pid(pid: u16) -> MockHid {
        let mut info = MockHid::info(20, 20, 0);
        info.pid = pid;
        let mut hid = MockHid::new(info);
        hid.on_write = Some(Box::new(|req: &[u8]| {
            let (fi, fun) = (req[2], req[3]);
            let mut r = vec![0u8; 20];
            r[..4].copy_from_slice(&req[..4]);
            let d = &mut r[4..];
            match (fi, fun >> 4) {
                (0, 0) => {
                    d[0] = match u16::from_be_bytes([req[4], req[5]]) {
                        0x8070 => 5,
                        0x8100 => 9,
                        _ => 0,
                    }
                }
                (5, 0) => d[0] = 2,
                (5, 1) => {
                    d[1..3].copy_from_slice(&(u16::from(req[4]) + 1).to_be_bytes());
                    d[3] = 3;
                }
                (5, 2) => {
                    let id: u16 = if req[5] == 1 { 1 } else { 3 };
                    d[2..4].copy_from_slice(&id.to_be_bytes());
                }
                _ => {}
            }
            // A stray notification first, to prove replies are matched.
            vec![vec![0x11, 0xFF, 0x04, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], r]
        }));
        hid
    }

    #[test]
    fn discovers_zones_and_sets_colors() {
        let mut m = Hidpp::open(fake_mouse(), "G502").unwrap();
        assert_eq!(m.zones().iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), ["Main", "Logo"]);
        assert_eq!(m.backend, Backend::ColorLed { fi: 5, static_idx: vec![1, 1] });
        assert!(m.hid.writes.iter().any(|w| w[2] == 9 && w[3] >> 4 == 1 && w[4] == ONBOARD_MODE_HOST));

        let before = m.hid.writes.len();
        m.write(&[Rgb::new(10, 20, 30), Rgb::BLACK]).unwrap();
        let w = &m.hid.writes[before];
        assert_eq!(&w[..10], &[0x11, 0xFF, 5, 0x30 | SW_ID, 0, 1, 10, 20, 30, 0]);
        assert_eq!(m.hid.writes.len(), before + 2);

        m.write(&[Rgb::new(10, 20, 30), Rgb::WHITE]).unwrap();
        assert_eq!(m.hid.writes.len(), before + 3, "only the changed zone is sent");
        assert_eq!(m.hid.writes.last().unwrap()[4], 1);
    }

    #[test]
    fn hides_phantom_zones() {
        let mut m = Hidpp::open(fake_mouse_with_pid(0xC08B), "G502 HERO").unwrap();
        assert_eq!(m.zones().iter().map(|z| z.name.as_str()).collect::<Vec<_>>(), ["Logo"]);
        assert_eq!(m.backend, Backend::ColorLed { fi: 5, static_idx: vec![1] });
        let before = m.hid.writes.len();
        m.write(&[Rgb::new(1, 2, 3)]).unwrap();
        assert_eq!(m.hid.writes.len(), before + 1);
        assert_eq!(m.hid.writes[before][4], 1, "written to the logo zone (id 1), never to the primary one");
    }

    #[test]
    fn reports_hidpp_errors() {
        let mut hid = MockHid::new(MockHid::info(20, 20, 0));
        hid.on_write = Some(Box::new(|req: &[u8]| {
            vec![vec![0x11, 0xFF, 0xFF, req[2], req[3], 0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]]
        }));
        assert!(matches!(Hidpp::open(hid, "x"), Err(Error::Protocol(_))));
    }

    #[test]
    fn times_out_without_reply() {
        let hid = MockHid::new(MockHid::info(20, 20, 0));
        assert!(matches!(Hidpp::open(hid, "x"), Err(Error::Timeout)));
    }
}
