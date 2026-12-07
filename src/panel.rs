//! Answer panel layout and rendering into an 8-bit grey image (specs/ui.md UI-1..5).
//! Pure: renders into memory; the device layer copies it to the framebuffer.

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn area(&self) -> usize {
        self.w as usize * self.h as usize
    }
}

pub const BORDER: u32 = 2;

pub struct Panel {
    font: FontVec,
    /// Used for characters the main font lacks (maths symbols: the tablet's Noto Sans has no ∫ ∞ ≤).
    fallback: Option<FontVec>,
    size: f32,
    margin: u32,
    pub rect: Rect,
}

/// What to show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub status: String,
    pub lines: Vec<String>,
}

impl Panel {
    /// UI-1: bottom half of a `width × height` screen.
    pub fn new(font_bytes: Vec<u8>, size: f32, margin: u32, width: u32, height: u32) -> Result<Panel, String> {
        let font = FontVec::try_from_vec(font_bytes).map_err(|e| format!("font: {e}"))?;
        let rect = Rect { x: 0, y: height / 2, w: width, h: height - height / 2 };
        Ok(Panel { font, fallback: None, size, margin, rect })
    }

    pub fn with_fallback(mut self, font_bytes: Vec<u8>) -> Result<Panel, String> {
        self.fallback = Some(FontVec::try_from_vec(font_bytes).map_err(|e| format!("fallback font: {e}"))?);
        Ok(self)
    }

    fn scaled(&self) -> ab_glyph::PxScaleFont<&FontVec> {
        self.font.as_scaled(PxScale::from(self.size))
    }

    /// UI-14: the font to draw `ch` with (index 0 = main, 1 = fallback) and its glyph id.
    fn pick(&self, ch: char) -> (usize, &FontVec, ab_glyph::GlyphId) {
        let id = self.font.glyph_id(ch);
        if id.0 == 0 {
            if let Some(fb) = &self.fallback {
                let fid = fb.glyph_id(ch);
                if fid.0 != 0 {
                    return (1, fb, fid);
                }
            }
        }
        (0, &self.font, id)
    }

    pub fn line_height(&self) -> f32 {
        let s = self.scaled();
        (s.height() + s.line_gap()).ceil().max(1.0)
    }

    /// Width available for text.
    pub fn text_width(&self) -> f32 {
        self.rect.w.saturating_sub(2 * (self.margin + BORDER)) as f32
    }

    /// Lines of answer text per page (one line is reserved for the status line).
    pub fn lines_per_page(&self) -> usize {
        let usable = self.rect.h.saturating_sub(2 * (self.margin + BORDER)) as f32;
        ((usable / self.line_height()) as usize).saturating_sub(1).max(1)
    }

    pub fn measure(&self, text: &str) -> f32 {
        let mut w = 0.0;
        let mut prev = None;
        for ch in text.chars() {
            let (fi, font, id) = self.pick(ch);
            let s = font.as_scaled(PxScale::from(self.size));
            if let Some((pf, p)) = prev {
                if pf == fi {
                    w += s.kern(p, id);
                }
            }
            w += s.h_advance(id);
            prev = Some((fi, id));
        }
        w
    }

    /// Render the whole panel: white, black border, status line, text lines.
    /// Returns `rect.w × rect.h` grey bytes (0 = black, 255 = white).
    pub fn render(&self, view: &View) -> Vec<u8> {
        let (w, h) = (self.rect.w as usize, self.rect.h as usize);
        let mut img = vec![255u8; w * h];
        for y in 0..h {
            for x in 0..w {
                if x < BORDER as usize || y < BORDER as usize || x >= w - BORDER as usize || y >= h - BORDER as usize {
                    img[y * w + x] = 0;
                }
            }
        }
        let left = (self.margin + BORDER) as f32;
        let lh = self.line_height();
        let ascent = self.scaled().ascent();
        let mut baseline = (self.margin + BORDER) as f32 + ascent;
        // Status line in a lighter grey so it reads as secondary.
        self.draw_line(&mut img, w, h, left, baseline, &view.status, 96);
        baseline += lh;
        for line in &view.lines {
            self.draw_line(&mut img, w, h, left, baseline, line, 0);
            baseline += lh;
        }
        self.draw_close(&mut img, w);
        img
    }

    /// Diameter of the round buttons: a little taller than a line of text.
    pub fn icon_size(&self) -> u32 {
        (self.line_height() * 1.3).clamp(56.0, 120.0) as u32
    }

    /// UI-13, CV-2: buttons in the status row, in panel coordinates: close at the top right, hide
    /// to its left.
    pub fn status_buttons(&self) -> [(Icon, Rect); 2] {
        let d = self.icon_size();
        let inset = self.margin.min(24) + BORDER;
        let close = Rect { x: self.rect.w - inset - d, y: inset, w: d, h: d };
        let hide = Rect { x: close.x - d - d / 2, y: inset, w: d, h: d };
        [(Icon::Close, close), (Icon::Hide, hide)]
    }

    /// Close button (x, y, diameter) in panel coordinates.
    pub fn close_button(&self) -> (u32, u32, u32) {
        let r = self.status_buttons()[0].1;
        (r.x, r.y, r.w)
    }

    fn draw_close(&self, img: &mut [u8], w: usize) {
        for (icon, r) in self.status_buttons() {
            draw_icon(img, w, r, icon, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_line(&self, img: &mut [u8], w: usize, h: usize, x: f32, baseline: f32, text: &str, ink: u8) {
        let mut caret = x;
        let mut prev = None;
        for ch in text.chars() {
            let (fi, font, id) = self.pick(ch);
            let s = font.as_scaled(PxScale::from(self.size));
            if let Some((pf, p)) = prev {
                if pf == fi {
                    caret += s.kern(p, id);
                }
            }
            let glyph = id.with_scale_and_position(self.size, point(caret, baseline));
            caret += s.h_advance(id);
            prev = Some((fi, id));
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let b = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let px = b.min.x as i64 + gx as i64;
                let py = b.min.y as i64 + gy as i64;
                if px < 0 || py < 0 || px as usize >= w || py as usize >= h {
                    return;
                }
                let i = py as usize * w + px as usize;
                let v = 255.0 - cov.clamp(0.0, 1.0) * (255.0 - ink as f32);
                img[i] = img[i].min(v as u8);
            });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// Circled X.
    Close,
    /// Circled down chevron: hide the panel.
    Hide,
    /// Circled up chevron: show the panel again.
    Show,
}

/// Draw a round button with `icon` into a grey image `w` pixels wide. `filled` paints the disc
/// white first (for buttons floating over the page).
pub fn draw_icon(img: &mut [u8], w: usize, r: Rect, icon: Icon, filled: bool) {
    let d = r.w.min(r.h) as f32;
    let rad = d / 2.0;
    let (cx, cy) = (r.x as f32 + rad, r.y as f32 + rad);
    let stroke = (d / 12.0).max(4.0);
    let a = rad * 0.45;
    let segs: &[((f32, f32), (f32, f32))] = match icon {
        Icon::Close => &[((-1.0, -1.0), (1.0, 1.0)), ((-1.0, 1.0), (1.0, -1.0))],
        Icon::Hide => &[((-1.0, -0.4), (0.0, 0.5)), ((0.0, 0.5), (1.0, -0.4))],
        Icon::Show => &[((-1.0, 0.4), (0.0, -0.5)), ((0.0, -0.5), (1.0, 0.4))],
    };
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > rad {
                continue;
            }
            let i = y as usize * w + x as usize;
            if i >= img.len() {
                continue;
            }
            let ring = dist >= rad - stroke;
            let glyph = segs.iter().any(|&((x0, y0), (x1, y1))| {
                seg_dist(dx, dy, x0 * a, y0 * a, x1 * a, y1 * a) <= stroke / 2.0
            });
            if ring || glyph {
                img[i] = 0;
            } else if filled {
                img[i] = 255;
            }
        }
    }
}

fn seg_dist(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let (vx, vy) = (x1 - x0, y1 - y0);
    let t = (((px - x0) * vx + (py - y0) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    let (qx, qy) = (x0 + t * vx - px, y0 + t * vy - py);
    (qx * qx + qy * qy).sqrt()
}

/// Rows `[first, last]` that differ between two renders of the same size (UI-6: refresh only
/// what changed). None if identical.
pub fn changed_rows(a: &[u8], b: &[u8], width: usize) -> Option<(usize, usize)> {
    let rows = a.len() / width;
    let differs = |y: usize| a[y * width..(y + 1) * width] != b[y * width..(y + 1) * width];
    let first = (0..rows).find(|&y| differs(y))?;
    let last = (0..rows).rev().find(|&y| differs(y))?;
    Some((first, last))
}

#[cfg(test)]
pub(crate) fn test_font() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fonts/NotoSans.ttf")).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> Panel {
        Panel::new(test_font(), 32.0, 40, 1404, 1872).unwrap()
    }

    #[test]
    fn ui1_geometry_bottom_half() {
        let p = panel();
        assert_eq!(p.rect, Rect { x: 0, y: 936, w: 1404, h: 936 });
        assert!(p.lines_per_page() >= 15 && p.lines_per_page() <= 25, "{}", p.lines_per_page());
    }

    #[test]
    fn ui1_render_border_and_text_ink() {
        let p = panel();
        let img = p.render(&View { status: "thinking…".into(), lines: vec!["Hello world".into()] });
        let w = p.rect.w as usize;
        assert_eq!(img.len(), p.rect.area());
        assert_eq!(img[0], 0, "border");
        assert_eq!(img[w * 100 + 1], 0, "left border");
        assert_eq!(img[w * 100 + 10], 255, "inside is white");
        // Some dark pixels in the text area, none beyond the text's last line.
        let lh = p.line_height() as usize;
        let text_rows = 42..42 + 2 * lh;
        let dark = text_rows.clone().flat_map(|y| (10..w - 10).map(move |x| (x, y))).filter(|&(x, y)| img[y * w + x] < 128).count();
        assert!(dark > 100, "text drawn: {dark}");
        let below = (42 + 3 * lh..p.rect.h as usize - 10).flat_map(|y| (10..w - 10).map(move |x| (x, y))).filter(|&(x, y)| img[y * w + x] < 250).count();
        assert_eq!(below, 0);
    }

    #[test]
    fn ui3_measure_is_monotonic_and_fits() {
        let p = panel();
        assert!(p.measure("abc") < p.measure("abcd"));
        let lines = crate::text::wrap(&"word ".repeat(200), p.text_width(), &|s| p.measure(s));
        assert!(lines.iter().all(|l| p.measure(l) <= p.text_width()));
    }

    #[test]
    fn ui6_changed_rows() {
        let a = vec![0u8; 12];
        let mut b = a.clone();
        assert_eq!(changed_rows(&a, &b, 3), None);
        b[4] = 1;
        b[7] = 1;
        assert_eq!(changed_rows(&a, &b, 3), Some((1, 2)));
    }

    #[test]
    fn ui13_close_button_drawn_top_right() {
        let p = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap();
        let img = p.render(&View::default());
        let (bx, by, d) = p.close_button();
        assert!(bx + d < 1404 && bx > 1200 && by < 40, "top right: {bx},{by},{d}");
        let w = 1404usize;
        let dark = |x: u32, y: u32| img[y as usize * w + x as usize] == 0;
        let (cx, cy) = (bx + d / 2, by + d / 2);
        assert!(dark(cx, cy), "centre of the X");
        assert!(dark(cx, by + 1), "top of the ring");
        assert!(!dark(cx, by + d / 4), "gap between ring and X");
    }

    #[test]
    fn ui14_fallback_font_draws_maths_symbols() {
        let math = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/fonts/NotoSansMath-Regular.ttf")).unwrap();
        let plain = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap();
        let with = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap().with_fallback(math).unwrap();
        // Without the fallback, ∫ and ∞ are the same "missing" box; with it they differ.
        let ink = |p: &Panel, t: &str| p.render(&View { status: String::new(), lines: vec![t.into()] });
        assert_eq!(ink(&plain, "∫"), ink(&plain, "∞"));
        assert_ne!(ink(&with, "∫"), ink(&with, "∞"));
        // Characters the main font has are unchanged by the fallback.
        assert_eq!(ink(&plain, "x² [a, b]"), ink(&with, "x² [a, b]"));
    }
}
