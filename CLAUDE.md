# Glint – notes for AI assistants and maintainers

Read this first: it is what is needed to pick the project up cold.

## What it is

Glint is a native, ultra-light RGB lighting controller for Windows, written in
Rust. It is released: version in `Cargo.toml`, history in `CHANGELOG.md`, and
users install it with `Glint-Setup.exe` from GitHub Releases.

- `README.md`: features, supported hardware, install, usage, build.
- `docs/ARCHITECTURE.md`: crates, processes, IPC, RAM privilege separation, installer.
- `docs/protocols/*.md`: the reverse-engineered device protocols.
- `SECURITY.md`: threat model. `CONTRIBUTING.md`: checks and style.

## Hard rules (never break)

- **Never write device flash or calibration.** Gigabyte Fusion 2: never send
  report `0x33` or `0x5E` (the driver refuses them). Every change must be
  volatile; quitting hands control back to the firmware.
- **RAM only through `glint-ramd`**, and only SMBus addresses `0x18-0x1F` and
  the allowlisted volatile registers (`glint-smbus/src/policy.rs`). The SPD and
  PMIC must stay unreachable by construction.
- **No network code** in any Glint executable (no HTTP/socket crate in
  `Cargo.lock`). Only the build scripts download (the pinned PawnIO module).
- The PawnIO module is pinned by SHA-256
  (`third_party/pawnio/SmbusI801.bin.sha256`); the binary is not committed.
- No personal data (real names, e-mails) in commits or code. Publisher and
  company name: **"Glint"**.
- Ask before any test that drives real hardware.

## Working on it

- Texts: English in code, French via `Lang::tr("en", "fr")` pairs (Rust) or
  `@tr()` + `translations/fr/LC_MESSAGES/<crate>.po` (Slint). Keep both.
- UI style: quiet, dark, Apple-like; one `Theme` palette shared by
  `crates/glint/ui/settings.slint` and `crates/glint-setup/ui/setup.slint`.
- Before pushing: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`. CI runs the same on `main` and on pull requests,
  then builds the installer, screenshots it and installs, updates and
  uninstalls it on a clean runner (artifact `Glint-Setup`).
- Do not start Glint from inside a sandboxed app (such as the Claude desktop
  app, whose MSIX container redirects `%APPDATA%`): Glint would read and write
  a private copy of the settings. Let the user launch it.

## Installing it for a user

Run, in the user's own terminal:
`irm https://raw.githubusercontent.com/akeusel/glint/main/scripts/get.ps1 | iex`.
It downloads the latest release, checks its SHA-256 and opens the installer
window; the user clicks Install. On a new PC, remind them to put their
backed-up `%APPDATA%\Glint\config.toml` back.

## Releasing

1. Bump `version` in the root `Cargo.toml`; turn `[Unreleased]` in
   `CHANGELOG.md` into `## [x.y.z] - date` and update the links at the bottom.
2. Commit, push to `main`, wait for CI to pass.
3. `git tag vx.y.z; git push origin vx.y.z`. `.github/workflows/release.yml`
   checks the tag and the changelog, tests, builds `Glint-Setup.exe` on a
   clean runner, runs the end-to-end test and publishes the release with its
   SHA-256. `releases/latest/download/Glint-Setup.exe` always points to the
   newest one.

## Code signing (open item)

Releases are not signed yet. Without a signature, SmartScreen warns once and
Windows 11's Smart App Control, when on, refuses the installer and even local
builds ("os error 4551"; then build through CI). Free signing has been
requested from the SignPath Foundation (`CODE_SIGNING.md` is the policy page it
requires). Once it is approved, wire it into `release.yml` with the
organization id as a repository variable and the API token as a secret. Smart
App Control checks every exe it starts, so sign twice per release: first
`glint.exe`, `uninstall.exe` and `glint-ramd.exe` (submit with
`signpath/github-action-submit-signing-request` and wait), then build the
installer from the signed files (`GLINT_PAYLOAD_DIR`), run the end-to-end test,
and sign `Glint-Setup.exe` itself.
