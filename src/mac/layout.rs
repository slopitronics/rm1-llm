//! Where things are in Mac mode (MAC-2, MAC-7), in the upright view (`rotate`): the shared
//! `Layout` and its queries, the key tables, and the portrait arrangement: the Mac in the top
//! half, a bar of buttons across the top of the bottom half, the keys under it. The landscape
//! arrangement is `landscape.rs`.

use super::rotate::Orientation;
use super::viewport::Viewport;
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

pub(super) const fn key(label: &'static str, sends: &'static [&'static str]) -> Key {
    Key { label, sends, sticky: false }
}

pub(super) const fn sticky(label: &'static str, send: &'static [&'static str]) -> Key {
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
    /// MAC-17: portrait ↔ landscape.
    Turn,
    /// MAC-18: 2× → 3× → 4×.
    Zoom,
    /// MAC-19: write instead of type.
    Write,
}

const UP: &str = "ArrowUp";
const DOWN: &str = "ArrowDown";
const LEFT: &str = "ArrowLeft";
const RIGHT: &str = "ArrowRight";

/// The pad's arrows, a 3 × 3 grid with nothing in the middle.
#[rustfmt::skip]
pub(super) const ARROWS: [Option<Key>; 9] = [
    Some(key("↖", &[UP, LEFT])),   Some(key("↑", &[UP])),   Some(key("↗", &[UP, RIGHT])),
    Some(key("←", &[LEFT])),       None,                    Some(key("→", &[RIGHT])),
    Some(key("↙", &[DOWN, LEFT])), Some(key("↓", &[DOWN])), Some(key("↘", &[DOWN, RIGHT])),
];

/// The pad's action keys, 2 columns × 4 rows.
#[rustfmt::skip]
pub(super) const ACTIONS: [Key; 8] = [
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
pub(super) const GAP: u32 = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The view's size (the screen's, turned).
    pub screen: (u32, u32),
    pub orientation: Orientation,
    /// The Mac's box, zoom and visible window.
    pub view: Viewport,
    /// Where the status text goes, and its size (times the bar's font).
    pub status: Rect,
    pub status_scale: f32,
    /// Black lines between the parts.
    pub rules: Vec<Rect>,
    pub buttons: Vec<(BarButton, Rect)>,
    /// What a change of board repaints, and the keys of the board shown.
    pub pad: Rect,
    /// MAC-19: what the writing area covers (the keys under the bar; landscape: the keyboard).
    pub write: Rect,
    pub keys: Vec<(Key, Rect)>,
}

/// What a layout is made from.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// The view's size.
    pub screen: (u32, u32),
    pub mac_size: (u32, u32),
    /// The round button size (the answer panel's, so the bar looks the same).
    pub icon: u32,
    pub board: Board,
    /// The bar's buttons (Close first).
    pub buttons: Vec<BarButton>,
    pub zoom: u32,
}

impl Layout {
    pub fn new(spec: &Spec, orientation: Orientation) -> Layout {
        match orientation {
            Orientation::Portrait => portrait(spec),
            Orientation::Landscape => super::landscape::layout(spec),
        }
    }

    /// The other board's keys (portrait; landscape shows both).
    pub fn set_board(&mut self, board: Board) {
        if self.orientation == Orientation::Portrait {
            self.keys = match board {
                Board::Pad => pad_keys(self.pad),
                Board::Keyboard => keyboard_keys(self.pad, GAP),
            };
        }
    }

    /// The Mac pixel under a view point, if it is on the shown Mac.
    pub fn to_mac(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        self.view.to_mac(x, y)
    }

    /// The nearest shown Mac pixel (for a pen that slides off the Mac with the button down).
    pub fn to_mac_clamped(&self, x: f32, y: f32) -> (u16, u16) {
        self.view.to_mac_clamped(x, y)
    }

    pub fn key_at(&self, x: f32, y: f32) -> Option<Key> {
        self.keys.iter().find(|(_, r)| contains(*r, x, y)).map(|(k, _)| *k)
    }

    pub fn button_at(&self, x: f32, y: f32) -> Option<BarButton> {
        self.buttons.iter().find(|(_, r)| contains(*r, x, y)).map(|(b, _)| *b)
    }
}

/// Portrait: the Mac in the top half; the bar (status at the left, buttons from the right) and
/// the board shown in the bottom half.
fn portrait(spec: &Spec) -> Layout {
    let (sw, sh) = spec.screen;
    let top_h = sh / 2;
    let area = Rect { x: GAP, y: GAP, w: sw - 2 * GAP, h: top_h - 2 * GAP };
    let bar = Rect { x: 0, y: top_h, w: sw, h: spec.icon + 2 * GAP };
    let icon = spec.icon;
    let close = Rect { x: sw - GAP - icon, y: bar.y + GAP, w: icon, h: icon };
    let text_w = icon * 3 / 2;
    let mut buttons = vec![(BarButton::Close, close)];
    let mut x = close.x - GAP;
    for &b in spec.buttons.iter().filter(|&&b| b != BarButton::Close) {
        x -= GAP + text_w;
        buttons.push((b, Rect { x, w: text_w, ..close }));
    }
    let status = Rect { x: 32, y: bar.y + 4, w: x.saturating_sub(64), h: bar.h - 4 };
    let pad = Rect { x: 0, y: bar.y + bar.h, w: sw, h: sh - bar.y - bar.h };
    let mut l = Layout {
        screen: (sw, sh),
        orientation: Orientation::Portrait,
        view: Viewport::new(area, spec.mac_size, spec.zoom),
        status,
        status_scale: 1.0,
        rules: vec![Rect { h: 4, ..bar }],
        buttons,
        pad,
        write: pad,
        keys: Vec::new(),
    };
    l.set_board(spec.board);
    l
}

pub fn contains(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x as f32 && y >= r.y as f32 && x < (r.x + r.w) as f32 && y < (r.y + r.h) as f32
}

pub(super) fn pad_keys(area: Rect) -> Vec<(Key, Rect)> {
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

/// The keyboard in `area`, `gap` between keys and round the edge.
pub(super) fn keyboard_keys(area: Rect, gap: u32) -> Vec<(Key, Rect)> {
    let mut out = Vec::new();
    let unit = (area.w - 2 * gap) as f32 / 11.0;
    let rh = (area.h - 2 * gap) / KEYBOARD.len() as u32;
    for (r, row) in KEYBOARD.iter().enumerate() {
        let mut x = (area.x + gap) as f32;
        for &(k, wide) in row.iter() {
            let w = (unit * wide) as u32;
            out.push((k, Rect { x: x as u32, y: area.y + gap + r as u32 * rh, w: w - gap, h: rh - gap }));
            x += unit * wide;
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::mac) fn spec(mac_size: (u32, u32), screen: (u32, u32)) -> Spec {
        use BarButton::*;
        Spec { screen, mac_size, icon: 88, board: super::Board::Pad, buttons: vec![Close, Board, Clean, Switch, Zoom, Turn, Write], zoom: 2 }
    }

    fn rm1() -> Layout {
        Layout::new(&spec((512, 342), (1404, 1872)), Orientation::Portrait)
    }

    #[test]
    fn mac2_a_512x342_mac_doubles_in_the_top_half() {
        let l = rm1();
        assert_eq!(l.view.scale, 2);
        assert_eq!(l.view.shown(), Rect { x: 190, y: 126, w: 1024, h: 684 });
        assert_eq!(l.to_mac(190.0, 126.0), Some((0, 0)));
        assert_eq!(l.to_mac(1213.9, 809.9), Some((511, 341)));
        assert_eq!(l.to_mac(189.0, 300.0), None);
        assert_eq!(l.to_mac_clamped(0.0, 2000.0), (0, 341));
        assert_eq!(l.view.on_screen(Rect { x: 10, y: 5, w: 3, h: 2 }), Some(Rect { x: 210, y: 136, w: 6, h: 4 }));
        // A bigger Mac at 2× is cropped, from its top-left.
        let big = Layout::new(&spec((640, 480), (1404, 1872)), Orientation::Portrait);
        assert_eq!(big.view.window(), Rect { x: 0, y: 0, w: 640, h: 452 });
    }

    #[test]
    fn mac7_keys_fit_and_dont_overlap() {
        for board in [Board::Pad, Board::Keyboard] {
            let mut l = rm1();
            l.set_board(board);
            let all: Vec<Rect> = l.keys.iter().map(|k| k.1).chain(l.buttons.iter().map(|b| b.1)).collect();
            for (i, a) in all.iter().enumerate() {
                assert!(a.x + a.w <= 1404 && a.y + a.h <= 1872 && a.y >= 936, "{board:?} {a:?} off the bottom half");
                assert!(a.x >= l.status.x + l.status.w || a.y >= l.status.y + l.status.h, "{a:?} on the status");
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
