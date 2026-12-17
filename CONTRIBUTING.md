# Contributing

Thanks for your interest in Glint. Issues and pull requests are welcome.

## Before you start

- Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the crates fit
  together.
- **Safety rules, which every change must keep**:
  - never write device flash or calibration; every change must be volatile;
  - RAM goes only through `glint-ramd` and its allowlist
    (`crates/glint-smbus/src/policy.rs`);
  - no network code in any executable.
- Supporting a new device means writing a driver in `crates/glint-drivers`
  and documenting its protocol in `docs/protocols/`. Please include how you
  confirmed it on real hardware.

## Building and checking

Requirements: Rust stable (MSVC toolchain) and the Visual Studio Build Tools
with the "Desktop development with C++" workload.

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1   # the installer
```

CI runs the same checks on every pull request. It also builds the installer
and installs, updates and uninstalls it on a clean Windows runner.

## Style

- Code, comments and commit messages are in English. User-facing text is in
  English and French, side by side (`Lang::tr("…", "…")` in Rust,
  `@tr()` plus the `.po` file in Slint).
- Comments explain *why*. Code that is clear needs none.
- Add a line to `CHANGELOG.md` under `[Unreleased]` for any user-visible
  change.

By contributing, you agree that your contribution is licensed under
GPL-3.0-or-later.
