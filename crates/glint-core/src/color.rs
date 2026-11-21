use std::fmt;
use std::str::FromStr;

/// An 8-bit-per-channel RGB color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    #[inline]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Builds a color from a `0xRRGGBB` integer.
    #[inline]
    pub const fn from_u32(v: u32) -> Self {
        Self::new((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Returns the color as a `0xRRGGBB` integer.
    #[inline]
    pub const fn to_u32(self) -> u32 {
        (self.r as u32) << 16 | (self.g as u32) << 8 | self.b as u32
    }

    /// Scales every channel by `level / 255` (integer math, rounded).
    #[inline]
    pub fn scale(self, level: u8) -> Self {
        if level == 255 {
            return self;
        }
        self.scale_channels(level, level, level)
    }

    /// Scales each channel by its own `gain / 255`.
    #[inline]
    pub fn scale_channels(self, r: u8, g: u8, b: u8) -> Self {
        #[inline]
        fn s(c: u8, l: u8) -> u8 {
            ((c as u16 * l as u16 + 127) / 255) as u8
        }
        Self::new(s(self.r, r), s(self.g, g), s(self.b, b))
    }

    /// Scales every channel by `f` in `[0, 1]`.
    #[inline]
    pub fn scale_f(self, f: f32) -> Self {
        self.scale(unit_to_u8(f))
    }

    /// HSV → RGB. `h`, `s` and `v` are in `[0, 1]`; `h` wraps around.
    pub fn from_hsv(h: f32, s: f32, v: f32) -> Self {
        let h = h.rem_euclid(1.0) * 6.0;
        let sector = h.floor();
        let f = h - sector;
        let p = v * (1.0 - s);
        let q = v * (1.0 - s * f);
        let t = v * (1.0 - s * (1.0 - f));
        let (r, g, b) = match sector as u32 % 6 {
            0 => (v, t, p),
            1 => (q, v, p),
            2 => (p, v, t),
            3 => (p, q, v),
            4 => (t, p, v),
            _ => (v, p, q),
        };
        Self::new(unit_to_u8(r), unit_to_u8(g), unit_to_u8(b))
    }

    /// Parses `#RRGGBB` or `RRGGBB`.
    pub fn parse_hex(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix('#').unwrap_or(s);
        if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(s, 16).ok().map(Self::from_u32)
    }
}

#[inline]
fn unit_to_u8(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl FromStr for Rgb {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_hex(s).ok_or_else(|| format!("invalid color `{s}` (expected #RRGGBB)"))
    }
}

#[cfg(feature = "serde")]
mod serde_impl {
    use super::Rgb;
    use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

    impl Serialize for Rgb {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_str(self)
        }
    }

    impl<'de> Deserialize<'de> for Rgb {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let s = String::deserialize(d)?;
            s.parse().map_err(de::Error::custom)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let c = Rgb::parse_hex("#12aBef").unwrap();
        assert_eq!(c, Rgb::new(0x12, 0xAB, 0xEF));
        assert_eq!(c.to_string(), "#12ABEF");
        assert_eq!(Rgb::parse_hex("12ABEF"), Some(c));
        assert_eq!(Rgb::parse_hex("#12ABE"), None);
        assert_eq!(Rgb::parse_hex("#12ABEG"), None);
        assert_eq!(Rgb::parse_hex("+12ABE"), None);
    }

    #[test]
    fn scale_is_exact_at_bounds() {
        let c = Rgb::new(200, 100, 1);
        assert_eq!(c.scale(255), c);
        assert_eq!(c.scale(0), Rgb::BLACK);
        assert_eq!(Rgb::WHITE.scale(128), Rgb::new(128, 128, 128));
    }

    #[test]
    fn hsv_primaries() {
        assert_eq!(Rgb::from_hsv(0.0, 1.0, 1.0), Rgb::new(255, 0, 0));
        assert_eq!(Rgb::from_hsv(1.0 / 3.0, 1.0, 1.0), Rgb::new(0, 255, 0));
        assert_eq!(Rgb::from_hsv(2.0 / 3.0, 1.0, 1.0), Rgb::new(0, 0, 255));
        assert_eq!(Rgb::from_hsv(1.0, 1.0, 1.0), Rgb::new(255, 0, 0));
        assert_eq!(Rgb::from_hsv(-1e-9, 1.0, 1.0), Rgb::new(255, 0, 0));
        assert_eq!(Rgb::from_hsv(0.3, 0.0, 1.0), Rgb::WHITE);
    }
}
