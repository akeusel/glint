# Architecture

```
crates/
  glint-core      pure types: Rgb, Zone/Led, Device trait, FrameCache, Effect   (no I/O, no unsafe)
  glint-hid       Hid trait + Win32 backend (cfgmgr32 + hid.dll) + MockHid     (the only FFI for devices)
  glint-drivers   fusion2 / hidpp / apex drivers, generic over Hid, + registry  (protocol logic, unit-tested)
  glint           the app: engine thread, config, tray UI, CLI                 (Windows glue)
```

Dependencies only point down: `glint → glint-drivers → glint-hid → glint-core`.

## Data flow

```
 tray menu / config ──Command──▶ engine thread ──Effect::render──▶ per-device buffer
                                      │                                   │
                                      └──────── Device::write(&[Rgb]) ◀───┘
                                                   │  (FrameCache diff)
                                                   ▼
                                            Hid::send_feature / write
```

- **UI thread** (`tray.rs`): runs the Win32 message loop, edits `Config`, sends
  `Command`s. It never does USB I/O, so the menu never freezes.
- **Engine thread** (`engine.rs`): owns every `Device`. It blocks on its channel
  when the scene is static. When the scene is animated it wakes at `fps`. It
  re-scans on hot-plug (debounced) and backs off when a device keeps failing.
- **Drivers**: they translate a flat `&[Rgb]` frame (zone order) into packets.
  They must skip unchanged data (`FrameCache`) and resend everything after an
  error.

## Design rules

1. **No network, ever.** No crate that can open sockets.
2. **Volatile only.** No flash, calibration or profile writes. `release()`
   returns control to the firmware.
3. **Zero work when idle.** A static scene does no wake-ups and sends no packets.
4. **Exact report sizes.** `glint-hid` pads every report to the length the
   device declares (`HidP_GetCaps`), so we never hard-code lengths that differ
   between firmwares.
5. **Testable protocols.** Drivers are generic over `Hid`. Every packet layout
   is checked in unit tests with `MockHid`, with no hardware needed.

## Adding a device

1. Write `crates/glint-drivers/src/<name>.rs` with `VID`, `PIDS`,
   `select(&[HidInfo])` and a type implementing `Device`.
2. Add one `DriverEntry` to `DRIVERS` in `crates/glint-drivers/src/lib.rs`.
3. Add packet tests with `MockHid` and a protocol note in `docs/protocols/`.
