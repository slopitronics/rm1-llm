//! Where things are in Mac mode (MAC-2, MAC-7): the Mac screen in the top half, scaled by a
//! whole number; a bar of buttons across the top of the bottom half; the keys under it.

use crate::panel::Rect;

/// A key on the screen. `sends` are DOM key/code names, held down together while it's pressed
/// (the diagonals press two arrows). A `sticky` key (keyboard modifiers) latches until the
/// next key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub label: &'static str,
    pub sends: &'static [&'static str],
    pub sticky: bool,
}

const fn key(label: &'static str, sends: &'static [&'static str]) -> Key {
    Key { label, sends, sticky: false }
}

const fn sticky(label: &'static str, send: &'static [&'static str]) -> Key {
    Key { label, sends: send, sticky: true }
}

/// MAC-7: the two sets of keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Board {
    /// Arrows (diagonals too) on the left, big action keys on the right: for games.
    Pad,
    /// A small QWERTY keyboard with sticky modifiers: for typing.
    Keyboard,
}

impl Board {
    pub fn other(self) -> Board {
        match self {
            Board::Pad => Board::Keyboard,
            Board::Keyboard => Board::Pad,
        }
    }
}

/// The bar's buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarButton {
    /// Back to the answer panel.
    Close,
    /// The other board.
    Board,
    /// A clean (flashing) refresh of the whole screen: clears e-ink ghosts.
    Clean,
    /// MAC-12: the Mac that runs elsewhere (on the tablet, or over the network).
    Switch,
}

const UP: &str = "ArrowUp";
const DOWN: &str = "ArrowDown";
const LEFT: &str = "ArrowLeft";
const RIGHT: &str = "ArrowRight";

/// The pad's arrows, a 3 × 3 grid with nothing in the middle.
#[rustfmt::skip]
const ARROWS: [Option<Key>; 9] = [
    Some(key("↖", &[UP, LEFT])),   Some(key("↑", &[UP])),   Some(key("↗", &[UP, RIGHT])),
    Some(key("←", &[LEFT])),       None,                    Some(key("→", &[RIGHT])),
    Some(key("↙", &[DOWN, LEFT])), Some(key("↓", &[DOWN])), Some(key("↘", &[DOWN, RIGHT])),
];

/// The pad's action keys, 2 columns × 4 rows.
#[rustfmt::skip]
const ACTIONS: [Key; 8] = [
    key("Shift", &["Shift"]),    key("Space", &["Space"]),
    key("Return", &["Enter"]),   key("Esc", &["Escape"]),
    key("Cmd", &["Meta"]),       key("Option", &["Alt"]),
    key("Ctrl", &["Control"]),   key("Tab", &["Tab"]),
];

/// The keyboard, row by row: each key and its width in key widths (11 a row).
#[rustfmt::skip]
const KEYBOARD: [&[(Key, f32)]; 5] = [
    &[(key("1", &["Digit1"]), 1.0), (key("2", &["Digit2"]), 1.0), (key("3", &["Digit3"]), 1.0), (key("4", &["Digit4"]), 1.0),
      (key("5", &["Digit5"]), 1.0), (key("6", &["Digit6"]), 1.0), (key("7", &["Digit7"]), 1.0), (key("8", &["Digit8"]), 1.0),
      (key("9", &["Digit9"]), 1.0), (key("0", &["Digit0"]), 1.0), (key("-", &["Minus"]), 1.0)],
    &[(key("q", &["KeyQ"]), 1.0), (key("w", &["KeyW"]), 1.0), (key("e", &["KeyE"]), 1.0), (key("r", &["KeyR"]), 1.0),
      (key("t", &["KeyT"]), 1.0), (key("y", &["KeyY"]), 1.0), (key("u", &["KeyU"]), 1.0), (key("i", &["KeyI"]), 1.0),
      (key("o", &["KeyO"]), 1.0), (key("p", &["KeyP"]), 1.0), (key("Del", &["Backspace"]), 1.0)],
    &[(key("a", &["KeyA"]), 1.0), (key("s", &["KeyS"]), 1.0), (key("d", &["KeyD"]), 1.0), (key("f", &["KeyF"]), 1.0),
      (key("g", &["KeyG"]), 1.0), (key("h", &["KeyH"]), 1.0), (key("j", &["KeyJ"]), 1.0), (key("k", &["KeyK"]), 1.0),
      (key("l", &["KeyL"]), 1.0), (key(";", &["Semicolon"]), 1.0), (key("Ret", &["Enter"]), 1.0)],
    &[(sticky("Shift", &["Shift"]), 1.0), (key("z", &["KeyZ"]), 1.0), (key("x", &["KeyX"]), 1.0), (key("c", &["KeyC"]), 1.0),
      (key("v", &["KeyV"]), 1.0), (key("b", &["KeyB"]), 1.0), (key("n", &["KeyN"]), 1.0), (key("m", &["KeyM"]), 1.0),
      (key(",", &["Comma"]), 1.0), (key(".", &["Period"]), 1.0), (key("/", &["Slash"]), 1.0)],
    &[(sticky("Cmd", &["Meta"]), 1.5), (sticky("Option", &["Alt"]), 1.5), (sticky("Ctrl", &["Control"]), 1.5),
      (key("Space", &["Space"]), 4.0), (key("Esc", &["Escape"]), 1.25), (key("Tab", &["Tab"]), 1.25)],
];

/// The hardware buttons while the Mac is up (MAC-6): ← and → are the arrows, home is ↓.
pub fn button_key(code: u16) -> Option<&'static str> {
    match code {
        crate::app::KEY_LEFT => Some(LEFT),
        crate::app::KEY_RIGHT => Some(RIGHT),
        crate::app::KEY_HOME => Some(DOWN),
        _ => None,
    }
}

/// Gap between keys and around the edges.
const GAP: u32 = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub screen: (u32, u32),
    pub mac_size: (u32, u32),
    /// Screen pixels per Mac pixel.
    pub scale: u32,
    /// Where the Mac shows.
    pub mac: Rect,
    /// The bar, and its buttons.
    pub bar: Rect,
    pub buttons: Vec<(BarButton, Rect)>,
    /// The keys' area, and the keys of the board shown.
    pub pad: Rect,
    pub keys: Vec<(Key, Rect)>,
}

impl Layout {
    /// `icon`: the round button size (the answer panel's, so the bar looks the same).
    /// `switch`: a Switch button too.
    pub fn new((sw, sh): (u32, u32), (mw, mh): (u32, u32), icon: u32, board: Board, switch: bool) -> Layout {
        let top_h = sh / 2;
        let scale = ((sw - 2 * GAP) / mw.max(1)).min((top_h - 2 * GAP) / mh.max(1)).max(1);
        let (w, h) = ((mw * scale).min(sw), (mh * scale).min(top_h));
        let mac = Rect { x: (sw - w) / 2, y: (top_h - h) / 2, w, h };
        let bar = Rect { x: 0, y: top_h, w: sw, h: icon + 2 * GAP };
        let close = Rect { x: sw - GAP - icon, y: bar.y + GAP, w: icon, h: icon };
        let text_w = icon * 2;
        let board_b = Rect { x: close.x - GAP * 2 - text_w, w: text_w, ..close };
        let clean = Rect { x: board_b.x - GAP - text_w, ..board_b };
        let mut buttons = vec![(BarButton::Close, close), (BarButton::Board, board_b), (BarButton::Clean, clean)];
        if switch {
            buttons.push((BarButton::Switch, Rect { x: clean.x - GAP * 2 - text_w, ..clean }));
        }
        let pad = Rect { x: 0, y: bar.y + bar.h, w: sw, h: sh - bar.y - bar.h };
        let mut l = Layout {
            screen: (sw, sh),
            mac_size: (mw, mh),
            scale,
            mac,
            bar,
            buttons,
            pad,
            keys: Vec::new(),
        };
        l.set_board(board);
        l
    }

    pub fn set_board(&mut self, board: Board) {
        self.keys = match board {
            Board::Pad => pad_keys(self.pad),
            Board::Keyboard => keyboard_keys(self.pad),
        };
    }

    /// The Mac pixel under a screen point, if it is on the Mac.
    pub fn to_mac(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        let m = self.mac;
        let inside = x >= m.x as f32 && y >= m.y as f32 && x < (m.x + m.w) as f32 && y < (m.y + m.h) as f32;
        inside.then(|| self.to_mac_clamped(x, y))
    }

    /// The nearest Mac pixel (for a pen that slides off the Mac with the button down).
    pub fn to_mac_clamped(&self, x: f32, y: f32) -> (u16, u16) {
        let m = self.mac;
        let s = self.scale as f32;
        let mx = ((x - m.x as f32) / s).clamp(0.0, (self.mac_size.0 - 1) as f32);
        let my = ((y - m.y as f32) / s).clamp(0.0, (self.mac_size.1 - 1) as f32);
        (mx as u16, my as u16)
    }

    /// Mac rectangle → where it is on the screen.
    pub fn on_screen(&self, r: Rect) -> Rect {
        let s = self.scale;
        Rect { x: self.mac.x + r.x * s, y: self.mac.y + r.y * s, w: r.w * s, h: r.h * s }
    }

    pub fn key_at(&self, x: f32, y: f32) -> Option<Key> {
        self.keys.iter().find(|(_, r)| contains(*r, x, y)).map(|(k, _)| *k)
    }

    pub fn button_at(&self, x: f32, y: f32) -> Option<BarButton> {
        self.buttons.iter().find(|(_, r)| contains(*r, x, y)).map(|(b, _)| *b)
    }
}

pub fn contains(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x as f32 && y >= r.y as f32 && x < (r.x + r.w) as f32 && y < (r.y + r.h) as f32
}

fn pad_keys(area: Rect) -> Vec<(Key, Rect)> {
    let mut out = Vec::new();
    // Arrows: square cells, as big as the height allows, at the left.
    let cell = (area.h - 2 * GAP) / 3;
    for (i, k) in ARROWS.iter().enumerate() {
        if let Some(k) = k {
            let (c, r) = (i as u32 % 3, i as u32 / 3);
            out.push((*k, Rect { x: area.x + 2 * GAP + c * cell, y: area.y + GAP + r * cell, w: cell - GAP, h: cell - GAP }));
        }
    }
    // Action keys in what's left at the right.
    let left = area.x + 2 * GAP + 3 * cell + 2 * GAP;
    let (cw, ch) = ((area.x + area.w - 2 * GAP - left) / 2, (area.h - 2 * GAP) / 4);
    for (i, k) in ACTIONS.iter().enumerate() {
        let (c, r) = (i as u32 % 2, i as u32 / 2);
        out.push((*k, Rect { x: left + c * cw, y: area.y + GAP + r * ch, w: cw - GAP, h: ch - GAP }));
    }
    out
}

fn keyboard_keys(area: Rect) -> Vec<(Key, Rect)> {
    let mut out = Vec::new();
    let unit = (area.w - 2 * GAP) as f32 / 11.0;
    let rh = (area.h - 2 * GAP) / KEYBOARD.len() as u32;
    for (r, row) in KEYBOARD.iter().enumerate() {
        let mut x = (area.x + GAP) as f32;
        for &(k, wide) in row.iter() {
            let w = (unit * wide) as u32;
            out.push((k, Rect { x: x as u32, y: area.y + GAP + r as u32 * rh, w: w - GAP, h: rh - GAP }));
            x += unit * wide;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rm1() -> Layout {
        Layout::new((1404, 1872), (512, 342), 88, Board::Pad, true)
    }

    #[test]
    fn mac2_a_512x342_mac_doubles_in_the_top_half() {
        let l = rm1();
        assert_eq!(l.scale, 2);
        assert_eq!(l.mac, Rect { x: 190, y: 126, w: 1024, h: 684 });
        assert_eq!(l.to_mac(190.0, 126.0), Some((0, 0)));
        assert_eq!(l.to_mac(1213.9, 809.9), Some((511, 341)));
        assert_eq!(l.to_mac(189.0, 300.0), None);
        assert_eq!(l.to_mac_clamped(0.0, 2000.0), (0, 341));
        assert_eq!(l.on_screen(Rect { x: 10, y: 5, w: 3, h: 2 }), Rect { x: 210, y: 136, w: 6, h: 4 });
        // A bigger Mac still fits, at 1×.
        assert_eq!(Layout::new((1404, 1872), (640, 480), 88, Board::Pad, false).scale, 1);
    }

    #[test]
    fn mac7_keys_fit_and_dont_overlap() {
        for board in [Board::Pad, Board::Keyboard] {
            let mut l = rm1();
            l.set_board(board);
            let all: Vec<Rect> = l.keys.iter().map(|k| k.1).chain(l.buttons.iter().map(|b| b.1)).collect();
            for (i, a) in all.iter().enumerate() {
                assert!(a.x + a.w <= 1404 && a.y + a.h <= 1872 && a.y >= 936, "{board:?} {a:?} off the bottom half");
                for b in &all[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    assert!(apart, "{board:?}: {a:?} overlaps {b:?}");
                }
            }
        }
        let l = rm1();
        assert_eq!(l.keys.len(), 16);
        // Finger-sized: the smallest key on either board is over 1 cm (~90 px) each way.
        let mut k = rm1();
        k.set_board(Board::Keyboard);
        assert!(l.keys.iter().chain(&k.keys).all(|(_, r)| r.w >= 90 && r.h >= 90));
    }

    #[test]
    fn mac7_find_keys_and_buttons() {
        let l = rm1();
        let up = l.keys.iter().find(|k| k.0.label == "↑").unwrap().1;
        assert_eq!(l.key_at(up.x as f32 + 5.0, up.y as f32 + 5.0).map(|k| k.sends), Some(&["ArrowUp"][..]));
        let close = l.buttons[0].1;
        assert_eq!(l.button_at(close.x as f32 + 1.0, close.y as f32 + 1.0), Some(BarButton::Close));
        assert_eq!(button_key(crate::app::KEY_HOME), Some("ArrowDown"));
    }
}
