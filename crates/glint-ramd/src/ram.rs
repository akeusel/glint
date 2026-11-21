//! The RAM session: which sticks exist and how requests reach them.
//!
//! Generic over the bus so the whole request path is tested against the mock.

use std::time::{Duration, Instant};

use glint_core::ram_proto::{Status, StickInfo, MAX_STICKS};
use glint_smbus::corsair::{self, Stick};
use glint_smbus::{Error, Result, Smbus};

/// Never drive a stick faster than this (the SMBus is shared with the BIOS and
/// with monitoring tools; a 12-LED frame is ~40 bytes at 100 kHz).
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(20);
/// Consecutive failures before a stick is dropped until the next detection.
const MAX_FAILURES: u32 = 3;
/// Resends of a frame the controller did not acknowledge.
const RETRIES: u32 = 2;
const RETRY_DELAY: Duration = Duration::from_millis(5);
/// Detection is cheap but not free: don't redo it more often than this.
const DETECT_COOLDOWN: Duration = Duration::from_secs(5);

/// Opens the bus and returns it with the number of Corsair DDR5 modules the
/// firmware reports (an upper bound for detection).
pub type Opener<B> = Box<dyn FnMut() -> Result<(B, usize)> + Send>;

struct Slot {
    stick: Stick,
    failures: u32,
    next_write: Instant,
}

pub struct Ram<B: Smbus> {
    open: Opener<B>,
    bus: Option<(B, usize)>,
    slots: Vec<Slot>,
    last_detect: Option<Instant>,
    revalidate: bool,
}

impl<B: Smbus> Ram<B> {
    pub fn new(open: Opener<B>) -> Self {
        Self { open, bus: None, slots: Vec::new(), last_detect: None, revalidate: false }
    }

    /// The usable sticks, detecting them again if needed.
    pub fn inventory(&mut self) -> std::result::Result<Vec<StickInfo>, Status> {
        let healthy = !self.slots.is_empty() && self.slots.iter().all(|s| s.failures < MAX_FAILURES);
        let cooling = self.last_detect.is_some_and(|t| t.elapsed() < DETECT_COOLDOWN);
        if !healthy && !cooling {
            if let Err(e) = self.detect() {
                log!("RAM unavailable: {e}");
            }
        }
        if self.slots.is_empty() {
            return Err(Status::Unavailable);
        }
        Ok(self.slots.iter().map(|s| StickInfo { pid: s.stick.pid, leds: s.stick.model.leds }).collect())
    }

    fn detect(&mut self) -> Result<()> {
        self.last_detect = Some(Instant::now());
        self.slots.clear();
        if self.bus.is_none() {
            self.bus = Some((self.open)()?);
        }
        let (bus, modules) = self.bus.as_mut().expect("opened above");
        let sticks = corsair::detect(bus, |addr, e| log!("RAM {addr:#04x} ignored: {e}"));
        // More controllers than Corsair modules means something else answers
        // like one: refuse everything rather than guess which is which.
        if sticks.len() > *modules || sticks.len() > MAX_STICKS {
            return Err(Error::Unsupported(format!(
                "{} RGB controllers for {modules} Corsair DDR5 modules",
                sticks.len()
            )));
        }
        for s in &sticks {
            log!(
                "RAM {:#04x}: {} (pid {:#06x}, firmware {}.{}.{}, protocol {})",
                s.address,
                s.model.name,
                s.pid,
                s.firmware.0,
                s.firmware.1,
                s.firmware.2,
                s.protocol
            );
        }
        let now = Instant::now();
        self.slots = sticks.into_iter().map(|stick| Slot { stick, failures: 0, next_write: now }).collect();
        Ok(())
    }

    pub fn set_colors(&mut self, index: u8, rgb: &[u8]) -> Status {
        let Some((bus, _)) = self.bus.as_mut() else { return Status::Unavailable };
        if std::mem::take(&mut self.revalidate) {
            // After sleep the sticks were power-cycled: make sure each address
            // still holds the same controller before writing to it.
            for s in &mut self.slots {
                if !corsair::identify(bus, s.stick.address) {
                    log!("RAM {:#04x} did not answer after resume", s.stick.address);
                    s.failures = MAX_FAILURES;
                }
            }
        }
        let Some(slot) = self.slots.get_mut(usize::from(index)) else { return Status::BadRequest };
        if slot.failures >= MAX_FAILURES {
            return Status::Unavailable;
        }
        if rgb.len() != usize::from(slot.stick.model.leds) * 3 {
            return Status::BadRequest;
        }
        let wait = slot.next_write.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        slot.next_write = Instant::now() + MIN_FRAME_INTERVAL;
        // The controller NACKs a frame now and then while it is busy (seen on
        // Dominator Titanium firmware 1.0.18): resend the whole frame shortly.
        let mut res = corsair::write_colors(bus, &slot.stick, rgb);
        for _ in 0..RETRIES {
            if !matches!(res, Err(Error::Io(_) | Error::NotFound)) {
                break;
            }
            std::thread::sleep(RETRY_DELAY);
            res = corsair::write_colors(bus, &slot.stick, rgb);
        }
        match res {
            Ok(()) => {
                slot.failures = 0;
                Status::Ok
            }
            Err(Error::Timeout) => Status::Busy,
            Err(e) => {
                slot.failures += 1;
                log!("RAM {:#04x}: write failed ({}/{MAX_FAILURES}): {e}", slot.stick.address, slot.failures);
                Status::Io
            }
        }
    }

    /// The system resumed from sleep.
    pub fn on_resume(&mut self) {
        self.revalidate = true;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use glint_smbus::mock::{MockBus, MockStick};

    use super::*;

    /// A bus shared with the test so it can inspect what reached the "hardware".
    #[derive(Clone)]
    struct Shared(Arc<Mutex<MockBus>>);

    impl Smbus for Shared {
        fn read_byte_data(&mut self, a: u8, c: u8) -> Result<u8> {
            self.0.lock().unwrap().read_byte_data(a, c)
        }
        fn write_byte_data(&mut self, a: u8, c: u8, v: u8) -> Result<()> {
            self.0.lock().unwrap().write_byte_data(a, c, v)
        }
        fn write_block_data(&mut self, a: u8, c: u8, d: &[u8]) -> Result<()> {
            self.0.lock().unwrap().write_block_data(a, c, d)
        }
    }

    fn ram(sticks: Vec<MockStick>, modules: usize) -> (Ram<Shared>, Shared) {
        let bus = Shared(Arc::new(Mutex::new(MockBus::new(sticks))));
        let b = bus.clone();
        (Ram::new(Box::new(move || Ok((b.clone(), modules)))), bus)
    }

    #[test]
    fn serves_detected_sticks() {
        let (mut ram, bus) = ram(vec![MockStick::titanium(0x19), MockStick::titanium(0x1B)], 2);
        let inv = ram.inventory().unwrap();
        assert_eq!(inv, vec![StickInfo { pid: 0x0800, leds: 12 }; 2]);
        assert_eq!(ram.set_colors(1, &[7; 36]), Status::Ok);
        assert_eq!(bus.0.lock().unwrap().sticks[1].block_1[1], 7);
        assert_eq!(ram.set_colors(2, &[7; 36]), Status::BadRequest, "no third stick");
        assert_eq!(ram.set_colors(0, &[7; 33]), Status::BadRequest, "wrong LED count");
        assert!(bus.0.lock().unwrap().policy_violations.is_empty());
    }

    #[test]
    fn refuses_more_controllers_than_modules() {
        let (mut ram, _) = ram(vec![MockStick::titanium(0x18), MockStick::titanium(0x19)], 1);
        assert_eq!(ram.inventory(), Err(Status::Unavailable));
        assert_eq!(ram.set_colors(0, &[0; 36]), Status::BadRequest);
    }

    #[test]
    fn drops_failing_stick_and_revalidates_after_resume() {
        let (mut ram, bus) = ram(vec![MockStick::titanium(0x19)], 1);
        ram.inventory().unwrap();
        bus.0.lock().unwrap().sticks[0].dead = true;
        for _ in 0..MAX_FAILURES {
            assert_eq!(ram.set_colors(0, &[1; 36]), Status::Io);
        }
        assert_eq!(ram.set_colors(0, &[1; 36]), Status::Unavailable);

        let (mut ram, bus) = self::ram(vec![MockStick::titanium(0x19)], 1);
        ram.inventory().unwrap();
        bus.0.lock().unwrap().sticks[0].dead = true;
        ram.on_resume();
        assert_eq!(ram.set_colors(0, &[1; 36]), Status::Unavailable, "gone after resume: no blind write");
    }
}
