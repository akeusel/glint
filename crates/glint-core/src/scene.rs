//! What the user wants to see: a global effect plus per-device and per-zone
//! overrides. Pure data + rendering, shared by the engine and the UI.

use std::collections::BTreeMap;

use crate::{Effect, Led, Rgb, Zone};

/// How one zone is lit.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "serde_repr::ZoneRepr", into = "serde_repr::ZoneRepr"))]
pub enum ZoneMode {
    /// Follows the global effect.
    #[default]
    Global,
    /// Always off.
    Off,
    /// Its own effect.
    Custom(Effect),
}

/// Per-device settings.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct DeviceScene {
    pub enabled: bool,
    /// The color this device must emit to show "white". LEDs usually run blue:
    /// a warmer white point (e.g. `#FFD0A0`) corrects every color of the device.
    pub white_point: Rgb,
    /// Overrides by zone name. Missing zones follow the global effect.
    pub zones: BTreeMap<String, ZoneMode>,
}

impl Default for DeviceScene {
    fn default() -> Self {
        Self { enabled: true, white_point: Rgb::WHITE, zones: BTreeMap::new() }
    }
}

impl DeviceScene {
    pub fn zone(&self, name: &str) -> &ZoneMode {
        static GLOBAL: ZoneMode = ZoneMode::Global;
        self.zones.get(name).unwrap_or(&GLOBAL)
    }

    /// Sets a zone, dropping the entry when it is back to the default.
    pub fn set_zone(&mut self, name: &str, mode: ZoneMode) {
        if mode == ZoneMode::Global {
            self.zones.remove(name);
        } else {
            self.zones.insert(name.to_owned(), mode);
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The complete lighting state.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub effect: Effect,
    /// Global brightness, 0–255.
    pub brightness: u8,
    /// Settings by device id (`VID:PID`, e.g. `048D:5702`).
    pub devices: BTreeMap<String, DeviceScene>,
}

impl Default for Scene {
    fn default() -> Self {
        Self { effect: Effect::Static { color: Rgb::WHITE }, brightness: 255, devices: BTreeMap::new() }
    }
}

impl Scene {
    pub fn device(&self, id: &str) -> DeviceScene {
        self.devices.get(id).cloned().unwrap_or_default()
    }

    /// Mutable access, creating the entry on demand.
    pub fn device_mut(&mut self, id: &str) -> &mut DeviceScene {
        self.devices.entry(id.to_owned()).or_default()
    }

    /// Removes entries equal to the defaults (keeps the config file tidy).
    pub fn prune(&mut self) {
        self.devices.retain(|_, d| !d.is_default());
    }

    /// Whether anything visible changes over time.
    pub fn is_animated(&self) -> bool {
        if self.effect.is_animated() {
            return true;
        }
        self.devices
            .values()
            .filter(|d| d.enabled)
            .flat_map(|d| d.zones.values())
            .any(|z| matches!(z, ZoneMode::Custom(e) if e.is_animated()))
    }

    /// Renders one device. `leds` is the flattened LED list of `zones`.
    pub fn render(&self, device_id: &str, zones: &[Zone], leds: &[Led], t_ms: u64, out: &mut [Rgb]) {
        debug_assert_eq!(leds.len(), out.len());
        let settings = self.devices.get(device_id);
        if settings.is_some_and(|d| !d.enabled) || self.brightness == 0 {
            out.fill(Rgb::BLACK);
            return;
        }

        self.effect.render(t_ms, leds, out);
        if let Some(d) = settings {
            let mut start = 0;
            for z in zones {
                let range = start..start + z.len();
                start = range.end;
                match d.zone(&z.name) {
                    ZoneMode::Global => {}
                    ZoneMode::Off => out[range].fill(Rgb::BLACK),
                    ZoneMode::Custom(e) => e.render(t_ms, &leds[range.clone()], &mut out[range]),
                }
            }
        }

        // White balance and brightness folded into one gain per channel.
        let wp = settings.map_or(Rgb::WHITE, |d| d.white_point);
        let gain = |c: u8| ((u16::from(c) * u16::from(self.brightness) + 127) / 255) as u8;
        let (gr, gg, gb) = (gain(wp.r), gain(wp.g), gain(wp.b));
        if (gr, gg, gb) != (255, 255, 255) {
            for c in out.iter_mut() {
                *c = c.scale_channels(gr, gg, gb);
            }
        }
    }
}

#[cfg(feature = "serde")]
mod serde_repr {
    use super::{Effect, ZoneMode};
    use serde::{Deserialize, Serialize};

    /// TOML form: `"global"`, `"off"` or an effect table.
    #[derive(Clone, Serialize, Deserialize)]
    #[serde(untagged)]
    pub enum ZoneRepr {
        Keyword(Keyword),
        Effect(Effect),
    }

    #[derive(Clone, Copy, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum Keyword {
        Global,
        Off,
    }

    impl From<ZoneRepr> for ZoneMode {
        fn from(r: ZoneRepr) -> Self {
            match r {
                ZoneRepr::Keyword(Keyword::Global) => Self::Global,
                ZoneRepr::Keyword(Keyword::Off) => Self::Off,
                ZoneRepr::Effect(e) => Self::Custom(e),
            }
        }
    }

    impl From<ZoneMode> for ZoneRepr {
        fn from(m: ZoneMode) -> Self {
            match m {
                ZoneMode::Global => Self::Keyword(Keyword::Global),
                ZoneMode::Off => Self::Keyword(Keyword::Off),
                ZoneMode::Custom(e) => Self::Effect(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> (Vec<Zone>, Vec<Led>) {
        let zones = vec![Zone::linear("fans", 3), Zone::linear("logo", 1)];
        let leds = zones.iter().flat_map(|z| z.leds.clone()).collect();
        (zones, leds)
    }

    fn render(scene: &Scene) -> Vec<Rgb> {
        let (zones, leds) = device();
        let mut out = vec![Rgb::BLACK; leds.len()];
        scene.render("dev", &zones, &leds, 0, &mut out);
        out
    }

    #[test]
    fn global_effect_by_default() {
        let s = Scene::default();
        assert!(render(&s).iter().all(|&c| c == Rgb::WHITE));
    }

    #[test]
    fn zone_overrides() {
        let mut s = Scene::default();
        let red = Rgb::new(255, 0, 0);
        let d = s.device_mut("dev");
        d.set_zone("fans", ZoneMode::Off);
        d.set_zone("logo", ZoneMode::Custom(Effect::Static { color: red }));
        assert_eq!(render(&s), vec![Rgb::BLACK, Rgb::BLACK, Rgb::BLACK, red]);
        assert!(!s.is_animated());
        s.device_mut("dev").set_zone("logo", ZoneMode::Custom(Effect::wave()));
        assert!(s.is_animated());
        s.device_mut("dev").enabled = false;
        assert!(!s.is_animated(), "disabled devices don't animate");
        assert!(render(&s).iter().all(|&c| c == Rgb::BLACK));
    }

    #[test]
    fn white_point_and_brightness() {
        let mut s = Scene { brightness: 128, ..Scene::default() };
        s.device_mut("dev").white_point = Rgb::new(255, 200, 100);
        assert_eq!(render(&s)[0], Rgb::new(128, 100, 50));
        s.brightness = 0;
        assert_eq!(render(&s)[0], Rgb::BLACK);
    }

    #[test]
    fn prune_and_reset() {
        let mut s = Scene::default();
        s.device_mut("dev").set_zone("fans", ZoneMode::Off);
        s.device_mut("other");
        s.prune();
        assert_eq!(s.devices.keys().collect::<Vec<_>>(), ["dev"]);
        s.device_mut("dev").set_zone("fans", ZoneMode::Global);
        s.prune();
        assert!(s.devices.is_empty());
    }
}
