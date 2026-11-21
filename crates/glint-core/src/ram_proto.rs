//! Wire format between Glint and `glint-ramd`, the privileged RAM service.
//!
//! RAM lighting lives on the SMBus, which only an administrator can reach. So
//! a tiny Windows service owns the bus, and the unprivileged app talks to it
//! over a local named pipe. The protocol is deliberately narrow: a client never
//! sends an SMBus address or a register. It can only ask what sticks exist and
//! send one stick exactly as many colors as that stick has LEDs. Everything
//! else is refused by the service.
//!
//! Messages are short binary frames (pipe message mode, one frame per message):
//!
//! | Request                       | Reply                                        |
//! |-------------------------------|----------------------------------------------|
//! | `01 ver:u16`                  | `status ver:u16`                             |
//! | `02`                          | `status n (pid:u16 leds:u8)×n`               |
//! | `03 stick:u8 n:u8 (r g b)×n`  | `status`                                     |
//!
//! Integers are little-endian.

/// Local pipe served by `glint-ramd`.
pub const PIPE_NAME: &str = r"\\.\pipe\Glint.Ram";
/// Windows service name of `glint-ramd`.
pub const SERVICE_NAME: &str = "GlintRam";
/// Bumped on any incompatible change.
pub const VERSION: u16 = 1;
/// Upper bounds that keep every frame small and every buffer fixed-size.
pub const MAX_STICKS: usize = 8;
pub const MAX_LEDS: usize = 16;
pub const MAX_MESSAGE: usize = 3 + MAX_LEDS * 3;

/// USB-style vendor id Corsair reports in the RAM controller's info block.
pub const CORSAIR_VID: u16 = 0x1B1C;

/// A Corsair DDR5 RGB memory family.
#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub pids: &'static [u16],
    pub leds: u8,
    /// LED 0 of the protocol is at the bottom of the stick.
    pub reversed: bool,
}

/// Every DDR5 family that speaks the Corsair direct-color protocol.
/// (DDR4 kits use another address range and are deliberately unsupported.)
pub static MODELS: &[Model] = &[
    Model {
        name: "Corsair Dominator Titanium DDR5",
        pids: &[0x0800, 0x0801, 0x0810, 0x0811],
        leds: 12,
        reversed: true,
    },
    Model { name: "Corsair Dominator Platinum DDR5", pids: &[0x0600, 0x0601], leds: 12, reversed: true },
    Model {
        name: "Corsair Vengeance RGB DDR5",
        pids: &[0x0700, 0x0701, 0x0900, 0x0901, 0x0910, 0x0911],
        leds: 10,
        reversed: false,
    },
    Model { name: "Corsair Vengeance Shugo DDR5", pids: &[0x0A00, 0x0A01, 0x0A10, 0x0A11], leds: 10, reversed: false },
    Model { name: "Corsair Vengeance RGB RS DDR5", pids: &[0x0B00, 0x0B01], leds: 6, reversed: false },
];

pub fn model(pid: u16) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.pids.contains(&pid))
}

const OP_HELLO: u8 = 1;
const OP_INVENTORY: u8 = 2;
const OP_SET_COLORS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    Hello {
        version: u16,
    },
    Inventory,
    /// `rgb` holds `3 × leds` bytes, LED 0 at the top of the stick.
    SetColors {
        stick: u8,
        rgb: &'a [u8],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Ok = 0,
    /// Malformed or out-of-range request.
    BadRequest = 1,
    /// Another program held the SMBus for too long; try again.
    Busy = 2,
    /// The transaction failed on the bus.
    Io = 3,
    /// No usable RAM (driver missing, no supported kit, not protected...).
    Unavailable = 4,
    VersionMismatch = 5,
}

impl Status {
    pub fn from_u8(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Ok,
            1 => Self::BadRequest,
            2 => Self::Busy,
            3 => Self::Io,
            4 => Self::Unavailable,
            5 => Self::VersionMismatch,
            _ => return None,
        })
    }
}

/// One stick, as advertised by the service. Sticks are numbered by their
/// position on the bus, which is stable for a given motherboard slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StickInfo {
    pub pid: u16,
    pub leds: u8,
}

impl Request<'_> {
    /// Serializes into `out` (at least [`MAX_MESSAGE`] bytes); returns the length.
    pub fn encode(&self, out: &mut [u8]) -> usize {
        match *self {
            Self::Hello { version } => {
                out[0] = OP_HELLO;
                out[1..3].copy_from_slice(&version.to_le_bytes());
                3
            }
            Self::Inventory => {
                out[0] = OP_INVENTORY;
                1
            }
            Self::SetColors { stick, rgb } => {
                out[0] = OP_SET_COLORS;
                out[1] = stick;
                out[2] = (rgb.len() / 3) as u8;
                out[3..3 + rgb.len()].copy_from_slice(rgb);
                3 + rgb.len()
            }
        }
    }
}

impl<'a> Request<'a> {
    /// Strict parser: every length must match exactly.
    pub fn decode(msg: &'a [u8]) -> Option<Self> {
        match *msg.first()? {
            OP_HELLO if msg.len() == 3 => Some(Self::Hello { version: u16::from_le_bytes([msg[1], msg[2]]) }),
            OP_INVENTORY if msg.len() == 1 => Some(Self::Inventory),
            OP_SET_COLORS if msg.len() >= 3 => {
                let n = usize::from(msg[2]);
                (n <= MAX_LEDS && msg.len() == 3 + n * 3).then(|| Self::SetColors { stick: msg[1], rgb: &msg[3..] })
            }
            _ => None,
        }
    }
}

pub fn encode_inventory(status: Status, sticks: &[StickInfo], out: &mut [u8]) -> usize {
    out[0] = status as u8;
    let sticks = &sticks[..sticks.len().min(MAX_STICKS)];
    out[1] = sticks.len() as u8;
    for (i, s) in sticks.iter().enumerate() {
        let o = 2 + i * 3;
        out[o..o + 2].copy_from_slice(&s.pid.to_le_bytes());
        out[o + 2] = s.leds;
    }
    2 + sticks.len() * 3
}

pub fn decode_inventory(msg: &[u8]) -> Option<(Status, Vec<StickInfo>)> {
    let status = Status::from_u8(*msg.first()?)?;
    if status != Status::Ok {
        return Some((status, Vec::new()));
    }
    let n = usize::from(*msg.get(1)?);
    if n > MAX_STICKS || msg.len() != 2 + n * 3 {
        return None;
    }
    let sticks = msg[2..]
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&[lo, hi, leds]| StickInfo { pid: u16::from_le_bytes([lo, hi]), leds })
        .collect();
    Some((status, sticks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        let rgb = [1, 2, 3, 4, 5, 6];
        let mut buf = [0u8; MAX_MESSAGE];
        for req in [Request::Hello { version: 7 }, Request::Inventory, Request::SetColors { stick: 1, rgb: &rgb }] {
            let n = req.encode(&mut buf);
            assert_eq!(Request::decode(&buf[..n]), Some(req));
        }
    }

    #[test]
    fn decoder_rejects_malformed_frames() {
        for bad in [&[][..], &[0], &[9], &[1, 0], &[2, 0], &[3, 0, 2, 1, 2, 3], &[3, 0, 17]] {
            assert_eq!(Request::decode(bad), None, "{bad:?}");
        }
        let mut long = vec![3, 0, 17];
        long.extend([0; 51]);
        assert_eq!(Request::decode(&long), None, "more LEDs than MAX_LEDS");
    }

    #[test]
    fn inventory_round_trip() {
        let sticks = [StickInfo { pid: 0x0800, leds: 12 }, StickInfo { pid: 0x0801, leds: 12 }];
        let mut buf = [0u8; 64];
        let n = encode_inventory(Status::Ok, &sticks, &mut buf);
        assert_eq!(decode_inventory(&buf[..n]), Some((Status::Ok, sticks.to_vec())));
        assert_eq!(decode_inventory(&buf[..n - 1]), None);
        let n = encode_inventory(Status::Unavailable, &[], &mut buf);
        assert_eq!(decode_inventory(&buf[..n]), Some((Status::Unavailable, vec![])));
    }

    #[test]
    fn model_table_is_consistent() {
        assert_eq!(model(0x0800).unwrap().name, "Corsair Dominator Titanium DDR5");
        assert!(model(0x0200).is_none(), "DDR4 is not supported");
        for m in MODELS {
            assert!(usize::from(m.leds) <= MAX_LEDS);
            for p in m.pids {
                assert_eq!(model(*p), Some(m), "pid {p:#06x} listed twice");
            }
        }
    }
}
