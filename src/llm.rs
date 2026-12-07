//! Chat-completions request + streaming on a background thread (specs/llm-client.md).

use crate::capture::{self, Geometry};
use crate::config::Config;
use crate::http::{self, Cancel, HttpError, Url};
use crate::sse::{SseParser, StreamEvent};
use base64::Engine;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum LlmEvent {
    Thinking,
    Text(String),
    Truncated,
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
}

impl Request {
    /// The first question: the configured user prompt and the page.
    pub fn first(user_prompt: &str, page: Image) -> Request {
        Request {
            messages: vec![Message { role: Role::User, parts: vec![Part::Text(user_prompt.into()), Part::Image(page)] }],
            follow_up: false,
        }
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
    let mut system = cfg.system_prompt.clone();
    if req.follow_up && !cfg.follow_up_prompt.is_empty() {
        system.push_str("\n\n");
        system.push_str(&cfg.follow_up_prompt);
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
    let mut body = serde_json::json!({"model": cfg.model, "stream": true, "messages": messages});
    let obj = body.as_object_mut().unwrap();
    if let Some(m) = cfg.max_tokens {
        obj.insert("max_tokens".into(), m.into());
    }
    if let Some(t) = cfg.temperature {
        obj.insert("temperature".into(), serde_json::json!(t));
    }
    for (k, v) in &cfg.request.extra {
        obj.insert(k.clone(), serde_json::to_value(v).unwrap_or(serde_json::Value::Null));
    }
    Ok(serde_json::to_vec(&body).unwrap())
}

fn timeouts(cfg: &Config) -> http::Timeouts {
    let d = |s: f32| Duration::from_secs_f32(s.max(0.1));
    http::Timeouts {
        connect: d(cfg.timeouts.connect_s),
        first_byte: d(cfg.timeouts.first_token_s),
        stall: d(cfg.timeouts.stall_s),
    }
}

/// Run one request to completion on the current thread, calling `sink` for every event.
/// Sends nothing more once `cancel` is set.
pub fn run(cfg: &Config, req: &Request, cancel: &Cancel, sink: &mut dyn FnMut(LlmEvent)) {
    let body = match build_body(cfg, req) {
        Ok(b) => b,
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
    let auth = cfg.api_key.as_ref().map(|k| format!("Bearer {k}"));
    let headers: Vec<(&str, &str)> = auth.iter().map(|a| ("Authorization", a.as_str())).collect();

    let mut parser = SseParser::new();
    let mut got_text = false;
    let mut failed: Option<String> = None;
    let result = http::post_streaming(&url, &headers, &body, timeouts(cfg), cancel, |bytes| {
        for ev in parser.feed(bytes) {
            if cancel.is_cancelled() {
                return false;
            }
            match ev {
                StreamEvent::Text(t) => {
                    got_text = true;
                    sink(LlmEvent::Text(t));
                }
                StreamEvent::Thinking => sink(LlmEvent::Thinking),
                StreamEvent::Truncated => sink(LlmEvent::Truncated),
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
        return;
    }
    match (result, failed) {
        (_, Some(e)) => sink(LlmEvent::Error(e)),
        (Err(HttpError::Cancelled), None) => {}
        (Err(e), None) => sink(LlmEvent::Error(e.to_string())),
        (Ok(()), None) if parser.is_done() || got_text => sink(LlmEvent::Done),
        (Ok(()), None) => sink(LlmEvent::Error("Empty answer from server".into())),
    }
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

    #[test]
    fn cv7_gray_image_encodes_as_4bit_png() {
        let png = Image::Gray(vec![0, 255, 128, 255], 2, 2).png().unwrap();
        let (w, h, px) = capture::decode_png_g4(&png).unwrap();
        assert_eq!((w, h, px), (2, 2, vec![0, 15, 8, 15]));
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
        assert_eq!(body["max_tokens"], 2048);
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
