# Glint

**Ultra-light, private, native RGB lighting controller for Windows.**

Glint is a tiny alternative to heavyweight RGB suites. It is a single native
executable (Rust, no runtime, no web engine) that drives your PC's lighting
directly over USB HID.

- **Private by construction**: no network code, no account, no telemetry. The
  dependency tree has no HTTP/socket crate; check `Cargo.lock`.
- **Light**: about 1 MB on disk, a few MB of RAM. A static color costs **0 % CPU
  and 0 USB traffic**: it is drawn once, then the render thread sleeps.
  Animations only send the LEDs that changed.
- **Native UI**: a tray icon that shows the current color, a Windows menu, and
  the Windows color picker.
- **Robust**: handles hot-plug, sleep/resume and Explorer restarts. A device that
  fails is re-detected with backoff.
- **Safe**: never writes device flash or calibration, and never touches SMBus
  (RAM). Every change is volatile, and quitting hands control back to the
  firmware.

## Supported hardware

| Device | USB id | What works |
|---|---|---|
| Gigabyte RGB Fusion 2 USB (ITE IT5702 / IT8297): Z690/Z790/B760… boards | `048D:5702`, `048D:8297` | Onboard LEDs + both 5 V ARGB headers (fans, AIO, strips) |
| Logitech G502 HERO (wired), HID++ 2.0 | `046D:C08B` | Every lighting zone |
| SteelSeries Apex Pro TKL Gen 3 (wired) | `1038:1642` | Per-key RGB |

Adding a device means writing one module in `crates/glint-drivers` and adding
one table entry. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Usage

Run `glint.exe`. An icon appears in the notification area. Click it for:

- solid colors and a custom color picker, breathing, spectrum, rainbow wave, off
- brightness
- start with Windows
- open or reload the config, open the log

Settings live in `%APPDATA%\Glint\config.toml`:

```toml
brightness = 100   # %
fps = 30           # frame rate for animated effects

[effect]
type = "static"    # off | static | breathing | spectrum | wave
color = "#FFFFFF"

[gigabyte]
argb_leds = [120, 120]   # LEDs chained on D_LED1 / D_LED2
```

The command line is useful for diagnostics:

```
glint devices          list detected devices and zones
glint color #FF4000    set every device to one color
glint off              turn everything off
```

> Close other RGB software (SignalRGB, OpenRGB, RGB Fusion, G HUB lighting,
> SteelSeries GG lighting) before running Glint. Two programs driving the same
> controller fight each other.

## Building

Requirements: Rust stable. With the `x86_64-pc-windows-gnu` toolchain you don't
need Visual Studio.

```
cargo test --workspace
cargo build --release     # → target/release/glint.exe
```

## License

GPL-3.0-or-later. Protocol knowledge comes from public reverse-engineering work,
notably [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) and
[Solaar](https://github.com/pwr-Solaar/Solaar), both GPL. Glint's code is an
independent implementation.
