//! The Mac's wire format, shared by the network service (tools/mac/mac.py, over HTTP) and the
//! local emulator (tools/minivmac/, over pipes), and the two calls the tablet makes to the
//! service: wait for the next screen change, and send input. Parsing and encoding are pure;
//! `Client` does the I/O.

use std::fmt::Write as _;
use std::io::{BufRead, Read as _};
use std::time::Duration;

use crate::config;
use crate::http::{self, Cancel, Timeouts, Url};
use crate::panel::Rect;

/// MAC-5, MAC-6: what the tablet sends. Key names are DOM key/code names (`ArrowLeft`, `KeyA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// The pointer to this Mac pixel.
    Move { x: u16, y: u16 },
    /// The mouse button down (true) or up.
    Button(bool),
    Key(&'static str, bool),
    /// MAC-19: type this key (with Shift if true), after the typed keys before it.
    Type(&'static str, bool),
    /// MAC-20: send the whole screen next (the Mac Plus, thawed: the tablet has nothing).
    Refresh,
}

/// At most this many events to a line (the emulator reads lines of up to 4 KB).
const LINE_EVENTS: usize = 200;

/// `events` as `encode`d lines of at most `LINE_EVENTS` events each.
pub fn lines(events: &[Input]) -> Vec<String> {
    events.chunks(LINE_EVENTS).map(encode).collect()
}

/// `/input?e=` value: `m:X:Y`, `d`, `u`, `k:NAME:1|0`, `t:NAME:1|0` (typed, 1 = with Shift), comma-separated. The names are ours
/// (letters, digits): nothing to escape.
pub fn encode(events: &[Input]) -> String {
    let mut s = String::new();
    for (i, e) in events.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        match *e {
            Input::Move { x, y } => write!(s, "m:{x}:{y}").unwrap(),
            Input::Button(down) => s.push(if down { 'd' } else { 'u' }),
            Input::Key(k, down) => write!(s, "k:{k}:{}", u8::from(down)).unwrap(),
            Input::Type(k, shift) => write!(s, "t:{k}:{}", u8::from(shift)).unwrap(),
            Input::Refresh => s.push('f'),
        }
    }
    s
}

/// MAC-5: a pointer move followed by another one is dropped: only where it ends matters.
pub fn coalesce(events: impl IntoIterator<Item = Input>) -> Vec<Input> {
    let mut out: Vec<Input> = Vec::new();
    for e in events {
        if let (Some(Input::Move { .. }), Input::Move { .. }) = (out.last(), e) {
            out.pop();
        }
        out.push(e);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The page is loading or the Mac is booting (`msg` says what it shows).
    Starting,
    Running,
    /// The browser failed; the service starts it again on the next request.
    Error,
}

/// A changed rectangle of the Mac screen: `rect` in Mac pixels; `bits` row by row, each row
/// padded to whole bytes, most significant bit first, 1 = black.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub rect: Rect,
    pub bits: Vec<u8>,
}

impl Patch {
    pub fn row_bytes(&self) -> usize {
        self.rect.w.div_ceil(8) as usize
    }

    /// Is pixel (x, y) of the patch (patch coordinates) black?
    pub fn black(&self, x: u32, y: u32) -> bool {
        let b = self.bits[y as usize * self.row_bytes() + (x / 8) as usize];
        b & (0x80 >> (x % 8)) != 0
    }
}

/// MAC-3: one answer to `/frame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// What to ask for next (the service's change counter).
    pub seq: u64,
    pub state: State,
    pub msg: String,
    /// The Mac screen's size, if it is showing (0 × 0 while starting).
    pub size: (u32, u32),
    /// What changed, if anything.
    pub patch: Option<Patch>,
}

pub fn frame_path(seq: u64, wait: Duration) -> String {
    format!("/frame?v={seq}&wait={}", wait.as_millis())
}

/// MAC-3: a frame's first line, before its bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    seq: u64,
    state: State,
    msg: String,
    size: (u32, u32),
    rect: Rect,
}

impl Header {
    pub fn parse(line: &[u8]) -> Result<Header, String> {
        let m: serde_json::Value = serde_json::from_slice(line).map_err(|e| format!("Mac: {e}"))?;
        let num = |k: &str| m[k].as_u64().ok_or_else(|| format!("Mac: no {k}"));
        let state = match m["state"].as_str() {
            Some("running") => State::Running,
            Some("starting") => State::Starting,
            Some("error") => State::Error,
            s => return Err(format!("Mac: state {s:?}")),
        };
        let dim = |k: &str| num(k).and_then(|v| u32::try_from(v).ok().filter(|&v| v <= 4096).ok_or_else(|| format!("Mac: {k} {v}")));
        let size = (dim("w")?, dim("h")?);
        let rect = Rect { x: dim("x")?, y: dim("y")?, w: dim("rw")?, h: dim("rh")? };
        if rect.w > 0 && rect.h > 0 && (rect.x + rect.w > size.0 || rect.y + rect.h > size.1) {
            return Err(format!("Mac: patch {rect:?} outside {size:?}"));
        }
        Ok(Header { seq: num("seq")?, state, msg: m["msg"].as_str().unwrap_or("").to_string(), size, rect })
    }

    /// How many bytes of bits follow.
    pub fn bits_len(&self) -> usize {
        if self.rect.w == 0 || self.rect.h == 0 { 0 } else { self.rect.w.div_ceil(8) as usize * self.rect.h as usize }
    }

    pub fn with_bits(self, bits: Vec<u8>) -> Result<Frame, String> {
        let want = self.bits_len();
        if bits.len() != want {
            return Err(format!("Mac: {} bytes of bits, expected {want}", bits.len()));
        }
        let patch = (want > 0).then_some(Patch { rect: self.rect, bits });
        Ok(Frame { seq: self.seq, state: self.state, msg: self.msg, size: self.size, patch })
    }
}

/// One line of JSON, a newline, the patch's bits (an answer to `/frame`).
pub fn parse_frame(body: &[u8]) -> Result<Frame, String> {
    let nl = body.iter().position(|&b| b == b'\n').ok_or("Mac: no header line")?;
    Header::parse(&body[..nl])?.with_bits(body[nl + 1..].to_vec())
}

/// MAC-12: the next frame from a stream of them (the local emulator's output), or `None` when
/// the stream ends between frames.
pub fn read_frame(r: &mut impl BufRead) -> Result<Option<Frame>, String> {
    let mut line = Vec::new();
    let n = r.take(4096).read_until(b'\n', &mut line).map_err(|e| format!("Mac: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        return Err("Mac: no header line".into());
    }
    let head = Header::parse(&line)?;
    let mut bits = vec![0; head.bits_len()];
    r.read_exact(&mut bits).map_err(|e| format!("Mac: {e}"))?;
    head.with_bits(bits).map(Some)
}

/// How long the service holds `/frame` when nothing changes (the tablet asks again at once).
pub const WAIT: Duration = Duration::from_secs(8);

/// The two calls, to `[mac] url`.
pub struct Client {
    base: Url,
}

impl Client {
    pub fn new(cfg: &config::Mac) -> Result<Client, String> {
        Ok(Client { base: Url::parse(&cfg.url)? })
    }

    /// MAC-3: the next change after `seq` (or nothing new after `WAIT`).
    pub fn frame(&self, seq: u64, cancel: &Cancel) -> Result<Frame, String> {
        let t = Timeouts { connect: Duration::from_secs(3), first_byte: WAIT + Duration::from_secs(5), stall: Duration::from_secs(5) };
        let body = http::get(&self.base.join(&frame_path(seq, WAIT)), t, cancel, 1 << 20).map_err(|e| format!("Mac: {e}"))?;
        parse_frame(&body)
    }

    /// MAC-5, MAC-6.
    pub fn send(&self, events: &[Input], cancel: &Cancel) -> Result<(), String> {
        let t = Timeouts { connect: Duration::from_secs(2), first_byte: Duration::from_secs(3), stall: Duration::from_secs(3) };
        http::get(&self.base.join(&format!("/input?e={}", encode(events))), t, cancel, 64).map(|_| ()).map_err(|e| format!("Mac: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac19_typed_keys_and_lines() {
        assert_eq!(encode(&[Input::Type("KeyA", true), Input::Type("Space", false), Input::Refresh]), "t:KeyA:1,t:Space:0,f");
        let many = vec![Input::Type("KeyA", false); 450];
        assert_eq!(lines(&many).iter().map(|l| l.split(',').count()).collect::<Vec<_>>(), [200, 200, 50]);
    }

    #[test]
    fn mac5_encode_and_coalesce() {
        let ev = coalesce([
            Input::Move { x: 1, y: 2 },
            Input::Move { x: 3, y: 4 },
            Input::Button(true),
            Input::Move { x: 5, y: 6 },
            Input::Button(false),
            Input::Key("ArrowLeft", true),
            Input::Key("ArrowLeft", false),
        ]);
        assert_eq!(encode(&ev), "m:3:4,d,m:5:6,u,k:ArrowLeft:1,k:ArrowLeft:0");
    }

    #[test]
    fn mac3_parse_a_patch() {
        // A 10 × 2 patch at (8, 1) of a 512 × 342 screen: two bytes a row.
        let mut body = br#"{"seq": 7, "state": "running", "msg": "", "w": 512, "h": 342, "x": 8, "y": 1, "rw": 10, "rh": 2}"#.to_vec();
        body.push(b'\n');
        body.extend_from_slice(&[0b1000_0000, 0b0100_0000, 0, 0]);
        let f = parse_frame(&body).unwrap();
        assert_eq!((f.seq, f.state, f.size), (7, State::Running, (512, 342)));
        let p = f.patch.unwrap();
        assert_eq!(p.rect, Rect { x: 8, y: 1, w: 10, h: 2 });
        assert!(p.black(0, 0) && p.black(9, 0) && !p.black(1, 0) && !p.black(0, 1));
    }

    #[test]
    fn mac3_parse_nothing_new_and_bad_answers() {
        let f = parse_frame(b"{\"seq\": 3, \"state\": \"starting\", \"msg\": \"Loading\", \"w\": 0, \"h\": 0, \"x\": 0, \"y\": 0, \"rw\": 0, \"rh\": 0}\n").unwrap();
        assert_eq!((f.state, f.msg.as_str(), f.patch), (State::Starting, "Loading", None));
        // Too few bits, a patch off the screen, no header.
        assert!(parse_frame(b"{\"seq\": 1, \"state\": \"running\", \"w\": 16, \"h\": 2, \"x\": 0, \"y\": 0, \"rw\": 16, \"rh\": 2}\n\x00").is_err());
        assert!(parse_frame(b"{\"seq\": 1, \"state\": \"running\", \"w\": 16, \"h\": 2, \"x\": 8, \"y\": 0, \"rw\": 16, \"rh\": 1}\n\x00\x00").is_err());
        assert!(parse_frame(b"garbage").is_err());
    }

    #[test]
    fn mac12_read_frames_from_a_stream() {
        let mut s = br#"{"seq": 1, "state": "starting", "msg": "", "w": 512, "h": 342, "x": 0, "y": 0, "rw": 0, "rh": 0}"#.to_vec();
        s.push(b'\n');
        s.extend_from_slice(br#"{"seq": 2, "state": "running", "msg": "", "w": 512, "h": 342, "x": 8, "y": 1, "rw": 16, "rh": 2}"#);
        s.push(b'\n');
        s.extend_from_slice(&[1, 2, 3, 4]);
        let mut r = &s[..];
        assert_eq!(read_frame(&mut r).unwrap().unwrap().state, State::Starting);
        let f = read_frame(&mut r).unwrap().unwrap();
        assert_eq!(f.patch.unwrap().bits, [1, 2, 3, 4]);
        assert_eq!(read_frame(&mut r), Ok(None), "the end, between frames");
        // Cut short in the bits, or in the header line.
        let mut cut = &s[..s.len() - 1];
        read_frame(&mut cut).unwrap();
        assert!(read_frame(&mut cut).is_err());
        assert!(read_frame(&mut &b"{\"seq\": 1"[..]).is_err());
    }
}
