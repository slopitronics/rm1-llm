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

    /// The text for the model, and whether anything was found.
    fn search(&mut self, q: &str, cancel: &Cancel) -> Result<(String, bool), HttpError> {
        let mut path = format!("search?format=xml&pageLength=5&pattern={}", percent(q));
        if let Some(b) = &self.book {
            path.push_str(&format!("&books.name={}", percent(b)));
        }
        let hits = parse_search(&self.fetch(&path, cancel, 256 << 10)?);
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
                let book = match &self.book {
                    Some(b) => b.clone(),
                    None => {
                        let b = first_book(&self.fetch("catalog/v2/entries", cancel, 256 << 10)?)
                            .ok_or_else(|| HttpError::Protocol("no book on the server".into()))?;
                        self.book = Some(b.clone());
                        b
                    }
                };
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
            let path = between(item, "<link>", "</link>")?.trim().to_string();
            let raw = between(item, "<description>", "</description>").unwrap_or("");
            let mut snippet = squash(&decode(&strip_tags(raw)));
            if snippet.chars().count() > 300 {
                snippet = snippet.chars().take(300).collect::<String>() + "…";
            }
            Some(Hit { title, path, snippet })
        })
        .collect()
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

/// WIKI-5: an article page as plain text, at most `max` characters: the article body only
/// (from `mw-content-text`), paragraphs and headings, stopping at "See also"/"References".
pub fn article_text(html: &str, max: usize) -> String {
    let start = html.find("id=\"mw-content-text\"").or_else(|| html.find("<body")).unwrap_or(0);
    let start = html[start..].find('>').map_or(start, |e| start + e + 1); // past that tag
    let s = &html[start..];
    let mut out = String::new();
    let mut skip: Option<(String, usize)> = None;
    let mut in_annotation = false;
    let mut i = 0;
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
        if skip.is_none() || in_annotation {
            push_text(&mut out, text);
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
            if name == "annotation" && sk == "math" {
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
        if BLOCK.contains(&name.as_str()) {
            push_break(&mut out);
        }
    }
    let text: String = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    if text.chars().count() > max {
        text.chars().take(max).collect::<String>() + "…"
    } else {
        text
    }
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

    #[test]
    fn wiki5_decode() {
        assert_eq!(decode("a &amp; b &lt;c&gt; &#39;d&#x27; &bogus; & e"), "a & b <c> 'd' &bogus; & e");
    }
}
