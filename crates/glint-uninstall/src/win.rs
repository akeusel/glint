//! Win32 plumbing specific to the uninstaller: its dialogs and the temporary
//! copy that deletes itself. The rest is shared with the installer
//! (`glint-win`).

use std::ffi::OsString;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use glint_core::i18n::Lang;
use glint_win::wide;
use windows_sys::Win32::Foundation::{MAX_PATH, S_OK};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDCBF_CANCEL_BUTTON, TDCBF_OK_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_VERIFICATION_FLAG_CHECKED,
};

/// Argument of the elevated helper that removes the RAM service.
pub const REMOVE_SERVICE_FLAG: &str = "--remove-ram-service";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ID_UNINSTALL: i32 = 100;

// ---------------------------------------------------------------- dialogs --

struct Dialog<'a> {
    instruction: &'a str,
    content: &'a str,
    /// Custom primary button (`None`: a single OK button).
    action: Option<&'a str>,
    checkbox: Option<(&'a str, bool)>,
}

/// Shows a task dialog with Glint's icon. Returns (button id, checkbox state).
fn task_dialog(d: &Dialog<'_>) -> (i32, bool) {
    let title = wide("Glint");
    let instruction = wide(d.instruction);
    let content = wide(d.content);
    let action = d.action.map(wide);
    let check = d.checkbox.map(|(t, _)| wide(t));
    let buttons: Vec<TASKDIALOG_BUTTON> =
        action.iter().map(|a| TASKDIALOG_BUTTON { nButtonID: ID_UNINSTALL, pszButtonText: a.as_ptr() }).collect();

    // SAFETY: plain data; every pointer set below outlives the call.
    let mut cfg: TASKDIALOGCONFIG = unsafe { zeroed() };
    cfg.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
    // SAFETY: handle of this exe, which carries the icon resource 1.
    cfg.hInstance = unsafe { GetModuleHandleW(null()) };
    cfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
    if d.checkbox.is_some_and(|(_, on)| on) {
        cfg.dwFlags |= TDF_VERIFICATION_FLAG_CHECKED;
    }
    cfg.dwCommonButtons = if action.is_some() { TDCBF_CANCEL_BUTTON } else { TDCBF_OK_BUTTON };
    cfg.pszWindowTitle = title.as_ptr();
    cfg.Anonymous1.pszMainIcon = 1 as _; // MAKEINTRESOURCE(1): the app icon
    cfg.pszMainInstruction = instruction.as_ptr();
    cfg.pszContent = content.as_ptr();
    cfg.cButtons = buttons.len() as u32;
    cfg.pButtons = buttons.as_ptr();
    cfg.nDefaultButton = if action.is_some() { ID_UNINSTALL } else { 0 };
    cfg.pszVerificationText = check.as_ref().map_or(null(), |c| c.as_ptr());

    let (mut button, mut checked) = (0i32, 0i32);
    // SAFETY: `cfg` is fully initialized; out-parameters are valid.
    let hr = unsafe { TaskDialogIndirect(&cfg, &mut button, null_mut(), &mut checked) };
    if hr != S_OK {
        return (0, false);
    }
    (button, checked != 0)
}

/// Asks for confirmation. `Some(purge)` to proceed, `None` if cancelled.
pub fn confirm(l: Lang, service: bool, purge: bool) -> Option<bool> {
    let mut content = String::from(l.tr(
        "Glint will be removed from this computer. Your devices' lighting will go back to its original settings.",
        "Glint sera supprimé de cet ordinateur. L'éclairage de vos appareils reviendra à ses réglages d'origine.",
    ));
    if service {
        content.push_str(l.tr(
            "\n\nThe RAM lighting service will be removed as well: Windows will ask for permission.",
            "\n\nLe service d'éclairage de la RAM sera aussi retiré : Windows demandera une autorisation.",
        ));
    }
    let (button, purge) = task_dialog(&Dialog {
        instruction: l.tr("Uninstall Glint?", "Désinstaller Glint ?"),
        content: &content,
        action: Some(l.tr("Uninstall", "Désinstaller")),
        checkbox: Some((
            l.tr("Also delete my settings (colors, effects)", "Supprimer aussi mes réglages (couleurs, effets)"),
            purge,
        )),
    });
    (button == ID_UNINSTALL).then_some(purge)
}

pub fn done(l: Lang, problems: &[&str]) {
    let (instruction, content) = if problems.is_empty() {
        (
            l.tr("Glint has been uninstalled.", "Glint a été désinstallé."),
            String::from(l.tr("Thank you for using Glint.", "Merci d'avoir utilisé Glint.")),
        )
    } else {
        (
            l.tr("Glint was uninstalled, with some issues.", "Glint a été désinstallé, avec des réserves."),
            problems.join("\n"),
        )
    };
    task_dialog(&Dialog { instruction, content: &content, action: None, checkbox: None });
}

// -------------------------------------------------------------- self-delete --

/// Prefix of the private folder the temporary copy runs from.
pub const TEMP_DIR_PREFIX: &str = "glint-uninstall-";

/// A fresh, private folder in `%TEMP%` for the temporary copy. Created by us
/// just now (`create_dir` fails if it exists), so nobody could have planted a
/// DLL next to the exe.
pub fn private_temp_dir() -> Option<PathBuf> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.subsec_nanos();
    let dir = std::env::temp_dir().join(format!("{TEMP_DIR_PREFIX}{}-{nanos:08x}", std::process::id()));
    std::fs::create_dir(&dir).ok()?;
    Some(dir)
}

/// The temporary copy cannot delete itself while it runs: a hidden `cmd`
/// removes it and its folder a moment after it exits.
pub fn delete_self_if_temp() {
    let (Ok(me), Some(tmp)) = (std::env::current_exe(), std::env::temp_dir().canonicalize().ok()) else { return };
    let Some(dir) = me.parent() else { return };
    let ours = dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(TEMP_DIR_PREFIX))
        && dir.canonicalize().is_ok_and(|d| d.parent() == Some(tmp.as_path()));
    if !ours {
        return;
    }
    let mut sys = [0u16; MAX_PATH as usize];
    // SAFETY: buffer of MAX_PATH characters.
    let n = unsafe { GetSystemDirectoryW(sys.as_mut_ptr(), sys.len() as u32) } as usize;
    if n == 0 || n >= sys.len() {
        return;
    }
    let system = PathBuf::from(OsString::from_wide(&sys[..n]));
    let ping = system.join("PING.EXE");
    let script = format!(
        "\"{}\" -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        ping.display(),
        me.display(),
        dir.display()
    );
    let _ = std::process::Command::new(system.join("cmd.exe"))
        .args(["/d", "/c"])
        // cmd strips one outer pair of quotes from a /c line: add it.
        .raw_arg(format!("\"{script}\""))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
