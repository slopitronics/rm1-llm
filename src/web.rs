//! C5 (specs/web.md): web pages, rendered by the sandboxed renderer on the homelab
//! (`tools/web/browse.py`) and shown here as greyscale pictures, one screen at a time. The tablet
//! only sends what was written or tapped and draws what comes back.

use std::sync::Arc;
use std::time::Duration;

use crate::config;
use crate::http::{self, Cancel, HttpError, Url};
use crate::panel::Drawing;

/// What to ask the renderer for.
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// WEB-2: a web address (as read from the handwriting) or search words; a new page `w × h`.
    Open { q: String, w: u32, h: u32 },
    /// WEB-4: screen `n` of the current page.
    Screen { sid: String, n: u32 },
    /// WEB-6: a tap at (x, y) on screen `n` (picture pixels).
    Tap { sid: String, n: u32, x: u32, y: u32 },
    /// WEB-7: type into the focused box, then Enter.
    Type { sid: String, text: String },
    /// WEB-8: the browser's Back.
    Back { sid: String },
}

/// One screen of a page, as shown.
#[derive(Debug, Clone)]
pub struct Page {
    pub sid: String,
    pub title: String,
    pub url: String,
    /// Which screen (0 = the top of the page).
    pub n: u32,
    /// More screens below.
    pub more: bool,
    /// A text box has the focus (a tap landed in one): what's written next is typed there.
    pub editing: bool,
    pub img: Arc<Drawing>,
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Page(Page),
    /// Back from the first page: nothing left to go back to.
    Gone,
    Failed(String),
}

/// Query-string escaping (everything but unreserved characters).
fn esc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The request path for a job.
pub fn path(job: &Job) -> String {
    match job {
        Job::Open { q, w, h } => format!("/open?q={}&w={w}&h={h}", esc(q)),
        Job::Screen { sid, n } => format!("/page?sid={}&n={n}", esc(sid)),
        Job::Tap { sid, n, x, y } => format!("/tap?sid={}&n={n}&x={x}&y={y}", esc(sid)),
        Job::Type { sid, text } => format!("/type?sid={}&text={}", esc(sid), esc(text)),
        Job::Back { sid } => format!("/back?sid={}", esc(sid)),
    }
}

/// A renderer answer: one line of JSON, then a 4-bit grey PNG (none for `gone`).
pub fn parse(body: &[u8]) -> Result<Outcome, String> {
    let nl = body.iter().position(|&b| b == b'\n').ok_or("renderer: no header line")?;
    let meta: serde_json::Value = serde_json::from_slice(&body[..nl]).map_err(|e| format!("renderer: {e}"))?;
    if meta["gone"].as_bool() == Some(true) {
        return Ok(Outcome::Gone);
    }
    let (w, h, px) = crate::capture::decode_png_g4(&body[nl + 1..]).map_err(|e| format!("renderer picture: {e}"))?;
    let s = |k: &str| meta[k].as_str().unwrap_or_default().to_string();
    Ok(Outcome::Page(Page {
        sid: s("sid"),
        title: s("title"),
        url: s("url"),
        n: meta["page"].as_u64().unwrap_or(0) as u32,
        more: meta["more"].as_bool().unwrap_or(false),
        editing: meta["editing"].as_bool().unwrap_or(false),
        img: Arc::new(Drawing { w, h, grey: px.into_iter().map(|v| v * 17).collect() }),
    }))
}

/// Run one job against the renderer at `cfg.url`.
pub fn run(cfg: &config::Web, job: &Job, cancel: &Cancel) -> Outcome {
    let Ok(base) = Url::parse(&cfg.url) else {
        return Outcome::Failed("Web isn't set up ([web] url)".into());
    };
    let d = Duration::from_secs_f32(cfg.timeout_s.max(1.0));
    let t = http::Timeouts { connect: Duration::from_secs(3), first_byte: d, stall: Duration::from_secs(10) };
    match http::get(&base.join(&path(job)), t, cancel, 8 << 20) {
        Ok(body) => parse(&body).unwrap_or_else(Outcome::Failed),
        Err(HttpError::Status(_, msg)) => Outcome::Failed(format!("Web: {msg}")),
        Err(HttpError::Connect(_)) => Outcome::Failed("Web: the renderer isn't reachable".into()),
        Err(HttpError::FirstByteTimeout) => Outcome::Failed("Web: the page took too long".into()),
        Err(e) => Outcome::Failed(format!("Web: {e}")),
    }
}

/// WEB-12: the addresses opened from the writing page: (times opened, address), most recent first.
pub type History = Vec<(u32, String)>;

/// At most this many addresses are kept.
const HISTORY_MAX: usize = 50;

pub fn parse_history(text: &str) -> History {
    text.lines()
        .filter_map(|l| {
            let (n, a) = l.split_once('\t')?;
            Some((n.trim().parse().ok()?, a.trim().to_string()))
        })
        .filter(|(_, a)| !a.is_empty())
        .take(HISTORY_MAX)
        .collect()
}

pub fn format_history(h: &History) -> String {
    h.iter().map(|(n, a)| format!("{n}\t{a}\n")).collect()
}

/// `addr` was opened: count it and move it to the front.
pub fn remember(h: &mut History, addr: &str) {
    let n = h.iter().position(|(_, a)| a == addr).map_or(0, |i| h.remove(i).0);
    h.insert(0, (n + 1, addr.to_string()));
    h.truncate(HISTORY_MAX);
}

/// The `n` shortcuts: the most opened, ties to the most recent.
pub fn shortcuts(h: &History, n: usize) -> Vec<String> {
    let mut v: Vec<&(u32, String)> = h.iter().collect();
    v.sort_by(|a, b| b.0.cmp(&a.0)); // stable: recency kept among equals
    v.into_iter().take(n).map(|(_, a)| a.clone()).collect()
}

/// WEB-2: what the reader wrote, as the renderer should get it (it decides address or search).
pub fn query(reply: &str) -> Option<String> {
    let q = crate::reader::search_words(reply)?;
    // Handwritten addresses come back with stray spaces around the dots now and then.
    // Only when a space comes before a dot ("e.g. this" stays as it is).
    let squeezed: String = q.split_whitespace().collect::<Vec<_>>().join(" ");
    let joined = squeezed.replace(" .", ".").replace(". ", ".");
    Some(if squeezed.contains(" .") && !joined.contains(' ') && looks_like_address(&joined) { joined } else { squeezed })
}

/// WEB-2: a web address (with or without http://), as opposed to search words.
pub fn looks_like_address(s: &str) -> bool {
    let s = s.trim_start_matches("https://").trim_start_matches("http://");
    let host = s.split('/').next().unwrap_or_default();
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() >= 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) && parts.last().unwrap().len() >= 2 && parts.last().unwrap().chars().all(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web2_paths_escape_what_was_written() {
        assert_eq!(path(&Job::Open { q: "what is a monad?".into(), w: 1392, h: 1700 }), "/open?q=what%20is%20a%20monad%3F&w=1392&h=1700");
        assert_eq!(path(&Job::Tap { sid: "ab12".into(), n: 2, x: 10, y: 20 }), "/tap?sid=ab12&n=2&x=10&y=20");
        assert_eq!(path(&Job::Type { sid: "ab12".into(), text: "café & co".into() }), "/type?sid=ab12&text=caf%C3%A9%20%26%20co");
    }

    #[test]
    fn web2_addresses_and_searches() {
        assert_eq!(query("rust-lang.org").as_deref(), Some("rust-lang.org"));
        assert_eq!(query("news . ycombinator . com").as_deref(), Some("news.ycombinator.com"));
        assert_eq!(query("\"rust borrow checker\"").as_deref(), Some("rust borrow checker"));
        assert_eq!(query("e.g. this").as_deref(), Some("e.g. this"));
        assert_eq!(query("?"), None);
        assert!(looks_like_address("rust-lang.org") && looks_like_address("https://en.wikipedia.org/wiki/B-tree"));
        assert!(!looks_like_address("rust borrow checker") && !looks_like_address("e.g. this"));
    }

    #[test]
    fn web12_history_counts_and_orders() {
        let mut h = parse_history("3\tnews.ycombinator.com\nbad line\n1\trust-lang.org\n");
        assert_eq!(h.len(), 2);
        remember(&mut h, "theguardian.com");
        remember(&mut h, "rust-lang.org");
        assert_eq!(h[0], (2, "rust-lang.org".to_string()));
        assert_eq!(shortcuts(&h, 2), ["news.ycombinator.com", "rust-lang.org"]);
        assert_eq!(shortcuts(&h, 5)[2], "theguardian.com");
        assert_eq!(parse_history(&format_history(&h)), h);
        for i in 0..60 {
            remember(&mut h, &format!("site{i}.org"));
        }
        assert_eq!(h.len(), 50);
    }

    #[test]
    fn web4_parse_a_screen() {
        let png = crate::capture::encode_png4(&[0, 15, 7, 15], 2, 2).unwrap();
        let mut body = br#"{"sid": "s1", "title": "T", "url": "https://x.org/", "page": 3, "more": true, "editing": false}"#.to_vec();
        body.push(b'\n');
        body.extend_from_slice(&png);
        let Outcome::Page(p) = parse(&body).unwrap() else { panic!() };
        assert_eq!((p.sid.as_str(), p.title.as_str(), p.n, p.more, p.editing), ("s1", "T", 3, true, false));
        assert_eq!((p.img.w, p.img.h), (2, 2));
        assert_eq!(p.img.grey, vec![0, 255, 119, 255]);
        assert!(matches!(parse(b"{\"gone\": true}\n").unwrap(), Outcome::Gone));
        assert!(parse(b"oops").is_err());
    }
}
