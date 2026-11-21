# SteelSeries Apex Pro TKL Gen 3 (wired)

- USB `1038:1642`, **interface 1**. Colors go through a **feature report**,
  report ID 0. Its length comes from the descriptor: about 642–643 bytes, and it
  must match exactly or the keyboard stalls. Glint reads it from `HidP_GetCaps`.

| Packet | Transport | Meaning |
|---|---|---|
| `00 4B` | feature | Init |
| `00 40 <n> (<key> <r> <g> <b>) × n` | feature | Direct per-key colors |
| `00 41` | output | Hand lighting back to the onboard profile |

- Key ids are HID keyboard usage codes (`0x04` = A, `0x29` = Esc,
  `0xE0`–`0xE7` = modifiers). Extra ids for keys missing on a given layout
  (ISO vs ANSI) are ignored. `0xF0` = Fn, `0xFB` = media key next to Scroll Lock.
- Not used: `0x89` (profile select), brightness `0x23`/`0xA3`.
