use std::f32::consts::TAU;

use crate::{Led, Rgb};

/// A lighting effect. Rendering is pure: same inputs, same output, no allocation.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "type", rename_all = "snake_case"))]
pub enum Effect {
    /// All LEDs off.
    Off,
    /// One fixed color.
    Static { color: Rgb },
    /// Smooth fade in/out of one color.
    Breathing {
        color: Rgb,
        #[cfg_attr(feature = "serde", serde(default = "defaults::breathing_period"))]
        period_ms: u32,
    },
    /// Every LED cycles through the hue wheel together.
    Spectrum {
        #[cfg_attr(feature = "serde", serde(default = "defaults::spectrum_period"))]
        period_ms: u32,
    },
    /// A rainbow scrolling horizontally across each device.
    Wave {
        #[cfg_attr(feature = "serde", serde(default = "defaults::wave_period"))]
        period_ms: u32,
        /// Number of full rainbows visible across a device.
        #[cfg_attr(feature = "serde", serde(default = "defaults::wave_scale"))]
        scale: f32,
    },
}

#[cfg_attr(not(feature = "serde"), allow(dead_code))]
mod defaults {
    pub fn breathing_period() -> u32 {
        4000
    }
    pub fn spectrum_period() -> u32 {
        10_000
    }
    pub fn wave_period() -> u32 {
        4000
    }
    pub fn wave_scale() -> f32 {
        1.0
    }
}

impl Effect {
    pub const fn breathing(color: Rgb) -> Self {
        Self::Breathing { color, period_ms: 4000 }
    }

    pub const fn spectrum() -> Self {
        Self::Spectrum { period_ms: 10_000 }
    }

    pub const fn wave() -> Self {
        Self::Wave { period_ms: 4000, scale: 1.0 }
    }

    /// Brings every parameter into a sane range (settings may be hand-edited).
    pub fn sanitized(self) -> Self {
        const PERIOD_MS: std::ops::RangeInclusive<u32> = 100..=600_000;
        let period = |p: u32| p.clamp(*PERIOD_MS.start(), *PERIOD_MS.end());
        match self {
            Self::Breathing { color, period_ms } => Self::Breathing { color, period_ms: period(period_ms) },
            Self::Spectrum { period_ms } => Self::Spectrum { period_ms: period(period_ms) },
            Self::Wave { period_ms, scale } => Self::Wave {
                period_ms: period(period_ms),
                scale: if scale.is_finite() { scale.clamp(0.1, 16.0) } else { 1.0 },
            },
            e => e,
        }
    }

    /// Whether the output changes over time. Static effects are rendered once,
    /// then the engine sleeps until something changes.
    pub fn is_animated(&self) -> bool {
        matches!(self, Self::Breathing { .. } | Self::Spectrum { .. } | Self::Wave { .. })
    }

    /// The effect's base color, if it has one.
    pub fn color(&self) -> Option<Rgb> {
        match *self {
            Self::Static { color } | Self::Breathing { color, .. } => Some(color),
            _ => None,
        }
    }

    /// Renders the effect at time `t_ms` into `out` (one entry per LED in `leds`).
    pub fn render(&self, t_ms: u64, leds: &[Led], out: &mut [Rgb]) {
        debug_assert_eq!(leds.len(), out.len());
        match *self {
            Self::Off => out.fill(Rgb::BLACK),
            Self::Static { color } => out.fill(color),
            Self::Breathing { color, period_ms } => {
                // Raised cosine, squared to look linear to the eye.
                let k = 0.5 - 0.5 * (TAU * phase(t_ms, period_ms)).cos();
                out.fill(color.scale_f(k * k));
            }
            Self::Spectrum { period_ms } => out.fill(Rgb::from_hsv(phase(t_ms, period_ms), 1.0, 1.0)),
            Self::Wave { period_ms, scale } => {
                let p = phase(t_ms, period_ms);
                for (o, led) in out.iter_mut().zip(leds) {
                    *o = Rgb::from_hsv(led.x * scale - p, 1.0, 1.0);
                }
            }
        }
    }
}

/// Position inside the current period, in `[0, 1)`. Integer math keeps it exact
/// no matter how long the app has been running.
#[inline]
fn phase(t_ms: u64, period_ms: u32) -> f32 {
    let period = u64::from(period_ms.max(1));
    (t_ms % period) as f32 / period as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leds(n: usize) -> Vec<Led> {
        crate::Zone::linear("t", n).leds
    }

    #[test]
    fn static_and_off() {
        let l = leds(4);
        let mut out = [Rgb::WHITE; 4];
        Effect::Off.render(123, &l, &mut out);
        assert!(out.iter().all(|&c| c == Rgb::BLACK));
        let red = Rgb::new(255, 0, 0);
        Effect::Static { color: red }.render(0, &l, &mut out);
        assert!(out.iter().all(|&c| c == red));
        assert!(!Effect::Static { color: red }.is_animated());
    }

    #[test]
    fn breathing_goes_dark_and_bright() {
        let l = leds(1);
        let mut out = [Rgb::BLACK; 1];
        let e = Effect::breathing(Rgb::WHITE);
        e.render(0, &l, &mut out);
        assert_eq!(out[0], Rgb::BLACK);
        e.render(2000, &l, &mut out);
        assert_eq!(out[0], Rgb::WHITE);
        e.render(4000, &l, &mut out);
        assert_eq!(out[0], Rgb::BLACK);
    }

    #[test]
    fn phase_is_exact_after_long_uptime() {
        let a = phase(1_000, 4000);
        let b = phase(1_000 + 4000 * 10_000_000_000, 4000);
        assert_eq!(a, b);
        assert_eq!(phase(5, 0), 0.0, "zero period must not divide by zero");
    }

    #[test]
    fn sanitizes_parameters() {
        assert_eq!(Effect::Spectrum { period_ms: 0 }.sanitized(), Effect::Spectrum { period_ms: 100 });
        assert_eq!(
            Effect::Wave { period_ms: u32::MAX, scale: f32::NAN }.sanitized(),
            Effect::Wave { period_ms: 600_000, scale: 1.0 }
        );
        assert_eq!(Effect::wave().sanitized(), Effect::wave());
    }

    #[test]
    fn wave_varies_along_x() {
        let l = leds(3);
        let mut out = [Rgb::BLACK; 3];
        Effect::wave().render(0, &l, &mut out);
        assert_ne!(out[0], out[1]);
        assert_eq!(out[0], out[2], "scale 1 → both ends share the same hue");
    }
}
