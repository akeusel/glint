//! The files the installer carries, compressed into the exe by `build.rs`.

use std::io;

pub struct File {
    pub name: &'static str,
    packed: &'static [u8],
}

macro_rules! packed {
    ($name:literal) => {
        File { name: $name, packed: include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".z")) }
    };
}

pub const GLINT: File = packed!("glint.exe");
pub const UNINSTALL: File = packed!("uninstall.exe");
pub const RAM_SERVICE: File = packed!("glint-ramd.exe");
pub const PAWNIO_MODULE: File = packed!("SmbusI801.bin");

/// Licenses of what the installer ships, installed next to the program.
pub const NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

/// Nothing a payload file can legitimately expand to exceeds this.
const MAX_SIZE: usize = 64 << 20;

/// False for a development build made without `scripts\build-release.ps1`.
pub fn present() -> bool {
    [&GLINT, &UNINSTALL, &RAM_SERVICE, &PAWNIO_MODULE].iter().all(|f| !f.packed.is_empty())
}

impl File {
    pub fn unpack(&self) -> io::Result<Vec<u8>> {
        if self.packed.is_empty() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not in this installer", self.name)));
        }
        miniz_oxide::inflate::decompress_to_vec_with_limit(self.packed, MAX_SIZE)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e:?}", self.name)))
    }
}
