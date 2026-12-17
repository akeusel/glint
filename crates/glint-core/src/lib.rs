//! Hardware-agnostic building blocks shared by every Glint crate.
//!
//! * [`Rgb`] – an 8-bit color.
//! * [`Zone`] / [`Led`] – how a device's LEDs are laid out.
//! * [`Device`] – the trait every hardware driver implements.
//! * [`Effect`] – pure, allocation-free renderers that fill a color buffer.
//! * [`Scene`] – global effect + per-device/per-zone overrides + white balance.
//! * [`FrameCache`] – change tracking so drivers only send what changed.
//! * [`app`] – shared application logic; [`i18n`] – UI strings; [`ram_proto`] – the
//!   wire protocol between the app and the RAM service.
//!
//! This crate contains no I/O and no `unsafe`.

#![forbid(unsafe_code)]

pub mod app;
pub mod color;
pub mod device;
pub mod effect;
pub mod error;
pub mod i18n;
pub mod layout;
pub mod ram_proto;
pub mod scene;

pub use color::Rgb;
pub use device::{Device, FrameCache};
pub use effect::Effect;
pub use error::{Error, Result};
pub use layout::{Led, Zone};
pub use scene::{DeviceScene, Scene, ZoneMode};
