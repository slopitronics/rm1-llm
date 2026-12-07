# Capture: framebuffer → 4-bit grey PNG

## Device facts (*expected*, verify in Phase 0)

| Field | Expected | Measured |
|---|---|---|
| Device | `/dev/fb0` | `/dev/fb0`, driver `mxc_epdc_fb` |
| Visible size | 1404 × 1872 | 1404 × 1872 portrait (modes: `1404x1872`, `1872x1404`) |
| `xres_virtual` | 1408 | 1408 × 3840 (virtual) |
| `line_length` | 2816 bytes | 2816 |
| Pixel format | RGB565, 16 bpp, little-endian | 16 bpp; RGB565 LE confirmed by a correct conversion |
| Pan / double buffer | — | pan `0,0`; rows 1872+ all zero, so xochitl draws only to the first page |
| sysfs `rotate` | — | `1`, yet the dump at pan 0 is already upright portrait: no rotation needed |
| Row padding | — | 4 px per row, value 0 |
| Host conversion (`tools/fb2png.py`) | — | 0.7 s in Python, ~84 KB PNG for a text page |

Measured 2026-12-06, fw 3.28.0.172.

## Requirements

- **CAP-1 [U]** Geometry (width, height, stride in bytes, bpp) comes from `FBIOGET_VSCREENINFO` / `FBIOGET_FSCREENINFO` at runtime, never from constants. Conversion code takes geometry as a parameter.
- **CAP-2 [U]** Only the visible `width × height` area is converted; padding at the end of each row (stride > width × 2) is skipped.
- **CAP-3 [U]** RGB565 → grey: expand each channel to 8 bits (`r8 = r5<<3 | r5>>2`, `g8 = g6<<2 | g6>>4`, `b8 = b5<<3 | b5>>2`), luma `Y = (299·r8 + 587·g8 + 114·b8) / 1000`, then 4-bit `g4 = (Y·15 + 127) / 255`. `0xFFFF` → 15, `0x0000` → 0, and grey levels are monotonic.
- **CAP-4 [U]** Output is a PNG, colour type greyscale, bit depth 4, `width × height`, upright as shown on screen. Decoding it gives back exactly the `g4` values.
- **CAP-5 [U]** Conversion and encoding work from a byte slice (for host tests and for `--from-raw` dumps), not only from the live device.
- **CAP-6 [D]** On the tablet, `rm1-llm capture out.png` produces a PNG that matches (pixel-exact) the host conversion of a raw dump taken at the same moment.
- **CAP-7 [D]** Capture + encode takes under 1 s on the tablet (to be measured; adjust once known). Peak extra memory under 20 MB.
- **CAP-8 [U]** If `captures.keep > 0` in config, the last N PNGs are saved to `/home/root/rm1-llm/captures/` with timestamped names, and older ones are deleted. Default 0.
- **CAP-9 [H]** A capture of a page with pen marks, viewed on the dev machine, shows the marks clearly and the text legibly.

## Open questions

- Is the fb ever rotated relative to what the user sees (landscape documents)? If so, do we rotate the PNG upright, or leave it to the model? Check in Phase 0 with a landscape document.
- Double buffering: not in use on the home/settings screens (pan 0,0, second page empty). Still read `yoffset` at capture time (CAP-1) in case a reader view pans.
