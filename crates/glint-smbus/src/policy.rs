//! What Glint is allowed to do on the SMBus. Nothing else ever reaches it.
//!
//! On a DDR5 desktop the bus carries, per DIMM slot `n` (0-7):
//!
//! | Address       | Device                              | Glint            |
//! |---------------|-------------------------------------|------------------|
//! | `0x10 + n`    | thermal sensor 0 (RDIMM)            | never            |
//! | `0x18 + n`    | Corsair RGB microcontroller         | allowlisted      |
//! | `0x30 + n`    | thermal sensor 1 (DDR4: SPD paging) | never            |
//! | `0x48 + n`    | PMIC, the DIMM's voltage regulator  | never            |
//! | `0x50 + n`    | SPD hub: timings, serial number     | never            |
//! | `0x58 + n`    | RCD (RDIMM); Corsair DDR4 RGB       | never            |
//!
//! Inside the RGB controller, only the registers needed to identify it, read
//! its info block and push volatile colors are allowed. In particular Glint
//! never touches the bootloader switch (`0x23`), the stored effect
//! configuration (`0x26`, `0x82`) or anything that could reach flash.

use std::ops::RangeInclusive;

use crate::{Error, Result};

/// Corsair DDR5 RGB controllers live here (one per stick).
pub const RGB_ADDRESSES: RangeInclusive<u8> = 0x18..=0x1F;

pub mod reg {
    /// Write 0: start reading/writing the selected buffer from its first byte.
    pub const BINARY_START: u8 = 0x21;
    /// Direct colors, first 32 bytes of the frame.
    pub const COLOR_BLOCK_1: u8 = 0x31;
    /// Direct colors, rest of the frame.
    pub const COLOR_BLOCK_2: u8 = 0x32;
    /// Read: next byte of the selected buffer.
    pub const BINARY_DATA: u8 = 0x40;
    /// Read: CRC-8 of the selected buffer.
    pub const CHECKSUM: u8 = 0x42;
    /// Read: identification bytes.
    pub const ID_1: u8 = 0x43;
    pub const ID_2: u8 = 0x44;
    /// Write 0: select the (read-only) device information buffer.
    pub const SELECT_DEVICE_INFO: u8 = 0x61;
}

const READABLE: &[u8] = &[reg::BINARY_DATA, reg::CHECKSUM, reg::ID_1, reg::ID_2];
const WRITABLE: &[u8] = &[reg::BINARY_START, reg::COLOR_BLOCK_1, reg::COLOR_BLOCK_2, reg::SELECT_DEVICE_INFO];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// Rejects any transaction outside the allowlist.
pub fn check(access: Access, addr: u8, cmd: u8) -> Result<()> {
    if !RGB_ADDRESSES.contains(&addr) {
        return Err(Error::Forbidden(format!("SMBus address {addr:#04x}")));
    }
    let allowed = match access {
        Access::Read => READABLE,
        Access::Write => WRITABLE,
    };
    if !allowed.contains(&cmd) {
        return Err(Error::Forbidden(format!("{access:?} of register {cmd:#04x} at {addr:#04x}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rgb_controllers_are_reachable() {
        for addr in 0..=0x7Fu8 {
            for cmd in 0..=0xFFu8 {
                for access in [Access::Read, Access::Write] {
                    let ok = check(access, addr, cmd).is_ok();
                    if ok {
                        assert!((0x18..=0x1F).contains(&addr), "{addr:#x} must be unreachable");
                    }
                    if (0x48..=0x5F).contains(&addr) || (0x30..=0x37).contains(&addr) {
                        assert!(!ok, "SPD / PMIC / RCD {addr:#x} reached");
                    }
                }
            }
        }
    }

    #[test]
    fn dangerous_registers_are_never_writable() {
        for cmd in [0x0B, 0x20, 0x23, 0x26, 0x82] {
            assert!(check(Access::Write, 0x19, cmd).is_err(), "register {cmd:#x}");
        }
        assert!(check(Access::Write, 0x19, reg::COLOR_BLOCK_1).is_ok());
        assert!(check(Access::Read, 0x19, reg::COLOR_BLOCK_1).is_err(), "reads are allowlisted separately");
    }
}
