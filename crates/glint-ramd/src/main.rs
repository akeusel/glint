//! `glint-ramd`: Glint's RAM lighting service.
//!
//! The only privileged part of Glint. It owns the SMBus (through the signed
//! PawnIO driver), drives Corsair DDR5 lighting, and exposes a tiny local pipe
//! to the unprivileged app. See `glint_smbus::policy` for what it may touch.
//!
//! ```text
//! glint-ramd          run as the GlintRam service (started by Windows)
//! glint-ramd probe    read-only diagnostics: driver, chipset, slots, controllers
//! glint-ramd info     probe + read each controller's info block
//! glint-ramd test     cycle colors, then a half/half LED-order pattern
//! glint-ramd run      run the pipe server in this console (debugging)
//! ```
//! Every command needs administrator rights. `test` and `run` need the bus to
//! themselves: stop the service first.

#[macro_use]
mod log;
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
    eprintln!("glint-ramd ne fonctionne que sous Windows.");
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
