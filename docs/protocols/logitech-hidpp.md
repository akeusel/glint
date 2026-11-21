# Logitech HID++ 2.0 lighting (wired)

- G502 HERO: USB `046D:C08B`, interface 1, vendor collection usage page `0xFF00`,
  usage `0x0002` (long reports).
- Long report (20 bytes): `11 FF <feature index> <function<<4 | sw id> <16 params>`.
  Wired devices use device index `FF`.
- Replies echo the first 4 bytes. HID++ 2.0 error:
  `11 FF FF <feature index> <fn|sw> <error code>`.

## Discovery

`ROOT` (index 0) function 0 with params `<feature id BE>` → `[0]` = index (0 = absent).

| Feature | Id |
|---|---|
| COLOR_LED_EFFECTS | `0x8070` |
| RGB_EFFECTS | `0x8071` |
| ONBOARD_PROFILES | `0x8100` |

## 0x8070 (preferred)

| Function | Params → reply |
|---|---|
| 0 getInfo | → `[0]` zone count |
| 1 getZoneInfo | `zone, FF, 00` → `[1..3]` location (BE), `[3]` effect count |
| 2 getZoneEffectInfo | `zone, idx, 00` → `[2..4]` effect id (BE; `0x0001` = static) |
| 3 setZoneEffect | `zone, idx, R, G, B, ramp…` |
| 8 setSwControl | `01 01` = software control, `00 00` = release |

Locations: `0x01` primary, `0x02` logo. The G502 HERO lists both, but only
the logo has an LED, so Glint hides its primary zone (`PHANTOM_ZONES` in
`hidpp.rs`) and never writes to it.

## 0x8071 (fallback)

- Function 5 `01 03 05`: take software control.
- Function 1: `zone, 01, R, G, B, 02, 0…, [12] = 01`.

## Onboard profiles 0x8100

Function 1: `02` = host mode (software owns the LEDs), `01` = back to onboard
profile. Glint switches to host mode on open and back to onboard on exit.
