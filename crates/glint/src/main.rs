//! Glint – ultra-light, private, native RGB lighting controller.
//!
//! No network code, no telemetry, no background services: one small exe,
//! a tray icon, and a render thread that sleeps whenever the scene is static.

// Release builds are GUI apps (no console window); the CLI re-attaches to the
// parent console when arguments are given.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// `log!("…")` – appends a timestamped line to `%APPDATA%\Glint\glint.log`.
macro_rules! log {
    ($($arg:tt)*) => { $crate::logging::write(format_args!($($arg)*)) };
}

mod config;
mod logging;

#[cfg(windows)]
mod cli;
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod sys;
#[cfg(windows)]
mod tray;

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        None => {
            logging::init(&config::Config::dir().join("glint.log"));
            tray::run()
        }
        Some((cmd, rest)) => {
            sys::attach_console();
            cli::run(cmd, rest)
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("Glint ne fonctionne que sous Windows.");
    ExitCode::FAILURE
}
