//! SMBus access for DDR5 RAM lighting: the only code in Glint that runs with
//! administrator rights.
//!
//! The SMBus also carries the RAM's SPD EEPROM (timings) and its PMIC (voltage
//! regulator). A wrong write there can stop a PC from booting, so every
//! transaction goes through [`policy::check`] inside the backend itself: no
//! caller, buggy or not, can reach an address or a register outside a short
//! allowlist.
//!
//! * [`Smbus`] – the three SMBus transactions the RAM protocol needs.
//! * [`policy`] – the allowlist, enforced by every backend.
//! * [`corsair`] – Corsair DDR5 RGB protocol (detection + direct colors).
//! * `pawnio` – Intel i801 backend through the signed PawnIO driver.
//! * `smbios` – installed DIMMs, read from the firmware tables.

pub mod corsair;
pub mod policy;

#[cfg(any(test, feature = "mock"))]
pub mod mock;

#[cfg(windows)]
pub mod pawnio;
pub mod smbios;

pub use glint_core::{Error, Result};

/// The SMBus transactions used by the RAM protocol. Implementations must call
/// [`policy::check`] before touching the bus.
pub trait Smbus {
    fn read_byte_data(&mut self, addr: u8, cmd: u8) -> Result<u8>;
    fn write_byte_data(&mut self, addr: u8, cmd: u8, value: u8) -> Result<()>;
    /// SMBus block write: 1 to 32 bytes, the controller sends the length.
    fn write_block_data(&mut self, addr: u8, cmd: u8, data: &[u8]) -> Result<()>;
}
