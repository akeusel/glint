//! Names that identify Glint on the system, shared by the app, its installer
//! scripts' counterpart (`uninstall.exe`) and the RAM service.

/// Folder name under `%LOCALAPPDATA%\Programs`, `%APPDATA%` and `Program Files`.
pub const DIR_NAME: &str = "Glint";
/// Window class of the tray's hidden window, used to find it.
pub const TRAY_CLASS: &str = "GlintTray";
/// Registered message: show the settings window.
pub const OPEN_SETTINGS_MESSAGE: &str = "Glint.OpenSettings";
/// Registered message: exit cleanly, handing lighting back to the firmware.
pub const QUIT_MESSAGE: &str = "Glint.Quit";
/// `HKCU` autostart entry.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "Glint";
/// `HKCU` "Installed apps" entry.
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Glint";
/// Start-menu shortcut, in the user's Programs folder.
pub const SHORTCUT_NAME: &str = "Glint.lnk";
