//! Installed memory modules, from the SMBIOS tables the firmware publishes.
//!
//! Used as an independent cross-check before touching the bus: the service only
//! looks for RAM controllers when the firmware itself reports Corsair DDR5
//! modules, and never accepts more controllers than there are such modules.
//! (Reading the SPD directly would need a page-select *write* to the SPD hub,
//! which Glint never does.)

const TYPE_MEMORY_DEVICE: u8 = 17;
const TYPE_END: u8 = 127;
const MEMORY_TYPE_DDR5: u8 = 0x22;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dimm {
    /// Slot name printed on the board, e.g. "DDR5-A2".
    pub locator: String,
    pub manufacturer: String,
    pub part_number: String,
    pub ddr5: bool,
}

impl Dimm {
    pub fn is_corsair_ddr5(&self) -> bool {
        self.ddr5 && (self.manufacturer.eq_ignore_ascii_case("corsair") || self.part_number.starts_with("CM"))
    }
}

/// Parses an SMBIOS structure table (without the 8-byte Windows header) and
/// returns the populated memory slots.
pub fn parse_dimms(table: &[u8]) -> Vec<Dimm> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 4 <= table.len() {
        let (ty, len) = (table[off], usize::from(table[off + 1]));
        if len < 4 || off + len > table.len() {
            break;
        }
        let formatted = &table[off..off + len];
        // Strings follow the formatted area and end with an empty string.
        let strings_start = off + len;
        let Some(end) = table[strings_start..].windows(2).position(|w| w == [0, 0]) else { break };
        let strings: Vec<&[u8]> = table[strings_start..strings_start + end].split(|&b| b == 0).collect();
        let string = |idx: u8| {
            let s = usize::from(idx).checked_sub(1).and_then(|i| strings.get(i)).copied().unwrap_or_default();
            String::from_utf8_lossy(s).trim().to_owned()
        };
        if ty == TYPE_MEMORY_DEVICE && len >= 0x1B {
            let size = u16::from_le_bytes([formatted[0x0C], formatted[0x0D]]);
            if size != 0 {
                out.push(Dimm {
                    locator: string(formatted[0x10]),
                    manufacturer: string(formatted[0x17]),
                    part_number: string(formatted[0x1A]),
                    ddr5: formatted[0x12] == MEMORY_TYPE_DDR5,
                });
            }
        }
        if ty == TYPE_END {
            break;
        }
        off = strings_start + end + 2;
    }
    out
}

/// Reads the populated memory slots from the firmware.
#[cfg(windows)]
pub fn dimms() -> crate::Result<Vec<Dimm>> {
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;

    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    // SAFETY: a null buffer queries the size; the second call fills `buf`,
    // which is exactly that large.
    let mut buf = vec![0u8; unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) } as usize];
    let n = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr().cast(), buf.len() as u32) } as usize;
    if n == 0 || n > buf.len() || n < 8 {
        return Err(crate::Error::Io(std::io::Error::last_os_error()));
    }
    // RawSMBIOSData: 4 version bytes, u32 table length, then the table.
    let table_len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
    Ok(parse_dimms(&buf[8..(8 + table_len).min(n)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_device(size: u16, mem_type: u8, strings: &[&str]) -> Vec<u8> {
        let mut s = vec![0u8; 0x28];
        s[0] = TYPE_MEMORY_DEVICE;
        s[1] = 0x28;
        s[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        s[0x10] = 1; // locator
        s[0x12] = mem_type;
        s[0x17] = 2; // manufacturer
        s[0x1A] = 3; // part number
        for st in strings {
            s.extend_from_slice(st.as_bytes());
            s.push(0);
        }
        s.push(0);
        s
    }

    #[test]
    fn parses_populated_slots() {
        let mut t = vec![0, 4, 0, 0, 0, 0]; // type 0 without strings
        t.extend(memory_device(0x7FFF, 0x22, &["DDR5-A2", "Corsair", "CMP96GX5M2B6400C32  "]));
        t.extend(memory_device(0, 0x22, &["DDR5-A1", "Unknown", "Unknown"])); // empty slot
        t.extend(memory_device(16384, 0x1A, &["DIMM0", "Kingston", "KF432"]));
        t.extend([TYPE_END, 4, 0, 0, 0, 0]);
        let dimms = parse_dimms(&t);
        assert_eq!(dimms.len(), 2);
        assert_eq!(dimms[0].locator, "DDR5-A2");
        assert_eq!(dimms[0].part_number, "CMP96GX5M2B6400C32");
        assert!(dimms[0].is_corsair_ddr5());
        assert!(!dimms[1].is_corsair_ddr5(), "DDR4 Kingston");
    }

    #[test]
    fn survives_truncated_tables() {
        let t = memory_device(8, 0x22, &["A", "Corsair", "CM"]);
        for cut in 0..t.len() {
            let _ = parse_dimms(&t[..cut]);
        }
    }
}
