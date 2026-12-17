//! Command-line mode, for diagnostics and scripting:
//!
//! ```text
//! glint                 start the tray app
//! glint devices         list detected devices and their zones
//! glint color #FF0000   set every device to one color and exit
//! glint off             turn every LED off and exit
//! glint identify [n]    color ARGB headers in n-LED blocks (10) to count LEDs
//! glint settings        open the settings window
//! glint quit            close a running Glint cleanly
//! glint list            alias of `devices`
//! ```

use std::process::ExitCode;

use glint_core::i18n::{self, Lang};
use glint_core::{Effect, Rgb};

use crate::config::Config;

const HELP_EN: &str = "\
Glint – ultra-light RGB lighting control

Usage:
  glint                  start the app (icon in the notification area)
  glint devices          list detected devices
  glint color <#RRGGBB>  set every device to one color
  glint off              turn every LED off
  glint identify [n]     help count the LEDs on ARGB headers (color blocks of n
                         LEDs, 10 by default; 1 shows each LED)
  glint settings         open the settings window
  glint quit             close Glint cleanly
  glint --version        print the version
";

const HELP_FR: &str = "\
Glint – contrôle RGB ultra-léger

Usage :
  glint                  lance l'application (icône dans la zone de notification)
  glint devices          liste les appareils détectés
  glint color <#RRGGBB>  applique une couleur fixe à tous les appareils
  glint off              éteint toutes les LED
  glint identify [n]     aide à compter les LED des prises ARGB (blocs de n LED,
                         10 par défaut ; 1 montre chaque LED)
  glint settings         ouvre la fenêtre de réglages
  glint quit             ferme Glint proprement
  glint --version        affiche la version
";

/// The user's config for the CLI, or the defaults. Unlike the tray, the CLI
/// never creates `config.toml` (`glint --help` must not touch the disk).
fn config() -> Config {
    let path = Config::path();
    if path.exists() {
        Config::load(&path).unwrap_or_default()
    } else {
        Config::default()
    }
}

pub fn run(cmd: &str, args: &[String]) -> ExitCode {
    if matches!((cmd, args), ("-V" | "--version" | "version", [])) {
        println!("glint {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let config = config();
    let l = crate::sys::lang(config.language);
    let help = l.tr(HELP_EN, HELP_FR);
    match (cmd, args) {
        ("devices" | "list", []) => devices(&config, l),
        ("color", [hex]) => match Rgb::parse_hex(hex) {
            Some(color) => paint(&config, &Effect::Static { color }),
            None => fail(&l.tr(
                format!("invalid color \"{hex}\" (expected #RRGGBB)"),
                format!("couleur invalide « {hex} » (attendu #RRGGBB)"),
            )),
        },
        ("off", []) => paint(&config, &Effect::Off),
        ("identify", []) => identify(&config, l, 10),
        ("identify", [n]) => match n.parse::<usize>() {
            Ok(n @ 1..=50) => identify(&config, l, n),
            _ => fail(l.tr("the block size must be 1 to 50", "la taille des blocs doit aller de 1 à 50")),
        },
        ("quit", []) => quit(l),
        ("-h" | "--help" | "help", _) => {
            print!("{help}");
            ExitCode::SUCCESS
        }
        _ => fail(&format!("{} {cmd}\n\n{help}", l.tr("unknown command:", "commande inconnue :"))),
    }
}

/// Closes the running tray and waits (up to 5 s) for it to be gone.
fn quit(l: Lang) -> ExitCode {
    if !crate::tray::request_quit() {
        println!("{}", l.tr("Glint is not running.", "Glint n'est pas lancé."));
        return ExitCode::SUCCESS;
    }
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if crate::tray::find_tray().is_none() {
            println!("{}", l.tr("Glint closed.", "Glint fermé."));
            return ExitCode::SUCCESS;
        }
    }
    fail(l.tr("Glint did not close in time.", "Glint ne s'est pas fermé à temps."))
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::FAILURE
}

fn driver_config(config: &Config) -> glint_drivers::DriverConfig {
    config.driver_config(crate::sys::board_name())
}

fn devices(config: &Config, l: Lang) -> ExitCode {
    let cfg = driver_config(config);
    let board = cfg.board.as_deref().unwrap_or(l.tr("unknown", "inconnue"));
    println!("{} {board}", l.tr("Motherboard:", "Carte mère :"));
    let mut found = 0;
    for (key, res) in glint_drivers::detect(&cfg, |_| false) {
        match res {
            Ok(mut dev) => {
                found += 1;
                println!("\n[{key}] {} – {} LED", dev.name(), dev.led_count());
                for z in dev.zones() {
                    println!("  • {} ({} LED)", i18n::zone_label(l, &z.name), z.len());
                }
                let _ = dev.release();
            }
            Err(e) => println!("\n[{key}] {} {e}", l.tr("error:", "erreur :")),
        }
    }
    if found == 0 {
        println!("\n{}", l.tr("No supported device detected.", "Aucun appareil compatible détecté."));
    }
    ExitCode::SUCCESS
}

fn paint(config: &Config, effect: &Effect) -> ExitCode {
    paint_with(
        &driver_config(config),
        |_| true,
        |dev| {
            let leds: Vec<_> = dev.zones().iter().flat_map(|z| z.leds.iter().copied()).collect();
            let mut buf = vec![Rgb::BLACK; leds.len()];
            effect.render(0, &leds, &mut buf);
            buf
        },
    )
}

/// Colors of the 10-LED blocks drawn by `identify`: (English, French, RGB).
const BLOCKS: &[(&str, &str, u32)] = &[
    ("red", "rouge", 0xFF0000),
    ("green", "vert", 0x00FF00),
    ("blue", "bleu", 0x0000FF),
    ("yellow", "jaune", 0xFFB000),
    ("cyan", "cyan", 0x00FFFF),
    ("magenta", "magenta", 0xFF00FF),
    ("white", "blanc", 0xFFFFFF),
    ("orange", "orange", 0xFF3000),
];

/// Helps count the LEDs chained on each ARGB header: drives 256 LEDs per header
/// in blocks of `block` LEDs, each block in the next color of `BLOCKS`.
fn identify(config: &Config, l: Lang, block: usize) -> ExitCode {
    let mut cfg = driver_config(config);
    cfg.fusion2_strip_leds = [256, 256];
    println!(
        "{}",
        l.tr(
            format!("Each ARGB header is lit in blocks of {block} LEDs, in this order:"),
            format!("Chaque prise ARGB est colorée par blocs de {block} LED, dans cet ordre :")
        )
    );
    for (i, &(en, fr, _)) in BLOCKS.iter().enumerate() {
        let (first, last) = (i * block + 1, (i + 1) * block);
        let range = if block == 1 { format!("{first:>3}") } else { format!("{first:>3}–{last:<3}") };
        println!("  LED {range} {}", l.tr(en, fr));
    }
    let next = BLOCKS.len() * block + 1;
    println!(
        "  {}\n",
        l.tr(
            format!("(then the cycle starts again at LED {next})"),
            format!("(puis le cycle recommence à la LED {next})")
        )
    );
    let code = paint_with(
        &cfg,
        |key| key.vid == glint_drivers::fusion2::VID,
        |dev| {
            let mut frame = Vec::with_capacity(dev.led_count());
            for zone in dev.zones() {
                let is_strip = zone.name.starts_with("ARGB");
                frame.extend((0..zone.len()).map(|i| {
                    if is_strip {
                        Rgb::from_u32(BLOCKS[(i / block) % BLOCKS.len()].2)
                    } else {
                        Rgb::BLACK
                    }
                }));
            }
            frame
        },
    );
    println!(
        "\n{}",
        l.tr(
            "Note the color of the last lit LED on each header, and how many LEDs of that color there are.",
            "Note la couleur de la dernière LED allumée sur chaque prise, et combien de LED de cette couleur."
        )
    );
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
