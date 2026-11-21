# PawnIO SMBus module

`glint-ramd` drives the chipset SMBus through [PawnIO](https://pawnio.eu), a signed kernel driver that runs small sandboxed modules. It uses one module, `SmbusI801.bin`, from [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) (LGPL-2.1-or-later, source in that repository).

- The binary is not committed. `scripts/fetch-pawnio-module.ps1` downloads one pinned release and checks the archive's SHA-256.
- `SmbusI801.bin.sha256` is the module's pin. The service compiles it in and refuses any other file, and the install scripts check the same pin.
- The PawnIO driver itself is installed separately: `winget install --id namazso.PawnIO -e`.
