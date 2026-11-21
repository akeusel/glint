//! Settings window (`glint settings`), a separate short-lived process.
//!
//! Keeping the UI out of the tray process means the toolkit, fonts and GPU
//! context are only loaded while the window is open: closing it gives all that
//! memory back, and the always-on part stays tiny.
//!
//! The window never touches the hardware. It edits a `Config` and sends it to
//! the tray (`ipc.rs`), which applies it immediately and saves it.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::ptr::null;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use glint_core::{Effect, Rgb, Zone, ZoneMode};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, SMTO_ABORTIFHUNG,
    SW_RESTORE,
};

use crate::config::Config;
use crate::ipc::{self, Inventory};
use crate::sys;
use crate::tray::{self, effect_label, PRESETS};

slint::include_modules!();

const WINDOW_TITLE: &str = "Glint";
/// Speed slider: 0 % ↔ this period, 100 % ↔ `FAST_MS` (logarithmic).
const SLOW_MS: f32 = 12_000.0;
const FAST_MS: f32 = 700.0;
const PREVIEW_LEDS: usize = 48;
const WHITE_PRESETS: [u32; 3] = [0xFFFFFF, 0xFFD9B8, 0xFFB98A];

struct State {
    config: Config,
    inventory: Inventory,
    config_stamp: Option<SystemTime>,
    inventory_stamp: Option<SystemTime>,
    start: Instant,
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

fn hue_of(c: Rgb) -> f32 {
    let (r, g, b) = (f32::from(c.r), f32::from(c.g), f32::from(c.b));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d == 0.0 {
        return 0.0;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h * 60.0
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
    let ok =
        unsafe { SendMessageTimeoutW(tray, 0x004A, 0, &cds as *const _ as LPARAM, SMTO_ABORTIFHUNG, 500, &mut result) };
    ok != 0 && result != 0
}

fn focus_existing() {
    let title = sys::wide(WINDOW_TITLE);
    // SAFETY: NUL-terminated title; harmless if the window vanished meanwhile.
    unsafe {
        let h = FindWindowW(null(), title.as_ptr());
        if !h.is_null() {
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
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

    let config = Config::load(&Config::path()).unwrap_or_default();
    let state = Rc::new(RefCell::new(State {
        config,
        inventory: Inventory::load(),
        config_stamp: stamp(&Config::path()),
        inventory_stamp: stamp(&Inventory::path()),
        start: Instant::now(),
    }));

    ui.set_version(env!("CARGO_PKG_VERSION").into());
    let presets: Vec<slint::Color> = PRESETS.iter().map(|p| to_color(Rgb::from_u32(p.1))).collect();
    ui.set_presets(ModelRc::new(VecModel::from(presets)));
    let devices_model = Rc::new(VecModel::<DeviceRow>::default());
    ui.set_devices(devices_model.clone().into());
    let preview_model = Rc::new(VecModel::from(vec![slint::Color::default(); PREVIEW_LEDS]));
    ui.set_preview(preview_model.clone().into());

    show_global(&ui, &state.borrow().config);
    show_devices(&devices_model, &state.borrow());
    show_status(&ui, &state.borrow());
    draw_preview(&preview_model, &state.borrow());

    wire_callbacks(&ui, &state, &devices_model, &preview_model);

    // Animate the preview (only work while the window is open).
    let preview_timer = Timer::default();
    {
        let (state, preview_model) = (state.clone(), preview_model.clone());
        preview_timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
            let s = state.borrow();
            if s.config.effect.is_animated() {
                draw_preview(&preview_model, &s);
            }
        });
    }

    // Follow changes made elsewhere (tray menu, hand edits, hot-plug).
    let watch_timer = Timer::default();
    {
        let (ui_weak, state, devices_model) = (ui.as_weak(), state.clone(), devices_model.clone());
        watch_timer.start(TimerMode::Repeated, Duration::from_millis(1000), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut s = state.borrow_mut();
            let (cfg_stamp, inv_stamp) = (stamp(&Config::path()), stamp(&Inventory::path()));
            let mut devices_dirty = false;
            if inv_stamp != s.inventory_stamp {
                s.inventory_stamp = inv_stamp;
                s.inventory = Inventory::load();
                devices_dirty = true;
            }
            if cfg_stamp != s.config_stamp {
                s.config_stamp = cfg_stamp;
                if let Ok(cfg) = Config::load(&Config::path()) {
                    if cfg != s.config {
                        s.config = cfg;
                        show_global(&ui, &s.config);
                        devices_dirty = true;
                    }
                }
            }
            if devices_dirty {
                show_devices(&devices_model, &s);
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

fn show_global(ui: &SettingsWindow, cfg: &Config) {
    let (kind, color, period_ms) = match &cfg.effect {
        Effect::Static { color } => (0, *color, None),
        Effect::Breathing { color, period_ms } => (1, *color, Some(*period_ms)),
        Effect::Spectrum { period_ms } => (2, Rgb::WHITE, Some(*period_ms)),
        Effect::Wave { period_ms, .. } => (3, Rgb::WHITE, Some(*period_ms)),
        Effect::Off => (4, Rgb::WHITE, None),
    };
    ui.set_effect(kind);
    ui.set_main_color(to_color(color));
    ui.set_hue(hue_of(color));
    if let Some(p) = period_ms {
        ui.set_speed(speed_of(p));
    }
    ui.set_brightness(f32::from(cfg.brightness));
    ui.set_effect_label(effect_label(&cfg.effect).into());
}

fn show_devices(model: &VecModel<DeviceRow>, s: &State) {
    let rows: Vec<DeviceRow> = s
        .inventory
        .devices
        .iter()
        .map(|d| {
            let settings = s.config.devices.get(&d.id).cloned().unwrap_or_default();
            let zones: Vec<ZoneRow> = d
                .zones
                .iter()
                .map(|z| {
                    let (mode, color) = match settings.zone(&z.name) {
                        ZoneMode::Global => (0, Rgb::WHITE),
                        ZoneMode::Off => (1, Rgb::BLACK),
                        ZoneMode::Custom(Effect::Static { color }) => (2, *color),
                        ZoneMode::Custom(e) => (3, e.color().unwrap_or(Rgb::WHITE)),
                    };
                    ZoneRow { name: z.name.as_str().into(), leds: z.leds as i32, mode, color: to_color(color) }
                })
                .collect();
            DeviceRow {
                name: d.name.as_str().into(),
                enabled: settings.enabled,
                white: to_color(settings.white_point),
                zones: ModelRc::new(VecModel::from(zones)),
            }
        })
        .collect();
    // Update in place when the device list is unchanged, so open pages don't flicker.
    if model.row_count() == rows.len() {
        for (i, row) in rows.into_iter().enumerate() {
            model.set_row_data(i, row);
        }
    } else {
        model.set_vec(rows);
    }
}

fn show_status(ui: &SettingsWindow, s: &State) {
    let n = s.inventory.devices.len();
    let text = if tray::find_tray().is_some() {
        format!("{n} périphérique(s) piloté(s). Les réglages sont appliqués en direct.")
    } else {
        "Le service Glint ne tourne pas : les réglages seront appliqués à son prochain lancement.".to_owned()
    };
    ui.set_status(SharedString::from(text));
}

fn draw_preview(model: &VecModel<slint::Color>, s: &State) {
    let zone = Zone::linear("preview", PREVIEW_LEDS);
    let mut out = [Rgb::BLACK; PREVIEW_LEDS];
    let t = s.start.elapsed().as_millis() as u64;
    s.config.effect.render(t, &zone.leds, &mut out);
    let level = s.config.brightness_level();
    for (i, c) in out.iter().enumerate() {
        model.set_row_data(i, to_color(c.scale(level)));
    }
}

/// Saves through the tray when it runs (live), or directly to disk otherwise.
fn commit(s: &mut State) {
    if !send_to_tray(&s.config) {
        if let Err(e) = s.config.save(&Config::path()) {
            log!("cannot save the config: {e}");
        }
    }
}

fn wire_callbacks(
    ui: &SettingsWindow,
    state: &Rc<RefCell<State>>,
    devices: &Rc<VecModel<DeviceRow>>,
    preview: &Rc<VecModel<slint::Color>>,
) {
    ui.on_hue_color(|h| to_color(Rgb::from_hsv(h / 360.0, 1.0, 1.0)));

    {
        let (ui_weak, state, preview) = (ui.as_weak(), state.clone(), preview.clone());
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
            ui.set_effect_label(effect_label(&s.config.effect).into());
            commit(&mut s);
            draw_preview(&preview, &s);
        });
    }

    {
        let (ui_weak, state, preview) = (ui.as_weak(), state.clone(), preview.clone());
        ui.on_pick_color(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let initial = from_color(ui.get_main_color());
            // SAFETY: plain query of the foreground window (our window here).
            let owner = unsafe { GetForegroundWindow() };
            if let Some(c) = sys::choose_color(owner, initial) {
                ui.set_main_color(to_color(c));
                ui.set_hue(hue_of(c));
                if ui.get_effect() > 1 {
                    ui.set_effect(0);
                }
                ui.invoke_global_changed();
            }
            draw_preview(&preview, &state.borrow());
        });
    }

    // Per-device edits share one pattern: mutate, push, redraw the rows.
    let edit = {
        let (state, devices) = (state.clone(), devices.clone());
        move |device: i32, f: &dyn Fn(&mut glint_core::DeviceScene, &[crate::ipc::ZoneInfo])| {
            let mut s = state.borrow_mut();
            let Some(info) = s.inventory.devices.get(device as usize).cloned() else { return };
            f(s.config.device_mut(&info.id), &info.zones);
            commit(&mut s);
            show_devices(&devices, &s);
        }
    };
    let edit = Rc::new(edit);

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
                        let color = dev.zone(&zone.name).clone();
                        let color = match color {
                            ZoneMode::Custom(e) => e.color().unwrap_or(Rgb::WHITE),
                            _ => Rgb::WHITE,
                        };
                        ZoneMode::Custom(Effect::Static { color })
                    }
                    _ => return, // "effet personnalisé": keep what the file says
                };
                dev.set_zone(&zone.name, next);
            });
        });
    }
    {
        let (edit, state) = (edit.clone(), state.clone());
        ui.on_zone_pick(move |d, z| {
            let current = {
                let s = state.borrow();
                s.inventory
                    .devices
                    .get(d as usize)
                    .and_then(|info| {
                        let zone = info.zones.get(z as usize)?;
                        match s.config.devices.get(&info.id)?.zone(&zone.name) {
                            ZoneMode::Custom(e) => e.color(),
                            _ => None,
                        }
                    })
                    .unwrap_or(Rgb::WHITE)
            };
            // SAFETY: plain query of the foreground window.
            let owner = unsafe { GetForegroundWindow() };
            if let Some(color) = sys::choose_color(owner, current) {
                edit(d, &|dev, zones| {
                    if let Some(zone) = zones.get(z as usize) {
                        dev.set_zone(&zone.name, ZoneMode::Custom(Effect::Static { color }));
                    }
                });
            }
        });
    }
    {
        let edit = edit.clone();
        ui.on_set_white(move |d, r, g, b| {
            let c = |v: f32| v.round().clamp(0.0, 255.0) as u8;
            let wp = Rgb::new(c(r), c(g), c(b));
            edit(d, &|dev, _| dev.white_point = wp);
        });
    }
    {
        let edit = edit.clone();
        ui.on_white_preset(move |d, p| {
            let wp = Rgb::from_u32(WHITE_PRESETS[(p as usize).min(WHITE_PRESETS.len() - 1)]);
            edit(d, &|dev, _| dev.white_point = wp);
        });
    }
    ui.on_open_config_file(|| sys::open_file(&Config::path()));
}
