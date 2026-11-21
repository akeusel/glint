//! Command-line mode, for diagnostics and scripting:
//!
//! ```text
//! glint                 start the tray app
//! glint devices         list detected devices and their zones
//! glint color #FF0000   set every device to one color and exit
//! glint off             turn every LED off and exit
//! glint identify        color ARGB headers in 10-LED blocks to count LEDs
//! ```

use std::process::ExitCode;

use glint_core::{Effect, Rgb};

use crate::config::Config;

const HELP: &str = "\
Glint – contrôle RGB ultra-léger

Usage :
  glint                  lance l'application (icône dans la barre des tâches)
  glint devices          liste les périphériques détectés
  glint color <#RRGGBB>  applique une couleur fixe à tous les périphériques
  glint off              éteint toutes les LED
  glint identify         aide à compter les LED des prises ARGB (blocs de 10 couleurs)
  glint settings         ouvre la fenêtre de réglages
  glint quit             ferme Glint proprement
  glint --version       affiche la version
";

pub fn run(cmd: &str, args: &[String]) -> ExitCode {
    match (cmd, args) {
        ("devices" | "list", []) => devices(),
        ("color", [hex]) => match Rgb::parse_hex(hex) {
            Some(color) => paint(&Effect::Static { color }),
            None => fail(&format!("couleur invalide « {hex} » (attendu #RRGGBB)")),
        },
        ("off", []) => paint(&Effect::Off),
        ("identify", []) => identify(),
        ("quit", []) => quit(),
        ("-V" | "--version" | "version", []) => {
            println!("glint {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ("-h" | "--help" | "help", _) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        _ => fail(&format!("commande inconnue : {cmd}\n\n{HELP}")),
    }
}

/// Closes the running tray and waits (up to 5 s) for it to be gone.
fn quit() -> ExitCode {
    if !crate::tray::request_quit() {
        println!("Glint n'est pas lancé.");
        return ExitCode::SUCCESS;
    }
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if crate::tray::find_tray().is_none() {
            println!("Glint fermé.");
            return ExitCode::SUCCESS;
        }
    }
    fail("Glint ne s'est pas fermé à temps.")
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::FAILURE
}

fn driver_config() -> glint_drivers::DriverConfig {
    let cfg = Config::load(&Config::path()).unwrap_or_default();
    cfg.driver_config(crate::sys::board_name())
}

fn devices() -> ExitCode {
    let cfg = driver_config();
    println!("Carte mère : {}", cfg.board.as_deref().unwrap_or("inconnue"));
    let mut found = 0;
    for (key, res) in glint_drivers::detect(&cfg, |_| false) {
        match res {
            Ok(mut dev) => {
                found += 1;
                println!("\n[{key}] {} – {} LED", dev.name(), dev.led_count());
                for z in dev.zones() {
                    println!("  • {} ({} LED)", z.name, z.len());
                }
                let _ = dev.release();
            }
            Err(e) => println!("\n[{key}] erreur : {e}"),
        }
    }
    if found == 0 {
        println!("\nAucun périphérique compatible détecté.");
    }
    ExitCode::SUCCESS
}

fn paint(effect: &Effect) -> ExitCode {
    paint_with(
        &driver_config(),
        |_| true,
        |dev| {
            let leds: Vec<_> = dev.zones().iter().flat_map(|z| z.leds.iter().copied()).collect();
            let mut buf = vec![Rgb::BLACK; leds.len()];
            effect.render(0, &leds, &mut buf);
            buf
        },
    )
}

/// Colors of the 10-LED blocks drawn by `identify`.
const BLOCKS: &[(&str, u32)] = &[
    ("rouge", 0xFF0000),
    ("vert", 0x00FF00),
    ("bleu", 0x0000FF),
    ("jaune", 0xFFB000),
    ("cyan", 0x00FFFF),
    ("magenta", 0xFF00FF),
    ("blanc", 0xFFFFFF),
    ("orange", 0xFF3000),
];

/// Helps count the LEDs chained on each ARGB header: drives 256 LEDs per header
/// in blocks of 10, each block in the next color of `BLOCKS`.
fn identify() -> ExitCode {
    let mut cfg = driver_config();
    cfg.fusion2_strip_leds = [256, 256];
    println!("Chaque prise ARGB est colorée par blocs de 10 LED, dans cet ordre :");
    for (i, (name, _)) in BLOCKS.iter().enumerate() {
        println!("  LED {:>3}–{:<3} {name}", i * 10 + 1, i * 10 + 10);
    }
    println!("  (puis le cycle recommence à la LED 81)\n");
    let code = paint_with(
        &cfg,
        |key| key.vid == glint_drivers::fusion2::VID,
        |dev| {
            let mut frame = Vec::with_capacity(dev.led_count());
            for zone in dev.zones() {
                let is_strip = zone.name.starts_with("ARGB");
                frame.extend((0..zone.len()).map(|i| {
                    if is_strip {
                        Rgb::from_u32(BLOCKS[(i / 10) % BLOCKS.len()].1)
                    } else {
                        Rgb::BLACK
                    }
                }));
            }
            frame
        },
    );
    println!("\nNote la couleur de la dernière LED allumée sur chaque appareil, et combien de LED de cette couleur.");
    code
}

/// Opens the devices accepted by `want` and writes the frame built by `frame`.
fn paint_with(
    cfg: &glint_drivers::DriverConfig,
    want: impl Fn(glint_drivers::DeviceKey) -> bool,
    frame: impl Fn(&dyn glint_core::Device) -> Vec<Rgb>,
) -> ExitCode {
    let mut ok = true;
    for (key, res) in glint_drivers::detect(cfg, |k| !want(k)) {
        let result = res.and_then(|mut dev| {
            let buf = frame(dev.as_ref());
            dev.write(&buf).map(|()| dev.name().to_owned())
        });
        match result {
            Ok(name) => println!("✓ {name}"),
            Err(e) => {
                ok = false;
                eprintln!("✗ [{key}] {e}");
            }
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
