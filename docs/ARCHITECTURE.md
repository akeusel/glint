# Architecture

```
crates/
  glint-core      pure types: Rgb, Zone/Led, Device trait, FrameCache, Effect, Scene   (no I/O, no unsafe)
  glint-hid       Hid trait + Win32 backend (cfgmgr32 + hid.dll) + MockHid            (the only FFI for devices)
  glint-drivers   fusion2 / hidpp / apex drivers, generic over Hid, + registry         (protocol logic, unit-tested)
  glint           the app: tray + engine, settings window (Slint), config, IPC, CLI
  glint-smbus     Smbus trait, safety policy, PawnIO i801 backend, Corsair DDR5, SMBIOS  (privileged side only)
  glint-ramd      the RAM service: SCM glue, pipe server, diagnostics                  (the only admin process)
  glint-win       Win32 plumbing shared by the installer and uninstaller (folders, processes, registry, UAC)
  glint-setup     Glint-Setup.exe: Slint window, payload (compressed exes), shortcut, registration, RAM service setup
  glint-uninstall uninstall.exe: task dialog, process shutdown, service removal, cleanup
  glint-build     build-time only: icon, VERSIONINFO and manifest for every exe
```

Dependencies only point down:

- app: `glint → glint-drivers → glint-hid → glint-core`
- RAM service: `glint-ramd → glint-smbus → glint-core`, plus `glint-win`
- installer and uninstaller: `glint-setup`, `glint-uninstall → glint-win → glint-core`

`glint-smbus` is linked by the RAM service only.

## Processes

`glint.exe` runs in three modes; the RAM service is a separate exe:

| Process | Lifetime | Role |
|---|---|---|
| `glint` | always on | Tray icon + engine thread. **Only owner of the USB devices and only writer of `config.toml`.** |
| `glint settings` | while the window is open | Slint UI. Edits a `Config` and sends it to the tray. |
| `glint <command>` | one shot | CLI (diagnostics, `quit` for the updater). |
| `glint-ramd` (service `GlintRam`) | always on, optional | Owns the SMBus; serves the tray's RAM colors over a local pipe. |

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
  Outside changes to `config.toml` (hand edits) are forwarded to the tray,
  so they apply live; the window ignores the file for 1.5 s after its own
  edits, the time the tray takes to save them.
- Registered window messages `Glint.OpenSettings` (a second launch opens the
  window) and `Glint.Quit` (clean exit for the updater).

## RAM: privilege separation

RAM lighting sits on the SMBus. The same bus carries the memory's SPD EEPROM
(timings) and its PMIC (voltage regulator), and it is only reachable by an
administrator through a kernel driver. So it is isolated in a separate, tiny,
optional service:

```
 glint (user) ──\\.\pipe\Glint.Ram──▶ glint-ramd (GlintRam service, SYSTEM)
  corsair_ram.rs   ram_proto frames      ram.rs ─▶ corsair.rs ─▶ policy::check ─▶ PawnIO SmbusI801
```

- **Narrow protocol** (`glint-core/ram_proto.rs`): a client can list sticks and
  send a stick exactly its number of colors. It never sends an address or a
  register. Parsing is strict, the frame size is fixed, and there is one client
  at a time.
- **Allowlist in the backend** (`glint-smbus/policy.rs`): every transaction is
  checked inside the bus backend.
  - Addresses: only `0x18-0x1F`, the Corsair RGB controllers.
  - Registers: only the few that identify a controller, read its info block or
    push volatile colors.
  - The SPD, PMIC, thermal sensor, RCD, bootloader and stored-configuration
    registers are unreachable, and a test enumerates all of them.
- **Preconditions** (`glint-ramd/bus.rs`): all of these must hold first.
  - The firmware's SMBIOS reports Corsair DDR5 modules.
  - The PawnIO module matches a pinned SHA-256.
  - The controller is Intel.
  - The chipset write-protects the SPD (SPD_WD).
  - Each controller's info block passes its CRC and names a known Corsair DDR5
    product with direct mode.
  - There are no more controllers than Corsair modules.
- **Runtime safety**:
  - Glint takes the system-wide SMBus mutex (`Global\Access_SMBUS.HTP.Method`)
    shared with HWiNFO, LibreHardwareMonitor and the others.
  - Each stick gets at most 50 frames/s.
  - A stick is dropped after 3 consecutive failures.
  - After sleep, every stick is re-identified before it is written to.
- **Hardening**:
  - The service is installed in `Program Files` (admin-only), with a quoted
    path.
  - It keeps only the privileges it needs.
  - The pipe DACL gives the interactive user read and write data, with no
    instance creation, and rejects remote clients.
  - The client checks that the server runs in session 0 and connects at
    `SECURITY_IDENTIFICATION`, so the server cannot impersonate it.

Without the service, the RAM driver finds nothing and Glint behaves exactly as
before.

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

## Languages

Glint speaks English and French (`glint-core/i18n.rs`). `language` in
`config.toml` is `system` (Windows' display language), `en` or `fr`.

- **Settings window**: texts are English in `ui/settings.slint`, wrapped in
  `@tr()`. The French catalog, `crates/glint/translations/fr/LC_MESSAGES/glint.po`,
  is compiled into the exe (no file is read at run time).
  `slint::select_bundled_translation` switches the window live.
- **Rust texts** (tray menu, CLI, uninstaller): `lang.tr("English", "Français")`
  pairs next to the code that shows them, so a missing translation does not
  compile.
- **Zone names** are keys in `config.toml`, so drivers name zones in English
  and `i18n::zone_label` translates them for display only. Configs that use
  the former French names are migrated when loaded.

To add a language: add a `Lang` variant and a `.po` catalog, and give
`Lang::tr` one more argument. The compiler then lists every text to translate.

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

## Installer (`glint-setup`)

`Glint-Setup.exe` is one self-contained file. `build.rs` compresses the
release builds of `glint.exe`, `uninstall.exe`, `glint-ramd.exe` and the
pinned PawnIO module into it (`GLINT_PAYLOAD_DIR`, set by
`scripts/build-release.ps1`; without it the installer builds empty and says
so when run).

- The window runs unprivileged and installs per user:
  `%LOCALAPPDATA%\Programs\Glint`, the Start-menu shortcut (`IShellLinkW`),
  the `HKCU` "Installed apps" entry (publisher "Glint", `uninstall.exe`) and,
  if chosen, the autostart value Glint itself uses.
- An existing install is updated in place: Glint is asked to quit (lighting
  goes back to the firmware), the exes are replaced, Glint restarts. Settings
  in `%APPDATA%\Glint` are never touched.
- RAM lighting: the installer relaunches itself elevated with
  `--install-ram-service`, a mode with no window and no input other than its
  own payload. It checks the module's SHA-256, writes to
  `C:\Program Files\Glint` and creates or reconfigures the service with the
  same hardening as before (quoted path, restart on failure, two privileges,
  own service SID). Exit codes tell the window what went wrong.
- PawnIO itself is not bundled: "Get PawnIO" runs winget in a visible
  console, and the window enables the option once the driver appears. The
  installer has no network code.
- `--dry-run` shows the window and walks through the steps without changing
  anything (CI screenshots it on every push).

