//! Framebuffer → 4-bit grey PNG (specs/capture.md CAP-1..5). Pure functions, no device access.

/// Where the visible picture sits inside a raw framebuffer dump (CAP-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    /// Bytes per row, including padding (`line_length`).
    pub stride: u32,
    /// First visible row (fb pan).
    pub yoffset: u32,
}

impl Geometry {
    /// Bytes needed in a raw buffer to hold every visible row.
    pub fn required_len(&self) -> usize {
        (self.yoffset as usize + self.height as usize) * self.stride as usize
    }
}

/// CAP-3: one RGB565 pixel → 4-bit grey (0 = black, 15 = white).
pub fn rgb565_to_g4(px: u16) -> u8 {
    let r5 = ((px >> 11) & 0x1f) as u32;
    let g6 = ((px >> 5) & 0x3f) as u32;
    let b5 = (px & 0x1f) as u32;
    let r8 = (r5 << 3) | (r5 >> 2);
    let g8 = (g6 << 2) | (g6 >> 4);
    let b8 = (b5 << 3) | (b5 >> 2);
    let y = (299 * r8 + 587 * g8 + 114 * b8) / 1000;
    ((y * 15 + 127) / 255) as u8
}

/// CAP-2/3: convert the visible area of a little-endian RGB565 buffer to one grey byte
/// (0..=15) per pixel, row-major, padding skipped.
pub fn to_gray4(raw: &[u8], g: &Geometry) -> Result<Vec<u8>, String> {
    if raw.len() < g.required_len() {
        return Err(format!("raw buffer too short: {} < {}", raw.len(), g.required_len()));
    }
    if (g.width as usize) * 2 > g.stride as usize {
        return Err(format!("stride {} too small for width {}", g.stride, g.width));
    }
    let mut out = Vec::with_capacity(g.width as usize * g.height as usize);
    for y in 0..g.height as usize {
        let start = (g.yoffset as usize + y) * g.stride as usize;
        let row = &raw[start..start + g.width as usize * 2];
        out.extend(row.chunks_exact(2).map(|p| rgb565_to_g4(u16::from_le_bytes([p[0], p[1]]))));
    }
    Ok(out)
}

/// CAP-4: encode one-byte-per-pixel 4-bit grey as a greyscale PNG with bit depth 4.
pub fn encode_png4(gray: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if gray.len() != width as usize * height as usize {
        return Err("gray buffer size doesn't match width × height".into());
    }
    let row_bytes = (width as usize).div_ceil(2);
    let mut packed = Vec::with_capacity(row_bytes * height as usize);
    for row in gray.chunks_exact(width as usize) {
        for pair in row.chunks(2) {
            let hi = pair[0] & 0x0f;
            let lo = pair.get(1).copied().unwrap_or(0) & 0x0f;
            packed.push((hi << 4) | lo);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Four);
        enc.set_compression(png::Compression::Fast);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&packed).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Convenience: raw framebuffer bytes → PNG bytes.
pub fn raw_to_png(raw: &[u8], g: &Geometry) -> Result<Vec<u8>, String> {
    encode_png4(&to_gray4(raw, g)?, g.width, g.height)
}

/// Decode a greyscale PNG into one byte per pixel, scaled back to 0..=15. Used by tests and
/// by the e2e harness checks.
pub fn decode_png_g4(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut dec = png::Decoder::new(png_bytes);
    dec.set_transformations(png::Transformations::EXPAND);
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    if info.color_type != png::ColorType::Grayscale {
        return Err(format!("not greyscale: {:?}", info.color_type));
    }
    let px: Vec<u8> = match info.bit_depth {
        png::BitDepth::Eight => buf[..info.buffer_size()].iter().map(|v| v / 17).collect(),
        d => return Err(format!("unexpected depth after expand: {d:?}")),
    };
    Ok((info.width, info.height, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom(w: u32, h: u32, stride: u32) -> Geometry {
        Geometry { width: w, height: h, stride, yoffset: 0 }
    }

    #[test]
    fn cap3_white_black_and_monotonic() {
        assert_eq!(rgb565_to_g4(0xffff), 15);
        assert_eq!(rgb565_to_g4(0x0000), 0);
        // Pure grey ramp (r5 = b5 = v, g6 = 2v) must not go down.
        let mut prev = 0;
        for v in 0..32u16 {
            let px = (v << 11) | ((v * 2) << 5) | v;
            let g = rgb565_to_g4(px);
            assert!(g >= prev, "level {v}: {g} < {prev}");
            prev = g;
        }
        assert_eq!(prev, 15);
    }

    #[test]
    fn cap2_padding_is_skipped() {
        // 3 px wide, stride 8 bytes (1 px of padding), 2 rows. Padding is black, picture white.
        let mut raw = vec![0u8; 16];
        for y in 0..2 {
            for x in 0..3 {
                raw[y * 8 + x * 2] = 0xff;
                raw[y * 8 + x * 2 + 1] = 0xff;
            }
        }
        let g = to_gray4(&raw, &geom(3, 2, 8)).unwrap();
        assert_eq!(g, vec![15; 6]);
    }

    #[test]
    fn cap1_yoffset_selects_rows() {
        let mut raw = vec![0u8; 4 * 3]; // 2 px wide, stride 4, 3 rows; row 1 white
        raw[4..8].fill(0xff);
        let g = Geometry { width: 2, height: 1, stride: 4, yoffset: 1 };
        assert_eq!(to_gray4(&raw, &g).unwrap(), vec![15, 15]);
    }

    #[test]
    fn cap1_short_buffer_is_an_error() {
        assert!(to_gray4(&[0; 10], &geom(4, 4, 8)).is_err());
    }

    #[test]
    fn cap4_png_roundtrip_odd_width() {
        let (w, h) = (5, 3);
        let gray: Vec<u8> = (0..w * h).map(|i| (i % 16) as u8).collect();
        let png = encode_png4(&gray, w, h).unwrap();
        let dec = png::Decoder::new(png.as_slice()).read_info().unwrap();
        assert_eq!(dec.info().bit_depth, png::BitDepth::Four);
        assert_eq!(dec.info().color_type, png::ColorType::Grayscale);
        let (dw, dh, px) = decode_png_g4(&png).unwrap();
        assert_eq!((dw, dh), (w, h));
        assert_eq!(px, gray);
    }

    /// CAP-5/CAP-6 (host half): the real tablet dump converts to exactly what the Python
    /// reference converter (tools/fb2png.py) produced.
    #[test]
    fn cap5_real_device_fixture_matches_reference() {
        use std::io::Read;
        let gz = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fb/page_circle.raw.gz"
        ))
        .unwrap();
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(gz.as_slice()).read_to_end(&mut raw).unwrap();
        let g = Geometry { width: 1404, height: 1872, stride: 2816, yoffset: 0 };
        let ours = raw_to_png(&raw, &g).unwrap();
        let (_, _, ours_px) = decode_png_g4(&ours).unwrap();
        let reference = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/pages/page_circle.png"
        ))
        .unwrap();
        let (rw, rh, ref_px) = decode_png_g4(&reference).unwrap();
        assert_eq!((rw, rh), (1404, 1872));
        assert!(ours_px == ref_px, "pixel mismatch with reference conversion");
    }
}
