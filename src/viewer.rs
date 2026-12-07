//! Page view: a pan/zoom window onto the screen snapshot (specs/conversation.md CV-3..5).
//! Pure: works on 8-bit grey buffers; the device layer converts and draws.

use crate::capture::Geometry;

/// Grey of an RGB565 pixel, with the same weights as the capture (`capture::rgb565_to_g4`).
/// xochitl's greys aren't exact (e.g. R18 G33 B16): green alone put some pixels one 4-bit
/// level off in the page view (seen in e2e, 2026-12-06).
fn luma8(px: u16) -> u8 {
    let r5 = ((px >> 11) & 0x1f) as u32;
    let g6 = ((px >> 5) & 0x3f) as u32;
    let b5 = (px & 0x1f) as u32;
    let (r8, g8, b8) = ((r5 << 3) | (r5 >> 2), (g6 << 2) | (g6 >> 4), (b5 << 3) | (b5 >> 2));
    ((299 * r8 + 587 * g8 + 114 * b8 + 500) / 1000) as u8
}

/// The snapshot as 8-bit grey (0 = black, 255 = white), `width × height`, no row padding.
pub fn snapshot_gray(raw: &[u8], g: &Geometry) -> Vec<u8> {
    let (w, h, stride) = (g.width as usize, g.height as usize, g.stride as usize);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = &raw[y * stride..y * stride + w * 2];
        for px in row.chunks_exact(2) {
            out.push(luma8(u16::from_le_bytes([px[0], px[1]])));
        }
    }
    out
}

/// Which part of the page is shown: `zoom` (1 = page pixels 1:1) and the page point at the
/// centre of the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewPos {
    pub zoom: f32,
    pub cx: f32,
    pub cy: f32,
}

pub const MIN_ZOOM: f32 = 1.0;
pub const MAX_ZOOM: f32 = 4.0;

impl ViewPos {
    /// CV-3: keep zoom in range and the view inside the page.
    pub fn clamped(self, page_w: u32, page_h: u32, view_w: u32, view_h: u32) -> ViewPos {
        let zoom = self.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let clamp_axis = |c: f32, page: u32, view: u32| {
            let half = view as f32 / zoom / 2.0;
            if half * 2.0 >= page as f32 { page as f32 / 2.0 } else { c.clamp(half, page as f32 - half) }
        };
        ViewPos { zoom, cx: clamp_axis(self.cx, page_w, view_w), cy: clamp_axis(self.cy, page_h, view_h) }
    }
}

/// Render `view_w × view_h` grey pixels of `page` (`page_w` wide) at `pos`, bilinear.
pub fn render(page: &[u8], page_w: u32, page_h: u32, pos: ViewPos, view_w: u32, view_h: u32) -> Vec<u8> {
    let (pw, ph) = (page_w as i32, page_h as i32);
    let mut out = vec![255u8; view_w as usize * view_h as usize];
    // Fixed point, 16 fractional bits: page coordinate of view pixel (0, 0) and the step per pixel.
    let step = (65536.0 / pos.zoom) as i64;
    // Sample at pixel centres: view pixel v covers page [x, x + 1/zoom), centre at x + 0.5/zoom,
    // and page pixel i has its centre at i + 0.5.
    let start = |c: f32, view: u32| c - view as f32 / pos.zoom / 2.0 + 0.5 / pos.zoom - 0.5;
    // CV-5: at 1× snap to whole page pixels, so the view is as sharp as the page itself (a drag
    // rarely moves a whole number of pixels; bilinear would blur every edge).
    let snap = |v: f32| if (pos.zoom - 1.0).abs() < 1e-3 { v.round() } else { v };
    let x0 = (snap(start(pos.cx, view_w)) * 65536.0).floor() as i64;
    let y0 = (snap(start(pos.cy, view_h)) * 65536.0).floor() as i64;
    let get = |x: i32, y: i32| page[(y.clamp(0, ph - 1) * pw + x.clamp(0, pw - 1)) as usize] as i64;
    for vy in 0..view_h as i64 {
        let fy = y0 + vy * step;
        let (iy, wy) = ((fy >> 16) as i32, fy & 0xffff);
        let row = &mut out[vy as usize * view_w as usize..(vy as usize + 1) * view_w as usize];
        if iy < -1 || iy >= ph {
            continue;
        }
        let mut fx = x0;
        for px in row.iter_mut() {
            let (ix, wx) = ((fx >> 16) as i32, fx & 0xffff);
            if ix >= -1 && ix < pw {
                let top = get(ix, iy) * (65536 - wx) + get(ix + 1, iy) * wx;
                let bot = get(ix, iy + 1) * (65536 - wx) + get(ix + 1, iy + 1) * wx;
                *px = (((top >> 16) * (65536 - wy) + (bot >> 16) * wy) >> 16) as u8;
            }
            fx += step;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).map(move |x| ((x + y) % 256) as u8)).collect()
    }

    #[test]
    fn cv3_zoom_1_is_identity_crop() {
        let page = gradient(100, 80);
        let pos = ViewPos { zoom: 1.0, cx: 50.0, cy: 40.0 };
        assert_eq!(render(&page, 100, 80, pos, 100, 80), page);
        // Top half of the page in a 100×40 view.
        let top = render(&page, 100, 80, ViewPos { zoom: 1.0, cx: 50.0, cy: 20.0 }, 100, 40);
        assert_eq!(top, page[..100 * 40]);
    }

    #[test]
    fn cv5_zoom_1_snaps_to_whole_pixels() {
        let page = gradient(100, 80);
        let v = render(&page, 100, 80, ViewPos { zoom: 1.0, cx: 50.4, cy: 30.3 }, 100, 40);
        assert_eq!(v, page[10 * 100..50 * 100], "rows 10..50, unblurred");
    }

    #[test]
    fn cv3_zoom_2_doubles_pixels() {
        let mut page = vec![255u8; 10 * 10];
        page[5 * 10 + 5] = 0;
        // Centre on the black pixel's centre at 2×: it covers a 2×2 block in the middle.
        let v = render(&page, 10, 10, ViewPos { zoom: 2.0, cx: 5.5, cy: 5.5 }, 10, 10);
        let dark: Vec<(usize, usize)> = (0..100).filter(|i| v[*i] < 128).map(|i| (i % 10, i / 10)).collect();
        assert!(dark.contains(&(4, 4)) && dark.contains(&(5, 5)), "{dark:?}");
        assert_eq!(dark.len(), 4, "{dark:?}");
    }

    #[test]
    fn cv3_clamped_keeps_view_inside_page() {
        let p = ViewPos { zoom: 9.0, cx: -100.0, cy: 5000.0 }.clamped(1404, 1872, 1404, 936);
        assert_eq!(p.zoom, MAX_ZOOM);
        assert_eq!(p.cx, 1404.0 / 4.0 / 2.0);
        assert_eq!(p.cy, 1872.0 - 936.0 / 4.0 / 2.0);
        // At 1× the width fits exactly: centred; height scrolls between the two halves.
        let p = ViewPos { zoom: 0.5, cx: 0.0, cy: 0.0 }.clamped(1404, 1872, 1404, 936);
        assert_eq!((p.zoom, p.cx, p.cy), (1.0, 702.0, 468.0));
    }

    #[test]
    fn snapshot_gray_skips_padding_and_maps_extremes() {
        let g = Geometry { width: 2, height: 1, stride: 8, yoffset: 0 };
        let raw = [0xff, 0xff, 0x00, 0x00, 0xaa, 0xaa, 0xaa, 0xaa];
        assert_eq!(snapshot_gray(&raw, &g), vec![255, 0]);
    }
}
