//! Touch gestures while the panel is up (specs/conversation.md CV-1..3): tap, double-tap, one-finger
//! drag, two-finger pinch. Pure: contacts and time are passed in. Replaces `TapDetector`.

use crate::touch::Contact;
use std::time::{Duration, Instant};

/// Finger movement under this many screen pixels still counts as a tap.
pub const TAP_SLOP: f32 = 30.0;
pub const TAP_MAX: Duration = Duration::from_millis(1000);
/// Second tap must start within this time of the first one ending, and near it.
pub const DOUBLE_TAP_GAP: Duration = Duration::from_millis(400);
pub const DOUBLE_TAP_DIST: f32 = 80.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    Tap { x: f32, y: f32 },
    DoubleTap { x: f32, y: f32 },
    /// A drag or pinch began; `x, y` is where the first finger went down.
    Start { x: f32, y: f32 },
    /// Movement since the last update: the midpoint moved by `dx, dy` and the finger spread
    /// changed by `scale` (1 for one finger) around the new midpoint `mx, my`.
    Move { dx: f32, dy: f32, scale: f32, mx: f32, my: f32 },
    /// All fingers lifted after a drag or pinch.
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Idle,
    /// Finger(s) down, not yet moved past the slop.
    Pending,
    Moving,
}

pub struct Gestures {
    ignore: Vec<i32>,
    mode: Mode,
    down_at: Option<(Instant, f32, f32)>,
    /// Most fingers seen in this gesture (a 2-finger touch that didn't move isn't a tap).
    max_fingers: usize,
    last: Option<(f32, f32, f32)>, // midpoint x, y, spread
    last_fingers: usize,
    last_tap: Option<(Instant, f32, f32)>,
}

impl Gestures {
    /// Contacts already down (the trigger thumbs) are ignored until they lift.
    pub fn new(current: &[Contact]) -> Self {
        Gestures {
            ignore: current.iter().map(|c| c.id).collect(),
            mode: Mode::Idle,
            down_at: None,
            max_fingers: 0,
            last: None,
            last_fingers: 0,
            last_tap: None,
        }
    }

    /// CV-8: leave this contact out (a palm) until it lifts.
    pub fn ignore(&mut self, id: i32) {
        if !self.ignore.contains(&id) {
            self.ignore.push(id);
        }
    }

    pub fn update(&mut self, now: Instant, contacts: &[Contact]) -> Vec<Gesture> {
        self.ignore.retain(|id| contacts.iter().any(|c| c.id == *id));
        let live: Vec<&Contact> = contacts.iter().filter(|c| !self.ignore.contains(&c.id)).collect();
        let mut out = Vec::new();
        if live.is_empty() {
            match self.mode {
                Mode::Moving => out.push(Gesture::End),
                Mode::Pending => {
                    if let Some((t0, x, y)) = self.down_at {
                        if self.max_fingers == 1 && now.duration_since(t0) <= TAP_MAX {
                            let double = self.last_tap.is_some_and(|(t, lx, ly)| {
                                t0.duration_since(t) <= DOUBLE_TAP_GAP && dist(x, y, lx, ly) <= DOUBLE_TAP_DIST
                            });
                            if double {
                                out.push(Gesture::DoubleTap { x, y });
                                self.last_tap = None;
                            } else {
                                out.push(Gesture::Tap { x, y });
                                self.last_tap = Some((now, x, y));
                            }
                        }
                    }
                }
                Mode::Idle => {}
            }
            self.mode = Mode::Idle;
            self.down_at = None;
            self.last = None;
            self.max_fingers = 0;
            return out;
        }
        // Midpoint and spread of the first two fingers.
        let (mx, my, spread) = if live.len() >= 2 {
            let (a, b) = (live[0], live[1]);
            ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0, dist(a.x, a.y, b.x, b.y).max(1.0))
        } else {
            (live[0].x, live[0].y, 0.0)
        };
        if self.mode == Mode::Idle {
            self.mode = Mode::Pending;
            self.down_at = Some((now, live[0].x, live[0].y));
        }
        let fingers_changed = self.last.is_some() && live.len().min(2) != self.last_fingers.min(2);
        self.max_fingers = self.max_fingers.max(live.len());
        if self.mode == Mode::Pending {
            let (_, x0, y0) = self.down_at.unwrap();
            let moved = dist(live[0].x, live[0].y, x0, y0) > TAP_SLOP;
            let pinched = live.len() >= 2 && self.last_fingers >= 2 && self.last.is_some_and(|l| (spread - l.2).abs() > TAP_SLOP);
            if moved || pinched {
                self.mode = Mode::Moving;
                out.push(Gesture::Start { x: x0, y: y0 });
            }
        }
        if self.mode == Mode::Moving {
            if let Some((lx, ly, ls)) = self.last {
                // When a finger is added or lifted the midpoint jumps: re-anchor instead of moving.
                if !fingers_changed {
                    let scale = if spread > 0.0 && ls > 0.0 { spread / ls } else { 1.0 };
                    let (dx, dy) = (mx - lx, my - ly);
                    if dx != 0.0 || dy != 0.0 || scale != 1.0 {
                        out.push(Gesture::Move { dx, dy, scale, mx, my });
                    }
                }
            }
        }
        self.last = Some((mx, my, spread));
        self.last_fingers = live.len();
        out
    }
}

fn dist(x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: i32, x: f32, y: f32) -> Contact {
        Contact { id, x, y, major: 8 }
    }
    fn ms(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn cv1_tap_and_double_tap() {
        let t0 = Instant::now();
        let mut g = Gestures::new(&[]);
        assert!(g.update(t0, &[c(1, 100.0, 100.0)]).is_empty());
        assert_eq!(g.update(ms(t0, 80), &[]), vec![Gesture::Tap { x: 100.0, y: 100.0 }]);
        g.update(ms(t0, 210), &[c(2, 110.0, 105.0)]);
        assert_eq!(g.update(ms(t0, 280), &[]), vec![Gesture::DoubleTap { x: 110.0, y: 105.0 }]);
        // A third quick tap starts over: single tap again.
        g.update(ms(t0, 400), &[c(3, 110.0, 105.0)]);
        assert_eq!(g.update(ms(t0, 450), &[]), vec![Gesture::Tap { x: 110.0, y: 105.0 }]);
        // Too slow for a double: two taps.
        g.update(ms(t0, 1500), &[c(4, 110.0, 105.0)]);
        assert_eq!(g.update(ms(t0, 1550), &[]), vec![Gesture::Tap { x: 110.0, y: 105.0 }]);
    }

    #[test]
    fn cv3_drag_reports_deltas_and_end() {
        let t0 = Instant::now();
        let mut g = Gestures::new(&[]);
        g.update(t0, &[c(1, 100.0, 100.0)]);
        assert!(g.update(ms(t0, 20), &[c(1, 110.0, 100.0)]).is_empty(), "within slop");
        let ev = g.update(ms(t0, 40), &[c(1, 100.0, 160.0)]);
        assert_eq!(ev[0], Gesture::Start { x: 100.0, y: 100.0 });
        assert_eq!(ev[1], Gesture::Move { dx: -10.0, dy: 60.0, scale: 1.0, mx: 100.0, my: 160.0 });
        assert_eq!(g.update(ms(t0, 60), &[]), vec![Gesture::End], "no tap after a drag");
    }

    #[test]
    fn cv3_pinch_reports_scale() {
        let t0 = Instant::now();
        let mut g = Gestures::new(&[]);
        g.update(t0, &[c(1, 400.0, 400.0)]);
        g.update(ms(t0, 10), &[c(1, 400.0, 400.0), c(2, 500.0, 400.0)]);
        let ev = g.update(ms(t0, 30), &[c(1, 350.0, 400.0), c(2, 550.0, 400.0)]);
        assert_eq!(ev[0], Gesture::Start { x: 400.0, y: 400.0 });
        assert_eq!(ev[1], Gesture::Move { dx: 0.0, dy: 0.0, scale: 2.0, mx: 450.0, my: 400.0 });
        // Lifting one finger re-anchors (no jump), and a two-finger touch is never a tap.
        assert!(g.update(ms(t0, 50), &[c(2, 550.0, 400.0)]).is_empty());
        assert_eq!(g.update(ms(t0, 70), &[]), vec![Gesture::End]);
        g.update(ms(t0, 100), &[c(3, 400.0, 400.0), c(4, 500.0, 400.0)]);
        assert!(g.update(ms(t0, 150), &[]).is_empty());
    }

    #[test]
    fn cv1_trigger_thumbs_are_ignored() {
        let t0 = Instant::now();
        let thumbs = [c(1, 50.0, 50.0), c(2, 1350.0, 1820.0)];
        let mut g = Gestures::new(&thumbs);
        assert!(g.update(t0, &thumbs).is_empty());
        assert!(g.update(ms(t0, 50), &[]).is_empty(), "lifting the thumbs is not a tap");
        g.update(ms(t0, 500), &[c(3, 700.0, 300.0)]);
        assert_eq!(g.update(ms(t0, 560), &[]), vec![Gesture::Tap { x: 700.0, y: 300.0 }]);
    }

    /// Real recordings from the tablet (tests/fixtures/input/): evtest text → MtTracker → Gestures.
    mod recorded {
        use super::*;
        use crate::touch::{MtTracker, TouchMap};
        use std::io::Read;

        fn replay(from_s: f64, to_s: f64) -> Vec<(f64, Gesture)> {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/input/touch_palm_drag_pinch_doubletap.evtest.gz");
            let mut text = String::new();
            flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
            let map = TouchMap { x_max: 767, y_max: 1023, width: 1404, height: 1872 };
            let mut mt = MtTracker::new(map);
            let mut g = Gestures::new(&[]);
            let base = Instant::now();
            let mut t_first = None;
            let mut out = Vec::new();
            for line in text.lines() {
                let Some(rest) = line.strip_prefix("Event: time ") else { continue };
                let t: f64 = rest.split(',').next().unwrap().parse().unwrap();
                let t_rel = t - *t_first.get_or_insert(t);
                let (ty, code, value) = if rest.contains("SYN_REPORT") {
                    (0u16, 0u16, 0i32)
                } else {
                    let num = |key: &str| -> i64 {
                        let i = rest.find(key).unwrap() + key.len();
                        rest[i..].split(|ch: char| ch == ' ' || ch == ',').next().unwrap().parse().unwrap()
                    };
                    (num("type ") as u16, num("code ") as u16, num("value ") as i32)
                };
                if let Some(contacts) = mt.feed(ty, code, value) {
                    if t_rel < from_s || t_rel > to_s {
                        continue;
                    }
                    let now = base + Duration::from_secs_f64(t_rel);
                    for ev in g.update(now, &contacts) {
                        out.push((t_rel, ev));
                    }
                }
            }
            out
        }

        #[test]
        fn cv3_recorded_drags_pan_downwards() {
            let ev = replay(110.0, 119.0);
            let starts = ev.iter().filter(|(_, e)| matches!(e, Gesture::Start { .. })).count();
            let ends = ev.iter().filter(|(_, e)| *e == Gesture::End).count();
            assert_eq!((starts, ends), (2, 2), "two drags: {ev:?}");
            let dy: f32 = ev.iter().filter_map(|(_, e)| if let Gesture::Move { dy, .. } = e { Some(*dy) } else { None }).sum();
            assert!(dy.abs() > 500.0, "fingers travelled far vertically: {dy}");
            assert!(!ev.iter().any(|(_, e)| matches!(e, Gesture::Tap { .. })), "drags are not taps");
        }

        #[test]
        fn cv3_recorded_pinches_zoom_both_ways() {
            let ev = replay(123.0, 163.0);
            let scales: Vec<f32> = ev.iter().filter_map(|(_, e)| if let Gesture::Move { scale, .. } = e { Some(*scale) } else { None }).collect();
            let total_in: f32 = scales.iter().filter(|s| **s > 1.0).map(|s| s.ln()).sum();
            let total_out: f32 = scales.iter().filter(|s| **s < 1.0).map(|s| s.ln()).sum();
            assert!(total_in > 0.5 && total_out < -0.5, "zoomed in ({total_in}) and out ({total_out})");
            assert!(scales.iter().all(|s| *s > 0.5 && *s < 2.0), "no jumps between frames: {scales:?}");
        }

        #[test]
        fn cv3_recorded_double_tap() {
            let ev = replay(166.0, 169.0);
            assert!(ev.iter().any(|(_, e)| matches!(e, Gesture::DoubleTap { .. })), "{ev:?}");
        }
    }
}
