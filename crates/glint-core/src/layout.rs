/// Position of one LED, normalised to `[0, 1]` inside its device's bounding box.
///
/// Spatial effects (waves…) only look at these coordinates, so a driver
/// describes geometry once and every effect works on it for free.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Led {
    pub x: f32,
    pub y: f32,
}

impl Led {
    pub const CENTER: Led = Led { x: 0.5, y: 0.5 };

    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// A named group of LEDs (an ARGB header, a mouse logo, a keyboard…).
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    pub leds: Vec<Led>,
}

impl Zone {
    pub fn new(name: impl Into<String>, leds: Vec<Led>) -> Self {
        Self { name: name.into(), leds }
    }

    /// `count` LEDs spread evenly on a horizontal line.
    pub fn linear(name: impl Into<String>, count: usize) -> Self {
        let span = count.saturating_sub(1).max(1) as f32;
        let leds = (0..count).map(|i| Led::new(if count > 1 { i as f32 / span } else { 0.5 }, 0.5)).collect();
        Self::new(name, leds)
    }

    /// A zone made of a single LED at `pos`.
    pub fn single(name: impl Into<String>, pos: Led) -> Self {
        Self::new(name, vec![pos])
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.leds.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.leds.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_spans_unit_interval() {
        let z = Zone::linear("a", 5);
        assert_eq!(z.leds.first().unwrap().x, 0.0);
        assert_eq!(z.leds.last().unwrap().x, 1.0);
        assert_eq!(Zone::linear("b", 1).leds, vec![Led::new(0.5, 0.5)]);
        assert!(Zone::linear("c", 0).is_empty());
    }
}
