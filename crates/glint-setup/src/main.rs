//! `Glint-Setup.exe` – installs or updates Glint from one self-contained file.
//!
//! ```text
//! Glint-Setup.exe              the installer window
//! Glint-Setup.exe --dry-run    the same window, changing nothing
//! Glint-Setup.exe --silent     no window: install or update with the
//!                              defaults (start with Windows; an installed
//!                              RAM service is updated). Exit code 0 on
//!                              success. `--no-autostart` to opt out.
//! ```
//!
//! The window runs without privileges: Glint installs per user. Only the
//! optional RAM service needs an administrator; for it the installer
//! relaunches itself elevated with `--install-ram-service` (or
//! `--remove-ram-service`), modes with no window and no other input.
//!
//! The payload (`glint.exe`, `uninstall.exe`, `glint-ramd.exe` and the
//! PawnIO module) is compressed into this exe at build time: see `build.rs`.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod install;
#[cfg(windows)]
mod payload;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
mod ui;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    glint_win::restrict_dll_search();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has(service::INSTALL_FLAG) {
        return ExitCode::from(service::install() as u8);
    }
    if has(glint_win::REMOVE_RAM_SERVICE_FLAG) {
        return if glint_win::remove_ram_service() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if has("--silent") {
        return silent(!has("--no-autostart"));
    }
    ui::run(has("--dry-run"))
}

#[cfg(windows)]
fn silent(autostart: bool) -> std::process::ExitCode {
    use std::process::ExitCode;

    if !payload::present() {
        return ExitCode::from(2);
    }
    let l = glint_win::lang(glint_win::Paths::resolve().data.as_deref());
    let ram = glint_win::ram_service_installed() && glint_win::pawnio_installed();
    let opts = install::Options { autostart, ram, ram_was_installed: false };
    // No window to show a problem in: the steps and any error go to
    // %TEMP%\Glint-Setup.log.
    let log = std::cell::RefCell::new(String::new());
    let result = install::run(opts, l, &|step| log.borrow_mut().push_str(&format!("{}\n", step.text(l))));
    let mut log = log.into_inner();
    log.push_str(&match &result {
        Ok(outcome) => format!("Glint {} installed. {}\n", install::VERSION, outcome.note.as_deref().unwrap_or("")),
        Err(e) => format!("FAILED: {e}\n"),
    });
    let _ = std::fs::write(std::env::temp_dir().join("Glint-Setup.log"), log);
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
