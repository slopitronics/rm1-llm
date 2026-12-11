//! MAC-17: which way up the tablet is held in Mac mode, and the one place that turns between
//! the screen (always portrait: the framebuffer, touch and pen) and the upright view the Mac
//! mode is laid out and drawn in.
//!
//! Landscape is the tablet turned a quarter left (counter-clockwise): its right edge is the top,
//! and the hardware buttons are on the right.

use crate::panel::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

impl Orientation {
    pub fn other(self) -> Orientation {
        match self {
            Orientation::Portrait => Orientation::Landscape,
            Orientation::Landscape => Orientation::Portrait,
        }
    }
}

/// The screen (`w × h`, portrait) seen one way up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotation {
    pub screen: (u32, u32),
    pub orientation: Orientation,
}

impl Rotation {
    /// The upright view's size.
    pub fn view_size(&self) -> (u32, u32) {
        let (w, h) = self.screen;
        match self.orientation {
            Orientation::Portrait => (w, h),
            Orientation::Landscape => (h, w),
        }
    }

    /// A screen point (touch, pen) in the view.
    pub fn to_view(&self, x: f32, y: f32) -> (f32, f32) {
        match self.orientation {
            Orientation::Portrait => (x, y),
            Orientation::Landscape => (y, self.screen.0 as f32 - x),
        }
    }

    /// A view rectangle on the screen.
    pub fn to_screen(&self, r: Rect) -> Rect {
        match self.orientation {
            Orientation::Portrait => r,
            Orientation::Landscape => Rect { x: self.screen.0 - (r.y + r.h), y: r.x, w: r.h, h: r.w },
        }
    }

    /// A screen rectangle in the view (the inverse of `to_screen`).
    pub fn to_view_rect(&self, r: Rect) -> Rect {
        match self.orientation {
            Orientation::Portrait => r,
            Orientation::Landscape => Rect { x: r.y, y: self.screen.0 - (r.x + r.w), w: r.h, h: r.w },
        }
    }

    /// Grey pixels of view rectangle `r` (row by row, `r.w` wide), as they go on the screen
    /// (in `to_screen(r)`).
    pub fn pixels_to_screen(&self, r: Rect, px: Vec<u8>) -> Vec<u8> {
        match self.orientation {
            Orientation::Portrait => px,
            Orientation::Landscape => {
                // Screen pixel (sx, sy) of the rotated rectangle shows view pixel
                // (vx, vy) = (sy, h - 1 - sx), in the rectangle's own coordinates.
                let (w, h) = (r.w as usize, r.h as usize);
                let mut out = vec![0u8; w * h];
                for vy in 0..h {
                    let sx = h - 1 - vy;
                    for vx in 0..w {
                        out[vx * h + sx] = px[vy * w + vx];
                    }
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAND: Rotation = Rotation { screen: (1404, 1872), orientation: Orientation::Landscape };

    #[test]
    fn mac17_landscape_turns_a_quarter_left() {
        assert_eq!(LAND.view_size(), (1872, 1404));
        // The screen's top-right corner is the view's top-left; its bottom-left is the view's
        // bottom-right (the hardware buttons are on the right).
        assert_eq!(LAND.to_view(1404.0, 0.0), (0.0, 0.0));
        assert_eq!(LAND.to_view(0.0, 1872.0), (1872.0, 1404.0));
        let r = Rect { x: 100, y: 20, w: 300, h: 40 };
        let s = LAND.to_screen(r);
        assert_eq!(s, Rect { x: 1404 - 60, y: 100, w: 40, h: 300 });
        assert_eq!(LAND.to_view_rect(s), r);
        let p = Rotation { orientation: Orientation::Portrait, ..LAND };
        assert_eq!((p.to_view(5.0, 6.0), p.to_screen(r)), ((5.0, 6.0), r));
    }

    #[test]
    fn mac17_pixels_land_where_touches_map_from() {
        // A 3 × 2 view rectangle with one black pixel: on the screen, the touch at that black
        // pixel's centre maps back to it.
        let r = Rect { x: 10, y: 4, w: 3, h: 2 };
        let mut px = vec![255u8; 6];
        px[3 + 2] = 0; // view (12, 5): row 1, column 2
        let s = LAND.to_screen(r);
        let out = LAND.pixels_to_screen(r, px);
        let i = out.iter().position(|&v| v == 0).unwrap();
        let (sx, sy) = (s.x + (i % s.w as usize) as u32, s.y + (i / s.w as usize) as u32);
        assert_eq!(LAND.to_view(sx as f32 + 0.5, sy as f32 + 0.5), (12.5, 5.5));
    }
}
