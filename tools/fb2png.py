#!/usr/bin/env python3
"""Convert a raw rM1 framebuffer dump (RGB565 LE) to a 4-bit greyscale PNG.

Reference implementation of CAP-2..CAP-4 for checking the Rust code against.

    tools/fb2png.py dump.raw out.png [--width 1404] [--height 1872]
                    [--stride 2816] [--yoffset 0]
"""
import argparse
import struct
import zlib


def rgb565_to_g4(px: int) -> int:
    r5, g6, b5 = (px >> 11) & 0x1F, (px >> 5) & 0x3F, px & 0x1F
    r8 = (r5 << 3) | (r5 >> 2)
    g8 = (g6 << 2) | (g6 >> 4)
    b8 = (b5 << 3) | (b5 >> 2)
    y = (299 * r8 + 587 * g8 + 114 * b8) // 1000
    return (y * 15 + 127) // 255


LUT = [rgb565_to_g4(i) for i in range(65536)]


def convert(raw: bytes, width: int, height: int, stride: int, yoffset: int) -> list:
    rows = []
    for y in range(yoffset, yoffset + height):
        start = y * stride
        pixels = struct.unpack_from(f"<{width}H", raw, start)
        rows.append([LUT[p] for p in pixels])
    return rows


def write_png4(path: str, rows: list, width: int) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))

    packed = bytearray()
    for row in rows:
        packed.append(0)  # filter: none
        for i in range(0, width, 2):
            hi = row[i]
            lo = row[i + 1] if i + 1 < width else 0
            packed.append((hi << 4) | lo)
    ihdr = struct.pack(">IIBBBBB", width, len(rows), 4, 0, 0, 0, 0)  # 4-bit grey
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", ihdr))
        f.write(chunk(b"IDAT", zlib.compress(bytes(packed), 9)))
        f.write(chunk(b"IEND", b""))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("raw")
    ap.add_argument("out")
    ap.add_argument("--width", type=int, default=1404)
    ap.add_argument("--height", type=int, default=1872)
    ap.add_argument("--stride", type=int, default=2816, help="bytes per row")
    ap.add_argument("--yoffset", type=int, default=0, help="first row (fb pan)")
    a = ap.parse_args()
    with open(a.raw, "rb") as f:
        raw = f.read()
    rows = convert(raw, a.width, a.height, a.stride, a.yoffset)
    write_png4(a.out, rows, a.width)


if __name__ == "__main__":
    main()
