"""A Mac Plus "ROM" of our own, for testing rm1-minivmac without Apple's ROM (specs/mac.md MAC-15).

It is a few 68000 instructions: turn the ROM overlay off, enable the SCC interrupt flag (Mini vMac
only feeds the mouse once that is on), clear the screen, then loop forever: count in the screen's
first four bytes (so frames keep coming) and draw a 8x4 black block where the mouse is (so input
can be checked). The rest is padding that makes Mini vMac's checksum test pass.

    python3 tools/minivmac/test_rom.py OUT.ROM
"""

import struct
import sys

SIZE = 0x20000  # a Mac Plus ROM: 128 KB
CHECKSUM = 0x4D1EEEE1  # the Mac Plus v3 ROM's: one Mini vMac accepts
START = 0x00400008  # the ROM's address once the overlay is off, plus the two vectors

CODE = bytes.fromhex(
    "13FC007F00EFE7FE"  # move.b #$7F,$EFE7FE   VIA1 DDRA: outputs
    "13FC006F00EFFFFE"  # move.b #$6F,$EFFFFE   VIA1 ORA: overlay off, main screen
    "13FC000900BFFFF9"  # move.b #9,$BFFFF9     SCC WR9 ...
    "13FC000800BFFFF9"  # move.b #8,$BFFFF9     ... master interrupt enable
    "41F9003FA700"  # lea $3FA700,a0          the screen (4 MB RAM - $5900)
    "303C155F"  # move.w #5471,d0          512x342 bits = 5472 longs
    "4298"  # clr: clr.l (a0)+
    "51C8FFFC"  # dbra d0,clr
    "7200"  # moveq #0,d1
    "5281"  # loop: addq.l #1,d1
    "23C1003FA700"  # move.l d1,$3FA700       the counter, top left
    "3038082C"  # move.w $82C.w,d0         mouse v (RawMouse)
    "3438082E"  # move.w $82E.w,d2         mouse h
    "41F9003FA700"  # lea $3FA700,a0
    "ED48"  # lsl.w #6,d0              64 bytes a row
    "D0C0"  # adda.w d0,a0
    "E64A"  # lsr.w #3,d2              8 pixels a byte
    "D0C2"  # adda.w d2,a0
    "10BC00FF"  # move.b #$FF,(a0)
    "117C00FF0040"  # move.b #$FF,64(a0)
    "117C00FF0080"  # move.b #$FF,128(a0)
    "117C00FF00C0"  # move.b #$FF,192(a0)
)
LOOP = CODE.index(bytes.fromhex("5281"))


def rom() -> bytes:
    body = bytearray(SIZE - 4)
    struct.pack_into(">I", body, 0, START)
    code = CODE + struct.pack(">H", 0x6000) + struct.pack(">h", LOOP - (len(CODE) + 2))
    body[4 : 4 + len(code)] = code  # at ROM offset 8
    # Pad from the end with words that bring the sum of all words to CHECKSUM.
    need = (CHECKSUM - sum(struct.unpack(f">{len(body) // 2}H", body))) % (1 << 32)
    at = len(body)
    while need:
        at -= 2
        assert at >= 4 + len(code), "padding ran into the code"
        word = min(need, 0xFFFF)
        struct.pack_into(">H", body, at, word)
        need -= word
    return struct.pack(">I", CHECKSUM) + bytes(body)


if __name__ == "__main__":
    with open(sys.argv[1], "wb") as f:
        f.write(rom())
