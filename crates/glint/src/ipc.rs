//! Communication between the tray process (owns the hardware) and the settings
//! window process (pure UI, exits when closed so it costs nothing at rest).
//!
//! * tray → UI: `devices.toml` (inventory of detected devices), rewritten on change.
//! * UI → tray: `WM_COPYDATA` carrying a complete config as TOML. The tray
//!   applies it instantly (live preview) and is the only one to save it.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// Window class of the tray's hidden window, used to find it.
pub const TRAY_CLASS: &str = "GlintTray";
/// `COPYDATASTRUCT::dwData` tag for "apply this config".
pub const COPYDATA_SET_CONFIG: usize = 0x474C_4E54; // "GLNT"
/// Posted to the tray to show the settings window.
pub const OPEN_SETTINGS_MESSAGE: &str = "Glint.OpenSettings";
/// Posted to the tray to make it exit cleanly (used by the updater).
pub const QUIT_MESSAGE: &str = "Glint.Quit";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Inventory {
    pub devices: Vec<DeviceInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// `VID:PID`, key of `Config::devices`.
    pub id: String,
    pub name: String,
    pub zones: Vec<ZoneInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoneInfo {
    pub name: String,
    pub leds: usize,
}

impl Inventory {
    pub fn path() -> PathBuf {
        Config::dir().join("devices.toml")
    }

    pub fn load() -> Self {
        fs::read_to_string(Self::path()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, format!("# Généré par Glint : périphériques détectés.\n\n{text}"))?;
        fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_round_trip() {
        let inv = Inventory {
            devices: vec![DeviceInfo {
                id: "048D:5702".into(),
                name: "Gigabyte".into(),
                zones: vec![ZoneInfo { name: "ARGB 1".into(), leds: 12 }],
            }],
        };
        let text = toml::to_string_pretty(&inv).unwrap();
        assert_eq!(toml::from_str::<Inventory>(&text).unwrap(), inv);
    }
}
