//! User settings, stored as TOML in `%APPDATA%\Glint\config.toml`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use glint_core::{Effect, Rgb};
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
        }
    }
}

impl Default for GigabyteConfig {
    fn default() -> Self {
        Self { argb_leds: [120, 120] }
    }
}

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
            Ok(text) => toml::from_str::<Self>(&text).map(Self::sanitized).map_err(|e| e.to_string()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let cfg = Self::default();
                cfg.save(path).map_err(|e| e.to_string())?;
                Ok(cfg)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Atomic save: write a temp file, then rename over the old one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let body = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let text = format!(
            "# Glint – configuration. Modifiable à la main ; menu « Recharger » pour appliquer.\n\
             # effect.type : off | static | breathing | spectrum | wave\n\n{body}"
        );
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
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

    pub fn driver_config(&self, board: Option<String>) -> DriverConfig {
        DriverConfig { fusion2_strip_leds: self.gigabyte.argb_leds, board }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let c = Config { effect: Effect::Wave { period_ms: 3000, scale: 2.0 }, ..Config::default() };
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), c);
    }

    #[test]
    fn partial_files_use_defaults() {
        let c: Config = toml::from_str("[effect]\ntype = \"breathing\"\ncolor = \"#FF0000\"\n").unwrap();
        assert_eq!(c.effect, Effect::Breathing { color: Rgb::new(255, 0, 0), period_ms: 4000 });
        assert_eq!(c.fps, 30);
        assert_eq!(c.gigabyte.argb_leds, [120, 120]);
    }

    #[test]
    fn sanitizes_values() {
        let c: Config = toml::from_str("brightness = 250\nfps = 0\n").unwrap();
        let c = c.sanitized();
        assert_eq!((c.brightness, c.fps), (100, 1));
        assert_eq!(c.brightness_level(), 255);
        assert_eq!(Config { brightness: 50, ..Config::default() }.brightness_level(), 128);
    }

    #[test]
    fn rejects_bad_colors() {
        assert!(toml::from_str::<Config>("[effect]\ntype = \"static\"\ncolor = \"rouge\"\n").is_err());
    }
}
