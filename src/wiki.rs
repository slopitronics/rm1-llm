//! C4: Wikipedia lookups for the model, from a kiwix-serve on the LAN (specs/wikipedia.md).
//! The tablet runs the tool calls itself (plain HTTP GETs), so it still talks straight to vLLM.

use crate::config;
use crate::http::{self, Cancel, HttpError, Url};
use std::time::Duration;

/// WIKI-1: the tools offered to the model (OpenAI `tools` format).
pub fn tools() -> serde_json::Value {
    serde_json::json!([
        {"type": "function", "function": {
            "name": "search_wikipedia",
            "description": "Search an offline copy of English Wikipedia. Returns the titles and matching lines of the best articles.",
            "parameters": {"type": "object", "properties": {"query": {"type": "string", "description": "a few keywords"}}, "required": ["query"]}}},
        {"type": "function", "function": {
            "name": "open_article",
            "description": "Read the start of a Wikipedia article as plain text.",
            "parameters": {"type": "object", "properties": {"title": {"type": "string", "description": "the article title, as search_wikipedia gave it"}}, "required": ["title"]}}},
    ])
}

/// Biggest page read; the start of an article is all that's used (WIKI-5).
const MAX_HTML: usize = 2 << 20;

pub struct Wiki {
    base: Url,
    book: Option<String>,
    cfg: config::Wikipedia,
    /// Titles and paths from searches, so `open_article` finds exactly what was listed.
    seen: Vec<(String, String)>,
}

/// What one tool call did: the text that goes back to the model, and a label for the panel.
pub struct Lookup {
    pub result: String,
    pub label: String,
    /// The article read, for the sources line (WIKI-7).
    pub opened: Option<String>,
    /// The query, when a search found something (WIKI-7).
    pub searched: Option<String>,
}

impl Wiki {
    /// None when lookups are off (`url` empty) or the URL is bad.
    pub fn new(cfg: &config::Wikipedia) -> Option<Wiki> {
        if cfg.url.is_empty() {
            return None;
        }
        let base = Url::parse(&cfg.url).ok()?;
        let book = Some(cfg.book.clone()).filter(|b| !b.is_empty());
        Some(Wiki { base, book, cfg: cfg.clone(), seen: Vec::new() })
    }

    fn timeouts(&self) -> http::Timeouts {
        let d = Duration::from_secs_f32(self.cfg.timeout_s.max(0.5));
        http::Timeouts { connect: d.min(Duration::from_secs(3)), first_byte: d, stall: d }
    }

    fn fetch(&self, path: &str, cancel: &Cancel, max: usize) -> Result<String, HttpError> {
        let url = self.base.join(path);
        http::get(&url, self.timeouts(), cancel, max).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// WIKI-3: run one tool call. Failures go back to the model as text, so it can still answer.
    pub fn call(&mut self, name: &str, args: &str, cancel: &Cancel) -> Lookup {
        let args: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
        let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        match name {
            "search_wikipedia" => {
                let q = arg("query");
                let found = if q.is_empty() { Err("Give a query.".to_string()) } else { self.search(&q, cancel).map_err(failed) };
                let searched = found.as_ref().ok().and_then(|r| r.1.then(|| q.clone()));
                let result = found.map(|r| r.0).unwrap_or_else(|e| e);
                Lookup { result, label: q, opened: None, searched }
            }
            "open_article" => {
                let t = arg("title");
                let (result, opened) = if t.is_empty() {
                    ("Give a title.".into(), None)
                } else {
                    match self.open(&t, cancel) {
                        Ok(Some(text)) => (text, Some(t.clone())),
                        Ok(None) => (format!("No article titled \"{t}\". Use search_wikipedia to find the title."), None),
                        Err(e) => (failed(e), None),
                    }
                };
                Lookup { result, label: t, opened, searched: None }
            }
            _ => Lookup { result: format!("Unknown tool {name}."), label: name.into(), opened: None, searched: None },
        }
    }

    /// WIKI-3, C6: the best `n` articles for `q`.
    pub fn hits(&mut self, q: &str, n: usize, cancel: &Cancel) -> Result<Vec<Hit>, HttpError> {
        let mut path = format!("search?format=xml&pageLength={n}&pattern={}", percent(q));
        if let Some(b) = &self.book {
            path.push_str(&format!("&books.name={}", percent(b)));
        }
        Ok(parse_search(&self.fetch(&path, cancel, 256 << 10)?))
    }

    /// The book's name: configured, or the server's first.
    fn book(&mut self, cancel: &Cancel) -> Result<String, HttpError> {
        if let Some(b) = &self.book {
            return Ok(b.clone());
        }
        let b = first_book(&self.fetch("catalog/v2/entries", cancel, 256 << 10)?).ok_or_else(|| HttpError::Protocol("no book on the server".into()))?;
        self.book = Some(b.clone());
        Ok(b)
    }

    /// C6: what to offer the reader for `q`: articles whose title matches (kiwix's suggestions,
    /// best first), then full-text results; at most `n`, no title twice. Full-text search alone
    /// ranks lists and categories above the article itself ("Albert Einstein").
    pub fn find(&mut self, q: &str, n: usize, cancel: &Cancel) -> Result<Vec<Hit>, HttpError> {
        let book = self.book(cancel)?;
        let json = self.fetch(&format!("suggest?content={}&term={}&count=4", percent(&book), percent(q)), cancel, 64 << 10)?;
        let mut out: Vec<Hit> = parse_suggest(&json, &book);
        for h in self.hits(q, n, cancel)? {
            if !out.iter().any(|o| o.title == h.title) {
                out.push(h);
            }
        }
        // Snippets for title matches, where full text found the same article.
        out.truncate(n);
        Ok(out)
    }

    /// C6: an article to read on the tablet: its text in blocks, with up to `max_images`
    /// pictures (fetched and decoded; one that fails is left out).
    pub fn read(&mut self, path: &str, title: &str, max_chars: usize, max_images: usize, cancel: &Cancel) -> Result<Article, HttpError> {
        let html = self.fetch(path.trim_start_matches('/'), cancel, MAX_HTML)?;
        let (text, refs) = article_parse(&html, max_chars);
        // Image sources are relative to the article's folder (`./_assets_/…`).
        let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
        let mut pictures: Vec<Option<Picture>> = Vec::new();
        for (i, r) in refs.iter().enumerate() {
            let src = r.src.strip_prefix("./").unwrap_or(&r.src);
            let pic = if i >= max_images || src.starts_with("http") || src.starts_with("..") {
                None
            } else {
                let p = if src.starts_with('/') { src.to_string() } else { format!("{dir}{src}") };
                let url = self.base.join(percent_path(&p).trim_start_matches('/'));
                http::get(&url, self.timeouts(), cancel, 1 << 20)
                    .ok()
                    .and_then(|b| decode_image(&b))
                    .map(|(w, h, grey)| Picture { w, h, grey, caption: r.caption.clone() })
            };
            pictures.push(pic);
            if cancel.is_cancelled() {
                return Err(HttpError::Cancelled);
            }
        }
        let mut blocks = Vec::new();
        for line in text.lines() {
            if let Some(n) = line.strip_prefix(IMAGE) {
                if let Some(p) = n.parse::<usize>().ok().and_then(|n| pictures.get_mut(n)).and_then(Option::take) {
                    blocks.push(Block::Picture(p));
                }
            } else if let Some(h) = line.strip_prefix(HEADING) {
                blocks.push(Block::Heading(h.to_string()));
            } else {
                blocks.push(Block::Para(line.to_string()));
            }
        }
        Ok(Article { title: title.to_string(), blocks })
    }

    /// The text for the model, and whether anything was found.
    fn search(&mut self, q: &str, cancel: &Cancel) -> Result<(String, bool), HttpError> {
        let hits = self.hits(q, 5, cancel)?;
        if hits.is_empty() {
            return Ok((format!("No results for \"{q}\"."), false));
        }
        let mut out = String::new();
        for (i, h) in hits.iter().enumerate() {
            out.push_str(&format!("{}. {}: {}\n", i + 1, h.title, h.snippet));
            self.seen.push((h.title.clone(), h.path.clone()));
        }
        Ok((out.trim_end().to_string(), true))
    }

    /// Ok(None): no such article.
    fn open(&mut self, title: &str, cancel: &Cancel) -> Result<Option<String>, HttpError> {
        let known = self.seen.iter().find(|(t, _)| t.eq_ignore_ascii_case(title)).map(|(_, p)| p.clone());
        let path = match known {
            Some(p) => p,
            None => {
                let book = self.book(cancel)?;
                format!("/content/{}/{}", percent(&book), percent(&title.replace(' ', "_")))
            }
        };
        match self.fetch(path.trim_start_matches('/'), cancel, MAX_HTML) {
            Ok(html) => Ok(Some(format!("{title}\n\n{}", article_text(&html, self.cfg.article_chars)))),
            Err(HttpError::Status(404, _)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

fn failed(e: HttpError) -> String {
    match e {
        HttpError::Connect(_) => "Lookup failed: the Wikipedia server can't be reached. Answer without it.".into(),
        HttpError::FirstByteTimeout | HttpError::StallTimeout => "Lookup failed: the Wikipedia server didn't answer in time. Answer without it.".into(),
        e => format!("Lookup failed ({e}). Answer without it."),
    }
}

/// Percent-encode everything but unreserved characters (UTF-8 bytes as %XX).
fn percent(s: &str) -> String {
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

/// C6: an article for reading.
#[derive(Debug)]
pub struct Article {
    pub title: String,
    pub blocks: Vec<Block>,
}

#[derive(Debug)]
pub enum Block {
    Heading(String),
    Para(String),
    Picture(Picture),
}

/// A picture, grey 0..=255 (on white where it was transparent).
#[derive(Debug)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub grey: Vec<u8>,
    pub caption: String,
}

/// C6: an image file as grey: WebP (what kiwix-serve sends, whatever the name says) or PNG.
pub fn decode_image(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let luma = |r: u8, g: u8, b: u8| ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8;
    let over_white = |v: u8, a: u8| ((v as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
    if bytes.starts_with(b"RIFF") {
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let (w, h) = d.dimensions();
        let alpha = d.has_alpha();
        let mut buf = vec![0; d.output_buffer_size()?];
        d.read_image(&mut buf).ok()?;
        let grey = if alpha {
            buf.chunks_exact(4).map(|p| over_white(luma(p[0], p[1], p[2]), p[3])).collect()
        } else {
            buf.chunks_exact(3).map(|p| luma(p[0], p[1], p[2])).collect()
        };
        return Some((w, h, grey));
    }
    let mut dec = png::Decoder::new(bytes);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let buf = &buf[..info.buffer_size()];
    let grey = match info.color_type {
        png::ColorType::Grayscale => buf.to_vec(),
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).map(|p| over_white(p[0], p[1])).collect(),
        png::ColorType::Rgb => buf.chunks_exact(3).map(|p| luma(p[0], p[1], p[2])).collect(),
        png::ColorType::Rgba => buf.chunks_exact(4).map(|p| over_white(luma(p[0], p[1], p[2]), p[3])).collect(),
        png::ColorType::Indexed => return None, // EXPAND turns these into RGB(A)
    };
    Some((info.width, info.height, grey))
}

/// A path for a URL: bytes that can't appear in one are %-encoded; `/` and existing `%XX` stay.
fn percent_path(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/%!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, PartialEq)]
pub struct Hit {
    pub title: String,
    pub path: String,
    pub snippet: String,
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let i = s.find(open)? + open.len();
    Some(&s[i..i + s[i..].find(close)?])
}

/// WIKI-3: kiwix-serve's `/search?format=xml` (an RSS feed). Snippets carry `<b>` tags raw.
pub fn parse_search(xml: &str) -> Vec<Hit> {
    xml.split("<item>")
        .skip(1)
        .filter_map(|item| {
            let title = decode(between(item, "<title>", "</title>")?.trim());
            // Escaped twice in the feed ("Peterson&amp;apos;s"), so decoded twice.
            let path = decode(&decode(between(item, "<link>", "</link>")?.trim()));
            let raw = between(item, "<description>", "</description>").unwrap_or("");
            let mut snippet = squash(&decode(&strip_tags(raw)));
            if snippet.chars().count() > 300 {
                snippet = snippet.chars().take(300).collect::<String>() + "…";
            }
            Some(Hit { title, path, snippet })
        })
        .collect()
}

/// C6: kiwix-serve's `/suggest` (JSON): title matches ("kind": "path"); "pattern" entries
/// (a full-text search offer) are left out.
pub fn parse_suggest(json: &str, book: &str) -> Vec<Hit> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["kind"] == "path")
        .filter_map(|e| {
            let title = decode(e["value"].as_str()?.trim());
            let path = format!("/content/{book}/{}", decode(e["path"].as_str()?));
            Some(Hit { title, path, snippet: String::new() })
        })
        .collect()
}

/// Reference marks such as "[3]" or "[a]" in a caption.
fn strip_refs(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let close = rest[i..].find(']').map(|j| i + j);
        match close {
            Some(j) if j - i <= 9 && rest[i + 1..j].chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') => {
                out.push_str(&rest[..i]);
                rest = &rest[j + 1..];
            }
            _ => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The first book in kiwix-serve's catalog (`/catalog/v2/entries`): its HTML link is `/content/<book>`.
pub fn first_book(xml: &str) -> Option<String> {
    let rest = &xml[xml.find("href=\"/content/")? + 15..];
    Some(rest[..rest.find('"')?].to_string()).filter(|b| !b.is_empty() && !b.contains('/'))
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// HTML entities: the named ones Wikipedia pages use, and numeric ones.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[..rest.len().min(12)].find(';');
        let ent = end.map(|e| &rest[1..e]);
        let ch = ent.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        });
        match (ch, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Elements whose text is never read: styles and scripts, tables (infoboxes, navigation boxes),
/// reference marks like [2], figures, and MathML (its TeX `annotation` is kept, see below).
const SKIP: &[&str] = &["style", "script", "table", "sup", "figure", "noscript", "math"];
/// Elements that end a line.
const BLOCK: &[&str] = &["p", "li", "h1", "h2", "h3", "h4", "h5", "h6", "div", "br", "section", "dd", "dt", "ul", "ol"];
/// Sections after the text proper.
const STOP: &[&str] = &["References", "Notes", "See_also", "External_links", "Further_reading", "Bibliography", "Sources"];

/// An image in an article (C6): where it is (`src` as in the page), its shown size, its caption.
#[derive(Debug, Clone, PartialEq)]
pub struct ImgRef {
    pub src: String,
    pub w: u32,
    pub h: u32,
    pub caption: String,
}

/// Marks in `article_parse`'s text: a heading line starts with `HEADING`; a line `IMAGE` + n is
/// image n.
pub const HEADING: char = '\u{1}';
pub const IMAGE: char = '\u{2}';

/// WIKI-5: an article page as plain text, at most `max` characters: the article body only
/// (from `mw-content-text`), paragraphs and headings, stopping at "See also"/"References".
pub fn article_text(html: &str, max: usize) -> String {
    let (text, _) = article_parse(html, max);
    text.lines()
        .filter(|l| !l.starts_with(IMAGE))
        .map(|l| l.trim_start_matches(HEADING))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The value of attribute `name` in a tag's text.
fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let i = tag.find(&key)? + key.len();
    Some(decode(&tag[i..i + tag[i..].find('"')?]))
}

/// C6: an `<img>` worth showing: not a maths formula, not an icon (shown under 100 px wide).
fn img_ref(tag: &str) -> Option<ImgRef> {
    if attr(tag, "class").is_some_and(|c| c.contains("mwe-math")) {
        return None;
    }
    let (w, h) = (attr(tag, "width")?.parse().ok()?, attr(tag, "height")?.parse().ok()?);
    let src = attr(tag, "src")?;
    (w >= 100 && h >= 50).then(|| ImgRef { src, w, h, caption: String::new() })
}

/// `article_text` with headings and images marked (`HEADING`, `IMAGE`), and the images: the
/// pictures of figures (with their captions) and infoboxes (C6).
pub fn article_parse(html: &str, max: usize) -> (String, Vec<ImgRef>) {
    let start = html.find("id=\"mw-content-text\"").or_else(|| html.find("<body")).unwrap_or(0);
    let start = html[start..].find('>').map_or(start, |e| start + e + 1); // past that tag
    let s = &html[start..];
    let mut out = String::new();
    let mut skip: Option<(String, usize)> = None;
    let mut in_annotation = false;
    let mut images: Vec<ImgRef> = Vec::new();
    // A figure's picture waits for its caption.
    let mut figure: Option<ImgRef> = None;
    let mut in_caption = false;
    // Inside <pre> (pseudocode, code): line breaks are kept.
    let mut in_pre = false;
    let mut i = 0;
    let emit = |out: &mut String, images: &mut Vec<ImgRef>, img: ImgRef| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!("{IMAGE}{}\n", images.len()));
        images.push(img);
    };
    let push_break = |out: &mut String| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    while i < s.len() && out.chars().count() < max {
        let Some(lt) = s[i..].find('<') else {
            if skip.is_none() {
                push_text(&mut out, &s[i..]);
            }
            break;
        };
        let text = &s[i..i + lt];
        if skip.is_none() && in_pre {
            for (k, line) in text.split('\n').enumerate() {
                if k > 0 {
                    out.push('\n');
                }
                push_text(&mut out, line);
            }
        } else if skip.is_none() || in_annotation {
            push_text(&mut out, text);
        } else if in_caption && let Some(f) = figure.as_mut() {
            push_text(&mut f.caption, text);
        }
        let tag_start = i + lt;
        let Some(gt) = s[tag_start..].find('>') else { break };
        let tag = &s[tag_start + 1..tag_start + gt];
        i = tag_start + gt + 1;
        if tag.starts_with('!') {
            if tag.starts_with("!--") {
                // comment: skip to its end
                i = s[tag_start..].find("-->").map_or(s.len(), |e| tag_start + e + 3);
            }
            continue;
        }
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if let Some((sk, depth)) = skip.as_mut() {
            if name == "img" && (sk == "figure" || sk == "table") {
                if let Some(img) = img_ref(tag) {
                    if sk == "figure" {
                        figure.get_or_insert(img);
                    } else {
                        emit(&mut out, &mut images, img);
                    }
                }
            } else if name == "figcaption" && sk == "figure" {
                in_caption = !closing;
            } else if name == "annotation" && sk == "math" {
                in_annotation = !closing && !tag.contains("text/html");
                if !closing {
                    push_text(&mut out, " ");
                }
            } else if name == *sk {
                if closing {
                    *depth -= 1;
                    if *depth == 0 {
                        skip = None;
                        in_annotation = false;
                        in_caption = false;
                        if let Some(mut f) = figure.take() {
                            f.caption = strip_refs(f.caption.trim());
                            emit(&mut out, &mut images, f);
                        }
                    }
                } else if !tag.ends_with('/') {
                    *depth += 1;
                }
            }
            continue;
        }
        if !closing && SKIP.contains(&name.as_str()) && !tag.ends_with('/') {
            skip = Some((name, 1));
            continue;
        }
        if name == "h2" && !closing && STOP.iter().any(|id| tag.contains(&format!("id=\"{id}\""))) {
            break;
        }
        if name == "pre" {
            in_pre = !closing;
            push_break(&mut out);
            continue;
        }
        if name == "img" && !closing {
            if let Some(img) = img_ref(tag) {
                emit(&mut out, &mut images, img);
            }
            continue;
        }
        if BLOCK.contains(&name.as_str()) {
            push_break(&mut out);
            if !closing && matches!(name.as_str(), "h2" | "h3" | "h4") {
                out.push(HEADING);
            }
        }
    }
    let text: String = out
        .lines()
        .map(|l| match l.strip_prefix(HEADING) {
            Some(h) if !h.trim().is_empty() => format!("{HEADING}{}", h.trim()),
            Some(_) => String::new(),
            None => l.trim().to_string(),
        })
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    // `max` counts the text, not the marks.
    let mut n = 0;
    let mut cut = text.len();
    for (i, c) in text.char_indices() {
        if c != HEADING && c != IMAGE {
            n += 1;
        }
        if n > max {
            cut = i;
            break;
        }
    }
    let text = if cut < text.len() { text[..cut].to_string() + "…" } else { text };
    let shown = text.lines().filter_map(|l| l.strip_prefix(IMAGE)?.parse::<usize>().ok()).max().map_or(0, |m| m + 1);
    images.truncate(shown);
    (text, images)
}

fn push_text(out: &mut String, raw: &str) {
    let t = decode(raw);
    let mut last_space = out.ends_with(' ') || out.ends_with('\n') || out.is_empty();
    for c in t.chars() {
        if c.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(c);
            last_space = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of kiwix-serve 3.8.2's answer (tried on a sample ZIM, 2026-12-06), shortened.
    const SEARCH: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
    <title>Search: peterson algorithm</title>
    <link>/search?pattern=peterson%20algorithm&amp;format=xml</link>
    <item>
      <title>Peterson&apos;s algorithm</title>
      <link>/content/wikipedia_en_all_maxi_2026-08/Peterson%27s_algorithm</link>
        <description>...<b>Peterson</b>'s <b>algorithm</b> (or Peterson's solution) is a concurrent programming
        <b>algorithm</b> for mutual exclusion &amp; was formulated by Gary L. Peterson in 1981......</description>
        <book><title>Wikipedia</title></book>
        <wordCount>2,067</wordCount>
    </item>
    <item>
      <title>Dekker's algorithm</title>
      <link>/content/wikipedia_en_all_maxi_2026-08/Dekker's_algorithm</link>
        <description>...the first known correct solution...</description>
    </item>
</channel></rss>"#;

    #[test]
    fn wiki3_parse_search() {
        let h = parse_search(SEARCH);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].title, "Peterson's algorithm");
        assert_eq!(h[0].path, "/content/wikipedia_en_all_maxi_2026-08/Peterson%27s_algorithm");
        assert_eq!(h[0].snippet, "...Peterson's algorithm (or Peterson's solution) is a concurrent programming algorithm for mutual exclusion & was formulated by Gary L. Peterson in 1981......");
        assert_eq!(parse_search("<rss><channel></channel></rss>"), vec![]);
    }

    #[test]
    fn wiki4_first_book_and_percent() {
        let cat = r#"<entry><name>wikipedia_en_all</name><link type="text/html" href="/content/wikipedia_en_all_maxi_2026-08" /></entry>"#;
        assert_eq!(first_book(cat).as_deref(), Some("wikipedia_en_all_maxi_2026-08"));
        assert_eq!(first_book("<feed></feed>"), None);
        assert_eq!(percent("Peterson's_algorithm"), "Peterson%27s_algorithm");
        assert_eq!(percent("Gödel & co"), "G%C3%B6del%20%26%20co");
    }

    #[test]
    fn wiki5_article_text() {
        let html = r##"<html><head><title>x</title><style>.a{}</style></head><body><nav>Menu</nav>
<div id="mw-content-text"><section><style>.mw-parser-output .hatnote{}</style>
<table class="infobox"><tr><td>Born <table><tr><td>nested</td></tr></table> 1929</td></tr></table>
<p><b>Ray Charles</b> (September 23, 1930&#160;&ndash; June 10, 2004) was an American
singer.<sup class="reference"><a href="#c1">[1]</a></sup> He &amp; others.</p>
<!-- a comment <p>hidden</p> -->
<p>Energy: <span class="mwe-math-element"><math><semantics><mrow><mi>E</mi></mrow><annotation encoding="application/x-tex">{\displaystyle E=mc^{2}}</annotation></semantics></math></span> holds.</p>
<h2 id="Early_life">Early life</h2><ul><li>One</li><li>Two</li></ul>
<h2 id="References">References</h2><p>Ref text</p></section></div></body></html>"##;
        let t = article_text(html, 4000);
        assert_eq!(t, "Ray Charles (September 23, 1930 – June 10, 2004) was an American singer. He & others.\n\
                       Energy: {\\displaystyle E=mc^{2}} holds.\nEarly life\nOne\nTwo");
        let short = article_text(html, 20);
        assert_eq!(short, "Ray Charles (Septemb…");
    }

    /// C6: headings and images (figures with captions, infobox pictures) marked where they are;
    /// icons and maths formulas left out.
    #[test]
    fn wiki_c6_article_parse_marks_headings_and_images() {
        let html = r##"<div id="mw-content-text">
<table class="infobox"><tr><td><a><img src="./_assets_/x/Lamport.jpg" width="250" height="318" class="mw-file-element"></a></td></tr>
<tr><td><img src="./_assets_/x/flag.svg.png" width="23" height="15"></td></tr></table>
<p>Leslie Lamport is a computer scientist.</p>
<h2 id="Career">Career</h2>
<figure typeof="mw:File/Thumb"><a><img src="./_assets_/x/Bakery.png" width="250" height="183"></a><figcaption>The <b>bakery</b> algorithm &amp; tickets</figcaption></figure>
<p>He worked at SRI <img class="mwe-math-fallback-image-inline" src="m.svg" width="120" height="60"> and DEC.</p>
<h3 id="x">Awards</h3><p>Turing Award.</p><pre>a ← 1
while a:
  b</pre>
<h2 id="References">References</h2><figure><img src="r.png" width="300" height="200"></figure></div>"##;
        let (text, imgs) = article_parse(html, 10_000);
        assert_eq!(text, "\u{2}0\nLeslie Lamport is a computer scientist.\n\u{1}Career\n\u{2}1\nHe worked at SRI and DEC.\n\u{1}Awards\nTuring Award.\na ← 1\nwhile a:\nb");
        assert_eq!(imgs.len(), 2);
        assert_eq!((imgs[0].src.as_str(), imgs[0].w, imgs[0].h, imgs[0].caption.as_str()), ("./_assets_/x/Lamport.jpg", 250, 318, ""));
        assert_eq!((imgs[1].src.as_str(), imgs[1].caption.as_str()), ("./_assets_/x/Bakery.png", "The bakery algorithm & tickets"));
        // The model's text has no marks or image lines.
        assert_eq!(article_text(html, 10_000), "Leslie Lamport is a computer scientist.\nCareer\nHe worked at SRI and DEC.\nAwards\nTuring Award.\na ← 1\nwhile a:\nb");
        // Cut short: only the images before the cut.
        let (text, imgs) = article_parse(html, 45);
        assert!(text.ends_with('…') && imgs.len() == 1, "{text:?}");
    }

    #[test]
    fn wiki_c6_suggestions_and_refs() {
        let json = r#"[{"value":"Albert Einstein","label":"x","kind":"path","path":"Albert_Einstein"},
            {"value":"Peterson&apos;s algorithm","kind":"path","path":"Peterson&apos;s_algorithm"},
            {"value":"traitor ","label":"containing...","kind":"pattern"}]"#;
        let h = parse_suggest(json, "wp");
        assert_eq!(h.iter().map(|h| (h.title.as_str(), h.path.as_str())).collect::<Vec<_>>(),
                   [("Albert Einstein", "/content/wp/Albert_Einstein"), ("Peterson's algorithm", "/content/wp/Peterson's_algorithm")]);
        assert!(parse_suggest("not json", "wp").is_empty());
        assert_eq!(strip_refs("Plimpton 322 tablet.[3] A [see below] x[a][note 1]"), "Plimpton 322 tablet. A [see below] x");
        let rss = "<item><title>a</title><link>/content/b/Peterson&amp;apos;s_x</link></item>";
        assert_eq!(parse_search(rss)[0].path, "/content/b/Peterson's_x");
    }

    #[test]
    fn wiki5_decode() {
        assert_eq!(decode("a &amp; b &lt;c&gt; &#39;d&#x27; &bogus; & e"), "a & b <c> 'd' &bogus; & e");
    }
}
