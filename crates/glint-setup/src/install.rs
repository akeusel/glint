//! Installs or updates Glint for the current user.
//!
//! * `%LOCALAPPDATA%\Programs\Glint`: `glint.exe` and `uninstall.exe` (no
//!   administrator rights);
//! * the Start-menu shortcut and the "Installed apps" entry (publisher
//!   "Glint", uninstall through `uninstall.exe`);
//! * "start with Windows", as chosen;
//! * the RAM service, as chosen (one UAC prompt, see `service.rs`).
//!
//! The user's settings in `%APPDATA%\Glint` are never touched.

use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use glint_core::app;
use glint_core::i18n::Lang;
use glint_win::{reg_delete_value, reg_set_dword, reg_set_string, run_elevated, Elevated, Paths};

use crate::payload;
use crate::service::{self, code};
use crate::shortcut::{self, Shortcut};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// What the user chose on the welcome screen.
#[derive(Clone, Copy)]
pub struct Options {
    pub autostart: bool,
    pub ram: bool,
    /// The RAM service was installed before; turning `ram` off removes it.
    pub ram_was_installed: bool,
}

/// A successful install, maybe with a note about the RAM service.
pub struct Outcome {
    pub note: Option<String>,
}

/// The steps of an install, as the window shows them.
#[derive(Clone, Copy)]
pub enum Step {
    Closing,
    Copying,
    Registering,
    SettingUpRam,
    RemovingRam,
    Starting,
}

impl Step {
    /// The steps every install goes through (`--dry-run` walks these).
    pub const ALWAYS: [Step; 4] = [Step::Closing, Step::Copying, Step::Registering, Step::Starting];

    /// How far along the progress bar the step starts.
    pub fn fraction(self) -> f32 {
        match self {
            Step::Closing => 0.08,
            Step::Copying => 0.25,
            Step::Registering => 0.55,
            Step::SettingUpRam | Step::RemovingRam => 0.72,
            Step::Starting => 0.92,
        }
    }

    pub fn text(self, l: Lang) -> &'static str {
        match self {
            Step::Closing => l.tr("Closing Glint…", "Fermeture de Glint…"),
            Step::Copying => l.tr("Copying files…", "Copie des fichiers…"),
            Step::Registering => l.tr("Adding Glint to the Start menu…", "Ajout au menu Démarrer…"),
            Step::SettingUpRam => l.tr("Setting up RAM lighting…", "Configuration de l'éclairage de la RAM…"),
            Step::RemovingRam => l.tr("Removing RAM lighting…", "Retrait de l'éclairage de la RAM…"),
            Step::Starting => l.tr("Starting Glint…", "Démarrage de Glint…"),
        }
    }
}

/// Runs every step, reporting each one to `progress`.
pub fn run(opts: Options, l: Lang, progress: &dyn Fn(Step)) -> Result<Outcome, String> {
    let paths = Paths::resolve();
    let install = paths
        .install
        .as_deref()
        .ok_or_else(|| l.tr("No program folder.", "Dossier des programmes introuvable.").to_owned())?;
    let fail = |what: &str, e: io::Error| format!("{what}\n{e}");

    progress(Step::Closing);
    glint_win::stop_glint(Some(install));

    progress(Step::Copying);
    copy_files(install).map_err(|e| {
        fail(l.tr("Glint's files could not be copied.", "Les fichiers de Glint n'ont pas pu être copiés."), e)
    })?;

    progress(Step::Registering);
    let exe = install.join("glint.exe");
    register(install, paths.programs.as_deref(), l, opts.autostart).map_err(|e| {
        fail(
            l.tr("Glint could not be registered with Windows.", "Glint n'a pas pu être enregistré auprès de Windows."),
            e,
        )
    })?;

    let mut note = None;
    if opts.ram {
        progress(Step::SettingUpRam);
        note = ram_note(run_elevated(service::INSTALL_FLAG), l);
    } else if opts.ram_was_installed {
        progress(Step::RemovingRam);
        if run_elevated(glint_win::REMOVE_RAM_SERVICE_FLAG) != Elevated::Exited(code::OK) {
            note =
                Some(l.tr("The RAM service is still installed.", "Le service de la RAM est toujours installé.").into());
        }
    }

    progress(Step::Starting);
    Command::new(&exe)
        .spawn()
        .map_err(|e| fail(l.tr("Glint could not be started.", "Glint n'a pas pu être démarré."), e))?;
    Ok(Outcome { note })
}

fn ram_note(result: Elevated, l: Lang) -> Option<String> {
    let text = match result {
        Elevated::Exited(code::OK) => return None,
        Elevated::Declined => l.tr(
            "RAM lighting was not set up: permission was declined.",
            "L'éclairage de la RAM n'a pas été configuré : l'autorisation a été refusée.",
        ),
        Elevated::Exited(code::NO_PAWNIO) => l.tr(
            "RAM lighting was not set up: the PawnIO driver is missing.",
            "L'éclairage de la RAM n'a pas été configuré : le pilote PawnIO est absent.",
        ),
        Elevated::Exited(code::BAD_MODULE) => l.tr(
            "RAM lighting was not set up: this installer's PawnIO module failed its check.",
            "L'éclairage de la RAM n'a pas été configuré : le module PawnIO de cet installateur n'a pas passé la vérification.",
        ),
        Elevated::Exited(_) => l.tr(
            "RAM lighting could not be set up.",
            "L'éclairage de la RAM n'a pas pu être configuré.",
        ),
    };
    Some(text.into())
}

fn copy_files(install: &Path) -> io::Result<()> {
    std::fs::create_dir_all(install)?;
    for file in [&payload::GLINT, &payload::UNINSTALL] {
        let data = file.unpack()?;
        let path = install.join(file.name);
        let tmp = path.with_extension("new");
        std::fs::write(&tmp, &data)?;
        // Replaces the old exe; fails only if it still runs.
        std::fs::rename(&tmp, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
    }
    std::fs::write(install.join("THIRD_PARTY_NOTICES.txt"), payload::NOTICES)?;
    Ok(())
}

fn register(install: &Path, programs: Option<&Path>, l: Lang, autostart: bool) -> io::Result<()> {
    let exe = install.join("glint.exe");
    let uninstaller = install.join("uninstall.exe");

    if let Some(programs) = programs {
        shortcut::create(
            &programs.join(app::SHORTCUT_NAME),
            &Shortcut {
                target: &exe,
                arguments: "settings",
                description: l.tr("RGB lighting, light and private", "Éclairage RGB, léger et privé"),
            },
        )?;
    }

    let key = app::UNINSTALL_KEY;
    let size_kb = std::fs::read_dir(install)?
        .filter_map(|e| e.ok()?.metadata().ok())
        .map(|m| m.len())
        .sum::<u64>()
        .div_ceil(1024);
    for (name, value) in [
        ("DisplayName", "Glint".to_owned()),
        ("DisplayVersion", VERSION.to_owned()),
        ("Publisher", "Glint".to_owned()),
        ("DisplayIcon", format!("{},0", exe.display())),
        ("InstallLocation", install.display().to_string()),
        ("InstallDate", today()),
        ("UninstallString", format!("\"{}\"", uninstaller.display())),
        ("QuietUninstallString", format!("\"{}\" /quiet", uninstaller.display())),
        ("URLInfoAbout", REPOSITORY.to_owned()),
        ("HelpLink", REPOSITORY.to_owned()),
    ] {
        reg_set_string(key, name, &value)?;
    }
    reg_set_dword(key, "EstimatedSize", u32::try_from(size_kb).unwrap_or(u32::MAX))?;
    reg_set_dword(key, "NoModify", 1)?;
    reg_set_dword(key, "NoRepair", 1)?;

    // Same value Glint writes from its General page.
    if autostart {
        reg_set_string(app::RUN_KEY, app::RUN_VALUE, &format!("\"{}\"", exe.display()))
    } else {
        reg_delete_value(app::RUN_KEY, app::RUN_VALUE)
    }
}

/// `YYYYMMDD`, as "Installed apps" expects it (UTC is close enough).
fn today() -> String {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}")
}

/// Orders `a.b.c` versions; anything unparsable counts as 0.
pub fn version_key(v: &str) -> [u32; 3] {
    let mut parts = v.split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0));
    [0; 3].map(|_: u32| parts.next().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_numerically() {
        assert!(version_key("0.1.0") < version_key("1.0.0"));
        assert!(version_key("1.9.0") < version_key("1.10.0"));
        assert_eq!(version_key("1.0"), [1, 0, 0]);
        assert_eq!(version_key("junk"), [0, 0, 0]);
    }

    #[test]
    fn date_format() {
        let d = today();
        assert_eq!(d.len(), 8);
        assert!(d.starts_with("20"));
    }
}
