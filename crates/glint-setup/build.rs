//! Builds the installer's window and packs Glint's executables into it.
//!
//! The payload comes from `GLINT_PAYLOAD_DIR` (a `target\release` folder
//! holding `glint.exe`, `uninstall.exe` and `glint-ramd.exe`) plus the PawnIO
//! module in `third_party\pawnio`. `scripts\build-release.ps1` sets it up.
//! Without it (`cargo build --workspace`, CI checks) the installer still
//! builds, with an empty payload, and says so when run.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Files of the payload: (name in the payload, where it comes from).
const FILES: &[(&str, Source)] = &[
    ("glint.exe", Source::Payload),
    ("uninstall.exe", Source::Payload),
    ("glint-ramd.exe", Source::Payload),
    ("SmbusI801.bin", Source::PawnIo),
];

enum Source {
    Payload,
    PawnIo,
}

fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/setup.slint", config).expect("failed to compile the installer UI");

    pack_payload();

    glint_build::Resources { description: "Glint Setup", file_name: "Glint-Setup.exe" }.embed();
}

fn pack_payload() {
    println!("cargo:rerun-if-env-changed=GLINT_PAYLOAD_DIR");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let payload = env::var_os("GLINT_PAYLOAD_DIR").map(PathBuf::from);

    for (name, source) in FILES {
        let path = match (source, &payload) {
            (Source::Payload, Some(dir)) => Some(dir.join(name)),
            (Source::PawnIo, Some(_)) => Some(root.join("third_party/pawnio").join(name)),
            (_, None) => None,
        };
        let packed = match path {
            Some(path) => {
                println!("cargo:rerun-if-changed={}", path.display());
                let data = read(&path);
                miniz_oxide::deflate::compress_to_vec(&data, 9)
            }
            None => Vec::new(),
        };
        fs::write(out.join(format!("{name}.z")), packed).expect("write packed payload");
    }
}

fn read(path: &Path) -> Vec<u8> {
    fs::read(path)
        .unwrap_or_else(|e| panic!("{}: {e}. Build the payload with scripts\\build-release.ps1.", path.display()))
}
