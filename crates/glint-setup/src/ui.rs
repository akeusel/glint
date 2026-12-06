//! The installer's window: welcome → working → done (or a problem).

use std::process::{Command, ExitCode};
use std::rc::Rc;
use std::time::Duration;

use glint_core::i18n::Lang;
use glint_win::Paths;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::install::{self, version_key, Options, VERSION};
use crate::payload;

slint::include_modules!();

const SCREEN_WORKING: i32 = 1;
const SCREEN_DONE: i32 = 2;
const SCREEN_PROBLEM: i32 = 3;

pub fn run(dry_run: bool) -> ExitCode {
    let paths = Paths::resolve();
    let l = glint_win::lang(paths.data.as_deref());
    let Ok(ui) = SetupWindow::new() else { return ExitCode::FAILURE };
    // After the window exists: translations live in the platform's context.
    let _ = slint::select_bundled_translation(l.code());
    let installed = glint_win::installed_version();
    let ram_installed = glint_win::ram_service_installed();

    ui.set_subtitle(l.tr("Native, light and private RGB lighting.", "Éclairage RGB natif, léger et privé.").into());
    ui.set_installed(installed.is_some());
    ui.set_update(installed.as_deref().is_some_and(|v| version_key(v) < version_key(VERSION)));
    ui.set_version_line(version_line(installed.as_deref(), l).into());
    ui.set_autostart(installed.is_none() || glint_win::autostart_enabled());
    ui.set_pawnio(glint_win::pawnio_installed());
    ui.set_ram(ram_installed);

    if !payload::present() && !dry_run {
        problem(
            &ui,
            l,
            l.tr(
                "This build of the installer is empty: build it with scripts\\build-release.ps1.",
                "Cet installateur a été compilé sans Glint : utilisez scripts\\build-release.ps1.",
            )
            .into(),
        );
    }

    // Closing the window mid-install would leave Glint half copied.
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || match weak.upgrade() {
        Some(ui) if ui.get_screen() == SCREEN_WORKING => slint::CloseRequestResponse::KeepWindowShown,
        _ => slint::CloseRequestResponse::HideWindow,
    });

    let weak = ui.as_weak();
    ui.on_install(move || {
        let Some(ui) = weak.upgrade() else { return };
        let opts = Options { autostart: ui.get_autostart(), ram: ui.get_ram(), ram_was_installed: ram_installed };
        ui.set_screen(SCREEN_WORKING);
        ui.set_progress(0.0);
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let report = {
                let weak = weak.clone();
                move |fraction: f32, text: String| {
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_progress(fraction);
                            if !text.is_empty() {
                                ui.set_step(text.into());
                            }
                        }
                    });
                }
            };
            let result = if dry_run { rehearse(l, &report) } else { install::run(opts, l, &report) };
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                match result {
                    Ok(outcome) => {
                        let title = if ui.get_update() {
                            l.tr("Glint is up to date.", "Glint est à jour.")
                        } else {
                            l.tr("Glint is ready.", "Glint est prêt.")
                        };
                        let mut detail = String::from(l.tr(
                            "It waits in the notification area, next to the clock.",
                            "Il vous attend dans la zone de notification, près de l'horloge.",
                        ));
                        if let Some(note) = outcome.note {
                            detail = format!("{detail}\n\n{note}");
                        }
                        ui.set_outcome_title(title.into());
                        ui.set_outcome_detail(detail.into());
                        ui.set_screen(SCREEN_DONE);
                    }
                    Err(message) => problem(&ui, l, message),
                }
            });
        });
    });

    // PawnIO comes from its publisher, through winget, in a window the user
    // sees. The installer itself never touches the network.
    let pawnio_timer = Rc::new(Timer::default());
    let weak = ui.as_weak();
    let timer = pawnio_timer.clone();
    ui.on_install_pawnio(move || {
        let Some(ui) = weak.upgrade() else { return };
        let winget =
            Command::new("winget").args(["install", "--id", "namazso.PawnIO", "--exact", "--source", "winget"]).spawn();
        if winget.is_err() {
            open_url("https://pawnio.eu");
        }
        ui.set_pawnio_pending(true);
        let weak = ui.as_weak();
        timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
            if let Some(ui) = weak.upgrade() {
                if !ui.get_pawnio() && glint_win::pawnio_installed() {
                    ui.set_pawnio(true);
                    ui.set_pawnio_pending(false);
                    ui.set_ram(true);
                }
            }
        });
    });

    let weak = ui.as_weak();
    ui.on_uninstall(move || {
        if let Some(dir) = &Paths::resolve().install {
            if Command::new(dir.join("uninstall.exe")).spawn().is_ok() {
                if let Some(ui) = weak.upgrade() {
                    let _ = ui.hide();
                }
            }
        }
    });

    let weak = ui.as_weak();
    ui.on_open_glint(move || {
        if let Some(dir) = &Paths::resolve().install {
            let _ = Command::new(dir.join("glint.exe")).arg("settings").spawn();
        }
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    let weak = ui.as_weak();
    ui.on_dismiss(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    let res = ui.run();
    drop(pawnio_timer);
    if res.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn problem(ui: &SetupWindow, l: Lang, message: String) {
    ui.set_outcome_title(l.tr("Glint could not be installed.", "Glint n'a pas pu être installé.").into());
    ui.set_outcome_detail(message.into());
    ui.set_screen(SCREEN_PROBLEM);
}

fn version_line(installed: Option<&str>, l: Lang) -> String {
    match installed {
        None => format!("Version {VERSION}"),
        Some(v) if version_key(v) < version_key(VERSION) => format!("{v}  →  {VERSION}"),
        Some(v) if version_key(v) == version_key(VERSION) => {
            format!("Version {VERSION} · {}", l.tr("already installed", "déjà installée"))
        }
        Some(v) => format!(
            "{} {v} · {} {VERSION}",
            l.tr("Installed:", "Installée :"),
            l.tr("this installer:", "cet installateur :")
        ),
    }
}

/// `--dry-run`: walks through the screens without changing anything.
fn rehearse(l: Lang, progress: &dyn Fn(f32, String)) -> Result<install::Outcome, String> {
    let steps = [
        (0.08, l.tr("Closing Glint…", "Fermeture de Glint…")),
        (0.25, l.tr("Copying files…", "Copie des fichiers…")),
        (0.55, l.tr("Adding Glint to the Start menu…", "Ajout au menu Démarrer…")),
        (0.92, l.tr("Starting Glint…", "Démarrage de Glint…")),
        (1.0, ""),
    ];
    for (fraction, text) in steps {
        progress(fraction, text.into());
        std::thread::sleep(Duration::from_millis(700));
    }
    Ok(install::Outcome { note: None })
}

fn open_url(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, url) = (glint_win::wide("open"), glint_win::wide(url));
    // SAFETY: NUL-terminated strings.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}
