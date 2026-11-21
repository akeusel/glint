# Architecture

```
crates/
  glint-core      pure types: Rgb, Zone/Led, Device trait, FrameCache, Effect, Scene   (no I/O, no unsafe)
  glint-hid       Hid trait + Win32 backend (cfgmgr32 + hid.dll) + MockHid            (the only FFI for devices)
  glint-drivers   fusion2 / hidpp / apex drivers, generic over Hid, + registry         (protocol logic, unit-tested)
  glint           the app: tray + engine, settings window (Slint), config, IPC, CLI
```

Dependencies only point down: `glint → glint-drivers → glint-hid → glint-core`.

## Processes

One exe, three modes:

| Mode | Lifetime | Role |
|---|---|---|
| `glint` | always on | Tray icon + engine thread. **Only owner of the hardware and only writer of `config.toml`.** |
| `glint settings` | while the window is open | Slint UI. Edits a `Config` and sends it to the tray. |
| `glint <command>` | one shot | CLI (diagnostics, `quit` for the updater). |

The settings window lives in its own process so that the UI toolkit, its fonts
and its renderer only exist while it is open. Closing it gives all of that
memory back.

### IPC (`ipc.rs`)

- **UI → tray**: `WM_COPYDATA` to the tray's hidden window (class `GlintTray`),
  carrying the whole config as TOML. The tray applies it immediately, which
  gives a live preview. It saves the file with a 400 ms debounce so that slider
  drags don't hammer the disk.
- **tray → UI**: `%APPDATA%\Glint\devices.toml`, the inventory of open devices
  and zones. The tray rewrites it when devices change, and the UI watches it and
  `config.toml`, so edits made from the tray menu show up in the window.
- Registered window messages `Glint.OpenSettings` (a second launch opens the
  window) and `Glint.Quit` (clean exit for the updater).

## Data flow

```
 settings window ─WM_COPYDATA─▶ tray (Config) ─Command::SetScene─▶ engine thread
                                                                     │
                                Scene::render(device, zones, t) ◀────┘
                                   global effect → zone overrides → white balance × brightness
                                                                     │
                                Device::write(&[Rgb])  (FrameCache diff) ─▶ Hid reports
```

- **Engine** (`engine.rs`): owns every `Device`. It blocks on its channel when
  the scene is static. When the scene is animated it wakes at `fps`. It re-scans
  on hot-plug (debounced), backs off when a device keeps failing, and reports
  the device list through a callback.
- **Scene** (`glint-core/scene.rs`): pure rendering of the global effect plus
  per-device (`enabled`, `white_point`) and per-zone (`global`, `off`, or a
  custom effect) settings.

## Design rules

1. **No network, ever.** No crate that can open sockets.
2. **Volatile only.** No flash, calibration or profile writes. `release()`
   returns control to the firmware.
3. **Zero work when idle.** A static scene does no wake-ups and sends no packets.
   The UI does not exist unless it is open.
4. **Exact report sizes.** `glint-hid` pads every report to the length the
   device declares (`HidP_GetCaps`).
5. **Testable protocols.** Drivers are generic over `Hid`. Every packet layout
   is checked in unit tests with `MockHid`.

## Adding a device

1. Write `crates/glint-drivers/src/<name>.rs` with `VID`, `PIDS`,
   `select(&[HidInfo])` and a type implementing `Device`.
2. Add one `DriverEntry` to `DRIVERS` in `crates/glint-drivers/src/lib.rs`.
3. Add packet tests with `MockHid` and a protocol note in `docs/protocols/`.
