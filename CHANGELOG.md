# Changelog

All notable changes are listed here. Versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

## [1.0.1] - 2026-12-18

### Added
- One-line install or update from PowerShell, `scripts/get.ps1`: downloads the latest `Glint-Setup.exe`, checks its SHA-256 against the release, clears the Internet mark and opens it. AI agents are pointed to it by `CLAUDE.md`.
- `CODE_SIGNING.md`: the code signing policy (free signing requested from the SignPath Foundation).
- `THIRD_PARTY_NOTICES`: the licenses of what the installer ships, installed next to Glint.

### Changed
- `scripts/install.ps1` builds the installer and runs it; `scripts/ram-service.ps1` is gone (the installer sets up the RAM service).
- `uninstall.exe /quiet` waits until the uninstall is complete and returns its result.

### Fixed
- A `config.toml` that fails to load is no longer overwritten by defaults on the next change; quitting no longer drops a change made less than half a second before.
- Clicking the tray icon while the settings window is open brings that window forward instead of starting a second one.
- RAM service: a client that connects without completing the handshake is disconnected after 30 s, so it cannot block Glint.
- Logitech HID++: the mouse is handed back to its firmware even when the last lighting command fails.
- Less work while dragging a slider, and no preview redraw while the lighting is static.

## [1.0.0] - 2026-12-06

### Added
- **`Glint-Setup.exe`**: one file to download, nothing else to install. A small window in the style of the app: start with Windows, optional RAM lighting, one button. It updates an existing install in place (closes Glint, keeps your settings), lists Glint in Settings → Apps with "Glint" as publisher, and links to the uninstaller. Optional RAM lighting asks for administrator rights once.
- `Glint-Setup.exe --silent`: installs or updates without a window (for scripts and package managers); its steps go to `%TEMP%\Glint-Setup.log`.
- `scripts/build-release.ps1` builds the installer; pushing a `v*` tag builds it on GitHub Actions and publishes it as a release. Every push is checked: format, Clippy, tests, and an end-to-end install, update and uninstall of the built installer on a clean Windows.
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
- Executables name "Glint" as their company and copyright holder.
- `scripts/install.ps1` stays, for building and installing from source.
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

## [0.1.0] - 2026-11-21

### Added
- First version: tray app with a settings window, per-device and per-zone control.
- Supported devices:
  - Gigabyte RGB Fusion 2 (motherboard and ARGB headers);
  - Logitech G502 HERO;
  - SteelSeries Apex Pro TKL Gen 3.

[Unreleased]: https://github.com/akeusel/glint/compare/v1.0.1...HEAD
[1.0.1]: https://github.com/akeusel/glint/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/akeusel/glint/releases/tag/v1.0.0
