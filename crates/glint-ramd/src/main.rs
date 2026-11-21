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
//! glint-ramd test     info + cycle red, green, blue, white on each stick
//! glint-ramd run      run the pipe server in this console (debugging)
//! ```
//! Every command needs administrator rights.

#[macro_use]
mod log;
mod ram;

#[cfg(windows)]
mod bus;
#[cfg(windows)]
mod server;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod sys;

#[cfg(not(windows))]
fn main() {
    eprintln!("glint-ramd only runs on Windows");
}

#[cfg(windows)]
fn main() {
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

#[cfg(windows)]
mod cli {
    use std::time::Duration;

    use glint_smbus::policy::RGB_ADDRESSES;
    use glint_smbus::{corsair, smbios, Smbus};
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

    use crate::ram::Ram;
    use crate::sys::Handle;

    pub const HELP: &str = "\
glint-ramd - Glint RAM lighting service (administrator)

  probe    read-only diagnostics: driver, chipset, slots, controllers
  info     probe + read each RAM controller's info block
  test     info + show red, green, blue, white on each stick
  run      run the service's pipe server in this console";

    fn fail(e: impl std::fmt::Display) -> i32 {
        eprintln!("error: {e}");
        1
    }

    /// Read-only unless `info`: then the info block is selected and read
    /// (volatile buffer selection on the RGB controller only).
    pub fn probe(info: bool) -> i32 {
        println!("Memory modules (SMBIOS):");
        match smbios::dimms() {
            Ok(d) if d.is_empty() => println!("  none reported"),
            Ok(d) => {
                for m in d {
                    let tag = if m.is_corsair_ddr5() { "Corsair DDR5" } else { "not supported" };
                    println!("  {:<10} {:<10} {:<22} {tag}", m.locator, m.manufacturer, m.part_number);
                }
            }
            Err(e) => println!("  unreadable: {e}"),
        }
        let mut bus = match crate::bus::open_raw() {
            Ok(b) => b,
            Err(e) => return fail(e),
        };
        match bus.driver_version() {
            Ok(v) => println!("PawnIO driver: {}.{}.{}", v >> 16, (v >> 8) & 0xFF, v & 0xFF),
            Err(e) => println!("PawnIO driver: version unknown ({e})"),
        }
        match bus.identity() {
            Ok(id) => println!(
                "SMBus controller: PCI {:04X}:{:04X} (subsystem {:04X}:{:04X})",
                id.vendor, id.device, id.subsystem_vendor, id.subsystem_device
            ),
            Err(e) => return fail(e),
        }
        match bus.spd_write_protected() {
            Ok(true) => println!("SPD write protection: on (the chipset blocks SPD writes)"),
            Ok(false) => println!("SPD write protection: OFF - Glint will refuse to drive the RAM"),
            Err(e) => println!("SPD write protection: unknown ({e})"),
        }
        println!("RGB controllers ({:#04x}-{:#04x}, reads only):", RGB_ADDRESSES.start(), RGB_ADDRESSES.end());
        let mut found = Vec::new();
        for addr in RGB_ADDRESSES {
            let ids = (bus.read_byte_data(addr, 0x43), bus.read_byte_data(addr, 0x44));
            match ids {
                (Ok(a), Ok(b)) => println!("  {addr:#04x}: answers, id {a:#04x} {b:#04x}"),
                (Ok(a), Err(_)) => println!("  {addr:#04x}: answers, id {a:#04x} --"),
                _ => continue,
            }
            if corsair::identify(&mut bus, addr) {
                found.push(addr);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if found.is_empty() {
            println!("  no Corsair controller found");
        }
        if info {
            for addr in found {
                match corsair::read_info(&mut bus, addr) {
                    Ok(s) => println!(
                        "  {addr:#04x}: {} - pid {:#06x}, firmware {}.{}.{}, protocol {}, {} LEDs",
                        s.model.name, s.pid, s.firmware.0, s.firmware.1, s.firmware.2, s.protocol, s.model.leds
                    ),
                    Err(e) => println!("  {addr:#04x}: rejected: {e}"),
                }
            }
        }
        0
    }

    /// Goes through the same checks as the service, then cycles colors.
    pub fn test() -> i32 {
        let mut ram = Ram::new(Box::new(crate::bus::open));
        let sticks = match ram.inventory() {
            Ok(s) => s,
            Err(status) => return fail(format!("no usable RAM ({status:?}); run `glint-ramd probe`")),
        };
        let colors = [
            ("red", [255, 0, 0]),
            ("green", [0, 255, 0]),
            ("blue", [0, 0, 255]),
            ("yellow", [255, 255, 0]),
            ("cyan", [0, 255, 255]),
            ("magenta", [255, 0, 255]),
            ("white", [255; 3]),
        ];
        for (name, c) in colors {
            println!("{name}");
            for (i, s) in sticks.iter().enumerate() {
                let rgb: Vec<u8> = c.repeat(usize::from(s.leds));
                println!("  stick {i}: {:?}", ram.set_colors(i as u8, &rgb));
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        // LED order check: first half (LED 0 = "top") red, second half blue.
        for (i, s) in sticks.iter().enumerate() {
            let n = usize::from(s.leds);
            let rgb: Vec<u8> = (0..n).flat_map(|j| if j < n / 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
            println!("half red (LED 0 side) / half blue, stick {i}: {:?}", ram.set_colors(i as u8, &rgb));
        }
        0
    }

    static STOP: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
        std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

    unsafe extern "system" fn on_ctrl_c(_: u32) -> i32 {
        // SAFETY: the event outlives the server loop.
        unsafe { SetEvent(STOP.load(std::sync::atomic::Ordering::Acquire)) };
        1
    }

    pub fn run() -> i32 {
        // SAFETY: manual-reset, unnamed event.
        let stop = Handle(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) });
        STOP.store(stop.0, std::sync::atomic::Ordering::Release);
        // SAFETY: the handler only signals the event.
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl_c), 1) };
        let mut ram = Ram::new(Box::new(crate::bus::open));
        match crate::server::serve(&mut ram, stop.0, |_| {}) {
            Ok(()) => 0,
            Err(e) => fail(e),
        }
    }
}
