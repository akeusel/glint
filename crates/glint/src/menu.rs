//! The tray's quick menu: command ids, the color presets, and the native menu.

use glint_core::i18n::Lang;
use glint_core::{Effect, Rgb};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, SetMenuDefaultItem, HMENU, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING,
};

use crate::sys;

pub mod id {
    pub const SETTINGS: u32 = 1;
    pub const LIGHTING: u32 = 2;
    pub const SOLID: u32 = 3;
    pub const BREATHING: u32 = 4;
    pub const SPECTRUM: u32 = 5;
    pub const WAVE: u32 = 6;
    pub const QUIT: u32 = 7;
    /// `COLOR + i`: preset `i`.
    pub const COLOR: u32 = 100;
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

/// Builds the quick menu: everything else lives in the settings window. The
/// caller owns the returned menu (`DestroyMenu`).
pub fn build(e: &Effect, l: Lang) -> HMENU {
    // SAFETY: every handle comes from CreatePopupMenu; submenus are owned
    // by their parent and destroyed with it.
    unsafe {
        let menu = CreatePopupMenu();
        append(menu, MF_STRING, id::SETTINGS as usize, l.tr("Open Glint…", "Ouvrir Glint…"));
        SetMenuDefaultItem(menu, id::SETTINGS, 0);
        append(menu, MF_SEPARATOR, 0, "");

        let on = *e != Effect::Off;
        append(menu, MF_STRING | checked(on), id::LIGHTING as usize, l.tr("Lighting", "Éclairage"));

        let effects = CreatePopupMenu();
        let items = [
            (matches!(e, Effect::Static { .. }), id::SOLID, l.tr("Solid color", "Couleur fixe")),
            (matches!(e, Effect::Breathing { .. }), id::BREATHING, l.tr("Breathing", "Respiration")),
            (matches!(e, Effect::Spectrum { .. }), id::SPECTRUM, l.tr("Spectrum", "Spectre")),
            (matches!(e, Effect::Wave { .. }), id::WAVE, l.tr("Rainbow wave", "Vague arc-en-ciel")),
        ];
        for (current, cmd, text) in items {
            append(effects, MF_STRING | checked(current), cmd as usize, text);
        }
        append(menu, MF_POPUP, effects as usize, l.tr("Effect", "Effet"));

        let colors = CreatePopupMenu();
        for (i, p) in PRESETS.iter().enumerate() {
            let current = on && e.color() == Some(p.color());
            append(colors, MF_STRING | checked(current), (id::COLOR + i as u32) as usize, p.name(l));
        }
        append(colors, MF_SEPARATOR, 0, "");
        append(colors, MF_STRING, id::SETTINGS as usize, l.tr("More colors…", "Plus de couleurs…"));
        append(menu, MF_POPUP, colors as usize, l.tr("Color", "Couleur"));

        append(menu, MF_SEPARATOR, 0, "");
        append(menu, MF_STRING, id::QUIT as usize, l.tr("Quit", "Quitter"));
        menu
    }
}
