//! User settings, stored as TOML in `%APPDATA%\Glint\config.toml`.
//!
//! The tray process is the only writer while it runs; the settings window
//! sends it a whole new `Config` (see `ipc.rs`).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use glint_core::{DeviceScene, Effect, Rgb, Scene};
use glint_drivers::DriverConfig;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Global brightness, 0–100 %.
    pub brightness: u8,
    /// Frame rate for animated effects (static effects cost nothing).
    pub fps: u8,
    pub effect: Effect,
    pub gigabyte: GigabyteConfig,
    /// Per-device overrides, by device id (`VID:PID`).
    pub devices: BTreeMap<String, DeviceScene>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GigabyteConfig {
    /// LEDs on the D_LED1 and D_LED2 motherboard headers.
    pub argb_leds: [u16; 2],
}

impl Default for Config {
    fn default() -> Self {
        Self {
            brightness: 100,
            fps: 30,
            effect: Effect::Static { color: Rgb::WHITE },
            gigabyte: GigabyteConfig::default(),
            devices: BTreeMap::new(),
        }
    }
}

impl Default for GigabyteConfig {
    fn default() -> Self {
        Self { argb_leds: [120, 120] }
    }
}

const HEADER: &str = "\
# Glint – configuration.
# Modifiable à la main, puis menu « Recharger la configuration ».
#
# effect.type : off | static | breathing | spectrum | wave
# [devices.\"VID:PID\"]          enabled, white_point (balance des blancs)
# [devices.\"VID:PID\".zones]    \"Nom de zone\" = \"global\" | \"off\" | { type = …, … }
";

impl Config {
    pub const MAX_FPS: u8 = 120;

    /// `%APPDATA%\Glint`.
    pub fn dir() -> PathBuf {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Glint")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("config.toml")
    }

    /// Loads the config; writes the defaults if the file does not exist yet.
    /// A broken file is reported and left untouched (defaults are used).
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let cfg = Self::default();
                cfg.save(path).map_err(|e| e.to_string())?;
                Ok(cfg)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str::<Self>(text).map(Self::sanitized).map_err(|e| e.to_string())
    }

    pub fn to_toml(&self) -> String {
        let mut tidy = self.clone();
        tidy.devices.retain(|_, d| *d != DeviceScene::default());
        // Serialising plain data cannot fail.
        toml::to_string_pretty(&tidy).unwrap_or_default()
    }

    /// Atomic save: write a temp file, then rename over the old one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, format!("{HEADER}\n{}", self.to_toml()))?;
        fs::rename(&tmp, path)
    }

    fn sanitized(mut self) -> Self {
        self.brightness = self.brightness.min(100);
        self.fps = self.fps.clamp(1, Self::MAX_FPS);
        for n in &mut self.gigabyte.argb_leds {
            *n = (*n).min(glint_drivers::fusion2::MAX_STRIP_LEDS);
        }
        self
    }

    /// Brightness as a 0–255 scale factor.
    pub fn brightness_level(&self) -> u8 {
        ((u16::from(self.brightness.min(100)) * 255 + 50) / 100) as u8
    }

    pub fn scene(&self) -> Scene {
        let mut scene =
            Scene { effect: self.effect.clone(), brightness: self.brightness_level(), devices: self.devices.clone() };
        scene.prune();
        scene
    }

    pub fn driver_config(&self, board: Option<String>) -> DriverConfig {
        DriverConfig { fusion2_strip_leds: self.gigabyte.argb_leds, board }
    }

    pub fn device_mut(&mut self, id: &str) -> &mut DeviceScene {
        self.devices.entry(id.to_owned()).or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glint_core::ZoneMode;

    #[test]
    fn round_trips_through_toml() {
        let mut c = Config { effect: Effect::Wave { period_ms: 3000, scale: 2.0 }, ..Config::default() };
        let d = c.device_mut("048D:5702");
        d.white_point = Rgb::new(255, 210, 170);
        d.set_zone("ARGB 1", ZoneMode::Off);
        d.set_zone("ARGB 2", ZoneMode::Custom(Effect::breathing(Rgb::new(0, 0, 255))));
        c.device_mut("1038:1642").enabled = false;
        let text = c.to_toml();
        assert_eq!(Config::parse(&text).unwrap(), c);
    }

    #[test]
    fn default_devices_are_not_written() {
        let mut c = Config::default();
        c.device_mut("046D:C08B");
        assert!(!c.to_toml().contains("046D"));
    }

    #[test]
    fn hand_written_zones() {
        let c = Config::parse(
            "[devices.\"048D:5702\".zones]\n\"ARGB 1\" = \"off\"\n\"ARGB 2\" = { type = \"static\", color = \"#00FF00\" }\n",
        )
        .unwrap();
        let d = &c.devices["048D:5702"];
        assert_eq!(d.zone("ARGB 1"), &ZoneMode::Off);
        assert_eq!(d.zone("ARGB 2"), &ZoneMode::Custom(Effect::Static { color: Rgb::new(0, 255, 0) }));
        assert_eq!(d.zone("LED 1"), &ZoneMode::Global);
        assert!(d.enabled);
    }

    #[test]
    fn partial_files_use_defaults() {
        let c = Config::parse("[effect]\ntype = \"breathing\"\ncolor = \"#FF0000\"\n").unwrap();
        assert_eq!(c.effect, Effect::Breathing { color: Rgb::new(255, 0, 0), period_ms: 4000 });
        assert_eq!(c.fps, 30);
        assert_eq!(c.gigabyte.argb_leds, [120, 120]);
    }

    #[test]
    fn sanitizes_values() {
        let c = Config::parse("brightness = 250\nfps = 0\n").unwrap();
        assert_eq!((c.brightness, c.fps), (100, 1));
        assert_eq!(c.brightness_level(), 255);
        assert_eq!(Config { brightness: 50, ..Config::default() }.brightness_level(), 128);
    }

    #[test]
    fn rejects_bad_colors() {
        assert!(Config::parse("[effect]\ntype = \"static\"\ncolor = \"rouge\"\n").is_err());
    }
}
