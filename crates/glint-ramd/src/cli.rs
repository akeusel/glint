//! Console commands (diagnostics for administrators).

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;

use glint_smbus::policy::{reg, RGB_ADDRESSES};
use glint_smbus::{corsair, smbios, Smbus};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

use crate::ram::Ram;
use crate::sys::Handle;

pub const HELP: &str = "\
glint-ramd – Glint's RAM lighting service (administrator)

  probe    read-only diagnosis: driver, chipset, memory modules, controllers
  info     probe + read each module's identity block
  test     a sequence of colors, then half red / half blue (LED order)
  run      run the service's server in this console

test and run need the bus for themselves: stop the service first
(Stop-Service GlintRam).";

fn fail(e: impl std::fmt::Display) -> i32 {
    eprintln!("error: {e}");
    1
}

/// Read-only unless `info`: then each info block is selected and read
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
        Err(e) => println!("PawnIO driver: unknown version ({e})"),
    }
    match bus.identity() {
        Ok(id) => println!(
            "SMBus controller: PCI {:04X}:{:04X} (subsystem {:04X}:{:04X})",
            id.vendor, id.device, id.subsystem_vendor, id.subsystem_device
        ),
        Err(e) => return fail(e),
    }
    match bus.spd_write_protected() {
        Ok(true) => println!("SPD write protection: on (enforced by the chipset)"),
        Ok(false) => println!("SPD write protection: OFF – Glint will refuse to drive the RAM"),
        Err(e) => println!("SPD write protection: unknown ({e})"),
    }
    println!("RGB controllers ({:#04x}–{:#04x}, read-only):", RGB_ADDRESSES.start(), RGB_ADDRESSES.end());
    let mut found = Vec::new();
    for addr in RGB_ADDRESSES {
        match (bus.read_byte_data(addr, reg::ID_1), bus.read_byte_data(addr, reg::ID_2)) {
            (Ok(a), Ok(b)) => println!("  {addr:#04x}: responds, id {a:#04x} {b:#04x}"),
            (Ok(a), Err(_)) => println!("  {addr:#04x}: responds, id {a:#04x} --"),
            _ => continue,
        }
        if corsair::identify(&mut bus, addr) {
            found.push(addr);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if found.is_empty() {
        println!("  no Corsair controller");
    }
    if info {
        for addr in found {
            match corsair::read_info(&mut bus, addr) {
                Ok(s) => println!(
                    "  {addr:#04x}: {} – pid {:#06x}, firmware {}.{}.{}, protocol {}, {} LEDs",
                    s.model.name, s.pid, s.firmware.0, s.firmware.1, s.firmware.2, s.protocol, s.model.leds
                ),
                Err(e) => println!("  {addr:#04x}: rejected: {e}"),
            }
        }
    }
    0
}

/// Goes through the same checks as the service, then shows test patterns.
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
            println!("  module {}: {:?}", i + 1, ram.set_colors(i as u8, &rgb));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    // LED order: LED 0 (the top, for Glint) red, the bottom half blue.
    for (i, s) in sticks.iter().enumerate() {
        let n = usize::from(s.leds);
        let rgb: Vec<u8> = (0..n).flat_map(|j| if j < n / 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
        println!("module {}: red at the top, blue at the bottom: {:?}", i + 1, ram.set_colors(i as u8, &rgb));
    }
    0
}

static STOP: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

unsafe extern "system" fn on_ctrl_c(_: u32) -> i32 {
    // SAFETY: the event outlives the server loop.
    unsafe { SetEvent(STOP.load(Ordering::Acquire)) };
    1
}

pub fn run() -> i32 {
    // SAFETY: manual-reset, unnamed event.
    let stop = Handle(unsafe { CreateEventW(null(), 1, 0, null()) });
    if stop.0.is_null() {
        return fail(std::io::Error::last_os_error());
    }
    STOP.store(stop.0, Ordering::Release);
    // SAFETY: the handler only signals the event.
    unsafe { SetConsoleCtrlHandler(Some(on_ctrl_c), 1) };
    let mut ram = Ram::new(Box::new(crate::bus::open));
    match crate::server::serve(&mut ram, stop.0, |_| {}) {
        Ok(()) => 0,
        Err(e) => fail(e),
    }
}
