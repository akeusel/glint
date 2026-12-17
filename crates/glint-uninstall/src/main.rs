//! `uninstall.exe` – removes Glint cleanly.
//!
//! ```text
//! uninstall.exe [/quiet] [/purge]
//!   /quiet   no dialogs (used by "QuietUninstallString")
//!   /purge   also delete the user's settings (config.toml)
//! ```
//!
//! What goes away: the program folder, the Start-menu shortcut, the autostart
//! and "Installed apps" entries, the RAM service and its folder (after a UAC
//! prompt, only if it is installed), and the files Glint generated in
//! `%APPDATA%\Glint` (log, device inventory). The user's settings stay unless
//! they ask otherwise.
//!
//! An exe cannot delete the folder it runs from, so the installed copy first
//! relaunches itself from `%TEMP%`; that copy deletes itself when done.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod win;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    glint_win::restrict_dll_search();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a.eq_ignore_ascii_case(flag));
    let opts = Options { quiet: has("/quiet") || has("--quiet"), purge: has("/purge") || has("--purge") };

    if has(glint_win::REMOVE_RAM_SERVICE_FLAG) {
        // Elevated helper: only removes the RAM service, takes no path.
        return if glint_win::remove_ram_service() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if !has(STAGE2_FLAG) {
        if let Some(code) = relaunch_from_temp(&args, opts.quiet) {
            return code;
        }
    }
    run(opts)
}

#[cfg(windows)]
const STAGE2_FLAG: &str = "--from-temp";

#[cfg(windows)]
#[derive(Clone, Copy)]
struct Options {
    quiet: bool,
    purge: bool,
}

/// Copies this exe to `%TEMP%` and runs the copy. `None`: run in place.
/// In quiet mode, waits for the copy and returns its exit code, so that a
/// script calling `uninstall.exe /quiet` knows when and how it ended.
#[cfg(windows)]
fn relaunch_from_temp(args: &[String], wait: bool) -> Option<std::process::ExitCode> {
    use std::process::ExitCode;
    let me = std::env::current_exe().ok()?;
    let dir = win::private_temp_dir()?;
    let copy = dir.join("uninstall.exe");
    let child = std::fs::copy(&me, &copy)
        .ok()
        .and_then(|_| std::process::Command::new(&copy).args(args).arg(STAGE2_FLAG).spawn().ok());
    let Some(mut child) = child else {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    };
    if !wait {
        return Some(ExitCode::SUCCESS);
    }
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
    Some(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

#[cfg(windows)]
fn run(opts: Options) -> std::process::ExitCode {
    use std::process::ExitCode;

    let paths = glint_win::Paths::resolve();
    let l = glint_win::lang(paths.data.as_deref());
    let service = glint_win::ram_service_installed();
    let mut purge = opts.purge;
    if !opts.quiet {
        match win::confirm(l, service, purge) {
            Some(p) => purge = p,
            None => {
                win::delete_self_if_temp();
                return ExitCode::FAILURE;
            }
        }
    }

    let mut problems = Vec::new();
    glint_win::stop_glint(paths.install.as_deref());
    if service && glint_win::run_elevated(glint_win::REMOVE_RAM_SERVICE_FLAG) != glint_win::Elevated::Exited(0) {
        problems.push(l.tr(
            "The RAM service was not removed (administrator rights were declined).",
            "Le service RAM n'a pas été retiré (droits administrateur refusés).",
        ));
    }
    glint_win::remove_registration(paths.programs.as_deref());
    if let Some(data) = &paths.data {
        remove_user_files(data, purge);
    }
    if let Some(dir) = &paths.install {
        if !glint_win::remove_dir_patiently(dir) {
            problems.push(l.tr(
                "The program folder could not be removed completely.",
                "Le dossier du programme n'a pas pu être entièrement supprimé.",
            ));
        }
    }

    if !opts.quiet {
        win::done(l, &problems);
    }
    win::delete_self_if_temp();
    if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Files Glint generates in `%APPDATA%\Glint`. `config.toml` is the user's
/// own data and only goes with `purge`.
#[cfg(windows)]
fn remove_user_files(dir: &std::path::Path, purge: bool) {
    const GENERATED: &[&str] = &["glint.log", "devices.toml", "config.toml.tmp", "devices.toml.tmp"];
    for name in GENERATED.iter().chain(purge.then_some(&"config.toml")) {
        let _ = std::fs::remove_file(dir.join(name));
    }
    let _ = std::fs::remove_dir(dir); // only if now empty
}
