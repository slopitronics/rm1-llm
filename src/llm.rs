//! Chat-completions request + streaming on a background thread (specs/llm-client.md).

use crate::capture::{self, Geometry};
use crate::config::Config;
use crate::http::{self, Cancel, HttpError, Url};
use crate::sse::{SseParser, StreamEvent};
use base64::Engine;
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

/// The page to send: already a PNG, or a raw framebuffer copy encoded on the worker thread
/// (keeps the UI thread free; encoding takes a moment on the tablet).
pub enum Image {
    Png(Vec<u8>),
    Raw(Vec<u8>, Geometry),
}

/// LLM-1/1a: the JSON request body.
pub fn build_body(cfg: &Config, png: &[u8]) -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let mut body = serde_json::json!({
        "model": cfg.model,
        "stream": true,
        "messages": [
            {"role": "system", "content": cfg.system_prompt},
            {"role": "user", "content": [
                {"type": "text", "text": cfg.user_prompt},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}}
            ]}
        ]
    });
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
    serde_json::to_vec(&body).unwrap()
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
pub fn run(cfg: &Config, image: Image, cancel: &Cancel, sink: &mut dyn FnMut(LlmEvent)) {
    let png = match image {
        Image::Png(p) => p,
        Image::Raw(raw, g) => match capture::raw_to_png(&raw, &g) {
            Ok(p) => p,
            Err(e) => return sink(LlmEvent::Error(format!("Capture failed: {e}"))),
        },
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
    let body = build_body(cfg, &png);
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
    image: Image,
    mut sink: impl FnMut(LlmEvent) + Send + 'static,
) -> Cancel {
    let cancel = Cancel::new();
    let c = cancel.clone();
    std::thread::Builder::new()
        .name("llm".into())
        .spawn(move || run(&cfg, image, &c, &mut sink))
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

    #[test]
    fn llm1_body_shape() {
        let body: serde_json::Value = serde_json::from_slice(&build_body(&cfg(), b"PNG")).unwrap();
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
        let body: serde_json::Value = serde_json::from_slice(&build_body(&c, b"x")).unwrap();
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn llm1a_extra_is_merged() {
        let body: serde_json::Value = serde_json::from_slice(&build_body(&cfg(), b"x")).unwrap();
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
    }

    #[test]
    fn app4_no_endpoint_is_a_panel_error() {
        let c = Config::default();
        let mut ev = Vec::new();
        run(&c, Image::Png(vec![1]), &Cancel::new(), &mut |e| ev.push(e));
        assert!(matches!(ev.as_slice(), [LlmEvent::Error(m)] if m.contains("endpoint")));
    }
}
