//! Glint – ultra-light, private, native RGB lighting controller.
//!
//! No network code, no telemetry: one small exe, a tray icon, and a render
//! thread that sleeps whenever the scene is static. (RAM lighting, optional,
//! goes through the separate `glint-ramd` service.)
//!
//! Modes (same exe):
//! * `glint`            tray + engine (always on, tiny)
//! * `glint settings`   settings window (separate process, exits when closed)
//! * `glint <command>`  CLI, see `cli.rs`

// Release builds are GUI apps (no console window); the CLI re-attaches to the
// parent console when arguments are given.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// `log!("…")` – appends a timestamped line to `%APPDATA%\Glint\glint.log`.
macro_rules! log {
    ($($arg:tt)*) => { $crate::logging::write(format_args!($($arg)*)) };
}

mod config;
mod ipc;
mod logging;

#[cfg(windows)]
mod cli;
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod sys;
#[cfg(windows)]
mod tray;

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    sys::restrict_dll_search();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let log_file = config::Config::dir().join("glint.log");
    match args.split_first() {
        None => {
            logging::init(&log_file);
            tray::run()
        }
        Some((cmd, [])) if cmd == "settings" => {
            logging::init(&log_file);
            settings::run()
        }
        Some((cmd, rest)) => {
            sys::attach_console();
            cli::run(cmd, rest)
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("Glint runs on Windows only.");
    ExitCode::FAILURE
}
