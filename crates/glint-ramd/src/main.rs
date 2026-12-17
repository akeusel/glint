//! `glint-ramd`: Glint's RAM lighting service.
//!
//! The only privileged part of Glint. It owns the SMBus (through the signed
//! PawnIO driver), drives Corsair DDR5 lighting, and exposes a tiny local pipe
//! to the unprivileged app. See `glint_smbus::policy` for what it may touch.
//!
//! With no argument it runs as the GlintRam service; the console commands
//! (all need administrator rights) are listed in `cli::HELP`.

#[cfg(any(windows, test))]
#[macro_use]
mod log;
#[cfg(any(windows, test))]
mod ram;

#[cfg(windows)]
mod bus;
#[cfg(windows)]
mod cli;
#[cfg(windows)]
mod server;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod sys;

#[cfg(not(windows))]
fn main() {
    eprintln!("glint-ramd only runs on Windows.");
}

#[cfg(windows)]
fn main() {
    sys::restrict_dll_search();
    let cmd = std::env::args().nth(1);
    if cmd.is_none() && service::dispatch() {
        return;
    }
    let code = match cmd.as_deref() {
        Some("probe") => cli::probe(false),
        Some("info") => cli::probe(true),
        Some("test") => cli::test(),
        Some("run") => cli::run(),
        Some("--version") => {
            println!("glint-ramd {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => {
            println!("{}", cli::HELP);
            if cmd.is_some_and(|c| c != "help") {
                2
            } else {
                0
            }
        }
    };
    std::process::exit(code);
}
