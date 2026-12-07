//! Server-sent events parser for OpenAI-style streaming (specs/llm-client.md LLM-5..9).
//! Feed it arbitrary byte chunks; it yields events as complete lines arrive.

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// Answer text to show.
    Text(String),
    /// Reasoning tokens arrived (not shown; the UI keeps "thinking…").
    Thinking,
    /// `finish_reason: "length"`: the answer was cut off.
    Truncated,
    /// A piece of a tool call (C4). OpenAI streams them in fragments: the first carries `id` and
    /// `name`, later ones more of `args` (JSON text); `index` says which call a piece belongs to.
    ToolCall { index: u64, id: String, name: String, args: String },
    /// `data: [DONE]`.
    Done,
    /// Malformed data line.
    Error(String),
}

#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    done: bool,
    /// The last `finish_reason` seen (stop, length, tool_calls), for the log.
    pub finish: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// LLM-5: bytes may split anywhere, including inside a UTF-8 character; we only decode
    /// complete lines, so that is safe.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop(); // '\n'
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if self.done {
                continue;
            }
            self.line(&line, &mut out);
        }
        out
    }

    fn line(&mut self, line: &[u8], out: &mut Vec<StreamEvent>) {
        let line = String::from_utf8_lossy(line);
        if line.is_empty() || line.starts_with(':') {
            return; // event separator / comment / keep-alive
        }
        let Some(data) = line.strip_prefix("data:") else {
            return; // event:, id:, retry: — not used by OpenAI streams
        };
        let data = data.trim_start();
        if data == "[DONE]" {
            self.done = true;
            out.push(StreamEvent::Done);
            return;
        }
        let v: serde_json::Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                out.push(StreamEvent::Error(format!("bad stream data: {e}")));
                return;
            }
        };
        if let Some(err) = v.get("error") {
            let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("server error");
            out.push(StreamEvent::Error(msg.to_string()));
            return;
        }
        let Some(choice) = v.get("choices").and_then(|c| c.get(0)) else {
            return; // e.g. a usage-only chunk
        };
        let delta = choice.get("delta");
        let field = |name: &str| {
            delta.and_then(|d| d.get(name)).and_then(|s| s.as_str()).filter(|s| !s.is_empty())
        };
        // LLM-7: vLLM's reasoning parser uses `reasoning_content` (newer: `reasoning`).
        if field("reasoning_content").is_some() || field("reasoning").is_some() {
            out.push(StreamEvent::Thinking);
        }
        if let Some(text) = field("content") {
            out.push(StreamEvent::Text(text.to_string()));
        }
        for tc in delta.and_then(|d| d.get("tool_calls")).and_then(|t| t.as_array()).into_iter().flatten() {
            let s = |v: Option<&serde_json::Value>| v.and_then(|x| x.as_str()).unwrap_or("").to_string();
            let f = tc.get("function");
            out.push(StreamEvent::ToolCall {
                index: tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0),
                id: s(tc.get("id")),
                name: s(f.and_then(|f| f.get("name"))),
                args: s(f.and_then(|f| f.get("arguments"))),
            });
        }
        if let Some(f) = choice.get("finish_reason").and_then(|f| f.as_str()) {
            self.finish = Some(f.to_string());
        }
        if choice.get("finish_reason").and_then(|f| f.as_str()) == Some("length") {
            out.push(StreamEvent::Truncated);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StreamEvent::*;

    fn chunk(delta: &str) -> String {
        format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{delta},\"finish_reason\":null}}]}}\n\n")
    }

    fn feed_all(p: &mut SseParser, s: &str) -> Vec<StreamEvent> {
        p.feed(s.as_bytes())
    }

    /// The shape vLLM sent for Super VL (qwen3_coder parser) in the C4 spike, 2026-12-06.
    #[test]
    fn wiki3_tool_call_fragments() {
        let mut p = SseParser::new();
        let s = chunk(r#"{"tool_calls":[{"index":0,"id":"chatcmpl-tool-1","type":"function","function":{"name":"search_wikipedia","arguments":""}}]}"#)
            + &chunk(r#"{"tool_calls":[{"index":0,"function":{"arguments":"{\"query\": \"Peterson"}}]}"#)
            + &chunk(r#"{"tool_calls":[{"index":0,"function":{"arguments":"'s algorithm\"}"}}]}"#)
            + "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n";
        let ev = feed_all(&mut p, &s);
        assert_eq!(ev[0], ToolCall { index: 0, id: "chatcmpl-tool-1".into(), name: "search_wikipedia".into(), args: "".into() });
        assert_eq!(ev[1], ToolCall { index: 0, id: "".into(), name: "".into(), args: "{\"query\": \"Peterson".into() });
        assert_eq!(ev.len(), 3);
    }

    #[test]
    fn llm6_content_and_done() {
        let mut p = SseParser::new();
        let s = chunk(r#"{"role":"assistant"}"#) + &chunk(r#"{"content":"Hel"}"#)
            + &chunk(r#"{"content":"lo"}"#) + "data: [DONE]\n\n";
        assert_eq!(feed_all(&mut p, &s), vec![Text("Hel".into()), Text("lo".into()), Done]);
        assert!(p.is_done());
    }

    #[test]
    fn llm5_split_anywhere_including_utf8() {
        let s = chunk(r#"{"content":"naïve — ok"}"#) + "data: [DONE]\r\n\r\n";
        let bytes = s.as_bytes();
        // Every possible split point gives the same result.
        for cut in 0..bytes.len() {
            let mut p = SseParser::new();
            let mut ev = p.feed(&bytes[..cut]);
            ev.extend(p.feed(&bytes[cut..]));
            assert_eq!(ev, vec![Text("naïve — ok".into()), Done], "cut at {cut}");
        }
        // And byte by byte.
        let mut p = SseParser::new();
        let ev: Vec<_> = bytes.iter().flat_map(|b| p.feed(&[*b])).collect();
        assert_eq!(ev, vec![Text("naïve — ok".into()), Done]);
    }

    #[test]
    fn llm5_comments_and_keepalives_ignored() {
        let mut p = SseParser::new();
        let s = ": ping\n\n\nevent: message\n".to_string() + &chunk(r#"{"content":"x"}"#);
        assert_eq!(feed_all(&mut p, &s), vec![Text("x".into())]);
    }

    #[test]
    fn llm7_reasoning_is_thinking_not_text() {
        let mut p = SseParser::new();
        let s = chunk(r#"{"reasoning_content":"hmm"}"#) + &chunk(r#"{"reasoning":"more"}"#)
            + &chunk(r#"{"content":"answer"}"#);
        assert_eq!(feed_all(&mut p, &s), vec![Thinking, Thinking, Text("answer".into())]);
    }

    #[test]
    fn llm8_length_finish_is_truncated() {
        let mut p = SseParser::new();
        let s = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":\"length\"}]}\n";
        assert_eq!(feed_all(&mut p, s), vec![Text("a".into()), Truncated]);
    }

    #[test]
    fn llm9_garbage_is_an_error_not_a_panic() {
        let mut p = SseParser::new();
        let ev = feed_all(&mut p, "data: {not json\n");
        assert!(matches!(ev.as_slice(), [Error(_)]));
    }

    #[test]
    fn error_object_in_stream() {
        let mut p = SseParser::new();
        let ev = feed_all(&mut p, "data: {\"error\":{\"message\":\"too long\"}}\n");
        assert_eq!(ev, vec![Error("too long".into())]);
    }

    #[test]
    fn nothing_after_done() {
        let mut p = SseParser::new();
        let s = "data: [DONE]\n".to_string() + &chunk(r#"{"content":"late"}"#);
        assert_eq!(feed_all(&mut p, &s), vec![Done]);
    }
}
