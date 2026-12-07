//! Wi-Fi on demand (specs/wifi.md, user 2026-12-09): the reader keeps Wi-Fi off to save battery.
//! A request that finds the radio off switches it on and waits for the server; once the app has
//! had nothing in flight for a while, it switches the radio off again, but only if it was the one
//! that switched it on. Switching is done by the platform (`nmcli radio wifi on|off`); this is the
//! pure part that decides when.

use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Policy {
    /// NET-3: off again after this long with nothing in flight.
    idle: Duration,
    /// NET-4: the radio is on because the app switched it on.
    by_us: bool,
    in_flight: u32,
    idle_since: Option<Instant>,
}

impl Policy {
    pub fn new(idle: Duration) -> Self {
        Policy { idle, by_us: false, in_flight: 0, idle_since: None }
    }

    /// A network job starts. `enabled`: the radio is on now. True: switch it on (NET-1).
    pub fn start(&mut self, enabled: bool) -> bool {
        self.in_flight += 1;
        self.idle_since = None;
        if enabled {
            false
        } else {
            self.by_us = true;
            true
        }
    }

    /// The app switched the radio on (now or earlier): a job should wait until the server answers.
    pub fn switched_on_by_us(&self) -> bool {
        self.by_us
    }

    /// A network job ended (answered, failed or cancelled).
    pub fn finish(&mut self, now: Instant) {
        self.in_flight = self.in_flight.saturating_sub(1);
        if self.in_flight == 0 {
            self.idle_since = Some(now);
        }
    }

    /// Call periodically. True: switch the radio off now (NET-3, NET-4).
    pub fn tick(&mut self, now: Instant) -> bool {
        let quiet = self.in_flight == 0 && self.idle_since.is_some_and(|t| now.duration_since(t) >= self.idle);
        if self.by_us && quiet {
            self.by_us = false;
            self.idle_since = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn net1_net3_on_for_a_request_off_after_two_quiet_minutes() {
        let t0 = Instant::now();
        let mut p = Policy::new(120 * S);
        assert!(p.start(false), "radio off: switch it on");
        assert!(p.switched_on_by_us());
        assert!(!p.tick(t0 + 600 * S), "never off while a request runs");
        p.finish(t0 + 10 * S);
        assert!(!p.tick(t0 + 129 * S));
        // Another request (a follow-up, a lookup) restarts the quiet time.
        assert!(!p.start(true));
        p.finish(t0 + 100 * S);
        assert!(!p.tick(t0 + 219 * S));
        assert!(p.tick(t0 + 220 * S), "off after 2 quiet minutes");
        assert!(!p.tick(t0 + 400 * S), "once");
        assert!(!p.switched_on_by_us());
    }

    #[test]
    fn net4_left_alone_when_the_reader_switched_it_on() {
        let t0 = Instant::now();
        let mut p = Policy::new(120 * S);
        assert!(!p.start(true));
        assert!(!p.switched_on_by_us());
        p.finish(t0);
        assert!(!p.tick(t0 + 3600 * S));
    }

    #[test]
    fn net3_overlapping_jobs() {
        let t0 = Instant::now();
        let mut p = Policy::new(120 * S);
        p.start(false);
        p.start(true);
        p.finish(t0);
        assert!(!p.tick(t0 + 300 * S), "one still running");
        p.finish(t0 + 300 * S);
        assert!(p.tick(t0 + 420 * S));
    }
}
