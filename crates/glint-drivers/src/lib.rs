//! Hardware drivers.
//!
//! Each driver is generic over [`glint_hid::Hid`] (unit-tested with a mock) and
//! is registered in [`DRIVERS`] with the USB ids it handles. [`detect`] walks
//! that table, so adding a device = one module + one table entry.

pub mod apex;
#[cfg(windows)]
pub mod corsair_ram;
pub mod fusion2;
pub mod hidpp;

use glint_core::Device;

/// User-tunable driver settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DriverConfig {
    /// LEDs plugged on the motherboard's D_LED1 / D_LED2 headers.
    pub fusion2_strip_leds: [u16; 2],
    /// Motherboard model (SMBIOS), used to pick the onboard LED layout.
    pub board: Option<String>,
}

/// A USB device identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceKey {
    pub vid: u16,
    pub pid: u16,
}

impl std::fmt::Display for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04X}:{:04X}", self.vid, self.pid)
    }
}

#[cfg(windows)]
pub use registry::detect;

#[cfg(windows)]
mod registry {
    use glint_core::ram_proto::{self, CORSAIR_VID};
    use glint_core::{Error, Result};
    use glint_hid::{HidDevice, HidInfo};

    use super::*;

    type Open = fn(&[HidInfo], &DriverConfig) -> Result<Box<dyn Device>>;

    struct DriverEntry {
        vid: u16,
        pids: &'static [u16],
        open: Open,
    }

    fn open_with(infos: &[HidInfo], pick: fn(&[HidInfo]) -> Option<&HidInfo>) -> Result<HidDevice> {
        HidDevice::open(pick(infos).ok_or(Error::NotFound)?)
    }

    static DRIVERS: &[DriverEntry] = &[
        DriverEntry {
            vid: fusion2::VID,
            pids: fusion2::PIDS,
            open: |infos, cfg| {
                let hid = open_with(infos, fusion2::select)?;
                let layout = fusion2::onboard_layout(cfg.board.as_deref());
                Ok(Box::new(fusion2::Fusion2::open(hid, cfg.fusion2_strip_leds, layout)?))
            },
        },
        DriverEntry {
            vid: hidpp::VID,
            pids: hidpp::PIDS,
            open: |infos, _| {
                let hid = open_with(infos, hidpp::select)?;
                Ok(Box::new(hidpp::Hidpp::open(hid, "Logitech G502 HERO")?))
            },
        },
        DriverEntry {
            vid: apex::VID,
            pids: apex::PIDS,
            open: |infos, _| {
                let hid = open_with(infos, apex::select)?;
                Ok(Box::new(apex::Apex::open(hid)?))
            },
        },
    ];

    /// Opens every supported device that is plugged in, except those for which
    /// `skip` returns true (already open). Each entry reports its own error.
    pub fn detect(cfg: &DriverConfig, skip: impl Fn(DeviceKey) -> bool) -> Vec<(DeviceKey, Result<Box<dyn Device>>)> {
        let mut out = Vec::new();
        for d in DRIVERS {
            for &pid in d.pids {
                let key = DeviceKey { vid: d.vid, pid };
                if skip(key) {
                    continue;
                }
                match glint_hid::enumerate(d.vid, pid) {
                    Ok(infos) if infos.is_empty() => {}
                    Ok(infos) => out.push((key, (d.open)(&infos, cfg))),
                    Err(e) => out.push((key, Err(e))),
                }
            }
        }
        // RAM goes through the privileged service rather than USB.
        let ram_open =
            ram_proto::MODELS.iter().flat_map(|m| m.pids).any(|&pid| skip(DeviceKey { vid: CORSAIR_VID, pid }));
        if !ram_open {
            match corsair_ram::CorsairRam::open() {
                Ok(Some(ram)) => out.push((ram.key(), Ok(Box::new(ram)))),
                Ok(None) => {}
                Err(e) => out.push((DeviceKey { vid: CORSAIR_VID, pid: 0 }, Err(e))),
            }
        }
        out
    }
}
