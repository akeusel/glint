//! Console commands (diagnostics), in French like the rest of Glint.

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
glint-ramd – service d'éclairage de la RAM de Glint (administrateur)

  probe    diagnostic en lecture seule : pilote, chipset, barrettes, contrôleurs
  info     probe + lecture de la fiche d'identité de chaque barrette
  test     couleurs successives, puis moitié rouge / moitié bleu (sens des LED)
  run      lance le serveur du service dans cette console

test et run ont besoin du bus pour eux seuls : arrêtez d'abord le service
(Stop-Service GlintRam).";

fn fail(e: impl std::fmt::Display) -> i32 {
    eprintln!("erreur : {e}");
    1
}

/// Read-only unless `info`: then each info block is selected and read
/// (volatile buffer selection on the RGB controller only).
pub fn probe(info: bool) -> i32 {
    println!("Barrettes (SMBIOS) :");
    match smbios::dimms() {
        Ok(d) if d.is_empty() => println!("  aucune déclarée"),
        Ok(d) => {
            for m in d {
                let tag = if m.is_corsair_ddr5() { "Corsair DDR5" } else { "non prise en charge" };
                println!("  {:<10} {:<10} {:<22} {tag}", m.locator, m.manufacturer, m.part_number);
            }
        }
        Err(e) => println!("  illisibles : {e}"),
    }
    let mut bus = match crate::bus::open_raw() {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    match bus.driver_version() {
        Ok(v) => println!("Pilote PawnIO : {}.{}.{}", v >> 16, (v >> 8) & 0xFF, v & 0xFF),
        Err(e) => println!("Pilote PawnIO : version inconnue ({e})"),
    }
    match bus.identity() {
        Ok(id) => println!(
            "Contrôleur SMBus : PCI {:04X}:{:04X} (sous-système {:04X}:{:04X})",
            id.vendor, id.device, id.subsystem_vendor, id.subsystem_device
        ),
        Err(e) => return fail(e),
    }
    match bus.spd_write_protected() {
        Ok(true) => println!("Protection en écriture de la SPD : active (bloquée par le chipset)"),
        Ok(false) => println!("Protection en écriture de la SPD : INACTIVE – Glint refusera de piloter la RAM"),
        Err(e) => println!("Protection en écriture de la SPD : inconnue ({e})"),
    }
    println!("Contrôleurs RGB ({:#04x}–{:#04x}, lecture seule) :", RGB_ADDRESSES.start(), RGB_ADDRESSES.end());
    let mut found = Vec::new();
    for addr in RGB_ADDRESSES {
        match (bus.read_byte_data(addr, reg::ID_1), bus.read_byte_data(addr, reg::ID_2)) {
            (Ok(a), Ok(b)) => println!("  {addr:#04x} : répond, identifiant {a:#04x} {b:#04x}"),
            (Ok(a), Err(_)) => println!("  {addr:#04x} : répond, identifiant {a:#04x} --"),
            _ => continue,
        }
        if corsair::identify(&mut bus, addr) {
            found.push(addr);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if found.is_empty() {
        println!("  aucun contrôleur Corsair");
    }
    if info {
        for addr in found {
            match corsair::read_info(&mut bus, addr) {
                Ok(s) => println!(
                    "  {addr:#04x} : {} – pid {:#06x}, firmware {}.{}.{}, protocole {}, {} LED",
                    s.model.name, s.pid, s.firmware.0, s.firmware.1, s.firmware.2, s.protocol, s.model.leds
                ),
                Err(e) => println!("  {addr:#04x} : refusé : {e}"),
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
        Err(status) => return fail(format!("aucune RAM utilisable ({status:?}) ; lancez `glint-ramd probe`")),
    };
    let colors = [
        ("rouge", [255, 0, 0]),
        ("vert", [0, 255, 0]),
        ("bleu", [0, 0, 255]),
        ("jaune", [255, 255, 0]),
        ("cyan", [0, 255, 255]),
        ("magenta", [255, 0, 255]),
        ("blanc", [255; 3]),
    ];
    for (name, c) in colors {
        println!("{name}");
        for (i, s) in sticks.iter().enumerate() {
            let rgb: Vec<u8> = c.repeat(usize::from(s.leds));
            println!("  barrette {} : {:?}", i + 1, ram.set_colors(i as u8, &rgb));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    // LED order: LED 0 (the top, for Glint) red, the bottom half blue.
    for (i, s) in sticks.iter().enumerate() {
        let n = usize::from(s.leds);
        let rgb: Vec<u8> = (0..n).flat_map(|j| if j < n / 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
        println!("barrette {} : rouge en haut, bleu en bas : {:?}", i + 1, ram.set_colors(i as u8, &rgb));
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
    STOP.store(stop.0, Ordering::Release);
    // SAFETY: the handler only signals the event.
    unsafe { SetConsoleCtrlHandler(Some(on_ctrl_c), 1) };
    let mut ram = Ram::new(Box::new(crate::bus::open));
    match crate::server::serve(&mut ram, stop.0, |_| {}) {
        Ok(()) => 0,
        Err(e) => fail(e),
    }
}
