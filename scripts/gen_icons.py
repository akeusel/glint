"""Generates Glint's icons (rainbow ring) with the standard library only.

    python -I scripts/gen_icons.py

Writes:
  crates/glint/ui/glint.png   256x256, used by the settings window
  assets/glint.ico            16..256 px, embedded in every Glint executable
"""

import math
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def hsv(h: float) -> tuple[float, float, float]:
    h = (h % 1.0) * 6.0
    i, f = int(h) % 6, h - int(h)
    q, t = 1 - f, f
    return [(1, t, 0), (q, 1, 0), (0, 1, t), (0, q, 1), (t, 0, 1), (1, 0, q)][i]


def render(size: int) -> bytes:
    """RGBA rows: a smooth conic rainbow ring with a soft inner glow."""
    c = size / 2
    outer, inner = c * 0.94, c * 0.56
    rows = bytearray()
    for y in range(size):
        rows.append(0)  # PNG filter: none
        for x in range(size):
            dx, dy = x + 0.5 - c, y + 0.5 - c
            d = math.hypot(dx, dy)
            a_out = min(max(outer - d + 0.5, 0.0), 1.0)
            a_in = min(max(d - inner + 0.5, 0.0), 1.0)
            r, g, b = hsv(math.atan2(dy, dx) / (2 * math.pi) + 0.25)
            ring = a_out * a_in
            # faint glow inside the ring
            glow = a_out * (1 - a_in) * 0.18 * (d / inner)
            a = ring + glow
            if a <= 0:
                rows += b"\0\0\0\0"
                continue
            rows += bytes((int(r * 255), int(g * 255), int(b * 255), int(min(a, 1) * 255)))
    return bytes(rows)


def png(size: int) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(render(size), 9)) + chunk(b"IEND", b"")


def ico(sizes: list[int]) -> bytes:
    images = [png(s) for s in sizes]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = b""
    for s, data in zip(sizes, images):
        entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return header + entries + b"".join(images)


def main() -> None:
    ui = ROOT / "crates" / "glint" / "ui"
    assets = ROOT / "assets"
    ui.mkdir(parents=True, exist_ok=True)
    assets.mkdir(parents=True, exist_ok=True)
    (ui / "glint.png").write_bytes(png(256))
    (assets / "glint.ico").write_bytes(ico([16, 24, 32, 48, 64, 128, 256]))
    print("icons written")


if __name__ == "__main__":
    main()
