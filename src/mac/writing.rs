//! MAC-19: write instead of type. ✎ on the bar turns the keys' place (portrait: the keys under
//! the bar; landscape: the keyboard) into a writing area; Type sends the handwriting to the
//! model to be read, and the text comes back as typed keys. Del, Space and Return stay at hand,
//! held like any key; Clear wipes the writing.

use super::layout::{GAP, Key, contains, key};
use crate::ink;
use crate::panel::Rect;

/// Buttons of the writing area (keys are `Key`s, held as usual).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteButton {
    Clear,
    Type,
}

impl WriteButton {
    pub fn label(self) -> &'static str {
        match self {
            WriteButton::Clear => "Clear",
            WriteButton::Type => "Type",
        }
    }
}

const KEYS: [(Key, u32); 3] = [(key("Del", &["Backspace"]), 1), (key("Space", &["Space"]), 2), (key("Return", &["Enter"]), 1)];

/// Pen width, and the margin round the writing in the image the model reads (as the panel's).
const INK_W: f32 = 4.0;
const INK_PAD: f32 = 24.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Writing {
    /// All of it (what it covers of the keys), the part to write in, its buttons and keys.
    pub area: Rect,
    pub ink: Rect,
    pub buttons: Vec<(WriteButton, Rect)>,
    pub keys: Vec<(Key, Rect)>,
    pub strokes: Vec<Vec<(f32, f32)>>,
    /// Waiting for the model's reading.
    pub reading: bool,
    /// What happened (`Reading your writing…`, `Typed: …`), between Clear and the keys.
    pub note: String,
    pub note_rect: Rect,
}

impl Writing {
    /// In `area`, with buttons `icon` high along its bottom: Clear at the left; Del, Space,
    /// Return and Type at the right.
    pub fn new(area: Rect, icon: u32) -> Writing {
        let unit = icon * 3 / 2;
        let y = area.y + area.h - GAP - icon;
        let ink = Rect { x: area.x + GAP, y: area.y + GAP, w: area.w - 2 * GAP, h: y - GAP - (area.y + GAP) };
        let buttons = vec![
            (WriteButton::Clear, Rect { x: area.x + GAP, y, w: unit, h: icon }),
            (WriteButton::Type, Rect { x: area.x + area.w - GAP - unit, y, w: unit, h: icon }),
        ];
        let mut keys = Vec::new();
        let mut x = area.x + area.w - GAP - unit;
        for &(k, n) in KEYS.iter().rev() {
            let w = unit * n + GAP * (n - 1);
            x -= GAP + w;
            keys.push((k, Rect { x, y, w, h: icon }));
        }
        let note_x = area.x + 2 * GAP + unit;
        let note_rect = Rect { x: note_x, y, w: (x - GAP).saturating_sub(note_x), h: icon };
        Writing { area, ink, buttons, keys, strokes: Vec::new(), reading: false, note: String::new(), note_rect }
    }

    pub fn button_at(&self, x: f32, y: f32) -> Option<WriteButton> {
        self.buttons.iter().find(|b| contains(b.1, x, y)).map(|b| b.0)
    }

    pub fn key_at(&self, x: f32, y: f32) -> Option<Key> {
        self.keys.iter().find(|k| contains(k.1, x, y)).map(|k| k.0)
    }

    /// The pen touched down at `p` (in the writing part): a new stroke.
    pub fn start(&mut self, p: (f32, f32)) -> Rect {
        self.strokes.push(vec![p]);
        dot(p)
    }

    /// The pen moved on to `p`: what of the screen changed.
    pub fn extend(&mut self, p: (f32, f32)) -> Rect {
        let Some(s) = self.strokes.last_mut() else { return dot(p) };
        let a = *s.last().unwrap_or(&p);
        s.push(p);
        super::screen::union(Some(dot(a)), dot(p))
    }

    /// The writing, black on white with a margin, for the model; None if nothing is written.
    pub fn image(&self) -> Option<(Vec<u8>, u32, u32)> {
        let (w, h) = (self.ink.x + self.ink.w, self.ink.y + self.ink.h);
        let (x, y, bw, bh) = ink::strokes_bbox(&self.strokes, INK_PAD, w, h)?;
        let mut img = vec![255u8; (bw * bh) as usize];
        for s in &self.strokes {
            ink::draw_stroke(&mut img, bw, s, (x as f32, y as f32), INK_W, 0);
        }
        Some((img, bw, bh))
    }

    /// Draw the strokes into a grey image of view rectangle `r`.
    pub fn draw(&self, img: &mut [u8], r: Rect) {
        for s in &self.strokes {
            ink::draw_stroke(img, r.w, s, (r.x as f32, r.y as f32), INK_W, 0);
        }
    }
}

/// The pixels a pen point covers (with room for the round ends).
fn dot((x, y): (f32, f32)) -> Rect {
    let r = INK_W + 2.0;
    let (x0, y0) = ((x - r).max(0.0) as u32, (y - r).max(0.0) as u32);
    Rect { x: x0, y: y0, w: (x + r) as u32 + 1 - x0, h: (y + r) as u32 + 1 - y0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac19_writing_area_buttons_keys_and_image() {
        let mut w = Writing::new(Rect { x: 0, y: 1000, w: 1404, h: 872 }, 88);
        // Buttons and keys along the bottom, apart, inside; the writing part above them.
        let all: Vec<Rect> = w.buttons.iter().map(|b| b.1).chain(w.keys.iter().map(|k| k.1)).chain([w.note_rect]).collect();
        assert!(w.note_rect.w >= 300, "{:?}", w.note_rect);
        for (i, a) in all.iter().enumerate() {
            assert!(a.y >= w.ink.y + w.ink.h && a.y + a.h <= 1872 && a.x + a.w <= 1404, "{a:?}");
            for b in &all[i + 1..] {
                assert!(a.x + a.w <= b.x || b.x + b.w <= a.x, "{a:?} {b:?}");
            }
        }
        let space = w.keys.iter().find(|k| k.0.label == "Space").unwrap().1;
        assert_eq!(w.key_at(space.x as f32 + 5.0, space.y as f32 + 5.0).map(|k| k.label), Some("Space"));
        assert_eq!(w.image(), None);
        w.start((100.0, 1100.0));
        let r = w.extend((200.0, 1150.0));
        assert!(contains(r, 100.0, 1100.0) && contains(r, 200.0, 1150.0), "{r:?}");
        let (img, iw, ih) = w.image().unwrap();
        assert_eq!((iw, ih), (100 + 2 * 24 + 1, 50 + 2 * 24 + 1));
        assert!(img.contains(&0) && img[0] == 255);
    }
}
