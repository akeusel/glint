# Glint – notes for AI assistants and maintainers

Read this first. It is everything needed to pick the project up cold.

## What it is

Glint is a native, ultra-light RGB lighting controller for Windows, written in
Rust (replaces SignalRGB). It is finished and released: version in
`Cargo.toml`, history in `CHANGELOG.md`, users install it with
`Glint-Setup.exe` from GitHub Releases. Repository:
https://github.com/akeusel/glint (branch `main`).

- `README.md`: features, supported hardware, install, usage, build.
- `docs/ARCHITECTURE.md`: crates, processes, IPC, RAM privilege separation, installer.
- `docs/protocols/*.md`: the reverse-engineered device protocols.
- `SECURITY.md`: threat model.

## Hard rules (never break)

- **Never write device flash or calibration.** Gigabyte Fusion 2: never send
  report `0x33` or `0x5E`. Every change must be volatile; quitting hands
  control back to the firmware.
- **RAM only through `glint-ramd`**, and only SMBus addresses `0x18-0x1F` and
  the allowlisted volatile registers (`glint-smbus/src/policy.rs`). The SPD and
  PMIC must stay unreachable by construction.
- **No network code** in any Glint executable (no HTTP/socket crate in
  `Cargo.lock`). Only the build scripts download (the pinned PawnIO module).
- The PawnIO module is pinned by SHA-256
  (`third_party/pawnio/SmbusI801.bin.sha256`); the binary is not committed.
- No personal data (real names, e-mails) in commits, code or requests to
  outside services. Publisher/company name is **"Glint"**.
- Ask before any test that drives real hardware.

## Working on it

- Texts: English in code, French via `Lang::tr("en", "fr")` pairs (Rust) or
  `@tr()` + `translations/fr/LC_MESSAGES/<crate>.po` (Slint). Keep both.
- Style: quiet, dark, Apple-like UI (same `Theme` palette in
  `crates/glint/ui/settings.slint` and `crates/glint-setup/ui/setup.slint`).
- Before pushing: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`. CI runs the same on every push.
- Commits: identity `akeusel <287020267+akeusel@users.noreply.github.com>`,
  English messages, trailer `Co-Authored-By: Claude …` when an assistant wrote it.

## Releasing

1. Bump `version` in the root `Cargo.toml`; add `## [x.y.z] - date` to `CHANGELOG.md`.
2. Commit, push to `main`, wait for CI to pass.
3. `git tag vx.y.z; git push origin vx.y.z`. `.github/workflows/release.yml`
   builds `Glint-Setup.exe` on a clean runner and publishes the release with
   its SHA-256. The download link
   `releases/latest/download/Glint-Setup.exe` always points to the newest one.

## Environment quirks (the maintainer's PC)

- **Smart App Control is on**: Windows blocks freshly compiled unsigned
  binaries, including cargo's build scripts, proc-macros and `rustfmt`. Local
  builds fail with "os error 4551". Build and check through GitHub Actions
  (push a branch; the CI's `installer` job uploads `Glint-Setup` with
  screenshots of the window as an artifact).
- Do not start Glint from inside the Claude desktop app: its MSIX sandbox
  redirects `%APPDATA%`, so Glint would read and write a private copy of the
  settings. Let the user launch it.
- The installer is not code-signed (no certificate yet): SmartScreen warns,
  Smart App Control blocks it. Signing (Azure Artifact Signing or SignPath for
  OSS) is the open follow-up.
