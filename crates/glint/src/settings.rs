//! Settings window (`glint settings`), a separate short-lived process.
//!
//! Keeping the UI out of the tray process means the toolkit and its fonts are
//! only loaded while the window is open: closing it gives all that memory
//! back, and the always-on part stays tiny.
//!
//! The window never touches the hardware. It edits a `Config` and sends it to
//! the tray (`ipc.rs`), which applies it immediately and saves it.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use glint_core::i18n::{self, Lang, Language};
use glint_core::{Effect, Led, Rgb, Zone, ZoneMode};
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel,
};
use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, SendMessageTimeoutW, SetForegroundWindow, ShowWindow,
    SMTO_ABORTIFHUNG, SW_RESTORE, WM_COPYDATA,
};

use crate::config::Config;
use crate::ipc::{self, Inventory};
use crate::menu::{effect_label, PRESETS};
use crate::sys;
use crate::tray;

slint::include_modules!();

const WINDOW_TITLE: &str = "Glint";
/// Speed slider: 0 % ↔ this period, 100 % ↔ `FAST_MS` (logarithmic).
const SLOW_MS: f32 = 12_000.0;
const FAST_MS: f32 = 700.0;
const PREVIEW_LEDS: usize = 64;
const SPECTRUM_SIZE: (u32, u32) = (480, 150);

struct State {
    config: Config,
    /// Display language, resolved from `config.language`.
    lang: Lang,
    inventory: Inventory,
    /// Why `config.toml` could not be used, shown in the status line.
    config_error: Option<String>,
    config_stamp: Option<SystemTime>,
    inventory_stamp: Option<SystemTime>,
    start: Instant,
    /// When this window last sent a config: the tray saves it a moment
    /// later, and that write must not be read back as an outside change.
    last_edit: Instant,
}

/// How long after an edit the window ignores `config.toml` changes (the
/// tray saves 400 ms after the last change).
const OWN_WRITE_GRACE: Duration = Duration::from_millis(1500);

/// Device list models, kept alive so updates happen in place: an expanded
/// color picker stays open while its zone row changes.
struct Models {
    devices: Rc<VecModel<DeviceRow>>,
    zones: RefCell<Vec<Rc<VecModel<ZoneRow>>>>,
    /// (device id, zone count) of what is currently shown.
    shape: RefCell<Vec<(String, usize)>>,
    preview: Rc<VecModel<slint::Color>>,
    /// LED positions of the preview strip, built once.
    preview_leds: Vec<Led>,
}

fn stamp(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn to_color(c: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(c.r, c.g, c.b)
}

fn from_color(c: slint::Color) -> Rgb {
    Rgb::new(c.red(), c.green(), c.blue())
}

fn period(speed: f32) -> u32 {
    (SLOW_MS * (FAST_MS / SLOW_MS).powf(speed.clamp(0.0, 100.0) / 100.0)) as u32
}

fn speed_of(period_ms: u32) -> f32 {
    ((period_ms.max(1) as f32 / SLOW_MS).ln() / (FAST_MS / SLOW_MS).ln() * 100.0).clamp(0.0, 100.0)
}

/// Hue and saturation in `[0, 1]` (the spectrum field's coordinates).
fn hue_sat(c: Rgb) -> (f32, f32) {
    let (r, g, b) = (f32::from(c.r), f32::from(c.g), f32::from(c.b));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if max == 0.0 || d == 0.0 {
        return (0.0, 0.0);
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, d / max)
}

/// The hue × saturation field drawn behind the color picker.
fn spectrum_image() -> Image {
    let (w, h) = SPECTRUM_SIZE;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let c = Rgb::from_hsv(x as f32 / (w - 1) as f32, y as f32 / (h - 1) as f32, 1.0);
        *px = Rgb8Pixel { r: c.r, g: c.g, b: c.b };
    }
    Image::from_rgb8(buf)
}

/// Sends the config to the tray. Returns false if the tray is not running.
fn send_to_tray(cfg: &Config) -> bool {
    let Some(tray) = tray::find_tray() else { return false };
    let text = cfg.to_toml();
    let cds =
        COPYDATASTRUCT { dwData: ipc::COPYDATA_SET_CONFIG, cbData: text.len() as u32, lpData: text.as_ptr() as *mut _ };
    let mut result = 0usize;
    // SAFETY: `cds` and `text` outlive the synchronous call; the timeout keeps
    // the UI responsive if the tray is busy.
    let ok = unsafe {
        SendMessageTimeoutW(tray, WM_COPYDATA, 0, &cds as *const _ as LPARAM, SMTO_ABORTIFHUNG, 500, &mut result)
    };
    ok != 0 && result != 0
}

/// Path of the executable that owns `hwnd`, lowercased.
fn window_exe(hwnd: HWND) -> Option<String> {
    // SAFETY: plain queries; the process handle is closed before returning.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
    }
}

struct Search {
    exe: String,
    found: HWND,
}

unsafe extern "system" fn visit_window(hwnd: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: `lp` is the `Search` passed to EnumWindows, alive during the call.
    let search = unsafe { &mut *(lp as *mut Search) };
    let mut title = [0u16; 16]; // longer titles are truncated, so they cannot match
                                // SAFETY: the buffer length is passed along.
    let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    let is_ours = n > 0 && String::from_utf16_lossy(&title[..n as usize]) == WINDOW_TITLE;
    if is_ours && window_exe(hwnd).is_some_and(|exe| exe == search.exe) {
        search.found = hwnd;
        return 0; // stop
    }
    1
}

/// Brings the open settings window forward. Matches the title *and* the owning
/// executable: an unrelated window titled "Glint" (an Explorer folder) is left alone.
pub fn focus_existing() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut search = Search { exe: exe.to_string_lossy().to_lowercase(), found: std::ptr::null_mut() };
    // SAFETY: `search` outlives the synchronous enumeration.
    unsafe {
        EnumWindows(Some(visit_window), &mut search as *mut Search as LPARAM);
        if !search.found.is_null() {
            ShowWindow(search.found, SW_RESTORE);
            SetForegroundWindow(search.found);
        }
    }
}

/// Starts the tray if it is not running and waits for its window.
fn ensure_tray() {
    if tray::find_tray().is_some() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if std::process::Command::new(exe).spawn().is_ok() {
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(100));
                if tray::find_tray().is_some() {
                    return;
                }
            }
        }
    }
}

pub fn run() -> ExitCode {
    let Some(_instance) = sys::single_instance(r"Local\Glint.Settings.6f1c2a") else {
        focus_existing();
        return ExitCode::SUCCESS;
    };
    ensure_tray();

    let ui = match SettingsWindow::new() {
        Ok(ui) => ui,
        Err(e) => {
            log!("cannot create the settings window: {e}");
            return ExitCode::FAILURE;
        }
    };

    // A file that does not exist yet is created with the defaults: those must
    // never replace what the tray is running with.
    let existed = Config::path().exists();
    let (config, config_error) = match Config::load(&Config::path()) {
        Ok(c) => {
            // Hand edits made while the window was closed take effect now.
            if existed {
                send_to_tray(&c);
            }
            (c, None)
        }
        Err(e) => (Config::default(), Some(e)),
    };
    let state = Rc::new(RefCell::new(State {
        lang: sys::lang(config.language),
        config,
        config_error,
        inventory: Inventory::load(),
        config_stamp: stamp(&Config::path()),
        inventory_stamp: stamp(&Inventory::path()),
        start: Instant::now(),
        last_edit: Instant::now().checked_sub(OWN_WRITE_GRACE).unwrap_or_else(Instant::now),
    }));
    let models = Rc::new(Models {
        devices: Rc::new(VecModel::default()),
        zones: RefCell::default(),
        shape: RefCell::default(),
        preview: Rc::new(VecModel::from(vec![slint::Color::default(); PREVIEW_LEDS])),
        preview_leds: Zone::linear("preview", PREVIEW_LEDS).leds,
    });

    let bridge = ui.global::<Bridge>();
    let presets: Vec<slint::Color> = PRESETS.iter().map(|p| to_color(p.color())).collect();
    bridge.set_presets(ModelRc::new(VecModel::from(presets)));
    bridge.set_spectrum(spectrum_image());
    bridge.on_hs_color(|h, s| to_color(Rgb::from_hsv(h, s, 1.0)));

    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_devices(models.devices.clone().into());
    ui.set_preview(models.preview.clone().into());
    ui.set_autostart(sys::autostart_enabled());
    {
        let s = state.borrow();
        show_language(&ui, &s);
        show_global(&ui, &s);
        models.sync(&s);
        draw_preview(&models, &s);
        show_status(&ui, &s);
    }

    // The preview animates only while the effect does: a static or off
    // effect costs no timer at all.
    let preview_timer = Rc::new(Timer::default());
    let animated = state.borrow().config.effect.is_animated();
    sync_preview_timer(&preview_timer, animated, &state, &models);

    wire_callbacks(&ui, &state, &models, &preview_timer);

    // Follow changes made elsewhere (tray menu, hand edits, hot-plug). Hand
    // edits of config.toml are applied live: no "reload" command needed.
    let watch_timer = Timer::default();
    {
        let (ui_weak, state, models) = (ui.as_weak(), state.clone(), models.clone());
        let preview_timer = preview_timer.clone();
        watch_timer.start(TimerMode::Repeated, Duration::from_millis(1000), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            let (cfg_stamp, inv_stamp) = (stamp(&Config::path()), stamp(&Inventory::path()));
            let mut dirty = false;
            if inv_stamp != s.inventory_stamp {
                s.inventory_stamp = inv_stamp;
                s.inventory = Inventory::load();
                dirty = true;
            }
            if cfg_stamp != s.config_stamp && s.last_edit.elapsed() >= OWN_WRITE_GRACE {
                s.config_stamp = cfg_stamp;
                match Config::load(&Config::path()) {
                    Ok(cfg) => {
                        s.config_error = None;
                        if cfg != s.config {
                            send_to_tray(&cfg);
                            s.lang = sys::lang(cfg.language);
                            s.config = cfg;
                            show_language(&ui, &s);
                            show_global(&ui, &s);
                            sync_preview_timer(&preview_timer, s.config.effect.is_animated(), &state, &models);
                            dirty = true;
                        }
                    }
                    Err(e) => {
                        log!("config.toml: {e}");
                        s.config_error = Some(e);
                    }
                }
            }
            if dirty {
                models.sync(&s);
                draw_preview(&models, &s);
            }
            show_status(&ui, &s);
        });
    }

    let res = ui.run();
    drop((preview_timer, watch_timer));
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log!("settings window: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Switches the window's texts (Slint translations, then the texts Rust
/// builds) to the current language.
fn show_language(ui: &SettingsWindow, s: &State) {
    if let Err(e) = slint::select_bundled_translation(s.lang.code()) {
        log!("translation {}: {e}", s.lang.code());
    }
    ui.set_language(s.config.language.index() as i32);
    ui.set_effect_label(effect_label(&s.config.effect, s.lang).into());
}

fn show_global(ui: &SettingsWindow, s: &State) {
    let cfg = &s.config;
    let (kind, color, period_ms) = match &cfg.effect {
        Effect::Static { color } => (0, *color, None),
        Effect::Breathing { color, period_ms } => (1, *color, Some(*period_ms)),
        Effect::Spectrum { period_ms } => (2, Rgb::WHITE, Some(*period_ms)),
        Effect::Wave { period_ms, .. } => (3, Rgb::WHITE, Some(*period_ms)),
        Effect::Off => (4, Rgb::WHITE, None),
    };
    ui.set_effect(kind);
    if kind <= 1 {
        let (h, s) = hue_sat(color);
        ui.set_main_color(to_color(color));
        ui.set_hue(h);
        ui.set_sat(s);
    }
    if let Some(p) = period_ms {
        ui.set_speed(speed_of(p));
    }
    ui.set_brightness(f32::from(cfg.brightness));
    ui.set_effect_label(effect_label(&cfg.effect, s.lang).into());
}

fn zone_row(name: &str, leds: usize, mode: &ZoneMode, lang: Lang) -> ZoneRow {
    let (mode, color) = match mode {
        ZoneMode::Global => (0, Rgb::WHITE),
        ZoneMode::Off => (1, Rgb::BLACK),
        ZoneMode::Custom(Effect::Static { color }) => (2, *color),
        ZoneMode::Custom(e) => (3, e.color().unwrap_or(Rgb::WHITE)),
    };
    let (hue, sat) = hue_sat(color);
    let name = i18n::zone_label(lang, name).as_ref().into();
    ZoneRow { name, leds: leds as i32, mode, color: to_color(color), hue, sat }
}

impl Models {
    /// Mirrors inventory + config into the UI models, in place when possible.
    fn sync(&self, s: &State) {
        let shape: Vec<(String, usize)> = s.inventory.devices.iter().map(|d| (d.id.clone(), d.zones.len())).collect();
        let rebuild = *self.shape.borrow() != shape;
        if rebuild {
            *self.zones.borrow_mut() = s.inventory.devices.iter().map(|_| Rc::new(VecModel::default())).collect();
        }
        let zones = self.zones.borrow();
        let mut rows = Vec::with_capacity(s.inventory.devices.len());
        for (i, d) in s.inventory.devices.iter().enumerate() {
            let settings = s.config.devices.get(&d.id).cloned().unwrap_or_default();
            let model = &zones[i];
            for (j, z) in d.zones.iter().enumerate() {
                let row = zone_row(&z.name, z.leds, settings.zone(&z.name), s.lang);
                if model.row_data(j).as_ref() != Some(&row) {
                    if j < model.row_count() {
                        model.set_row_data(j, row);
                    } else {
                        model.push(row);
                    }
                }
            }
            rows.push(DeviceRow {
                name: d.name.as_str().into(),
                enabled: settings.enabled,
                zones: model.clone().into(),
            });
        }
        if rebuild {
            self.devices.set_vec(rows);
            *self.shape.borrow_mut() = shape;
        } else {
            for (i, row) in rows.into_iter().enumerate() {
                let current = self.devices.row_data(i);
                if current.as_ref().is_none_or(|c| c.name != row.name || c.enabled != row.enabled) {
                    self.devices.set_row_data(i, row);
                }
            }
        }
    }
}

fn show_status(ui: &SettingsWindow, s: &State) {
    let running = tray::find_tray().is_some();
    let n = s.inventory.devices.len();
    let l = s.lang;
    let text = if s.config_error.is_some() {
        l.tr("config.toml is invalid", "config.toml est invalide").to_owned()
    } else if !running {
        l.tr("Glint is not running", "Glint n'est pas lancé").to_owned()
    } else if n == 1 {
        l.tr("1 device connected", "1 appareil connecté").to_owned()
    } else {
        format!("{n} {}", l.tr("devices connected", "appareils connectés"))
    };
    ui.set_service_running(running && s.config_error.is_none());
    ui.set_status(SharedString::from(text));
}

fn draw_preview(models: &Models, s: &State) {
    let mut out = [Rgb::BLACK; PREVIEW_LEDS];
    let t = s.start.elapsed().as_millis() as u64;
    s.config.effect.render(t, &models.preview_leds, &mut out);
    let level = s.config.brightness_level();
    for (i, c) in out.iter().enumerate() {
        models.preview.set_row_data(i, to_color(c.scale(level)));
    }
}

/// Runs the 30 Hz preview timer only while `animated`.
fn sync_preview_timer(timer: &Timer, animated: bool, state: &Rc<RefCell<State>>, models: &Rc<Models>) {
    match (animated, timer.running()) {
        (true, false) => {
            let (state, models) = (state.clone(), models.clone());
            timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
                draw_preview(&models, &state.borrow());
            });
        }
        (false, true) => timer.stop(),
        _ => {}
    }
}

/// Saves through the tray when it runs (live), or directly to disk otherwise.
fn commit(s: &mut State) {
    s.last_edit = Instant::now();
    if !send_to_tray(&s.config) {
        if s.config_error.is_some() {
            // The file on disk is broken: keep it for the user to repair.
            log!("not saving: config.toml is invalid and left untouched");
        } else if let Err(e) = s.config.save(&Config::path()) {
            log!("cannot save the config: {e}");
        }
    }
}

fn wire_callbacks(ui: &SettingsWindow, state: &Rc<RefCell<State>>, models: &Rc<Models>, timer: &Rc<Timer>) {
    {
        let (ui_weak, state, models, timer) = (ui.as_weak(), state.clone(), models.clone(), timer.clone());
        ui.on_global_changed(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            let color = from_color(ui.get_main_color());
            let p = period(ui.get_speed());
            s.config.effect = match ui.get_effect() {
                0 => Effect::Static { color },
                1 => Effect::Breathing { color, period_ms: p },
                2 => Effect::Spectrum { period_ms: p },
                3 => {
                    let scale = match s.config.effect {
                        Effect::Wave { scale, .. } => scale,
                        _ => 1.0,
                    };
                    Effect::Wave { period_ms: p, scale }
                }
                _ => Effect::Off,
            };
            s.config.brightness = ui.get_brightness().round().clamp(0.0, 100.0) as u8;
            // Keep the picker's marker on the chosen color (swatch clicks).
            let (h, sat) = hue_sat(color);
            ui.set_hue(h);
            ui.set_sat(sat);
            ui.set_effect_label(effect_label(&s.config.effect, s.lang).into());
            commit(&mut s);
            sync_preview_timer(&timer, s.config.effect.is_animated(), &state, &models);
            draw_preview(&models, &s);
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_autostart_toggled(move |on| {
            if let Err(e) = sys::set_autostart(on) {
                log!("autostart: {e}");
            }
            // Show what the registry now says, not what was asked.
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_autostart(sys::autostart_enabled());
            }
        });
    }
    {
        let (ui_weak, state, models) = (ui.as_weak(), state.clone(), models.clone());
        ui.on_language_chosen(move |i| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            s.config.language = Language::from_index(i.max(0) as usize);
            s.lang = sys::lang(s.config.language);
            commit(&mut s);
            show_language(&ui, &s);
            models.sync(&s);
            show_status(&ui, &s);
        });
    }

    ui.on_open_config(|| sys::open_file(&Config::path()));
    ui.on_open_log(|| sys::open_file(&Config::dir().join("glint.log")));

    // Per-device edits share one pattern: mutate, push, mirror into the models.
    let edit = {
        let (state, models) = (state.clone(), models.clone());
        Rc::new(move |device: i32, f: &dyn Fn(&mut glint_core::DeviceScene, &[ipc::ZoneInfo])| {
            let mut s = state.borrow_mut();
            let Some(info) = s.inventory.devices.get(device as usize).cloned() else { return };
            f(s.config.device_mut(&info.id), &info.zones);
            commit(&mut s);
            models.sync(&s);
        })
    };

    {
        let edit = edit.clone();
        ui.on_device_enabled(move |d, on| edit(d, &|dev, _| dev.enabled = on));
    }
    {
        let edit = edit.clone();
        ui.on_zone_mode(move |d, z, mode| {
            edit(d, &|dev, zones| {
                let Some(zone) = zones.get(z as usize) else { return };
                let next = match mode {
                    0 => ZoneMode::Global,
                    1 => ZoneMode::Off,
                    2 => {
                        let color = match dev.zone(&zone.name) {
                            ZoneMode::Custom(e) => e.color().unwrap_or(Rgb::WHITE),
                            _ => Rgb::WHITE,
                        };
                        ZoneMode::Custom(Effect::Static { color })
                    }
                    _ => return, // "custom effect": keep what the file says
                };
                dev.set_zone(&zone.name, next);
            });
        });
    }
    {
        let edit = edit.clone();
        ui.on_zone_color(move |d, z, color| {
            let color = from_color(color);
            edit(d, &|dev, zones| {
                if let Some(zone) = zones.get(z as usize) {
                    dev.set_zone(&zone.name, ZoneMode::Custom(Effect::Static { color }));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_sat_matches_hsv() {
        for &(h, s) in &[(0.0, 1.0), (0.5, 0.5), (0.75, 0.25), (0.2, 0.0)] {
            let (h2, s2) = hue_sat(Rgb::from_hsv(h, s, 1.0));
            assert!((s2 - s).abs() < 0.01, "sat {s} → {s2}");
            if s > 0.0 {
                assert!((h2 - h).abs() < 0.01, "hue {h} → {h2}");
            }
        }
    }

    #[test]
    fn speed_round_trips() {
        for speed in [0.0, 25.0, 50.0, 100.0] {
            assert!((speed_of(period(speed)) - speed).abs() < 0.5);
        }
    }
}
