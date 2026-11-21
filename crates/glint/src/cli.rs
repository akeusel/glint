//! Command-line mode, for diagnostics and scripting:
//!
//! ```text
//! glint                 start the tray app
//! glint devices         list detected devices and their zones
//! glint color #FF0000   set every device to one color and exit
//! glint off             turn every LED off and exit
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
  glint --version        affiche la version
";

pub fn run(cmd: &str, args: &[String]) -> ExitCode {
    match (cmd, args) {
        ("devices" | "list", []) => devices(),
        ("color", [hex]) => match Rgb::parse_hex(hex) {
            Some(color) => paint(&Effect::Static { color }),
            None => fail(&format!("couleur invalide « {hex} » (attendu #RRGGBB)")),
        },
        ("off", []) => paint(&Effect::Off),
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
    let cfg = driver_config();
    let mut ok = true;
    for (key, res) in glint_drivers::detect(&cfg, |_| false) {
        let result = res.and_then(|mut dev| {
            let leds: Vec<_> = dev.zones().iter().flat_map(|z| z.leds.iter().copied()).collect();
            let mut buf = vec![Rgb::BLACK; leds.len()];
            effect.render(0, &leds, &mut buf);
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
