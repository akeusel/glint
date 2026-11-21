//! Languages, shared by every Glint executable.
//!
//! Glint speaks English and French. The user picks one in the settings
//! (`language` in `config.toml`), or follows Windows' display language. Texts
//! live next to the code that shows them, as `lang.tr("English", "Français")`
//! pairs: both languages are always present, and the compiler checks it.
//!
//! Zone names double as keys in `config.toml`, so drivers name zones in
//! English and [`zone_label`] translates them for display only.

use std::borrow::Cow;

/// A language Glint can display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Fr,
}

impl Lang {
    /// Picks the text for this language.
    pub fn tr<T>(self, en: T, fr: T) -> T {
        match self {
            Lang::En => en,
            Lang::Fr => fr,
        }
    }

    /// BCP 47 code, as the settings window's translations use it.
    pub fn code(self) -> &'static str {
        self.tr("en", "fr")
    }

    /// From a Windows `LANGID` (`GetUserDefaultUILanguage`): French in any
    /// region gives French, everything else English.
    pub fn from_langid(langid: u16) -> Self {
        const LANG_FRENCH: u16 = 0x0C;
        if langid & 0x3FF == LANG_FRENCH {
            Lang::Fr
        } else {
            Lang::En
        }
    }
}

/// The user's choice, as stored in `config.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum Language {
    /// Windows' display language.
    #[default]
    System,
    #[cfg_attr(feature = "serde", serde(rename = "en"))]
    English,
    #[cfg_attr(feature = "serde", serde(rename = "fr"))]
    French,
}

impl Language {
    /// In the order the settings window lists them.
    pub const ALL: [Language; 3] = [Language::System, Language::English, Language::French];

    pub fn resolve(self, system: Lang) -> Lang {
        match self {
            Language::System => system,
            Language::English => Lang::En,
            Language::French => Lang::Fr,
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&l| l == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
    }

    /// Reads `language = "…"` from the top level of a `config.toml`, for
    /// programs that do not parse the whole file (`uninstall.exe`).
    pub fn from_config_text(text: &str) -> Self {
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                break; // past the top-level keys
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            if key.trim() == "language" {
                return match value.split('#').next().unwrap_or("").trim().trim_matches('"') {
                    "en" => Language::English,
                    "fr" => Language::French,
                    _ => Language::System,
                };
            }
        }
        Language::System
    }
}

/// Zone names drivers use (English) and their French display names. A
/// trailing space marks a prefix followed by a number ("DIMM 2").
const ZONE_NAMES: &[Pair] = &[
    ("Keyboard", "Clavier"),
    ("Main", "Principal"),
    ("Left", "Gauche"),
    ("Right", "Droite"),
    ("Combined", "Combiné"),
    ("I/O shield", "Cache I/O"),
    ("I/O shield (lower)", "Cache I/O (bas)"),
    ("Group ", "Groupe "),
    ("DIMM ", "Barrette "),
];

type Pair = (&'static str, &'static str);

/// Looks `name` up in `ZONE_NAMES`, `pick` choosing (source, target).
fn translate_zone(name: &str, pick: impl Fn(&'static Pair) -> Pair) -> Option<String> {
    ZONE_NAMES.iter().map(pick).find_map(|(src, dst)| match src.strip_suffix(' ') {
        Some(prefix) => {
            let n = name.strip_prefix(prefix)?.strip_prefix(' ')?;
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| format!("{dst}{n}"))
        }
        None => (name == src).then(|| dst.to_owned()),
    })
}

/// How a zone is shown to the user. `name` is the driver's (English) name.
pub fn zone_label(lang: Lang, name: &str) -> Cow<'_, str> {
    match lang {
        Lang::Fr => translate_zone(name, |&(en, fr)| (en, fr)).map_or(Cow::Borrowed(name), Cow::Owned),
        Lang::En => Cow::Borrowed(name),
    }
}

/// The current name of a zone saved under its pre-0.2 French name.
pub fn migrate_zone_name(name: &str) -> Option<String> {
    translate_zone(name, |&(en, fr)| (fr, en))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_labels() {
        assert_eq!(zone_label(Lang::Fr, "Keyboard"), "Clavier");
        assert_eq!(zone_label(Lang::Fr, "DIMM 12"), "Barrette 12");
        assert_eq!(zone_label(Lang::Fr, "I/O shield (lower)"), "Cache I/O (bas)");
        assert_eq!(zone_label(Lang::Fr, "ARGB 1 (D_LED1)"), "ARGB 1 (D_LED1)");
        assert_eq!(zone_label(Lang::Fr, "DIMM x"), "DIMM x");
        assert_eq!(zone_label(Lang::En, "Keyboard"), "Keyboard");
    }

    #[test]
    fn migrates_french_zone_names() {
        assert_eq!(migrate_zone_name("Clavier").as_deref(), Some("Keyboard"));
        assert_eq!(migrate_zone_name("Barrette 2").as_deref(), Some("DIMM 2"));
        assert_eq!(migrate_zone_name("Groupe 3").as_deref(), Some("Group 3"));
        assert_eq!(migrate_zone_name("Keyboard"), None);
        assert_eq!(migrate_zone_name("LED 1"), None);
    }

    #[test]
    fn reads_the_language_line() {
        assert_eq!(Language::from_config_text("brightness = 50\nlanguage = \"fr\"\n"), Language::French);
        assert_eq!(Language::from_config_text("language = \"en\" # comment"), Language::English);
        assert_eq!(Language::from_config_text("[x]\nlanguage = \"fr\"\n"), Language::System);
        assert_eq!(Language::from_config_text(""), Language::System);
    }

    #[test]
    fn langid() {
        assert_eq!(Lang::from_langid(0x040C), Lang::Fr); // fr-FR
        assert_eq!(Lang::from_langid(0x0C0C), Lang::Fr); // fr-CA
        assert_eq!(Lang::from_langid(0x0409), Lang::En);
        assert_eq!(Language::from_index(Language::French.index()), Language::French);
    }
}
