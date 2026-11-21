# Corsair DDR5 RGB memory (SMBus)

Applies to the Dominator Titanium, Dominator Platinum DDR5, Vengeance RGB DDR5 and RS DDR5 kits.
Each stick has a microcontroller at SMBus address `0x18 + slot`, on the chipset SMBus (Intel i801).

## Identification (reads only)

| Register | Expected |
|---|---|
| `0x43` | `0x1A`, `0x1B` or `0x1C` |
| `0x44` | `0x01`, `0x03` or `0x04` |

## Info block

1. Write `0x00` to `0x61` (select the device info buffer).
2. Write `0x00` to `0x21` (rewind).
3. Read 32 bytes from `0x40`, one byte per transaction.
4. Read `0x42`, the CRC-8 of the buffer. Glint rejects the stick on mismatch.

| Offset | Meaning |
|---|---|
| 0-1 | vendor, LE (`0x1B1C`) |
| 2-3 | product id, LE (Titanium `0x0800`, `0x0801`, `0x0810`, `0x0811`) |
| 8, 9, 10-11 | firmware minor, major, build (LE) |
| 28 | protocol version (direct mode needs 4 or more) |

## Direct colors (volatile)

The frame is `[LED count, (R, G, B) × LEDs, CRC-8 of the preceding bytes]`.
It is sent as an SMBus block write of the first 32 bytes to `0x31`, then the remaining bytes to `0x32`.
Dominator kits (12 LEDs) number their LEDs from the bottom, so Glint reverses the order to keep LED 0 at the top.

CRC-8 uses polynomial `0x07`, init `0x00`, no reflection and no final XOR (the SMBus PEC).

## Never used by Glint

| Register | What it does |
|---|---|
| `0x23` | bootloader / normal switch |
| `0x26`, `0x82` | effect configuration, stored on the stick |
| `0x0B`, `0x20` | effect buffer upload |

The SMBus policy makes these unreachable, together with every address other than `0x18-0x1F`.

Source: public reverse-engineering in OpenRGB (`Controllers/CorsairDRAMController`, GPL-2.0-or-later). Glint's code is an independent implementation.
