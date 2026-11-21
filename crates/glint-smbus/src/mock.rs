//! A simulated SMBus with Corsair DDR5 sticks, for tests. It enforces the same
//! [`policy`](crate::policy) as the real backend and records any violation.

use crate::corsair::crc8;
use crate::policy::{self, reg, Access};
use crate::{Error, Result, Smbus};

#[derive(Clone, Debug)]
pub struct MockStick {
    pub address: u8,
    pub info: [u8; 32],
    pub corrupt_crc: bool,
    /// Last direct-color blocks received.
    pub block_1: Vec<u8>,
    pub block_2: Vec<u8>,
    /// Fail every transaction (unplugged / bus error).
    pub dead: bool,
    cursor: usize,
}

impl MockStick {
    /// A Dominator Titanium (pid 0x0800, firmware 1.2.772, protocol 4).
    pub fn titanium(address: u8) -> Self {
        let mut info = [0u8; 32];
        info[0..2].copy_from_slice(&0x1B1Cu16.to_le_bytes());
        info[2..4].copy_from_slice(&0x0800u16.to_le_bytes());
        info[8] = 2;
        info[9] = 1;
        info[10..12].copy_from_slice(&0x0304u16.to_le_bytes());
        info[28] = 4;
        Self { address, info, corrupt_crc: false, block_1: Vec::new(), block_2: Vec::new(), dead: false, cursor: 0 }
    }
}

#[derive(Debug, Default)]
pub struct MockBus {
    pub sticks: Vec<MockStick>,
    pub policy_violations: Vec<String>,
    /// Every write, as (address, register, payload).
    pub writes: Vec<(u8, u8, Vec<u8>)>,
}

impl MockBus {
    pub fn new(sticks: impl IntoIterator<Item = MockStick>) -> Self {
        Self { sticks: sticks.into_iter().collect(), ..Self::default() }
    }

    fn enter(&mut self, access: Access, addr: u8, cmd: u8) -> Result<&mut MockStick> {
        if let Err(e) = policy::check(access, addr, cmd) {
            self.policy_violations.push(e.to_string());
            return Err(e);
        }
        match self.sticks.iter_mut().find(|s| s.address == addr) {
            Some(s) if !s.dead => Ok(s),
            _ => Err(Error::NotFound), // NACK
        }
    }
}

impl Smbus for MockBus {
    fn read_byte_data(&mut self, addr: u8, cmd: u8) -> Result<u8> {
        let s = self.enter(Access::Read, addr, cmd)?;
        Ok(match cmd {
            reg::ID_1 => 0x1B,
            reg::ID_2 => 0x04,
            reg::BINARY_DATA => {
                let b = s.info.get(s.cursor).copied().unwrap_or(0);
                s.cursor += 1;
                b
            }
            reg::CHECKSUM => crc8(&s.info) ^ u8::from(s.corrupt_crc),
            _ => 0,
        })
    }

    fn write_byte_data(&mut self, addr: u8, cmd: u8, value: u8) -> Result<()> {
        let s = self.enter(Access::Write, addr, cmd)?;
        if cmd == reg::BINARY_START {
            s.cursor = 0;
        }
        self.writes.push((addr, cmd, vec![value]));
        Ok(())
    }

    fn write_block_data(&mut self, addr: u8, cmd: u8, data: &[u8]) -> Result<()> {
        if data.is_empty() || data.len() > 32 {
            return Err(Error::protocol("block length"));
        }
        let s = self.enter(Access::Write, addr, cmd)?;
        match cmd {
            reg::COLOR_BLOCK_1 => s.block_1 = data.to_vec(),
            reg::COLOR_BLOCK_2 => s.block_2 = data.to_vec(),
            _ => {}
        }
        self.writes.push((addr, cmd, data.to_vec()));
        Ok(())
    }
}
