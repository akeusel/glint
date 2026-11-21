# Gigabyte RGB Fusion 2 USB (ITE IT5702 / IT8297)

- USB `048D:5702` (also `8297`). Vendor collection: usage page `0xFF89`, usage `0xCC`.
- All commands are **64-byte feature reports** with report ID `0xCC`.

## Commands used by Glint

| Bytes | Meaning |
|---|---|
| `CC 60 00` + GetFeature(`CC`) | Read the controller info (layout below) |
| `CC 2r` (r = 0..7), all zero | Clear onboard effect register `0x20+r` |
| `CC 28 <mask u32 LE>` | Apply the effect registers in `mask` (`FF` = all) |
| `CC 31 00` | Beat (audio) mode off |
| `CC 34 <h1 \| h2<<4> 00 00` | ARGB LED-count class per header: 0=32, 1=64, 2=256, 3=512, 4=1024 |
| `CC 32 <mask>` | Disable the built-in effect on the headers in `mask` (bit0 D_LED1, bit1 D_LED2) to stream colors. `00` hands back to firmware |
| `CC 58/59 <off u16 LE> <len> <rgb…>` | Direct colors for D_LED1/D_LED2. `off`/`len` are in bytes, max 19 LEDs (57 bytes) per packet |

Wait about 50 ms after `0x32`.

## Info report (offsets)

`[0]` = `CC`, `[4..8]` firmware, `[12..40]` product string,
`[44..48]` D_LED1 calibration, `[48..52]` D_LED2 calibration, `[56..60]` chip id.

Calibration u32 (LE): byte0 = blue slot, byte1 = green slot, byte2 = red slot,
byte3 = 0. Example: `0x00010002` = GRB.

## Onboard LED effect packet

| Offset | Value |
|---|---|
| 1 | register `0x20 + index` |
| 2..6 | zone mask `1 << index` (u32 LE) |
| 11 | effect type (1 = static) |
| 12 | max brightness (`FF`) |
| 14..17 | color as **B, G, R**, 0 |

Then apply with `CC 28 <mask>`.

Z790 AORUS PRO X: index 0 = I/O cover, 3 = I/O cover bottom, 4 = LED_C.

## Never sent

- `0x33` calibration write and `0x5E` save-to-flash. Both are persistent.
