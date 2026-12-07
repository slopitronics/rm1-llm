//! Pen input and ink (specs/conversation.md CV-6..10): Wacom events → pen frames in screen pixels,
//! and drawing strokes into grey or RGB565 buffers. Pure: no device access.

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_ABS: u16 = 3;
pub const BTN_TOOL_PEN: u16 = 320;
pub const BTN_TOOL_RUBBER: u16 = 321;
pub const BTN_TOUCH: u16 = 330;
pub const ABS_X: u16 = 0;
pub const ABS_Y: u16 = 1;

/// Pen digitizer → screen. Measured on rM1 fw 3.28 (C0): the digitizer is landscape; its Y runs
/// along the screen's x, and its X runs up the screen.
#[derive(Debug, Clone, Copy)]
pub struct PenMap {
    pub x_max: i32,
    pub y_max: i32,
    pub width: u32,
    pub height: u32,
}

impl PenMap {
    pub fn to_screen(&self, px: i32, py: i32) -> (f32, f32) {
        let sx = py as f32 * self.width as f32 / (self.y_max + 1) as f32;
        let sy = (self.x_max - px) as f32 * self.height as f32 / (self.x_max + 1) as f32;
        (sx, sy)
    }
}

/// The pen's state after one SYN_REPORT.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenFrame {
    /// Near the screen (hovering or touching). CV-8: touch is a palm while this is true.
    pub in_range: bool,
    /// Tip on the screen (and not the eraser end).
    pub down: bool,
    pub x: f32,
    pub y: f32,
}

pub struct PenTracker {
    map: PenMap,
    pen: bool,
    rubber: bool,
    touch: bool,
    x: i32,
    y: i32,
}

impl PenTracker {
    pub fn new(map: PenMap) -> Self {
        PenTracker { map, pen: false, rubber: false, touch: false, x: 0, y: 0 }
    }

    pub fn feed(&mut self, ev_type: u16, code: u16, value: i32) -> Option<PenFrame> {
        match (ev_type, code) {
            (EV_KEY, BTN_TOOL_PEN) => self.pen = value != 0,
            (EV_KEY, BTN_TOOL_RUBBER) => self.rubber = value != 0,
            (EV_KEY, BTN_TOUCH) => self.touch = value != 0,
            (EV_ABS, ABS_X) => self.x = value,
            (EV_ABS, ABS_Y) => self.y = value,
            (EV_SYN, 0) => {
                let (x, y) = self.map.to_screen(self.x, self.y);
                return Some(PenFrame { in_range: self.pen || self.rubber, down: self.touch && self.pen, x, y });
            }
            _ => {}
        }
        None
    }
}

/// Bounding box of a segment, padded by `pad`, clipped to `w × h`. (x0, y0, x1, y1), exclusive.
pub fn seg_bbox(a: (f32, f32), b: (f32, f32), pad: f32, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = (a.0.min(b.0) - pad).floor().max(0.0) as u32;
    let y0 = (a.1.min(b.1) - pad).floor().max(0.0) as u32;
    let x1 = ((a.0.max(b.0) + pad).ceil() as u32 + 1).min(w);
    let y1 = ((a.1.max(b.1) + pad).ceil() as u32 + 1).min(h);
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
}

fn seg_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let len2 = vx * vx + vy * vy;
    let t = if len2 == 0.0 { 0.0 } else { (((px - a.0) * vx + (py - a.1) * vy) / len2).clamp(0.0, 1.0) };
    let (qx, qy) = (a.0 + t * vx - px, a.1 + t * vy - py);
    (qx * qx + qy * qy).sqrt()
}

/// Call `set(x, y)` for every pixel of a round-capped segment `width` wide, within `w × h`.
pub fn for_segment(a: (f32, f32), b: (f32, f32), width: f32, w: u32, h: u32, mut set: impl FnMut(u32, u32)) {
    let r = width / 2.0;
    let Some((x0, y0, x1, y1)) = seg_bbox(a, b, r, w, h) else { return };
    for y in y0..y1 {
        for x in x0..x1 {
            if seg_dist(x as f32 + 0.5, y as f32 + 0.5, a, b) <= r {
                set(x, y);
            }
        }
    }
}

/// Draw a polyline into a grey image (`w` wide), offset so that point (ox, oy) is pixel (0, 0).
/// Ink only ever darkens.
pub fn draw_stroke(img: &mut [u8], w: u32, pts: &[(f32, f32)], (ox, oy): (f32, f32), width: f32, ink: u8) {
    let h = (img.len() / w as usize) as u32;
    let shifted: Vec<(f32, f32)> = pts.iter().map(|p| (p.0 - ox, p.1 - oy)).collect();
    let segs: Vec<((f32, f32), (f32, f32))> = match shifted.len() {
        0 => return,
        1 => vec![(shifted[0], shifted[0])],
        _ => shifted.windows(2).map(|s| (s[0], s[1])).collect(),
    };
    for (a, b) in segs {
        for_segment(a, b, width, w, h, |x, y| {
            let i = (y * w + x) as usize;
            img[i] = img[i].min(ink);
        });
    }
}

/// Bounding box (x, y, w, h) of strokes, padded, clipped to `w × h`.
pub fn strokes_bbox(strokes: &[Vec<(f32, f32)>], pad: f32, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let pts = strokes.iter().flatten();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    if x0 > x1 {
        return None;
    }
    let (bx0, by0, bx1, by1) = seg_bbox((x0, y0), (x1, y1), pad, w, h)?;
    Some((bx0, by0, bx1 - bx0, by1 - by0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const MAP: PenMap = PenMap { x_max: 20967, y_max: 15725, width: 1404, height: 1872 };

    #[test]
    fn cv9_mapping_orientation() {
        // Digitizer Y → screen x; digitizer X counts up from the screen's bottom.
        let (x, y) = MAP.to_screen(20967, 0);
        assert!(x.abs() < 1.0 && y.abs() < 1.0, "top-left: {x},{y}");
        let (x, y) = MAP.to_screen(0, 15725);
        assert!((x - 1404.0).abs() < 1.0 && (y - 1872.0).abs() < 1.0, "bottom-right: {x},{y}");
    }

    #[test]
    fn cv6_draw_stroke_inks_the_line_only() {
        let mut img = vec![255u8; 100 * 50];
        draw_stroke(&mut img, 100, &[(10.0, 25.0), (90.0, 25.0)], (0.0, 0.0), 4.0, 0);
        assert_eq!(img[25 * 100 + 50], 0);
        assert_eq!(img[10 * 100 + 50], 255);
        // Offset: the same stroke in a 20-px-down window lands 20 px higher.
        let mut img2 = vec![255u8; 100 * 50];
        draw_stroke(&mut img2, 100, &[(10.0, 45.0), (90.0, 45.0)], (0.0, 20.0), 4.0, 0);
        assert_eq!(img, img2);
        // Grey ink never lightens black.
        draw_stroke(&mut img, 100, &[(10.0, 25.0), (90.0, 25.0)], (0.0, 0.0), 8.0, 128);
        assert_eq!(img[25 * 100 + 50], 0);
        assert_eq!(img[22 * 100 + 50], 128);
    }

    /// The real recording (tests/fixtures/input/pen_write_hover_palm.evtest.gz): two written words
    /// and a 7 s hover in between.
    #[test]
    fn cv8_recorded_pen_strokes_and_hover() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/input/pen_write_hover_palm.evtest.gz");
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
        let mut pen = PenTracker::new(MAP);
        let (mut strokes, mut ranges, mut was_down, mut was_in) = (0, 0, false, false);
        let mut hover_frames = 0;
        let mut ys = Vec::new();
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("Event: time ") else { continue };
            let (ty, code, value) = if rest.contains("SYN_REPORT") {
                (0u16, 0u16, 0i32)
            } else {
                let num = |key: &str| -> i64 {
                    let i = rest.find(key).unwrap() + key.len();
                    rest[i..].split(|c: char| c == ' ' || c == ',').next().unwrap().parse().unwrap()
                };
                (num("type ") as u16, num("code ") as u16, num("value ") as i32)
            };
            if let Some(f) = pen.feed(ty, code, value) {
                strokes += (f.down && !was_down) as u32;
                ranges += (f.in_range && !was_in) as u32;
                hover_frames += (f.in_range && !f.down) as u32;
                if f.down {
                    ys.push(f.y);
                }
                was_down = f.down;
                was_in = f.in_range;
            }
        }
        assert_eq!(ranges, 4, "pen came in range 4 times");
        assert_eq!(strokes, 30, "13 + 17 strokes in the two words");
        assert!(hover_frames > 100, "hover is reported while in range");
        // Both words were written in the upper part of the screen.
        assert!(ys.iter().all(|y| *y > 150.0 && *y < 700.0), "{:?}", ys.iter().fold((f32::MAX, f32::MIN), |a, y| (a.0.min(*y), a.1.max(*y))));
    }
}
