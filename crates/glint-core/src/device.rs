use std::ops::Range;

use crate::{Result, Rgb, Zone};

/// A piece of RGB hardware.
///
/// Contract:
/// * [`Device::write`] receives exactly [`Device::led_count`] colors, zone by zone,
///   in the order of [`Device::zones`].
/// * Implementations **must** skip unchanged data (see [`FrameCache`]) so that a
///   static scene costs zero USB traffic.
/// * After an error, the next `write` must resend everything.
pub trait Device: Send {
    /// Human-readable name, e.g. "Gigabyte RGB Fusion 2".
    fn name(&self) -> &str;

    /// LED layout, stable for the lifetime of the device.
    fn zones(&self) -> &[Zone];

    fn led_count(&self) -> usize {
        self.zones().iter().map(Zone::len).sum()
    }

    /// Pushes one frame to the hardware.
    fn write(&mut self, colors: &[Rgb]) -> Result<()>;

    /// Forgets what the hardware is showing: the next `write` resends everything.
    fn invalidate(&mut self);

    /// Hands lighting control back to the device firmware.
    fn release(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Remembers the last frame sent to a device to compute minimal updates.
#[derive(Debug, Default)]
pub struct FrameCache {
    last: Vec<Rgb>,
    valid: bool,
}

impl FrameCache {
    pub fn new(len: usize) -> Self {
        Self { last: vec![Rgb::BLACK; len], valid: false }
    }

    /// Whether `frame[range]` differs from what the hardware shows.
    #[inline]
    pub fn changed(&self, frame: &[Rgb], range: Range<usize>) -> bool {
        !self.valid || self.last[range.clone()] != frame[range]
    }

    /// Whether `colors` differs from the cached LEDs `start..start + colors.len()`.
    #[inline]
    pub fn changed_at(&self, start: usize, colors: &[Rgb]) -> bool {
        !self.valid || self.last[start..start + colors.len()] != *colors
    }

    /// Whether anything at all differs.
    #[inline]
    pub fn any_changed(&self, frame: &[Rgb]) -> bool {
        !self.valid || self.last != frame
    }

    /// Records `frame` as successfully displayed.
    pub fn commit(&mut self, frame: &[Rgb]) {
        self.last.clear();
        self.last.extend_from_slice(frame);
        self.valid = true;
    }

    pub fn invalidate(&mut self) {
        self.valid = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_tracks_changes() {
        let mut c = FrameCache::new(3);
        let a = [Rgb::WHITE; 3];
        assert!(c.any_changed(&a), "fresh cache must report changes");
        c.commit(&a);
        assert!(!c.any_changed(&a));
        let mut b = a;
        b[2] = Rgb::BLACK;
        assert!(!c.changed(&b, 0..2));
        assert!(c.changed(&b, 2..3));
        c.invalidate();
        assert!(c.changed(&a, 0..1));
    }
}
