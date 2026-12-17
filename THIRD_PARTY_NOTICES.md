# Third-party notices

Glint is licensed under GPL-3.0-or-later (see `LICENSE`). It includes or
redistributes the following third-party components.

## PawnIO SMBus module (`SmbusI801.bin`)

Shipped by the installer for the optional RAM lighting service, unmodified and
checked against a pinned SHA-256.

- Project: PawnIO.Modules, https://github.com/namazso/PawnIO.Modules
- License: LGPL-2.1-or-later. The source code is available from the project
  above, at the release pinned in `scripts/fetch-pawnio-module.ps1`.

The PawnIO driver itself is not shipped with Glint; it is installed from its
publisher (https://pawnio.eu).

## Slint

The settings window and the installer window are built with Slint
(https://slint.dev), used under the GNU GPL version 3.

## Rust crates

Glint statically links Rust crates published on crates.io, each under its own
license (mostly MIT or Apache-2.0). `Cargo.lock` lists them with their exact
versions; `cargo metadata` gives each crate's license.
