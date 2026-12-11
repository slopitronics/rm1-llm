//! C12 (specs/mac.md): a classic Mac on the tablet. An emulator runs either on the homelab
//! (Infinite Mac, `tools/mac/`) or on the tablet itself (Mini vMac, `tools/minivmac/`); the
//! tablet shows its 1-bit screen in the top half and sends the pen as the mouse, and touch keys
//! and the hardware buttons as its keyboard. Both speak the same frames and input (`proto`).
//!
//! `Session` is the whole mode as a pure state machine: input, frames and ticks go in, `Out`s
//! come back (input to send, screen areas to paint and how to refresh them, leaving). The app
//! carries them out; the threads that talk to the emulator live in `main.rs`.

pub mod layout;
pub mod proto;
pub mod screen;

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use crate::ink::PenFrame;
use crate::panel::{Icon, Rect, draw_icon};
use crate::touch::Contact;
pub use layout::{BarButton, Board, Key, Layout};
pub use proto::{Frame, Input, State};
use screen::MacScreen;

/// MAC-12: where the Mac runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Mini vMac, a Mac Plus, on the tablet: works without the network.
    Local,
    /// Infinite Mac on the homelab, over the network.
    Network,
}

impl Source {
    /// Its name, on the bar.
    pub fn name(self) -> &'static str {
        match self {
            Source::Local => "Mac Plus",
            Source::Network => "Infinite Mac",
        }
    }

    /// The bar button that switches to it.
    pub fn short(self) -> &'static str {
        match self {
            Source::Local => "Plus",
            Source::Network => "Net",
        }
    }
}

/// C12: what the app knows of the Mac (config `[mac]`).
#[derive(Debug, Clone, PartialEq)]
pub struct Setup {
    pub tuning: Tuning,
    /// Where a Mac can run: never empty; the first is where it opens until another is chosen.
    pub sources: Vec<Source>,
}

impl Setup {
    /// The other place, from `from`, if there is one.
    pub fn other(&self, from: Source) -> Option<Source> {
        self.sources.iter().copied().find(|&s| s != from)
    }
}

/// What the app asks the platform to do with the Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Start the Mac there; its frames come back tagged with this id.
    Start(u64, Source),
    Input(Vec<Input>),
    Stop,
}

/// What the platform's threads hand back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Before the first frame: "Turning on Wi-Fi…" (NET-1).
    Status(String),
    Frame(Frame),
    /// The service can't be reached or answered badly (the thread tries again), or the local
    /// emulator stopped.
    Failed(String),
}

/// How to refresh a painted area (MAC-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    /// The fastest black-and-white update (A2): for the Mac while it changes.
    Fast,
    /// A clean partial update (GC16): for the bar and keys, and the Mac once it is still.
    Clean,
    /// The whole screen, flashing: on opening, and on Clean.
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    Send(Vec<Input>),
    /// Paint `rect` (screen coordinates) from `Session::render`, then refresh it so.
    Paint { rect: Rect, wave: Wave },
    /// A line for the log (MAC-10: how fast frames come and are drawn).
    Log(String),
    /// Back to the answer panel.
    Exit,
    /// MAC-12: stop this Mac and open the one there instead.
    Switch(Source),
}

/// Text drawing, which the answer panel's fonts provide.
pub trait Labels {
    /// Draw `text` in black into a grey image `w × h`: centred in `r`, or from its left edge.
    fn label(&self, img: &mut [u8], w: usize, h: usize, r: Rect, text: &str, centred: bool);
}

impl Labels for crate::panel::Panel {
    fn label(&self, img: &mut [u8], w: usize, h: usize, r: Rect, text: &str, centred: bool) {
        self.draw_label(img, w, h, r, text, centred);
    }
}

/// MAC-4, MAC-5: timings (config `[mac]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// At least this long between fast updates of the Mac (each takes ~0.2 s on the rM1).
    pub fast_every: Duration,
    /// After the Mac has been still this long, one clean refresh clears the fast updates' ghosts.
    pub clean_after: Duration,
    /// At most one pointer move this often while the pen hovers.
    pub move_every: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning { fast_every: Duration::from_millis(120), clean_after: Duration::from_secs(3), move_every: Duration::from_millis(40) }
    }
}

/// The pen, as a contact (its tip down counts like a finger on keys and buttons).
const PEN: i32 = -1;
/// CV-8: contacts this big are a palm (raw ABS_MT_TOUCH_MAJOR).
const PALM_MAJOR: i32 = 20;
/// The Mac's size until its first frame says otherwise (a Mac Plus, System 6).
const DEFAULT_SIZE: (u32, u32) = (512, 342);
const LOG_EVERY: Duration = Duration::from_secs(10);

/// What a finger (or the pen's tip) is doing, from where it came down.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    /// On a key: held while the finger stays on it (sliding to another key moves it there).
    Key(Option<Key>),
    /// A bar button: acts when lifted over it.
    Button(BarButton),
    /// The mouse, with its button down.
    Mouse,
    /// A palm, or a touch off anything: ignored until it lifts.
    Nothing,
}

#[derive(Debug, Clone, Copy)]
struct Track {
    hold: Hold,
    at: (f32, f32),
}

pub struct Session {
    source: Source,
    /// MAC-12: the other place a Mac can run, if there is one (a bar button switches to it).
    other: Option<Source>,
    layout: Layout,
    board: Board,
    tuning: Tuning,
    mac: Option<MacScreen>,
    state: State,
    msg: String,
    /// The last failure or network message, until a frame comes.
    trouble: Option<String>,
    shown_status: String,
    /// Mac pixels changed and not yet painted, and when the Mac last was.
    pending: Option<Rect>,
    last_fast: Option<Instant>,
    last_change: Instant,
    ghosts: bool,
    // --- input
    contacts: Vec<Contact>,
    pen_tip: Option<(f32, f32)>,
    tracks: HashMap<i32, Track>,
    /// Hardware buttons held (MAC-6), and the keys the Mac has down.
    buttons: BTreeSet<&'static str>,
    down: BTreeSet<&'static str>,
    /// Sticky modifiers tapped and waiting for a key; they are down while it is.
    latched: Vec<Key>,
    latched_down: bool,
    /// The pointer as last sent, and a move held back by `move_every`.
    pointer: Option<(u16, u16)>,
    last_move: Option<Instant>,
    move_due: Option<(u16, u16)>,
    // --- MAC-10
    frames: u32,
    paints: u32,
    since: Instant,
}

impl Session {
    pub fn new(now: Instant, screen: (u32, u32), icon: u32, tuning: Tuning, source: Source, other: Option<Source>) -> Session {
        let board = Board::Pad;
        Session {
            source,
            other,
            layout: Layout::new(screen, DEFAULT_SIZE, icon, board, other.is_some()),
            board,
            tuning,
            mac: None,
            state: State::Starting,
            msg: String::new(),
            trouble: None,
            shown_status: String::new(),
            pending: None,
            last_fast: None,
            last_change: now,
            ghosts: false,
            contacts: Vec::new(),
            pen_tip: None,
            tracks: HashMap::new(),
            buttons: BTreeSet::new(),
            down: BTreeSet::new(),
            latched: Vec::new(),
            latched_down: false,
            pointer: None,
            last_move: None,
            move_due: None,
            frames: 0,
            paints: 0,
            since: now,
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// MAC-1: the first paint, the whole screen.
    pub fn open(&mut self) -> Vec<Out> {
        self.shown_status = self.status();
        vec![self.paint_all()]
    }

    fn paint_all(&self) -> Out {
        let (w, h) = self.layout.screen;
        Out::Paint { rect: Rect { x: 0, y: 0, w, h }, wave: Wave::Full }
    }

    /// The bar's text.
    pub fn status(&self) -> String {
        if let Some(t) = &self.trouble {
            return t.clone();
        }
        if !self.latched.is_empty() {
            let names: Vec<&str> = self.latched.iter().map(|k| k.label).collect();
            return format!("Next key with {}", names.join("+"));
        }
        match self.state {
            State::Starting if self.msg.is_empty() => "Starting the Mac…".into(),
            State::Starting | State::Error => self.msg.clone(),
            State::Running => self.source.name().into(),
        }
    }

    // --- frames -----------------------------------------------------------------------------

    pub fn on_event(&mut self, now: Instant, ev: Event) -> Vec<Out> {
        let mut out = Vec::new();
        match ev {
            Event::Status(s) => self.trouble = Some(s),
            Event::Failed(e) => self.trouble = Some(e),
            Event::Frame(f) => {
                self.trouble = None;
                self.state = f.state;
                self.msg = f.msg;
                if f.size != (0, 0) && self.mac.as_ref().map(MacScreen::size) != Some(f.size) {
                    // MAC-2: first frame, or the Mac changed size: lay out again, paint all.
                    self.mac = Some(MacScreen::new(f.size));
                    self.layout = Layout::new(self.layout.screen, f.size, self.layout.buttons[0].1.w, self.board, self.other.is_some());
                    self.pending = None;
                    self.ghosts = false;
                    out.push(self.paint_all());
                }
                if let (Some(p), Some(m)) = (f.patch, self.mac.as_mut()) {
                    self.frames += 1;
                    if let Some(r) = m.apply(&p) {
                        self.pending = Some(screen::union(self.pending, r));
                    }
                }
            }
        }
        self.status_paint(&mut out);
        self.draw(now, &mut out);
        out
    }

    fn status_paint(&mut self, out: &mut Vec<Out>) {
        let s = self.status();
        if s != self.shown_status {
            self.shown_status = s;
            out.push(Out::Paint { rect: self.layout.bar, wave: Wave::Clean });
        }
    }

    /// MAC-4: paint what changed, at most every `fast_every`; once still, clean up.
    fn draw(&mut self, now: Instant, out: &mut Vec<Out>) {
        if let Some(p) = self.pending {
            if self.last_fast.is_none_or(|t| now.duration_since(t) >= self.tuning.fast_every) {
                self.pending = None;
                self.last_fast = Some(now);
                self.last_change = now;
                self.ghosts = true;
                self.paints += 1;
                out.push(Out::Paint { rect: self.layout.on_screen(p), wave: Wave::Fast });
            }
        } else if self.ghosts && now.duration_since(self.last_change) >= self.tuning.clean_after {
            self.ghosts = false;
            out.push(Out::Paint { rect: self.layout.mac, wave: Wave::Clean });
        }
    }

    pub fn on_tick(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(p) = self.move_due
            && self.last_move.is_none_or(|t| now.duration_since(t) >= self.tuning.move_every)
        {
            out.push(Out::Send(self.move_to(now, p)));
        }
        self.draw(now, &mut out);
        let secs = now.duration_since(self.since).as_secs_f32();
        if now.duration_since(self.since) >= LOG_EVERY {
            if self.frames > 0 || self.paints > 0 {
                out.push(Out::Log(format!("mac: {:.1} frames/s in, {:.1} paints/s", self.frames as f32 / secs, self.paints as f32 / secs)));
            }
            (self.frames, self.paints, self.since) = (0, 0, now);
        }
        out
    }

    // --- input ------------------------------------------------------------------------------

    /// MAC-7: fingers. `palm`: the pen is near (or just left): new contacts are a hand (CV-8).
    pub fn on_touch(&mut self, now: Instant, contacts: Vec<Contact>, palm: bool) -> Vec<Out> {
        self.contacts = contacts;
        self.update(now, palm)
    }

    /// MAC-5: the pen is the mouse: hovering moves the pointer, the tip is the button. Off the
    /// Mac, its tip presses keys and buttons like a finger.
    pub fn on_pen(&mut self, now: Instant, f: PenFrame) -> Vec<Out> {
        let mut out = Vec::new();
        let finger_mouse = self.tracks.iter().any(|(&id, t)| id != PEN && t.hold == Hold::Mouse);
        if f.in_range
            && !f.down
            && !finger_mouse
            && let Some(p) = self.layout.to_mac(f.x, f.y)
            && let Some(ev) = self.queue_move(now, p)
        {
            out.push(Out::Send(ev));
        }
        self.pen_tip = (f.in_range && f.down).then_some((f.x, f.y));
        out.extend(self.update(now, false));
        out
    }

    /// MAC-6: ← → and home are arrow keys while they're held; power does nothing.
    pub fn on_key(&mut self, _now: Instant, code: u16, down: bool) -> Vec<Out> {
        let Some(k) = layout::button_key(code) else { return Vec::new() };
        if down {
            self.buttons.insert(k);
        } else {
            self.buttons.remove(k);
        }
        let ev = self.sync_keys();
        if ev.is_empty() { Vec::new() } else { vec![Out::Send(ev)] }
    }

    /// Everything held, let go (on leaving).
    pub fn release_all(&mut self) -> Vec<Out> {
        let mut ev: Vec<Input> = self.down.iter().map(|k| Input::Key(k, false)).collect();
        if self.tracks.values().any(|t| t.hold == Hold::Mouse) {
            ev.push(Input::Button(false));
        }
        self.down.clear();
        self.tracks.clear();
        self.buttons.clear();
        if ev.is_empty() { Vec::new() } else { vec![Out::Send(ev)] }
    }

    fn queue_move(&mut self, now: Instant, p: (u16, u16)) -> Option<Vec<Input>> {
        if self.pointer == Some(p) {
            self.move_due = None;
            return None;
        }
        if self.last_move.is_none_or(|t| now.duration_since(t) >= self.tuning.move_every) {
            Some(self.move_to(now, p))
        } else {
            self.move_due = Some(p);
            None
        }
    }

    fn move_to(&mut self, now: Instant, (x, y): (u16, u16)) -> Vec<Input> {
        self.pointer = Some((x, y));
        self.last_move = Some(now);
        self.move_due = None;
        vec![Input::Move { x, y }]
    }

    /// Fingers and the pen's tip, compared with what they were doing.
    fn update(&mut self, now: Instant, palm: bool) -> Vec<Out> {
        let mut ev = Vec::new();
        let mut out = Vec::new();
        let mut now_ids: Vec<(i32, (f32, f32), bool)> = self.contacts.iter().map(|c| (c.id, (c.x, c.y), c.major >= PALM_MAJOR)).collect();
        if let Some(p) = self.pen_tip {
            now_ids.push((PEN, p, false));
        }
        // Lifted.
        let gone: Vec<i32> = self.tracks.keys().filter(|id| !now_ids.iter().any(|(i, ..)| i == *id)).copied().collect();
        for id in gone {
            let t = self.tracks.remove(&id).unwrap();
            match t.hold {
                Hold::Mouse => ev.push(Input::Button(false)),
                Hold::Button(b) if self.layout.button_at(t.at.0, t.at.1) == Some(b) => {
                    out.extend(self.press(b));
                    if out.contains(&Out::Exit) {
                        return out;
                    }
                }
                _ => {}
            }
        }
        for (id, at, big) in now_ids {
            match self.tracks.get(&id).map(|t| t.hold) {
                Some(hold) => {
                    let hold = match hold {
                        Hold::Key(_) => Hold::Key(self.layout.key_at(at.0, at.1).filter(|k| !k.sticky)),
                        Hold::Mouse => {
                            let p = self.layout.to_mac_clamped(at.0, at.1);
                            if self.pointer != Some(p) {
                                ev.extend(self.move_to(now, p));
                            }
                            hold
                        }
                        h => h,
                    };
                    self.tracks.insert(id, Track { hold, at });
                }
                None => {
                    let hold = if big || (palm && id != PEN) {
                        Hold::Nothing
                    } else if let Some(b) = self.layout.button_at(at.0, at.1) {
                        Hold::Button(b)
                    } else if let Some(k) = self.layout.key_at(at.0, at.1) {
                        if k.sticky {
                            // MAC-7: tap a modifier for the next key; tap again to drop it.
                            match self.latched.iter().position(|l| *l == k) {
                                Some(i) => {
                                    self.latched.remove(i);
                                }
                                None => self.latched.push(k),
                            }
                            Hold::Nothing
                        } else {
                            Hold::Key(Some(k))
                        }
                    } else if let Some(p) = self.layout.to_mac(at.0, at.1) {
                        if self.tracks.values().any(|t| t.hold == Hold::Mouse) {
                            Hold::Nothing // one mouse
                        } else {
                            ev.extend(self.move_to(now, p));
                            ev.push(Input::Button(true));
                            Hold::Mouse
                        }
                    } else {
                        Hold::Nothing
                    };
                    self.tracks.insert(id, Track { hold, at });
                }
            }
        }
        ev.extend(self.sync_keys());
        if !ev.is_empty() {
            out.insert(0, Out::Send(ev));
        }
        self.status_paint(&mut out);
        out
    }

    /// Key downs and ups that bring the Mac's keys to what's held now.
    fn sync_keys(&mut self) -> Vec<Input> {
        let held: Vec<Key> = self.tracks.values().filter_map(|t| if let Hold::Key(Some(k)) = t.hold { Some(k) } else { None }).collect();
        let mut want: BTreeSet<&'static str> = self.buttons.clone();
        want.extend(held.iter().flat_map(|k| k.sends.iter().copied()));
        let mut ev = Vec::new();
        // Latched modifiers go down with the first key, and up after the last.
        if !want.is_empty() && !self.latched.is_empty() {
            self.latched_down = true;
        }
        if self.latched_down {
            if want.is_empty() {
                self.latched_down = false;
                self.latched.clear();
            } else {
                want.extend(self.latched.iter().flat_map(|k| k.sends.iter().copied()));
            }
        }
        let modifier = |k: &&str| matches!(*k, "Shift" | "Meta" | "Alt" | "Control");
        // Modifiers down first and up last, so the Mac sees ⌘ before Q.
        let (mods_down, keys_down): (Vec<&'static str>, Vec<&'static str>) = want.difference(&self.down).copied().partition(modifier);
        let (mods_up, keys_up): (Vec<&'static str>, Vec<&'static str>) = self.down.difference(&want).copied().partition(modifier);
        ev.extend(mods_down.iter().chain(&keys_down).map(|k| Input::Key(k, true)));
        ev.extend(keys_up.iter().chain(&mods_up).map(|k| Input::Key(k, false)));
        self.down = want;
        ev
    }

    fn press(&mut self, b: BarButton) -> Vec<Out> {
        match b {
            BarButton::Close => {
                let mut out = self.release_all();
                out.push(Out::Exit);
                out
            }
            BarButton::Board => {
                self.board = self.board.other();
                self.layout.set_board(self.board);
                self.latched.clear();
                vec![Out::Paint { rect: Rect { y: self.layout.bar.y, h: self.layout.screen.1 - self.layout.bar.y, ..self.layout.bar }, wave: Wave::Clean }]
            }
            BarButton::Clean => {
                self.ghosts = false;
                vec![self.paint_all()]
            }
            BarButton::Switch => {
                let Some(to) = self.other else { return Vec::new() };
                let mut out = self.release_all();
                out.push(Out::Switch(to));
                out
            }
        }
    }

    // --- painting ---------------------------------------------------------------------------

    /// Grey pixels (0 black, 255 white) of screen rectangle `r`: the Mac (in whole Mac pixels:
    /// `r` comes from `Out::Paint`), its frame, the bar and the keys that `r` holds.
    pub fn render(&self, r: Rect, labels: &dyn Labels) -> Vec<u8> {
        let mut c = Canvas { r, px: vec![255; r.area()] };
        let l = &self.layout;
        let m = l.mac;
        // A frame round the Mac, like a screen bezel.
        let (bx, by) = (m.x.saturating_sub(10), m.y.saturating_sub(10));
        c.outline(Rect { x: bx, y: by, w: (m.x + m.w + 10).min(l.screen.0) - bx, h: (m.y + m.h + 10).min(l.bar.y) - by }, 4);
        if let (Some(mac), Some(i)) = (&self.mac, intersect(r, m)) {
            let s = l.scale;
            let mr = Rect { x: (i.x - m.x) / s, y: (i.y - m.y) / s, w: i.w.div_ceil(s), h: i.h.div_ceil(s) };
            let mr = Rect { w: mr.w.min(mac.size().0 - mr.x), h: mr.h.min(mac.size().1 - mr.y), ..mr };
            c.blit(l.on_screen(mr), &mac.grey(mr, s));
        }
        if c.holds(l.bar) {
            c.fill(Rect { h: 4, ..l.bar }, 0);
            let left = l.buttons.iter().map(|b| b.1.x).min().unwrap_or(l.bar.w);
            let text = Rect { x: l.bar.x + 32, y: l.bar.y + 4, w: left.saturating_sub(64), h: l.bar.h - 4 };
            c.label(labels, text, &self.shown_status, false);
            for &(b, br) in &l.buttons {
                let name = match b {
                    BarButton::Close => {
                        c.icon(br, Icon::Close);
                        continue;
                    }
                    BarButton::Board if self.board == Board::Pad => "Keys",
                    BarButton::Board => "Pad",
                    BarButton::Clean => "Clean",
                    BarButton::Switch => self.other.map_or("", Source::short),
                };
                c.outline(br, 3);
                c.label(labels, br, name, true);
            }
        }
        if c.holds(l.pad) {
            for &(k, kr) in &l.keys {
                c.outline(kr, 3);
                c.label(labels, kr, k.label, true);
            }
        }
        c.px
    }
}

/// A grey image of screen rectangle `r`, drawn in screen coordinates (clipped).
struct Canvas {
    r: Rect,
    px: Vec<u8>,
}

impl Canvas {
    fn holds(&self, o: Rect) -> bool {
        o.x >= self.r.x && o.y >= self.r.y && o.x + o.w <= self.r.x + self.r.w && o.y + o.h <= self.r.y + self.r.h
    }

    /// `o` (inside this canvas) in its own coordinates.
    fn local(&self, o: Rect) -> Rect {
        Rect { x: o.x - self.r.x, y: o.y - self.r.y, ..o }
    }

    /// Text in `o`, which must be inside this canvas.
    fn label(&mut self, labels: &dyn Labels, o: Rect, text: &str, centred: bool) {
        let o = self.local(o);
        labels.label(&mut self.px, self.r.w as usize, self.r.h as usize, o, text, centred);
    }

    /// A round button in `o`, which must be inside this canvas.
    fn icon(&mut self, o: Rect, icon: Icon) {
        let o = self.local(o);
        draw_icon(&mut self.px, self.r.w as usize, o, icon, false);
    }

    fn fill(&mut self, o: Rect, v: u8) {
        let Some(i) = intersect(self.r, o) else { return };
        for y in i.y..i.y + i.h {
            let s = ((y - self.r.y) * self.r.w + i.x - self.r.x) as usize;
            self.px[s..s + i.w as usize].fill(v);
        }
    }

    fn outline(&mut self, o: Rect, t: u32) {
        self.fill(Rect { h: t, ..o }, 0);
        self.fill(Rect { y: o.y + o.h - t, h: t, ..o }, 0);
        self.fill(Rect { w: t, ..o }, 0);
        self.fill(Rect { x: o.x + o.w - t, w: t, ..o }, 0);
    }

    /// Copy `grey` (`o.w × o.h`) to `o`, clipped.
    fn blit(&mut self, o: Rect, grey: &[u8]) {
        let Some(i) = intersect(self.r, o) else { return };
        for y in i.y..i.y + i.h {
            let src = ((y - o.y) * o.w + i.x - o.x) as usize;
            let dst = ((y - self.r.y) * self.r.w + i.x - self.r.x) as usize;
            self.px[dst..dst + i.w as usize].copy_from_slice(&grey[src..src + i.w as usize]);
        }
    }
}

pub fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (x1 > x && y1 > y).then(|| Rect { x, y, w: x1 - x, h: y1 - y })
}

#[cfg(test)]
mod tests;
