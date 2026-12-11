//! MAC-17: the landscape arrangement (the view 1872 × 1404): the Mac's box at the top left, big
//! enough for a 512 × 342 Mac at 3×; under it the whole keyboard, small (pen-sized, like a
//! Kindle DX's) and staggered like a typewriter's; down the right, a column with the bar's
//! buttons, the status, the action keys and the arrows (finger-sized, by the right thumb). Both
//! boards at once: no Keys/Pad.

use super::layout::{ACTIONS, ARROWS, BarButton, GAP, Key, Layout, Spec, key, sticky};
use super::rotate::Orientation;
use super::viewport::Viewport;
use crate::panel::Rect;

/// The right column's width.
const COLUMN: u32 = 288;
/// The keyboard's gap: tighter than portrait's, to leave the keys room.
const KEY_GAP: u32 = 6;
/// The status's height in the column, and its text's size.
const STATUS_H: u32 = 64;
const STATUS_SCALE: f32 = 0.7;

/// The keyboard, staggered like a typewriter's: each row's indent and keys (widths in key
/// units, 12 to a row). The bottom row is taller (`BOTTOM`).
const TYPEWRITER: [(f32, &[(Key, f32)]); 5] = [
    (0.0, &[(key("1", &["Digit1"]), 1.0), (key("2", &["Digit2"]), 1.0), (key("3", &["Digit3"]), 1.0), (key("4", &["Digit4"]), 1.0),
            (key("5", &["Digit5"]), 1.0), (key("6", &["Digit6"]), 1.0), (key("7", &["Digit7"]), 1.0), (key("8", &["Digit8"]), 1.0),
            (key("9", &["Digit9"]), 1.0), (key("0", &["Digit0"]), 1.0), (key("-", &["Minus"]), 1.0), (key("=", &["Equal"]), 1.0)]),
    (0.5, &[(key("q", &["KeyQ"]), 1.0), (key("w", &["KeyW"]), 1.0), (key("e", &["KeyE"]), 1.0), (key("r", &["KeyR"]), 1.0),
            (key("t", &["KeyT"]), 1.0), (key("y", &["KeyY"]), 1.0), (key("u", &["KeyU"]), 1.0), (key("i", &["KeyI"]), 1.0),
            (key("o", &["KeyO"]), 1.0), (key("p", &["KeyP"]), 1.0), (key("Del", &["Backspace"]), 1.5)]),
    (0.75, &[(key("a", &["KeyA"]), 1.0), (key("s", &["KeyS"]), 1.0), (key("d", &["KeyD"]), 1.0), (key("f", &["KeyF"]), 1.0),
             (key("g", &["KeyG"]), 1.0), (key("h", &["KeyH"]), 1.0), (key("j", &["KeyJ"]), 1.0), (key("k", &["KeyK"]), 1.0),
             (key("l", &["KeyL"]), 1.0), (key(";", &["Semicolon"]), 1.0), (key("Ret", &["Enter"]), 1.25)]),
    (0.0, &[(sticky("Shift", &["Shift"]), 1.25), (key("z", &["KeyZ"]), 1.0), (key("x", &["KeyX"]), 1.0), (key("c", &["KeyC"]), 1.0),
            (key("v", &["KeyV"]), 1.0), (key("b", &["KeyB"]), 1.0), (key("n", &["KeyN"]), 1.0), (key("m", &["KeyM"]), 1.0),
            (key(",", &["Comma"]), 1.0), (key(".", &["Period"]), 1.0), (key("/", &["Slash"]), 1.0), (key("'", &["Quote"]), 0.75)]),
    (0.0, &[(sticky("Cmd", &["Meta"]), 1.5), (sticky("Option", &["Alt"]), 1.5), (sticky("Ctrl", &["Control"]), 1.5),
            (key("Space", &["Space"]), 4.5), (key("Esc", &["Escape"]), 1.5), (key("Tab", &["Tab"]), 1.5)]),
];
/// The bottom row's height, in rows.
const BOTTOM: f32 = 1.5;

/// The typewriter keyboard in `area`, `gap` between keys and round the edge.
fn typewriter_keys(area: Rect, gap: u32) -> Vec<(Key, Rect)> {
    let unit = (area.w - 2 * gap) as f32 / 12.0;
    let rows = TYPEWRITER.len() as f32 - 1.0 + BOTTOM;
    let rh = (area.h - 2 * gap) as f32 / rows;
    let mut out = Vec::new();
    let mut y = (area.y + gap) as f32;
    for (r, &(indent, row)) in TYPEWRITER.iter().enumerate() {
        let h = if r + 1 == TYPEWRITER.len() { rh * BOTTOM } else { rh };
        let mut x = area.x as f32 + gap as f32 + unit * indent;
        for &(k, wide) in row {
            out.push((k, Rect { x: x as u32, y: y as u32, w: (unit * wide) as u32 - gap, h: h as u32 - gap }));
            x += unit * wide;
        }
        y += h;
    }
    out
}

pub(super) fn layout(spec: &Spec) -> Layout {
    let (sw, sh) = spec.screen;
    let col = Rect { x: sw - GAP - COLUMN, y: GAP, w: COLUMN, h: sh - 2 * GAP };
    // The Mac's box: the left part, 3 × 342 high (or what's left over the keys, if less).
    let mac_w = col.x - 2 * GAP;
    let mac_h = (spec.mac_size.1 * 3).min(sh * 3 / 4);
    let area = Rect { x: GAP, y: GAP, w: mac_w, h: mac_h };
    let under = area.y + area.h + GAP;
    let board = Rect { x: 0, y: under, w: col.x - GAP, h: sh - under };

    // The column: the bar's buttons two to a row (Close at the top right), then the action keys,
    // then the arrows at the bottom.
    let icon = spec.icon;
    let half = (COLUMN - GAP) / 2;
    let mut buttons = Vec::new();
    let others: Vec<BarButton> = spec.buttons.iter().copied().filter(|&b| b != BarButton::Close && b != BarButton::Board).collect();
    // Slot 0 (top right) is Close; the rest fill rows of two, right to left.
    let slot = |n: u32| (col.x + (1 - n % 2) * (half + GAP), col.y + n / 2 * (icon + GAP));
    let (cx, cy) = slot(0);
    buttons.push((BarButton::Close, Rect { x: cx + (half - icon) / 2, y: cy, w: icon, h: icon }));
    for (i, &b) in others.iter().enumerate() {
        let (x, y) = slot(i as u32 + 1);
        buttons.push((b, Rect { x, y, w: half, h: icon }));
    }
    let rows = (others.len() as u32 + 1).div_ceil(2);
    let buttons_h = rows * (icon + GAP);

    let mut keys = Vec::new();
    let cell = COLUMN / 3;
    let arrows_y = col.y + col.h - 3 * cell;
    for (i, k) in ARROWS.iter().enumerate() {
        if let Some(k) = k {
            let (c, r) = (i as u32 % 3, i as u32 / 3);
            keys.push((*k, Rect { x: col.x + c * cell, y: arrows_y + r * cell, w: cell - GAP / 2, h: cell - GAP / 2 }));
        }
    }
    let status = Rect { x: col.x, y: col.y + buttons_h, w: COLUMN, h: STATUS_H };
    let top = status.y + status.h + GAP;
    let actions = Rect { x: col.x, y: top, w: COLUMN, h: arrows_y - GAP - top };
    let ah = actions.h / 4;
    for (i, k) in ACTIONS.iter().enumerate() {
        let (c, r) = (i as u32 % 2, i as u32 / 2);
        keys.push((*k, Rect { x: actions.x + c * (half + GAP), y: actions.y + r * ah, w: half, h: ah - GAP }));
    }
    keys.extend(typewriter_keys(board, KEY_GAP));

    let rule_x = col.x - GAP / 2 - 2;
    Layout {
        screen: (sw, sh),
        orientation: Orientation::Landscape,
        view: Viewport::new(area, spec.mac_size, spec.zoom),
        status,
        status_scale: STATUS_SCALE,
        rules: vec![Rect { x: rule_x, y: 0, w: 4, h: sh }, Rect { x: 0, y: under - GAP / 2 - 2, w: rule_x, h: 4 }],
        buttons,
        pad: Rect { x: 0, y: under, w: sw, h: sh - under },
        write: board,
        keys,
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::{Board, tests::spec};
    use super::*;

    fn land(zoom: u32) -> Layout {
        Layout::new(&Spec { zoom, ..spec((512, 342), (1872, 1404)) }, Orientation::Landscape)
    }

    #[test]
    fn mac17_three_times_fits_whole_with_both_boards_and_the_buttons() {
        let l = land(3);
        assert!(l.view.whole());
        assert_eq!(l.view.shown(), Rect { x: 16, y: 16, w: 1536, h: 1026 });
        let all: Vec<Rect> = l.keys.iter().map(|k| k.1).chain(l.buttons.iter().map(|b| b.1)).chain([l.status, l.view.area]).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.x + a.w <= 1872 && a.y + a.h <= 1404, "{a:?} off the view");
            for b in &all[i + 1..] {
                let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{a:?} overlaps {b:?}");
            }
        }
        // Every key of both boards, no Keys/Pad button; the arrows finger-sized, the keyboard
        // pen-sized.
        assert_eq!(l.keys.len(), 8 + 8 + 12 + 11 + 11 + 12 + 6);
        assert!(l.buttons.iter().all(|b| b.0 != BarButton::Board));
        assert_eq!(l.buttons.len(), 6);
        let up = l.keys.iter().find(|k| k.0.label == "↑").unwrap().1;
        assert!(up.w >= 85 && up.h >= 85, "{up:?}");
        let q = l.keys.iter().find(|k| k.0.label == "q").unwrap().1;
        assert!(q.w >= 120 && q.h >= 50, "{q:?}");
        // Staggered like a typewriter's: 1, q, a step right; the bottom row taller.
        let at = |s: &str| l.keys.iter().find(|k| k.0.label == s && k.1.x < l.rules[0].x).unwrap().1;
        assert!(at("1").x < q.x && q.x < at("a").x && at("Shift").x < at("1").x + 1, "{:?} {q:?} {:?}", at("1"), at("a"));
        assert!(at("z").x > at("a").x);
        assert!(at("Cmd").h as f32 >= q.h as f32 * 1.4, "{:?}", at("Cmd"));
        // The keyboard's keys left of the column's rule.
        assert!(l.keys.iter().all(|k| k.1.x + k.1.w <= l.rules[0].x || k.1.x > l.rules[0].x));
        // Switching boards changes nothing here.
        let mut m = l.clone();
        m.set_board(Board::Keyboard);
        assert_eq!(m.keys, l.keys);
    }

    #[test]
    fn mac17_two_and_four_times() {
        assert_eq!(land(2).view.shown(), Rect { x: 16 + (1536 - 1024) / 2, y: 16 + (1026 - 684) / 2, w: 1024, h: 684 });
        assert_eq!(land(4).view.window(), Rect { x: 0, y: 0, w: 384, h: 256 });
    }
}
