//! The render engine: one background thread that owns every device.
//!
//! * Static scenes are rendered once, then the thread blocks on its channel:
//!   0 % CPU, 0 USB traffic.
//! * Animated scenes run at a fixed frame rate; drivers only send what changed.
//! * Hot-plug and resume-from-sleep re-open devices and repaint them.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use glint_core::{Device, Led, Rgb, Scene};
use glint_drivers::{DeviceKey, DriverConfig};

use crate::ipc::{DeviceInfo, ZoneInfo};

/// Windows sends hot-plug notifications in bursts: wait for things to settle.
const RESCAN_DEBOUNCE: Duration = Duration::from_millis(1500);
/// Retry period while a supported device is present but failed to open
/// (doubles on each consecutive failure, up to `RETRY_MAX`).
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(120);
/// Consecutive write failures before a device is considered gone.
const MAX_FAILURES: u32 = 3;

pub enum Command {
    SetScene(Scene),
    SetFps(u8),
    /// Re-open every device with new driver settings.
    Reconfigure(DriverConfig),
    /// Hot-plug event: check open devices, open new ones (debounced).
    Rescan,
    /// System going to sleep: stop touching USB.
    Suspend,
    /// System resumed: devices lost their state, re-open everything.
    Resume,
    /// Release devices to their firmware and stop. The sender is signalled when done.
    Shutdown(Sender<()>),
}

/// Called (on the engine thread) whenever the set of open devices changes.
pub type DevicesChanged = Box<dyn Fn(Vec<DeviceInfo>) + Send>;

pub struct EngineHandle {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn spawn(scene: Scene, fps: u8, drivers: DriverConfig, on_devices: DevicesChanged) -> Self {
        let (tx, rx) = mpsc::channel();
        let engine = Engine {
            rx,
            slots: Vec::new(),
            animated: scene.is_animated(),
            scene,
            frame: frame_duration(fps),
            drivers,
            on_devices,
            start: Instant::now(),
            suspended: false,
            dirty: true,
            rescan_at: None,
            refresh_pending: false,
            retry_delay: RETRY_AFTER_FAILURE,
            published: None,
        };
        let thread = thread::Builder::new()
            .name("glint-engine".into())
            .spawn(move || engine.run())
            .expect("failed to spawn the engine thread");
        Self { tx, thread: Some(thread) }
    }

    pub fn send(&self, cmd: Command) {
        // The engine only stops on Shutdown, so a send error cannot happen before.
        let _ = self.tx.send(cmd);
    }

    /// Releases every device and joins the thread (bounded wait).
    pub fn shutdown(mut self) {
        let (done_tx, done_rx) = mpsc::channel();
        self.send(Command::Shutdown(done_tx));
        if done_rx.recv_timeout(Duration::from_secs(3)).is_ok() {
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

fn frame_duration(fps: u8) -> Duration {
    Duration::from_secs(1) / u32::from(fps.max(1))
}

struct Slot {
    key: DeviceKey,
    id: String,
    dev: Box<dyn Device>,
    leds: Vec<Led>,
    buf: Vec<Rgb>,
    failures: u32,
}

struct Engine {
    rx: Receiver<Command>,
    slots: Vec<Slot>,
    scene: Scene,
    animated: bool,
    frame: Duration,
    drivers: DriverConfig,
    on_devices: DevicesChanged,
    start: Instant,
    suspended: bool,
    dirty: bool,
    rescan_at: Option<Instant>,
    /// A hot-plug happened: verify open devices before scanning.
    refresh_pending: bool,
    retry_delay: Duration,
    /// The device list last passed to `on_devices`.
    published: Option<Vec<DeviceInfo>>,
}

impl Engine {
    fn run(mut self) {
        self.scan();
        let mut next_frame = Instant::now();
        loop {
            match self.next_command(next_frame) {
                Wake::Command(Command::Shutdown(done)) => {
                    self.release_all();
                    let _ = done.send(());
                    return;
                }
                Wake::Command(cmd) => {
                    self.handle(cmd);
                    continue; // drain queued commands before drawing
                }
                Wake::Disconnected => return,
                Wake::Timer => {}
            }
            if self.suspended {
                continue;
            }
            let now = Instant::now();
            if self.rescan_at.is_some_and(|t| now >= t) {
                self.rescan_at = None;
                if std::mem::take(&mut self.refresh_pending) {
                    self.refresh();
                }
                self.scan();
            }
            if self.dirty || (self.animated && now >= next_frame) {
                self.dirty = false;
                self.render(false);
                next_frame += self.frame;
                if next_frame < now {
                    next_frame = now + self.frame; // fell behind: don't burst
                }
            }
        }
    }

    /// Blocks until a command arrives or the next scheduled job is due.
    fn next_command(&self, next_frame: Instant) -> Wake {
        let wake = if self.suspended {
            None
        } else if self.dirty {
            Some(Instant::now())
        } else {
            [self.animated.then_some(next_frame), self.rescan_at].into_iter().flatten().min()
        };
        match wake {
            None => self.rx.recv().map_or(Wake::Disconnected, Wake::Command),
            Some(at) => match self.rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(c) => Wake::Command(c),
                Err(RecvTimeoutError::Timeout) => Wake::Timer,
                Err(RecvTimeoutError::Disconnected) => Wake::Disconnected,
            },
        }
    }

    fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::SetScene(scene) => {
                self.animated = scene.is_animated();
                self.scene = scene;
                self.dirty = true;
            }
            Command::SetFps(fps) => self.frame = frame_duration(fps),
            Command::Reconfigure(cfg) => {
                if cfg != self.drivers {
                    self.drivers = cfg;
                    self.slots.clear();
                    self.scan();
                }
            }
            Command::Rescan => {
                self.refresh_pending = true;
                self.retry_delay = RETRY_AFTER_FAILURE;
                self.schedule_rescan(RESCAN_DEBOUNCE);
            }
            Command::Suspend => self.suspended = true,
            Command::Resume => {
                self.suspended = false;
                self.slots.clear(); // USB was reset: every handle is stale
                self.publish_devices();
                self.retry_delay = RETRY_AFTER_FAILURE;
                self.schedule_rescan(RESCAN_DEBOUNCE);
            }
            Command::Shutdown(_) => unreachable!("handled by the main loop"),
        }
    }

    fn schedule_rescan(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.rescan_at = Some(self.rescan_at.map_or(at, |t| t.max(at)));
    }

    /// Opens every supported device that is not already open.
    fn scan(&mut self) {
        let open: HashSet<DeviceKey> = self.slots.iter().map(|s| s.key).collect();
        let mut failed = false;
        let mut added = false;
        for (key, res) in glint_drivers::detect(&self.drivers, |k| open.contains(&k)) {
            match res {
                Ok(dev) => {
                    let leds: Vec<Led> = dev.zones().iter().flat_map(|z| z.leds.iter().copied()).collect();
                    let n = leds.len();
                    log!("device {key}: {} ({n} LED{})", dev.name(), if n == 1 { "" } else { "s" });
                    let buf = vec![Rgb::BLACK; leds.len()];
                    self.slots.push(Slot { key, id: key.to_string(), buf, leds, dev, failures: 0 });
                    added = true;
                }
                Err(e) => {
                    log!("device {key}: {e}");
                    failed = true;
                }
            }
        }
        if failed {
            if self.rescan_at.is_none() {
                self.rescan_at = Some(Instant::now() + self.retry_delay);
            }
            self.retry_delay = (self.retry_delay * 2).min(RETRY_MAX);
        } else {
            self.retry_delay = RETRY_AFTER_FAILURE;
        }
        if added {
            self.dirty = true;
        }
        self.publish_devices();
    }

    /// Repaints every open device from scratch and drops the ones that are gone
    /// (a replugged device has a new handle; the old one fails immediately).
    fn refresh(&mut self) {
        for s in &mut self.slots {
            s.dev.invalidate();
        }
        self.render(true);
    }

    /// Draws one frame. `strict`: drop a device on its first failure.
    fn render(&mut self, strict: bool) {
        let t = self.start.elapsed().as_millis() as u64;
        let mut lost = false;
        for s in &mut self.slots {
            self.scene.render(&s.id, s.dev.zones(), &s.leds, t, &mut s.buf);
            match s.dev.write(&s.buf) {
                Ok(()) => s.failures = 0,
                Err(e) => {
                    s.failures = if strict { MAX_FAILURES } else { s.failures + 1 };
                    log!("{}: write failed ({}/{MAX_FAILURES}): {e}", s.dev.name(), s.failures);
                    lost |= s.failures >= MAX_FAILURES;
                }
            }
        }
        if lost {
            self.slots.retain(|s| s.failures < MAX_FAILURES);
            if self.rescan_at.is_none() {
                self.rescan_at = Some(Instant::now() + RETRY_AFTER_FAILURE);
            }
            self.publish_devices();
        }
    }

    fn release_all(&mut self) {
        for s in &mut self.slots {
            if let Err(e) = s.dev.release() {
                log!("{}: release failed: {e}", s.dev.name());
            }
        }
        self.slots.clear();
    }

    /// Reports the open devices, only when the list differs from the last one
    /// reported (a scan that finds nothing new must not rewrite `devices.toml`).
    fn publish_devices(&mut self) {
        let list: Vec<DeviceInfo> = self
            .slots
            .iter()
            .map(|s| DeviceInfo {
                id: s.id.clone(),
                name: s.dev.name().to_owned(),
                zones: s.dev.zones().iter().map(|z| ZoneInfo { name: z.name.clone(), leds: z.len() }).collect(),
            })
            .collect();
        if self.published.as_ref() == Some(&list) {
            return;
        }
        self.published = Some(list.clone());
        (self.on_devices)(list);
    }
}

enum Wake {
    Command(Command),
    Timer,
    Disconnected,
}
