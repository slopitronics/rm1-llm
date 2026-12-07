//! The daemon's state machine (specs/app.md APP-1, ui.md, input.md IN-5..9).
//! Hardware is behind `Screen` and `Platform`; tests drive it with fakes.

use crate::capture::Geometry;
use crate::llm::{Image, LlmEvent};
use crate::gesture::{Gesture, Gestures};
use crate::panel::{Icon, Panel, Rect, View, changed_rows, draw_icon};
use crate::text;
use crate::touch::{Contact, CornerConfig, CornerEvent, HotCorners};
use crate::viewer::{self, ViewPos};
use std::time::{Duration, Instant};

pub const KEY_HOME: u16 = 102;
pub const KEY_LEFT: u16 = 105;
pub const KEY_RIGHT: u16 = 106;
pub const KEY_POWER: u16 = 116;

/// Framebuffer access. Pixels are RGB565 little-endian, rows packed (`w * 2` bytes).
pub trait Screen {
    fn size(&self) -> (u32, u32);
    /// Raw copy of the visible screen for sending to the model.
    fn capture(&mut self) -> (Vec<u8>, Geometry);
    fn read_rect(&mut self, r: Rect) -> Vec<u8>;
    fn write_rect(&mut self, r: Rect, rgb565: &[u8]);
    fn refresh(&mut self, r: Rect, full: bool);
    /// CV-4: fastest black-and-white refresh (A2), for redraws while a finger moves.
    fn refresh_fast(&mut self, r: Rect) {
        self.refresh(r, false);
    }
}

/// Everything else the app does to the outside world.
pub trait Platform {
    /// IN-7. `touch` separately, because touch is grabbed only once the thumbs are lifted.
    fn grab_keys_and_pen(&mut self, on: bool);
    fn grab_touch(&mut self, on: bool);
    /// Start a request; its events come back through `App::on_llm` tagged with `id`.
    fn start_request(&mut self, id: u64, image: Image);
    fn cancel_request(&mut self, id: u64);
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub corner_px: u32,
    pub hold_s: f32,
    pub refresh_interval: Duration,
    pub panel_timeout: Duration,
    /// UI-15: auto-scroll reading speed, words per minute (0 = off) and lines per step.
    pub read_wpm: f32,
    pub scroll_lines: usize,
}

/// CV-4: page-view redraws while a finger moves, at most this often.
const VIEW_INTERVAL: Duration = Duration::from_millis(250);

struct Active {
    id: u64,
    /// The whole screen as it was before we drew anything (UI-12), RGB565 packed.
    saved: Vec<u8>,
    answer: String,
    thinking: bool,
    truncated: bool,
    error: Option<String>,
    done: bool,
    /// UI-15: first answer line shown; `auto` until a paging button is pressed.
    top: usize,
    auto: bool,
    next_scroll: Option<Instant>,
    dirty: bool,
    last_draw: Option<Instant>,
    last_input: Instant,
    shown: Option<Vec<u8>>,
    touch_grabbed: bool,
    gestures: Gestures,
    // --- page view (CV-2..5)
    /// The trigger-time snapshot, kept for the page view; converted to grey on first use.
    raw: Option<(Vec<u8>, Geometry)>,
    page_gray: Option<Vec<u8>>,
    pos: ViewPos,
    hidden: bool,
    /// Where the current drag/pinch started: true = on the page view.
    in_view: bool,
    moving: bool,
    view_dirty: bool,
    last_view_draw: Option<Instant>,
    /// Fast (A2) frames were drawn since the last clean one: the next clean refresh must be a
    /// full one, or the e-ink keeps their ghosts (seen on the tablet, 2026-12-06).
    ghosts: bool,
}

pub struct App<S: Screen, P: Platform> {
    pub screen: S,
    pub platform: P,
    panel: Panel,
    settings: Settings,
    corners: HotCorners,
    snapshot: Option<(Vec<u8>, Geometry)>,
    active: Option<Active>,
    contacts: Vec<Contact>,
    next_id: u64,
}

/// Size of the feedback marks drawn in the corners when the trigger fires (IN-5b).
const MARK: u32 = 48;

pub fn gray_to_rgb565(gray: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(gray.len() * 2);
    for &v in gray {
        let v = v as u16;
        let px = ((v >> 3) << 11) | ((v >> 2) << 5) | (v >> 3);
        out.extend_from_slice(&px.to_le_bytes());
    }
    out
}

/// Cut `r` out of a packed RGB565 image `w` pixels wide.
fn crop(img: &[u8], w: u32, r: Rect) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.area() * 2);
    for y in r.y..r.y + r.h {
        let s = ((y * w + r.x) * 2) as usize;
        out.extend_from_slice(&img[s..s + r.w as usize * 2]);
    }
    out
}

impl<S: Screen, P: Platform> App<S, P> {
    pub fn new(screen: S, platform: P, panel: Panel, settings: Settings) -> Self {
        let (w, h) = screen.size();
        let corners = HotCorners::new(CornerConfig::new(w, h, settings.corner_px, settings.hold_s));
        App { screen, platform, panel, settings, corners, snapshot: None, active: None, contacts: Vec::new(), next_id: 1 }
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Current panel content (for tests and logs).
    pub fn view(&self) -> Option<View> {
        self.active.as_ref().map(|a| self.make_view(a).0)
    }

    pub fn on_touch(&mut self, now: Instant, contacts: Vec<Contact>) {
        self.contacts = contacts;
        if self.active.is_none() {
            let ev = self.corners.update(now, &self.contacts);
            self.on_corner(now, ev);
            return;
        }
        let a = self.active.as_mut().unwrap();
        if !a.touch_grabbed {
            // Grab touch only once every finger is up, so xochitl sees the thumbs lift.
            if self.contacts.is_empty() {
                self.platform.grab_touch(true);
                a.touch_grabbed = true;
                // IN-5b: the top-left mark has done its job; put the page back under it. (The
                // bottom-right one is inside the panel, which has already drawn over it.)
                let r = Rect { x: 0, y: 0, w: MARK, h: MARK };
                let data = crop(&a.saved, self.screen.size().0, r);
                self.screen.write_rect(r, &data);
                self.screen.refresh(r, false);
            }
            a.gestures.update(now, &self.contacts);
            return;
        }
        let events = a.gestures.update(now, &self.contacts);
        if !self.contacts.is_empty() || !events.is_empty() {
            a.last_input = now;
        }
        for ev in events {
            self.on_gesture(ev);
            if self.active.is_none() {
                return;
            }
        }
        self.redraw_view(now);
        self.redraw_if_due(now);
    }

    /// The page-view area on screen: the top half, or everything while the panel is hidden.
    fn view_rect(&self, hidden: bool) -> Rect {
        let (w, h) = self.screen.size();
        Rect { x: 0, y: 0, w, h: if hidden { h } else { self.panel.rect.y } }
    }

    fn home_pos(&self, hidden: bool) -> ViewPos {
        let r = self.view_rect(hidden);
        ViewPos { zoom: 1.0, cx: r.w as f32 / 2.0, cy: r.h as f32 / 2.0 }
    }

    /// Buttons on screen, in screen coordinates.
    fn buttons(&self, hidden: bool) -> Vec<(Icon, Rect)> {
        if hidden {
            // CV-2: floating at the bottom right while the panel is hidden.
            let (w, h) = self.screen.size();
            let d = self.panel.icon_size();
            let m = 24;
            let close = Rect { x: w - m - d, y: h - m - d, w: d, h: d };
            let show = Rect { x: close.x - d - d / 2, ..close };
            vec![(Icon::Close, close), (Icon::Show, show)]
        } else {
            let p = self.panel.rect;
            self.panel.status_buttons().iter().map(|(i, r)| (*i, Rect { x: p.x + r.x, y: p.y + r.y, ..*r })).collect()
        }
    }

    fn on_gesture(&mut self, ev: Gesture) {
        let Some(a) = self.active.as_ref() else { return };
        let hidden = a.hidden;
        let vr = self.view_rect(hidden);
        let inside = |r: &Rect, x: f32, y: f32| {
            // Generous hit area: buttons are small targets for a finger.
            let pad = 20.0;
            x >= r.x as f32 - pad && x < (r.x + r.w) as f32 + pad && y >= r.y as f32 - pad && y < (r.y + r.h) as f32 + pad
        };
        let in_view = |x: f32, y: f32| inside(&Rect { x: vr.x + 20, y: vr.y + 20, w: vr.w - 40, h: vr.h - 40 }, x, y);
        match ev {
            Gesture::Tap { x, y } => {
                let hit = self.buttons(hidden).into_iter().find(|(_, r)| inside(r, x, y)).map(|(i, _)| i);
                match hit {
                    Some(Icon::Close) => self.dismiss(),
                    Some(Icon::Hide) => self.set_hidden(true),
                    Some(Icon::Show) => self.set_hidden(false),
                    None => {} // CV-1: a tap elsewhere does nothing
                }
            }
            Gesture::DoubleTap { x, y } if in_view(x, y) => {
                let home = self.home_pos(hidden);
                let a = self.active.as_mut().unwrap();
                a.pos = home;
                a.view_dirty = true;
                a.moving = false;
                a.last_view_draw = None;
            }
            Gesture::DoubleTap { .. } => {}
            Gesture::Start { x, y } => {
                let a = self.active.as_mut().unwrap();
                a.in_view = in_view(x, y);
                a.moving = a.in_view;
            }
            Gesture::Move { dx, dy, scale, mx, my } => {
                let (w, h) = self.screen.size();
                let a = self.active.as_mut().unwrap();
                if !a.in_view {
                    return;
                }
                // Keep the page point that was under the fingers' midpoint under the new midpoint.
                let (vcx, vcy) = (vr.x as f32 + vr.w as f32 / 2.0, vr.y as f32 + vr.h as f32 / 2.0);
                let p = a.pos;
                let (px, py) = (p.cx + (mx - dx - vcx) / p.zoom, p.cy + (my - dy - vcy) / p.zoom);
                let zoom = (p.zoom * scale).clamp(viewer::MIN_ZOOM, viewer::MAX_ZOOM);
                a.pos = ViewPos { zoom, cx: px - (mx - vcx) / zoom, cy: py - (my - vcy) / zoom }.clamped(w, h, vr.w, vr.h);
                a.view_dirty = true;
            }
            Gesture::End => {
                let a = self.active.as_mut().unwrap();
                if a.in_view {
                    // One clean refresh when the fingers lift.
                    a.moving = false;
                    a.view_dirty = true;
                    a.last_view_draw = None;
                }
                a.in_view = false;
            }
        }
    }

    /// CV-2: hide the panel (page view fills the screen) or bring it back.
    fn set_hidden(&mut self, hidden: bool) {
        let (w, h) = self.screen.size();
        let vr = self.view_rect(hidden);
        let (old_home, new_home) = (self.home_pos(!hidden), self.home_pos(hidden));
        let a = self.active.as_mut().unwrap();
        if a.hidden == hidden {
            return;
        }
        a.hidden = hidden;
        // Untouched view: show the new view's natural position (whole page / top half).
        // Otherwise keep looking at the same place, re-fitted to the new view size.
        a.pos = if a.pos == old_home { new_home } else { a.pos.clamped(w, h, vr.w, vr.h) };
        a.view_dirty = true;
        a.moving = false;
        a.last_view_draw = None;
        if !hidden {
            // Redraw the whole panel.
            a.shown = None;
            a.dirty = true;
            a.last_draw = None;
        }
    }

    /// CV-3/4: draw the page view if it changed; fast (A2) while a finger moves, throttled.
    fn redraw_view(&mut self, now: Instant) {
        let Some(a) = self.active.as_ref() else { return };
        if !a.view_dirty {
            return;
        }
        if a.moving && a.last_view_draw.is_some_and(|t| now.duration_since(t) < VIEW_INTERVAL) {
            return;
        }
        let (w, h) = self.screen.size();
        let hidden = a.hidden;
        let vr = self.view_rect(hidden);
        let buttons = if hidden { self.buttons(true) } else { Vec::new() };
        let a = self.active.as_mut().unwrap();
        if a.page_gray.is_none() {
            let (raw, geom) = a.raw.take().expect("snapshot kept for the view");
            a.page_gray = Some(viewer::snapshot_gray(&raw, &geom));
        }
        let mut img = viewer::render(a.page_gray.as_ref().unwrap(), w, h, a.pos, vr.w, vr.h);
        for (icon, r) in buttons {
            draw_icon(&mut img, vr.w as usize, r, icon, true);
        }
        let moving = a.moving;
        let full = !moving && a.ghosts;
        a.ghosts = moving;
        a.view_dirty = false;
        a.last_view_draw = Some(now);
        self.screen.write_rect(vr, &gray_to_rgb565(&img));
        if moving { self.screen.refresh_fast(vr) } else { self.screen.refresh(vr, full) }
    }

    pub fn on_key(&mut self, now: Instant, code: u16, down: bool) {
        let Some(a) = self.active.as_mut() else { return };
        a.last_input = now;
        match (code, down) {
            (KEY_RIGHT | KEY_LEFT, true) => {
                let lpp = self.panel.lines_per_page();
                // Snap to page boundaries (auto-scroll can leave the text between pages).
                a.top = if code == KEY_RIGHT {
                    (a.top / lpp + 1) * lpp
                } else if a.top % lpp != 0 {
                    a.top / lpp * lpp
                } else {
                    a.top.saturating_sub(lpp)
                };
                a.auto = false;
                a.dirty = true;
                a.last_draw = None;
            }
            // Dismiss on release: the press was grabbed, so xochitl sees neither.
            (KEY_HOME, false) => self.dismiss(),
            // CV-1: power does nothing while the panel is up (it's grabbed, so no sleep either).
            _ => {}
        }
        self.redraw_if_due(now);
    }

    pub fn on_llm(&mut self, now: Instant, id: u64, ev: LlmEvent) {
        let Some(a) = self.active.as_mut() else { return };
        if a.id != id {
            return; // a cancelled request
        }
        match ev {
            LlmEvent::Thinking => a.thinking = true,
            LlmEvent::Text(t) => {
                a.answer.push_str(&t);
                a.dirty = true;
            }
            LlmEvent::Truncated => a.truncated = true,
            LlmEvent::Done => {
                a.done = true;
                a.dirty = true;
                a.last_draw = None; // final draw right away
            }
            LlmEvent::Error(e) => {
                a.error = Some(e);
                a.done = true;
                a.dirty = true;
                a.last_draw = None;
            }
        }
        self.redraw_if_due(now);
    }

    /// Call every ~100 ms.
    pub fn on_tick(&mut self, now: Instant) {
        if self.active.is_none() {
            let ev = self.corners.tick(now);
            self.on_corner(now, ev);
            return;
        }
        if let Some(a) = &self.active {
            if now.duration_since(a.last_input) >= self.settings.panel_timeout {
                self.dismiss();
                return;
            }
        }
        self.auto_scroll(now);
        self.redraw_view(now);
        self.redraw_if_due(now);
    }

    /// Restore the screen and release everything (on dismiss and on shutdown).
    pub fn dismiss(&mut self) {
        let Some(a) = self.active.take() else { return };
        if !a.done {
            self.platform.cancel_request(a.id);
        }
        let (w, h) = self.screen.size();
        self.screen.write_rect(Rect { x: 0, y: 0, w, h }, &a.saved);
        self.screen.refresh(Rect { x: 0, y: 0, w, h }, true);
        if a.touch_grabbed {
            self.platform.grab_touch(false);
        }
        self.platform.grab_keys_and_pen(false);
        let (w, h) = self.screen.size();
        self.corners = HotCorners::new(CornerConfig::new(w, h, self.settings.corner_px, self.settings.hold_s));
    }

    fn on_corner(&mut self, now: Instant, ev: Option<CornerEvent>) {
        match ev {
            Some(CornerEvent::Started) => self.snapshot = Some(self.screen.capture()),
            Some(CornerEvent::Cancelled) => self.snapshot = None,
            Some(CornerEvent::Fired) => self.fire(now),
            None => {}
        }
    }

    fn fire(&mut self, now: Instant) {
        let (raw, geom) = self.snapshot.take().unwrap_or_else(|| self.screen.capture());
        self.platform.grab_keys_and_pen(true);
        let (w, h) = self.screen.size();
        let marks = [Rect { x: 0, y: 0, w: MARK, h: MARK }, Rect { x: w - MARK, y: h - MARK, w: MARK, h: MARK }];
        let saved = self.screen.read_rect(Rect { x: 0, y: 0, w, h });
        // IN-5b: instant feedback — black squares under the thumbs.
        for r in marks {
            self.screen.write_rect(r, &gray_to_rgb565(&vec![0u8; r.area()]));
            self.screen.refresh(r, false);
        }
        let id = self.next_id;
        self.next_id += 1;
        let touch_grabbed = self.contacts.is_empty();
        if touch_grabbed {
            self.platform.grab_touch(true);
        }
        self.active = Some(Active {
            id,
            saved,
            answer: String::new(),
            thinking: false,
            truncated: false,
            error: None,
            done: false,
            top: 0,
            auto: self.settings.read_wpm > 0.0,
            next_scroll: None,
            dirty: true,
            last_draw: None,
            last_input: now,
            shown: None,
            touch_grabbed,
            gestures: Gestures::new(&self.contacts),
            raw: Some((raw.clone(), geom)),
            page_gray: None,
            pos: ViewPos { zoom: 1.0, cx: w as f32 / 2.0, cy: self.panel.rect.y as f32 / 2.0 },
            hidden: false,
            in_view: false,
            moving: false,
            view_dirty: false,
            last_view_draw: None,
            ghosts: false,
        });
        self.redraw_if_due(now);
        self.platform.start_request(id, Image::Raw(raw, geom));
    }

    fn wrapped(&self, a: &Active) -> Vec<String> {
        let mut body = text::clean_markdown(a.answer.trim_start());
        if a.truncated {
            body.push('…');
        }
        text::wrap(&body, self.panel.text_width(), &|s| self.panel.measure(s))
    }

    /// The panel content, and the first line shown (clamped).
    fn make_view(&self, a: &Active) -> (View, usize) {
        let lines = self.wrapped(a);
        let lpp = self.panel.lines_per_page();
        let top = a.top.min(lines.len().saturating_sub(lpp));
        let pages = lines.len().div_ceil(lpp).max(1);
        let at_end = top + lpp >= lines.len();
        let page = if at_end { pages } else { ((top as f32 / lpp as f32).round() as usize + 1).min(pages) };
        let status = if let Some(e) = &a.error {
            e.clone()
        } else if a.answer.trim().is_empty() && !a.done {
            "thinking…".to_string()
        } else if pages > 1 {
            format!("page {page}/{pages}{}", if a.done { "" } else { "  …" })
        } else if !a.done {
            "…".to_string()
        } else {
            String::new()
        };
        let mut shown = lines[top..(top + lpp).min(lines.len())].to_vec();
        if a.error.is_some() && a.answer.trim().is_empty() {
            shown.clear();
        }
        (View { status, lines: shown }, top)
    }

    /// UI-15: scroll the answer at reading pace: once the first page is full, wait as long as it
    /// takes to read it, then move `scroll_lines` up, waiting as long as the new lines take.
    fn auto_scroll(&mut self, now: Instant) {
        let Some(a) = self.active.as_ref() else { return };
        if !a.auto || a.next_scroll.is_some_and(|t| now < t) {
            return;
        }
        let lines = self.wrapped(a);
        let lpp = self.panel.lines_per_page();
        if lines.len() <= lpp {
            return;
        }
        let wpm = self.settings.read_wpm;
        let read = |ls: &[String]| {
            let words: usize = ls.iter().map(|l| l.split_whitespace().count()).sum();
            Duration::from_secs_f32((words as f32 * 60.0 / wpm).max(1.5))
        };
        let step = self.settings.scroll_lines.max(1);
        let a = self.active.as_mut().unwrap();
        let top = a.top.min(lines.len() - lpp);
        if a.next_scroll.is_none() {
            a.next_scroll = Some(now + read(&lines[top..top + lpp]));
        } else if top + lpp < lines.len() {
            let n = step.min(lines.len() - lpp - top);
            a.top = top + n;
            a.dirty = true;
            a.next_scroll = Some(now + read(&lines[top + lpp..top + lpp + n]));
        } else {
            // At the end: wait for more text (or stay, if done).
            a.next_scroll = Some(now + Duration::from_secs(1));
        }
    }

    fn redraw_if_due(&mut self, now: Instant) {
        let Some(a) = self.active.as_ref() else { return };
        if !a.dirty || a.hidden {
            return;
        }
        if let Some(t) = a.last_draw {
            if now.duration_since(t) < self.settings.refresh_interval {
                return;
            }
        }
        let (view, top) = self.make_view(a);
        let img = self.panel.render(&view);
        let r = self.panel.rect;
        let a = self.active.as_mut().unwrap();
        a.top = top;
        let band = match &a.shown {
            None => Some((0, r.h as usize - 1)),
            Some(prev) => changed_rows(prev, &img, r.w as usize),
        };
        if let Some((y0, y1)) = band {
            let band_rect = Rect { x: r.x, y: r.y + y0 as u32, w: r.w, h: (y1 - y0 + 1) as u32 };
            let rows = &img[y0 * r.w as usize..(y1 + 1) * r.w as usize];
            self.screen.write_rect(band_rect, &gray_to_rgb565(rows));
            self.screen.refresh(band_rect, false);
        }
        a.shown = Some(img);
        a.dirty = false;
        a.last_draw = Some(now);
    }
}

#[cfg(test)]
pub(crate) mod fakes {
    use super::*;

    /// In-memory framebuffer (RGB565) with a log of refreshes.
    pub struct FakeScreen {
        pub w: u32,
        pub h: u32,
        pub px: Vec<u8>,
        pub refreshes: Vec<(Rect, bool)>,
        pub fast: Vec<Rect>,
        pub captures: usize,
    }

    impl FakeScreen {
        pub fn new(w: u32, h: u32) -> Self {
            // A recognisable page: rows of alternating grey levels.
            let mut px = Vec::with_capacity((w * h * 2) as usize);
            for y in 0..h {
                let v: u16 = if (y / 10) % 2 == 0 { 0xffff } else { 0x8410 };
                for _ in 0..w {
                    px.extend_from_slice(&v.to_le_bytes());
                }
            }
            FakeScreen { w, h, px, refreshes: Vec::new(), fast: Vec::new(), captures: 0 }
        }
    }

    impl Screen for FakeScreen {
        fn size(&self) -> (u32, u32) {
            (self.w, self.h)
        }
        fn capture(&mut self) -> (Vec<u8>, Geometry) {
            self.captures += 1;
            (self.px.clone(), Geometry { width: self.w, height: self.h, stride: self.w * 2, yoffset: 0 })
        }
        fn read_rect(&mut self, r: Rect) -> Vec<u8> {
            let mut out = Vec::new();
            for y in r.y..r.y + r.h {
                let s = ((y * self.w + r.x) * 2) as usize;
                out.extend_from_slice(&self.px[s..s + (r.w * 2) as usize]);
            }
            out
        }
        fn write_rect(&mut self, r: Rect, data: &[u8]) {
            for (i, y) in (r.y..r.y + r.h).enumerate() {
                let s = ((y * self.w + r.x) * 2) as usize;
                let n = (r.w * 2) as usize;
                self.px[s..s + n].copy_from_slice(&data[i * n..(i + 1) * n]);
            }
        }
        fn refresh(&mut self, r: Rect, full: bool) {
            self.refreshes.push((r, full));
        }
        fn refresh_fast(&mut self, r: Rect) {
            self.fast.push(r);
        }
    }

    #[derive(Default)]
    pub struct FakePlatform {
        pub keys_grabbed: bool,
        pub touch_grabbed: bool,
        pub started: Vec<(u64, usize)>, // id, image bytes
        pub cancelled: Vec<u64>,
        pub grab_log: Vec<&'static str>,
    }

    impl Platform for FakePlatform {
        fn grab_keys_and_pen(&mut self, on: bool) {
            self.keys_grabbed = on;
            self.grab_log.push(if on { "keys+" } else { "keys-" });
        }
        fn grab_touch(&mut self, on: bool) {
            self.touch_grabbed = on;
            self.grab_log.push(if on { "touch+" } else { "touch-" });
        }
        fn start_request(&mut self, id: u64, image: Image) {
            let n = match image {
                Image::Png(p) => p.len(),
                Image::Raw(r, _) => r.len(),
            };
            self.started.push((id, n));
        }
        fn cancel_request(&mut self, id: u64) {
            self.cancelled.push(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::*;
    use super::*;
    use crate::touch::Contact;

    const W: u32 = 1404;
    const H: u32 = 1872;

    fn app() -> App<FakeScreen, FakePlatform> {
        let panel = Panel::new(crate::panel::test_font(), 32.0, 40, W, H).unwrap();
        let settings = Settings {
            corner_px: 300,
            hold_s: 3.0,
            refresh_interval: Duration::from_millis(300),
            panel_timeout: Duration::from_secs(600),
            read_wpm: 220.0,
            scroll_lines: 3,
        };
        App::new(FakeScreen::new(W, H), FakePlatform::default(), panel, settings)
    }

    fn thumbs() -> Vec<Contact> {
        vec![Contact { id: 1, x: 200.0, y: 150.0 }, Contact { id: 2, x: 1250.0, y: 1780.0 }]
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    /// Centre of a button, in screen coordinates.
    fn button(a: &App<FakeScreen, FakePlatform>, icon: Icon) -> (f32, f32) {
        let hidden = a.active.as_ref().unwrap().hidden;
        let r = a.buttons(hidden).into_iter().find(|(i, _)| *i == icon).unwrap().1;
        ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32)
    }

    fn tap(a: &mut App<FakeScreen, FakePlatform>, t: Instant, (x, y): (f32, f32)) {
        a.on_touch(t, vec![Contact { id: 50, x, y }]);
        a.on_touch(t + Duration::from_millis(60), vec![]);
    }

    fn drag(a: &mut App<FakeScreen, FakePlatform>, t: Instant, from: (f32, f32), to: (f32, f32), steps: u64) {
        for i in 0..=steps {
            let f = i as f32 / steps as f32;
            let p = Contact { id: 60, x: from.0 + (to.0 - from.0) * f, y: from.1 + (to.1 - from.1) * f };
            a.on_touch(t + Duration::from_millis(i * 100), vec![p]);
        }
        a.on_touch(t + Duration::from_millis(steps * 100 + 50), vec![]);
    }

    /// Hold the thumbs for 3 s and lift them; returns the time after lifting.
    fn trigger(a: &mut App<FakeScreen, FakePlatform>, t0: Instant) -> Instant {
        a.on_touch(t0, thumbs());
        a.on_tick(at(t0, 1500));
        a.on_touch(at(t0, 3000), thumbs());
        assert!(a.is_active(), "should have fired");
        a.on_touch(at(t0, 3300), vec![]);
        at(t0, 3300)
    }

    #[test]
    fn app1_full_flow_and_ui12_restore() {
        let mut a = app();
        let before = a.screen.px.clone();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        // IN-5a: captured once, at hold start.
        assert_eq!(a.screen.captures, 1);
        assert_eq!(a.platform.started.len(), 1);
        assert_eq!(a.platform.started[0].1, before.len());
        // IN-7: keys grabbed at fire, touch only after the thumbs lifted.
        assert_eq!(a.platform.grab_log, vec!["keys+", "touch+"]);
        assert_eq!(a.view().unwrap().status, "thinking…");
        assert_ne!(a.screen.px, before, "panel and marks drawn");

        a.on_llm(at(t0, 4000), 1, LlmEvent::Thinking);
        a.on_llm(at(t0, 5000), 1, LlmEvent::Text("The **semaphore** limits".into()));
        a.on_llm(at(t0, 5100), 1, LlmEvent::Text(" concurrency.".into()));
        a.on_llm(at(t0, 5200), 1, LlmEvent::Done);
        let v = a.view().unwrap();
        assert_eq!(v.lines, vec!["The semaphore limits concurrency."]);
        assert_eq!(v.status, "");

        // Dismiss with the close button: everything restored, one full refresh, grabs released.
        let x = button(&a, Icon::Close);
        tap(&mut a, at(t0, 8000), x);
        assert!(!a.is_active());
        assert!(a.screen.px == before, "screen restored pixel for pixel");
        assert_eq!(a.screen.refreshes.iter().filter(|r| r.1).count(), 1);
        assert_eq!(a.screen.refreshes.last().unwrap().1, true);
        assert!(!a.platform.keys_grabbed && !a.platform.touch_grabbed);
        assert!(a.platform.cancelled.is_empty(), "finished request isn't cancelled");
        let _ = t;
    }

    #[test]
    fn ui6_refresh_is_throttled_and_partial() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        let n0 = a.screen.refreshes.len();
        // 20 tokens within 200 ms: at most one more refresh.
        for i in 0..20 {
            a.on_llm(t + Duration::from_millis(i * 10), 1, LlmEvent::Text(format!("w{i} ")));
        }
        assert!(a.screen.refreshes.len() - n0 <= 1, "{}", a.screen.refreshes.len() - n0);
        // After the interval, the next tick draws.
        a.on_tick(t + Duration::from_millis(700));
        let last = a.screen.refreshes.last().unwrap();
        assert!(!last.1, "partial");
        assert!(last.0.h < a.panel.rect.h, "only the changed band: {:?}", last.0);
        assert!(a.view().unwrap().lines[0].starts_with("w0 w1"));
    }

    #[test]
    fn ui5_in8_paging_with_buttons() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        let long = "Lorem ipsum dolor sit amet consectetur. ".repeat(300);
        a.on_llm(t, 1, LlmEvent::Text(long));
        a.on_llm(t, 1, LlmEvent::Done);
        let status = a.view().unwrap().status;
        assert!(status.starts_with("page "), "{status}");
        let pages: usize = status.split('/').nth(1).unwrap().trim().parse().unwrap();
        assert!(pages >= 3);
        assert_eq!(status, format!("page 1/{pages}"), "UI-15: stays at the start, no jump");
        a.on_key(at(t0, 6000), KEY_RIGHT, true);
        a.on_key(at(t0, 6050), KEY_RIGHT, false);
        assert_eq!(a.view().unwrap().status, format!("page 2/{pages}"));
        for _ in 0..10 {
            a.on_key(at(t0, 7000), KEY_RIGHT, true);
        }
        assert_eq!(a.view().unwrap().status, format!("page {pages}/{pages}"));
        a.on_key(at(t0, 8000), KEY_LEFT, true);
        assert_eq!(a.view().unwrap().status, format!("page {}/{pages}", pages - 1));
        assert!(a.is_active(), "paging doesn't dismiss");
        a.on_key(at(t0, 9000), KEY_HOME, true);
        assert!(a.is_active(), "home dismisses on release");
        a.on_key(at(t0, 9100), KEY_HOME, false);
        assert!(!a.is_active());
    }

    #[test]
    fn ui15_auto_scroll_at_reading_pace_until_a_button() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        let lpp = a.panel.lines_per_page();
        // Stream a long answer: the view stays on the first lines while it arrives.
        let words: Vec<String> = (0..3000).map(|i| format!("w{i}")).collect();
        for (i, chunk) in words.chunks(150).enumerate() {
            a.on_llm(t + Duration::from_millis(i as u64 * 50), 1, LlmEvent::Text(chunk.join(" ") + " "));
        }
        a.on_tick(t + Duration::from_millis(1100));
        let first = a.view().unwrap().lines[0].clone();
        assert!(first.starts_with("w0 "), "{first}");
        // Not before the first page could be read...
        let words_on_page: usize = a.view().unwrap().lines.iter().map(|l| l.split_whitespace().count()).sum();
        let read_s = words_on_page as f32 * 60.0 / 220.0;
        a.on_tick(t + Duration::from_secs_f32(1.2 + read_s * 0.8));
        assert_eq!(a.view().unwrap().lines[0], first, "too early to scroll");
        // ...then by `scroll_lines` lines.
        a.on_tick(t + Duration::from_secs_f32(1.2 + read_s + 0.2));
        let v = a.view().unwrap();
        let wrapped = a.wrapped(a.active.as_ref().unwrap());
        assert_eq!(v.lines[0], wrapped[3], "moved 3 lines");
        assert_eq!(v.lines.len(), lpp);
        // Keeps going at reading pace.
        let mut now = t + Duration::from_secs_f32(1.2 + read_s + 0.2);
        // 3 lines of ~20 words take ~16 s at 220 words per minute.
        for _ in 0..3 {
            now += Duration::from_secs(20);
            a.on_tick(now);
        }
        let top_auto = a.active.as_ref().unwrap().top;
        assert!(top_auto >= 9, "{top_auto}");
        // A button stops it: from then on only the buttons move the text.
        a.on_key(now, KEY_LEFT, true);
        let top = a.active.as_ref().unwrap().top;
        for _ in 0..5 {
            now += Duration::from_secs(10);
            a.on_tick(now);
        }
        assert_eq!(a.active.as_ref().unwrap().top, top);
        assert!(top < top_auto);
    }

    #[test]
    fn app6_error_is_shown_and_dismissable() {
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        a.on_llm(t, 1, LlmEvent::Error("Can't reach model server".into()));
        let v = a.view().unwrap();
        assert_eq!(v.status, "Can't reach model server");
        assert!(v.lines.is_empty());
        a.on_key(t, KEY_HOME, false);
        assert!(!a.is_active());
    }

    #[test]
    fn llm14_dismiss_while_streaming_cancels_and_ignores_late_events() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        a.on_llm(t, 1, LlmEvent::Text("partial".into()));
        a.on_key(t, KEY_HOME, false);
        assert_eq!(a.platform.cancelled, vec![1]);
        let px = a.screen.px.clone();
        a.on_llm(t, 1, LlmEvent::Text("late".into()));
        assert_eq!(a.screen.px, px, "late events don't draw");
        // A second trigger gets a new id; events for the old one are ignored.
        let t2 = trigger(&mut a, at(t0, 20_000));
        a.on_llm(t2, 1, LlmEvent::Text("stale".into()));
        assert_eq!(a.view().unwrap().status, "thinking…");
        a.on_llm(t2, 2, LlmEvent::Text("fresh".into()));
        a.on_llm(t2, 2, LlmEvent::Done);
        assert_eq!(a.view().unwrap().lines, vec!["fresh"]);
    }

    #[test]
    fn in5b_top_left_mark_is_erased_when_thumbs_lift() {
        let mut a = app();
        let before = a.screen.px.clone();
        let t0 = Instant::now();
        a.on_touch(t0, thumbs());
        a.on_touch(at(t0, 3000), thumbs());
        let px = |a: &App<FakeScreen, FakePlatform>, x: u32, y: u32| {
            let i = ((y * a.screen.w + x) * 2) as usize;
            [a.screen.px[i], a.screen.px[i + 1]]
        };
        assert_eq!(px(&a, 10, 10), [0, 0], "mark drawn while thumbs are down");
        a.on_touch(at(t0, 3200), vec![]);
        let i = ((10 * a.screen.w + 10) * 2) as usize;
        assert_eq!(px(&a, 10, 10), [before[i], before[i + 1]], "page restored under the mark");
    }

    #[test]
    fn in8_lifting_trigger_thumbs_doesnt_dismiss() {
        let mut a = app();
        let t0 = Instant::now();
        a.on_touch(t0, thumbs());
        a.on_touch(at(t0, 3000), thumbs());
        assert!(a.is_active());
        assert!(!a.platform.touch_grabbed, "touch not grabbed while thumbs are down");
        a.on_touch(at(t0, 3200), vec![thumbs()[0]]);
        a.on_touch(at(t0, 3300), vec![]);
        assert!(a.is_active());
        assert!(a.platform.touch_grabbed);
    }

    #[test]
    fn cv1_only_close_button_or_home_closes() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        tap(&mut a, t, (700.0, 1300.0)); // answer text
        tap(&mut a, at(t0, 4000), (700.0, 400.0)); // page view
        a.on_key(at(t0, 5000), KEY_POWER, true);
        a.on_key(at(t0, 5100), KEY_POWER, false);
        assert!(a.is_active(), "taps elsewhere and power do nothing");
        assert_eq!(a.platform.grab_log, vec!["keys+", "touch+"], "power stays grabbed");
        let x = button(&a, Icon::Close);
        tap(&mut a, at(t0, 6000), x);
        assert!(!a.is_active());
    }

    #[test]
    fn cv3_drag_pans_fast_then_clean_and_ui12_restores() {
        let mut a = app();
        let before = a.screen.px.clone();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        a.on_llm(t, 1, LlmEvent::Text("answer".into()));
        a.on_llm(t, 1, LlmEvent::Done);
        let start = a.active.as_ref().unwrap().pos;
        // Drag up by 400 px in the page view: the view scrolls down the page.
        drag(&mut a, at(t0, 4000), (700.0, 700.0), (700.0, 300.0), 8);
        let pos = a.active.as_ref().unwrap().pos;
        assert!((pos.cy - (start.cy + 400.0)).abs() < 1.0, "{start:?} → {pos:?}");
        let half = Rect { x: 0, y: 0, w: W, h: H / 2 };
        assert!(!a.screen.fast.is_empty() && a.screen.fast.iter().all(|r| *r == half), "A2 while moving");
        assert!(a.screen.fast.len() <= 5, "throttled: {} fast redraws in 0.8 s", a.screen.fast.len());
        assert_eq!(*a.screen.refreshes.last().unwrap(), (half, true), "full refresh on lift clears A2 ghosts");
        // The top half now shows the page's lower part (the snapshot rows from y=400).
        let row = |px: &[u8], y: u32| px[(y * W * 2) as usize..((y + 1) * W * 2) as usize].to_vec();
        assert_eq!(row(&a.screen.px, 100), row(&before, 500));
        // Double-tap: back to the start.
        tap(&mut a, at(t0, 6000), (700.0, 400.0));
        tap(&mut a, at(t0, 6200), (700.0, 400.0));
        assert_eq!(a.active.as_ref().unwrap().pos, start);
        // Pinch out: zoom grows, and stays within limits.
        for i in 0..5u64 {
            let s = 50.0 + i as f32 * 100.0;
            a.on_touch(at(t0, 7000 + i * 100), vec![Contact { id: 70, x: 700.0 - s, y: 400.0 }, Contact { id: 71, x: 700.0 + s, y: 400.0 }]);
        }
        a.on_touch(at(t0, 7600), vec![]);
        let z = a.active.as_ref().unwrap().pos.zoom;
        assert!(z > 3.0 && z <= viewer::MAX_ZOOM, "{z}");
        a.on_key(at(t0, 8000), KEY_HOME, false);
        assert!(a.screen.px == before, "screen restored pixel for pixel after panning");
    }

    #[test]
    fn cv2_hide_and_show_panel() {
        let mut a = app();
        let before = a.screen.px.clone();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        a.on_llm(t, 1, LlmEvent::Text("answer".into()));
        a.on_llm(t, 1, LlmEvent::Done);
        let x = button(&a, Icon::Hide);
        tap(&mut a, at(t0, 4000), x);
        let full = Rect { x: 0, y: 0, w: W, h: H };
        assert_eq!(*a.screen.refreshes.last().unwrap(), (full, false), "page view fills the screen");
        // The page is back where the panel was (apart from the floating buttons).
        let row = |px: &[u8], y: u32| px[(y * W * 2) as usize..((y + 1) * W * 2) as usize].to_vec();
        assert_eq!(row(&a.screen.px, 1200), row(&before, 1200));
        // Tokens arriving while hidden don't draw the panel.
        let n = a.screen.refreshes.len();
        a.on_llm(at(t0, 4500), 1, LlmEvent::Text("more".into()));
        a.on_tick(at(t0, 5000));
        assert_eq!(a.screen.refreshes.len(), n);
        let x = button(&a, Icon::Show);
        tap(&mut a, at(t0, 6000), x);
        assert!(!a.active.as_ref().unwrap().hidden);
        assert_ne!(row(&a.screen.px, 1200), row(&before, 1200), "panel drawn again");
        let x = button(&a, Icon::Close);
        tap(&mut a, at(t0, 7000), x);
        assert!(a.screen.px == before);
    }

    #[test]
    fn in9_panel_timeout_dismisses() {
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        a.on_tick(t + Duration::from_secs(599));
        assert!(a.is_active());
        a.on_tick(t + Duration::from_secs(601));
        assert!(!a.is_active());
        assert!(!a.platform.keys_grabbed);
    }

    #[test]
    fn in5_abandoned_hold_does_nothing() {
        let mut a = app();
        let before = a.screen.px.clone();
        let t0 = Instant::now();
        a.on_touch(t0, thumbs());
        a.on_touch(at(t0, 1000), vec![]);
        a.on_tick(at(t0, 5000));
        assert!(!a.is_active());
        assert!(a.platform.started.is_empty());
        assert!(a.platform.grab_log.is_empty());
        assert_eq!(a.screen.px, before);
    }
}
