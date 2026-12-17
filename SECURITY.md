# Security

## Reporting a vulnerability

Please report vulnerabilities privately, through GitHub's **Security → Report a vulnerability** form on this repository, not in a public issue. You should get an answer within a week. Fixes ship as a new release with a note in [CHANGELOG.md](CHANGELOG.md).

## Threat model

Glint drives lighting hardware, so it mainly protects two things: the machine's hardware state and the user's privacy.

| Component | Privileges | Attack surface | Mitigations |
|---|---|---|---|
| `glint.exe` (tray + settings) | user | `config.toml`, `WM_COPYDATA` from the user's own processes | Strict TOML parsing, size limit (1 MiB), every value clamped. No network code at all. |
| `Glint-Setup.exe` | user, plus one optional UAC prompt | none (its payload is compiled in; flags only) | Installs per user from known folders. The elevated mode (`--install-ram-service`) has no window and no input but its own payload; it checks the PawnIO module's pinned SHA-256 before installing the service in `Program Files`. `scripts/get.ps1` refuses an installer whose SHA-256 differs from the release's. |
| `uninstall.exe` | user, plus one optional UAC prompt | none (no input except two flags) | Paths come from the shell's known folders, never from environment variables. The elevated part takes no path and only removes the `GlintRam` service. |
| `glint-ramd.exe` (`GlintRam` service) | SYSTEM | local pipe `\\.\pipe\Glint.Ram` | See below. |

### RAM service

- **Least privilege**:
  - Installed in `Program Files`, which only administrators can write, with a quoted path.
  - Keeps only `SeChangeNotifyPrivilege` and `SeCreateGlobalPrivilege`.
  - Restarts automatically on failure.
- **Narrow interface**:
  - One client at a time, and remote clients are rejected.
  - The pipe DACL lets the interactive user exchange messages but not create pipe instances.
  - The request format is fixed and parsed strictly (`glint-core/src/ram_proto.rs`). A client can only send colors to a stick the service detected. It never supplies an SMBus address or register.
  - The client checks that the pipe server runs in session 0 and connects at `SECURITY_IDENTIFICATION`, so the server cannot impersonate it.
- **Hardware allowlist**, enforced by the bus backend on every transaction (`glint-smbus/src/policy.rs`, tested exhaustively):
  - Addresses: only `0x18-0x1F`.
  - Registers: only a few volatile ones.
  - Out of reach: SPD, PMIC, thermal sensors, RCD, bootloader and stored-configuration registers.
- **Preconditions**: all of these must hold, or nothing is written.
  - The firmware reports Corsair DDR5 modules.
  - The PawnIO module matches a pinned SHA-256.
  - The SMBus controller is Intel.
  - The chipset write-protects the SPD.
  - Each controller's info block passes its CRC.
- **Interoperability**:
  - Glint uses the system-wide SMBus mutex (`Global\Access_SMBUS.HTP.Method`).
  - The mutex has an explicit DACL, so monitoring tools running as administrator can still use it.

## Supply chain

- Dependencies are pinned by `Cargo.lock` and builds use `--locked`. There is no networking code: no HTTP or socket crate in `cargo tree`, and no use of `std::net`.
- The only file downloaded during install is the PawnIO SMBus module, pinned by SHA-256 (archive and module).
- Release builds use `panic = "abort"`, LTO and a static CRT. They need no redistributable, and every executable restricts run-time DLL loading to System32. The uninstaller runs its temporary copy from a private folder it just created.
