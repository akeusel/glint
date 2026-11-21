//! Opening the SMBus, with every precondition checked first.

use glint_smbus::pawnio::{sha256, I801};
use glint_smbus::{smbios, Error, Result};

/// The PawnIO `SmbusI801` module, shipped next to the executable.
pub const MODULE_FILE: &str = "SmbusI801.bin";
/// SHA-256 of the exact signed module build Glint was reviewed against. Any
/// other file is refused. The install scripts check the same pin.
const MODULE_SHA256: &str = include_str!("../../../third_party/pawnio/SmbusI801.bin.sha256");

const INTEL: u16 = 0x8086;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads the module and checks it against the pinned hash.
pub fn load_module() -> Result<Vec<u8>> {
    let path = std::env::current_exe()?.with_file_name(MODULE_FILE);
    let blob = std::fs::read(&path).map_err(|e| Error::Unsupported(format!("{}: {e}", path.display())))?;
    let digest = hex(&sha256(&blob)?);
    if !MODULE_SHA256.trim().eq_ignore_ascii_case(&digest) {
        return Err(Error::Forbidden(format!("{MODULE_FILE} has an unexpected SHA-256 ({digest})")));
    }
    Ok(blob)
}

/// Opens the bus without any lighting-specific check (diagnostics only).
pub fn open_raw() -> Result<I801> {
    let bus = I801::open(&load_module()?)?;
    let id = bus.identity()?;
    if id.vendor != INTEL {
        return Err(Error::Unsupported(format!("SMBus controller vendor {:#06x}", id.vendor)));
    }
    Ok(bus)
}

/// Opens the bus for lighting: only when the firmware reports Corsair DDR5
/// modules, and only when the chipset write-protects the SPD EEPROMs, so that
/// even a bug could not alter the memory's configuration.
pub fn open() -> Result<(I801, usize)> {
    let modules = smbios::dimms()?.iter().filter(|d| d.is_corsair_ddr5()).count();
    if modules == 0 {
        return Err(Error::Unsupported("the firmware reports no Corsair DDR5 module".into()));
    }
    let bus = open_raw()?;
    if !bus.spd_write_protected()? {
        return Err(Error::Unsupported("the chipset does not write-protect the SPD: refusing to use the SMBus".into()));
    }
    Ok((bus, modules))
}
