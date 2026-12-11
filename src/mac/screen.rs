//! The tablet's copy of the Mac screen (1 bit a pixel), kept up to date from patches, and drawn
//! scaled up by a whole number so its dither patterns stay crisp on e-ink (MAC-2).

use super::proto::Patch;
use crate::panel::Rect;

pub struct MacScreen {
    w: u32,
    h: u32,
    /// One byte a pixel, true = black: simple, and only 175 kB for a 512 × 342 Mac.
    black: Vec<bool>,
}

impl MacScreen {
    /// All white (as the e-ink is before the first frame).
    pub fn new((w, h): (u32, u32)) -> MacScreen {
        MacScreen { w, h, black: vec![false; (w * h) as usize] }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// Copy a patch in; returns the pixels that changed (within the patch), if any.
    pub fn apply(&mut self, p: &Patch) -> Option<Rect> {
        let r = p.rect;
        if r.x + r.w > self.w || r.y + r.h > self.h {
            return None; // checked by the parser against the frame's size; a size change resets
        }
        // (x0, y0, x1, y1) of the changed pixels, inclusive.
        let mut changed: Option<(u32, u32, u32, u32)> = None;
        for y in 0..r.h {
            for x in 0..r.w {
                let v = p.black(x, y);
                let i = ((r.y + y) * self.w + r.x + x) as usize;
                if self.black[i] != v {
                    self.black[i] = v;
                    let (px, py) = (r.x + x, r.y + y);
                    changed = Some(match changed {
                        None => (px, py, px, py),
                        Some((x0, y0, x1, y1)) => (x0.min(px), y0.min(py), x1.max(px), y1.max(py)),
                    });
                }
            }
        }
        changed.map(|(x0, y0, x1, y1)| Rect { x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1 })
    }

    /// Grey (0 black, 255 white) of Mac rectangle `r`, each pixel `scale × scale`.
    pub fn grey(&self, r: Rect, scale: u32) -> Vec<u8> {
        let (ow, s) = ((r.w * scale) as usize, scale as usize);
        let mut out = vec![255u8; ow * (r.h * scale) as usize];
        for y in 0..r.h as usize {
            let src = (r.y as usize + y) * self.w as usize + r.x as usize;
            let row = &mut out[y * s * ow..(y * s + 1) * ow];
            for (x, &b) in self.black[src..src + r.w as usize].iter().enumerate() {
                if b {
                    row[x * s..(x + 1) * s].fill(0);
                }
            }
            for k in 1..s {
                out.copy_within(y * s * ow..(y * s + 1) * ow, (y * s + k) * ow);
            }
        }
        out
    }
}

/// The smallest rectangle holding both (an empty `a` is nothing).
pub fn union(a: Option<Rect>, b: Rect) -> Rect {
    let Some(a) = a else { return b };
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(rect: Rect, black: &[(u32, u32)]) -> Patch {
        let rb = rect.w.div_ceil(8) as usize;
        let mut bits = vec![0u8; rb * rect.h as usize];
        for &(x, y) in black {
            bits[y as usize * rb + (x / 8) as usize] |= 0x80 >> (x % 8);
        }
        Patch { rect, bits }
    }

    #[test]
    fn mac3_apply_reports_only_what_changed() {
        let mut s = MacScreen::new((32, 16));
        let p = patch(Rect { x: 4, y: 2, w: 12, h: 4 }, &[(1, 1), (10, 3)]);
        assert_eq!(s.apply(&p), Some(Rect { x: 5, y: 3, w: 10, h: 3 }));
        assert_eq!(s.apply(&p), None, "the same again changes nothing");
        let clear = patch(Rect { x: 0, y: 0, w: 32, h: 16 }, &[]);
        assert_eq!(s.apply(&clear), Some(Rect { x: 5, y: 3, w: 10, h: 3 }));
    }

    #[test]
    fn mac2_grey_scales_each_pixel_to_a_square() {
        let mut s = MacScreen::new((4, 2));
        s.apply(&patch(Rect { x: 0, y: 0, w: 4, h: 2 }, &[(1, 0), (2, 1)]));
        let g = s.grey(Rect { x: 1, y: 0, w: 2, h: 2 }, 2);
        #[rustfmt::skip]
        assert_eq!(g, vec![
            0, 0, 255, 255,
            0, 0, 255, 255,
            255, 255, 0, 0,
            255, 255, 0, 0,
        ]);
    }

    #[test]
    fn union_of_rects() {
        let a = Rect { x: 2, y: 2, w: 2, h: 2 };
        assert_eq!(union(None, a), a);
        assert_eq!(union(Some(a), Rect { x: 10, y: 0, w: 1, h: 1 }), Rect { x: 2, y: 0, w: 9, h: 4 });
    }
}
