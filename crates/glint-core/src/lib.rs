//! Hardware-agnostic building blocks shared by every Glint crate.
//!
//! * [`Rgb`] – an 8-bit color.
//! * [`Zone`] / [`Led`] – how a device's LEDs are laid out.
//! * [`Device`] – the trait every hardware driver implements.
//! * [`Effect`] – pure, allocation-free renderers that fill a color buffer.
//! * [`FrameCache`] – change tracking so drivers only send what changed.
//!
//! This crate contains no I/O and no `unsafe`.

#![forbid(unsafe_code)]

pub mod color;
pub mod device;
pub mod effect;
pub mod error;
pub mod layout;

pub use color::Rgb;
pub use device::{Device, FrameCache};
pub use effect::Effect;
pub use error::{Error, Result};
pub use layout::{Led, Zone};
