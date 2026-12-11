//! Chat-completions request + streaming on a background thread (specs/llm-client.md).

use crate::capture::{self, Geometry};
use crate::config::Config;
use crate::http::{self, Cancel, HttpError, Url};
use crate::sse::{SseParser, StreamEvent};
use crate::wiki::{self, Wiki};
use base64::Engine;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum LlmEvent {
    Thinking,
    Text(String),
    Truncated,
    /// C4: the model is looking something up (a search query or an article title).
    LookingUp(String),
    /// NET-2: waiting for the network before sending ("Turning on Wi-Fi…").
    Network(String),
    /// Stream finished normally. Always the last event, unless `Error` or cancelled.
    Done,
    /// Something failed; message is one line for the panel. Always the last event.
    Error(String),
}

/// An image to send: already a PNG, a raw framebuffer copy, or 8-bit grey (0 = black). Raw and grey
/// are encoded on the worker thread (keeps the UI thread free; encoding takes a moment on the
/// tablet). Raw is shared: every request in a conversation sends the same page (CV-11a).
#[derive(Clone)]
pub enum Image {
    Png(Vec<u8>),
    Raw(Arc<Vec<u8>>, Geometry),
    Gray(Vec<u8>, u32, u32),
}

impl Image {
    pub fn png(&self) -> Result<Vec<u8>, String> {
        match self {
            Image::Png(p) => Ok(p.clone()),
            Image::Raw(raw, g) => capture::raw_to_png(raw, g),
            Image::Gray(px, w, h) => {
                let g4: Vec<u8> = px.iter().map(|v| v >> 4).collect();
                capture::encode_png4(&g4, *w, *h)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone)]
pub enum Part {
    Text(String),
    Image(Image),
}

#[derive(Clone)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

/// CV-11: one request of a conversation. `follow_up` adds the follow-up system prompt.
#[derive(Clone)]
pub struct Request {
    pub messages: Vec<Message>,
    pub follow_up: bool,
    /// C6 (WIKI-10), C5 (WEB-1): not a question: read handwriting, for this purpose
    /// (`Config::for_reading_words`).
    pub read_words: Option<ReadFor>,
    /// C11 (CL-1): send to the Claude shim (`[claude]`) instead of the Spark.
    pub claude: bool,
    /// CL-2: the page this question is about (`<document id>/<page>`), sent as `user`.
    pub user: Option<String>,
}

/// What handwriting is read for: each has its own short prompt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReadFor {
    /// Wikipedia search words (WIKI-10).
    Wiki,
    /// A web address or web search words (WEB-1).
    Web,
    /// Text to type into a box on a web page (WEB-7).
    Typing,
    /// Text to type into the classic Mac (MAC-19).
    Mac,
}

impl Request {
    /// The first question: the configured user prompt and the page.
    pub fn first(user_prompt: &str, page: Image) -> Request {
        Request {
            messages: vec![Message { role: Role::User, parts: vec![Part::Text(user_prompt.into()), Part::Image(page)] }],
            follow_up: false,
            read_words: None,
            claude: false,
            user: None,
        }
    }

    /// C6 (WIKI-10), C5 (WEB-1, WEB-7): read the handwriting in `img`.
    pub fn read_words(img: Image, purpose: ReadFor) -> Request {
        Request { messages: vec![Message { role: Role::User, parts: vec![Part::Image(img)] }], follow_up: false, read_words: Some(purpose), claude: false, user: None }
    }

    pub fn images(&self) -> impl Iterator<Item = &Image> {
        self.messages.iter().flat_map(|m| m.parts.iter()).filter_map(|p| match p {
            Part::Image(i) => Some(i),
            Part::Text(_) => None,
        })
    }

    /// Every image as a PNG (for sending, and so the caller can keep copies, CAP-8).
    pub fn encoded(mut self) -> Result<Request, String> {
        for m in &mut self.messages {
            for p in &mut m.parts {
                if let Part::Image(i) = p {
                    if !matches!(i, Image::Png(_)) {
                        *i = Image::Png(i.png()?);
                    }
                }
            }
        }
        Ok(self)
    }
}

/// LLM-1/1a, CV-11: the JSON request body.
pub fn build_body(cfg: &Config, req: &Request) -> Result<Vec<u8>, String> {
    let words;
    let cfg = if let Some(p) = req.read_words {
        words = cfg.for_reading_words(p);
        &words
    } else if req.claude {
        words = cfg.for_claude(); // CL-1
        &words
    } else if !req.follow_up {
        words = cfg.for_first_question(); // DRAW-12
        &words
    } else {
        cfg
    };
    let tools = Wiki::new(&cfg.wikipedia).is_some();
    Ok(body(cfg, &build_messages(cfg, req, tools)?, tools, req.user.as_deref()))
}

/// The messages of a request, system prompt first. `tools`: lookups are on (WIKI-2).
fn build_messages(cfg: &Config, req: &Request, tools: bool) -> Result<Vec<serde_json::Value>, String> {
    let mut system = cfg.system_prompt.clone();
    if req.follow_up && !cfg.follow_up_prompt.is_empty() {
        system.push_str("\n\n");
        system.push_str(&cfg.follow_up_prompt);
    }
    if cfg.drawing.enabled && !cfg.drawing.prompt.is_empty() {
        system.push_str("\n\n");
        system.push_str(&cfg.drawing.prompt);
    }
    if tools && !cfg.wikipedia.prompt.is_empty() {
        system.push_str("\n\n");
        system.push_str(&cfg.wikipedia.prompt);
    }
    let mut messages = vec![serde_json::json!({"role": "system", "content": system})];
    for m in &req.messages {
        match m.role {
            // Earlier answers go back as plain text; their thinking was never kept.
            Role::Assistant => {
                let text: String = m.parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect();
                messages.push(serde_json::json!({"role": "assistant", "content": text}));
            }
            Role::User => {
                let mut content = Vec::new();
                for p in &m.parts {
                    content.push(match p {
                        Part::Text(t) => serde_json::json!({"type": "text", "text": t}),
                        Part::Image(i) => {
                            let b64 = base64::engine::general_purpose::STANDARD.encode(i.png()?);
                            serde_json::json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}})
                        }
                    });
                }
                messages.push(serde_json::json!({"role": "user", "content": content}));
            }
        }
    }
    Ok(messages)
}

fn body(cfg: &Config, messages: &[serde_json::Value], tools: bool, user: Option<&str>) -> Vec<u8> {
    let mut body = serde_json::json!({"model": cfg.model, "stream": true, "messages": messages});
    let obj = body.as_object_mut().unwrap();
    if let Some(u) = user {
        obj.insert("user".into(), u.into()); // CL-2
    }
    if let Some(m) = cfg.max_tokens {
        // C7: room for thinking, a drawing and the text.
        let m = if cfg.drawing.enabled { m.max(cfg.drawing.max_tokens) } else { m };
        obj.insert("max_tokens".into(), m.into());
    }
    if let Some(t) = cfg.temperature {
        obj.insert("temperature".into(), serde_json::json!(t));
    }
    if tools {
        obj.insert("tools".into(), wiki::tools());
        obj.insert("tool_choice".into(), "auto".into());
    }
    for (k, v) in &cfg.request.extra {
        obj.insert(k.clone(), serde_json::to_value(v).unwrap_or(serde_json::Value::Null));
    }
    serde_json::to_vec(&body).unwrap()
}

fn timeouts(cfg: &Config, tools: bool) -> http::Timeouts {
    let d = |s: f32| Duration::from_secs_f32(s.max(0.1));
    let stall = if tools { cfg.timeouts.stall_s.max(cfg.wikipedia.stall_s) } else { cfg.timeouts.stall_s };
    http::Timeouts { connect: d(cfg.timeouts.connect_s), first_byte: d(cfg.timeouts.first_token_s), stall: d(stall) }
}

/// LLM-13b: a tool call that vLLM's parser didn't recognise arrives as text in the Qwen3-coder
/// format (`<tool_call><function=NAME><parameter=KEY>VALUE</parameter></function></tool_call>`).
/// Where it starts in the text, if anywhere.
fn markup_start(text: &str) -> Option<usize> {
    ["<tool_call>", "<function="].iter().filter_map(|m| text.find(m)).min()
}

/// The calls in such text (name, JSON arguments).
fn parse_markup(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for f in text.split("<function=").skip(1) {
        let Some((name, rest)) = f.split_once('>') else { continue };
        let body = rest.split("</function>").next().unwrap_or(rest);
        let mut args = serde_json::Map::new();
        for p in body.split("<parameter=").skip(1) {
            if let Some((k, v)) = p.split_once('>') {
                let v = v.split("</parameter>").next().unwrap_or(v);
                args.insert(k.trim().to_string(), v.trim().into());
            }
        }
        out.push((name.trim().to_string(), serde_json::Value::Object(args).to_string()));
    }
    out
}

/// A tool call being streamed in (C4).
#[derive(Default)]
struct Call {
    id: String,
    name: String,
    args: String,
}

/// How a streamed reply ended: an answer, or tool calls (with any text sent before them).
enum Round {
    Answered,
    Tools(Vec<Call>, String),
}

/// Run one request to completion on the current thread, calling `sink` for every event.
/// Sends nothing more once `cancel` is set. With lookups on (C4, specs/wikipedia.md), tool calls
/// are run here and the request is sent again with their results, until the model answers.
pub fn run(cfg: &Config, req: &Request, cancel: &Cancel, sink: &mut dyn FnMut(LlmEvent)) {
    let words;
    let cfg = if let Some(p) = req.read_words {
        words = cfg.for_reading_words(p);
        &words
    } else if req.claude {
        words = cfg.for_claude(); // CL-1
        &words
    } else if !req.follow_up {
        words = cfg.for_first_question(); // DRAW-12
        &words
    } else {
        cfg
    };
    let mut wiki = Wiki::new(&cfg.wikipedia);
    let mut messages = match build_messages(cfg, req, wiki.is_some()) {
        Ok(m) => m,
        Err(e) => return sink(LlmEvent::Error(format!("Capture failed: {e}"))),
    };
    if cancel.is_cancelled() {
        return;
    }
    if cfg.endpoint.is_empty() {
        return sink(LlmEvent::Error("No config: set endpoint in config.toml".into()));
    }
    let url = match Url::parse(&cfg.endpoint) {
        Ok(u) => u.join("chat/completions"),
        Err(e) => return sink(LlmEvent::Error(e)),
    };
    let mut lookups = 0;
    let mut sources: Vec<String> = Vec::new();
    let mut searches: Vec<String> = Vec::new();
    // WIKI-4: calls past the budget are told to answer; a model that still won't stops here.
    for _ in 0..cfg.wikipedia.max_lookups + 2 {
        let body = body(cfg, &messages, wiki.is_some(), req.user.as_deref());
        let (calls, text) = match stream(cfg, &url, &body, wiki.is_some(), cancel, sink) {
            Some(Round::Tools(calls, text)) => (calls, text),
            Some(Round::Answered) => {
                // WIKI-7: where facts came from, kept with the answer: the articles read, else the
                // searches that found something. Nothing when Wikipedia wasn't used.
                if !sources.is_empty() {
                    sink(LlmEvent::Text(format!("\n\nWikipedia: {}", sources.join(" · "))));
                } else if !searches.is_empty() {
                    let q: Vec<String> = searches.iter().map(|q| format!("\u{201c}{q}\u{201d}")).collect();
                    sink(LlmEvent::Text(format!("\n\nWikipedia search: {}", q.join(" · "))));
                }
                return sink(LlmEvent::Done);
            }
            None => return, // error sent, or cancelled
        };
        let Some(w) = wiki.as_mut() else {
            return sink(LlmEvent::Error("Model asked for a tool that isn't offered".into()));
        };
        messages.push(serde_json::json!({
            "role": "assistant",
            "content": if text.is_empty() { serde_json::Value::Null } else { text.into() },
            "tool_calls": calls.iter().map(|c| serde_json::json!({
                "id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.args}})).collect::<Vec<_>>(),
        }));
        for c in &calls {
            let result = if lookups >= cfg.wikipedia.max_lookups {
                "No more lookups: answer now with what you have.".to_string()
            } else {
                lookups += 1;
                let l = w.call(&c.name, &c.args, cancel);
                sink(LlmEvent::LookingUp(l.label));
                if let Some(t) = l.opened.filter(|t| !sources.contains(t)) {
                    sources.push(t);
                }
                if let Some(q) = l.searched.filter(|q| !searches.contains(q)) {
                    searches.push(q);
                }
                l.result
            };
            if cancel.is_cancelled() {
                return;
            }
            messages.push(serde_json::json!({"role": "tool", "tool_call_id": c.id, "content": result}));
        }
    }
    sink(LlmEvent::Error("Model kept looking things up without answering".into()));
}

/// Send one request and stream its reply into `sink`. None: an error was sent, or cancelled.
fn stream(cfg: &Config, url: &Url, body: &[u8], tools: bool, cancel: &Cancel, sink: &mut dyn FnMut(LlmEvent)) -> Option<Round> {
    let auth = cfg.api_key.as_ref().map(|k| format!("Bearer {k}"));
    let headers: Vec<(&str, &str)> = auth.iter().map(|a| ("Authorization", a.as_str())).collect();
    let mut parser = SseParser::new();
    let mut text = String::new();
    let mut calls: Vec<(u64, Call)> = Vec::new();
    let mut failed: Option<String> = None;
    // LLM-13b: text from tool-call markup on is held back, never shown.
    let mut held = String::new();
    let (t0, mut last, mut longest, mut chunks) = (Instant::now(), Instant::now(), Duration::ZERO, 0usize);
    let result = http::post_streaming(url, &headers, body, timeouts(cfg, tools), cancel, |bytes| {
        let now = Instant::now();
        longest = longest.max(now - last);
        last = now;
        chunks += 1;
        for ev in parser.feed(bytes) {
            if cancel.is_cancelled() {
                return false;
            }
            match ev {
                StreamEvent::Text(t) if tools => {
                    if !held.is_empty() {
                        held.push_str(&t);
                        continue;
                    }
                    let all = text.clone() + &t;
                    match markup_start(&all) {
                        Some(i) if i >= text.len() => {
                            let shown = &all[text.len()..i];
                            if !shown.is_empty() {
                                sink(LlmEvent::Text(shown.to_string()));
                            }
                            held = all[i..].to_string();
                            text = all[..i].to_string();
                        }
                        _ => {
                            text = all;
                            sink(LlmEvent::Text(t));
                        }
                    }
                }
                StreamEvent::Text(t) => {
                    text.push_str(&t);
                    sink(LlmEvent::Text(t));
                }
                StreamEvent::Thinking => sink(LlmEvent::Thinking),
                StreamEvent::Truncated => sink(LlmEvent::Truncated),
                StreamEvent::ToolCall { index, id, name, args } => {
                    let pos = calls.iter().position(|(i, _)| *i == index).unwrap_or_else(|| {
                        calls.push((index, Call::default()));
                        calls.len() - 1
                    });
                    let c = &mut calls[pos].1;
                    if !id.is_empty() {
                        c.id = id;
                    }
                    c.name.push_str(&name);
                    c.args.push_str(&args);
                }
                StreamEvent::Done => return false,
                StreamEvent::Error(e) => {
                    failed = Some(e);
                    return false;
                }
            }
        }
        true
    });
    if cancel.is_cancelled() {
        return None;
    }
    // LLM-13c: how the reply ended, for the daemon's log.
    eprintln!(
        "rm1-llm: reply ended: {:?}, finish {}, {chunks} chunks in {:.1?}, longest pause {:.1?}, {} tool call(s){}",
        result.as_ref().err(),
        parser.finish.as_deref().unwrap_or("-"),
        t0.elapsed(),
        longest,
        calls.len(),
        if held.is_empty() { String::new() } else { format!(", {} chars of tool-call text", held.len()) }
    );
    if calls.is_empty() && !held.is_empty() {
        for (n, (name, args)) in parse_markup(&held).into_iter().enumerate() {
            calls.push((n as u64, Call { id: format!("markup{n}"), name, args }));
        }
    }
    if calls.is_empty() && !held.is_empty() && text.trim().is_empty() && result.is_ok() {
        sink(LlmEvent::Error("The model's lookup couldn't be read: try again".into()));
        return None;
    }
    let ended = parser.is_done() || !text.is_empty() || !calls.is_empty();
    match (result, failed) {
        (_, Some(e)) => sink(LlmEvent::Error(e)),
        (Err(HttpError::Cancelled), None) => {}
        (Err(e), None) => sink(LlmEvent::Error(e.to_string())),
        (Ok(()), None) if !calls.is_empty() => {
            let calls = calls.into_iter().enumerate().map(|(n, (_, mut c))| {
                if c.id.is_empty() {
                    c.id = format!("call{n}");
                }
                c
            });
            return Some(Round::Tools(calls.collect(), text));
        }
        (Ok(()), None) if ended => return Some(Round::Answered),
        (Ok(()), None) => sink(LlmEvent::Error("Empty answer from server".into())),
    }
    None
}

/// LLM-14: run a request on its own thread. Returns the handle that cancels it.
pub fn spawn(
    cfg: Config,
    req: Request,
    mut sink: impl FnMut(LlmEvent) + Send + 'static,
) -> Cancel {
    let cancel = Cancel::new();
    let c = cancel.clone();
    std::thread::Builder::new()
        .name("llm".into())
        .spawn(move || run(&cfg, &req, &c, &mut sink))
        .expect("spawn llm thread");
    cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::parse(
            "endpoint = \"http://h:1/v1\"\nmodel = \"m\"\n\
             [request.extra]\nchat_template_kwargs = { enable_thinking = true }\n",
        )
        .unwrap()
    }

    fn body_of(c: &Config, r: &Request) -> serde_json::Value {
        serde_json::from_slice(&build_body(c, r).unwrap()).unwrap()
    }

    #[test]
    fn cv11_follow_up_body() {
        let png = |b: &[u8]| Part::Image(Image::Png(b.to_vec()));
        let mut r = Request::first("Explain.", Image::Png(b"PAGE".to_vec()));
        r.messages.push(Message { role: Role::Assistant, parts: vec![Part::Text("Answer one.".into())] });
        r.messages.push(Message { role: Role::User, parts: vec![Part::Text("[earlier question]".into())] });
        r.messages.push(Message { role: Role::Assistant, parts: vec![Part::Text("Answer two.".into())] });
        r.messages.push(Message { role: Role::User, parts: vec![Part::Text("Q3".into()), png(b"VIEW"), png(b"INK")] });
        r.follow_up = true;
        assert_eq!(r.images().count(), 3);
        let body = body_of(&cfg(), &r);
        let m = body["messages"].as_array().unwrap();
        let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "assistant", "user"]);
        assert!(m[0]["content"].as_str().unwrap().contains("Follow-up questions"));
        assert_eq!(m[2]["content"], "Answer one.");
        assert_eq!(m[3]["content"][0]["text"], "[earlier question]");
        assert_eq!(m[5]["content"][1]["image_url"]["url"], "data:image/png;base64,VklFVw==");
        // The first request has no follow-up prompt.
        let first = body_of(&cfg(), &Request::first("Explain.", Image::Png(b"PAGE".to_vec())));
        assert!(!first["messages"][0]["content"].as_str().unwrap().contains("Follow-up"));
    }

    /// CL-1, CL-2: a Claude request goes to the shim: its model, the page key as `user`, no
    /// tools, no vLLM options, the same prompts.
    #[test]
    fn cl2_claude_body() {
        let mut c = cfg();
        c.claude.url = "http://shim:8092/v1".into();
        c.wikipedia.url = "http://kiwix:8090".into();
        c.request.extra.insert("chat_template_kwargs".into(), toml::Value::Table(toml::Table::new()));
        let mut r = Request::first("Explain.", Image::Png(b"PAGE".to_vec()));
        r.messages.push(Message { role: Role::Assistant, parts: vec![Part::Text("A.".into())] });
        r.messages.push(Message { role: Role::User, parts: vec![Part::Text("Q2".into())] });
        r.follow_up = true;
        r.claude = true;
        r.user = Some("doc/3".into());
        let b = body_of(&c, &r);
        assert_eq!(b["model"], "claude");
        assert_eq!(b["user"], "doc/3");
        assert!(b.get("tools").is_none() && b.get("chat_template_kwargs").is_none());
        assert!(b["messages"][0]["content"].as_str().unwrap().contains("Follow-up questions"));
        assert_eq!(c.for_claude().endpoint, "http://shim:8092/v1");
        assert!(c.for_claude().timeouts.first_token_s >= 300.0);
        r.claude = false;
        assert!(body_of(&c, &r).get("tools").is_some(), "the Spark still gets the tools");
    }

    #[test]
    fn cv7_gray_image_encodes_as_4bit_png() {
        let png = Image::Gray(vec![0, 255, 128, 255], 2, 2).png().unwrap();
        let (w, h, px) = capture::decode_png_g4(&png).unwrap();
        assert_eq!((w, h, px), (2, 2, vec![0, 15, 8, 15]));
    }

    /// LLM-13b: the Qwen3-coder text format, as the model writes it when vLLM doesn't parse it.
    #[test]
    fn llm13b_tool_call_markup() {
        let t = "Let me check.\n<tool_call>\n<function=search_wikipedia>\n<parameter=query>\nLeslie Lamport\n</parameter>\n</function>\n</tool_call>";
        assert_eq!(markup_start(t), Some(14));
        assert_eq!(parse_markup(&t[14..]), vec![("search_wikipedia".to_string(), r#"{"query":"Leslie Lamport"}"#.to_string())]);
        assert_eq!(markup_start("a < b, x<y"), None);
        assert_eq!(parse_markup("<tool_call><function=open_article"), vec![]);
    }

    #[test]
    fn llm1_body_shape() {
        let body = body_of(&cfg(), &Request::first("Explain.", Image::Png(b"PNG".to_vec())));
        assert_eq!(body["model"], "m");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        let user = &body["messages"][1]["content"];
        assert_eq!(user[0]["type"], "text");
        assert_eq!(user[1]["image_url"]["url"], "data:image/png;base64,UE5H");
        assert_eq!(body["max_tokens"], 4096, "DRAW-12: a first question has no drawing");
        let sys = body["messages"][0]["content"].as_str().unwrap();
        assert!(!sys.contains("<svg") && sys.contains("text only"), "DRAW-12");
        let mut f = Request::first("Explain.", Image::Png(b"PNG".to_vec()));
        f.follow_up = true;
        let fb = body_of(&cfg(), &f);
        assert_eq!(fb["max_tokens"], 8192, "drawings on in follow-ups");
        assert!(fb["messages"][0]["content"].as_str().unwrap().contains("<svg"), "drawing prompt");
        let mut c = cfg();
        c.drawing.enabled = false;
        assert_eq!(body_of(&c, &Request::first("Explain.", Image::Png(b"PNG".to_vec())))["max_tokens"], 4096);
        assert!(!body_of(&c, &f)["messages"][0]["content"].as_str().unwrap().contains("<svg"));
    }

    /// WIKI-10: reading search words: its own short prompt, no tools, no drawing, no thinking,
    /// a few tokens.
    #[test]
    fn wiki10_read_words_request() {
        let mut c = cfg();
        c.wikipedia.url = "http://127.0.0.1:9".into();
        c.request.extra.insert("chat_template_kwargs".into(), toml::Value::Table(toml::toml! { enable_thinking = true }));
        let body: serde_json::Value = serde_json::from_slice(&build_body(&c, &Request::read_words(Image::Png(b"PNG".to_vec()), ReadFor::Wiki)).unwrap()).unwrap();
        assert_eq!(body["messages"][0]["content"], crate::config::READ_WORDS_PROMPT);
        // WEB-1, WEB-7: the web has its own prompts, otherwise the same.
        for (p, prompt) in [(ReadFor::Web, crate::config::READ_WEB_PROMPT), (ReadFor::Typing, crate::config::READ_TYPING_PROMPT)] {
            let b: serde_json::Value = serde_json::from_slice(&build_body(&c, &Request::read_words(Image::Png(b"PNG".to_vec()), p)).unwrap()).unwrap();
            assert_eq!(b["messages"][0]["content"], prompt);
            assert_eq!(b["max_tokens"], 64);
        }
        assert_eq!(body["messages"].as_array().unwrap().len(), 2);
        assert!(body.get("tools").is_none());
        assert_eq!(body["max_tokens"], 64);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
    }

    #[test]
    fn llm1_unset_optionals_are_omitted() {
        let mut c = cfg();
        c.max_tokens = None;
        c.temperature = None;
        let body = body_of(&c, &Request::first("u", Image::Png(b"x".to_vec())));
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn llm1a_extra_is_merged() {
        let body = body_of(&cfg(), &Request::first("u", Image::Png(b"x".to_vec())));
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
    }

    #[test]
    fn app4_no_endpoint_is_a_panel_error() {
        let c = Config::default();
        let mut ev = Vec::new();
        run(&c, &Request::first("u", Image::Png(vec![1])), &Cancel::new(), &mut |e| ev.push(e));
        assert!(matches!(ev.as_slice(), [LlmEvent::Error(m)] if m.contains("endpoint")));
    }
}
