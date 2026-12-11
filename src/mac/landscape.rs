//! MAC-17: the landscape arrangement (the view 1872 × 1404): the Mac's box at the top left, big
//! enough for a 512 × 342 Mac at 3×; under it the status line and the whole keyboard, small
//! (pen-sized, like a Kindle DX's); down the right, a column with the bar's buttons, the action
//! keys and the arrows (finger-sized, by the right thumb). Both boards at once: no Keys/Pad.

use super::layout::{ACTIONS, ARROWS, BarButton, GAP, Layout, Spec, keyboard_keys};
use super::rotate::Orientation;
use super::viewport::Viewport;
use crate::panel::Rect;

/// The right column's width.
const COLUMN: u32 = 288;
/// The keyboard's gap: tighter than portrait's, to leave the keys room.
const KEY_GAP: u32 = 6;
/// The status line's height.
const STATUS_H: u32 = 52;

pub(super) fn layout(spec: &Spec) -> Layout {
    let (sw, sh) = spec.screen;
    let col = Rect { x: sw - GAP - COLUMN, y: GAP, w: COLUMN, h: sh - 2 * GAP };
    // The Mac's box: the left part, 3 × 342 high (or what's left over the keys, if less).
    let mac_w = col.x - 2 * GAP;
    let mac_h = (spec.mac_size.1 * 3).min(sh * 3 / 4);
    let area = Rect { x: GAP, y: GAP, w: mac_w, h: mac_h };
    let under = area.y + area.h + GAP;
    let status = Rect { x: GAP * 2, y: under, w: mac_w - 2 * GAP, h: STATUS_H };
    let board = Rect { x: 0, y: under + STATUS_H, w: col.x - GAP, h: sh - under - STATUS_H };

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
    let actions = Rect { x: col.x, y: col.y + buttons_h + GAP, w: COLUMN, h: arrows_y - GAP - (col.y + buttons_h + GAP) };
    let ah = actions.h / 4;
    for (i, k) in ACTIONS.iter().enumerate() {
        let (c, r) = (i as u32 % 2, i as u32 / 2);
        keys.push((*k, Rect { x: actions.x + c * (half + GAP), y: actions.y + r * ah, w: half, h: ah - GAP }));
    }
    keys.extend(keyboard_keys(board, KEY_GAP));

    let rule_x = col.x - GAP / 2 - 2;
    Layout {
        screen: (sw, sh),
        orientation: Orientation::Landscape,
        view: Viewport::new(area, spec.mac_size, spec.zoom),
        status,
        rules: vec![Rect { x: rule_x, y: 0, w: 4, h: sh }, Rect { x: 0, y: under - GAP / 2 - 2, w: rule_x, h: 4 }],
        buttons,
        pad: Rect { x: 0, y: under, w: sw, h: sh - under },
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
        assert_eq!(l.keys.len(), 8 + 8 + 11 * 4 + 6);
        assert!(l.buttons.iter().all(|b| b.0 != BarButton::Board));
        assert_eq!(l.buttons.len(), 5);
        let up = l.keys.iter().find(|k| k.0.label == "↑").unwrap().1;
        assert!(up.w >= 85 && up.h >= 85, "{up:?}");
        let q = l.keys.iter().find(|k| k.0.label == "q").unwrap().1;
        assert!(q.w >= 120 && q.h >= 40, "{q:?}");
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
