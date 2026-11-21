//! System-tray process: a hidden window, a notification icon, a native menu,
//! and the engine thread that owns the hardware.
//!
//! * Left click → settings window (separate process, see `settings.rs`).
//! * Right click → quick menu.
//!
//! The UI thread only edits settings and forwards commands; all USB work lives
//! on the engine thread, so the menu never freezes.

use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::process::{Child, ExitCode};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use glint_core::i18n::{self, Lang, Language};
use glint_core::{Effect, Rgb, ZoneMode};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, SetTimer, TrackPopupMenu, TranslateMessage, HICON,
    HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

use crate::config::Config;
use crate::engine::{Command, EngineHandle};
use crate::ipc::{self, DeviceInfo, Inventory};
use crate::{icon, sys};

const WM_TRAY: u32 = WM_APP + 1;
const WM_DEVICES_CHANGED: u32 = WM_APP + 2;
const TRAY_ID: u32 = 1;
const SAVE_TIMER: usize = 1;
const SAVE_DELAY_MS: u32 = 400;
const WM_TIMER: u32 = 0x0113;
const WM_COPYDATA: u32 = 0x004A;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMSUSPEND: u32 = 0x0004;
const PBT_APMRESUMEAUTOMATIC: u32 = 0x0012;
const WM_DEVICECHANGE: u32 = 0x0219;
const DBT_DEVNODES_CHANGED: u32 = 0x0007;

mod id {
    pub const QUIT: u32 = 1;
    pub const OPEN_CONFIG: u32 = 2;
    pub const RELOAD: u32 = 3;
    pub const AUTOSTART: u32 = 4;
    pub const OFF: u32 = 6;
    pub const BREATHING: u32 = 7;
    pub const SPECTRUM: u32 = 8;
    pub const WAVE: u32 = 9;
    pub const OPEN_LOG: u32 = 10;
    pub const SETTINGS: u32 = 11;
    pub const COLOR: u32 = 100;
    pub const BRIGHTNESS: u32 = 200;
    pub const LANGUAGE: u32 = 300;
    /// Per-device / per-zone toggles, indexes into `App::menu_targets`.
    pub const DYNAMIC: u32 = 1000;
}

pub struct Preset {
    pub en: &'static str,
    pub fr: &'static str,
    pub rgb: u32,
}

impl Preset {
    pub fn name(&self, lang: Lang) -> &'static str {
        lang.tr(self.en, self.fr)
    }

    pub fn color(&self) -> Rgb {
        Rgb::from_u32(self.rgb)
    }
}

const fn preset(en: &'static str, fr: &'static str, rgb: u32) -> Preset {
    Preset { en, fr, rgb }
}

pub const PRESETS: &[Preset] = &[
    preset("White", "Blanc", 0xFFFFFF),
    preset("Warm white", "Blanc chaud", 0xFFC08A),
    preset("Red", "Rouge", 0xFF0000),
    preset("Orange", "Orange", 0xFF4000),
    preset("Yellow", "Jaune", 0xFFB000),
    preset("Green", "Vert", 0x00FF00),
    preset("Cyan", "Cyan", 0x00FFFF),
    preset("Blue", "Bleu", 0x0000FF),
    preset("Purple", "Violet", 0x8000FF),
    preset("Pink", "Rose", 0xFF0080),
];
const BRIGHTNESS_STEPS: &[u8] = &[100, 75, 50, 25, 10];

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static OPEN_SETTINGS: AtomicU32 = AtomicU32::new(0);
static QUIT: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app state. Never call Win32 modal loops inside `f`.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

/// What a dynamic menu entry toggles.
enum MenuTarget {
    Device(String),
    Zone(String, String),
}

struct App {
    hwnd: HWND,
    engine: EngineHandle,
    config: Config,
    /// Display language, resolved from `config.language`.
    lang: Lang,
    path: PathBuf,
    board: Option<String>,
    icon: HICON,
    icon_style: icon::Style,
    /// Last solid color picked, reused by "Respiration".
    last_color: Rgb,
    devices: Arc<Mutex<Vec<DeviceInfo>>>,
    menu_targets: Vec<MenuTarget>,
    settings: Option<Child>,
}

enum Action {
    None,
    Quit,
}

fn register_messages() {
    // SAFETY: NUL-terminated strings.
    unsafe {
        TASKBAR_CREATED.store(RegisterWindowMessageW(sys::wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
        OPEN_SETTINGS.store(RegisterWindowMessageW(sys::wide(ipc::OPEN_SETTINGS_MESSAGE).as_ptr()), Ordering::Relaxed);
        QUIT.store(RegisterWindowMessageW(sys::wide(ipc::QUIT_MESSAGE).as_ptr()), Ordering::Relaxed);
    }
}

/// Asks a running tray to exit cleanly (lighting handed back to the firmware).
/// Returns false if Glint is not running.
pub fn request_quit() -> bool {
    register_messages();
    let Some(h) = find_tray() else { return false };
    // SAFETY: posting a registered message to the tray's window.
    unsafe { PostMessageW(h, QUIT.load(Ordering::Relaxed), 0, 0) };
    true
}

/// Finds the running tray's hidden window.
pub fn find_tray() -> Option<HWND> {
    let class = sys::wide(ipc::TRAY_CLASS);
    // SAFETY: NUL-terminated class name.
    let h = unsafe { FindWindowW(class.as_ptr(), null()) };
    (!h.is_null()).then_some(h)
}

pub fn run() -> ExitCode {
    register_messages();
    let Some(_instance) = sys::single_instance(r"Local\Glint.SingleInstance.6f1c2a") else {
        // Already running: launching Glint again opens its settings.
        if let Some(h) = find_tray() {
            // SAFETY: posting a registered message to another process's window.
            unsafe { PostMessageW(h, OPEN_SETTINGS.load(Ordering::Relaxed), 0, 0) };
        }
        return ExitCode::SUCCESS;
    };

    let path = Config::path();
    let (config, config_error) = match Config::load(&path) {
        Ok(c) => (c, None),
        Err(e) => {
            log!("config {}: {e}", path.display());
            (Config::default(), Some(e))
        }
    };
    let board = sys::board_name();
    log!("Glint {} starting (board: {})", env!("CARGO_PKG_VERSION"), board.as_deref().unwrap_or("?"));

    // SAFETY: standard window-class / message-loop boilerplate; every string
    // passed to Win32 is NUL-terminated and outlives the call that uses it.
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class = sys::wide(ipc::TRAY_CLASS);
        let title = sys::wide("Glint (tray)");
        let wc =
            WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinstance, lpszClassName: class.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
        // A hidden *top-level* window: unlike message-only windows it receives
        // the WM_DEVICECHANGE / WM_POWERBROADCAST broadcasts we rely on.
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            log!("cannot create the tray window");
            return ExitCode::FAILURE;
        }

        let devices = Arc::new(Mutex::new(Vec::new()));
        let engine = {
            let devices = devices.clone();
            let hwnd_addr = hwnd as usize;
            EngineHandle::spawn(
                config.scene(),
                config.fps,
                config.driver_config(board.clone()),
                Box::new(move |list: Vec<DeviceInfo>| {
                    if let Err(e) = (Inventory { devices: list.clone() }).save() {
                        log!("cannot write the device inventory: {e}");
                    }
                    if let Ok(mut d) = devices.lock() {
                        *d = list;
                    }
                    // SAFETY: PostMessage is thread-safe; the window outlives the engine.
                    PostMessageW(hwnd_addr as HWND, WM_DEVICES_CHANGED, 0, 0);
                }),
            )
        };

        let last_color = config.effect.color().unwrap_or(Rgb::WHITE);
        let icon_style = icon::Style::for_effect(&config.effect);
        let icon = icon::create(icon_style);
        let app = App {
            hwnd,
            engine,
            lang: sys::lang(config.language),
            config,
            path,
            board,
            icon,
            icon_style,
            last_color,
            devices,
            menu_targets: Vec::new(),
            settings: None,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| {
            a.add_icon();
            if let Some(e) = config_error {
                let (title, body) = a.invalid_config_text();
                a.balloon(title, &format!("{body}\n{e}"));
            }
        });

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    ExitCode::SUCCESS
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP => {
                    with_app(App::open_settings);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_DEVICES_CHANGED => {
            with_app(|a| a.update_tip());
            0
        }
        WM_TIMER if wp == SAVE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(hwnd, SAVE_TIMER) };
            with_app(|a| a.save());
            0
        }
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA, lParam points to a COPYDATASTRUCT valid
            // for the duration of the call.
            let cds = unsafe { &*(lp as *const COPYDATASTRUCT) };
            // Any process of this user can send WM_COPYDATA: check the tag and
            // the size before reading, then parse strictly (Config::parse).
            if cds.dwData != ipc::COPYDATA_SET_CONFIG
                || cds.lpData.is_null()
                || cds.cbData as usize > Config::MAX_TEXT_LEN
            {
                return 0;
            }
            // SAFETY: the sender guarantees `cbData` readable bytes at `lpData`.
            let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
            let applied = std::str::from_utf8(bytes)
                .map_err(|e| e.to_string())
                .and_then(Config::parse)
                .map(|cfg| with_app(|a| a.apply_config(cfg)));
            if let Err(e) = &applied {
                log!("settings window sent an invalid config: {e}");
            }
            LRESULT::from(applied.is_ok())
        }
        WM_POWERBROADCAST => {
            match wp as u32 {
                PBT_APMSUSPEND => send(Command::Suspend),
                PBT_APMRESUMEAUTOMATIC => send(Command::Resume),
                _ => {}
            }
            1
        }
        WM_DEVICECHANGE => {
            if wp as u32 == DBT_DEVNODES_CHANGED {
                send(Command::Rescan);
            }
            1
        }
        WM_DESTROY => {
            // SAFETY: called on the UI thread that owns the message queue.
            unsafe { PostQuitMessage(0) };
            0
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            with_app(|a| a.add_icon()); // Explorer restarted
            0
        }
        m if m != 0 && m == QUIT.load(Ordering::Relaxed) => {
            quit(hwnd);
            0
        }
        m if m != 0 && m == OPEN_SETTINGS.load(Ordering::Relaxed) => {
            with_app(App::open_settings);
            0
        }
        // SAFETY: forwarding the exact arguments we received.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn send(cmd: Command) {
    with_app(|a| a.engine.send(cmd));
}

fn show_menu(hwnd: HWND) {
    let Some(menu) = with_app(|a| a.build_menu()) else { return };
    // SAFETY: `menu` is a valid popup menu owned here; destroyed after use.
    let cmd = unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd); // otherwise the menu won't close on outside click
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        cmd
    };
    if cmd <= 0 {
        return;
    }
    if let Some(Action::Quit) = with_app(|a| a.on_command(cmd as u32)) {
        quit(hwnd);
    }
}

fn quit(hwnd: HWND) {
    let Some(mut app) = APP.with(|a| a.borrow_mut().take()) else { return };
    if let Some(mut child) = app.settings.take() {
        let _ = child.kill();
    }
    app.remove_icon();
    app.engine.shutdown(); // hands lighting back to the firmware
                           // SAFETY: our window, destroyed once.
    unsafe {
        DestroyIcon(app.icon);
        DestroyWindow(hwnd);
    }
}

pub fn effect_label(e: &Effect, lang: Lang) -> String {
    match e {
        Effect::Off => lang.tr("Off", "Éteint").into(),
        Effect::Static { color } => PRESETS
            .iter()
            .find(|p| p.color() == *color)
            .map_or_else(|| format!("{} {color}", lang.tr("Color", "Couleur")), |p| p.name(lang).to_owned()),
        Effect::Breathing { .. } => lang.tr("Breathing", "Respiration").into(),
        Effect::Spectrum { .. } => lang.tr("Spectrum", "Spectre").into(),
        Effect::Wave { .. } => lang.tr("Rainbow wave", "Vague arc-en-ciel").into(),
    }
}

/// A language choice, as menus and the settings window list it. Language
/// names are written in their own language.
pub fn language_name(choice: Language, lang: Lang) -> &'static str {
    match choice {
        Language::System => lang.tr("Same as Windows", "Comme Windows"),
        Language::English => "English",
        Language::French => "Français",
    }
}

/// `AppendMenuW` wrapper.
///
/// # Safety
/// `menu` must be a valid menu handle.
unsafe fn append(menu: HMENU, flags: u32, id: usize, text: &str) {
    let text = sys::wide(text);
    unsafe { AppendMenuW(menu, flags, id, text.as_ptr()) };
}

fn checked(on: bool) -> u32 {
    if on {
        MF_CHECKED
    } else {
        0
    }
}

impl App {
    fn notify_data(&self) -> NOTIFYICONDATAW {
        // SAFETY: plain C struct, all-zero is a valid initial state.
        let mut d: NOTIFYICONDATAW = unsafe { zeroed() };
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.hwnd;
        d.uID = TRAY_ID;
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon;
        let devices = self.devices.lock().map(|s| s.len()).unwrap_or(0);
        let tip = format!(
            "Glint – {} · {devices} {}",
            effect_label(&self.config.effect, self.lang),
            self.lang.tr(
                if devices == 1 { "device" } else { "devices" },
                if devices > 1 { "appareils" } else { "appareil" }
            )
        );
        sys::copy_wide(&mut d.szTip, &tip);
        d
    }

    fn add_icon(&self) {
        let d = self.notify_data();
        // SAFETY: `d` is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_ADD, &d) };
    }

    fn update_tip(&self) {
        let d = self.notify_data();
        // SAFETY: as above.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    fn remove_icon(&self) {
        let d = self.notify_data();
        // SAFETY: as above.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }

    fn refresh_icon(&mut self) {
        let style = icon::Style::for_effect(&self.config.effect);
        if style == self.icon_style {
            self.update_tip();
            return;
        }
        self.icon_style = style;
        let old = self.icon;
        self.icon = icon::create(style);
        self.update_tip();
        if !old.is_null() {
            // SAFETY: the shell now holds the new icon; the old one is unused.
            unsafe { DestroyIcon(old) };
        }
    }

    fn balloon(&self, title: &str, text: &str) {
        let mut d = self.notify_data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_WARNING;
        sys::copy_wide(&mut d.szInfoTitle, title);
        sys::copy_wide(&mut d.szInfo, text);
        // SAFETY: `d` is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    /// Starts the settings window. If one is already open, the new process
    /// focuses it and exits (see `settings::run`).
    fn open_settings(&mut self) {
        match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("settings").spawn()) {
            Ok(child) => self.settings = Some(child),
            Err(e) => log!("cannot open the settings window: {e}"),
        }
    }

    fn save(&self) {
        if let Err(e) = self.config.save(&self.path) {
            log!("cannot save {}: {e}", self.path.display());
        }
    }

    /// Pushes the current config to the engine, saves it and updates the icon.
    fn commit(&mut self) {
        self.engine.send(Command::SetScene(self.config.scene()));
        self.save();
        self.refresh_icon();
    }

    /// Applies a config sent by the settings window. Saving is debounced: a
    /// slider drag sends dozens of configs per second.
    fn apply_config(&mut self, new: Config) {
        if new.fps != self.config.fps {
            self.engine.send(Command::SetFps(new.fps));
        }
        self.engine.send(Command::Reconfigure(new.driver_config(self.board.clone())));
        if let Some(c) = new.effect.color() {
            self.last_color = c;
        }
        self.lang = sys::lang(new.language);
        self.config = new;
        self.engine.send(Command::SetScene(self.config.scene()));
        // SAFETY: our own window; re-arming an existing timer just resets it.
        unsafe { SetTimer(self.hwnd, SAVE_TIMER, SAVE_DELAY_MS, None) };
        self.refresh_icon();
    }

    fn set_effect(&mut self, effect: Effect) {
        if let Some(c) = effect.color() {
            self.last_color = c;
        }
        self.config.effect = effect;
        self.commit();
    }

    fn reload(&mut self) {
        match Config::load(&self.path) {
            Ok(new) => self.apply_config(new),
            Err(e) => {
                log!("reload: {e}");
                self.balloon(self.invalid_config_text().0, &e);
            }
        }
    }

    fn invalid_config_text(&self) -> (&'static str, &'static str) {
        let l = self.lang;
        (
            l.tr("Invalid configuration", "Configuration invalide"),
            l.tr("Defaults are in use.", "Valeurs par défaut utilisées."),
        )
    }

    fn build_menu(&mut self) -> HMENU {
        let e = self.config.effect.clone();
        let l = self.lang;
        let devices = self.devices.lock().map(|s| s.clone()).unwrap_or_default();
        self.menu_targets.clear();
        // SAFETY: every handle comes from CreatePopupMenu; submenus are owned
        // by their parent and destroyed with it.
        unsafe {
            let menu = CreatePopupMenu();
            append(menu, MF_STRING, id::SETTINGS as usize, l.tr("Open Glint…", "Ouvrir Glint…"));
            SetMenuDefaultItem(menu, id::SETTINGS, 0);
            append(menu, MF_SEPARATOR, 0, "");

            let colors = CreatePopupMenu();
            for (i, p) in PRESETS.iter().enumerate() {
                let on = matches!(e, Effect::Static { color } if color == p.color());
                append(colors, MF_STRING | checked(on), (id::COLOR + i as u32) as usize, p.name(l));
            }
            append(colors, MF_SEPARATOR, 0, "");
            append(colors, MF_STRING, id::SETTINGS as usize, l.tr("More colors…", "Plus de couleurs…"));
            let solid = checked(matches!(e, Effect::Static { .. }));
            append(menu, MF_POPUP | solid, colors as usize, l.tr("Solid color", "Couleur fixe"));
            let effects = [
                (matches!(e, Effect::Breathing { .. }), id::BREATHING, l.tr("Breathing", "Respiration")),
                (matches!(e, Effect::Spectrum { .. }), id::SPECTRUM, l.tr("Spectrum", "Spectre")),
                (matches!(e, Effect::Wave { .. }), id::WAVE, l.tr("Rainbow wave", "Vague arc-en-ciel")),
                (matches!(e, Effect::Off), id::OFF, l.tr("All off", "Tout éteindre")),
            ];
            for (on, cmd, text) in effects {
                append(menu, MF_STRING | checked(on), cmd as usize, text);
            }

            let bright = CreatePopupMenu();
            for (i, &b) in BRIGHTNESS_STEPS.iter().enumerate() {
                let on = self.config.brightness == b;
                append(bright, MF_STRING | checked(on), (id::BRIGHTNESS + i as u32) as usize, &format!("{b} %"));
            }
            let title = format!("{} ({} %)", l.tr("Brightness", "Luminosité"), self.config.brightness);
            append(menu, MF_POPUP, bright as usize, &title);
            append(menu, MF_SEPARATOR, 0, "");

            let dev_menu = CreatePopupMenu();
            if devices.is_empty() {
                append(dev_menu, MF_STRING | MF_GRAYED, 0, l.tr("No device detected", "Aucun appareil détecté"));
            }
            for d in &devices {
                let settings = self.config.devices.get(&d.id).cloned().unwrap_or_default();
                let sub = CreatePopupMenu();
                let target = self.target(MenuTarget::Device(d.id.clone()));
                append(sub, MF_STRING | checked(settings.enabled), target, l.tr("On", "Allumé"));
                append(sub, MF_SEPARATOR, 0, "");
                let zone_flags = if settings.enabled { 0 } else { MF_GRAYED };
                for z in &d.zones {
                    let mode = settings.zone(&z.name);
                    let name = i18n::zone_label(l, &z.name);
                    let label = match mode {
                        ZoneMode::Custom(_) => format!("{name} ({})", l.tr("own effect", "effet propre")),
                        _ => name.into_owned(),
                    };
                    let target = self.target(MenuTarget::Zone(d.id.clone(), z.name.clone()));
                    append(sub, MF_STRING | zone_flags | checked(*mode != ZoneMode::Off), target, &label);
                }
                append(dev_menu, MF_POPUP | checked(settings.enabled), sub as usize, &d.name);
            }
            let title = format!("{} ({})", l.tr("Devices", "Appareils"), devices.len());
            append(menu, MF_POPUP, dev_menu as usize, &title);
            append(menu, MF_SEPARATOR, 0, "");

            let autostart = checked(sys::autostart_enabled());
            append(
                menu,
                MF_STRING | autostart,
                id::AUTOSTART as usize,
                l.tr("Start with Windows", "Démarrer avec Windows"),
            );
            let langs = CreatePopupMenu();
            for (i, choice) in Language::ALL.into_iter().enumerate() {
                let on = checked(self.config.language == choice);
                append(langs, MF_STRING | on, (id::LANGUAGE + i as u32) as usize, language_name(choice, l));
            }
            append(menu, MF_POPUP, langs as usize, l.tr("Language", "Langue"));
            append(menu, MF_SEPARATOR, 0, "");
            append(
                menu,
                MF_STRING,
                id::OPEN_CONFIG as usize,
                l.tr("Open configuration file", "Ouvrir le fichier de configuration"),
            );
            append(menu, MF_STRING, id::RELOAD as usize, l.tr("Reload configuration", "Recharger la configuration"));
            append(menu, MF_STRING, id::OPEN_LOG as usize, l.tr("Open log", "Ouvrir le journal"));
            append(menu, MF_SEPARATOR, 0, "");
            append(menu, MF_STRING, id::QUIT as usize, l.tr("Quit", "Quitter"));
            menu
        }
    }
    /// Registers a dynamic menu target and returns its command id.
    fn target(&mut self, t: MenuTarget) -> usize {
        self.menu_targets.push(t);
        (id::DYNAMIC as usize) + self.menu_targets.len() - 1
    }

    fn toggle(&mut self, index: usize) {
        match self.menu_targets.get(index) {
            Some(MenuTarget::Device(dev)) => {
                let d = self.config.device_mut(dev);
                d.enabled = !d.enabled;
            }
            Some(MenuTarget::Zone(dev, zone)) => {
                let d = self.config.device_mut(dev);
                let next = if *d.zone(zone) == ZoneMode::Off { ZoneMode::Global } else { ZoneMode::Off };
                d.set_zone(zone, next);
            }
            None => return,
        }
        self.commit();
    }

    fn on_command(&mut self, cmd: u32) -> Action {
        match cmd {
            id::QUIT => return Action::Quit,
            id::SETTINGS => self.open_settings(),
            id::OFF => self.set_effect(Effect::Off),
            id::BREATHING => self.set_effect(Effect::breathing(self.last_color)),
            id::SPECTRUM => self.set_effect(Effect::spectrum()),
            id::WAVE => self.set_effect(Effect::wave()),
            id::AUTOSTART => {
                if let Err(e) = sys::set_autostart(!sys::autostart_enabled()) {
                    log!("autostart: {e}");
                }
            }
            id::OPEN_CONFIG => sys::open_file(&self.path),
            id::OPEN_LOG => sys::open_file(&Config::dir().join("glint.log")),
            id::RELOAD => self.reload(),
            c if (id::COLOR..id::COLOR + PRESETS.len() as u32).contains(&c) => {
                self.set_effect(Effect::Static { color: PRESETS[(c - id::COLOR) as usize].color() });
            }
            c if (id::BRIGHTNESS..id::BRIGHTNESS + BRIGHTNESS_STEPS.len() as u32).contains(&c) => {
                self.config.brightness = BRIGHTNESS_STEPS[(c - id::BRIGHTNESS) as usize];
                self.commit();
            }
            c if (id::LANGUAGE..id::LANGUAGE + Language::ALL.len() as u32).contains(&c) => {
                self.config.language = Language::from_index((c - id::LANGUAGE) as usize);
                self.lang = sys::lang(self.config.language);
                self.commit();
            }
            c if c >= id::DYNAMIC => self.toggle((c - id::DYNAMIC) as usize),
            _ => {}
        }
        Action::None
    }
}
