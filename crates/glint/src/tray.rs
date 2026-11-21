//! System-tray UI: a hidden window, a notification icon and a native menu.
//!
//! The UI thread only edits settings and forwards commands; all USB work lives
//! on the engine thread, so the menu never freezes.

use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::process::ExitCode;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};

use glint_core::{Effect, Rgb};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, TrackPopupMenu, TranslateMessage, HICON, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

use crate::config::Config;
use crate::engine::{Command, EngineHandle};
use crate::{icon, sys};

const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;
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
    pub const CUSTOM_COLOR: u32 = 5;
    pub const OFF: u32 = 6;
    pub const BREATHING: u32 = 7;
    pub const SPECTRUM: u32 = 8;
    pub const WAVE: u32 = 9;
    pub const OPEN_LOG: u32 = 10;
    pub const COLOR: u32 = 100;
    pub const BRIGHTNESS: u32 = 200;
}

const PRESETS: &[(&str, u32)] = &[
    ("Blanc", 0xFFFFFF),
    ("Rouge", 0xFF0000),
    ("Orange", 0xFF4000),
    ("Jaune", 0xFFB000),
    ("Vert", 0x00FF00),
    ("Cyan", 0x00FFFF),
    ("Bleu", 0x0000FF),
    ("Violet", 0x8000FF),
    ("Rose", 0xFF0080),
];
const BRIGHTNESS_STEPS: &[u8] = &[100, 75, 50, 25, 10];

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app state. Never call Win32 modal loops inside `f`.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

struct App {
    hwnd: HWND,
    engine: EngineHandle,
    config: Config,
    path: PathBuf,
    board: Option<String>,
    icon: HICON,
    /// Last solid color picked, reused by "Respiration".
    last_color: Rgb,
}

enum Action {
    None,
    PickColor(Rgb),
    Quit,
}

pub fn run() -> ExitCode {
    let Some(_instance) = sys::single_instance() else {
        log!("another instance is already running");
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

    let engine = EngineHandle::spawn(
        config.effect.clone(),
        config.brightness_level(),
        config.fps,
        config.driver_config(board.clone()),
    );

    // SAFETY: standard window-class / message-loop boilerplate; every string
    // passed to Win32 is NUL-terminated and outlives the call that uses it.
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class = sys::wide("GlintTray");
        let title = sys::wide("Glint");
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
            engine.shutdown();
            return ExitCode::FAILURE;
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(sys::wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);

        let last_color = config.effect.color().unwrap_or(Rgb::WHITE);
        let icon = icon::create(icon::Style::for_effect(&config.effect));
        APP.with(|a| *a.borrow_mut() = Some(App { hwnd, engine, config, path, board, icon, last_color }));
        with_app(|a| {
            a.add_icon();
            if let Some(e) = config_error {
                a.balloon("Configuration invalide", &format!("Valeurs par défaut utilisées.\n{e}"));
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
            if matches!(lp as u32, WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU) {
                show_menu(hwnd);
            }
            0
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
    match with_app(|a| a.on_command(cmd as u32)) {
        Some(Action::PickColor(initial)) => {
            // Modal dialog: must run with the app state *not* borrowed.
            if let Some(color) = sys::choose_color(hwnd, initial) {
                with_app(|a| a.apply_effect(Effect::Static { color }));
            }
        }
        Some(Action::Quit) => quit(hwnd),
        _ => {}
    }
}

fn quit(hwnd: HWND) {
    let Some(app) = APP.with(|a| a.borrow_mut().take()) else { return };
    app.remove_icon();
    app.engine.shutdown(); // hands lighting back to the firmware
                           // SAFETY: our window, destroyed once.
    unsafe {
        DestroyIcon(app.icon);
        DestroyWindow(hwnd);
    }
}

fn effect_label(e: &Effect) -> String {
    match e {
        Effect::Off => "Éteint".into(),
        Effect::Static { color } => PRESETS
            .iter()
            .find(|p| Rgb::from_u32(p.1) == *color)
            .map_or_else(|| format!("Couleur {color}"), |p| p.0.to_owned()),
        Effect::Breathing { .. } => "Respiration".into(),
        Effect::Spectrum { .. } => "Spectre".into(),
        Effect::Wave { .. } => "Vague arc-en-ciel".into(),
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
        let devices = self.engine.status.lock().map(|s| s.len()).unwrap_or(0);
        let tip = format!("Glint – {} · {devices} périphérique(s)", effect_label(&self.config.effect));
        sys::copy_wide(&mut d.szTip, &tip);
        d
    }

    fn add_icon(&self) {
        let d = self.notify_data();
        // SAFETY: `d` is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_ADD, &d) };
    }

    fn remove_icon(&self) {
        let d = self.notify_data();
        // SAFETY: as above.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }

    fn refresh_icon(&mut self) {
        let old = self.icon;
        self.icon = icon::create(icon::Style::for_effect(&self.config.effect));
        let d = self.notify_data();
        // SAFETY: `old` is no longer referenced once the shell has the new icon.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &d);
            if !old.is_null() {
                DestroyIcon(old);
            }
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

    fn save(&self) {
        if let Err(e) = self.config.save(&self.path) {
            log!("cannot save {}: {e}", self.path.display());
        }
    }

    fn apply_effect(&mut self, effect: Effect) {
        if let Some(c) = effect.color() {
            self.last_color = c;
        }
        self.config.effect = effect.clone();
        self.engine.send(Command::SetEffect(effect));
        self.save();
        self.refresh_icon();
    }

    fn reload(&mut self) {
        match Config::load(&self.path) {
            Ok(new) => {
                let old_drivers = self.config.driver_config(self.board.clone());
                let new_drivers = new.driver_config(self.board.clone());
                self.engine.send(Command::SetBrightness(new.brightness_level()));
                self.engine.send(Command::SetFps(new.fps));
                self.engine.send(Command::SetEffect(new.effect.clone()));
                if new_drivers != old_drivers {
                    self.engine.send(Command::Reconfigure(new_drivers));
                }
                if let Some(c) = new.effect.color() {
                    self.last_color = c;
                }
                self.config = new;
                self.refresh_icon();
            }
            Err(e) => {
                log!("reload: {e}");
                self.balloon("Configuration invalide", &e);
            }
        }
    }

    fn build_menu(&self) -> HMENU {
        let e = &self.config.effect;
        let devices = self.engine.status.lock().map(|s| s.clone()).unwrap_or_default();
        // SAFETY: every handle comes from CreatePopupMenu; submenus are owned
        // by their parent and destroyed with it.
        unsafe {
            let menu = CreatePopupMenu();
            append(menu, MF_STRING | MF_GRAYED, 0, concat!("Glint ", env!("CARGO_PKG_VERSION")));

            let dev_menu = CreatePopupMenu();
            if devices.is_empty() {
                append(dev_menu, MF_STRING | MF_GRAYED, 0, "Aucun périphérique détecté");
            }
            for d in &devices {
                append(dev_menu, MF_STRING | MF_GRAYED, 0, d);
            }
            append(menu, MF_POPUP, dev_menu as usize, &format!("Périphériques ({})", devices.len()));
            append(menu, MF_SEPARATOR, 0, "");

            let colors = CreatePopupMenu();
            for (i, &(name, hex)) in PRESETS.iter().enumerate() {
                let on = matches!(e, Effect::Static { color } if *color == Rgb::from_u32(hex));
                append(colors, MF_STRING | checked(on), (id::COLOR + i as u32) as usize, name);
            }
            append(colors, MF_SEPARATOR, 0, "");
            append(colors, MF_STRING, id::CUSTOM_COLOR as usize, "Personnalisée…");
            append(menu, MF_POPUP | checked(matches!(e, Effect::Static { .. })), colors as usize, "Couleur fixe");
            append(
                menu,
                MF_STRING | checked(matches!(e, Effect::Breathing { .. })),
                id::BREATHING as usize,
                "Respiration",
            );
            append(menu, MF_STRING | checked(matches!(e, Effect::Spectrum { .. })), id::SPECTRUM as usize, "Spectre");
            append(menu, MF_STRING | checked(matches!(e, Effect::Wave { .. })), id::WAVE as usize, "Vague arc-en-ciel");
            append(menu, MF_STRING | checked(matches!(e, Effect::Off)), id::OFF as usize, "Éteindre");
            append(menu, MF_SEPARATOR, 0, "");

            let bright = CreatePopupMenu();
            for (i, &b) in BRIGHTNESS_STEPS.iter().enumerate() {
                let on = self.config.brightness == b;
                append(bright, MF_STRING | checked(on), (id::BRIGHTNESS + i as u32) as usize, &format!("{b} %"));
            }
            append(menu, MF_POPUP, bright as usize, &format!("Luminosité ({} %)", self.config.brightness));
            append(menu, MF_SEPARATOR, 0, "");

            append(
                menu,
                MF_STRING | checked(sys::autostart_enabled()),
                id::AUTOSTART as usize,
                "Démarrer avec Windows",
            );
            append(menu, MF_STRING, id::OPEN_CONFIG as usize, "Ouvrir la configuration");
            append(menu, MF_STRING, id::RELOAD as usize, "Recharger la configuration");
            append(menu, MF_STRING, id::OPEN_LOG as usize, "Ouvrir le journal");
            append(menu, MF_SEPARATOR, 0, "");
            append(menu, MF_STRING, id::QUIT as usize, "Quitter");
            menu
        }
    }

    fn on_command(&mut self, cmd: u32) -> Action {
        match cmd {
            id::QUIT => return Action::Quit,
            id::CUSTOM_COLOR => return Action::PickColor(self.last_color),
            id::OFF => self.apply_effect(Effect::Off),
            id::BREATHING => self.apply_effect(Effect::breathing(self.last_color)),
            id::SPECTRUM => self.apply_effect(Effect::spectrum()),
            id::WAVE => self.apply_effect(Effect::wave()),
            id::AUTOSTART => {
                if let Err(e) = sys::set_autostart(!sys::autostart_enabled()) {
                    log!("autostart: {e}");
                }
            }
            id::OPEN_CONFIG => sys::open_file(&self.path),
            id::OPEN_LOG => sys::open_file(&Config::dir().join("glint.log")),
            id::RELOAD => self.reload(),
            c if (id::COLOR..id::COLOR + PRESETS.len() as u32).contains(&c) => {
                let color = Rgb::from_u32(PRESETS[(c - id::COLOR) as usize].1);
                self.apply_effect(Effect::Static { color });
            }
            c if (id::BRIGHTNESS..id::BRIGHTNESS + BRIGHTNESS_STEPS.len() as u32).contains(&c) => {
                self.config.brightness = BRIGHTNESS_STEPS[(c - id::BRIGHTNESS) as usize];
                self.engine.send(Command::SetBrightness(self.config.brightness_level()));
                self.save();
            }
            _ => {}
        }
        Action::None
    }
}
