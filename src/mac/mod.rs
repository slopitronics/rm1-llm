//! C12 (specs/mac.md): a classic Mac on the tablet. An emulator runs either on the homelab
//! (Infinite Mac, `tools/mac/`) or on the tablet itself (Mini vMac, `tools/minivmac/`); the
//! tablet shows its 1-bit screen in the top half and sends the pen as the mouse, and touch keys
//! and the hardware buttons as its keyboard. Both speak the same frames and input (`proto`).
//!
//! `Session` is the whole mode as a pure state machine: input, frames and ticks go in, `Out`s
//! come back (input to send, screen areas to paint and how to refresh them, leaving). The app
//! carries them out; the threads that talk to the emulator live in `main.rs`.

mod landscape;
pub mod layout;
pub mod proto;
pub mod rotate;
pub mod typing;
pub mod screen;
pub mod viewport;
pub mod writing;

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use crate::ink::PenFrame;
use crate::panel::{Icon, Rect, draw_icon};
use crate::touch::Contact;
pub use layout::{BarButton, Board, Key, Layout};
pub use rotate::{Orientation, Rotation};
pub use proto::{Frame, Input, State};
use screen::MacScreen;
use writing::{WriteButton, Writing};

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

    /// Its button (on the answer panel, and the bar's Switch): the plain Mac for the tablet's,
    /// the Mac with ∞ for the network's.
    pub fn icon(self) -> Icon {
        match self {
            Source::Local => Icon::Mac,
            Source::Network => Icon::MacNet,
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
    /// MAC-19: have this handwriting read (grey, w × h); the text goes to `on_read`.
    Read { grey: Vec<u8>, w: u32, h: u32 },
}

/// Text drawing, which the answer panel's fonts provide.
pub trait Labels {
    /// Draw `text` in black, `scale` times the usual size, into a grey image `w × h`: centred
    /// in `r`, or from its left edge.
    #[allow(clippy::too_many_arguments)]
    fn label(&self, img: &mut [u8], w: usize, h: usize, r: Rect, text: &str, centred: bool, scale: f32);
}

impl Labels for crate::panel::Panel {
    fn label(&self, img: &mut [u8], w: usize, h: usize, r: Rect, text: &str, centred: bool, scale: f32) {
        self.draw_label(img, w, h, r, text, centred, scale);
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
    /// MAC-17, MAC-18: which way up, and the zoom, on opening.
    pub orientation: Orientation,
    pub zoom: u32,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            fast_every: Duration::from_millis(120),
            clean_after: Duration::from_secs(3),
            move_every: Duration::from_millis(40),
            orientation: Orientation::Portrait,
            zoom: 2,
        }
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
    /// MAC-19: a button of the writing area (acts when lifted over it), or the pen writing.
    Write(WriteButton),
    Ink,
}

#[derive(Debug, Clone, Copy)]
struct Track {
    hold: Hold,
    at: (f32, f32),
}

pub struct Session {
    /// MAC-17: the screen, and which way up the view is on it.
    rotation: Rotation,
    /// MAC-18.
    zoom: u32,
    icon: u32,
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
    // --- MAC-19
    writing: Option<Writing>,
    /// Ink drawn and not yet painted, and when it last was.
    ink_dirty: Option<Rect>,
    last_ink: Option<Instant>,
    // --- MAC-10
    frames: u32,
    paints: u32,
    since: Instant,
}

impl Session {
    /// `screen`: the screen's size (portrait); `icon`: the round button size.
    pub fn new(now: Instant, screen: (u32, u32), icon: u32, tuning: Tuning, source: Source, other: Option<Source>) -> Session {
        let board = Board::Pad;
        let rotation = Rotation { screen, orientation: tuning.orientation };
        let zoom = if viewport::ZOOMS.contains(&tuning.zoom) { tuning.zoom } else { 2 };
        let spec = layout::Spec { screen: rotation.view_size(), mac_size: DEFAULT_SIZE, icon, board, buttons: bar_buttons(other), zoom };
        Session {
            rotation,
            zoom,
            icon,
            source,
            other,
            layout: Layout::new(&spec, rotation.orientation),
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
            writing: None,
            ink_dirty: None,
            last_ink: None,
            frames: 0,
            paints: 0,
            since: now,
        }
    }

    /// Where things are, in the upright view (`rotation()` turns it to the screen).
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// MAC-19: the writing area, while it's up.
    pub fn writing(&self) -> Option<&Writing> {
        self.writing.as_ref()
    }

    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// MAC-17, MAC-18: which way up and the zoom now (kept for the next opening).
    pub fn view_prefs(&self) -> (Orientation, u32) {
        (self.rotation.orientation, self.zoom)
    }

    /// Lay out again (new Mac size, way up or zoom); the window starts at the top-left.
    fn relayout(&mut self) {
        let mac_size = self.mac.as_ref().map_or(DEFAULT_SIZE, MacScreen::size);
        let spec = layout::Spec { screen: self.rotation.view_size(), mac_size, icon: self.icon, board: self.board, buttons: bar_buttons(self.other), zoom: self.zoom };
        self.layout = Layout::new(&spec, self.rotation.orientation);
        // MAC-19: the writing area moves with it (what was written goes).
        if let Some(w) = &mut self.writing {
            let (reading, note) = (w.reading, std::mem::take(&mut w.note));
            *w = Writing::new(self.layout.write, self.icon);
            (w.reading, w.note) = (reading, note);
        }
    }

    /// A paint of view rectangle `r`, on the screen.
    fn paint(&self, r: Rect, wave: Wave) -> Out {
        Out::Paint { rect: self.rotation.to_screen(r), wave }
    }

    /// MAC-1: the first paint, the whole screen.
    pub fn open(&mut self) -> Vec<Out> {
        self.shown_status = self.status();
        vec![self.paint_all()]
    }

    fn paint_all(&self) -> Out {
        let (w, h) = self.rotation.screen;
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
                    self.relayout();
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
            out.push(self.paint(self.layout.status, Wave::Clean));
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
                if let Some(r) = self.layout.view.on_screen(p) {
                    self.paints += 1;
                    out.push(self.paint(r, Wave::Fast));
                }
            }
        } else if self.ghosts && now.duration_since(self.last_change) >= self.tuning.clean_after {
            self.ghosts = false;
            out.push(self.paint(self.layout.view.area, Wave::Clean));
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
        self.ink_paint(now, true, &mut out);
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
        let r = self.rotation;
        self.contacts = contacts
            .into_iter()
            .map(|c| {
                let (x, y) = r.to_view(c.x, c.y);
                Contact { x, y, ..c }
            })
            .collect();
        self.update(now, palm)
    }

    /// MAC-5: the pen is the mouse: hovering moves the pointer, the tip is the button. Off the
    /// Mac, its tip presses keys and buttons like a finger.
    pub fn on_pen(&mut self, now: Instant, f: PenFrame) -> Vec<Out> {
        let mut out = Vec::new();
        let (x, y) = self.rotation.to_view(f.x, f.y);
        let finger_mouse = self.tracks.iter().any(|(&id, t)| id != PEN && t.hold == Hold::Mouse);
        if f.in_range
            && !f.down
            && !finger_mouse
            && let Some(p) = self.layout.to_mac(x, y)
        {
            self.follow(now, p, &mut out);
            if let Some(ev) = self.queue_move(now, p) {
                out.push(Out::Send(ev));
            }
        }
        self.pen_tip = (f.in_range && f.down).then_some((x, y));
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

    /// MAC-18: the pointer near an edge of a cropped Mac moves the window; all of it is
    /// painted again (fast; cleaned up once still, like any change).
    fn follow(&mut self, now: Instant, p: (u16, u16), out: &mut Vec<Out>) {
        if self.layout.view.follow(p) {
            self.pending = None;
            self.last_fast = Some(now);
            self.last_change = now;
            self.ghosts = true;
            self.paints += 1;
            out.push(self.paint(self.layout.view.area, Wave::Fast));
        }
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
                Hold::Write(b) if self.writing.as_ref().and_then(|w| w.button_at(t.at.0, t.at.1)) == Some(b) => {
                    out.extend(self.press_write(b));
                }
                _ => {}
            }
        }
        for (id, at, big) in now_ids {
            match self.tracks.get(&id).map(|t| t.hold) {
                Some(hold) => {
                    let hold = match hold {
                        Hold::Key(_) => Hold::Key(self.key_at(at.0, at.1).filter(|k| !k.sticky)),
                        Hold::Ink => {
                            if let Some(w) = &mut self.writing {
                                let r = w.ink;
                                let p = (at.0.clamp(r.x as f32, (r.x + r.w) as f32 - 1.0), at.1.clamp(r.y as f32, (r.y + r.h) as f32 - 1.0));
                                let d = w.extend(p);
                                self.ink_dirty = Some(screen::union(self.ink_dirty, d));
                            }
                            hold
                        }
                        Hold::Mouse => {
                            let p = self.layout.to_mac_clamped(at.0, at.1);
                            if self.pointer != Some(p) {
                                ev.extend(self.move_to(now, p));
                                self.follow(now, p, &mut out);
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
                    } else if let Some(b) = self.writing.as_ref().and_then(|w| w.button_at(at.0, at.1)) {
                        Hold::Write(b)
                    } else if id == PEN
                        && let Some(w) = self.writing.as_mut().filter(|w| layout::contains(w.ink, at.0, at.1))
                    {
                        let d = w.start(at);
                        self.ink_dirty = Some(screen::union(self.ink_dirty, d));
                        Hold::Ink
                    } else if let Some(k) = self.key_at(at.0, at.1) {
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
        self.ink_paint(now, false, &mut out);
        out
    }

    /// The key at (x, y): MAC-19: while writing, the writing area's own, none of those it covers.
    fn key_at(&self, x: f32, y: f32) -> Option<Key> {
        if let Some(w) = &self.writing {
            if let Some(k) = w.key_at(x, y) {
                return Some(k);
            }
            if layout::contains(w.area, x, y) {
                return None;
            }
        }
        self.layout.key_at(x, y)
    }

    /// MAC-19: paint new ink (fast), at most every 50 ms, or now if `due`.
    fn ink_paint(&mut self, now: Instant, due: bool, out: &mut Vec<Out>) {
        const EVERY: Duration = Duration::from_millis(50);
        if let Some(r) = self.ink_dirty
            && (due || self.last_ink.is_none_or(|t| now.duration_since(t) >= EVERY))
        {
            self.ink_dirty = None;
            self.last_ink = Some(now);
            out.push(self.paint(r, Wave::Fast));
        }
    }

    /// MAC-19: Clear wipes the writing; Type has it read (the text comes to `on_read`).
    fn press_write(&mut self, b: WriteButton) -> Vec<Out> {
        let Some(w) = &mut self.writing else { return Vec::new() };
        let mut out = Vec::new();
        if b == WriteButton::Type {
            if w.reading {
                return out;
            }
            let Some((grey, iw, ih)) = w.image() else { return out };
            w.reading = true;
            w.note = "Reading your writing…".into();
            let r = w.note_rect;
            out.push(Out::Read { grey, w: iw, h: ih });
            out.push(self.paint(r, Wave::Clean));
        }
        let w = self.writing.as_mut().unwrap();
        w.strokes.clear();
        let r = w.ink;
        self.ink_dirty = None;
        out.push(self.paint(r, Wave::Clean));
        out
    }

    /// MAC-19: what the model read (or why it couldn't): typed into the Mac, and shown.
    pub fn on_read(&mut self, read: Result<String, String>) -> Vec<Out> {
        let Some(w) = &mut self.writing else { return Vec::new() };
        let mut out = Vec::new();
        w.reading = false;
        w.note = match read {
            Ok(t) => {
                let t = t.trim();
                if t.is_empty() || t == "?" {
                    "Couldn't read that: write again".into()
                } else {
                    let (keys, missing) = typing::keys_for(t);
                    if !keys.is_empty() {
                        out.push(Out::Send(keys));
                    }
                    let shown = t.replace('\n', " ⏎ ");
                    if missing.is_empty() { format!("Typed: {shown}") } else { format!("Typed: {shown} (no key for {missing})") }
                }
            }
            Err(e) => e,
        };
        let r = w.note_rect;
        out.push(self.paint(r, Wave::Clean));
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
                // The keys, and the button (its label changes too).
                let button = self.layout.buttons.iter().find(|b| b.0 == BarButton::Board).map(|b| b.1);
                vec![self.paint(screen::union(button, self.layout.pad), Wave::Clean)]
            }
            BarButton::Turn => {
                // MAC-17: everything let go, laid out the other way, painted afresh.
                let mut out = self.release_all();
                self.rotation.orientation = self.rotation.orientation.other();
                self.relayout();
                self.pending = None;
                self.ghosts = false;
                out.push(self.paint_all());
                out
            }
            BarButton::Zoom => {
                // MAC-18: the next zoom; the window from the top-left again.
                let i = viewport::ZOOMS.iter().position(|&z| z == self.zoom).map_or(0, |i| (i + 1) % viewport::ZOOMS.len());
                self.zoom = viewport::ZOOMS[i];
                self.relayout();
                self.pending = None;
                self.ghosts = false;
                let button = self.layout.buttons.iter().find(|b| b.0 == BarButton::Zoom).map(|b| b.1);
                let mut out = vec![self.paint(self.layout.view.area, Wave::Clean)];
                out.extend(button.map(|b| self.paint(b, Wave::Clean)));
                out
            }
            BarButton::Clean => {
                self.ghosts = false;
                vec![self.paint_all()]
            }
            BarButton::Write => {
                // MAC-19: the writing area over the keys, or the keys back.
                let mut out = self.release_all();
                self.latched.clear();
                self.ink_dirty = None;
                self.writing = match self.writing {
                    Some(_) => None,
                    None => Some(Writing::new(self.layout.write, self.icon)),
                };
                let button = self.layout.buttons.iter().find(|b| b.0 == BarButton::Write).map(|b| b.1);
                out.push(self.paint(screen::union(button, self.layout.write), Wave::Clean));
                out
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

    /// Grey pixels (0 black, 255 white) of screen rectangle `r` (from `Out::Paint`), as they
    /// go on the screen: drawn upright in the view, then turned (MAC-17).
    pub fn render(&self, r: Rect, labels: &dyn Labels) -> Vec<u8> {
        let v = self.rotation.to_view_rect(r);
        self.rotation.pixels_to_screen(v, self.render_view(v, labels))
    }

    /// Grey pixels of view rectangle `r`: the Mac (whole Mac pixels), its frame, the lines,
    /// the status, buttons and keys that `r` holds.
    fn render_view(&self, r: Rect, labels: &dyn Labels) -> Vec<u8> {
        let mut c = Canvas { r, px: vec![255; r.area()] };
        let l = &self.layout;
        // A frame round the Mac, like a screen bezel.
        let m = l.view.shown();
        let (bx, by) = (m.x.saturating_sub(10), m.y.saturating_sub(10));
        c.outline(Rect { x: bx, y: by, w: (m.x + m.w + 10).min(l.screen.0) - bx, h: (m.y + m.h + 10).min(l.screen.1) - by }, 4);
        if let (Some(mac), Some(mr)) = (&self.mac, l.view.behind(r))
            && let Some(at) = l.view.on_screen(mr)
        {
            c.blit(at, &mac.grey(mr, l.view.scale));
        }
        for &rule in &l.rules {
            c.fill(rule, 0);
        }
        if c.holds(l.status) {
            c.label(labels, l.status, &self.shown_status, false, l.status_scale);
        }
        let zoom = format!("{}×", self.zoom);
        for &(b, br) in &l.buttons {
            if !c.holds(br) {
                continue;
            }
            // Round icons, centred in the button's place; text in an outline.
            let icon = match b {
                BarButton::Close => Some(Icon::Close),
                BarButton::Turn => Some(Icon::Turn),
                BarButton::Write => Some(if self.writing.is_some() { Icon::PenOn } else { Icon::Pen }),
                // The Mac it switches to (MAC-12).
                BarButton::Switch => self.other.map(Source::icon),
                _ => None,
            };
            if let Some(icon) = icon {
                let d = br.w.min(br.h);
                c.icon(Rect { x: br.x + (br.w - d) / 2, y: br.y + (br.h - d) / 2, w: d, h: d }, icon);
                continue;
            }
            let (name, scale) = match b {
                BarButton::Board if self.board == Board::Pad => ("Keys", 1.0),
                BarButton::Board => ("Pad", 1.0),
                BarButton::Clean => ("Clean", 1.0),
                // MAC-18: the bigger the zoom, the bigger its label.
                BarButton::Zoom => (zoom.as_str(), 0.3 + 0.3 * self.zoom as f32),
                _ => ("", 1.0),
            };
            c.outline(br, 3);
            c.label(labels, br, name, true, scale);
        }
        let covered = |kr: Rect| self.writing.as_ref().is_some_and(|w| intersect(w.area, kr).is_some());
        for &(k, kr) in &l.keys {
            if c.holds(kr) && !covered(kr) {
                c.outline(kr, 3);
                c.label(labels, kr, k.label, true, 1.0);
            }
        }
        // MAC-19: the writing area: where to write, the writing, its buttons and keys, a note.
        if let Some(w) = &self.writing {
            c.outline(w.ink, 2);
            w.draw(&mut c.px, c.r);
            for &(b, br) in &w.buttons {
                if c.holds(br) {
                    c.outline(br, 3);
                    c.label(labels, br, b.label(), true, 1.0);
                }
            }
            for &(k, kr) in &w.keys {
                if c.holds(kr) {
                    c.outline(kr, 3);
                    c.label(labels, kr, k.label, true, 1.0);
                }
            }
            if c.holds(w.note_rect) {
                c.label(labels, w.note_rect, &w.note, false, 0.8);
            }
        }
        c.px
    }
}

/// The bar's buttons: Close first.
fn bar_buttons(other: Option<Source>) -> Vec<BarButton> {
    use BarButton::*;
    let mut b = vec![Close, Board, Clean];
    if other.is_some() {
        b.push(Switch);
    }
    b.extend([Zoom, Turn, Write]);
    b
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
    fn label(&mut self, labels: &dyn Labels, o: Rect, text: &str, centred: bool, scale: f32) {
        let o = self.local(o);
        labels.label(&mut self.px, self.r.w as usize, self.r.h as usize, o, text, centred, scale);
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
