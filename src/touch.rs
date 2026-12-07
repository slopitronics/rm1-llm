//! Touch: multitouch (protocol B) tracking, touch→screen mapping, the two-thumb hot-corner
//! trigger and tap detection (specs/input.md IN-4, IN-5, IN-8). Pure: time is passed in.

use std::time::{Duration, Instant};

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_ABS: u16 = 3;
pub const SYN_REPORT: u16 = 0;
pub const ABS_MT_SLOT: u16 = 0x2f;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
pub const ABS_MT_TRACKING_ID: u16 = 0x39;
pub const ABS_MT_TOUCH_MAJOR: u16 = 0x30;

/// One finger on the screen, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub id: i32,
    pub x: f32,
    pub y: f32,
    /// Contact size (ABS_MT_TOUCH_MAJOR, raw units). rM1: fingers 4–14, palms 24–48 (IN-9).
    pub major: i32,
}

/// IN-4: touch panel → screen. Measured on rM1 fw 3.28: both axes reversed.
#[derive(Debug, Clone, Copy)]
pub struct TouchMap {
    pub x_max: i32,
    pub y_max: i32,
    pub width: u32,
    pub height: u32,
}

impl TouchMap {
    pub fn to_screen(&self, tx: i32, ty: i32) -> (f32, f32) {
        let sx = (self.x_max - tx) as f32 * self.width as f32 / (self.x_max + 1) as f32;
        let sy = (self.y_max - ty) as f32 * self.height as f32 / (self.y_max + 1) as f32;
        (sx, sy)
    }
}

#[derive(Default, Clone, Copy)]
struct Slot {
    id: Option<i32>,
    x: i32,
    y: i32,
    major: i32,
}

/// Turns raw evdev events into the list of current contacts at each SYN_REPORT.
pub struct MtTracker {
    map: TouchMap,
    slot: usize,
    slots: Vec<Slot>,
}

impl MtTracker {
    pub fn new(map: TouchMap) -> Self {
        MtTracker { map, slot: 0, slots: vec![Slot::default(); 32] }
    }

    /// Feed one event; returns the full contact list when a frame completes.
    pub fn feed(&mut self, ev_type: u16, code: u16, value: i32) -> Option<Vec<Contact>> {
        match (ev_type, code) {
            (EV_ABS, ABS_MT_SLOT) => {
                self.slot = (value.max(0) as usize).min(self.slots.len() - 1);
            }
            (EV_ABS, ABS_MT_TRACKING_ID) => {
                // Position stays from the slot's last report: the kernel omits unchanged values.
                self.slots[self.slot].id = if value < 0 { None } else { Some(value) };
            }
            (EV_ABS, ABS_MT_POSITION_X) => self.slots[self.slot].x = value,
            (EV_ABS, ABS_MT_POSITION_Y) => self.slots[self.slot].y = value,
            (EV_ABS, ABS_MT_TOUCH_MAJOR) => self.slots[self.slot].major = value,
            (EV_SYN, SYN_REPORT) => return Some(self.contacts()),
            _ => {}
        }
        None
    }

    pub fn contacts(&self) -> Vec<Contact> {
        self.slots
            .iter()
            .filter_map(|s| {
                s.id.map(|id| {
                    let (x, y) = self.map.to_screen(s.x, s.y);
                    Contact { id, x, y, major: s.major }
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CornerConfig {
    pub width: u32,
    pub height: u32,
    pub corner_px: f32,
    pub hold: Duration,
    /// Max drift of each thumb from where it landed.
    pub max_drift: f32,
}

impl CornerConfig {
    pub fn new(width: u32, height: u32, corner_px: u32, hold_s: f32) -> Self {
        CornerConfig {
            width,
            height,
            corner_px: corner_px as f32,
            hold: Duration::from_secs_f32(hold_s.max(0.1)),
            max_drift: 60.0,
        }
    }
    fn in_top_left(&self, c: &Contact) -> bool {
        c.x < self.corner_px && c.y < self.corner_px
    }
    fn in_bottom_right(&self, c: &Contact) -> bool {
        c.x >= self.width as f32 - self.corner_px && c.y >= self.height as f32 - self.corner_px
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerEvent {
    /// Both thumbs are down in their boxes: copy the screen now (IN-5a).
    Started,
    /// The hold was abandoned: drop the copy.
    Cancelled,
    /// Held long enough: trigger.
    Fired,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    tl: (i32, f32, f32),
    br: (i32, f32, f32),
    since: Instant,
}

/// IN-5: the two-thumb hot-corner trigger.
pub struct HotCorners {
    cfg: CornerConfig,
    held: Option<Held>,
    /// Contacts that may not start a hold (part of a cancelled or fired hold) until lifted.
    spent: Vec<i32>,
}

impl HotCorners {
    pub fn new(cfg: CornerConfig) -> Self {
        HotCorners { cfg, held: None, spent: Vec::new() }
    }

    pub fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    /// IN-5c: the pen is near: no hold may start, a hold in progress is cancelled, and the
    /// contacts down now (a palm, a resting thumb) must lift before they can start one.
    pub fn block(&mut self, contacts: &[Contact]) -> Option<CornerEvent> {
        self.spent.retain(|id| contacts.iter().any(|c| c.id == *id));
        for c in contacts {
            if !self.spent.contains(&c.id) {
                self.spent.push(c.id);
            }
        }
        self.held.take().map(|_| CornerEvent::Cancelled)
    }

    /// Call on every touch frame.
    pub fn update(&mut self, now: Instant, contacts: &[Contact]) -> Option<CornerEvent> {
        self.spent.retain(|id| contacts.iter().any(|c| c.id == *id));

        if let Some(h) = self.held {
            let find = |id: i32| contacts.iter().find(|c| c.id == id);
            let ok = |(id, x0, y0): (i32, f32, f32), in_box: &dyn Fn(&Contact) -> bool| {
                find(id).is_some_and(|c| {
                    in_box(c) && (c.x - x0).abs() <= self.cfg.max_drift && (c.y - y0).abs() <= self.cfg.max_drift
                })
            };
            let still = contacts.len() == 2
                && ok(h.tl, &|c| self.cfg.in_top_left(c))
                && ok(h.br, &|c| self.cfg.in_bottom_right(c));
            if !still {
                self.held = None;
                self.spent.extend(contacts.iter().map(|c| c.id));
                return Some(CornerEvent::Cancelled);
            }
            return self.tick(now);
        }

        if contacts.len() != 2 || contacts.iter().any(|c| self.spent.contains(&c.id)) {
            return None;
        }
        let tl = contacts.iter().find(|c| self.cfg.in_top_left(c));
        let br = contacts.iter().find(|c| self.cfg.in_bottom_right(c));
        // The thumbs may land in either order, any time apart: the hold starts once both are down.
        let (Some(tl), Some(br)) = (tl, br) else { return None };
        self.held = Some(Held { tl: (tl.id, tl.x, tl.y), br: (br.id, br.x, br.y), since: now });
        Some(CornerEvent::Started)
    }

    /// Call periodically too: a perfectly still thumb may produce no touch events.
    pub fn tick(&mut self, now: Instant) -> Option<CornerEvent> {
        let h = self.held?;
        if now.duration_since(h.since) >= self.cfg.hold {
            self.held = None;
            self.spent.extend([h.tl.0, h.br.0]);
            return Some(CornerEvent::Fired);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: TouchMap = TouchMap { x_max: 767, y_max: 1023, width: 1404, height: 1872 };

    fn c(id: i32, x: f32, y: f32) -> Contact {
        Contact { id, x, y, major: 8 }
    }

    fn corners() -> HotCorners {
        HotCorners::new(CornerConfig::new(1404, 1872, 300, 3.0))
    }

    fn ms(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn in4_mapping_matches_measured_corners() {
        // Recorded on the tablet: thumbs at raw (661,941) and (82,50).
        let (x, y) = MAP.to_screen(661, 941);
        assert!(x < 300.0 && y < 300.0, "top-left: {x},{y}");
        let (x, y) = MAP.to_screen(82, 50);
        assert!(x > 1404.0 - 300.0 && y > 1872.0 - 300.0, "bottom-right: {x},{y}");
        assert_eq!(MAP.to_screen(767, 1023), (0.0, 0.0));
    }

    #[test]
    fn in4_tracker_protocol_b() {
        let mut t = MtTracker::new(MAP);
        let evs = [
            (EV_ABS, ABS_MT_SLOT, 0), (EV_ABS, ABS_MT_TRACKING_ID, 5),
            (EV_ABS, ABS_MT_POSITION_X, 661), (EV_ABS, ABS_MT_POSITION_Y, 941),
            (EV_ABS, ABS_MT_SLOT, 1), (EV_ABS, ABS_MT_TRACKING_ID, 6),
            (EV_ABS, ABS_MT_POSITION_X, 82), (EV_ABS, ABS_MT_POSITION_Y, 50),
        ];
        for (a, b, v) in evs {
            assert!(t.feed(a, b, v).is_none());
        }
        let cs = t.feed(EV_SYN, SYN_REPORT, 0).unwrap();
        assert_eq!(cs.len(), 2);
        // Lift slot 0; a new contact in slot 0 with no position update reuses the old position.
        t.feed(EV_ABS, ABS_MT_SLOT, 0);
        t.feed(EV_ABS, ABS_MT_TRACKING_ID, -1);
        assert_eq!(t.feed(EV_SYN, SYN_REPORT, 0).unwrap().len(), 1);
        t.feed(EV_ABS, ABS_MT_TRACKING_ID, 7);
        let cs = t.feed(EV_SYN, SYN_REPORT, 0).unwrap();
        let new = cs.iter().find(|c| c.id == 7).unwrap();
        assert_eq!((new.x, new.y), MAP.to_screen(661, 941));
    }

    #[test]
    fn in5_hold_fires_after_hold_time() {
        let mut h = corners();
        let t0 = Instant::now();
        assert_eq!(h.update(t0, &[c(1, 200.0, 150.0)]), None);
        assert_eq!(h.update(ms(t0, 100), &[c(1, 200.0, 150.0), c(2, 1250.0, 1780.0)]), Some(CornerEvent::Started));
        assert_eq!(h.update(ms(t0, 2000), &[c(1, 205.0, 150.0), c(2, 1250.0, 1775.0)]), None);
        assert_eq!(h.tick(ms(t0, 3099)), None);
        assert_eq!(h.tick(ms(t0, 3100)), Some(CornerEvent::Fired));
        // Same thumbs still down: no second trigger.
        assert_eq!(h.update(ms(t0, 4000), &[c(1, 205.0, 150.0), c(2, 1250.0, 1775.0)]), None);
        assert_eq!(h.tick(ms(t0, 9000)), None);
    }

    #[test]
    fn in5_lift_cancels() {
        let mut h = corners();
        let t0 = Instant::now();
        h.update(t0, &[c(1, 200.0, 150.0), c(2, 1250.0, 1780.0)]);
        assert_eq!(h.update(ms(t0, 500), &[c(1, 200.0, 150.0)]), Some(CornerEvent::Cancelled));
        assert_eq!(h.tick(ms(t0, 5000)), None);
    }

    #[test]
    fn in5_drift_or_leaving_box_cancels() {
        let mut h = corners();
        let t0 = Instant::now();
        h.update(t0, &[c(1, 200.0, 150.0), c(2, 1250.0, 1780.0)]);
        assert_eq!(h.update(ms(t0, 500), &[c(1, 270.0, 150.0), c(2, 1250.0, 1780.0)]), Some(CornerEvent::Cancelled));
        // Those thumbs can't restart a hold until lifted…
        assert_eq!(h.update(ms(t0, 600), &[c(1, 200.0, 150.0), c(2, 1250.0, 1780.0)]), None);
        // …but new ones can.
        assert_eq!(h.update(ms(t0, 700), &[]), None);
        assert_eq!(h.update(ms(t0, 800), &[c(3, 200.0, 150.0), c(4, 1250.0, 1780.0)]), Some(CornerEvent::Started));
    }

    #[test]
    fn in5_third_finger_cancels() {
        let mut h = corners();
        let t0 = Instant::now();
        h.update(t0, &[c(1, 200.0, 150.0), c(2, 1250.0, 1780.0)]);
        let ev = h.update(ms(t0, 500), &[c(1, 200.0, 150.0), c(2, 1250.0, 1780.0), c(3, 700.0, 900.0)]);
        assert_eq!(ev, Some(CornerEvent::Cancelled));
    }

    #[test]
    fn in5_wrong_corners_dont_start() {
        let mut h = corners();
        let t0 = Instant::now();
        // Top-right + bottom-left.
        assert_eq!(h.update(t0, &[c(1, 1300.0, 100.0), c(2, 100.0, 1800.0)]), None);
    }

    /// IN-5 (user, 2026-12-07): the thumbs may land seconds apart, in either order; the 3 s
    /// count starts when the second one lands.
    #[test]
    fn in5_thumbs_land_any_time_apart() {
        for (first, second) in [(c(1, 200.0, 150.0), c(2, 1250.0, 1780.0)), (c(1, 1250.0, 1780.0), c(2, 200.0, 150.0))] {
            let mut h = corners();
            let t0 = Instant::now();
            assert_eq!(h.update(t0, &[first]), None);
            assert_eq!(h.tick(ms(t0, 2000)), None);
            assert_eq!(h.update(ms(t0, 2500), &[first, second]), Some(CornerEvent::Started));
            assert_eq!(h.tick(ms(t0, 5400)), None, "3 s from the second thumb, not the first");
            assert_eq!(h.tick(ms(t0, 5500)), Some(CornerEvent::Fired));
        }
    }

    /// IN-5c: with the pen near, nothing starts, a hold is cancelled, and the contacts down then
    /// must lift first (a palm resting in a corner while writing).
    #[test]
    fn in5c_pen_near_blocks() {
        let mut h = corners();
        let t0 = Instant::now();
        let (tl, br) = (c(1, 200.0, 150.0), c(2, 1250.0, 1780.0));
        assert_eq!(h.update(t0, &[tl, br]), Some(CornerEvent::Started));
        assert_eq!(h.block(&[tl, br]), Some(CornerEvent::Cancelled));
        assert_eq!(h.update(ms(t0, 2000), &[tl, br]), None, "still down: spent");
        // A resting palm (bottom right) while the pen is near; then a thumb top left.
        let mut h = corners();
        assert_eq!(h.block(&[br]), None);
        assert_eq!(h.update(ms(t0, 3000), &[br, tl]), None);
        // The palm lifts and lands again: now it counts.
        h.update(ms(t0, 4000), &[tl]);
        assert_eq!(h.update(ms(t0, 4500), &[tl, c(3, 1250.0, 1780.0)]), Some(CornerEvent::Started));
    }

    #[test]
    fn in5_measured_thumb_positions_all_start() {
        // Every top-left / bottom-right position recorded in the follow-up test (screen px).
        let tl = [(199.0, 66.0), (313.0, 260.0), (258.0, 93.0), (229.0, 104.0), (272.0, 208.0), (305.0, 168.0), (285.0, 166.0)];
        let br = [(1263.0, 1803.0), (1232.0, 1817.0), (1168.0, 1764.0), (1250.0, 1771.0), (1230.0, 1742.0), (1168.0, 1764.0), (1190.0, 1770.0)];
        for (a, b) in tl.iter().zip(br.iter()) {
            let mut h = HotCorners::new(CornerConfig::new(1404, 1872, 340, 3.0));
            let ev = h.update(Instant::now(), &[c(1, a.0, a.1), c(2, b.0, b.1)]);
            assert_eq!(ev, Some(CornerEvent::Started), "{a:?} {b:?}");
        }
        // With 300 px boxes the (313, 260) press would have been missed.
        let mut h = HotCorners::new(CornerConfig::new(1404, 1872, 300, 3.0));
        assert_eq!(h.update(Instant::now(), &[c(1, 313.0, 260.0), c(2, 1232.0, 1817.0)]), None);
    }
}
