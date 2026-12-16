#!/usr/bin/env python3
"""Generate the fully transparent overlay icon (MICPE-Shell resource 319).

The shell draws the shortcut arrow from the Shell Icons "29" overlay
icon. MICPE-Shell seeds that value to this built-in transparent icon so
shortcuts render with no arrow overlay on the desktop and in file
views (user directive 2026-12-16: no shortcut arrows). The icon is
transparent under both interpretations: every BGRA pixel has alpha 0
and every AND-mask bit is 1.

Usage: python3 tools/gen-transparent-icon.py
Writes shell-core/res/micpe-icons/transparent.ico (16/24/32/48/64 px).
"""
import struct
from pathlib import Path

SIZES = (16, 24, 32, 48, 64)


def bmp_entry(size: int) -> bytes:
    # BITMAPINFOHEADER: height is doubled (XOR + AND masks).
    header = struct.pack(
        "<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0
    )
    xor_mask = b"\x00\x00\x00\x00" * size * size  # BGRA, alpha 0
    and_row = (size + 31) // 32 * 4  # 1bpp rows padded to 4 bytes
    and_mask = b"\xff" * and_row * size  # all transparent
    return header + xor_mask + and_mask


def main() -> None:
    entries = [bmp_entry(s) for s in SIZES]
    out = bytearray(struct.pack("<HHH", 0, 1, len(entries)))
    offset = 6 + 16 * len(entries)
    for size, data in zip(SIZES, entries):
        out += struct.pack(
            "<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset
        )
        offset += len(data)
    for data in entries:
        out += data
    path = Path(__file__).resolve().parent.parent / "shell-core/res/micpe-icons/transparent.ico"
    path.write_bytes(bytes(out))
    print(f"wrote {path} ({len(out)} bytes)")


if __name__ == "__main__":
    main()
