# Glint

**Ultra-light, private, native RGB lighting controller for Windows.**

Glint is a lightweight alternative to heavyweight RGB suites: a single native
executable (Rust) that drives your PC's lighting directly over USB HID.

- **Private by construction**: no network code, no account, no telemetry. The
  dependency tree has no HTTP/socket crate; check `Cargo.lock`.
- **Light at rest**: the always-on part uses about 12 MB of RAM (2 MB
  private). A static scene costs **0 % CPU and 0 USB traffic**: it is drawn
  once, then the render thread sleeps.
- **A real settings window** that costs nothing when closed: it runs as a
  separate process (about 24 MB while open) and exits when you close it.
- **Per-device and per-zone control**: turn the fans off and keep the keyboard
  and mouse on, or give one zone its own color with the built-in color picker.
- **English and French**: follows the Windows display language, or the one you
  pick in the settings.
- **Robust**: handles hot-plug, sleep/resume and Explorer restarts. A device that
  fails is re-detected with backoff.
- **Safe**: never writes device flash or calibration. Every change is volatile,
  and quitting hands control back to the firmware. RAM lighting is optional and
  isolated in a tiny service that can only reach the RGB controllers: the SPD
  and the voltage regulator are unreachable by construction (see below).

## Supported hardware

| Device | USB id | What works |
|---|---|---|
| Gigabyte RGB Fusion 2 USB (ITE IT5702 / IT8297): Z690/Z790/B760… boards | `048D:5702`, `048D:8297` | Onboard LEDs + both 5 V ARGB headers (fans, AIO, strips) |
| Logitech G502 HERO (wired), HID++ 2.0 | `046D:C08B` | Logo |
| SteelSeries Apex Pro TKL Gen 3 (wired) | `1038:1642` | Per-key RGB |
| Corsair Dominator Titanium DDR5 (also Dominator Platinum / Vengeance RGB DDR5), Intel chipsets | SMBus `0x18-0x1F` | Every LED of every stick (optional RAM service) |

Adding a device means writing one module in `crates/glint-drivers` and adding
one table entry. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Usage

Glint sits in the notification area.

- **Left click**: the settings window. Pick the global effect, a color (palette
  or hue/saturation field), speed and brightness. For each device you can
  switch it on or off and set each zone to "global effect", "off" or its own
  color. Changes apply live. The **General** page has "Start with Windows" and
  the language (same as Windows, English or French), and opens the
  configuration file and the log.
- **Right click**: a short menu: lighting on/off (back to the previous effect),
  effect, color, and quit.

Settings live in `%APPDATA%\Glint\config.toml`. The file is readable by humans,
and the window keeps it up to date. Changes you save by hand apply as soon as
the settings window is open:

```toml
brightness = 100
fps = 30
language = "system"    # system | en | fr

[effect]
type = "wave"          # off | static | breathing | spectrum | wave

[gigabyte]
argb_leds = [12, 12]   # LEDs on D_LED1 / D_LED2

[devices."048D:5702"]  # motherboard
white_point = "#FFD9B8"   # optional: per-device white balance (config file only)

[devices."048D:5702".zones]
"ARGB 2 (D_LED2)" = "off"
```

The command line is useful for diagnostics:

```
glint devices          list detected devices and zones
glint color #FF4000    set every device to one color
glint identify [n]     color ARGB headers in blocks of n LEDs (10) to count them;
                       `glint identify 1` gives each LED its own color
glint quit             close Glint cleanly
```

> Close other RGB software (SignalRGB, OpenRGB, RGB Fusion, G HUB lighting,
> SteelSeries GG lighting) before running Glint. Two programs driving the same
> controller fight each other.

## Install

1. Download **[Glint-Setup.exe](https://github.com/akeusel/glint/releases/latest/download/Glint-Setup.exe)**
   from the [latest release](https://github.com/akeusel/glint/releases/latest).
2. Open it and click **Install**.

That's all: no administrator rights, nothing else to install. Glint goes to
`%LOCALAPPDATA%\Programs\Glint`, appears in the Start menu and in
Settings → Apps (publisher "Glint"), and starts in the notification area.

Or from PowerShell, in one line. It downloads the latest installer, checks
its SHA-256 against the release, clears the "downloaded from the Internet"
mark and opens it:

```powershell
irm https://raw.githubusercontent.com/akeusel/glint/main/scripts/get.ps1 | iex
```

Or ask an AI agent with terminal access (Claude Code, Codex…):

```text
Install Glint from https://github.com/akeusel/glint for me
```

The agent finds the instructions in [CLAUDE.md](CLAUDE.md) and runs the line above.

> The installer is not code-signed yet. Windows SmartScreen may say it
> doesn't recognize the app: choose **More info → Run anyway**. On a PC
> where **Smart App Control** is on, Windows refuses unsigned apps outright;
> see [Known limitations](#known-limitations).

`Glint-Setup.exe --silent` installs or updates without any window (exit code
0 on success; add `--no-autostart` to skip "start with Windows").

**Update**: run the newer `Glint-Setup.exe`. It closes Glint, replaces it and
restarts it. Your settings stay.

**Uninstall**: Settings → Apps → Glint → Uninstall (or "Uninstall Glint…" in
the installer). One dialog confirms, with an option to delete your settings
as well. The uninstaller then:

- closes Glint, so the lighting goes back to the firmware;
- removes the program, the shortcut, the autostart and "Installed apps"
  entries, the RAM service (after a UAC prompt) and the files Glint generated.

`uninstall.exe /quiet` does the same without any dialog, and `/purge` also
removes the settings.

**Moving to a new PC**: copy `%APPDATA%\Glint\config.toml` (your colors,
effects and LED counts) and put it back at the same place after installing.

### RAM lighting (optional)

RAM sits on the SMBus, which only an administrator can reach. The bus also
carries the memory's SPD (timings) and PMIC (voltage regulator). So Glint
handles RAM in a separate, minimal Windows service, `glint-ramd`, and the app
itself stays unprivileged. The service:

- uses the signed [PawnIO](https://pawnio.eu) driver and refuses any module
  that doesn't match a pinned SHA-256;
- can only reach addresses `0x18-0x1F` and a handful of volatile registers. The
  allowlist is enforced on every transaction and tested exhaustively;
- refuses to run unless the firmware reports Corsair DDR5 modules and the
  chipset write-protects the SPD;
- takes no address or register from the app. The app can only send each stick
  its colors.

In the installer, switch on **RAM lighting** (Windows asks for permission
once). It needs the PawnIO driver: if it is missing, **Get PawnIO** installs it
through winget, from its publisher.

`glint-ramd probe` (as administrator) prints a read-only diagnosis: driver,
chipset, SPD protection, slots and controllers. Uninstalling Glint also removes
the service.

## Building

Requirements:
- Rust stable (MSVC toolchain): `winget install --id Rustlang.Rustup -e`.
- Visual Studio Build Tools with the "Desktop development with C++" workload.

```powershell
cargo test --workspace
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1   # → dist\Glint-Setup-<version>.exe
powershell -ExecutionPolicy Bypass -File scripts\install.ps1         # or: build and install directly
```

`build-release.ps1` builds the app, the uninstaller and the RAM service,
fetches the pinned PawnIO module, then packs them all into the installer. The
executables link the C runtime statically: no redistributable is needed.

**Releases** are built by GitHub Actions: bump `version` in `Cargo.toml`, add
the section to `CHANGELOG.md`, then push a tag (`git tag v1.2.0; git push
origin v1.2.0`). The workflow tests, builds `Glint-Setup.exe` on a clean
Windows runner and publishes it with its SHA-256. Every push is checked
(format, Clippy, tests) and its installer is screenshotted.

The icons are generated by `python scripts/gen_icons.py`, which uses only the
standard library.

## Known limitations

- **No code signature yet.** Free signing through the SignPath Foundation
  (open-source program) is being requested; see
  [CODE_SIGNING.md](CODE_SIGNING.md). Until then SmartScreen warns once, and **Smart
  App Control** (Windows 11, when it is on) blocks the installer and local
  builds. Smart App Control can only be turned off in Windows Security → App
  & browser control, and not turned back on without reinstalling Windows.
- Windows x64 only. Supported devices are listed above; others are ignored.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). The settings UI uses [Slint](https://slint.dev) under its
GPL-3.0 option. Protocol knowledge comes from public reverse-engineering work,
notably [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) and
[Solaar](https://github.com/pwr-Solaar/Solaar), both GPL. Glint's code is an
independent implementation.
