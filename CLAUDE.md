# Glint – notes for AI assistants and maintainers

Read this first. It is everything needed to pick the project up cold.

## What it is

Glint is a native, ultra-light RGB lighting controller for Windows, written in
Rust (replaces SignalRGB). It is finished and released: version in
`Cargo.toml`, history in `CHANGELOG.md`, users install it with
`Glint-Setup.exe` from GitHub Releases. Repository:
https://github.com/akeusel/glint (public, branch `main`).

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

## Installing it for the user

Run, in the user's own terminal (not inside the Claude app's sandbox, which
redirects `%APPDATA%`): `irm https://raw.githubusercontent.com/akeusel/glint/main/scripts/get.ps1 | iex`.
It downloads the latest release, checks its SHA-256 and opens the installer
window; the user clicks Install. Remind them to restore their backed-up
`%APPDATA%\Glint\config.toml` on a new PC.

## Releasing

1. Bump `version` in the root `Cargo.toml`; add `## [x.y.z] - date` to `CHANGELOG.md`.
2. Commit, push to `main`, wait for CI to pass.
3. `git tag vx.y.z; git push origin vx.y.z`. `.github/workflows/release.yml`
   builds `Glint-Setup.exe` on a clean runner and publishes the release with
   its SHA-256. The download link
   `releases/latest/download/Glint-Setup.exe` always points to the newest one.

## Environment quirks (the maintainer's PC)

- If Smart App Control is on, Windows blocks freshly compiled unsigned
  binaries (cargo build scripts, proc-macros, `rustfmt`): local builds fail
  with "os error 4551". Then build and check through GitHub Actions (push a
  branch; the CI's `installer` job uploads `Glint-Setup` with screenshots of
  the window as an artifact).
- Do not start Glint from inside the Claude desktop app: its MSIX sandbox
  redirects `%APPDATA%`, so Glint would read and write a private copy of the
  settings. Let the user launch it.
- The installer is not code-signed yet: SmartScreen warns once ("Run
  anyway"); with Smart App Control on, Windows refuses it outright (seen on
  2026-12-06). The user has since turned Smart App Control off, so the
  installer and local builds run again on their PC.
- The repository is public (since 2026-12-06) so that the SignPath Foundation
  can sign it for free; `CODE_SIGNING.md` is the policy page they require. The
  user does not want to pay for signing.
- **Once SignPath accepts the project**, wire it into `release.yml` (needs the
  organization id as a repository variable and the API token as a secret, set
  by the user): Smart App Control checks every exe it starts, so sign twice per
  release: first `glint.exe`, `uninstall.exe` and `glint-ramd.exe`
  (`cargo build -p glint -p glint-uninstall -p glint-ramd`, upload, submit to
  SignPath with `signpath/github-action-submit-signing-request`, wait), then
  build the installer from the signed files (`GLINT_PAYLOAD_DIR`), run the
  end-to-end test, and sign `Glint-Setup.exe` itself. Each request is approved
  by the user in SignPath.
