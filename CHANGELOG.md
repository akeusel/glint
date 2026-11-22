# Changelog

All notable changes are listed here. Versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

### Added
- English and French. Glint follows the Windows display language, or the language picked in the settings window. The window switches live; the menu, command line and uninstaller follow.
- `glint identify [n]`: blocks of any size; `glint identify 1` shows each LED's position, to count LEDs exactly.
- A **General** page in the settings window: "Start with Windows", the language, and shortcuts to the configuration file and the log.
- Hand edits of `config.toml` apply as soon as the settings window is open; an invalid file is reported in its status line.
- RAM lighting for Corsair DDR5 kits (Dominator Titanium / Platinum, Vengeance RGB) through an optional, minimal Windows service (`glint-ramd`), isolated from the app.
- Native `uninstall.exe`:
  - a single confirmation dialog, with an option to delete your settings;
  - removes the RAM service after a UAC prompt;
  - cleans up the files Glint generated.
- Embedded icon, version information and application manifest in every executable: crisp menus and dialogs on high-DPI screens.
- `SECURITY.md`: how to report vulnerabilities, and the threat model.
- `LICENSE`: the full GPL-3.0 text.

### Changed
- The tray menu is down to the essentials: open Glint, lighting on/off (back to the previous effect), effect, color, quit. Everything else is in the settings window.
- Zone names are now English in `config.toml` ("Keyboard", "Main", "DIMM 1"…) and translated on screen. Settings saved under the former French names are migrated automatically.
- Install scripts and `glint-ramd` diagnostics are in English.
- Every value of the configuration is bounded:
  - effect periods and scales;
  - number of devices and zones;
  - size of the file and of the messages from the settings window.

### Fixed
- The settings window no longer overwrites the running app's settings with defaults when it finds no `config.toml` (for example when the app was started from a sandboxed process with its own copy of `%APPDATA%`).
- Logitech G502 HERO: only the logo is shown. The firmware also lists a "primary" zone that has no LED on this mouse.
- The shared SMBus mutex, when the RAM service creates it, can now still be used by monitoring tools running as administrator.

## [0.1.0]

### Added
- First version: tray app with a settings window, per-device and per-zone control.
- Supported devices:
  - Gigabyte RGB Fusion 2 (motherboard and ARGB headers);
  - Logitech G502 HERO;
  - SteelSeries Apex Pro TKL Gen 3.
