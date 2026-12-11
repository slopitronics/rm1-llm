//! MAC-18: the Mac at 2×, 3× or 4× in a fixed box. What doesn't fit is cropped: the view shows a
//! window of the Mac screen, from its top-left at first (the menu bar stays in sight), and moves
//! when the pointer comes near an edge with more Mac beyond it.

use crate::panel::Rect;

/// The zooms the bar's button goes through.
pub const ZOOMS: [u32; 3] = [2, 3, 4];

/// A pointer this close to an edge of the window (a fraction of its size) moves the window.
const EDGE: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    /// Where the Mac may show (view coordinates).
    pub area: Rect,
    pub mac_size: (u32, u32),
    /// Screen pixels per Mac pixel.
    pub scale: u32,
    /// The Mac pixel at the window's top-left.
    pub origin: (u32, u32),
}

impl Viewport {
    pub fn new(area: Rect, mac_size: (u32, u32), scale: u32) -> Viewport {
        Viewport { area, mac_size, scale: scale.max(1), origin: (0, 0) }
    }

    /// The part of the Mac shown (Mac pixels).
    pub fn window(&self) -> Rect {
        let (mw, mh) = self.mac_size;
        let (w, h) = ((self.area.w / self.scale).min(mw), (self.area.h / self.scale).min(mh));
        Rect { x: self.origin.0.min(mw - w), y: self.origin.1.min(mh - h), w, h }
    }

    /// Where the window is on the view: centred in the area along an axis where it all fits,
    /// from the area's edge where it is cropped.
    pub fn shown(&self) -> Rect {
        let win = self.window();
        let (w, h) = (win.w * self.scale, win.h * self.scale);
        let x = if win.w == self.mac_size.0 { (self.area.w - w) / 2 } else { 0 };
        let y = if win.h == self.mac_size.1 { (self.area.h - h) / 2 } else { 0 };
        Rect { x: self.area.x + x, y: self.area.y + y, w, h }
    }

    /// Is all of the Mac in sight?
    pub fn whole(&self) -> bool {
        let w = self.window();
        (w.w, w.h) == self.mac_size
    }

    /// The Mac pixel under a view point, if it is on the shown Mac.
    pub fn to_mac(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        super::layout::contains(self.shown(), x, y).then(|| self.to_mac_clamped(x, y))
    }

    /// The nearest shown Mac pixel (for a pen that slides off with the button down).
    pub fn to_mac_clamped(&self, x: f32, y: f32) -> (u16, u16) {
        let (s, win, sh) = (self.scale as f32, self.window(), self.shown());
        let mx = ((x - sh.x as f32) / s).clamp(0.0, (win.w - 1) as f32) as u32 + win.x;
        let my = ((y - sh.y as f32) / s).clamp(0.0, (win.h - 1) as f32) as u32 + win.y;
        (mx as u16, my as u16)
    }

    /// The shown part of a Mac rectangle, on the view.
    pub fn on_screen(&self, r: Rect) -> Option<Rect> {
        let (win, sh, s) = (self.window(), self.shown(), self.scale);
        let i = super::intersect(r, win)?;
        Some(Rect { x: sh.x + (i.x - win.x) * s, y: sh.y + (i.y - win.y) * s, w: i.w * s, h: i.h * s })
    }

    /// The Mac rectangle behind a view rectangle (whole Mac pixels, within the window).
    pub fn behind(&self, r: Rect) -> Option<Rect> {
        let (win, sh, s) = (self.window(), self.shown(), self.scale);
        let i = super::intersect(r, sh)?;
        let (x0, y0) = ((i.x - sh.x) / s, (i.y - sh.y) / s);
        let (x1, y1) = ((i.x + i.w - sh.x).div_ceil(s).min(win.w), (i.y + i.h - sh.y).div_ceil(s).min(win.h));
        Some(Rect { x: win.x + x0, y: win.y + y0, w: x1 - x0, h: y1 - y0 })
    }

    /// The pointer is at Mac pixel `p`: if it is near an edge of the window with more Mac
    /// beyond, move the window to centre it there. True if the window moved.
    pub fn follow(&mut self, (px, py): (u16, u16)) -> bool {
        let win = self.window();
        let (mw, mh) = self.mac_size;
        let axis = |p: u32, start: u32, len: u32, total: u32| -> u32 {
            let margin = ((len as f32 * EDGE) as u32).max(1);
            let near_start = p < start + margin && start > 0;
            let near_end = p + margin >= start + len && start + len < total;
            if near_start || near_end { p.saturating_sub(len / 2).min(total - len) } else { start }
        };
        let to = (axis(px as u32, win.x, win.w, mw), axis(py as u32, win.y, win.h, mh));
        let moved = to != (win.x, win.y);
        self.origin = to;
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 16, y: 16, w: 1372, h: 904 };

    #[test]
    fn mac18_two_times_fits_and_is_centred() {
        let v = Viewport::new(AREA, (512, 342), 2);
        assert!(v.whole());
        assert_eq!(v.shown(), Rect { x: 16 + (1372 - 1024) / 2, y: 16 + (904 - 684) / 2, w: 1024, h: 684 });
        assert_eq!(v.to_mac(v.shown().x as f32, v.shown().y as f32), Some((0, 0)));
    }

    #[test]
    fn mac18_four_times_crops_from_the_top_left_and_follows_the_pointer() {
        let mut v = Viewport::new(AREA, (512, 342), 4);
        assert!(!v.whole());
        assert_eq!(v.window(), Rect { x: 0, y: 0, w: 343, h: 226 });
        assert_eq!(v.shown(), Rect { x: 16, y: 16, w: 343 * 4, h: 226 * 4 });
        // In the middle: nothing moves. Near the right edge: the window centres there.
        assert!(!v.follow((150, 100)));
        assert!(v.follow((340, 100)));
        assert_eq!(v.window(), Rect { x: 512 - 343, y: 0, w: 343, h: 226 }, "clamped to the Mac's edge");
        // Mac pixels map through the moved window, and off-window ones aren't shown.
        let sh = v.shown();
        assert_eq!(v.to_mac(sh.x as f32 + 1.0, sh.y as f32 + 1.0), Some((169, 0)));
        assert_eq!(v.on_screen(Rect { x: 0, y: 0, w: 10, h: 10 }), None);
        assert_eq!(v.on_screen(Rect { x: 170, y: 0, w: 1, h: 1 }), Some(Rect { x: 16 + 4, y: 16, w: 4, h: 4 }));
        assert_eq!(v.behind(Rect { x: 18, y: 16, w: 6, h: 3 }), Some(Rect { x: 169, y: 0, w: 2, h: 1 }));
        // Back near the left: it comes back (the menu bar's left end in sight again).
        assert!(v.follow((175, 5)));
        assert_eq!(v.window().x, 175 - 171);
        assert!(v.follow((5, 5)));
        assert_eq!((v.window().x, v.window().y), (0, 0));
    }

    #[test]
    fn mac18_three_times_in_landscape_fits_whole() {
        let v = Viewport::new(Rect { x: 16, y: 16, w: 1536, h: 1026 }, (512, 342), 3);
        assert!(v.whole());
        assert_eq!(v.shown(), Rect { x: 16, y: 16, w: 1536, h: 1026 });
    }
}
