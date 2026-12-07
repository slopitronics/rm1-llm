//! [M] tests: the real LLM client against tools/mock_vllm.py (specs/testing.md).
//! Skipped (with a message) if python3 isn't available.

use rm1_llm::config::Config;
use rm1_llm::http::Cancel;
use rm1_llm::llm::{self, Image, LlmEvent, Request};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Mock {
    child: Child,
    port: u16,
    dir: std::path::PathBuf,
}

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn mock(scenario: &str, env: &[(&str, &str)]) -> Option<Mock> {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not found: skipping mock test");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("rm1-mock-{}-{scenario}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port_file = dir.join("port");
    let mut cmd = Command::new("python3");
    cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tools/mock_vllm.py"))
        .args(["--host", "127.0.0.1", "--port", "0", "--scenario", scenario, "--expect-size", "1404x1872"])
        .arg("--port-file").arg(&port_file)
        .arg("--save").arg(dir.join("req"))
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let child = cmd.spawn().unwrap();
    let start = Instant::now();
    loop {
        if let Ok(s) = std::fs::read_to_string(&port_file) {
            if let Ok(port) = s.trim().parse() {
                return Some(Mock { child, port, dir });
            }
        }
        assert!(start.elapsed() < Duration::from_secs(10), "mock didn't start");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn page_png() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/pages/page_circle.png")).unwrap()
}

fn cfg(port: u16) -> Config {
    let mut c = Config::default();
    c.endpoint = format!("http://127.0.0.1:{port}/v1");
    c.timeouts.connect_s = 1.0;
    c.timeouts.first_token_s = 1.0;
    c.timeouts.stall_s = 1.0;
    c
}

fn run(c: &Config) -> Vec<LlmEvent> {
    let mut ev = Vec::new();
    llm::run(c, &Request::first(&c.user_prompt, Image::Png(page_png())), &Cancel::new(), &mut |e| ev.push(e));
    ev
}

fn text(ev: &[LlmEvent]) -> String {
    ev.iter().filter_map(|e| if let LlmEvent::Text(t) = e { Some(t.as_str()) } else { None }).collect()
}

#[test]
fn llm4_ok_stream_and_request_is_valid() {
    let Some(m) = mock("ok", &[]) else { return };
    let ev = run(&cfg(m.port));
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
    assert!(text(&ev).contains("asyncio.Semaphore(10)"));
    let saved = std::fs::read_to_string(m.dir.join("req/req001.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(v["valid"], true, "{saved}");
}

#[test]
fn llm4_raw_frame_is_encoded_and_accepted() {
    use std::io::Read;
    let Some(m) = mock("ok", &[]) else { return };
    let gz = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fb/page_circle.raw.gz")).unwrap();
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(gz.as_slice()).read_to_end(&mut raw).unwrap();
    let g = rm1_llm::capture::Geometry { width: 1404, height: 1872, stride: 2816, yoffset: 0 };
    let mut ev = Vec::new();
    llm::run(&cfg(m.port), &Request::first("u", Image::Raw(std::sync::Arc::new(raw), g)), &Cancel::new(), &mut |e| ev.push(e));
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
}

#[test]
fn llm5_split_chunks_and_utf8() {
    let Some(m) = mock("split", &[]) else { return };
    let ev = run(&cfg(m.port));
    assert_eq!(text(&ev), "café — done");
    assert_eq!(ev.last(), Some(&LlmEvent::Done));
}

#[test]
fn llm7_reasoning_then_text() {
    let Some(m) = mock("reasoning", &[]) else { return };
    let ev = run(&cfg(m.port));
    let first_text = ev.iter().position(|e| matches!(e, LlmEvent::Text(_))).unwrap();
    assert!(ev[..first_text].iter().all(|e| *e == LlmEvent::Thinking));
    assert!(first_text > 0);
    assert_eq!(ev.last(), Some(&LlmEvent::Done));
}

#[test]
fn llm8_truncated() {
    let Some(m) = mock("truncated", &[]) else { return };
    let ev = run(&cfg(m.port));
    assert!(ev.contains(&LlmEvent::Truncated), "{ev:?}");
    assert_eq!(ev.last(), Some(&LlmEvent::Done));
}

#[test]
fn llm9_garbage_is_error_after_text() {
    let Some(m) = mock("garbage", &[]) else { return };
    let ev = run(&cfg(m.port));
    assert!(text(&ev).starts_with("ok so far"));
    assert!(matches!(ev.last(), Some(LlmEvent::Error(_))), "{ev:?}");
}

#[test]
fn llm10_http_errors_carry_status_and_reason() {
    let Some(m) = mock("http_400", &[]) else { return };
    let ev = run(&cfg(m.port));
    match ev.as_slice() {
        [LlmEvent::Error(msg)] => {
            assert!(msg.contains("400") && msg.contains("maximum context length"), "{msg}")
        }
        other => panic!("{other:?}"),
    }
    let Some(m) = mock("http_500", &[]) else { return };
    assert!(matches!(run(&cfg(m.port)).as_slice(), [LlmEvent::Error(m)] if m.contains("500")));
}

#[test]
fn llm11_connection_refused() {
    // Bind and drop to get a port that is (almost certainly) closed.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let ev = run(&cfg(port));
    assert!(matches!(ev.as_slice(), [LlmEvent::Error(m)] if m.contains("Can't reach")), "{ev:?}");
}

#[test]
fn llm11_connect_timeout_is_bounded() {
    let mut c = cfg(9);
    c.endpoint = "http://10.255.255.1:9/v1".into(); // non-routable
    c.timeouts.connect_s = 0.5;
    let t = Instant::now();
    let ev = run(&c);
    assert!(t.elapsed() < Duration::from_secs(3), "took {:?}", t.elapsed());
    assert!(matches!(ev.as_slice(), [LlmEvent::Error(_)]), "{ev:?}");
}

#[test]
fn llm12_first_token_timeout() {
    let Some(m) = mock("slow_first", &[("MOCK_SLOW_S", "4")]) else { return };
    let t = Instant::now();
    let ev = run(&cfg(m.port));
    assert!(t.elapsed() < Duration::from_secs(3), "took {:?}", t.elapsed());
    assert!(matches!(ev.as_slice(), [LlmEvent::Error(m)] if m.contains("in time")), "{ev:?}");
}

#[test]
fn llm13_stall_keeps_text_then_errors() {
    let Some(m) = mock("stall", &[("MOCK_STALL_S", "5")]) else { return };
    let t = Instant::now();
    let ev = run(&cfg(m.port));
    assert!(t.elapsed() < Duration::from_secs(4), "took {:?}", t.elapsed());
    assert_eq!(text(&ev), "Partial answer ");
    assert!(matches!(ev.last(), Some(LlmEvent::Error(m)) if m.contains("stopped")), "{ev:?}");
}

#[test]
fn llm14_cancel_unblocks_a_stalled_read() {
    let Some(m) = mock("stall", &[("MOCK_STALL_S", "10")]) else { return };
    let mut c = cfg(m.port);
    c.timeouts.stall_s = 20.0;
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = llm::spawn(c.clone(), Request::first(&c.user_prompt, Image::Png(page_png())), move |e| { let _ = tx.send(e); });
    assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), LlmEvent::Text(_)));
    let t = Instant::now();
    cancel.cancel();
    // After cancel: no further events, and the thread ends (channel closes) quickly.
    match rx.recv_timeout(Duration::from_secs(2)) {
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {}
        other => panic!("expected thread to end silently, got {other:?}"),
    }
    assert!(t.elapsed() < Duration::from_secs(1), "took {:?}", t.elapsed());
}

#[test]
fn app6_dropped_connection_is_an_error_with_partial_text() {
    let Some(m) = mock("drop", &[]) else { return };
    let ev = run(&cfg(m.port));
    assert_eq!(text(&ev), "Partial ");
    assert!(matches!(ev.last(), Some(LlmEvent::Error(_))), "{ev:?}");
}

#[test]
fn stream_without_done_but_with_text_is_done() {
    let Some(m) = mock("no_done", &[]) else { return };
    let ev = run(&cfg(m.port));
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
}

/// CV-11: a follow-up: page, answer, an earlier question as text, its answer, then a view and a
/// handwritten question as grey images.
fn follow_up(extra_images: usize) -> Request {
    use rm1_llm::llm::{Message, Part, Role};
    let mut r = Request::first("Help me.", Image::Png(page_png()));
    r.messages.push(Message { role: Role::Assistant, parts: vec![Part::Text("Answer one.".into())] });
    r.messages.push(Message { role: Role::User, parts: vec![Part::Text("[earlier question]".into())] });
    r.messages.push(Message { role: Role::Assistant, parts: vec![Part::Text("Answer two.".into())] });
    let mut parts = vec![Part::Text("The first image is ...".into()), Part::Image(Image::Gray(vec![200; 1404 * 936], 1404, 936))];
    for _ in 0..extra_images {
        parts.push(Part::Image(Image::Gray(vec![0; 300 * 60], 300, 60)));
    }
    r.messages.push(Message { role: Role::User, parts });
    r.follow_up = true;
    r
}

#[test]
fn cv11_multi_turn_request_is_valid_and_images_saved() {
    let Some(m) = mock("ok", &[]) else { return };
    let mut ev = Vec::new();
    llm::run(&cfg(m.port), &follow_up(1), &Cancel::new(), &mut |e| ev.push(e));
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
    let saved = std::fs::read_to_string(m.dir.join("req/req001.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(v["valid"], true, "{saved}");
    let (w, h, _) = rm1_llm::capture::decode_png_g4(&std::fs::read(m.dir.join("req/req001-2.png")).unwrap()).unwrap();
    assert_eq!((w, h), (1404, 936), "the page view");
    let (w, h, _) = rm1_llm::capture::decode_png_g4(&std::fs::read(m.dir.join("req/req001-3.png")).unwrap()).unwrap();
    assert_eq!((w, h), (300, 60), "the question");
}

#[test]
fn cv13_too_many_images_is_rejected_like_vllm() {
    let Some(m) = mock("ok", &[]) else { return };
    let mut ev = Vec::new();
    llm::run(&cfg(m.port), &follow_up(7), &Cancel::new(), &mut |e| ev.push(e));
    assert!(matches!(ev.last(), Some(LlmEvent::Error(e)) if e.contains("9 images")), "{ev:?}");
}

fn wiki_cfg(port: u16) -> Config {
    let mut c = cfg(port);
    c.wikipedia.url = format!("http://127.0.0.1:{port}"); // the mock plays kiwix-serve too
    c
}

/// WIKI-3/4/7: search, open, answer; tool results go back in the shape vLLM accepts.
#[test]
fn wiki3_lookup_loop() {
    let Some(m) = mock("lookup", &[]) else { return };
    let ev = run(&wiki_cfg(m.port));
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
    let looked: Vec<&LlmEvent> = ev.iter().filter(|e| matches!(e, LlmEvent::LookingUp(_))).collect();
    assert_eq!(looked, [&LlmEvent::LookingUp("Peterson algorithm".into()), &LlmEvent::LookingUp("Peterson's algorithm".into())]);
    assert_eq!(text(&ev), "Peterson is Gary L. Peterson. Tool said: Peterson's algorithm was formulated by Gary L. Peterson in 1981.\
                           \n\nWikipedia: Peterson's algorithm");
    for n in 1..=3 {
        let saved = std::fs::read_to_string(m.dir.join(format!("req/req{n:03}.json"))).unwrap();
        let v: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(v["valid"], true, "{saved}");
        assert!(v["body"]["messages"][0]["content"].as_str().unwrap().contains("offline copy of Wikipedia"));
    }
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(m.dir.join("req/req002.json")).unwrap()).unwrap();
    let tool = &v["body"]["messages"][3];
    assert_eq!(tool["tool_call_id"], "call-a");
    assert!(tool["content"].as_str().unwrap().starts_with("1. Peterson's algorithm: ...Peterson's algorithm is for mutual exclusion"));
}

/// WIKI-4: a model that never stops looking things up gets an error, not a hang.
#[test]
fn wiki4_lookups_are_capped() {
    let Some(m) = mock("lookup_forever", &[]) else { return };
    let ev = run(&wiki_cfg(m.port));
    assert_eq!(ev.iter().filter(|e| matches!(e, LlmEvent::LookingUp(_))).count(), 2);
    assert!(matches!(ev.last(), Some(LlmEvent::Error(e)) if e.contains("kept looking")), "{ev:?}");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(m.dir.join("req/req004.json")).unwrap()).unwrap();
    assert_eq!(v["valid"], true);
    assert_eq!(v["body"]["messages"].as_array().unwrap().last().unwrap()["content"], "No more lookups: answer now with what you have.");
}

/// WIKI-3: an unreachable Wikipedia server is a tool result, not an error: the model still answers.
#[test]
fn wiki3_unreachable_server_still_answers() {
    let Some(m) = mock("lookup", &[]) else { return };
    let mut c = cfg(m.port);
    c.wikipedia.url = "http://127.0.0.1:9".into(); // nothing listens on the discard port
    c.wikipedia.timeout_s = 1.0;
    let ev = run(&c);
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
    assert!(text(&ev).contains("Tool said: Lookup failed: the Wikipedia server can't be reached"), "{}", text(&ev));
    assert!(!text(&ev).contains("\n\nWikipedia:"), "nothing was read");
}

/// LLM-13a/b: with lookups on, a long quiet spell isn't a stall, and a tool call that arrives as
/// plain markup is run, never shown.
#[test]
fn llm13b_unparsed_tool_call_markup_is_run_not_shown() {
    let Some(m) = mock("lookup_markup", &[]) else { return };
    let mut c = wiki_cfg(m.port);
    c.wikipedia.stall_s = 3.0; // the mock is silent 1.5 s; [timeouts] stall_s is 1 s here
    let ev = run(&c);
    assert_eq!(ev.last(), Some(&LlmEvent::Done), "{ev:?}");
    assert!(ev.contains(&LlmEvent::LookingUp("Peterson".into())), "{ev:?}");
    let t = text(&ev);
    assert!(t.starts_with("Answer after markup. Tool said: 1. Peterson's algorithm"), "{t}");
    assert!(!t.contains("<tool_call>"), "{t}");
    // Without lookups the normal stall timeout applies.
    let ev = run(&cfg(m.port));
    assert!(matches!(ev.last(), Some(LlmEvent::Error(e)) if e.contains("stopped responding")), "{ev:?}");
}

/// WIKI-7: a search alone (no article opened) is named too; a failed lookup never is.
#[test]
fn wiki7_search_only_is_named() {
    let Some(m) = mock("lookup_search_only", &[]) else { return };
    let ev = run(&wiki_cfg(m.port));
    assert_eq!(text(&ev), "From the search: Peterson.\n\nWikipedia search: \u{201c}Peterson algorithm\u{201d}");
    let mut c = cfg(m.port);
    c.wikipedia.url = "http://127.0.0.1:9".into();
    c.wikipedia.timeout_s = 1.0;
    assert_eq!(text(&run(&c)), "From the search: Peterson.");
}
