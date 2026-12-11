//! The daemon's state machine (specs/app.md APP-1, ui.md, input.md IN-5..9, conversation.md).
//! Hardware is behind `Screen` and `Platform`; tests drive it with fakes.

use crate::capture::Geometry;
use crate::gesture::{Gesture, Gestures};
use crate::ink::{self, PenFrame};
use crate::llm::{Image, LlmEvent, Message, Part, Request, Role};
use crate::panel::{Drawing, Icon, Panel, Rect, View, changed_rows, draw_icon};
use crate::store::{Conversation, PageKey, SavedExchange};
use crate::text;
use crate::touch::{Contact, CornerConfig, CornerEvent, HotCorners};
use crate::viewer::{self, ViewPos};
use std::sync::Arc;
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
    /// CV-4: fastest black-and-white refresh (A2), for redraws while a finger or the pen moves.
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
    fn start_request(&mut self, id: u64, req: Request);
    fn cancel_request(&mut self, id: u64);
    /// CV-15: the open document and page, if it can be told (and saving is on).
    fn current_page(&mut self) -> Option<PageKey>;
    fn load_conversation(&mut self, key: &PageKey) -> Option<Conversation>;
    /// CV-14: write the conversation and these new images (encoded off the UI thread).
    fn save_conversation(&mut self, key: &PageKey, conv: Conversation, images: Vec<(String, Image)>);
    /// CV-17.
    fn clear_conversation(&mut self, key: &PageKey);
    /// CV-19: a saved image (PNG) of this page's conversation.
    fn load_image(&mut self, key: &PageKey, name: &str) -> Option<Vec<u8>>;
    /// C6: search or read Wikipedia; the outcome comes back through `App::on_wiki`.
    fn wiki(&mut self, id: u64, job: crate::reader::Job);
    /// C5: ask the web renderer; the outcome comes back through `App::on_web`.
    fn web(&mut self, id: u64, job: crate::web::Job);
    /// WEB-12: the addresses opened before, and keeping them.
    fn web_history(&mut self) -> crate::web::History;
    fn save_web_history(&mut self, h: &crate::web::History);
    /// IN-11: tell xochitl the reader is active (its sleep timer sees no input while ours is grabbed).
    fn keep_awake(&mut self);
    /// C12: start or stop the Mac service's frames, or send it input; frames come back through
    /// `App::on_mac`.
    fn mac(&mut self, cmd: crate::mac::Cmd);
    /// Wall clock, Unix seconds (saved with each answer).
    fn now_unix(&self) -> u64;
    /// MemAvailable in kB, if known.
    fn mem_available_kb(&self) -> Option<u64>;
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
    /// The first question's text (config `user_prompt`).
    pub user_prompt: String,
    /// Saved with each answer.
    pub model: String,
    /// C6: a Wikipedia server is configured (offer [W]).
    pub wiki: bool,
    /// C5: a web renderer is configured (offer [🌐]).
    pub web: bool,
    /// C11: the Claude shim's model name; empty: no Claude button.
    pub claude_model: String,
    /// C12: the Mac's timings and where it can run; None: no Mac button.
    pub mac: Option<crate::mac::Setup>,
}

/// IN-11: how often xochitl is told the reader is active, and for how long after the last input
/// (xochitl sleeps after `IdleSuspendDelay`, 5 min by default: after that much quiet it may).
const KEEP_AWAKE_EVERY: Duration = Duration::from_secs(60);
const KEEP_AWAKE_WHILE: Duration = Duration::from_secs(240);

/// CV-4: page-view redraws while a finger moves, at most this often.
const VIEW_INTERVAL: Duration = Duration::from_millis(250);
/// CV-9: live ink is refreshed at most this often (batched).
const INK_INTERVAL: Duration = Duration::from_millis(40);
/// CV-8: touch stays ignored this long after the pen leaves (palms lift up to ~0.8 s later).
const PALM_AFTER: Duration = Duration::from_millis(1000);
/// IN-5c: a pen in range that has sent nothing for this long is lying still, not in a hand.
const PEN_STILL: Duration = Duration::from_secs(2);
/// CV-8: contacts at least this big (ABS_MT_TOUCH_MAJOR) are palms; fingers are 4–14.
const PALM_MAJOR: i32 = 20;
/// Pen ink (question) and highlight (page view) widths and greys (CV-6, CV-10b).
const INK_W: f32 = 4.0;
const MARK_W: f32 = 7.0;
const MARK_GREY: u8 = 128;
/// Sent marks, drawn black in later views (they are "earlier ink" by then).
const OLD_MARK_W: f32 = 5.0;
/// Question crops: this much white around the writing.
const INK_PAD: f32 = 24.0;

/// CV-7, CV-10a: the user text of a follow-up, by what it carries.
pub const FOLLOW_UP_BOTH: &str = "The first image is the part of the page I'm looking at, with my new marks in grey. The second is my handwritten question.";
pub const FOLLOW_UP_INK: &str = "My follow-up question is handwritten in this image.";
pub const FOLLOW_UP_MARKS: &str = "The image is the part of the page I'm looking at, with my new marks in grey. Explain what I marked.";
/// CV-16: added to the first question when the page has saved questions from earlier.
/// The handwritten question: just the writing, with a margin, black on white (clipped to the
/// writing area `ir`).
fn ink_image(strokes: &[Vec<(f32, f32)>], ir: Rect, w: u32, h: u32) -> Option<Image> {
    ink::strokes_bbox(strokes, INK_PAD, w, h).map(|(x, y, bw, bh)| {
        let r = Rect { x, y, w: bw, h: bh };
        let r = Rect { x: r.x.max(ir.x), y: r.y.max(ir.y), ..r };
        let r = Rect { w: r.w.min(ir.x + ir.w - r.x), h: r.h.min(ir.y + ir.h - r.y), ..r };
        let mut img = vec![255u8; r.area()];
        for s in strokes {
            ink::draw_stroke(&mut img, r.w, s, (r.x as f32, r.y as f32), INK_W, 0);
        }
        Image::Gray(img, r.w, r.h)
    })
}

/// C8: one image of a question, grey 0..=255; `writing` = the handwriting (else the picture).
struct QImage {
    writing: bool,
    w: u32,
    h: u32,
    grey: Vec<u8>,
}

/// C8: a saved 4-bit PNG as grey 0..=255.
fn decode_grey(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, g) = crate::capture::decode_png_g4(png).ok()?;
    Some((w, h, g.into_iter().map(|v| v * 17).collect()))
}

/// C8: the question as it was asked, for the page view (`w × h`): the picture (the marked view,
/// or the page for a first question) fitted above, the handwriting below it (at most its own
/// size and 40 % of the height), each in a thin grey frame.
fn question_picture(w: u32, h: u32, imgs: &[QImage]) -> Vec<u8> {
    const M: u32 = 24;
    let mut out = vec![255u8; (w * h) as usize];
    let pic = imgs.iter().find(|i| !i.writing).map(|i| (i.w, i.h, &i.grey));
    let hand = imgs.iter().find(|i| i.writing).map(|i| (i.w, i.h, &i.grey));
    let (aw, ah) = (w.saturating_sub(2 * M) as f32, h.saturating_sub(2 * M) as f32);
    let hand_box = hand.map(|(hw, hh, _)| {
        let cap = if pic.is_some() { ah * 0.4 } else { ah };
        let s = (aw / hw as f32).min(cap / hh as f32).min(1.0);
        ((hw as f32 * s) as u32, (hh as f32 * s) as u32)
    });
    let below = hand_box.map_or(0, |(_, bh)| bh + M);
    if let Some((pw, ph, px)) = pic {
        let s = (aw / pw as f32).min((ah - below as f32) / ph as f32);
        let (dw, dh) = ((pw as f32 * s) as u32, (ph as f32 * s) as u32);
        let (x0, y0) = ((w - dw) / 2, M + (h - 2 * M - below - dh) / 2);
        blit_scaled(&mut out, w, (x0, y0, dw, dh), px, pw, ph);
        frame(&mut out, w, (x0, y0, dw, dh));
    }
    if let (Some((hw, hh, hp)), Some((dw, dh))) = (hand, hand_box) {
        let y0 = if pic.is_some() { h - M - dh } else { (h - dh) / 2 };
        let x0 = (w - dw) / 2;
        blit_scaled(&mut out, w, (x0, y0, dw, dh), hp, hw, hh);
        frame(&mut out, w, (x0, y0, dw, dh));
    }
    out
}

/// Box-filtered scale of `src` (`sw × sh`) into the rectangle `(x, y, dw, dh)` of `out`.
fn blit_scaled(out: &mut [u8], ow: u32, (x0, y0, dw, dh): (u32, u32, u32, u32), src: &[u8], sw: u32, sh: u32) {
    if dw == 0 || dh == 0 || src.len() < (sw * sh) as usize {
        return;
    }
    let (fx, fy) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    for y in 0..dh {
        let (sy0, sy1) = ((y as f32 * fy) as u32, (((y + 1) as f32 * fy) as u32).clamp((y as f32 * fy) as u32 + 1, sh));
        for x in 0..dw {
            let (sx0, sx1) = ((x as f32 * fx) as u32, (((x + 1) as f32 * fx) as u32).clamp((x as f32 * fx) as u32 + 1, sw));
            let (mut sum, mut n) = (0u32, 0u32);
            for sy in sy0..sy1 {
                let row = (sy * sw) as usize;
                for sx in sx0..sx1 {
                    sum += src[row + sx as usize] as u32;
                    n += 1;
                }
            }
            out[((y0 + y) * ow + x0 + x) as usize] = (sum / n.max(1)) as u8;
        }
    }
}

/// A 2 px grey frame just outside the rectangle (clipped to the image).
fn frame(out: &mut [u8], ow: u32, (x0, y0, w, h): (u32, u32, u32, u32)) {
    let oh = out.len() as u32 / ow;
    let (l, t) = (x0.saturating_sub(3), y0.saturating_sub(3));
    let (r, b) = ((x0 + w + 2).min(ow - 1), (y0 + h + 2).min(oh - 1));
    for y in t..=b {
        for x in l..=r {
            let edge = x < l + 2 || x + 2 > r || y < t + 2 || y + 2 > b;
            if edge {
                out[(y * ow + x) as usize] = 160;
            }
        }
    }
}

/// CV-19: the page goes with the first follow-up of a visit that only reviewed saved answers.
pub const REVIEW_PAGE: &str = "This is the page we talked about (that conversation is above), as it is now.";
pub const RESUMED: &str = " (We talked about this page before; that conversation is above. This is the page as it is now: focus on any new marks or writing.)";
/// APP-11: below this much free memory, don't ask (the request and page view need ~20 MB, and
/// running out makes the kernel kill a process, possibly xochitl).
const LOW_MEMORY_KB: u64 = 40_000;
/// CV-17: the bin needs a second tap within this time.
/// UI-19: a dot every this many seconds while waiting, so a long think doesn't look stuck.
const DOT_EVERY_S: u64 = 5;
const MAX_DOTS: usize = 24;
const TRASH_CONFIRM: Duration = Duration::from_secs(3);

/// A finished question and answer (CV-11).
struct Exchange {
    /// None for a first one (the page itself was the question). Otherwise how the question
    /// goes back to the model as text (CV-11a).
    question: Option<String>,
    answer: String,
    time: u64,
    model: String,
    /// Saved image files that went with the question (CV-14).
    images: Vec<String>,
}

impl Exchange {
    fn saved(&self) -> SavedExchange {
        SavedExchange {
            question: self.question.clone(),
            answer: self.answer.clone(),
            time: self.time,
            model: self.model.clone(),
            images: self.images.clone(),
        }
    }

    /// CV-16: an exchange from an earlier visit goes to the model as text only.
    fn earlier_question(&self) -> String {
        if let Some(q) = &self.question {
            return q.clone();
        }
        let first = first_line(&self.answer);
        if first.starts_with("Marked:") {
            format!("[Earlier, about this page (its image then isn't repeated). You read my marks as: {first}]")
        } else {
            "[Earlier, about this page (its image then isn't repeated): help me understand it.]".to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    /// Pressing a button with the pen: acts on lift, if still on it.
    Button(Icon),
    /// Writing the question (screen coordinates).
    Ink,
    /// Highlighting the page view.
    Mark,
    Nothing,
}

struct Stroke {
    target: Target,
    pts: Vec<(f32, f32)>,
}

/// C6: Wikipedia over the conversation (specs/wikipedia.md WIKI-10..).
struct WikiState {
    stage: Stage,
    /// The request or job whose outcome is awaited (others are stale).
    id: u64,
    /// The model's reading of the handwriting, as it streams.
    words: String,
    query: String,
    hits: Vec<crate::wiki::Hit>,
    layout: crate::reader::Layout,
    top: usize,
    /// The panel was maximised before (put back on leaving).
    was_max: bool,
}

/// C5: the web over the conversation (specs/web.md).
struct WebState {
    stage: WebStage,
    /// The request or job whose outcome is awaited (others are stale).
    id: u64,
    /// The model's reading of the handwriting, as it streams.
    words: String,
    /// The screen shown (kept while the next one loads, and under the writing area).
    page: Option<crate::web::Page>,
    /// The panel was maximised before (put back on leaving).
    was_max: bool,
    /// WEB-12: addresses opened before; the shortcuts shown on the writing page; the address
    /// being opened (remembered once it opens).
    history: crate::web::History,
    shortcuts: Vec<String>,
    opening: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum WebStage {
    /// The writing area is open: for an address or search (no page yet), or text to type.
    Writing,
    Reading,
    Loading(String),
    Shown,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Reading,
    Searching,
    Results,
    Opening(String),
    Article(String),
    Failed(String),
}

struct Active {
    id: u64,
    answer: String,
    thinking: bool,
    /// CV-19: this visit opened on the saved answers without asking (the page hadn't changed).
    review: bool,
    /// C4: what the model is looking up, until its answer starts.
    lookup: Option<String>,
    /// NET-2: waiting for the network ("Turning on Wi-Fi…"), until the model starts.
    network: Option<String>,
    /// C11 (CL-1): the Claude switch: ✎ and ↻ go to Claude while it's on (this visit only).
    claude_on: bool,
    /// The model of the current answer (CL-3: `claude` for a Claude answer).
    answer_model: String,
    /// UI-19: when the question was sent, and how many 5 s "still working" dots are shown.
    asked: Instant,
    dots: usize,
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
    /// What the panel shows now (grey, panel-sized), live ink included.
    shown: Option<Vec<u8>>,
    /// Fast frames were drawn on the panel (live ink): the next panel redraw is a full one.
    panel_ghosts: bool,
    touch_grabbed: bool,
    gestures: Gestures,
    // --- page view (CV-2..5)
    /// The trigger-time snapshot: sent with every request, and the page view's source.
    raw: Arc<Vec<u8>>,
    geom: Geometry,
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
    /// What the page view shows now (grey, view-sized), live marks included.
    view_img: Option<Vec<u8>>,
    /// C6: the writing area is for Wikipedia search words; Wikipedia is shown over the answer.
    wiki_writing: bool,
    wiki: Option<WikiState>,
    /// C5: the web is shown over the answer.
    web: Option<WebState>,
    /// C12: the Mac has the whole screen; the id its frames come with.
    mac: Option<crate::mac::Session>,
    mac_id: u64,
    /// MAC-19: the reading of handwriting for the Mac (its request id), and the text so far.
    mac_read: Option<(u64, String)>,
    /// C7: the panel covers the whole screen; it was maximised for this answer's drawing once
    /// (so restoring sticks); the last drawing rendered (its SVG and image).
    max: bool,
    auto_maxed: bool,
    drawing: Option<(String, Arc<Drawing>)>,
    /// C8: the page view shows the shown answer's question instead (its saved images, grey),
    /// loaded for that answer (`viewing`).
    show_q: bool,
    q_imgs: Option<(Option<usize>, Vec<QImage>)>,
    // --- conversation (CV-6..12)
    exchanges: Vec<Exchange>,
    /// The current question was a follow-up; `Some(true)` if it came with marks.
    follow_up: Option<bool>,
    /// CV-12: an earlier exchange shown instead of the current one.
    viewing: Option<usize>,
    writing: bool,
    /// The handwritten question, screen coordinates.
    ink: Vec<Vec<(f32, f32)>>,
    /// New highlights (page coordinates), and ones already sent.
    marks: Vec<Vec<(f32, f32)>>,
    old_marks: Vec<Vec<(f32, f32)>>,
    stroke: Option<Stroke>,
    /// Live ink drawn but not yet refreshed.
    ink_refresh: Option<Rect>,
    last_ink_flush: Option<Instant>,
    // --- saved conversation (CV-14..17)
    key: Option<PageKey>,
    /// `exchanges[..loaded]` are from earlier visits: they go to the model as text only.
    loaded: usize,
    /// This page has a saved conversation (offer the bin).
    on_disk: bool,
    /// Images of the current question, not yet saved, and their file names.
    cur_images: Vec<(String, Image)>,
    cur_names: Vec<String>,
    trash_armed: Option<Instant>,
    /// A short message in the status line, until the given time.
    notice: Option<(String, Instant)>,
    // --- palm rejection (CV-8)
    pen_near: bool,
    /// IN-11: the last keep-awake nudge for xochitl (the trigger counts as one).
    nudged: Instant,
    pen_left: Option<Instant>,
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
    /// MAC-17, MAC-18: the Mac's way up and zoom when it was last closed.
    mac_view: Option<(crate::mac::Orientation, u32)>,
    /// IN-5c: the pen near the screen while the panel is down (and its last event), or when
    /// it left.
    idle_pen_near: Option<Instant>,
    idle_pen_left: Option<Instant>,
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

/// Cut `r` out of a packed image `w` pixels wide, `bpp` bytes per pixel.
fn crop_bpp(img: &[u8], w: u32, r: Rect, bpp: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.area() * bpp);
    for y in r.y..r.y + r.h {
        let s = (y * w + r.x) as usize * bpp;
        out.extend_from_slice(&img[s..s + r.w as usize * bpp]);
    }
    out
}

/// Cut `r` out of an RGB565 image whose rows are `stride` bytes apart.
fn crop_rows(img: &[u8], stride: u32, r: Rect) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.area() * 2);
    for y in r.y..r.y + r.h {
        let s = (y * stride + r.x * 2) as usize;
        out.extend_from_slice(&img[s..s + r.w as usize * 2]);
    }
    out
}

fn union(a: Option<Rect>, b: Rect) -> Rect {
    let Some(a) = a else { return b };
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (x1, y1) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
    Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

fn contains(r: &Rect, x: f32, y: f32, pad: f32) -> bool {
    x >= r.x as f32 - pad && x < (r.x + r.w) as f32 + pad && y >= r.y as f32 - pad && y < (r.y + r.h) as f32 + pad
}

fn clamp_to(r: &Rect, (x, y): (f32, f32)) -> (f32, f32) {
    (x.clamp(r.x as f32, (r.x + r.w) as f32 - 1.0), y.clamp(r.y as f32, (r.y + r.h) as f32 - 1.0))
}

fn seg_rect(a: (f32, f32), b: (f32, f32), width: f32, w: u32, h: u32) -> Option<Rect> {
    ink::seg_bbox(a, b, width / 2.0 + 1.0, w, h).map(|(x0, y0, x1, y1)| Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// CV-11a: how an earlier follow-up goes back to the model: the model's own reading of it (its
/// `Q:` line), since the handwriting image isn't re-sent.
/// CL-9: the shim starts Claude's answers with this.
pub const FROM_CLAUDE: &str = "From Claude:";

/// An answer's first line, without a leading "From Claude:" (CL-9).
fn first_line(answer: &str) -> &str {
    let first = answer.trim_start().lines().next().unwrap_or("").trim();
    first.strip_prefix(FROM_CLAUDE).map_or(first, str::trim)
}

fn question_text(answer: &str, marks: bool) -> String {
    let first = first_line(answer);
    let read = first.strip_prefix("Q:").map(str::trim).filter(|q| !q.is_empty()).unwrap_or("(not shown)");
    let with = if marks { ", with new marks on a view of the page" } else { "" };
    format!("[My handwritten follow-up question{with}. You read it as: {read}]")
}

impl<S: Screen, P: Platform> App<S, P> {
    pub fn new(screen: S, platform: P, panel: Panel, settings: Settings) -> Self {
        let (w, h) = screen.size();
        let corners = HotCorners::new(CornerConfig::new(w, h, settings.corner_px, settings.hold_s));
        App { screen, platform, panel, settings, corners, snapshot: None, active: None, contacts: Vec::new(), next_id: 1, mac_view: None, idle_pen_near: None, idle_pen_left: None }
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// IN-5c: the pen is near and in use (it sent something lately: a pen lying still in range
    /// sends nothing and mustn't block the trigger forever), or left less than `PALM_AFTER` ago.
    fn idle_pen_blocks(&self, now: Instant) -> bool {
        self.idle_pen_near.is_some_and(|t| now.duration_since(t) < PEN_STILL)
            || self.idle_pen_left.is_some_and(|t| now.duration_since(t) < PALM_AFTER)
    }

    /// Current panel content (for tests and logs).
    pub fn view(&self) -> Option<View> {
        self.active.as_ref().map(|a| self.make_view(a).0)
    }

    pub fn on_touch(&mut self, now: Instant, contacts: Vec<Contact>) {
        self.contacts = contacts;
        if self.active.is_none() {
            let ev = if self.idle_pen_blocks(now) { self.corners.block(&self.contacts) } else { self.corners.update(now, &self.contacts) };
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
                let data = crop_rows(&a.raw, a.geom.stride, r);
                self.screen.write_rect(r, &data);
                self.screen.refresh(r, false);
            }
            a.gestures.update(now, &self.contacts);
            return;
        }
        if a.mac.is_some() {
            // C12 (MAC-7); CV-8: while the pen is near, new contacts are the hand holding it.
            let palm = a.pen_near || a.pen_left.is_some_and(|t| now.duration_since(t) < PALM_AFTER);
            if !self.contacts.is_empty() {
                a.last_input = now;
            }
            let contacts = self.contacts.clone();
            self.mac_do(now, |s| s.on_touch(now, contacts, palm));
            return;
        }
        // CV-8: a hand resting on the screen while writing is not a gesture.
        // Contacts that touch down meanwhile stay ignored until they lift.
        if a.pen_near || a.pen_left.is_some_and(|t| now.duration_since(t) < PALM_AFTER) {
            for c in &self.contacts {
                a.gestures.ignore(c.id);
            }
            return;
        }
        for c in self.contacts.iter().filter(|c| c.major >= PALM_MAJOR) {
            a.gestures.ignore(c.id);
        }
        let events = a.gestures.update(now, &self.contacts);
        if !self.contacts.is_empty() || !events.is_empty() {
            a.last_input = now;
        }
        for ev in events {
            self.on_gesture(now, ev);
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

    /// CV-6: the pen button is offered once there's an answer to follow up on.
    fn can_ask(a: &Active) -> bool {
        // This visit's first answer must be there: follow-ups build on it.
        a.done && !a.writing && (!a.answer.trim().is_empty() || a.exchanges.len() > a.loaded || a.review)
    }

    /// CV-19: is there an answer of this visit (asked, being asked or done)? Not when the visit
    /// only opened the saved ones.
    fn has_current(a: &Active) -> bool {
        !a.review || a.exchanges.len() > a.loaded || !a.done || !a.answer.trim().is_empty()
    }

    /// The buttons' flags for the status line (the rest of the View left empty).
    fn flags(&self, a: &Active) -> View {
        if a.wiki.is_some() || a.web.is_some() {
            return View { reading: true, ..View::default() };
        }
        View {
            pen: Self::can_ask(a),
            question: Self::has_question(a),
            ask: !Self::has_current(a) && !a.writing,
            trash: Self::show_trash(a),
            max: (!a.writing).then_some(a.max),
            wiki: self.settings.wiki && Self::can_ask(a) && !a.writing,
            web_button: self.settings.web && Self::can_ask(a) && !a.writing,
            mac_button: self.mac_offers(crate::mac::Source::Local) && Self::can_ask(a) && !a.writing,
            mac_net_button: self.mac_offers(crate::mac::Source::Network) && Self::can_ask(a) && !a.writing,
            claude: (!self.settings.claude_model.is_empty() && (Self::can_ask(a) || a.writing)).then_some(a.claude_on),
            ..View::default()
        }
    }

    /// The answer on screen: an earlier one (CV-12) or the current one.
    fn shown_answer(a: &Active) -> &str {
        match a.viewing.and_then(|i| a.exchanges.get(i)) {
            Some(ex) => &ex.answer,
            None => &a.answer,
        }
    }

    /// C7: maximise the panel (whole screen) or put it back over the lower half.
    fn set_max(&mut self, on: bool) {
        let Some(a) = self.active.as_mut() else { return };
        if a.max == on {
            return;
        }
        a.max = on;
        self.panel.set_full(on);
        a.shown = None;
        a.dirty = true;
        a.last_draw = None;
        if !on {
            // The page view comes back in the top half.
            a.view_dirty = true;
            a.last_view_draw = None;
            a.ghosts = true;
        }
    }

    /// C7: render the shown answer's drawing if it's complete and not rendered yet.
    fn ensure_drawing(&mut self) {
        let Some(a) = self.active.as_ref() else { return };
        if !a.max {
            return;
        }
        let crate::drawing::Svg::Complete(svg) = crate::drawing::split(Self::shown_answer(a)).1 else { return };
        if a.drawing.as_ref().is_some_and(|(s, _)| *s == svg) {
            return;
        }
        let t0 = Instant::now();
        let r = self.panel.render_drawing(&svg);
        eprintln!("rm1-llm: drawing rendered in {:?}{}", t0.elapsed(), r.as_ref().err().map_or(String::new(), |e| format!(": {e}")));
        let d = r.unwrap_or_else(|_| {
            let (w, h) = self.panel.drawing_size();
            Drawing { w, h, grey: vec![255; (w * h) as usize] }
        });
        self.active.as_mut().unwrap().drawing = Some((svg, Arc::new(d)));
    }

    /// C8: names of the images that went with the shown answer's question.
    fn question_names(a: &Active) -> &[String] {
        match a.viewing {
            Some(i) => a.exchanges.get(i).map_or(&[], |e| &e.images),
            None => &a.cur_names,
        }
    }

    /// C8: offer [?] when the shown answer's question has images (not while writing).
    fn has_question(a: &Active) -> bool {
        !a.writing && Self::has_current_or_viewing(a) && !Self::question_names(a).is_empty()
    }

    fn has_current_or_viewing(a: &Active) -> bool {
        a.viewing.is_some() || Self::has_current(a)
    }

    /// C8: show the page view again instead of the question.
    fn hide_question(a: &mut Active) {
        if a.show_q {
            a.show_q = false;
            a.view_dirty = true;
            a.last_view_draw = None;
            a.dirty = true;
        }
    }

    /// C8: the shown answer's question images, grey 0..=255: from memory if not saved yet,
    /// else from the conversation's folder. A picture (`-view`/`-page`) first, then the writing.
    fn question_images(&mut self) -> Vec<QImage> {
        let a = self.active.as_ref().unwrap();
        let names = Self::question_names(a).to_vec();
        let mut out = Vec::new();
        for name in names {
            let a = self.active.as_ref().unwrap();
            let img = match a.cur_images.iter().find(|(n, _)| *n == name).map(|(_, i)| i.clone()) {
                Some(Image::Gray(g, w, h)) => Some((w, h, g)),
                Some(Image::Raw(raw, g)) => Some((g.width, g.height, viewer::snapshot_gray(&raw, &g))),
                Some(Image::Png(p)) => decode_grey(&p),
                None => {
                    let key = a.key.clone();
                    key.and_then(|k| self.platform.load_image(&k, &name)).and_then(|p| decode_grey(&p))
                }
            };
            out.extend(img.map(|(w, h, grey)| QImage { writing: name.ends_with("-question.png"), w, h, grey }));
        }
        out
    }

    fn show_trash(a: &Active) -> bool {
        a.key.is_some() && a.on_disk
    }

    fn ink_rect(&self) -> Rect {
        let (p, ia) = (self.panel.rect, self.panel.ink_area());
        Rect { x: p.x + ia.x, y: p.y + ia.y, ..ia }
    }

    /// Buttons on screen, in screen coordinates.
    fn buttons(&self, a: &Active) -> Vec<(Icon, Rect)> {
        if a.hidden {
            // CV-2: floating at the bottom right while the panel is hidden.
            let (w, h) = self.screen.size();
            let d = self.panel.icon_size();
            let m = 24;
            let close = Rect { x: w - m - d, y: h - m - d, w: d, h: d };
            let show = Rect { x: close.x - d - d / 2, ..close };
            return vec![(Icon::Close, close), (Icon::Show, show)];
        }
        let p = self.panel.rect;
        let mut out = self.panel.status_buttons(&self.flags(a));
        if a.writing {
            out.extend(self.panel.write_buttons());
        }
        out.into_iter().map(|(i, r)| (i, Rect { x: p.x + r.x, y: p.y + r.y, ..r })).collect()
    }

    fn press(&mut self, now: Instant, icon: Icon) {
        let Some(a) = self.active.as_mut() else { return };
        match icon {
            Icon::Close => self.dismiss(),
            Icon::Hide => {
                self.set_max(false);
                self.set_hidden(true);
            }
            Icon::Show => self.set_hidden(false),
            Icon::Wiki => {
                if Self::can_ask(a) {
                    self.set_max(false);
                    let a = self.active.as_mut().unwrap();
                    Self::hide_question(a);
                    a.writing = true;
                    a.wiki_writing = true;
                    a.auto = false;
                    a.ink.clear();
                    a.dirty = true;
                    a.last_draw = None;
                }
            }
            Icon::Web => {
                if Self::can_ask(a) {
                    // WEB-1: straight to the whole screen, the writing area open.
                    Self::hide_question(a);
                    let was_max = a.max;
                    a.writing = true;
                    a.auto = false;
                    a.ink.clear();
                    a.max = false; // so set_max redraws everything
                    self.set_max(true);
                    let history = self.platform.web_history();
                    let n = (self.panel.lines_per_page_writing().saturating_sub(2) / 2).min(8);
                    let shortcuts = crate::web::shortcuts(&history, n);
                    let a = self.active.as_mut().unwrap();
                    a.web = Some(WebState { stage: WebStage::Writing, id: u64::MAX, words: String::new(), page: None, was_max, history, shortcuts, opening: None });
                }
            }
            Icon::Mac | Icon::MacNet => {
                if Self::can_ask(a) {
                    let source = if icon == Icon::Mac { crate::mac::Source::Local } else { crate::mac::Source::Network };
                    self.mac_open(now, source);
                }
            }
            // The Mac's own bar (MAC-17, MAC-19), never on the answer panel.
            Icon::Turn | Icon::PenOn => {}
            Icon::Back if a.web.is_some() => self.web_back(now),
            Icon::Back => self.wiki_back(),
            Icon::Max => self.set_max(true),
            Icon::Restore => self.set_max(false),
            Icon::Question => {
                if a.show_q {
                    Self::hide_question(a);
                } else {
                    a.show_q = true;
                    a.q_imgs = None;
                    a.view_dirty = true;
                    a.last_view_draw = None;
                    a.dirty = true;
                    a.auto = false;
                }
            }
            Icon::Claude | Icon::ClaudeOn => {
                // CL-1: switch where questions go.
                a.claude_on = !a.claude_on;
                a.dirty = true;
                a.last_draw = None;
            }
            Icon::Pen => {
                if Self::can_ask(a) {
                    // Writing needs the page view for marks.
                    self.set_max(false);
                    let a = self.active.as_mut().unwrap();
                    Self::hide_question(a);
                    a.writing = true;
                    a.auto = false;
                    a.ink.clear();
                    a.dirty = true;
                    a.last_draw = None;
                }
            }
            Icon::Clear | Icon::Cancel => {
                a.ink.clear();
                if !a.marks.is_empty() {
                    a.marks.clear();
                    a.view_dirty = true;
                    a.last_view_draw = None;
                }
                if icon == Icon::Cancel {
                    a.writing = false;
                    a.wiki_writing = false;
                    if a.web.is_some() {
                        // C5: back to the page, or out of the web if there's none yet.
                        let has_page = a.web.as_ref().is_some_and(|w| w.page.is_some());
                        if has_page {
                            a.web.as_mut().unwrap().stage = WebStage::Shown;
                        } else {
                            self.web_exit();
                            return;
                        }
                    }
                }
                a.dirty = true;
                a.last_draw = None;
            }
            Icon::Send if a.wiki_writing => self.wiki_send(),
            Icon::Send if a.web.is_some() => self.web_send(),
            Icon::Send => self.send(now),
            Icon::Ask => self.ask_page(now),
            Icon::Trash => {
                if a.trash_armed.is_some_and(|t| now.duration_since(t) < TRASH_CONFIRM) {
                    // CV-17: the earlier visits' questions go; this visit's stay on screen (and
                    // are saved again if the conversation goes on).
                    if let Some(key) = &a.key {
                        self.platform.clear_conversation(key);
                    }
                    let n = a.loaded;
                    a.exchanges.drain(..n);
                    for ex in &mut a.exchanges {
                        ex.images.clear();
                    }
                    a.cur_names.clear();
                    Self::hide_question(a);
                    a.loaded = 0;
                    a.on_disk = false;
                    a.viewing = None;
                    a.trash_armed = None;
                    a.notice = Some(("Saved questions deleted".into(), now + TRASH_CONFIRM));
                    a.shown = None;
                    if a.review && a.exchanges.is_empty() {
                        // CV-19: nothing left to review: ask about the page afresh.
                        self.ask_page(now);
                        return;
                    }
                } else {
                    a.trash_armed = Some(now);
                    a.notice = Some(("Tap the bin again to delete".into(), now + TRASH_CONFIRM));
                }
                a.dirty = true;
                a.last_draw = None;
            }
        }
    }

    /// CV-11, CV-16: the conversation so far as messages, then `new` as the newest user turn.
    /// CV-19: in a visit that opened on the saved answers, the page goes with the first follow-up.
    fn build_request(&self, a: &Active, new: Vec<Part>) -> Request {
        let mut messages = Vec::new();
        let text = |t: String| vec![Part::Text(t)];
        for ex in &a.exchanges[..a.loaded] {
            messages.push(Message { role: Role::User, parts: text(ex.earlier_question()) });
            messages.push(Message { role: Role::Assistant, parts: text(crate::drawing::for_history(&ex.answer)) });
        }
        let intro = if a.review { REVIEW_PAGE.to_string() } else { self.first_prompt(a) };
        let mut page = Some(vec![Part::Text(intro), Part::Image(Image::Raw(a.raw.clone(), a.geom))]);
        for ex in &a.exchanges[a.loaded..] {
            let mut parts = page.take().unwrap_or_default();
            if let Some(q) = &ex.question {
                parts.push(Part::Text(q.clone()));
            }
            messages.push(Message { role: Role::User, parts });
            messages.push(Message { role: Role::Assistant, parts: text(crate::drawing::for_history(&ex.answer)) });
        }
        let mut parts = if a.review { page.take().unwrap_or_default() } else { Vec::new() };
        parts.extend(new);
        messages.push(Message { role: Role::User, parts });
        Request { follow_up: messages.len() > 1, messages, read_words: None, claude: a.claude_on && !self.settings.claude_model.is_empty(), user: a.key.as_ref().map(|k| format!("{}/{}", k.doc, k.page)) }
    }

    /// CV-19: ask about the page as a first question (the ↻ button of a reviewing visit).
    fn ask_page(&mut self, now: Instant) {
        let Some(a) = self.active.as_mut() else { return };
        if Self::has_current(a) || a.writing {
            return;
        }
        a.review = false;
        a.auto_maxed = false;
        Self::hide_question(a);
        let id = self.next_id;
        self.next_id += 1;
        a.id = id;
        a.follow_up = None;
        a.answer.clear();
        a.thinking = false;
        a.lookup = None;
        a.asked = now;
        a.dots = 0;
        a.truncated = false;
        a.error = None;
        a.done = false;
        a.top = 0;
        a.auto = self.settings.read_wpm > 0.0;
        a.next_scroll = None;
        a.viewing = None;
        let name = format!("q{}-page.png", a.exchanges.len() + 1);
        a.cur_names = vec![name.clone()];
        a.cur_images = vec![(name, Image::Raw(a.raw.clone(), a.geom))];
        a.dirty = true;
        a.last_draw = None;
        let a = self.active.as_ref().unwrap();
        let page = vec![Part::Text(self.first_prompt(a)), Part::Image(Image::Raw(a.raw.clone(), a.geom))];
        let req = self.build_request(a, page);
        let model = if req.claude { self.settings.claude_model.clone() } else { self.settings.model.clone() };
        self.active.as_mut().unwrap().answer_model = model;
        self.platform.start_request(id, req);
        self.redraw_if_due(now);
    }

    fn first_prompt(&self, a: &Active) -> String {
        if a.loaded > 0 { format!("{}{RESUMED}", self.settings.user_prompt) } else { self.settings.user_prompt.clone() }
    }

    /// CV-14: save after each complete answer: everything so far plus the new images.
    fn save(&mut self) {
        let Some(a) = self.active.as_mut() else { return };
        let Some(key) = a.key.clone() else { return };
        if a.answer.trim().is_empty() || a.error.is_some() {
            return;
        }
        let mut exchanges: Vec<SavedExchange> = a.exchanges.iter().map(Exchange::saved).collect();
        exchanges.push(SavedExchange {
            question: a.follow_up.map(|marks| question_text(&a.answer, marks)),
            answer: a.answer.trim().to_string(),
            time: self.platform.now_unix(),
            model: a.answer_model.clone(),
            images: a.cur_names.clone(),
        });
        let conv = Conversation { version: 1, document: key.doc.clone(), name: key.name.clone(), page: key.page + 1, exchanges };
        let images = std::mem::take(&mut a.cur_images);
        a.on_disk = true;
        self.platform.save_conversation(&key, conv, images);
    }

    fn on_gesture(&mut self, now: Instant, ev: Gesture) {
        let Some(a) = self.active.as_ref() else { return };
        let hidden = a.hidden;
        let vr = self.view_rect(hidden);
        let max = a.max;
        let in_view = |x: f32, y: f32| !max && vr.h > 40 && contains(&Rect { x: vr.x + 20, y: vr.y + 20, w: vr.w - 40, h: vr.h - 40 }, x, y, 0.0);
        match ev {
            Gesture::Tap { x, y } => {
                // Generous hit area: buttons are small targets for a finger.
                let hit = self.buttons(a).into_iter().find(|(_, r)| contains(r, x, y, 20.0)).map(|(i, _)| i);
                if let Some(icon) = hit {
                    self.press(now, icon);
                } else if self.wiki_tap(y) || self.web_tap(x, y) {
                    self.redraw_if_due(now);
                } else if in_view(x, y) {
                    // C8: a tap on the question picture brings the page back.
                    Self::hide_question(self.active.as_mut().unwrap());
                } // CV-1: a tap elsewhere does nothing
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
                if a.in_view && a.show_q {
                    // C8: touching the picture brings the page back (this touch only does that).
                    Self::hide_question(a);
                    a.in_view = false;
                }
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

    /// CV-6, CV-8, CV-10: the pen. Writes in the sub-panel, highlights on the page view, presses
    /// buttons; its presence near the screen turns touch off (palm rejection).
    pub fn on_pen(&mut self, now: Instant, f: PenFrame) {
        if self.active.is_none() {
            // IN-5c: a hand writing or resting near the pen doesn't trigger.
            if f.in_range {
                self.idle_pen_near = Some(now);
                let ev = self.corners.block(&self.contacts);
                self.on_corner(now, ev);
            } else if self.idle_pen_near.take().is_some() {
                self.idle_pen_left = Some(now);
            }
            return;
        }
        let Some(a) = self.active.as_mut() else { return };
        if f.in_range {
            a.last_input = now;
        }
        if f.in_range && !a.pen_near {
            a.pen_near = true;
            // Whatever touches the screen now is the hand holding the pen: cancel its gesture.
            a.gestures = Gestures::new(&self.contacts);
            if a.in_view {
                a.in_view = false;
                a.moving = false;
                a.view_dirty = true;
                a.last_view_draw = None;
            }
        } else if !f.in_range && a.pen_near {
            a.pen_near = false;
            a.pen_left = Some(now);
        }
        if a.mac.is_some() {
            self.mac_do(now, |s| s.on_pen(now, f)); // C12 (MAC-5): the pen is the mouse
            return;
        }
        let p = (f.x, f.y);
        let down = f.in_range && f.down;
        match (a.stroke.is_some(), down) {
            (false, true) => self.stroke_start(now, p),
            (true, true) => self.stroke_move(now, p),
            (true, false) => self.stroke_end(now, p),
            (false, false) => {}
        }
        self.flush_ink(now, false);
        self.redraw_view(now);
        self.redraw_if_due(now);
    }

    fn stroke_start(&mut self, now: Instant, p: (f32, f32)) {
        let a = self.active.as_ref().unwrap();
        let vr = self.view_rect(a.hidden);
        let button = self.buttons(a).into_iter().find(|(_, r)| contains(r, p.0, p.1, 10.0)).map(|(i, _)| i);
        let reading_results = a.wiki.as_ref().is_some_and(|w| w.stage == Stage::Results);
        let on_web = a.web.is_some() && (!a.writing || (!contains(&self.ink_rect(), p.0, p.1, 0.0) && self.web_shortcut_at(p.1).is_some()));
        let target = if let Some(icon) = button {
            Target::Button(icon)
        } else if on_web {
            // C5: the pen taps the page too (follows a link, focuses a box).
            if self.web_tap(p.0, p.1) {
                self.redraw_if_due(now);
            }
            Target::Nothing
        } else if reading_results {
            // C6: the pen picks a result too.
            if self.wiki_tap(p.1) {
                self.redraw_if_due(now);
            }
            Target::Nothing
        } else if a.writing && !a.hidden && contains(&self.ink_rect(), p.0, p.1, 0.0) {
            Target::Ink
        } else if contains(&vr, p.0, p.1, 0.0) && a.show_q {
            // C8: the pen on the question picture brings the page back; it doesn't mark.
            let a = self.active.as_mut().unwrap();
            Self::hide_question(a);
            Target::Nothing
        } else if contains(&vr, p.0, p.1, 0.0) {
            Target::Mark
        } else {
            Target::Nothing
        };
        let a = self.active.as_mut().unwrap();
        a.stroke = Some(Stroke { target, pts: vec![p] });
        self.draw_segment(now, p, p);
    }

    fn stroke_move(&mut self, now: Instant, p: (f32, f32)) {
        let a = self.active.as_mut().unwrap();
        let s = a.stroke.as_mut().unwrap();
        let last = *s.pts.last().unwrap();
        if (p.0 - last.0).hypot(p.1 - last.1) < 1.5 || !matches!(s.target, Target::Ink | Target::Mark) {
            return;
        }
        s.pts.push(p);
        self.draw_segment(now, last, p);
    }

    fn stroke_end(&mut self, now: Instant, p: (f32, f32)) {
        let ir = self.ink_rect();
        let vr = self.view_rect(self.active.as_ref().unwrap().hidden);
        let a = self.active.as_mut().unwrap();
        let s = a.stroke.take().unwrap();
        match s.target {
            Target::Button(icon) => {
                let a = self.active.as_ref().unwrap();
                if self.buttons(a).into_iter().any(|(i, r)| i == icon && contains(&r, p.0, p.1, 10.0)) {
                    self.press(now, icon);
                }
            }
            Target::Ink => a.ink.push(s.pts.iter().map(|&q| clamp_to(&ir, q)).collect()),
            Target::Mark => {
                let pos = a.pos;
                let pts: Vec<(f32, f32)> = s.pts.iter().map(|&q| clamp_to(&vr, q)).collect();
                let to_page = |(x, y): (f32, f32)| (pos.cx + (x - vr.w as f32 / 2.0) / pos.zoom, pos.cy + (y - vr.h as f32 / 2.0) / pos.zoom);
                a.marks.push(pts.iter().map(|&q| to_page(q)).collect());
                // The grey only shows properly after a clean refresh (live ink is black and white).
                let mut bbox = None;
                for i in 0..pts.len() {
                    if let Some(r) = seg_rect(pts[i.saturating_sub(1)], pts[i], MARK_W, vr.w, vr.h) {
                        bbox = Some(union(bbox, r));
                    }
                }
                if let Some(r) = bbox {
                    self.flush_ink(now, true);
                    self.screen.refresh(r, true);
                }
                // CV-10a: marking something opens the question area, if it isn't open yet.
                let a = self.active.as_mut().unwrap();
                if Self::can_ask(a) && !a.hidden {
                    self.press(now, Icon::Pen);
                }
            }
            Target::Nothing => {}
        }
    }

    /// Draw one segment of the current stroke, straight into what's on screen.
    fn draw_segment(&mut self, now: Instant, p0: (f32, f32), p1: (f32, f32)) {
        let (w, h) = self.screen.size();
        let target = self.active.as_ref().unwrap().stroke.as_ref().unwrap().target;
        match target {
            Target::Ink => {
                let ir = self.ink_rect();
                let pr = self.panel.rect;
                let (p0, p1) = (clamp_to(&ir, p0), clamp_to(&ir, p1));
                let a = self.active.as_mut().unwrap();
                let Some(shown) = a.shown.as_mut() else { return };
                ink::draw_stroke(shown, pr.w, &[p0, p1], (pr.x as f32, pr.y as f32), INK_W, 0);
                let Some(r) = seg_rect(p0, p1, INK_W, w, h) else { return };
                let local = Rect { x: r.x - pr.x, y: r.y - pr.y, ..r };
                self.screen.write_rect(r, &gray_to_rgb565(&crop_bpp(shown, pr.w, local, 1)));
                a.ink_refresh = Some(union(a.ink_refresh, r));
            }
            Target::Mark => {
                self.ensure_view_drawn(now);
                let a = self.active.as_ref().unwrap();
                let vr = self.view_rect(a.hidden);
                let (p0, p1) = (clamp_to(&vr, p0), clamp_to(&vr, p1));
                let a = self.active.as_mut().unwrap();
                let Some(img) = a.view_img.as_mut() else { return };
                ink::draw_stroke(img, vr.w, &[p0, p1], (0.0, 0.0), MARK_W, MARK_GREY);
                let Some(r) = seg_rect(p0, p1, MARK_W, vr.w, vr.h) else { return };
                self.screen.write_rect(r, &gray_to_rgb565(&crop_bpp(img, vr.w, r, 1)));
                a.ink_refresh = Some(union(a.ink_refresh, r));
            }
            _ => {}
        }
    }

    /// CV-9: refresh live ink, batched.
    fn flush_ink(&mut self, now: Instant, force: bool) {
        let Some(a) = self.active.as_mut().filter(|a| a.mac.is_none()) else { return };
        let Some(r) = a.ink_refresh else { return };
        if !force && a.last_ink_flush.is_some_and(|t| now.duration_since(t) < INK_INTERVAL) {
            return;
        }
        a.ink_refresh = None;
        a.last_ink_flush = Some(now);
        if r.y >= self.panel.rect.y && !a.hidden {
            a.panel_ghosts = true;
        }
        self.screen.refresh_fast(r);
    }

    /// The page view must be ours (not xochitl's pixels) before marks are drawn on it.
    fn ensure_view_drawn(&mut self, now: Instant) {
        let a = self.active.as_mut().unwrap();
        if a.view_img.is_none() {
            a.view_dirty = true;
            a.moving = false;
            a.last_view_draw = None;
            self.redraw_view(now);
        }
    }

    /// C5 (WEB-1, WEB-7): the handwriting goes to the model to be read: an address or search
    /// words, or (a box on the page has the focus) the text to type.
    fn web_send(&mut self) {
        let (w, h) = self.screen.size();
        let ir = self.ink_rect();
        let a = self.active.as_ref().unwrap();
        let Some(img) = ink_image(&a.ink, ir, w, h) else { return };
        let typing = a.web.as_ref().is_some_and(|w| w.page.is_some());
        let purpose = if typing { crate::llm::ReadFor::Typing } else { crate::llm::ReadFor::Web };
        let id = self.next_id;
        self.next_id += 1;
        self.platform.start_request(id, crate::llm::Request::read_words(img, purpose));
        let a = self.active.as_mut().unwrap();
        a.writing = false;
        a.ink.clear();
        let web = a.web.as_mut().unwrap();
        web.stage = WebStage::Reading;
        web.id = id;
        web.words.clear();
        a.dirty = true;
        a.last_draw = None;
    }

    /// C5 (WEB-2): open an address (written, or a shortcut).
    fn web_open(&mut self, q: String) {
        eprintln!("rm1-llm: web open {q:?}");
        let wa = self.panel.web_area();
        if let Some(w) = self.active.as_mut().and_then(|a| a.web.as_mut()) {
            w.opening = Some(q.clone());
        }
        let a = self.active.as_mut().unwrap();
        a.writing = false;
        a.ink.clear();
        self.web_job(crate::web::Job::Open { q: q.clone(), w: wa.w, h: wa.h }, &format!("Web: \u{201c}{q}\u{201d}…"));
    }

    /// WEB-12: the line of the writing page's shortcut list at screen row `y`, if any.
    fn web_shortcut_at(&self, y: f32) -> Option<String> {
        let a = self.active.as_ref()?;
        let w = a.web.as_ref().filter(|w| w.stage == WebStage::Writing && w.page.is_none())?;
        let pr = self.panel.rect;
        let line = (y >= pr.y as f32).then(|| self.panel.line_at(y as u32 - pr.y)).flatten()?;
        // Line 0 is the caption, then a shortcut on every other line.
        (line >= 2 && line % 2 == 0).then(|| w.shortcuts.get((line - 2) / 2).cloned()).flatten()
    }

    /// C5: ask the renderer for `job`, saying `what` meanwhile.
    fn web_job(&mut self, job: crate::web::Job, what: &str) {
        let id = self.next_id;
        self.next_id += 1;
        let Some(w) = self.active.as_mut().and_then(|a| a.web.as_mut()) else { return };
        w.stage = WebStage::Loading(what.into());
        w.id = id;
        self.platform.web(id, job);
        let a = self.active.as_mut().unwrap();
        a.dirty = true;
        a.last_draw = None;
    }

    /// C5 (WEB-8): Back: out of the writing area, else the browser's back (the renderer says
    /// when there's nothing left), else out of the web.
    fn web_back(&mut self, now: Instant) {
        let Some(a) = self.active.as_mut() else { return };
        let Some(w) = a.web.as_mut() else { return };
        if w.stage == WebStage::Reading {
            self.platform.cancel_request(w.id);
        }
        match (&w.stage, &w.page) {
            (WebStage::Writing | WebStage::Reading, Some(_)) => {
                w.stage = WebStage::Shown;
                a.writing = false;
                a.ink.clear();
            }
            (WebStage::Loading(_), Some(_)) => {
                // Whatever was loading isn't wanted any more.
                w.stage = WebStage::Shown;
                w.id = u64::MAX;
            }
            (_, Some(p)) => {
                let sid = p.sid.clone();
                self.web_job(crate::web::Job::Back { sid }, "Web: back…");
            }
            (_, None) => {
                self.web_exit();
                return;
            }
        }
        let a = self.active.as_mut().unwrap();
        a.dirty = true;
        a.last_draw = None;
        self.redraw_if_due(now);
    }

    /// C5: leave the web, the panel as it was.
    fn web_exit(&mut self) {
        let Some(a) = self.active.as_mut() else { return };
        let Some(w) = a.web.take() else { return };
        if w.stage == WebStage::Reading {
            self.platform.cancel_request(w.id);
        }
        a.writing = false;
        a.ink.clear();
        a.shown = None;
        a.max = true; // so set_max redraws everything
        self.set_max(w.was_max);
        let a = self.active.as_mut().unwrap();
        a.dirty = true;
        a.last_draw = None;
    }

    /// C5: a screen (or an error) came back from the renderer.
    pub fn on_web(&mut self, now: Instant, id: u64, outcome: crate::web::Outcome) {
        use crate::web::Outcome;
        let Some(a) = self.active.as_mut() else { return };
        let Some(w) = a.web.as_mut().filter(|w| w.id == id) else { return };
        if !matches!(outcome, Outcome::Page(_)) {
            w.opening = None;
        }
        if let (Outcome::Page(_), Some(q)) = (&outcome, w.opening.take()) {
            // WEB-12: it opened: one more for the shortcuts.
            crate::web::remember(&mut w.history, &q);
            let h = w.history.clone();
            self.platform.save_web_history(&h);
        }
        let Some(a) = self.active.as_mut() else { return };
        let Some(w) = a.web.as_mut() else { return };
        match outcome {
            Outcome::Page(p) => {
                // WEB-7: a tap landed in a text box: what's written next is typed there.
                if p.editing {
                    w.stage = WebStage::Writing;
                    a.writing = true;
                    a.ink.clear();
                } else {
                    w.stage = WebStage::Shown;
                }
                w.page = Some(p);
            }
            Outcome::Gone => {
                self.web_exit();
                self.redraw_if_due(now);
                return;
            }
            Outcome::Failed(e) => w.stage = WebStage::Failed(e),
        }
        a.dirty = true;
        a.last_draw = None;
        self.redraw_if_due(now);
    }

    /// C5 (WEB-6): a tap (finger or pen) at screen (x, y) on the page picture.
    fn web_tap(&mut self, x: f32, y: f32) -> bool {
        if let Some(q) = self.web_shortcut_at(y) {
            self.web_open(q);
            return true;
        }
        let pr = self.panel.rect;
        let wa = self.panel.web_area();
        let Some(a) = self.active.as_ref() else { return false };
        let Some(w) = a.web.as_ref().filter(|w| matches!(w.stage, WebStage::Shown | WebStage::Failed(_))) else { return false };
        let Some(p) = &w.page else { return false };
        let (px, py) = (x - (pr.x + wa.x) as f32, y - (pr.y + wa.y) as f32);
        if px < 0.0 || py < 0.0 || px >= p.img.w.min(wa.w) as f32 || py >= p.img.h.min(wa.h) as f32 {
            return false;
        }
        let job = crate::web::Job::Tap { sid: p.sid.clone(), n: p.n, x: px as u32, y: py as u32 };
        self.web_job(job, "Web: opening…");
        true
    }

    /// C5: what the panel shows while on the web.
    fn web_view(&self, a: &Active, w: &WebState) -> View {
        let page = w.page.as_ref();
        let title = page.map(|p| {
            let t = if p.title.trim().is_empty() { p.url.split('/').nth(2).unwrap_or(&p.url) } else { p.title.trim() };
            let t: String = if t.chars().count() > 60 { t.chars().take(59).chain(['…']).collect() } else { t.to_string() };
            format!("{t} · {}{}", p.n + 1, if p.more { " ›" } else { "" })
        });
        let status = match &w.stage {
            WebStage::Writing if page.is_some() => "Web: write what to type".to_string(),
            WebStage::Writing if !w.shortcuts.is_empty() => "Web: write an address, or tap one".to_string(),
            WebStage::Writing => "Web: write an address".to_string(),
            WebStage::Reading => "Web: reading your writing…".to_string(),
            WebStage::Loading(m) => m.clone(),
            WebStage::Shown => title.unwrap_or_default(),
            WebStage::Failed(e) => e.clone(),
        };
        // WEB-12: the shortcuts above the writing area, a blank line between (finger-sized).
        let mut lines = Vec::new();
        if w.stage == WebStage::Writing && page.is_none() && !w.shortcuts.is_empty() {
            lines.push(format!("{}Opened before:", crate::reader::CAPTION));
            for s in &w.shortcuts {
                lines.push(String::new());
                lines.push(format!("{}{s}", crate::reader::HEADING));
            }
        }
        View { status, lines, writing: a.writing, web: page.map(|p| p.img.clone()), ..self.flags(a) }
    }

    // --- C12: the Mac (src/mac/ does the work; this carries out its `Out`s) -------------------

    /// C12: can a Mac run there (MAC-12)?
    fn mac_offers(&self, source: crate::mac::Source) -> bool {
        self.settings.mac.as_ref().is_some_and(|m| m.sources.contains(&source))
    }

    /// C12: the Mac there takes the screen (its own button: the Mac for the tablet's, the Mac
    /// with ∞ on its screen for the network's; or Switch on the bar).
    fn mac_open(&mut self, now: Instant, source: crate::mac::Source) {
        let Some(setup) = &self.settings.mac else { return };
        let other = setup.other(source);
        let id = self.next_id;
        self.next_id += 1;
        // MAC-17, MAC-18: as it was left last time, else as configured.
        let mut tuning = setup.tuning;
        if let Some((orientation, zoom)) = self.mac_view {
            (tuning.orientation, tuning.zoom) = (orientation, zoom);
        }
        let mut s = crate::mac::Session::new(now, self.screen.size(), self.panel.icon_size(), tuning, source, other);
        let outs = s.open();
        let Some(a) = self.active.as_mut() else { return };
        a.auto = false;
        a.mac = Some(s);
        a.mac_id = id;
        eprintln!("rm1-llm: Mac opened: {}", source.name());
        self.platform.mac(crate::mac::Cmd::Start(id, source));
        self.run_mac(now, outs);
    }

    /// Hand something to the Mac session, if it's up, and carry out what it says.
    fn mac_do(&mut self, now: Instant, f: impl FnOnce(&mut crate::mac::Session) -> Vec<crate::mac::Out>) -> bool {
        let Some(s) = self.active.as_mut().and_then(|a| a.mac.as_mut()) else { return false };
        let outs = f(s);
        self.run_mac(now, outs);
        true
    }

    /// C12: frames (and network trouble) from the Mac service.
    pub fn on_mac(&mut self, now: Instant, id: u64, ev: crate::mac::Event) {
        if self.active.as_ref().is_some_and(|a| a.mac_id == id) {
            self.mac_do(now, |s| s.on_event(now, ev));
        }
    }

    fn run_mac(&mut self, now: Instant, outs: Vec<crate::mac::Out>) {
        use crate::mac::{Cmd, Out, Wave};
        for o in outs {
            match o {
                Out::Send(ev) => self.platform.mac(Cmd::Input(ev)),
                Out::Paint { rect, wave } => {
                    let Some(s) = self.active.as_ref().and_then(|a| a.mac.as_ref()) else { return };
                    let grey = s.render(rect, &self.panel);
                    self.screen.write_rect(rect, &gray_to_rgb565(&grey));
                    match wave {
                        Wave::Fast => self.screen.refresh_fast(rect),
                        Wave::Clean => self.screen.refresh(rect, false),
                        Wave::Full => self.screen.refresh(rect, true),
                    }
                }
                Out::Log(l) => eprintln!("rm1-llm: {l}"),
                Out::Read { grey, w, h } => {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.platform.start_request(id, crate::llm::Request::read_words(crate::llm::Image::Gray(grey, w, h), crate::llm::ReadFor::Mac));
                    if let Some(a) = self.active.as_mut() {
                        a.mac_read = Some((id, String::new()));
                    }
                }
                Out::Exit => return self.mac_exit(now),
                Out::Switch(to) => {
                    self.keep_mac_view();
                    self.platform.mac(Cmd::Stop);
                    return self.mac_open(now, to);
                }
            }
        }
    }

    /// MAC-1: back to the panel and page as they were, redrawn cleanly.
    /// MAC-17, MAC-18: the Mac's way up and zoom, for its next opening.
    fn keep_mac_view(&mut self) {
        if let Some(s) = self.active.as_ref().and_then(|a| a.mac.as_ref()) {
            self.mac_view = Some(s.view_prefs());
        }
    }

    fn mac_exit(&mut self, now: Instant) {
        self.keep_mac_view();
        self.platform.mac(crate::mac::Cmd::Stop);
        let Some(a) = self.active.as_mut() else { return };
        a.mac = None;
        a.shown = None;
        a.dirty = true;
        a.last_draw = None;
        a.panel_ghosts = true;
        a.view_dirty = true;
        a.last_view_draw = None;
        a.ghosts = true;
        eprintln!("rm1-llm: Mac closed");
        self.redraw_view(now);
        self.redraw_if_due(now);
    }

    /// How often the main loop should tick: often while the Mac is up (its frames are painted
    /// on ticks once `fast_every` allows; its pointer moves are sent on them).
    pub fn tick_every(&self) -> Duration {
        let mac = self.active.as_ref().is_some_and(|a| a.mac.is_some());
        Duration::from_millis(if mac { 20 } else { 100 })
    }

    /// CV-7, CV-10a, CV-11: send the handwritten question (and the view, if marked).
    /// C6 (WIKI-10): the handwriting goes to the model to be read as search words.
    fn wiki_send(&mut self) {
        let (w, h) = self.screen.size();
        let ir = self.ink_rect();
        let a = self.active.as_ref().unwrap();
        let Some(img) = ink_image(&a.ink, ir, w, h) else { return };
        let id = self.next_id;
        self.next_id += 1;
        self.platform.start_request(id, crate::llm::Request::read_words(img, crate::llm::ReadFor::Wiki));
        let a = self.active.as_mut().unwrap();
        a.writing = false;
        a.wiki_writing = false;
        a.ink.clear();
        let was_max = a.max;
        a.wiki = Some(WikiState { stage: Stage::Reading, id, words: String::new(), query: String::new(), hits: Vec::new(), layout: Default::default(), top: 0, was_max });
        a.max = false; // so set_max redraws everything
        self.set_max(true);
    }

    /// C6: back from an article to the results; from anything else, back to the answer.
    fn wiki_back(&mut self) {
        let lpp = self.panel.lines_per_page();
        let Some(a) = self.active.as_mut() else { return };
        let Some(w) = a.wiki.as_mut() else { return };
        if matches!(w.stage, Stage::Article(_) | Stage::Opening(_)) && !w.hits.is_empty() {
            w.stage = Stage::Results;
            w.layout = crate::reader::results(&w.hits, &self.panel, lpp);
            w.top = 0;
            w.id = u64::MAX; // an article still loading is no longer wanted
        } else {
            if w.stage == Stage::Reading {
                self.platform.cancel_request(w.id);
            }
            let was_max = w.was_max;
            a.wiki = None;
            a.max = true; // so set_max redraws everything
            self.set_max(was_max);
        }
        let a = self.active.as_mut().unwrap();
        a.shown = None;
        a.dirty = true;
        a.last_draw = None;
    }

    /// C6: a search or an article arrived.
    pub fn on_wiki(&mut self, now: Instant, id: u64, outcome: crate::reader::Outcome) {
        use crate::reader::Outcome;
        let lpp = self.panel.lines_per_page();
        let Some(a) = self.active.as_mut() else { return };
        let Some(w) = a.wiki.as_mut().filter(|w| w.id == id) else { return };
        match outcome {
            Outcome::Hits(h) if h.is_empty() => w.stage = Stage::Failed(format!("Wikipedia: nothing found for \u{201c}{}\u{201d}", w.query)),
            Outcome::Hits(h) => {
                w.layout = crate::reader::results(&h, &self.panel, lpp);
                w.hits = h;
                w.stage = Stage::Results;
                w.top = 0;
            }
            Outcome::Article(art) => {
                w.layout = crate::reader::article(&art, &self.panel, lpp);
                w.stage = Stage::Article(art.title);
                w.top = 0;
            }
            Outcome::Failed(e) => w.stage = Stage::Failed(e),
        }
        a.dirty = true;
        a.last_draw = None;
        self.redraw_if_due(now);
    }

    /// C6: a tap (finger or pen) at screen row `y` while results are shown opens that article.
    fn wiki_tap(&mut self, y: f32) -> bool {
        let pr = self.panel.rect;
        let Some(line) = (y >= pr.y as f32).then(|| self.panel.line_at(y as u32 - pr.y)).flatten() else { return false };
        let id = self.next_id;
        let Some(a) = self.active.as_mut() else { return false };
        let Some(w) = a.wiki.as_mut().filter(|w| w.stage == Stage::Results) else { return false };
        let Some(i) = w.layout.targets.get(w.top + line).copied().flatten() else { return false };
        let h = &w.hits[i];
        let job = crate::reader::Job::Read { path: h.path.clone(), title: h.title.clone() };
        w.stage = Stage::Opening(h.title.clone());
        w.id = id;
        a.dirty = true;
        a.last_draw = None;
        self.next_id += 1;
        self.platform.wiki(id, job);
        true
    }

    fn send(&mut self, now: Instant) {
        let (w, h) = self.screen.size();
        let ir = self.ink_rect();
        let a = self.active.as_ref().unwrap();
        if (a.ink.is_empty() && a.marks.is_empty()) || !a.done {
            return;
        }
        let vr = self.view_rect(a.hidden);
        let question = ink_image(&a.ink, ir, w, h);
        let view = (!a.marks.is_empty()).then(|| {
            self.ensure_gray();
            let a = self.active.as_ref().unwrap();
            Image::Gray(self.view_image(a, vr), vr.w, vr.h)
        });
        let a = self.active.as_mut().unwrap();
        let text = match (&view, &question) {
            (Some(_), Some(_)) => FOLLOW_UP_BOTH,
            (None, _) => FOLLOW_UP_INK,
            (Some(_), None) => FOLLOW_UP_MARKS,
        };
        // The answer so far becomes history.
        if !a.answer.trim().is_empty() {
            let q = a.follow_up.map(|marks| question_text(&a.answer, marks));
            let time = self.platform.now_unix();
            let images = std::mem::take(&mut a.cur_names);
            a.exchanges.push(Exchange { question: q, answer: a.answer.trim().to_string(), time, model: a.answer_model.clone(), images });
        }
        // CV-14: this question's images, saved with its answer.
        let n = a.exchanges.len() + 1;
        a.cur_images.clear();
        a.cur_names.clear();
        for (kind, img) in [("view", &view), ("question", &question)] {
            if let Some(img) = img {
                let name = format!("q{n}-{kind}.png");
                a.cur_names.push(name.clone());
                a.cur_images.push((name, img.clone()));
            }
        }
        let mut parts = vec![Part::Text(text.into())];
        parts.extend(view.map(Part::Image));
        parts.extend(question.map(Part::Image));
        let req = self.build_request(self.active.as_ref().unwrap(), parts);
        let a = self.active.as_mut().unwrap();
        a.answer_model = if req.claude { self.settings.claude_model.clone() } else { self.settings.model.clone() };
        let id = self.next_id;
        self.next_id += 1;
        a.follow_up = Some(!a.marks.is_empty());
        a.id = id;
        a.answer.clear();
        a.thinking = false;
        a.lookup = None;
        a.asked = now;
        a.dots = 0;
        a.truncated = false;
        a.error = None;
        a.done = false;
        a.top = 0;
        a.auto = self.settings.read_wpm > 0.0;
        a.next_scroll = None;
        a.viewing = None;
        a.auto_maxed = false;
        Self::hide_question(a);
        a.writing = false;
        a.ink.clear();
        if !a.marks.is_empty() {
            // Sent marks turn black: from now on they're "earlier ink".
            let m = std::mem::take(&mut a.marks);
            a.old_marks.extend(m);
            a.view_dirty = true;
            a.last_view_draw = None;
        }
        a.dirty = true;
        a.last_draw = None;
        self.platform.start_request(id, req);
        self.redraw_view(now);
        self.redraw_if_due(now);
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

    fn ensure_gray(&mut self) {
        let a = self.active.as_mut().unwrap();
        if a.page_gray.is_none() {
            a.page_gray = Some(viewer::snapshot_gray(&a.raw, &a.geom));
        }
    }

    /// The page view as the model sees it: the page at the current pan/zoom, earlier marks black,
    /// new marks grey (CV-10a, CV-10b). No buttons.
    fn view_image(&self, a: &Active, vr: Rect) -> Vec<u8> {
        let (w, h) = self.screen.size();
        let mut img = viewer::render(a.page_gray.as_ref().unwrap(), w, h, a.pos, vr.w, vr.h);
        let pos = a.pos;
        let to_view = |s: &Vec<(f32, f32)>| -> Vec<(f32, f32)> {
            s.iter().map(|&(x, y)| ((x - pos.cx) * pos.zoom + vr.w as f32 / 2.0, (y - pos.cy) * pos.zoom + vr.h as f32 / 2.0)).collect()
        };
        for s in &a.old_marks {
            ink::draw_stroke(&mut img, vr.w, &to_view(s), (0.0, 0.0), OLD_MARK_W, 0);
        }
        for s in &a.marks {
            ink::draw_stroke(&mut img, vr.w, &to_view(s), (0.0, 0.0), MARK_W, MARK_GREY);
        }
        img
    }

    /// CV-3/4: draw the page view if it changed; fast (A2) while a finger moves, throttled.
    fn redraw_view(&mut self, now: Instant) {
        let Some(a) = self.active.as_ref().filter(|a| a.mac.is_none()) else { return };
        // Not under a highlight being drawn: it isn't in `marks` yet and would be wiped.
        let marking = a.stroke.as_ref().is_some_and(|s| s.target == Target::Mark) && a.view_img.is_some();
        // C7: maximised, the panel covers the view; it's drawn when the panel goes back.
        if !a.view_dirty || marking || a.max {
            return;
        }
        if a.moving && a.last_view_draw.is_some_and(|t| now.duration_since(t) < VIEW_INTERVAL) {
            return;
        }
        let vr = self.view_rect(a.hidden);
        let buttons = if a.hidden { self.buttons(a) } else { Vec::new() };
        self.ensure_gray();
        let a = self.active.as_ref().unwrap();
        if a.show_q && a.q_imgs.as_ref().is_none_or(|(v, _)| *v != a.viewing) {
            let imgs = self.question_images();
            let a = self.active.as_mut().unwrap();
            a.q_imgs = Some((a.viewing, imgs));
        }
        let a = self.active.as_mut().unwrap();
        if a.show_q && a.q_imgs.as_ref().is_some_and(|(_, i)| i.is_empty()) {
            // Nothing to show for this answer (no images, or they couldn't be read).
            a.show_q = false;
            a.dirty = true;
        }
        let a = self.active.as_ref().unwrap();
        let mut img = match (&a.q_imgs, a.show_q) {
            (Some((_, imgs)), true) => question_picture(vr.w, vr.h, imgs),
            _ => self.view_image(a, vr),
        };
        for (icon, r) in buttons {
            draw_icon(&mut img, vr.w as usize, r, icon, true);
        }
        let a = self.active.as_mut().unwrap();
        let moving = a.moving;
        let full = !moving && a.ghosts;
        a.ghosts = moving;
        a.view_dirty = false;
        a.last_view_draw = Some(now);
        self.screen.write_rect(vr, &gray_to_rgb565(&img));
        a.view_img = Some(img);
        if moving { self.screen.refresh_fast(vr) } else { self.screen.refresh(vr, full) }
    }

    /// Lines per page for the current layout.
    fn lpp(&self, a: &Active) -> usize {
        if a.writing {
            self.panel.lines_per_page_writing()
        } else if a.wiki.is_some() {
            self.panel.lines_per_page()
        } else if a.max && matches!(crate::drawing::split(Self::shown_answer(a)).1, crate::drawing::Svg::Complete(_)) {
            self.panel.lines_per_page_drawing() // C7: under the drawing
        } else {
            self.panel.lines_per_page()
        }
    }

    pub fn on_key(&mut self, now: Instant, code: u16, down: bool) {
        if let Some(a) = self.active.as_mut().filter(|a| a.mac.is_some()) {
            a.last_input = now;
            self.mac_do(now, |s| s.on_key(now, code, down)); // C12 (MAC-6)
            return;
        }
        if let Some(w) = self.active.as_ref().and_then(|a| a.web.as_ref()) {
            // C5 (WEB-4): → and ← move a screen down or up the page.
            if down && (code == KEY_RIGHT || code == KEY_LEFT) {
                if let (Some(p), WebStage::Shown | WebStage::Failed(_)) = (&w.page, &w.stage) {
                    let n = if code == KEY_RIGHT { p.more.then_some(p.n + 1) } else { p.n.checked_sub(1) };
                    if let Some(n) = n {
                        let sid = p.sid.clone();
                        self.web_job(crate::web::Job::Screen { sid, n }, &format!("Web: page {}…", n + 1));
                        self.redraw_if_due(now);
                    }
                }
                return;
            }
        }
        let lpp = self.panel.lines_per_page();
        if let Some(w) = self.active.as_mut().and_then(|a| a.wiki.as_mut()) {
            // C6: page through results or the article.
            if down && (code == KEY_RIGHT || code == KEY_LEFT) {
                let n = w.layout.lines.len();
                w.top = if code == KEY_RIGHT { if w.top + lpp < n { w.top + lpp } else { w.top } } else { w.top.saturating_sub(lpp) };
                let a = self.active.as_mut().unwrap();
                a.dirty = true;
                a.last_draw = None;
                self.redraw_if_due(now);
                return;
            }
        }
        let Some(a) = self.active.as_ref() else { return };
        match (code, down) {
            (KEY_RIGHT | KEY_LEFT, true) => {
                let lpp = self.lpp(a);
                let n = self.wrapped(a, a.viewing).len();
                let top = a.top.min(n.saturating_sub(lpp));
                // CV-12: past the first page of an answer is the previous exchange; past the
                // end of an earlier one, the next.
                let shown = a.viewing.unwrap_or(a.exchanges.len());
                let (viewing, top) = if code == KEY_LEFT && top == 0 && shown > 0 {
                    let v = shown - 1;
                    (Some(v), self.wrapped(a, Some(v)).len().saturating_sub(1) / lpp * lpp)
                } else if code == KEY_RIGHT && top + lpp >= n && a.viewing.is_some() {
                    let v = shown + 1;
                    if v < a.exchanges.len() {
                        (Some(v), 0)
                    } else if Self::has_current(a) {
                        (None, 0)
                    } else {
                        (a.viewing, top) // CV-19: the last saved answer is the end
                    }
                } else if code == KEY_RIGHT {
                    // Snap to page boundaries (auto-scroll can leave the text between pages).
                    (a.viewing, (top / lpp + 1) * lpp)
                } else if top % lpp != 0 {
                    (a.viewing, top / lpp * lpp)
                } else {
                    (a.viewing, top.saturating_sub(lpp))
                };
                let a = self.active.as_mut().unwrap();
                if a.show_q && a.viewing != viewing {
                    a.view_dirty = true; // C8: that answer's question
                    a.last_view_draw = None;
                }
                a.viewing = viewing;
                a.top = top;
                a.auto = false;
                a.dirty = true;
                a.last_draw = None;
            }
            // Dismiss on release: the press was grabbed, so xochitl sees neither.
            (KEY_HOME, false) => self.dismiss(),
            // CV-1: power does nothing while the panel is up (it's grabbed, so no sleep either).
            _ => {}
        }
        if let Some(a) = self.active.as_mut() {
            a.last_input = now;
        }
        self.redraw_if_due(now);
    }

    pub fn on_llm(&mut self, now: Instant, id: u64, ev: LlmEvent) {
        let Some(a) = self.active.as_mut() else { return };
        // MAC-19: handwriting read for the Mac: typed into it when done.
        if let Some((_, text)) = a.mac_read.as_mut().filter(|r| r.0 == id) {
            let read = match ev {
                LlmEvent::Text(t) => {
                    text.push_str(&t);
                    return;
                }
                LlmEvent::Done => Ok(std::mem::take(text)),
                LlmEvent::Error(e) => Err(e),
                _ => return,
            };
            a.mac_read = None;
            self.mac_do(now, |s| s.on_read(read));
            return;
        }
        // C5: the reading of a web address, search words or text to type.
        if let Some(w) = a.web.as_mut().filter(|w| w.id == id && w.stage == WebStage::Reading) {
            match ev {
                LlmEvent::Text(t) => w.words.push_str(&t),
                LlmEvent::Done => {
                    let sid = w.page.as_ref().map(|p| p.sid.clone());
                    let words = w.words.clone();
                    match (sid, crate::web::query(&words)) {
                        (_, None) => w.stage = WebStage::Failed("Couldn't read that: tap Back and write again, more clearly".into()),
                        (Some(sid), Some(_)) => {
                            let text = crate::reader::search_words(&words).unwrap_or_default();
                            eprintln!("rm1-llm: web type {text:?}");
                            self.web_job(crate::web::Job::Type { sid, text }, "Web: typing…");
                        }
                        (None, Some(q)) if !crate::web::looks_like_address(&q) => {
                            // WEB-2: searching is off (engines block the sandboxed browser).
                            w.stage = WebStage::Failed(format!("Web: \u{201c}{q}\u{201d} isn't a web address. For a search, use W (Wikipedia)"));
                        }
                        (None, Some(q)) => self.web_open(q),
                    }
                }
                LlmEvent::Error(e) => w.stage = WebStage::Failed(e),
                _ => {}
            }
            if let Some(a) = self.active.as_mut() {
                a.dirty = true;
            }
            self.redraw_if_due(now);
            return;
        }
        // C6: the reading of Wikipedia search words.
        if let Some(w) = a.wiki.as_mut().filter(|w| w.id == id && w.stage == Stage::Reading) {
            match ev {
                LlmEvent::Text(t) => w.words.push_str(&t),
                LlmEvent::Done => match crate::reader::search_words(&w.words) {
                    Some(q) => {
                        eprintln!("rm1-llm: Wikipedia search {q:?}");
                        w.query = q.clone();
                        w.stage = Stage::Searching;
                        w.id = self.next_id;
                        self.next_id += 1;
                        self.platform.wiki(w.id, crate::reader::Job::Find(q));
                    }
                    None => w.stage = Stage::Failed("Couldn't read that: try W again, writing more clearly".into()),
                },
                LlmEvent::Error(e) => w.stage = Stage::Failed(e),
                _ => {}
            }
            a.dirty = true;
            self.redraw_if_due(now);
            return;
        }
        if a.id != id {
            return; // a cancelled request
        }
        if !matches!(ev, LlmEvent::Network(_)) && a.network.take().is_some() {
            a.dirty = true;
        }
        match ev {
            LlmEvent::Network(s) => {
                a.network = Some(s);
                a.dirty = a.dirty || a.viewing.is_none();
            }
            LlmEvent::Thinking => a.thinking = true,
            LlmEvent::Text(t) => {
                a.answer.push_str(&t);
                a.dirty = a.dirty || a.viewing.is_none();
                // C7: a drawing is coming: give it the whole screen (once per answer).
                if !a.auto_maxed && a.viewing.is_none() && !a.hidden && !a.writing && a.answer.contains("<svg") {
                    a.auto_maxed = true;
                    self.set_max(true);
                }
            }
            LlmEvent::Truncated => a.truncated = true,
            LlmEvent::LookingUp(what) => {
                a.lookup = Some(what);
                a.dirty = a.dirty || a.viewing.is_none();
            }
            LlmEvent::Done => {
                a.done = true;
                a.dirty = true;
                a.last_draw = None; // final draw right away
                self.save();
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
        let a = self.active.as_mut().unwrap();
        // IN-11: xochitl sees no input while the panel has it, and would sleep after its idle
        // delay (5 min) under a reader who is busy with the panel. Nudge it once a minute while
        // the reader is active here or an answer is coming; not while the pen is near (letting
        // go of the pen then would hand a stroke to xochitl).
        if !a.pen_near
            && now.duration_since(a.nudged) >= KEEP_AWAKE_EVERY
            && (now.duration_since(a.last_input) < KEEP_AWAKE_WHILE || !a.done)
        {
            a.nudged = now;
            self.platform.keep_awake();
        }
        if self.mac_do(now, |s| s.on_tick(now)) {
            return;
        }
        let a = self.active.as_mut().unwrap();
        if a.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
            a.notice = None;
            a.trash_armed = None;
            a.dirty = true;
        }
        // UI-19: one more dot every 5 s while waiting for the answer to start.
        if a.answer.trim().is_empty() && !a.done {
            let n = (now.duration_since(a.asked).as_secs() / DOT_EVERY_S) as usize;
            if n != a.dots {
                a.dots = n;
                a.dirty = a.dirty || a.viewing.is_none();
            }
        }
        self.flush_ink(now, false);
        self.auto_scroll(now);
        self.redraw_view(now);
        self.redraw_if_due(now);
    }

    /// Restore the screen and release everything (on dismiss and on shutdown).
    pub fn dismiss(&mut self) {
        let Some(mut a) = self.active.take() else { return };
        if !a.done {
            self.platform.cancel_request(a.id);
        }
        if let Some(mut s) = a.mac.take() {
            self.mac_view = Some(s.view_prefs());
            // C12: let go of whatever the Mac has down; it keeps running on the homelab.
            for o in s.release_all() {
                if let crate::mac::Out::Send(ev) = o {
                    self.platform.mac(crate::mac::Cmd::Input(ev));
                }
            }
            self.platform.mac(crate::mac::Cmd::Stop);
        }
        self.panel.set_full(false);
        let (w, h) = self.screen.size();
        // UI-12: put back the screen as it was when the thumbs landed, row by row (no copy).
        for y in 0..h {
            let row = Rect { x: 0, y, w, h: 1 };
            let s = (y * a.geom.stride) as usize;
            self.screen.write_rect(row, &a.raw[s..s + w as usize * 2]);
        }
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
        let raw = Arc::new(raw);
        self.platform.grab_keys_and_pen(true);
        let (w, h) = self.screen.size();
        let marks = [Rect { x: 0, y: 0, w: MARK, h: MARK }, Rect { x: w - MARK, y: h - MARK, w: MARK, h: MARK }];
        // Restoring uses the snapshot itself (taken when the thumbs landed): one full-screen
        // copy, not two (memory, 2026-12-06: the tablet ran out with xochitl at 360 MB).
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
        // CV-15, CV-16: a page with saved questions continues that conversation.
        let key = self.platform.current_page();
        let conv = key.as_ref().and_then(|k| self.platform.load_conversation(k));
        let exchanges: Vec<Exchange> = conv
            .map(|c| c.exchanges)
            .unwrap_or_default()
            .into_iter()
            .map(|e| Exchange { question: e.question, answer: e.answer, time: e.time, model: e.model, images: e.images })
            .collect();
        let loaded = exchanges.len();
        let page_name = format!("q{}-page.png", loaded + 1);
        // CV-19 (user, 2026-12-09): a page with saved answers opens on them; nothing is asked,
        // changed or not. ✎ asks a follow-up (with the page as it is now), ↻ asks afresh.
        let review = loaded > 0 && key.is_some();
        self.active = Some(Active {
            id,
            answer: String::new(),
            thinking: false,
            review,
            lookup: None,
            network: None,
            claude_on: false,
            answer_model: self.settings.model.clone(),
            asked: now,
            dots: 0,
            truncated: false,
            error: None,
            done: false,
            top: 0,
            auto: self.settings.read_wpm > 0.0,
            next_scroll: None,
            dirty: true,
            last_draw: None,
            last_input: now,
            nudged: now,
            shown: None,
            panel_ghosts: false,
            touch_grabbed,
            gestures: Gestures::new(&self.contacts),
            raw: raw.clone(),
            geom,
            page_gray: None,
            pos: ViewPos { zoom: 1.0, cx: w as f32 / 2.0, cy: self.panel.rect.y as f32 / 2.0 },
            hidden: false,
            in_view: false,
            moving: false,
            view_dirty: false,
            last_view_draw: None,
            ghosts: false,
            view_img: None,
            exchanges,
            follow_up: None,
            viewing: None,
            writing: false,
            ink: Vec::new(),
            marks: Vec::new(),
            old_marks: Vec::new(),
            stroke: None,
            ink_refresh: None,
            last_ink_flush: None,
            key,
            loaded,
            on_disk: loaded > 0,
            cur_images: vec![(page_name.clone(), Image::Raw(raw.clone(), geom))],
            show_q: false,
            q_imgs: None,
            max: false,
            auto_maxed: false,
            drawing: None,
            wiki_writing: false,
            wiki: None,
            web: None,
            mac: None,
            mac_id: 0,
            mac_read: None,
            cur_names: vec![page_name],
            trash_armed: None,
            notice: None,
            pen_near: false,
            pen_left: None,
        });
        if review {
            // CV-19: nothing is asked; ✎ or ↻ ask when wanted.
            let a = self.active.as_mut().unwrap();
            a.done = true;
            a.auto = false;
            a.viewing = Some(loaded - 1);
            self.redraw_if_due(now);
            return;
        }
        if let Some(kb) = self.platform.mem_available_kb().filter(|kb| *kb < LOW_MEMORY_KB) {
            // APP-11: say so instead of asking.
            let a = self.active.as_mut().unwrap();
            a.error = Some(format!("Low memory ({} MB free): restart the reader app", kb / 1024));
            a.done = true;
            a.cur_images.clear();
            self.redraw_if_due(now);
            return;
        }
        self.redraw_if_due(now);
        let a = self.active.as_ref().unwrap();
        let page = vec![Part::Text(self.first_prompt(a)), Part::Image(Image::Raw(raw, geom))];
        let req = self.build_request(a, page);
        self.platform.start_request(id, req);
    }

    /// The answer shown (the current one, or an earlier one, CV-12), wrapped.
    fn wrapped(&self, a: &Active, viewing: Option<usize>) -> Vec<String> {
        let answer = match viewing.and_then(|i| a.exchanges.get(i)) {
            Some(ex) => ex.answer.as_str(),
            None => a.answer.trim_start(),
        };
        // C7: the drawing is shown above the text (maximised), or mentioned.
        let (answer, svg) = crate::drawing::split(answer);
        let note = match svg {
            crate::drawing::Svg::Partial => "[drawing…]\n",
            crate::drawing::Svg::Complete(_) if !a.max => "[A drawing: maximise the panel to see it.]\n",
            _ => "",
        };
        let mut body = format!("{note}{}", text::clean_markdown(&answer));
        if a.truncated && viewing.is_none() {
            body.push('…');
        }
        text::wrap(&body, self.panel.text_width(), &|s| self.panel.measure(s))
    }

    /// The panel content, and the first line shown (clamped).
    fn make_view(&self, a: &Active) -> (View, usize) {
        if let Some(w) = &a.web {
            return (self.web_view(a, w), 0);
        }
        if let Some(w) = &a.wiki {
            return (self.wiki_view(a, w), w.top);
        }
        let lines = self.wrapped(a, a.viewing);
        let lpp = self.lpp(a);
        let top = a.top.min(lines.len().saturating_sub(lpp));
        let pages = lines.len().div_ceil(lpp).max(1);
        let at_end = top + lpp >= lines.len();
        let page = if at_end { pages } else { ((top as f32 / lpp as f32).round() as usize + 1).min(pages) };
        let current = a.viewing.is_none();
        let done = a.done || !current;
        let mut status = if current && let Some(e) = &a.error {
            e.clone()
        } else if current && a.answer.trim().is_empty() && !a.done {
            match (&a.network, &a.lookup) {
                (Some(n), _) => n.clone(), // NET-2
                // WIKI-6
                (None, Some(w)) => format!("Wikipedia: {}…", w.chars().take(40).collect::<String>()),
                (None, None) => "thinking…".to_string(),
            }
        } else if pages > 1 {
            format!("page {page}/{pages}{}", if done { "" } else { "  …" })
        } else if !done {
            "…".to_string()
        } else {
            String::new()
        };
        if current && a.loaded > 0 && a.exchanges.len() == a.loaded && status == "thinking…" {
            // CV-16: this page has history; ← shows it.
            status = format!("{} earlier · thinking…", a.loaded);
        }
        if current && a.answer.trim().is_empty() && !a.done && a.error.is_none() {
            status.push_str(&".".repeat(a.dots.min(MAX_DOTS)));
        }
        if current && a.done && a.error.is_none() && a.key.is_none() {
            // CV-15: the document couldn't be told, so this isn't kept.
            status = if status.is_empty() { "not saved".into() } else { format!("{status} · not saved") };
        }
        if !Self::has_current(a) && status.is_empty() {
            status = "saved".into(); // CV-19
        }
        if a.show_q {
            status = "your question".into(); // C8
        }
        if a.wiki_writing {
            status = "Wikipedia: write what to look up".into(); // C6
        }
        if a.writing && a.claude_on {
            status = "Claude: write your question".into(); // CL-1
        } else if current && a.answer_model == self.settings.claude_model && !self.settings.claude_model.is_empty() && !a.done && a.answer.trim().is_empty() && a.network.is_none() && a.error.is_none() {
            status = "Claude: thinking…".into(); // CL-5
        }
        if let Some((n, _)) = &a.notice {
            status = n.clone();
        }
        // CV-12: which question this is, once there's more than one.
        let total = a.exchanges.len() + usize::from(Self::has_current(a));
        if total > 1 {
            let n = a.viewing.map_or(total, |i| i + 1);
            status = if status.is_empty() { format!("Q{n}") } else { format!("Q{n} · {status}") };
        }
        let mut shown = lines[top..(top + lpp).min(lines.len())].to_vec();
        if current && a.error.is_some() && a.answer.trim().is_empty() {
            shown.clear();
        }
        // C7: the drawing above the text, when maximised and it's the shown answer's.
        let drawing = match (&a.drawing, crate::drawing::split(Self::shown_answer(a)).1) {
            (Some((svg, d)), crate::drawing::Svg::Complete(s)) if a.max && *svg == s => Some(d.clone()),
            _ => None,
        };
        (View { status, lines: shown, writing: a.writing, drawing, ..self.flags(a) }, top)
    }

    /// C6: what the panel shows while in Wikipedia.
    fn wiki_view(&self, a: &Active, w: &WikiState) -> View {
        let lpp = self.panel.lines_per_page();
        let n = w.layout.lines.len();
        let pages = n.div_ceil(lpp).max(1);
        let page = if pages > 1 { format!(" · page {}/{pages}", w.top / lpp + 1) } else { String::new() };
        let quoted = |q: &str| format!("\u{201c}{q}\u{201d}");
        let status = match &w.stage {
            Stage::Reading => "Wikipedia: reading your writing…".to_string(),
            Stage::Searching => format!("Wikipedia: {}…", quoted(&w.query)),
            Stage::Results => format!("Wikipedia: {}{page}", quoted(&w.query)),
            Stage::Opening(t) => format!("Wikipedia: opening {t}…"),
            Stage::Article(t) => format!("{t}{page}"),
            Stage::Failed(e) => e.clone(),
        };
        let shown = matches!(w.stage, Stage::Results | Stage::Article(_));
        let end = (w.top + lpp).min(n);
        let lines = if shown { w.layout.lines[w.top.min(end)..end].to_vec() } else { Vec::new() };
        let figures = if shown { w.layout.figures.iter().filter(|(i, _)| (w.top..end).contains(i)).map(|(i, d)| (i - w.top, d.clone())).collect() } else { Vec::new() };
        View { status, lines, figures, ..self.flags(a) }
    }

    /// UI-15: scroll the answer at reading pace: once the first page is full, wait as long as it
    /// takes to read it, then move `scroll_lines` up, waiting as long as the new lines take.
    fn auto_scroll(&mut self, now: Instant) {
        let Some(a) = self.active.as_ref() else { return };
        if !a.auto || a.viewing.is_some() || a.wiki.is_some() || a.web.is_some() || a.next_scroll.is_some_and(|t| now < t) {
            return;
        }
        let lines = self.wrapped(a, None);
        let lpp = self.lpp(a);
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
        let Some(a) = self.active.as_ref().filter(|a| a.mac.is_none()) else { return };
        if !a.dirty || a.hidden || a.stroke.as_ref().is_some_and(|s| s.target == Target::Ink) {
            return;
        }
        if let Some(t) = a.last_draw {
            if now.duration_since(t) < self.settings.refresh_interval {
                return;
            }
        }
        self.ensure_drawing();
        let a = self.active.as_ref().unwrap();
        let (view, top) = self.make_view(a);
        let mut img = self.panel.render(&view);
        let r = self.panel.rect;
        if a.writing {
            for s in &a.ink {
                ink::draw_stroke(&mut img, r.w, s, (r.x as f32, r.y as f32), INK_W, 0);
            }
        }
        let a = self.active.as_mut().unwrap();
        a.top = top;
        // After live ink (fast frames) a full refresh, of the whole panel, clears the ghosts.
        let full = a.panel_ghosts;
        let band = match &a.shown {
            None => Some((0, r.h as usize - 1)),
            Some(_) if full => Some((0, r.h as usize - 1)),
            Some(prev) => changed_rows(prev, &img, r.w as usize),
        };
        if let Some((y0, y1)) = band {
            let band_rect = Rect { x: r.x, y: r.y + y0 as u32, w: r.w, h: (y1 - y0 + 1) as u32 };
            let rows = &img[y0 * r.w as usize..(y1 + 1) * r.w as usize];
            self.screen.write_rect(band_rect, &gray_to_rgb565(rows));
            self.screen.refresh(band_rect, full);
        }
        if full {
            a.panel_ghosts = false;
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
        /// IN-11: keep-awake nudges sent.
        pub nudges: u32,
        pub keys_grabbed: bool,
        pub touch_grabbed: bool,
        pub started: Vec<(u64, usize)>, // id, first image's bytes
        pub requests: Vec<(u64, Request)>,
        /// The "open page", and the fake disk.
        pub page: Option<PageKey>,
        pub disk: std::collections::HashMap<String, (Conversation, Vec<String>)>,
        pub cleared: usize,
        /// Saved image bytes by name (CV-19).
        pub images: std::collections::HashMap<String, Vec<u8>>,
        /// Keep saved images in `images`, as PNG, like the tablet (C8).
        pub keep_images: bool,
        /// C6: Wikipedia jobs asked for.
        pub wiki_jobs: Vec<(u64, crate::reader::Job)>,
        /// C5: web jobs asked for.
        pub web_jobs: Vec<(u64, crate::web::Job)>,
        pub web_hist: crate::web::History,
        pub mem_kb: Option<u64>,
        pub cancelled: Vec<u64>,
        pub grab_log: Vec<&'static str>,
        /// C12: what was asked of the Mac service.
        pub mac_cmds: Vec<crate::mac::Cmd>,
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
        fn start_request(&mut self, id: u64, req: Request) {
            let n = match req.images().next() {
                Some(Image::Png(p)) => p.len(),
                Some(Image::Raw(r, _)) => r.len(),
                Some(Image::Gray(g, _, _)) => g.len(),
                None => 0,
            };
            self.started.push((id, n));
            self.requests.push((id, req));
        }
        fn cancel_request(&mut self, id: u64) {
            self.cancelled.push(id);
        }
        fn current_page(&mut self) -> Option<PageKey> {
            self.page.clone()
        }
        fn load_conversation(&mut self, key: &PageKey) -> Option<Conversation> {
            self.disk.get(&format!("{}/{}", key.doc, key.page)).map(|d| d.0.clone())
        }
        fn save_conversation(&mut self, key: &PageKey, conv: Conversation, images: Vec<(String, Image)>) {
            let k = format!("{}/{}", key.doc, key.page);
            let mut files = self.disk.remove(&k).map(|d| d.1).unwrap_or_default();
            for (n, img) in images {
                if self.keep_images {
                    let png = match &img {
                        Image::Png(p) => p.clone(),
                        Image::Raw(raw, g) => crate::capture::raw_to_png(raw, g).unwrap(),
                        Image::Gray(px, w, h) => crate::capture::encode_png4(&px.iter().map(|v| v >> 4).collect::<Vec<_>>(), *w, *h).unwrap(),
                    };
                    self.images.insert(n.clone(), png);
                }
                files.push(n);
            }
            self.disk.insert(k, (conv, files));
        }
        fn clear_conversation(&mut self, key: &PageKey) {
            self.disk.remove(&format!("{}/{}", key.doc, key.page));
            self.cleared += 1;
        }
        fn keep_awake(&mut self) {
            self.nudges += 1;
        }
        fn now_unix(&self) -> u64 {
            1_800_000_000
        }
        fn load_image(&mut self, _key: &PageKey, name: &str) -> Option<Vec<u8>> {
            self.images.get(name).cloned()
        }
        fn wiki(&mut self, id: u64, job: crate::reader::Job) {
            self.wiki_jobs.push((id, job));
        }
        fn web(&mut self, id: u64, job: crate::web::Job) {
            self.web_jobs.push((id, job));
        }
        fn mac(&mut self, cmd: crate::mac::Cmd) {
            self.mac_cmds.push(cmd);
        }
        fn web_history(&mut self) -> crate::web::History {
            self.web_hist.clone()
        }
        fn save_web_history(&mut self, h: &crate::web::History) {
            self.web_hist = h.clone();
        }
        fn mem_available_kb(&self) -> Option<u64> {
            self.mem_kb
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::*;
    use super::*;
    use crate::llm::{Message, Part, Role};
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
            user_prompt: "Help me.".into(),
            model: "test-model".into(),
            wiki: true,
            web: true,
            claude_model: "claude".into(),
            mac: Some(crate::mac::Setup { tuning: crate::mac::Tuning::default(), sources: vec![crate::mac::Source::Network, crate::mac::Source::Local] }),
        };
        let platform = FakePlatform { page: Some(page_key(26)), ..FakePlatform::default() };
        App::new(FakeScreen::new(W, H), platform, panel, settings)
    }

    fn page_key(page: u32) -> PageKey {
        PageKey { doc: "a5c8c70d-06e0-4538-832e-c47579f8efd8".into(), page, name: "Book".into() }
    }

    fn thumbs() -> Vec<Contact> {
        vec![Contact { id: 1, x: 200.0, y: 150.0, major: 8 }, Contact { id: 2, x: 1250.0, y: 1780.0, major: 8 }]
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    /// Centre of a button, in screen coordinates.
    fn button(a: &App<FakeScreen, FakePlatform>, icon: Icon) -> (f32, f32) {
        let r = a.buttons(a.active.as_ref().unwrap()).into_iter().find(|(i, _)| *i == icon).unwrap().1;
        ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32)
    }

    fn tap(a: &mut App<FakeScreen, FakePlatform>, t: Instant, (x, y): (f32, f32)) {
        a.on_touch(t, vec![Contact { id: 50, x, y, major: 8 }]);
        a.on_touch(t + Duration::from_millis(60), vec![]);
    }

    fn drag(a: &mut App<FakeScreen, FakePlatform>, t: Instant, from: (f32, f32), to: (f32, f32), steps: u64) {
        for i in 0..=steps {
            let f = i as f32 / steps as f32;
            let p = Contact { id: 60, x: from.0 + (to.0 - from.0) * f, y: from.1 + (to.1 - from.1) * f, major: 8 };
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

    /// IN-5c: thumbs in the corners while the pen is near (writing on the page) don't trigger;
    /// once it has left, the thumbs must lift and land again.
    #[test]
    fn in5c_no_trigger_while_pen_near() {
        let mut a = app();
        let t0 = Instant::now();
        a.on_pen(t0, PenFrame { in_range: true, down: false, x: 700.0, y: 900.0 });
        a.on_touch(at(t0, 100), thumbs());
        a.on_tick(at(t0, 4000));
        assert!(!a.is_active());
        a.on_pen(at(t0, 4100), PenFrame { in_range: false, down: false, x: 700.0, y: 900.0 });
        a.on_tick(at(t0, 8000));
        assert!(!a.is_active(), "the same thumbs, never lifted");
        a.on_touch(at(t0, 8100), vec![]);
        trigger(&mut a, at(t0, 9000));
        // A pen lying still in range (no events) doesn't block for ever.
        let mut a = app();
        a.on_pen(t0, PenFrame { in_range: true, down: false, x: 700.0, y: 900.0 });
        trigger(&mut a, at(t0, 2500));
    }

    const DRAWN: &str = "Marked: \"lock\".\n<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1300 800\"><rect x=\"100\" y=\"100\" width=\"400\" height=\"200\" fill=\"none\" stroke=\"black\" stroke-width=\"6\"/></svg>\nThe box is the lock.";

    /// C7: a drawing in the answer maximises the panel (once), shows above the text, and is
    /// left out of the text; restoring gives the page view back and mentions the drawing;
    /// later turns get a note instead of the SVG; ✎ and dismiss put the panel back.
    #[test]
    fn c7_drawing_maximises_the_panel() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        let id = a.active.as_ref().unwrap().id;
        let (head, tail) = DRAWN.split_at(DRAWN.find("<rect").unwrap());
        a.on_llm(t, id, LlmEvent::Text(head.into()));
        assert!(a.panel.is_full(), "maximised as soon as the drawing starts");
        let v = a.view().unwrap();
        assert_eq!(v.lines, ["[drawing…]", "Marked: \"lock\"."]);
        assert_eq!(v.max, Some(true));
        a.on_llm(t, id, LlmEvent::Text(tail.into()));
        a.on_llm(t + Duration::from_secs(1), id, LlmEvent::Done);
        let v = a.view().unwrap();
        assert_eq!(v.lines, ["Marked: \"lock\".", "The box is the lock."]);
        let d = v.drawing.expect("drawn");
        assert_eq!((d.w, d.h), a.panel.drawing_size());
        assert!(d.grey.iter().any(|&p| p < 60), "the box");
        // The whole screen was drawn as the panel.
        assert!(a.screen.refreshes.iter().any(|(r, _)| *r == Rect { x: 0, y: 0, w: W, h: H }));
        // Restore: half panel, a note instead of the drawing, the page view redrawn.
        let refreshes = a.screen.refreshes.len();
        let b = button(&a, Icon::Restore);
        tap(&mut a, t + Duration::from_secs(2), b);
        a.redraw_view(t + Duration::from_secs(2));
        assert!(!a.panel.is_full());
        let v = a.view().unwrap();
        assert_eq!(v.lines[0], "[A drawing: maximise the panel to see it.]");
        assert!(v.drawing.is_none());
        let vr = a.view_rect(false);
        assert!(a.screen.refreshes[refreshes..].iter().any(|(r, _)| *r == vr), "page view back");
        // More text doesn't maximise again (the reader chose).
        a.on_llm(t, id, LlmEvent::Text(" More.".into()));
        assert!(!a.panel.is_full());
        // Maximise by hand; then ✎ puts the panel back for writing.
        let b = button(&a, Icon::Max);
        tap(&mut a, t + Duration::from_secs(3), b);
        assert!(a.panel.is_full());
        let b = button(&a, Icon::Pen);
        tap(&mut a, t + Duration::from_secs(4), b);
        assert!(!a.panel.is_full() && a.active.as_ref().unwrap().writing);
        // The follow-up's history has a note, not the SVG.
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(5), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let hist = texts(&req.messages[1]).join("");
        assert!(hist.starts_with("[I drew a diagram here.]") && !hist.contains("<svg"), "{hist}");
        // Maximised, then dismissed: the next trigger starts with the half panel.
        let b = button(&a, Icon::Max);
        pen_tap(&mut a, t + Duration::from_secs(1), b);
        assert!(a.panel.is_full());
        a.dismiss();
        assert!(!a.panel.is_full());
    }

    /// C7: maximised without a drawing, the text has the whole screen.
    #[test]
    fn c7_maximise_gives_more_lines() {
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        let long = (1..=80).map(|i| format!("Line {i}.")).collect::<Vec<_>>().join("\n");
        answer(&mut a, t, &long);
        let half = a.view().unwrap().lines.len();
        let b = button(&a, Icon::Max);
        tap(&mut a, t + Duration::from_secs(1), b);
        let full = a.view().unwrap().lines.len();
        assert!(full > 2 * half - 2, "{half} → {full}");
        // Taps where the page view was don't pan anything (it's covered).
        let pos = a.active.as_ref().unwrap().pos;
        drag(&mut a, t + Duration::from_secs(2), (700.0, 400.0), (500.0, 300.0), 5);
        assert_eq!(a.active.as_ref().unwrap().pos, pos);
    }

    /// C6 (WIKI-10..13): W → write → the model reads the words → results → tap one → the
    /// article, paged, with its pictures → back to the results → back to the answer.
    #[test]
    fn wiki10_lookup_by_handwriting() {
        use crate::reader::{Job, Outcome};
        use crate::wiki::{Article, Block, Hit, Picture};
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "Marked: \"Lamport\".\nA computer scientist.");
        assert!(a.view().unwrap().wiki);
        let b = button(&a, Icon::Wiki);
        tap(&mut a, t + Duration::from_secs(1), b);
        assert_eq!(a.view().unwrap().status, "Wikipedia: write what to look up");
        assert!(!a.view().unwrap().wiki, "no [W] while writing");
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(2), (300.0, y), (600.0, y));
        let asked = a.platform.requests.len();
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        assert_eq!(a.platform.requests.len(), asked + 1);
        let (id, req) = a.platform.requests.last().unwrap();
        let id = *id;
        assert!(req.read_words == Some(crate::llm::ReadFor::Wiki) && req.images().count() == 1);
        assert!(a.panel.is_full(), "Wikipedia uses the whole screen");
        let v = a.view().unwrap();
        assert_eq!(v.status, "Wikipedia: reading your writing…");
        assert!(v.reading && !v.pen && v.max.is_none());
        a.on_llm(t, id, LlmEvent::Text("\"Leslie Lamport\"".into()));
        a.on_llm(t, id, LlmEvent::Done);
        let (jid, job) = a.platform.wiki_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Find("Leslie Lamport".into()));
        assert_eq!(a.view().unwrap().status, "Wikipedia: \u{201c}Leslie Lamport\u{201d}…");
        let hit = |t: &str| Hit { title: t.into(), path: format!("/content/b/{t}"), snippet: format!("About {t}.") };
        a.on_wiki(t, jid, Outcome::Hits(vec![hit("Leslie Lamport"), hit("TLA+")]));
        let v = a.view().unwrap();
        assert_eq!(v.status, "Wikipedia: \u{201c}Leslie Lamport\u{201d}");
        assert_eq!(v.lines[..4], ["\u{1}Leslie Lamport", "About Leslie Lamport.", "", "\u{1}TLA+"]);
        // The pen on the second result's snippet line opens it.
        let pr = a.panel.rect;
        let lh = a.panel.line_height();
        let row = |i: usize| pr.y as f32 + (40 + 2) as f32 + lh * (i as f32 + 1.5);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), (400.0, row(4)));
        let (jid, job) = a.platform.wiki_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Read { path: "/content/b/TLA+".into(), title: "TLA+".into() });
        assert_eq!(a.view().unwrap().status, "Wikipedia: opening TLA+…");
        let paras: Vec<Block> = (0..60).map(|i| Block::Para(format!("Paragraph {i}."))).collect();
        let mut blocks = vec![Block::Picture(Picture { w: 250, h: 200, grey: vec![0; 250 * 200], caption: "A diagram".into() })];
        blocks.extend(paras);
        a.on_wiki(t, jid, Outcome::Article(Article { title: "TLA+".into(), blocks }));
        let v = a.view().unwrap();
        assert!(v.status.starts_with("TLA+ · page 1/"), "{}", v.status);
        assert_eq!(v.figures.len(), 1);
        assert_eq!(v.figures[0].0, 0);
        a.on_key(t + Duration::from_secs(1), KEY_RIGHT, true);
        let v = a.view().unwrap();
        assert!(v.status.starts_with("TLA+ · page 2/"), "{}", v.status);
        assert!(v.figures.is_empty());
        // Back: the results; back again: the answer, panel as it was.
        let b = button(&a, Icon::Back);
        pen_tap(&mut a, t + Duration::from_secs(2), b);
        assert_eq!(a.view().unwrap().lines[0], "\u{1}Leslie Lamport");
        let b = button(&a, Icon::Back);
        pen_tap(&mut a, t + Duration::from_secs(3), b);
        assert!(!a.panel.is_full());
        let v = a.view().unwrap();
        assert_eq!(v.lines, ["Marked: \"Lamport\".", "A computer scientist."]);
        assert!(v.wiki && v.pen);
        assert_eq!(a.platform.requests.len(), asked + 1, "nothing asked of the model about the page");
    }

    /// C5 (WEB-1..8): the web, by handwriting: open straight to the whole screen, write an
    /// address, page down, tap a box, type into it, go back out.
    #[test]
    fn mac1_the_mac_takes_the_screen_and_gives_it_back() {
        use crate::mac::{Cmd, Event, Frame, Input, State, proto::Patch};
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        assert!(!a.view().unwrap().mac_button, "not before the answer");
        answer(&mut a, t, "An answer.");
        assert!(a.view().unwrap().mac_button);
        let b = button(&a, Icon::Mac);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let Some(Cmd::Start(id, _)) = a.platform.mac_cmds.first().cloned() else { panic!("{:?}", a.platform.mac_cmds) };
        assert_eq!(a.screen.refreshes.last(), Some(&(Rect { x: 0, y: 0, w: W, h: H }, true)), "MAC-1: the whole screen, cleanly");
        assert_eq!(a.tick_every(), Duration::from_millis(20));
        let t = pen_away(&mut a, t);
        // MAC-4: a frame is painted fast; one for another visit is dropped.
        let frame = |seq| Event::Frame(Frame { seq, state: State::Running, msg: String::new(), size: (512, 342), patch: Some(Patch { rect: Rect { x: 0, y: 0, w: 8, h: 1 }, bits: vec![seq as u8] }) });
        a.on_mac(t, id, frame(1));
        let fast = a.screen.fast.len();
        a.on_mac(t + Duration::from_millis(200), id + 1, frame(2));
        a.on_tick(t + Duration::from_millis(400));
        assert_eq!(a.screen.fast.len(), fast);
        // MAC-7, MAC-6: fingers and buttons go to the Mac; home doesn't close it.
        let layout = a.active.as_ref().unwrap().mac.as_ref().unwrap().layout().clone();
        let right = layout.keys.iter().find(|k| k.0.label == "→").unwrap().1;
        let at = ((right.x + 10) as f32, (right.y + 10) as f32);
        let t = t + Duration::from_secs(1);
        a.on_touch(t, vec![Contact { id: 1, x: at.0, y: at.1, major: 8 }]);
        a.on_touch(t, vec![]);
        a.on_key(t, KEY_HOME, true);
        a.on_key(t, KEY_HOME, false);
        let sent: Vec<Input> = a.platform.mac_cmds.iter().flat_map(|c| if let Cmd::Input(v) = c { v.clone() } else { vec![] }).collect();
        assert_eq!(sent, vec![Input::Key("ArrowRight", true), Input::Key("ArrowRight", false), Input::Key("ArrowDown", true), Input::Key("ArrowDown", false)]);
        assert!(a.is_active());
        // ✕: back to the answer, redrawn.
        let close = layout.buttons.iter().find(|b| b.0 == crate::mac::BarButton::Close).unwrap().1;
        let at = ((close.x + 10) as f32, (close.y + 10) as f32);
        a.on_touch(t, vec![Contact { id: 2, x: at.0, y: at.1, major: 8 }]);
        a.on_touch(t, vec![]);
        assert_eq!(a.platform.mac_cmds.last(), Some(&Cmd::Stop));
        assert!(a.active.as_ref().unwrap().mac.is_none());
        assert_eq!(a.tick_every(), Duration::from_millis(100));
        a.on_tick(t + Duration::from_secs(1));
        assert_eq!(a.view().unwrap().lines, vec!["An answer.".to_string()]);
        // Dismissed while the Mac is up (the idle timeout): it stops too.
        let b = button(&a, Icon::Mac);
        let t = pen_tap(&mut a, t + Duration::from_secs(2), b);
        let t = pen_away(&mut a, t);
        a.on_key(t, KEY_LEFT, true);
        a.dismiss();
        let n = a.platform.mac_cmds.len();
        assert_eq!(a.platform.mac_cmds[n - 2..], [Cmd::Input(vec![Input::Key("ArrowLeft", false)]), Cmd::Stop]);
        assert!(!a.is_active());
    }

    #[test]
    fn mac12_two_buttons_and_a_switch_between_the_network_mac_and_the_tablets() {
        use crate::mac::{BarButton, Cmd, Source};
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        assert!(a.view().unwrap().mac_button && a.view().unwrap().mac_net_button);
        let b = button(&a, Icon::MacNet);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let t = pen_away(&mut a, t);
        assert!(matches!(a.platform.mac_cmds[..], [Cmd::Start(_, Source::Network)]), "the ∞ Mac");
        let press = |a: &mut App<FakeScreen, FakePlatform>, t: Instant, which: BarButton| {
            let l = a.active.as_ref().unwrap().mac.as_ref().unwrap().layout().clone();
            let r = l.buttons.iter().find(|b| b.0 == which).unwrap().1;
            a.on_touch(t, vec![Contact { id: 1, x: (r.x + 10) as f32, y: (r.y + 10) as f32, major: 8 }]);
            a.on_touch(t, vec![]);
        };
        press(&mut a, t, BarButton::Switch);
        let Some(Cmd::Start(id2, Source::Local)) = a.platform.mac_cmds.last().cloned() else { panic!("{:?}", a.platform.mac_cmds) };
        assert_eq!(a.platform.mac_cmds[1], Cmd::Stop, "the first Mac stops before the second starts");
        assert_eq!(a.screen.refreshes.last(), Some(&(Rect { x: 0, y: 0, w: W, h: H }, true)));
        assert!(a.active.as_ref().is_some_and(|x| x.mac_id == id2));
        // Closed; the plain Mac button opens the tablet's, the ∞ one the network's.
        press(&mut a, t, BarButton::Close);
        let b = button(&a, Icon::Mac);
        let t = pen_tap(&mut a, t + Duration::from_secs(2), b);
        let t = pen_away(&mut a, t);
        assert!(matches!(a.platform.mac_cmds.last(), Some(Cmd::Start(_, Source::Local))));
        press(&mut a, t, BarButton::Close);
        let b = button(&a, Icon::MacNet);
        pen_tap(&mut a, t + Duration::from_secs(2), b);
        assert!(matches!(a.platform.mac_cmds.last(), Some(Cmd::Start(_, Source::Network))));
    }

    #[test]
    fn mac17_the_way_up_and_zoom_are_kept_for_next_time() {
        use crate::mac::{BarButton, Orientation};
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        let b = button(&a, Icon::Mac);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let t = pen_away(&mut a, t);
        let tap = |a: &mut App<FakeScreen, FakePlatform>, t: Instant, which: BarButton| {
            let s = a.active.as_ref().unwrap().mac.as_ref().unwrap();
            let r = s.layout().buttons.iter().find(|b| b.0 == which).unwrap().1;
            let r = s.rotation().to_screen(Rect { x: r.x + 10, y: r.y + 10, w: 1, h: 1 });
            a.on_touch(t, vec![Contact { id: 1, x: r.x as f32, y: r.y as f32, major: 8 }]);
            a.on_touch(t, vec![]);
        };
        tap(&mut a, t, BarButton::Zoom);
        tap(&mut a, t, BarButton::Turn);
        assert_eq!(a.screen.refreshes.last(), Some(&(Rect { x: 0, y: 0, w: W, h: H }, true)));
        tap(&mut a, t, BarButton::Close);
        assert!(a.active.as_ref().unwrap().mac.is_none());
        let b = button(&a, Icon::Mac);
        pen_tap(&mut a, t + Duration::from_secs(2), b);
        let s = a.active.as_ref().unwrap().mac.as_ref().unwrap();
        assert_eq!(s.view_prefs(), (Orientation::Landscape, 3));
    }

    #[test]
    fn mac19_handwriting_is_read_and_typed_into_the_mac() {
        use crate::mac::{BarButton, Cmd, Input, writing::WriteButton};
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        let b = button(&a, Icon::Mac);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let s = a.active.as_ref().unwrap().mac.as_ref().unwrap();
        let r = s.layout().buttons.iter().find(|b| b.0 == BarButton::Write).unwrap().1;
        let t = pen_tap(&mut a, t, ((r.x + 10) as f32, (r.y + 10) as f32));
        let w = a.active.as_ref().unwrap().mac.as_ref().unwrap().writing().unwrap().clone();
        let (x, y) = ((w.ink.x + 50) as f32, (w.ink.y + 50) as f32);
        pen(&mut a, t, (x, y), true, true);
        pen(&mut a, t + Duration::from_millis(50), (x + 80.0, y + 20.0), true, true);
        pen(&mut a, t + Duration::from_millis(100), (x + 80.0, y + 20.0), false, true);
        let ty = w.buttons.iter().find(|b| b.0 == WriteButton::Type).unwrap().1;
        let asked = a.platform.requests.len();
        let t = pen_tap(&mut a, t + Duration::from_millis(200), ((ty.x + 10) as f32, (ty.y + 10) as f32));
        assert_eq!(a.platform.requests.len(), asked + 1);
        let (id, req) = a.platform.requests.last().unwrap();
        assert_eq!(req.read_words, Some(crate::llm::ReadFor::Mac));
        let id = *id;
        a.on_llm(t, id, LlmEvent::Text("ok".into()));
        a.on_llm(t, id, LlmEvent::Done);
        let typed: Vec<Input> = a.platform.mac_cmds.iter().flat_map(|c| if let Cmd::Input(v) = c { v.clone() } else { vec![] }).filter(|i| matches!(i, Input::Type(..))).collect();
        assert_eq!(typed, vec![Input::Type("KeyO", false), Input::Type("KeyK", false)]);
    }

    #[test]
    fn web1_browse_by_handwriting() {
        use crate::web::{Job, Outcome, Page};
        let page = |n: u32, more: bool, editing: bool| Page {
            sid: "s1".into(),
            title: "Rust".into(),
            url: "https://rust-lang.org/".into(),
            n,
            more,
            editing,
            img: Arc::new(Drawing { w: 300, h: 200, grey: vec![0; 300 * 200] }),
        };
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        assert!(a.view().unwrap().web_button);
        let b = button(&a, Icon::Web);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        assert!(a.panel.is_full(), "WEB-1: the whole screen at once");
        let v = a.view().unwrap();
        assert_eq!(v.status, "Web: write an address");
        assert!(v.lines.is_empty(), "no history yet: no shortcuts");
        assert!(v.writing && v.reading && !v.web_button);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(1), (300.0, y), (600.0, y));
        let asked = a.platform.requests.len();
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        let (id, req) = a.platform.requests.last().unwrap();
        let id = *id;
        assert_eq!(req.read_words, Some(crate::llm::ReadFor::Web));
        assert_eq!(a.view().unwrap().status, "Web: reading your writing…");
        a.on_llm(t, id, LlmEvent::Text("rust-lang.org".into()));
        a.on_llm(t, id, LlmEvent::Done);
        let wa = a.panel.web_area();
        let (jid, job) = a.platform.web_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Open { q: "rust-lang.org".into(), w: wa.w, h: wa.h });
        assert_eq!(a.view().unwrap().status, "Web: \u{201c}rust-lang.org\u{201d}…");
        a.on_web(t, jid, Outcome::Page(page(0, true, false)));
        let v = a.view().unwrap();
        assert_eq!(v.status, "Rust · 1 ›");
        assert!(v.web.is_some() && !v.writing);
        // WEB-4: → asks for the next screen, keeping this one up meanwhile.
        a.on_key(t, KEY_RIGHT, true);
        let (jid, job) = a.platform.web_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Screen { sid: "s1".into(), n: 1 });
        let v = a.view().unwrap();
        assert_eq!(v.status, "Web: page 2…");
        assert!(v.web.is_some());
        a.on_web(t, jid, Outcome::Page(page(1, false, false)));
        assert_eq!(a.view().unwrap().status, "Rust · 2");
        a.on_key(t, KEY_RIGHT, true);
        assert_eq!(a.platform.web_jobs.len(), 2, "no screen after the last");
        // WEB-6: the pen on the picture is a tap there, in picture pixels.
        let pr = a.panel.rect;
        let t = pen_tap(&mut a, t + Duration::from_secs(1), ((pr.x + wa.x + 50) as f32, (pr.y + wa.y + 40) as f32));
        let (jid, job) = a.platform.web_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Tap { sid: "s1".into(), n: 1, x: 50, y: 40 });
        assert_eq!(a.view().unwrap().status, "Web: opening…");
        // WEB-7: it landed in a text box: the writing area opens; what's written is typed.
        a.on_web(t, jid, Outcome::Page(page(1, false, true)));
        let v = a.view().unwrap();
        assert_eq!(v.status, "Web: write what to type");
        assert!(v.writing && v.web.is_some());
        let t = write(&mut a, t + Duration::from_secs(1), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        let (id, req) = a.platform.requests.last().unwrap();
        let id = *id;
        assert_eq!(req.read_words, Some(crate::llm::ReadFor::Typing));
        a.on_llm(t, id, LlmEvent::Text("borrow checker".into()));
        a.on_llm(t, id, LlmEvent::Done);
        let (jid, job) = a.platform.web_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Type { sid: "s1".into(), text: "borrow checker".into() });
        a.on_web(t, jid, Outcome::Page(page(0, true, false)));
        // WEB-8: Back is the browser's; when it has nothing left, the answer comes back.
        let b = button(&a, Icon::Back);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let (jid, job) = a.platform.web_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Back { sid: "s1".into() });
        assert_eq!(a.view().unwrap().status, "Web: back…");
        a.on_web(t, jid, Outcome::Gone);
        assert!(!a.panel.is_full());
        let v = a.view().unwrap();
        assert_eq!(v.lines, ["An answer."]);
        assert!(v.web.is_none() && v.web_button && v.pen);
        assert_eq!(a.platform.requests.len(), asked + 2, "only the two readings went to the model");
        assert_eq!(a.platform.web_hist, [(1, "rust-lang.org".to_string())], "WEB-12: kept once it opened");
    }

    /// WEB-12: addresses opened before are shortcuts on the writing page; a tap (pen or finger)
    /// opens one without writing.
    #[test]
    fn web12_shortcuts_on_the_writing_page() {
        use crate::web::Job;
        let mut a = app();
        a.platform.web_hist = vec![(1, "rust-lang.org".into()), (4, "theguardian.com".into())];
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        let b = button(&a, Icon::Web);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let v = a.view().unwrap();
        assert_eq!(v.status, "Web: write an address, or tap one");
        assert_eq!(v.lines, ["\u{3}Opened before:", "", "\u{1}theguardian.com", "", "\u{1}rust-lang.org"]);
        let pr = a.panel.rect;
        let lh = a.panel.line_height();
        let row = |i: usize| pr.y as f32 + (40 + 2) as f32 + lh * (i as f32 + 1.5);
        // The blank line between is nothing; the second shortcut opens.
        let t = pen_tap(&mut a, t + Duration::from_secs(1), (300.0, row(3)));
        assert!(a.platform.web_jobs.is_empty());
        let t = pen_tap(&mut a, t + Duration::from_secs(1), (300.0, row(4)));
        let wa = a.panel.web_area();
        let (jid, job) = a.platform.web_jobs.last().unwrap().clone();
        assert_eq!(job, Job::Open { q: "rust-lang.org".into(), w: wa.w, h: wa.h });
        assert!(!a.view().unwrap().writing);
        assert_eq!(a.platform.requests.iter().filter(|(_, r)| r.read_words.is_some()).count(), 0, "nothing for the model to read");
        a.on_web(t, jid, crate::web::Outcome::Failed("Web: the renderer isn't reachable".into()));
        assert_eq!(a.platform.web_hist[0], (1, "rust-lang.org".to_string()), "not counted: it didn't open");
    }

    /// WEB-1, WEB-8: Cancel before anything is open leaves the web; errors show and keep the page.
    #[test]
    fn web1_cancel_and_errors() {
        use crate::web::{Outcome, Page};
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        let b = button(&a, Icon::Web);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let b = button(&a, Icon::Cancel);
        let t = pen_tap(&mut a, t, b);
        assert!(!a.panel.is_full());
        assert_eq!(a.view().unwrap().lines, ["An answer."]);
        // Unreadable: says so.
        let b = button(&a, Icon::Web);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(1), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        let id = a.platform.requests.last().unwrap().0;
        a.on_llm(t, id, LlmEvent::Text("?".into()));
        a.on_llm(t, id, LlmEvent::Done);
        assert!(a.view().unwrap().status.starts_with("Couldn't read that"));
        // WEB-2: search words aren't searched (off): pointed at Wikipedia instead.
        let jobs = a.platform.web_jobs.len();
        let w = a.active.as_mut().unwrap().web.as_mut().unwrap();
        w.stage = WebStage::Reading;
        w.words.clear();
        a.on_llm(t, id, LlmEvent::Text("b-tree insertion".into()));
        a.on_llm(t, id, LlmEvent::Done);
        assert_eq!(a.view().unwrap().status, "Web: \u{201c}b-tree insertion\u{201d} isn't a web address. For a search, use W (Wikipedia)");
        assert_eq!(a.platform.web_jobs.len(), jobs);
        // A page, then a failed tap: the error shows over the same page.
        a.active.as_mut().unwrap().web.as_mut().unwrap().stage = WebStage::Shown;
        a.active.as_mut().unwrap().web.as_mut().unwrap().page = Some(Page {
            sid: "s".into(), title: String::new(), url: "https://example.org/x".into(), n: 0, more: false, editing: false,
            img: Arc::new(Drawing { w: 300, h: 200, grey: vec![0; 300 * 200] }),
        });
        assert_eq!(a.view().unwrap().status, "example.org · 1");
        let (pr, wa) = (a.panel.rect, a.panel.web_area());
        let t = pen_tap(&mut a, t + Duration::from_secs(1), ((pr.x + wa.x + 5) as f32, (pr.y + wa.y + 5) as f32));
        let jid = a.platform.web_jobs.last().unwrap().0;
        a.on_web(t, jid, Outcome::Failed("Web: the page took too long".into()));
        let v = a.view().unwrap();
        assert_eq!(v.status, "Web: the page took too long");
        assert!(v.web.is_some());
        // Close ends it all.
        let b = button(&a, Icon::Close);
        pen_tap(&mut a, t + Duration::from_secs(1), b);
        assert!(a.view().is_none());
    }

    /// WIKI-10: unreadable writing, and a search finding nothing, say so; back returns.
    #[test]
    fn wiki10_unreadable_or_nothing_found() {
        use crate::reader::Outcome;
        let mut a = app();
        let t = trigger(&mut a, Instant::now());
        answer(&mut a, t, "An answer.");
        for (reply, outcome, status) in [("?", None, "Couldn't read that: try W again, writing more clearly"), ("Zzyzx", Some(Outcome::Hits(vec![])), "Wikipedia: nothing found for \u{201c}Zzyzx\u{201d}")] {
            let b = button(&a, Icon::Wiki);
            pen_tap(&mut a, t + Duration::from_secs(1), b);
            let ir = a.ink_rect();
            let y = (ir.y + 60) as f32;
            let t = write(&mut a, t + Duration::from_secs(2), (300.0, y), (600.0, y));
            let b = button(&a, Icon::Send);
            let t = pen_tap(&mut a, t, b);
            let id = a.platform.requests.last().unwrap().0;
            a.on_llm(t, id, LlmEvent::Text(reply.into()));
            a.on_llm(t, id, LlmEvent::Done);
            if let Some(o) = outcome {
                let jid = a.platform.wiki_jobs.last().unwrap().0;
                a.on_wiki(t, jid, o);
            }
            assert_eq!(a.view().unwrap().status, status);
            let b = button(&a, Icon::Back);
            pen_tap(&mut a, t + Duration::from_secs(1), b);
            assert_eq!(a.view().unwrap().lines, ["An answer."]);
        }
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
        let wrapped = a.wrapped(a.active.as_ref().unwrap(), None);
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
            a.on_touch(at(t0, 7000 + i * 100), vec![Contact { id: 70, x: 700.0 - s, y: 400.0, major: 8 }, Contact { id: 71, x: 700.0 + s, y: 400.0, major: 8 }]);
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

    // --- conversation (CV-6..12)

    fn pen(a: &mut App<FakeScreen, FakePlatform>, t: Instant, (x, y): (f32, f32), down: bool, in_range: bool) {
        a.on_pen(t, PenFrame { in_range, down, x, y });
    }

    /// Write a stroke from `from` to `to` with the pen; returns the time after it's lifted.
    fn write(a: &mut App<FakeScreen, FakePlatform>, t: Instant, from: (f32, f32), to: (f32, f32)) -> Instant {
        pen(a, t, from, false, true);
        for i in 0..=20 {
            let f = i as f32 / 20.0;
            pen(a, t + Duration::from_millis(10 + i * 5), (from.0 + (to.0 - from.0) * f, from.1 + (to.1 - from.1) * f), true, true);
        }
        pen(a, t + Duration::from_millis(120), to, false, true);
        t + Duration::from_millis(130)
    }

    fn pen_tap(a: &mut App<FakeScreen, FakePlatform>, t: Instant, p: (f32, f32)) -> Instant {
        pen(a, t, p, false, true);
        pen(a, t + Duration::from_millis(20), p, true, true);
        pen(a, t + Duration::from_millis(80), p, false, true);
        t + Duration::from_millis(100)
    }

    fn pen_away(a: &mut App<FakeScreen, FakePlatform>, t: Instant) -> Instant {
        pen(a, t, (0.0, 0.0), false, false);
        t + Duration::from_millis(1100)
    }

    fn dark(a: &App<FakeScreen, FakePlatform>, x: u32, y: u32) -> bool {
        let i = ((y * W + x) * 2) as usize;
        u16::from_le_bytes([a.screen.px[i], a.screen.px[i + 1]]) == 0
    }

    fn answer(a: &mut App<FakeScreen, FakePlatform>, t: Instant, text: &str) {
        let id = a.active.as_ref().unwrap().id;
        a.on_llm(t, id, LlmEvent::Text(text.into()));
        a.on_llm(t, id, LlmEvent::Done);
    }

    fn texts(m: &Message) -> Vec<String> {
        m.parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.clone()) } else { None }).collect()
    }

    fn grays(m: &Message) -> Vec<(Vec<u8>, u32, u32)> {
        m.parts.iter().filter_map(|p| if let Part::Image(Image::Gray(g, w, h)) = p { Some((g.clone(), *w, *h)) } else { None }).collect()
    }

    #[test]
    fn cv6_cv7_write_and_send_a_follow_up() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        assert!(!a.view().unwrap().pen, "no pen button while the answer streams");
        answer(&mut a, t, "Marked: \"Peterson's\". Asked: who is Peterson?\nGary L. Peterson, 1981.");
        assert!(a.view().unwrap().pen);
        let t = at(t0, 6000);
        let b = button(&a, Icon::Pen);
        tap(&mut a, t, b);
        assert!(a.view().unwrap().writing);
        let ir = a.ink_rect();
        // Write a stroke across the ink area: drawn live, with fast refreshes, under the pen.
        let fast0 = a.screen.fast.len();
        let y = (ir.y + ir.h / 2) as f32;
        let t = write(&mut a, at(t0, 7000), (300.0, y), (700.0, y));
        assert!(dark(&a, 500, y as u32), "ink drawn under the pen");
        assert!(a.screen.fast.len() > fast0, "live ink uses the fast refresh");
        assert!(a.screen.fast.len() - fast0 < 10, "batched: {}", a.screen.fast.len() - fast0);
        // Touch is ignored while the pen is near (CV-8): the Send tap is done with the pen.
        let send = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, send);
        let (id, req) = a.platform.requests.last().unwrap();
        assert_eq!(*id, 2);
        assert!(req.follow_up);
        let roles: Vec<Role> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User]);
        assert!(matches!(req.messages[0].parts[1], Part::Image(Image::Raw(..))), "the page again");
        assert!(texts(&req.messages[1])[0].starts_with("Marked:"));
        assert_eq!(texts(&req.messages[2]), [FOLLOW_UP_INK]);
        let q = grays(&req.messages[2]);
        assert_eq!(q.len(), 1);
        let (img, w, h) = &q[0];
        // Cropped to the writing plus a margin, black on white.
        assert!((440..=460).contains(w) && *h < 80, "{w}x{h}");
        assert_eq!(img.iter().filter(|v| **v == 0).count() > 400 * 3, true);
        let v = a.view().unwrap();
        assert!(!v.writing && !v.pen);
        assert_eq!(v.status, "Q2 · thinking…");
        // The second answer; then a third question carries the second one as text.
        answer(&mut a, t, "Q: why is it called that?\nBecause.");
        assert_eq!(a.view().unwrap().status, "Q2");

        let t = pen_away(&mut a, t);
        let b = button(&a, Icon::Pen);
        tap(&mut a, t, b);
        let t = write(&mut a, t + Duration::from_millis(200), (300.0, y), (600.0, y + 20.0));
        let b = button(&a, Icon::Send);
        pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let roles: Vec<Role> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
        assert_eq!(texts(&req.messages[2]), ["[My handwritten follow-up question. You read it as: why is it called that?]"]);
        assert_eq!(texts(&req.messages[3]), ["Q: why is it called that?\nBecause."]);
        assert_eq!(req.images().count(), 2, "page + newest question only (CV-11a)");
    }

    #[test]
    fn cv10a_highlight_is_sent_grey_and_then_turns_black() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "An answer.");
        // Circle-ish stroke on the page view: drawn live, then a clean full refresh of it.
        let t = write(&mut a, at(t0, 6000), (200.0, 400.0), (500.0, 400.0));
        assert!(a.screen.refreshes.iter().any(|(r, full)| *full && r.y < 400 && r.y + r.h > 400 && r.w < 400));
        assert!(a.view().unwrap().writing, "marking opens the question area");
        let ir = a.ink_rect();
        let t = write(&mut a, t, (300.0, (ir.y + 60) as f32), (500.0, (ir.y + 60) as f32));
        let b = button(&a, Icon::Send);
        pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let last = req.messages.last().unwrap();
        assert_eq!(texts(last), [FOLLOW_UP_BOTH]);
        let imgs = grays(last);
        assert_eq!(imgs.len(), 2, "view, then the question");
        let (view, w, h) = &imgs[0];
        assert_eq!((*w, *h), (W, H / 2), "the page view only");
        assert_eq!(view[400 * W as usize + 350], MARK_GREY);
        assert_eq!(view[200 * W as usize + 350], a.active.as_ref().unwrap().page_gray.as_ref().unwrap()[200 * W as usize + 350], "page pixels elsewhere");
        // After sending, the mark is earlier ink: black in the view.
        assert!(dark(&a, 350, 400));
    }

    #[test]
    fn cv10a_marks_follow_pan_and_zoom() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "An answer.");
        let t = write(&mut a, at(t0, 6000), (200.0, 400.0), (500.0, 400.0));
        let t = pen_away(&mut a, t);
        // Drag the view up by 100 px: the mark moves with the page.
        drag(&mut a, t, (700.0, 600.0), (700.0, 500.0), 5);
        let shift = (a.active.as_ref().unwrap().pos.cy - 468.0).round() as usize;
        assert!(shift > 50, "panned: {shift}");
        let v = a.view_image(a.active.as_ref().unwrap(), a.view_rect(false));
        assert_eq!(v[(400 - shift) * W as usize + 350], MARK_GREY);
        assert_ne!(v[400 * W as usize + 350], MARK_GREY);
    }

    #[test]
    fn cv8_touch_ignored_while_pen_near_and_palms_always() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "An answer.");
        let pos0 = a.active.as_ref().unwrap().pos;
        // Pen hovering: a drag (the palm) does nothing.
        pen(&mut a, at(t0, 6000), (700.0, 1500.0), false, true);
        drag(&mut a, at(t0, 6100), (700.0, 700.0), (700.0, 300.0), 5);
        assert_eq!(a.active.as_ref().unwrap().pos, pos0);
        // Just after the pen leaves: still ignored.
        pen(&mut a, at(t0, 7000), (700.0, 1500.0), false, false);
        drag(&mut a, at(t0, 7100), (700.0, 700.0), (700.0, 300.0), 5);
        assert_eq!(a.active.as_ref().unwrap().pos, pos0);
        // A big contact is a palm even without the pen.
        let t = at(t0, 9000);
        for i in 0..=5u64 {
            let c = Contact { id: 80, x: 700.0, y: 700.0 - i as f32 * 80.0, major: 30 };
            a.on_touch(t + Duration::from_millis(i * 100), vec![c]);
        }
        a.on_touch(t + Duration::from_millis(600), vec![]);
        assert_eq!(a.active.as_ref().unwrap().pos, pos0);
        // A finger, well after the pen left: pans.
        drag(&mut a, at(t0, 10000), (700.0, 700.0), (700.0, 300.0), 5);
        assert_ne!(a.active.as_ref().unwrap().pos, pos0);
    }

    #[test]
    fn cv8_pen_arriving_cancels_a_palm_drag() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "An answer.");
        let pos0 = a.active.as_ref().unwrap().pos;
        // The palm lands and slides a little before the pen comes in range...
        let c = |y: f32| vec![Contact { id: 90, x: 700.0, y, major: 10 }];
        a.on_touch(at(t0, 6000), c(700.0));
        a.on_touch(at(t0, 6100), c(660.0));
        pen(&mut a, at(t0, 6200), (700.0, 1500.0), false, true);
        a.on_touch(at(t0, 6300), c(500.0));
        a.on_touch(at(t0, 6400), c(300.0));
        pen(&mut a, at(t0, 6500), (700.0, 1500.0), false, false);
        a.on_touch(at(t0, 7800), c(250.0));
        a.on_touch(at(t0, 7900), vec![]);
        let p = a.active.as_ref().unwrap().pos;
        assert!((p.cy - pos0.cy).abs() <= 40.0, "at most the slide before the pen: {p:?}");
    }

    #[test]
    fn cv12_left_pages_back_to_the_previous_exchange() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        let long = "first answer words ".repeat(200);
        answer(&mut a, t, &long);
        let t = at(t0, 6000);
        let b = button(&a, Icon::Pen);
        tap(&mut a, t, b);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, at(t0, 7000), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        answer(&mut a, t, "Q: more?\nShort second answer.");
        assert_eq!(a.view().unwrap().status, "Q2");
        a.on_key(at(t0, 9000), KEY_LEFT, true);
        let v = a.view().unwrap();
        assert!(v.status.starts_with("Q1 · page ") && v.status.ends_with(&format!("/{}", v.status.split('/').nth(1).unwrap())), "{}", v.status);
        let pages: usize = v.status.rsplit('/').next().unwrap().parse().unwrap();
        assert_eq!(v.status, format!("Q1 · page {pages}/{pages}"), "lands on its last page");
        assert!(v.lines[0].contains("first answer"));
        // Right at the end of an earlier exchange goes forward to the next one.
        a.on_key(at(t0, 9500), KEY_RIGHT, true);
        assert_eq!(a.view().unwrap().status, "Q2");
        assert_eq!(a.view().unwrap().lines, ["Q: more?", "Short second answer."]);
    }

    #[test]
    fn cv6_cancel_and_clear() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "An answer.");
        let t = write(&mut a, at(t0, 6000), (200.0, 400.0), (500.0, 400.0));
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t, (300.0, y), (600.0, y));
        let b = button(&a, Icon::Clear);
        let t = pen_tap(&mut a, t, b);
        let act = a.active.as_ref().unwrap();
        assert!(act.ink.is_empty() && act.marks.is_empty() && act.writing);
        assert!(!dark(&a, 450, y as u32), "ink wiped");
        let t = write(&mut a, t, (300.0, y), (600.0, y));
        let n = a.platform.requests.len();
        let b = button(&a, Icon::Cancel);
        let t = pen_tap(&mut a, t, b);
        assert!(!a.view().unwrap().writing);
        assert_eq!(a.platform.requests.len(), n, "nothing sent");
        // Closing the writing area after live ink: one full refresh of the panel (ghosts).
        assert!(a.screen.refreshes.iter().rev().take(3).any(|(r, full)| *full && *r == a.panel.rect));
        // The pen presses Close too.
        let b = button(&a, Icon::Close);
        pen_tap(&mut a, t, b);
        assert!(!a.is_active());
    }

    // --- saved conversations (CV-14..17)

    fn close(a: &mut App<FakeScreen, FakePlatform>, t: Instant) -> Instant {
        let t = pen_away(a, t);
        let b = button(a, Icon::Close);
        tap(a, t, b);
        assert!(!a.is_active());
        t + Duration::from_millis(500)
    }

    /// Trigger, answer, one handwritten follow-up and its answer, close. Returns the time after.
    fn two_questions(a: &mut App<FakeScreen, FakePlatform>, t0: Instant) -> Instant {
        let t = trigger(a, t0);
        answer(a, t, "Marked: \"Peterson's\". Asked: who?\nGary L. Peterson.");
        let b = button(a, Icon::Pen);
        tap(a, at(t0, 6000), b);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(a, at(t0, 7000), (300.0, y), (600.0, y));
        let b = button(a, Icon::Send);
        let t = pen_tap(a, t, b);
        answer(a, t, "Q: when?\nIn 1981.");
        close(a, t)
    }

    fn saved(a: &App<FakeScreen, FakePlatform>, page: u32) -> Option<&(Conversation, Vec<String>)> {
        a.platform.disk.get(&format!("a5c8c70d-06e0-4538-832e-c47579f8efd8/{page}"))
    }

    /// CV-19: keep what the page looked like when it was asked about (as the tablet saves it).
    fn keep_page_image(a: &mut App<FakeScreen, FakePlatform>, name: &str) {
        let g = Geometry { width: a.screen.w, height: a.screen.h, stride: a.screen.w * 2, yoffset: 0 };
        let png = crate::capture::raw_to_png(&a.screen.px, &g).unwrap();
        a.platform.images.insert(name.into(), png);
    }

    /// CV-19: an unchanged page opens on the saved answers without asking; → stops at the last
    /// one; a follow-up sends the page along with the question.
    #[test]
    fn cv19_unchanged_page_opens_the_saved_answers() {
        let mut a = app();
        let t0 = Instant::now();
        let t = two_questions(&mut a, t0);
        keep_page_image(&mut a, "q1-page.png");
        let asked = a.platform.requests.len();
        let t = trigger(&mut a, t + Duration::from_secs(5));
        assert_eq!(a.platform.requests.len(), asked, "nothing sent");
        let v = a.view().unwrap();
        assert_eq!(v.status, "Q2 · saved");
        assert_eq!(v.lines, ["Q: when?", "In 1981."]);
        assert!(v.pen && v.ask && v.trash);
        a.on_key(t + Duration::from_millis(100), KEY_LEFT, true);
        assert_eq!(a.view().unwrap().status, "Q1 · saved");
        a.on_key(t + Duration::from_millis(200), KEY_RIGHT, true);
        a.on_key(t + Duration::from_millis(300), KEY_RIGHT, true);
        assert_eq!(a.view().unwrap().status, "Q2 · saved", "the last saved answer is the end");
        // A handwritten follow-up: earlier turns as text, then the page with the question.
        let b = button(&a, Icon::Pen);
        tap(&mut a, t + Duration::from_secs(1), b);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(2), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let roles: Vec<Role> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
        assert_eq!(texts(&req.messages[4]), [REVIEW_PAGE, FOLLOW_UP_INK]);
        assert_eq!(req.images().count(), 2, "the page and the question");
        assert!(!a.view().unwrap().ask);
        assert_eq!(a.view().unwrap().status, "Q3 · 2 earlier · thinking…");
        answer(&mut a, t, "Q: why?\nBecause.");
        let (c, _) = saved(&a, 26).unwrap();
        assert_eq!(c.exchanges.len(), 3);
        assert_eq!(c.exchanges[2].images, ["q3-question.png"]);
        // The next follow-up keeps the page with the first question of this visit.
        let b = button(&a, Icon::Pen);
        let t = pen_tap(&mut a, t + Duration::from_secs(5), b); // the pen is still near: it presses buttons
        let t = write(&mut a, t + Duration::from_secs(1), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let roles: Vec<Role> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
        assert_eq!(texts(&req.messages[4])[0], REVIEW_PAGE);
        assert_eq!(req.images().count(), 2);
    }

    fn dark_rows(img: &[u8], w: u32) -> Vec<u32> {
        img.chunks(w as usize).enumerate().filter(|(_, r)| r.iter().any(|&v| v < 80)).map(|(y, _)| y as u32).collect()
    }

    /// C8: [?] shows the shown answer's question in the page view: the page for a first
    /// question, the handwriting for a follow-up; ← → follow along; the pen on it, a tap on it,
    /// [?] again or ✎ bring the page back.
    #[test]
    fn c8_question_button_shows_what_was_asked() {
        let mut a = app();
        a.platform.keep_images = true;
        let t0 = Instant::now();
        let t = two_questions(&mut a, t0);
        assert_eq!(saved(&a, 26).unwrap().1, ["q1-page.png", "q2-question.png"]);
        let t = trigger(&mut a, t + Duration::from_secs(5));
        assert_eq!(a.view().unwrap().status, "Q2 · saved", "unchanged page (CV-19)");
        assert!(a.view().unwrap().question);
        // Q2 was handwritten, no marks: the writing alone, in the middle of the view.
        let b = button(&a, Icon::Question);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let v = a.view().unwrap();
        assert_eq!(v.status, "Q2 · your question");
        assert_eq!(v.lines, ["Q: when?", "In 1981."], "the answer stays below");
        let act = a.active.as_ref().unwrap();
        let (_, imgs) = act.q_imgs.as_ref().unwrap();
        assert_eq!(imgs.iter().map(|i| i.writing).collect::<Vec<_>>(), [true]);
        let vr = a.view_rect(false);
        let rows = dark_rows(act.view_img.as_ref().unwrap(), vr.w);
        assert!(!rows.is_empty() && rows.iter().all(|&y| (vr.h / 2).abs_diff(y) < 40), "writing centred: {rows:?}");
        // ← : Q1's question was the page itself.
        a.on_key(t + Duration::from_millis(100), KEY_LEFT, true);
        a.redraw_view(t + Duration::from_millis(100));
        assert_eq!(a.view().unwrap().status, "Q1 · your question");
        let act = a.active.as_ref().unwrap();
        let (v, imgs) = act.q_imgs.as_ref().unwrap();
        assert_eq!(*v, Some(0));
        assert_eq!(imgs.iter().map(|i| (i.writing, i.w, i.h)).collect::<Vec<_>>(), [(false, W, H)]);
        // The pen on the picture: the page view again, no mark made.
        let t = pen_tap(&mut a, t + Duration::from_secs(2), (700.0, 400.0));
        assert_eq!(a.view().unwrap().status, "Q1 · saved");
        assert!(a.active.as_ref().unwrap().marks.is_empty());
        // [?] twice toggles; ✎ also brings the page back.
        let b = button(&a, Icon::Question);
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        assert_eq!(a.view().unwrap().status, "Q1 · your question");
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        assert_eq!(a.view().unwrap().status, "Q1 · saved");
        let t = pen_tap(&mut a, t + Duration::from_secs(1), b);
        let p = button(&a, Icon::Pen);
        pen_tap(&mut a, t + Duration::from_secs(1), p);
        assert!(!a.active.as_ref().unwrap().show_q);
        assert!(!a.view().unwrap().question, "no [?] while writing");
    }

    /// C8: a marked view above the writing, neither overlapping, both inside the view.
    #[test]
    fn c8_question_picture_layout() {
        let (w, h) = (1404, 936);
        let view = QImage { writing: false, w, h, grey: vec![0; (w * h) as usize] };
        let hand = QImage { writing: true, w: 900, h: 200, grey: vec![0; 900 * 200] };
        let img = question_picture(w, h, &[hand, view]);
        let rows = dark_rows(&img, w);
        // Two dark blocks: the view (scaled to fit above) and the writing (full size, at the bottom).
        let gap = rows.windows(2).find(|p| p[1] > p[0] + 1).expect("a gap between them");
        assert!(gap[0] < h - 24 - 200 - 2, "view ends above the writing: {gap:?}");
        assert_eq!(*rows.last().unwrap(), h - 24 - 1, "writing ends at the margin");
        assert!(rows[0] >= 20);
    }

    /// CV-19: ↻ asks about the page again; a changed page also opens on the saved answers.
    #[test]
    fn cv19_ask_again_and_changed_page() {
        let mut a = app();
        let t0 = Instant::now();
        let t = two_questions(&mut a, t0);
        keep_page_image(&mut a, "q1-page.png");
        let t = trigger(&mut a, t + Duration::from_secs(5));
        let b = button(&a, Icon::Ask);
        tap(&mut a, t + Duration::from_secs(1), b);
        let (_, req) = a.platform.requests.last().unwrap();
        assert_eq!(texts(req.messages.last().unwrap()), [format!("Help me.{RESUMED}")]);
        assert_eq!(a.view().unwrap().status, "Q3 · 2 earlier · thinking…");
        answer(&mut a, t + Duration::from_secs(2), "Marked: \"x\".\nAgain.");
        assert_eq!(saved(&a, 26).unwrap().0.exchanges[2].images, ["q3-page.png"]);
        let t = close(&mut a, t + Duration::from_secs(3));
        // A new mark on the page (a 40 px stroke): still opens on the saved answers (user,
        // 2026-12-09); ✎ or ↻ ask.
        let w = a.screen.w as usize;
        for y in 700..705 {
            for x in 600..640 {
                a.screen.px[(y * w + x) * 2] = 0;
                a.screen.px[(y * w + x) * 2 + 1] = 0;
            }
        }
        let asked = a.platform.requests.len();
        let t = trigger(&mut a, t + Duration::from_secs(5));
        assert_eq!(a.platform.requests.len(), asked);
        assert_eq!(a.view().unwrap().status, "Q3 · saved");
        // No saved image (older conversations): the same.
        a.platform.images.clear();
        let t = close(&mut a, t + Duration::from_secs(1));
        trigger(&mut a, t + Duration::from_secs(5));
        assert_eq!(a.platform.requests.len(), asked);
    }

    /// CL-1, CL-3: with the sparkle switched on, ✎ asks Claude; switched off, the Spark again.
    #[test]
    fn cl1_ask_claude_then_the_spark_again() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "Marked: \"x\".\nFirst answer.");
        let b = button(&a, Icon::Claude);
        tap(&mut a, t + Duration::from_millis(500), b);
        assert!(a.buttons(a.active.as_ref().unwrap()).iter().any(|(i, _)| *i == Icon::ClaudeOn), "shown as on");
        let b = button(&a, Icon::Pen);
        tap(&mut a, t + Duration::from_secs(1), b);
        assert_eq!(a.view().unwrap().status, "Claude: write your question");
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(2), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        let t = pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        assert!(req.claude && req.follow_up);
        assert_eq!(req.user.as_deref(), Some("a5c8c70d-06e0-4538-832e-c47579f8efd8/26"));
        assert_eq!(req.images().count(), 2, "the page and the handwriting, as for ✎");
        assert!(a.view().unwrap().status.ends_with("Claude: thinking…"), "{}", a.view().unwrap().status);
        answer(&mut a, t + Duration::from_secs(3), "From Claude: Q: why?\nBecause.");
        let (c, _) = saved(&a, 26).unwrap();
        assert_eq!(c.exchanges[1].question.as_deref(), Some("[My handwritten follow-up question. You read it as: why?]"), "CL-9");
        assert_eq!(c.exchanges.iter().map(|e| e.model.as_str()).collect::<Vec<_>>(), ["test-model", "claude"]);
        // Switched off: ✎ goes to the Spark again, with Claude's answer in the history.
        let b = button(&a, Icon::ClaudeOn);
        let t = pen_tap(&mut a, t + Duration::from_secs(4), b);
        let b = button(&a, Icon::Pen);
        let t = pen_tap(&mut a, t + Duration::from_secs(4), b);
        assert_ne!(a.view().unwrap().status, "Claude: write your question");
        let t = write(&mut a, t + Duration::from_secs(5), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        assert!(!req.claude);
        answer(&mut a, t + Duration::from_secs(6), "Q: and?\nAlso.");
        let (c, _) = saved(&a, 26).unwrap();
        assert_eq!(c.exchanges[2].model, "test-model");
    }

    /// IN-11: xochitl is nudged once a minute while the reader uses the panel or an answer is
    /// coming; not when the reader has left it alone for 4 minutes, nor while the pen is near.
    #[test]
    fn in11_keep_xochitl_awake_while_in_use() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        a.on_tick(t + Duration::from_secs(30));
        assert_eq!(a.platform.nudges, 0, "the trigger itself was input xochitl saw");
        a.on_tick(t + Duration::from_secs(61));
        assert_eq!(a.platform.nudges, 1, "an answer is coming");
        answer(&mut a, t + Duration::from_secs(62), "Marked: \"x\".\nDone.");
        a.on_tick(t + Duration::from_secs(122));
        assert_eq!(a.platform.nudges, 2, "the reader touched the panel lately");
        a.on_key(t + Duration::from_secs(150), KEY_RIGHT, true);
        a.on_tick(t + Duration::from_secs(380));
        assert_eq!(a.platform.nudges, 3, "less than 4 min after the last input");
        a.on_tick(t + Duration::from_secs(450));
        assert_eq!(a.platform.nudges, 3, "quiet for longer: xochitl may sleep as usual");
        a.active.as_mut().unwrap().pen_near = true;
        a.on_key(t + Duration::from_secs(460), KEY_RIGHT, true);
        a.on_tick(t + Duration::from_secs(530));
        assert_eq!(a.platform.nudges, 3, "never while the pen is near");
    }

    #[test]
    fn cv14_saved_after_each_answer() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        assert!(saved(&a, 26).is_none(), "nothing saved before an answer");
        answer(&mut a, t, "Marked: \"Peterson's\". Asked: who?\nGary L. Peterson.");
        let (c, files) = saved(&a, 26).unwrap();
        assert_eq!((c.page, c.document.as_str(), c.name.as_str()), (27, "a5c8c70d-06e0-4538-832e-c47579f8efd8", "Book"));
        assert_eq!(c.exchanges.len(), 1);
        assert_eq!(c.exchanges[0].question, None);
        assert_eq!(c.exchanges[0].model, "test-model");
        assert_eq!(c.exchanges[0].images, ["q1-page.png"]);
        assert_eq!(files, &["q1-page.png"]);
        a.dismiss();
        let mut a2 = app();
        let t = two_questions(&mut a2, t0);
        let (c, files) = saved(&a2, 26).unwrap();
        assert_eq!(c.exchanges.len(), 2);
        assert_eq!(c.exchanges[1].question.as_deref(), Some("[My handwritten follow-up question. You read it as: when?]"));
        assert_eq!(c.exchanges[1].images, ["q2-question.png"]);
        assert_eq!(files, &["q1-page.png", "q2-question.png"], "each image written once");
        let _ = t;
    }

    #[test]
    fn cv16_trigger_again_continues_the_conversation() {
        let mut a = app();
        let t0 = Instant::now();
        let t = two_questions(&mut a, t0);
        let t = trigger(&mut a, t + Duration::from_secs(5));
        assert_eq!(a.view().unwrap().status, "Q2 · saved", "nothing asked on its own (CV-19)");
        let b = button(&a, Icon::Ask);
        tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let roles: Vec<Role> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
        assert!(req.follow_up);
        assert!(texts(&req.messages[0])[0].contains("You read my marks as: Marked: \"Peterson's\""), "{:?}", texts(&req.messages[0]));
        assert_eq!(texts(&req.messages[2]), ["[My handwritten follow-up question. You read it as: when?]"]);
        assert_eq!(req.images().count(), 1, "only today's page; earlier images aren't re-sent");
        assert_eq!(texts(&req.messages[4]), [format!("Help me.{RESUMED}")]);
        assert_eq!(a.view().unwrap().status, "Q3 · 2 earlier · thinking…");
        assert!(a.view().unwrap().trash);
        // Left goes back to the earlier answers.
        a.on_key(t + Duration::from_millis(100), KEY_LEFT, true);
        assert_eq!(a.view().unwrap().status, "Q2");
        assert_eq!(a.view().unwrap().lines, ["Q: when?", "In 1981."]);
        a.on_key(t + Duration::from_millis(200), KEY_RIGHT, true);
        answer(&mut a, t + Duration::from_millis(300), "Marked: \"AFTER_YOU\".\nWhose turn it is.");
        let (c, _) = saved(&a, 26).unwrap();
        assert_eq!(c.exchanges.len(), 3);
        assert_eq!(c.exchanges[2].images, ["q3-page.png"]);
        // A follow-up now carries the earlier visit as text and today's page as the image.
        let b = button(&a, Icon::Pen);
        tap(&mut a, t + Duration::from_secs(1), b);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t = write(&mut a, t + Duration::from_secs(2), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        pen_tap(&mut a, t, b);
        let (_, req) = a.platform.requests.last().unwrap();
        let roles: Vec<Role> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
        assert_eq!(req.images().count(), 2, "today's page and the question");
        // Another page of the book starts fresh.
        a.dismiss();
        a.platform.page = Some(page_key(27));
        trigger(&mut a, t + Duration::from_secs(10));
        assert_eq!(a.platform.requests.last().unwrap().1.messages.len(), 1);
        assert!(!a.view().unwrap().trash);
    }

    #[test]
    fn cv17_bin_needs_a_second_tap_and_keeps_this_visit() {
        let mut a = app();
        let t0 = Instant::now();
        let t = two_questions(&mut a, t0);
        let t = trigger(&mut a, t + Duration::from_secs(5));
        let b = button(&a, Icon::Ask);
        tap(&mut a, t, b);
        answer(&mut a, t, "Third answer.");
        // One tap only arms it; it disarms after 3 s.
        let bin = button(&a, Icon::Trash);
        tap(&mut a, t + Duration::from_millis(500), bin);
        assert_eq!(a.view().unwrap().status, "Q3 · Tap the bin again to delete");
        a.on_tick(t + Duration::from_millis(4000));
        assert_eq!(a.platform.cleared, 0);
        assert_eq!(a.view().unwrap().status, "Q3");
        tap(&mut a, t + Duration::from_millis(5000), bin);
        tap(&mut a, t + Duration::from_millis(6000), bin);
        assert_eq!(a.platform.cleared, 1);
        assert!(saved(&a, 26).is_none());
        let v = a.view().unwrap();
        assert_eq!(v.status, "Saved questions deleted", "this visit is now the only question");
        assert!(!v.trash);
        assert_eq!(v.lines, ["Third answer."]);
        a.on_key(t + Duration::from_millis(6500), KEY_LEFT, true);
        assert_eq!(a.view().unwrap().lines, ["Third answer."], "nothing earlier any more");
        // Asking on: saved again, from this visit only.
        let b = button(&a, Icon::Pen);
        tap(&mut a, t + Duration::from_secs(10), b);
        let ir = a.ink_rect();
        let y = (ir.y + 60) as f32;
        let t2 = write(&mut a, t + Duration::from_secs(11), (300.0, y), (600.0, y));
        let b = button(&a, Icon::Send);
        let t2 = pen_tap(&mut a, t2, b);
        answer(&mut a, t2, "Q: more?\nYes.");
        let (c, _) = saved(&a, 26).unwrap();
        assert_eq!(c.exchanges.len(), 2);
        assert_eq!(c.exchanges[0].answer, "Third answer.");
    }

    #[test]
    fn cv15_unknown_page_is_not_saved() {
        let mut a = app();
        a.platform.page = None;
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        answer(&mut a, t, "An answer.");
        assert!(a.platform.disk.is_empty());
        let v = a.view().unwrap();
        assert_eq!(v.status, "not saved");
        assert!(!v.trash);
    }

    #[test]
    fn cv14_errors_are_not_saved() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        a.on_llm(t, 1, LlmEvent::Text("partial".into()));
        a.on_llm(t, 1, LlmEvent::Error("Stalled".into()));
        assert!(a.platform.disk.is_empty(), "a broken answer isn't kept");
    }

    /// UI-19: a dot is added every 5 s while waiting, then they go when the answer starts.
    #[test]
    fn ui19_dots_while_waiting() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0); // asked when the trigger fired, just before t
        assert_eq!(a.view().unwrap().status, "thinking…");
        a.on_tick(t + Duration::from_millis(5000));
        assert_eq!(a.view().unwrap().status, "thinking….");
        a.on_tick(t + Duration::from_millis(17000));
        assert_eq!(a.view().unwrap().status, "thinking…...");
        a.on_llm(t + Duration::from_millis(17000), 1, LlmEvent::LookingUp("Lamport".into()));
        a.on_tick(t + Duration::from_millis(20000));
        assert_eq!(a.view().unwrap().status, "Wikipedia: Lamport…....");
        a.on_llm(t + Duration::from_millis(21000), 1, LlmEvent::Text("Answer.".into()));
        a.on_tick(t + Duration::from_millis(26000));
        assert_eq!(a.view().unwrap().status, "…");
    }

    /// WIKI-6: the panel says what's being looked up until the answer starts.
    #[test]
    fn wiki6_lookup_shown_while_thinking() {
        let mut a = app();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        a.on_llm(t, 1, LlmEvent::Thinking);
        a.on_llm(t, 1, LlmEvent::LookingUp("Peterson's algorithm".into()));
        assert_eq!(a.view().unwrap().status, "Wikipedia: Peterson's algorithm…");
        a.on_llm(t, 1, LlmEvent::Text("Gary L. Peterson.".into()));
        assert_eq!(a.view().unwrap().status, "…");
        a.on_llm(t, 1, LlmEvent::Text("\n\nWikipedia: Peterson's algorithm".into()));
        a.on_llm(t, 1, LlmEvent::Done);
        let v = a.view().unwrap();
        assert_eq!(v.lines.last().unwrap(), "Wikipedia: Peterson's algorithm");
        assert_eq!(v.status, "");
    }

    #[test]
    fn app11_low_memory_says_so_instead_of_asking() {
        let mut a = app();
        a.platform.mem_kb = Some(30_000);
        let before = a.screen.px.clone();
        let t0 = Instant::now();
        let t = trigger(&mut a, t0);
        assert!(a.platform.requests.is_empty(), "nothing sent");
        let v = a.view().unwrap();
        assert_eq!(v.status, "Low memory (29 MB free): restart the reader app");
        assert!(!v.pen);
        let b = button(&a, Icon::Close);
        tap(&mut a, t, b);
        assert!(a.screen.px == before, "restored");
        // Enough memory: asks as usual.
        a.platform.mem_kb = Some(300_000);
        trigger(&mut a, t + Duration::from_secs(5));
        assert_eq!(a.platform.requests.len(), 1);
    }
}
