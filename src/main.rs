//! rm1-llm command line (specs/app.md). One binary, several modes:
//!
//!   rm1-llm [run]                         daemon: hot corners → capture → ask → panel
//!   rm1-llm capture OUT.png               screen → 4-bit grey PNG
//!   rm1-llm capture --from-raw DUMP --width W --height H --stride S OUT.png
//!   rm1-llm ask IN.png                    send a PNG, stream the answer to stdout
//!   rm1-llm show TEXT|- [--seconds N]     draw the panel with TEXT, restore after N s
//!   rm1-llm devices [--check-grab]        list input devices (and test grabbing)
//!   rm1-llm mac [--local] [SECONDS] [OUT.png]   watch the Mac's frames (C12), save the screen
//!
//! Global: --config PATH (default /home/root/rm1-llm/config.toml)

use rm1_llm::app::{App, Platform, Screen, Settings};
use rm1_llm::capture::{self, Geometry};
use rm1_llm::config::{self, Config};
use rm1_llm::device::{self, EvDev, Fb};
use rm1_llm::http::Cancel;
use rm1_llm::ink;
use rm1_llm::store;
use rm1_llm::llm::{self, Image, LlmEvent};
use rm1_llm::panel::{Panel, View};
use rm1_llm::touch::{self, MtTracker, TouchMap};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

fn usage() -> ! {
    eprintln!(
        "usage: rm1-llm [--config PATH] [run | capture OUT.png | capture --from-raw DUMP --width W \
         --height H --stride S OUT.png | ask IN.png | show TEXT|- [--seconds N] | devices [--check-grab] | wiki search|open|read TEXT | web TEXT [OUT.png] | page | svg IN.svg OUT.png [W H] | mac [--local] [SECONDS] [OUT.png]]"
    );
    std::process::exit(2);
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path = PathBuf::from(config::DEFAULT_PATH);
    if let Some(i) = args.iter().position(|a| a == "--config") {
        if i + 1 >= args.len() {
            usage();
        }
        config_path = PathBuf::from(args.remove(i + 1));
        args.remove(i);
    }
    let cfg = match Config::load(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let mode = args.first().map(String::as_str).unwrap_or("run");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let result = match mode {
        "run" => run(cfg),
        "capture" => cmd_capture(rest),
        "ask" => cmd_ask(cfg, rest),
        "show" => cmd_show(cfg, rest),
        "devices" => cmd_devices(cfg, rest),
        "spike-pan" => cmd_spike_pan(),
        "wiki" => cmd_wiki(cfg, rest),
        "web" => cmd_web(cfg, rest),
        "page" => cmd_page(cfg),
        "svg" => cmd_svg(cfg, rest),
        "mac" => cmd_mac(cfg, rest),
        "-h" | "--help" | "help" => usage(),
        _ => usage(),
    };
    if let Err(e) = result {
        eprintln!("rm1-llm: {e}");
        std::process::exit(1);
    }
}

type Res = Result<(), String>;

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn positional(args: &[String]) -> Vec<&String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        if a.starts_with("--") {
            skip = !matches!(a.as_str(), "--check-grab");
            continue;
        }
        out.push(a);
    }
    out
}

// --- capture --------------------------------------------------------------------------------

fn cmd_capture(args: &[String]) -> Res {
    let out = positional(args).first().map(|s| s.to_string()).unwrap_or_else(|| usage());
    let t0 = Instant::now();
    let png = if let Some(raw_path) = flag(args, "--from-raw") {
        let num = |n: &str| flag(args, n).and_then(|v| v.parse::<u32>().ok()).unwrap_or_else(|| usage());
        let g = Geometry { width: num("--width"), height: num("--height"), stride: num("--stride"), yoffset: 0 };
        let raw = std::fs::read(&raw_path).map_err(|e| format!("{raw_path}: {e}"))?;
        capture::raw_to_png(&raw, &g)?
    } else {
        let mut fb = Fb::open("/dev/fb0").map_err(|e| format!("/dev/fb0: {e}"))?;
        let (raw, g) = fb.capture();
        let t1 = t0.elapsed();
        let png = capture::raw_to_png(&raw, &g)?;
        eprintln!("geometry {}x{} stride {} | copy {:?} | encode {:?}", g.width, g.height, g.stride, t1, t0.elapsed() - t1);
        png
    };
    std::fs::write(&out, &png).map_err(|e| format!("{out}: {e}"))?;
    eprintln!("wrote {out} ({} bytes) in {:?}", png.len(), t0.elapsed());
    Ok(())
}

// --- page -----------------------------------------------------------------------------------

/// CV-15b: which document and page the app would save a conversation under, and why.
fn cmd_page(cfg: Config) -> Res {
    let t0 = Instant::now();
    let journal = xochitl_journal();
    let xochitl = std::path::Path::new(&cfg.conversations.xochitl_dir);
    println!("journal: {:?}", store::journal_doc(&journal));
    println!("metadata only (old method): {:?}", store::current_page(xochitl));
    match store::current_page_from(xochitl, &journal) {
        Some(k) => println!("page {} of {} ({})", k.page + 1, k.doc, k.name),
        None => println!("no open document"),
    }
    eprintln!("[{:?}]", t0.elapsed());
    Ok(())
}

/// xochitl's log since boot (CV-15b); empty if it can't be read.
fn xochitl_journal() -> String {
    std::process::Command::new("journalctl")
        .args(["-b", "-u", "xochitl", "-o", "short-unix", "--no-pager"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

// --- wiki -----------------------------------------------------------------------------------

/// C4: run one lookup as the model would, and print what it would read.
fn cmd_wiki(cfg: Config, args: &[String]) -> Res {
    let (Some(what), Some(text)) = (args.first(), args.get(1)) else { usage() };
    let mut w = rm1_llm::wiki::Wiki::new(&cfg.wikipedia).ok_or("set [wikipedia] url in config.toml")?;
    if what == "read" {
        // C6: what the reader would show: the first hit, its blocks and pictures.
        let t0 = Instant::now();
        let hits = w.find(text, 8, &Cancel::new()).map_err(|e| e.to_string())?;
        for h in &hits {
            println!("hit: {} ({})", h.title, h.path);
        }
        let h = hits.first().ok_or("no hits")?;
        let t1 = Instant::now();
        let a = w.read(&h.path, &h.title, cfg.wikipedia.read_chars, cfg.wikipedia.read_images, &Cancel::new()).map_err(|e| e.to_string())?;
        for b in &a.blocks {
            match b {
                rm1_llm::wiki::Block::Heading(t) => println!("## {t}"),
                rm1_llm::wiki::Block::Para(t) => println!("{}", t.chars().take(100).collect::<String>()),
                rm1_llm::wiki::Block::Picture(p) => println!("[picture {}x{}: {}]", p.w, p.h, p.caption),
            }
        }
        eprintln!("[search {:?}, article {:?}]", t1 - t0, t1.elapsed());
        return Ok(());
    }
    let (tool, key) = match what.as_str() {
        "search" => ("search_wikipedia", "query"),
        "open" => ("open_article", "title"),
        _ => usage(),
    };
    let t0 = Instant::now();
    let l = w.call(tool, &serde_json::json!({ key: text }).to_string(), &Cancel::new());
    println!("{}", l.result);
    eprintln!("[{} chars in {:?}]", l.result.chars().count(), t0.elapsed());
    Ok(())
}

/// C5: `rm1-llm web TEXT [OUT.png]`: open TEXT (an address or a search) as the panel would, time
/// the renderer and the decoding, optionally save the screen.
fn cmd_web(cfg: Config, args: &[String]) -> Res {
    let Some(text) = args.first() else { usage() };
    if cfg.web.url.is_empty() {
        return Err("set [web] url in config.toml".into());
    }
    let job = rm1_llm::web::Job::Open { q: text.clone(), w: 1392, h: 1786 };
    let t0 = Instant::now();
    match rm1_llm::web::run(&cfg.web, &job, &Cancel::new()) {
        rm1_llm::web::Outcome::Page(p) => {
            println!("{} · {} · screen {} ({}x{}){}", p.title, p.url, p.n, p.img.w, p.img.h, if p.more { ", more below" } else { "" });
            eprintln!("[fetched and decoded in {:?}]", t0.elapsed());
            if let Some(out) = args.get(1) {
                let g4: Vec<u8> = p.img.grey.iter().map(|v| v / 17).collect();
                std::fs::write(out, rm1_llm::capture::encode_png4(&g4, p.img.w, p.img.h)?).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        o => Err(format!("{o:?}")),
    }
}

/// C7: `rm1-llm svg IN.svg OUT.png [W H]`: render a drawing as the panel would, and time it.
fn cmd_svg(cfg: Config, args: &[String]) -> Res {
    let (Some(input), Some(out)) = (args.first(), args.get(1)) else { usage() };
    let (w, h) = (args.get(2).and_then(|v| v.parse().ok()).unwrap_or(1324), args.get(3).and_then(|v| v.parse().ok()).unwrap_or(800));
    let svg = std::fs::read_to_string(input).map_err(|e| format!("{input}: {e}"))?;
    let font = std::fs::read(&cfg.ui.font_path).map_err(|e| format!("font {}: {e}", cfg.ui.font_path))?;
    let math = std::fs::read(&cfg.ui.fallback_font_path).unwrap_or_default();
    let t0 = Instant::now();
    let grey = rm1_llm::drawing::render(&svg, &[&font, &math], w, h)?;
    let t1 = t0.elapsed();
    let png = rm1_llm::capture::encode_png4(&grey.iter().map(|v| v >> 4).collect::<Vec<_>>(), w, h)?;
    std::fs::write(out, png).map_err(|e| format!("{out}: {e}"))?;
    eprintln!("rendered {w}x{h} in {t1:?}");
    Ok(())
}

/// C12: `rm1-llm mac [--local] [SECONDS] [OUT.png]`: take frames from the Mac service (or with
/// --local, the Mac Plus emulator, MAC-12) as the tablet does, for SECONDS (default 10); print
/// each one's size and time, and the rate (MAC-10).
fn cmd_mac(cfg: Config, args: &[String]) -> Res {
    use rm1_llm::mac::{Event, proto::Client, screen::MacScreen};
    let local = args.first().is_some_and(|a| a == "--local");
    let args = &args[usize::from(local)..];
    let secs: f32 = args.first().and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let (t0, cancel) = (Instant::now(), Cancel::new());
    // A frame, or None when nothing came for a while (the Mac is still).
    let mut next: Box<dyn FnMut(u64) -> Result<Option<rm1_llm::mac::Frame>, String>> = if local {
        let (tx, rx) = mpsc::channel();
        let local = LocalMac::start(0, &cfg.mac, &Net::new(cfg.wifi.clone()), &tx);
        Box::new(move |_| {
            let _keep_it_running = &local;
            loop {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(Msg::Mac(_, Event::Frame(f))) => return Ok(Some(f)),
                    Ok(Msg::Mac(_, Event::Failed(e))) => return Err(e),
                    Ok(_) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => return Ok(None),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err("the Mac Plus stopped".into()),
                }
            }
        })
    } else {
        let client = Client::new(&cfg.mac).map_err(|e| format!("[mac] url: {e}"))?;
        let c = cancel.clone();
        Box::new(move |seq| client.frame(seq, &c).map(Some))
    };
    let (mut seq, mut n, mut bytes, mut screen) = (0, 0u32, 0usize, None::<MacScreen>);
    while t0.elapsed().as_secs_f32() < secs {
        let t = Instant::now();
        let Some(f) = next(seq)? else { continue };
        seq = f.seq;
        if f.size != (0, 0) && screen.as_ref().map(MacScreen::size) != Some(f.size) {
            screen = Some(MacScreen::new(f.size));
        }
        match (&f.patch, screen.as_mut()) {
            (Some(p), Some(s)) => {
                n += 1;
                bytes += p.bits.len();
                s.apply(p);
                println!("{:>7.3}s  seq {seq}  {}×{} at ({}, {})  {} bytes  {:?}", t0.elapsed().as_secs_f32(), p.rect.w, p.rect.h, p.rect.x, p.rect.y, p.bits.len(), t.elapsed());
            }
            _ => println!("{:>7.3}s  seq {seq}  {:?} {:?}", t0.elapsed().as_secs_f32(), f.state, f.msg),
        }
    }
    cancel.cancel();
    drop(next);
    let secs = t0.elapsed().as_secs_f32();
    eprintln!("{n} frames in {secs:.1} s ({:.1}/s), {bytes} bytes", n as f32 / secs);
    if let (Some(out), Some(s)) = (args.get(1), &screen) {
        let (w, h) = s.size();
        let g4: Vec<u8> = s.grey(rm1_llm::panel::Rect { x: 0, y: 0, w, h }, 1).iter().map(|v| v / 17).collect();
        std::fs::write(out, capture::encode_png4(&g4, w, h)?).map_err(|e| format!("{out}: {e}"))?;
        eprintln!("wrote {out}");
    }
    Ok(())
}

// --- ask ------------------------------------------------------------------------------------

fn cmd_ask(cfg: Config, args: &[String]) -> Res {
    let path = positional(args).first().map(|s| s.to_string()).unwrap_or_else(|| usage());
    let png = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let t0 = Instant::now();
    let mut first: Option<Duration> = None;
    let mut thinking = false;
    let mut result = Ok(());
    llm::run(&cfg, &llm::Request::first(&cfg.first_question(), Image::Png(png)), &Cancel::new(), &mut |ev| match ev {
        LlmEvent::Thinking => {
            if !thinking {
                eprintln!("[thinking… {:?}]", t0.elapsed());
                thinking = true;
            }
        }
        LlmEvent::Text(t) => {
            first.get_or_insert(t0.elapsed());
            print!("{t}");
            let _ = std::io::stdout().flush();
        }
        LlmEvent::Truncated => print!("…"),
        LlmEvent::Network(n) => eprintln!("[{n}]"),
        LlmEvent::LookingUp(w) => eprintln!("[Wikipedia: {w} {:?}]", t0.elapsed()),
        LlmEvent::Done => println!(),
        LlmEvent::Error(e) => result = Err(e),
    });
    eprintln!("[first answer token {:?}, total {:?}]", first, t0.elapsed());
    result
}

// --- show -----------------------------------------------------------------------------------

fn load_panel(cfg: &Config, width: u32, height: u32) -> Result<Panel, String> {
    let font = std::fs::read(&cfg.ui.font_path).map_err(|e| format!("font {}: {e}", cfg.ui.font_path))?;
    let panel = Panel::new(font, cfg.ui.font_size, cfg.ui.margin_px, width, height)?;
    match std::fs::read(&cfg.ui.fallback_font_path) {
        Ok(fb) => panel.with_fallback(fb),
        Err(e) => {
            eprintln!("rm1-llm: no fallback font {}: {e} (maths symbols will show as boxes)", cfg.ui.fallback_font_path);
            Ok(panel)
        }
    }
}

/// UI-8: draw the panel with given text, wait, restore. No input handling (safe to run
/// over SSH while xochitl runs).
fn cmd_show(cfg: Config, args: &[String]) -> Res {
    let arg = positional(args).first().map(|s| s.to_string()).unwrap_or_else(|| usage());
    let text = if arg == "-" {
        std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?
    } else {
        arg
    };
    let secs: u64 = flag(args, "--seconds").and_then(|s| s.parse().ok()).unwrap_or(10);
    let mut fb = Fb::open("/dev/fb0").map_err(|e| format!("/dev/fb0: {e}"))?;
    let (w, h) = fb.size();
    let panel = load_panel(&cfg, w, h)?;
    let body = rm1_llm::text::clean_markdown(&text);
    let lines = rm1_llm::text::wrap(&body, panel.text_width(), &|s| panel.measure(s));
    let pages = rm1_llm::text::paginate(&lines, panel.lines_per_page());
    let status = if pages.len() > 1 { format!("page 1/{}", pages.len()) } else { String::new() };
    let r = panel.rect;
    let saved = fb.read_rect(r);
    let t0 = Instant::now();
    let img = panel.render(&View { status, lines: pages[0].clone(), ..View::default() });
    let t_render = t0.elapsed();
    fb.write_rect(r, &rm1_llm::app::gray_to_rgb565(&img));
    fb.refresh(r, false);
    eprintln!("drawn: render {:?}, total {:?}; restoring in {secs} s", t_render, t0.elapsed());
    install_signals();
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until && !SHUTDOWN.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    fb.write_rect(r, &saved);
    fb.refresh(rm1_llm::panel::Rect { x: 0, y: 0, w, h }, true);
    eprintln!("restored");
    Ok(())
}

// --- spike-pan (conversation.md C0: measure page-view redraw) -----------------------------

/// Simulates dragging a zoomed page view in the top half with several waveforms, timing
/// render, copy and panel refresh (waited for). Restores the screen at the end.
fn cmd_spike_pan() -> Res {
    use rm1_llm::viewer::snapshot_gray;
    let mut fb = Fb::open("/dev/fb0").map_err(|e| format!("/dev/fb0: {e}"))?;
    let (w, h) = fb.size();
    let full = rm1_llm::panel::Rect { x: 0, y: 0, w, h };
    let saved = fb.read_rect(full);
    let t = Instant::now();
    let (raw, geom) = fb.capture();
    let page = snapshot_gray(&raw, &geom);
    eprintln!("snapshot → grey {:?}", t.elapsed());
    let view = rm1_llm::panel::Rect { x: 0, y: 0, w, h: h / 2 };
    // Run, then always restore the screen, even on error.
    let result = spike_pan_run(&mut fb, &page, w, h, view);
    fb.write_rect(full, &saved);
    fb.refresh(full, true);
    eprintln!("restored");
    result
}

fn spike_pan_run(fb: &mut Fb, page: &[u8], w: u32, h: u32, view: rm1_llm::panel::Rect) -> Res {
    use rm1_llm::device::{WAVEFORM_A2, WAVEFORM_DU, WAVEFORM_GC16, WAVEFORM_GC16_FAST};
    use rm1_llm::viewer::{ViewPos, render};
    for (name, wave) in [("A2", WAVEFORM_A2), ("DU", WAVEFORM_DU), ("GC16_FAST", WAVEFORM_GC16_FAST), ("GC16", WAVEFORM_GC16)] {
        for zoom in [1.0f32, 2.0] {
            let (mut tr, mut tc, mut tf) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
            let frames = 8;
            for i in 0..frames {
                let pos = ViewPos { zoom, cx: 702.0, cy: 300.0 + i as f32 * 60.0 }.clamped(w, h, view.w, view.h);
                let t = Instant::now();
                let img = render(page, w, h, pos, view.w, view.h);
                tr += t.elapsed();
                let t = Instant::now();
                fb.write_rect(view, &rm1_llm::app::gray_to_rgb565(&img));
                tc += t.elapsed();
                let t = Instant::now();
                let m = fb.send_update_wave(view, false, wave).map_err(|e| e.to_string())?;
                fb.wait_update(m).map_err(|e| e.to_string())?;
                tf += t.elapsed();
            }
            let n = frames as u32;
            eprintln!("{name:9} zoom {zoom}: render {:?}  copy {:?}  refresh {:?}  per frame", tr / n, tc / n, tf / n);
        }
        let t = Instant::now();
        let m = fb.send_update_wave(view, false, WAVEFORM_GC16).map_err(|e| e.to_string())?;
        fb.wait_update(m).map_err(|e| e.to_string())?;
        eprintln!("{name:9} then clean GC16 of the page view: {:?}", t.elapsed());
    }
    Ok(())
}

// --- devices --------------------------------------------------------------------------------

fn cmd_devices(cfg: Config, args: &[String]) -> Res {
    let check = args.iter().any(|a| a == "--check-grab");
    let mut missing = false;
    for (role, name) in [("pen", &cfg.input.pen_name), ("touch", &cfg.input.touch_name), ("buttons", &cfg.input.buttons_name)] {
        match device::find_device(name) {
            Ok(path) => {
                let mut line = format!("{role:8} {path:20} {name}");
                if check {
                    let d = EvDev::open(&path).map_err(|e| format!("{path}: {e}"))?;
                    match d.grab(true) {
                        Ok(()) => {
                            let _ = d.grab(false);
                            line.push_str("  grab: free");
                        }
                        Err(e) => line.push_str(&format!("  grab: HELD ({e})")),
                    }
                }
                println!("{line}");
            }
            Err(e) => {
                println!("{role:8} MISSING: {e}");
                missing |= role != "pen";
            }
        }
    }
    if missing { Err("required input device missing".into()) } else { Ok(()) }
}

// --- run (daemon) ---------------------------------------------------------------------------

enum Msg {
    Touch(Vec<touch::Contact>),
    Pen(ink::PenFrame),
    Key(u16, bool),
    Llm(u64, LlmEvent),
    Wiki(u64, rm1_llm::reader::Outcome),
    Web(u64, rm1_llm::web::Outcome),
    Mac(u64, rm1_llm::mac::Event),
}

/// Wi-Fi on demand (specs/wifi.md), shared by the job threads and the main loop.
#[derive(Clone)]
struct Net {
    cfg: config::Wifi,
    policy: Arc<Mutex<rm1_llm::wifi::Policy>>,
}

/// Ends a network job when dropped (answered, failed or cancelled).
struct NetJob(Net);

impl Drop for NetJob {
    fn drop(&mut self) {
        self.0.policy.lock().unwrap().finish(Instant::now());
    }
}

/// The radio as NetworkManager sees it; None if that can't be told (then it's left alone).
fn radio_enabled() -> Option<bool> {
    let out = std::process::Command::new("nmcli").args(["-t", "-f", "WIFI", "radio"]).output().ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    }
}

fn set_radio(on: bool) {
    let r = std::process::Command::new("nmcli").args(["radio", "wifi", if on { "on" } else { "off" }]).status();
    eprintln!("rm1-llm: Wi-Fi {} ({r:?})", if on { "on" } else { "off" });
}

impl Net {
    fn new(cfg: config::Wifi) -> Net {
        let idle = Duration::from_secs_f32(cfg.off_after_s.max(10.0));
        Net { cfg, policy: Arc::new(Mutex::new(rm1_llm::wifi::Policy::new(idle))) }
    }

    /// NET-1, NET-2: before a job that talks to `url`: switch Wi-Fi on if it's off, and if the app
    /// switched it on, wait until the server takes a connection. `status` is told while waiting.
    fn up(&self, url: &str, status: &dyn Fn(&str)) -> (NetJob, Result<(), String>) {
        if !self.cfg.on_demand {
            self.policy.lock().unwrap().start(true);
            return (NetJob(self.clone()), Ok(()));
        }
        let enabled = radio_enabled();
        let (switch_on, ours) = {
            let mut p = self.policy.lock().unwrap();
            (p.start(enabled.unwrap_or(true)), p.switched_on_by_us())
        };
        let job = NetJob(self.clone());
        if switch_on {
            set_radio(true);
        }
        if !ours {
            return (job, Ok(()));
        }
        let Ok(u) = rm1_llm::http::Url::parse(url) else { return (job, Ok(())) };
        let t0 = Instant::now();
        let deadline = t0 + Duration::from_secs_f32(self.cfg.wait_s.max(1.0));
        let mut told = false;
        loop {
            use std::net::ToSocketAddrs;
            let addr = (u.host.as_str(), u.port).to_socket_addrs().ok().and_then(|mut a| a.next());
            if let Some(a) = addr && std::net::TcpStream::connect_timeout(&a, Duration::from_secs(1)).is_ok() {
                if told {
                    eprintln!("rm1-llm: network up after {:?}", t0.elapsed());
                }
                return (job, Ok(()));
            }
            if Instant::now() >= deadline {
                return (job, Err(format!("Wi-Fi: couldn't reach {} in {:.0} s", u.host, self.cfg.wait_s)));
            }
            if !told {
                status("Turning on Wi-Fi…");
                told = true;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// NET-3: called from the main loop.
    fn tick(&self, now: Instant) {
        if self.policy.lock().unwrap().tick(now) {
            set_radio(false);
        }
    }
}

struct RealPlatform {
    cfg: Config,
    net: Net,
    tx: Sender<Msg>,
    touch: EvDev,
    keys: EvDev,
    pen: Option<EvDev>,
    cancels: HashMap<u64, Cancel>,
    /// The network Mac, while it's up.
    mac: Option<MacLink>,
    /// The Mac Plus, running or frozen (MAC-20), and whether a visit to it is on.
    local: Option<LocalMac>,
    local_on: bool,
}

/// C12: while the Mac is up, its frame thread (stopped with `cancel`) and its input thread
/// (which ends when `input` is dropped, after sending what's queued).
struct MacLink {
    cancel: Cancel,
    input: Sender<Vec<rm1_llm::mac::Input>>,
}

/// C12 (MAC-3): frames, one long poll after another, until cancelled. Holds Wi-Fi on (NET-1)
/// for as long as the Mac is up; after a failure, says so and tries again every 2 s.
fn mac_frames(id: u64, cfg: &config::Mac, net: &Net, tx: &Sender<Msg>, cancel: &Cancel) {
    use rm1_llm::mac::{Event, proto::Client};
    let send = |ev: Event| tx.send(Msg::Mac(id, ev)).is_ok();
    let (_job, up) = net.up(&cfg.url, &|s| {
        send(Event::Status(s.into()));
    });
    if let Err(e) = up {
        send(Event::Failed(e));
        return;
    }
    let client = match Client::new(cfg) {
        Ok(c) => c,
        Err(e) => {
            send(Event::Failed(e));
            return;
        }
    };
    let mut seq = 0;
    while !cancel.is_cancelled() {
        match client.frame(seq, cancel) {
            Ok(f) => {
                seq = f.seq;
                if !send(Event::Frame(f)) {
                    return;
                }
            }
            Err(_) if cancel.is_cancelled() => return,
            Err(e) => {
                eprintln!("rm1-llm: {e}");
                if !send(Event::Failed(e)) {
                    return;
                }
                seq = 0; // the next answer is a whole screen
                for _ in 0..20 {
                    if cancel.is_cancelled() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
}

/// C12 (MAC-5, MAC-6): input, sent in order; whatever queued up while a request was out goes
/// in the next one, pointer moves merged.
fn mac_input(cfg: &config::Mac, rx: Receiver<Vec<rm1_llm::mac::Input>>) {
    use rm1_llm::mac::proto::{Client, coalesce};
    let Ok(client) = Client::new(cfg) else { return };
    let cancel = Cancel::new();
    while let Ok(first) = rx.recv() {
        let batch = coalesce(first.into_iter().chain(rx.try_iter().flatten()));
        for part in batch.chunks(200) {
            if let Err(e) = client.send(part, &cancel) {
                eprintln!("rm1-llm: {e}");
            }
        }
    }
}

/// C12 (MAC-12, MAC-20): the Mac Plus on the tablet, `rm1-minivmac` as a child process
/// (frames on its stdout, input on its stdin), kept between visits: when a visit ends it is
/// frozen (SIGSTOP: no CPU, its memory kept) and lets go of Wi-Fi; the next visit thaws it
/// where it was. It stops for good when dropped (its stdin closes and it turns off; killed if it
/// hasn't 3 s later), or when the app goes. With library disks (MAC-16), Wi-Fi is held on while
/// it runs; if their server can't be reached it starts without them.
struct LocalMac {
    /// 0 until started.
    pid: Arc<std::sync::atomic::AtomicU32>,
    /// The visit its frames are for.
    id: Arc<AtomicU64>,
    input: Sender<Vec<rm1_llm::mac::Input>>,
    /// Running or starting (false once it has stopped: the next visit starts a new one).
    alive: Arc<AtomicBool>,
    frozen: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    wifi: Arc<Mutex<Option<NetJob>>>,
    net: Net,
    cfg: config::Mac,
    tx: Sender<Msg>,
}

impl LocalMac {
    fn start(id: u64, cfg: &config::Mac, net: &Net, tx: &Sender<Msg>) -> LocalMac {
        let (input, rx) = mpsc::channel();
        let m = LocalMac {
            pid: Default::default(),
            id: Arc::new(AtomicU64::new(id)),
            input,
            alive: Arc::new(AtomicBool::new(true)),
            frozen: Default::default(),
            stopping: Default::default(),
            wifi: Default::default(),
            net: net.clone(),
            cfg: cfg.clone(),
            tx: tx.clone(),
        };
        let run = m.parts();
        std::thread::spawn(move || run.run(rx));
        m
    }

    fn parts(&self) -> LocalRun {
        LocalRun {
            pid: self.pid.clone(),
            id: self.id.clone(),
            alive: self.alive.clone(),
            frozen: self.frozen.clone(),
            stopping: self.stopping.clone(),
            wifi: self.wifi.clone(),
            net: self.net.clone(),
            cfg: self.cfg.clone(),
            tx: self.tx.clone(),
        }
    }

    fn signal(&self, sig: libc::c_int) {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            unsafe { libc::kill(pid as libc::pid_t, sig) };
        }
    }

    /// MAC-20: the visit is over: freeze it, let go of Wi-Fi.
    fn freeze(&self) {
        self.frozen.store(true, Ordering::SeqCst);
        self.signal(libc::SIGSTOP);
        self.wifi.lock().unwrap().take();
        eprintln!("rm1-llm: Mac Plus frozen");
    }

    /// MAC-20: a new visit: Wi-Fi back for the library disks, then on from where it was, the
    /// whole screen sent again.
    fn thaw(&self, id: u64) {
        self.id.store(id, Ordering::SeqCst);
        let run = self.parts();
        let input = self.input.clone();
        let pid = self.pid.clone();
        std::thread::spawn(move || {
            if let Err(e) = run.wifi_up() {
                eprintln!("rm1-llm: Mac Plus thawed without Wi-Fi: {e}");
            }
            run.frozen.store(false, Ordering::SeqCst);
            let p = pid.load(Ordering::SeqCst);
            if p != 0 {
                unsafe { libc::kill(p as libc::pid_t, libc::SIGCONT) };
            }
            let _ = input.send(vec![rm1_llm::mac::Input::Refresh]);
            eprintln!("rm1-llm: Mac Plus thawed");
        });
    }
}

impl Drop for LocalMac {
    fn drop(&mut self) {
        // Its stdin closes when `input` goes (after this): it must be running to see that.
        self.stopping.store(true, Ordering::SeqCst);
        self.signal(libc::SIGCONT);
    }
}

/// What `LocalMac`'s threads share with it.
struct LocalRun {
    pid: Arc<std::sync::atomic::AtomicU32>,
    id: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    frozen: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    wifi: Arc<Mutex<Option<NetJob>>>,
    net: Net,
    cfg: config::Mac,
    tx: Sender<Msg>,
}

impl LocalRun {
    fn send(&self, ev: rm1_llm::mac::Event) -> bool {
        self.tx.send(Msg::Mac(self.id.load(Ordering::SeqCst), ev)).is_ok()
    }

    /// Wi-Fi on for the library disks (NET-1), held until frozen; Ok if there are none.
    fn wifi_up(&self) -> Result<(), String> {
        if self.cfg.disks_url.is_empty() {
            return Ok(());
        }
        let (job, up) = self.net.up(&self.cfg.disks_url, &|s| {
            self.send(rm1_llm::mac::Event::Status(s.into()));
        });
        if !self.frozen.load(Ordering::SeqCst) {
            *self.wifi.lock().unwrap() = Some(job);
        }
        up
    }

    fn run(self, rx: Receiver<Vec<rm1_llm::mac::Input>>) {
        use rm1_llm::mac::{Event, State, proto};
        use std::io::Write as _;
        use std::process::{Command, Stdio};
        let mut args = vec!["--dir".to_string(), self.cfg.dir.clone(), "--speed".into(), self.cfg.speed.to_string()];
        match self.wifi_up() {
            Ok(()) if !self.cfg.disks_url.is_empty() => args.extend(["--disks-url".to_string(), self.cfg.disks_url.clone()]),
            Ok(()) => {}
            Err(e) => eprintln!("rm1-llm: Mac Plus without its library disks: {e}"),
        }
        let spawned = Command::new(&self.cfg.emulator).args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                self.alive.store(false, Ordering::SeqCst);
                self.send(Event::Failed(format!("Mac Plus: {}: {e}", self.cfg.emulator)));
                return;
            }
        };
        self.pid.store(child.id(), Ordering::SeqCst);
        if self.frozen.load(Ordering::SeqCst) {
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGSTOP) };
        }
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return };
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let batch = proto::coalesce(first.into_iter().chain(rx.try_iter().flatten()));
                for line in proto::lines(&batch) {
                    if writeln!(stdin, "{line}").and_then(|()| stdin.flush()).is_err() {
                        return;
                    }
                }
            }
        });
        // The reaper: waits for it to end; once it should stop, gives it 3 s.
        let (alive, stopping) = (self.alive.clone(), self.stopping.clone());
        std::thread::spawn(move || {
            let mut left = 30;
            loop {
                if !matches!(child.try_wait(), Ok(None)) {
                    alive.store(false, Ordering::SeqCst);
                    return;
                }
                if stopping.load(Ordering::SeqCst) {
                    if left == 0 {
                        eprintln!("rm1-llm: rm1-minivmac didn't stop: killing it");
                        let _ = child.kill();
                        let _ = child.wait();
                        alive.store(false, Ordering::SeqCst);
                        return;
                    }
                    left -= 1;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let mut r = std::io::BufReader::new(stdout);
        let mut last = State::Starting;
        let why = loop {
            match proto::read_frame(&mut r) {
                Ok(Some(f)) => {
                    last = f.state;
                    if !self.send(Event::Frame(f)) {
                        return;
                    }
                }
                // An error frame said why already.
                Ok(None) if last == State::Error => break None,
                Ok(None) => break Some("The Mac Plus stopped".to_string()),
                Err(e) => break Some(e),
            }
        };
        self.alive.store(false, Ordering::SeqCst);
        if let Some(why) = why
            && !self.stopping.load(Ordering::SeqCst)
        {
            eprintln!("rm1-llm: {why}");
            self.send(Event::Failed(why));
        }
    }
}

impl Platform for RealPlatform {
    fn grab_keys_and_pen(&mut self, on: bool) {
        if let Err(e) = self.keys.grab(on) {
            eprintln!("grab buttons {on}: {e}");
        }
        if let Some(p) = &self.pen {
            if let Err(e) = p.grab(on) {
                eprintln!("grab pen {on}: {e}");
            }
        }
    }

    /// IN-11: let go of the pen for a moment and tell xochitl the reader is active.
    fn keep_awake(&mut self) {
        let Some(p) = &self.pen else { return };
        PEN_MUTED_UNTIL_MS.store(unix_ms() + 300, Ordering::SeqCst);
        let _ = p.grab(false);
        let r = p.inject_pen_presence();
        if let Err(e) = p.grab(true) {
            eprintln!("grab pen again: {e}");
        }
        match r {
            Ok(()) => eprintln!("rm1-llm: keep-awake nudge for xochitl"),
            Err(e) => eprintln!("keep awake: {e}"),
        }
    }

    fn mac(&mut self, cmd: rm1_llm::mac::Cmd) {
        use rm1_llm::mac::Cmd;
        match cmd {
            Cmd::Start(id, source) => {
                self.mac(Cmd::Stop);
                let cancel = Cancel::new();
                let (input, rx) = mpsc::channel();
                let (cfg, tx, c) = (self.cfg.mac.clone(), self.tx.clone(), cancel.clone());
                match source {
                    rm1_llm::mac::Source::Network => {
                        let net = self.net.clone();
                        std::thread::spawn(move || mac_frames(id, &cfg, &net, &tx, &c));
                        let cfg = self.cfg.mac.clone();
                        std::thread::spawn(move || mac_input(&cfg, rx));
                    }
                    rm1_llm::mac::Source::Local => {
                        // MAC-20: the frozen one where it was, else a new one.
                        match self.local.as_ref().filter(|m| m.alive.load(Ordering::SeqCst)) {
                            Some(m) => m.thaw(id),
                            None => self.local = Some(LocalMac::start(id, &cfg, &self.net, &tx)),
                        }
                        self.local_on = true;
                        return;
                    }
                }
                self.mac = Some(MacLink { cancel, input });
            }
            Cmd::Input(ev) => {
                if self.local_on {
                    if let Some(m) = &self.local {
                        let _ = m.input.send(ev);
                    }
                } else if let Some(l) = &self.mac {
                    let _ = l.input.send(ev);
                }
            }
            Cmd::Stop => {
                if let Some(l) = self.mac.take() {
                    l.cancel.cancel();
                }
                if std::mem::take(&mut self.local_on)
                    && let Some(m) = &self.local
                {
                    m.freeze();
                }
            }
        }
    }

    fn grab_touch(&mut self, on: bool) {
        if let Err(e) = self.touch.grab(on) {
            eprintln!("grab touch {on}: {e}");
        }
    }

    /// C6: Wikipedia work in its own thread (plain HTTP to kiwix-serve, then image decoding).
    fn wiki(&mut self, id: u64, job: rm1_llm::reader::Job) {
        use rm1_llm::reader::{Job, Outcome};
        let cfg = self.cfg.wikipedia.clone();
        let tx = self.tx.clone();
        let net = self.net.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let (_job, up) = net.up(&cfg.url, &|_| {});
            if let Err(e) = up {
                let _ = tx.send(Msg::Wiki(id, Outcome::Failed(e)));
                return;
            }
            let Some(mut w) = rm1_llm::wiki::Wiki::new(&cfg) else {
                let _ = tx.send(Msg::Wiki(id, Outcome::Failed("Wikipedia isn't set up ([wikipedia] url)".into())));
                return;
            };
            let cancel = Cancel::new();
            let out = match &job {
                Job::Find(q) => w.find(q, 8, &cancel).map(Outcome::Hits),
                Job::Read { path, title } => w.read(path, title, cfg.read_chars, cfg.read_images, &cancel).map(Outcome::Article),
            };
            let out = out.unwrap_or_else(|e| Outcome::Failed(format!("Wikipedia: {e}")));
            eprintln!("[{id}] Wikipedia {job:?} in {:?}", t0.elapsed());
            let _ = tx.send(Msg::Wiki(id, out));
        });
    }

    /// C5: web renderer work in its own thread (plain HTTP, then PNG decoding).
    fn web(&mut self, id: u64, job: rm1_llm::web::Job) {
        let cfg = self.cfg.web.clone();
        let tx = self.tx.clone();
        let net = self.net.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let (_job, up) = net.up(&cfg.url, &|_| {});
            let out = match up {
                Ok(()) => rm1_llm::web::run(&cfg, &job, &Cancel::new()),
                Err(e) => rm1_llm::web::Outcome::Failed(e),
            };
            let what = match &out {
                rm1_llm::web::Outcome::Page(p) => format!("screen {} of {:?} ({}x{})", p.n, p.url, p.img.w, p.img.h),
                o => format!("{o:?}"),
            };
            eprintln!("[{id}] web {} → {what} in {:?}", rm1_llm::web::path(&job).split('?').next().unwrap_or(""), t0.elapsed());
            let _ = tx.send(Msg::Web(id, out));
        });
    }

    /// WEB-12: one line per address ("count<TAB>address"), next to the config.
    fn web_history(&mut self) -> rm1_llm::web::History {
        let p = &self.cfg.web.history;
        if p.is_empty() {
            return Vec::new();
        }
        rm1_llm::web::parse_history(&std::fs::read_to_string(p).unwrap_or_default())
    }

    fn save_web_history(&mut self, h: &rm1_llm::web::History) {
        let p = &self.cfg.web.history;
        if !p.is_empty() {
            let tmp = format!("{p}.tmp");
            if let Err(e) = std::fs::write(&tmp, rm1_llm::web::format_history(h)).and_then(|_| std::fs::rename(&tmp, p)) {
                eprintln!("web history {p}: {e}");
            }
        }
    }

    fn start_request(&mut self, id: u64, req: llm::Request) {
        let cfg = self.cfg.clone();
        let tx = self.tx.clone();
        let cancel = Cancel::new();
        self.cancels.insert(id, cancel.clone());
        let net = self.net.clone();
        std::thread::spawn(move || {
            // NET-1, NET-2: Wi-Fi first, so "Turning on Wi-Fi…" shows at once.
            let status = |s: &str| {
                let _ = tx.send(Msg::Llm(id, LlmEvent::Network(s.into())));
            };
            let url = if req.claude { &cfg.claude.url } else { &cfg.endpoint };
            let (_job, up) = net.up(url, &status); // CL-8
            if let Err(e) = up {
                let _ = tx.send(Msg::Llm(id, LlmEvent::Error(e)));
                return;
            }
            if cancel.is_cancelled() {
                return;
            }
            let t0 = Instant::now();
            let req = match req.encoded() {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Msg::Llm(id, LlmEvent::Error(format!("Capture failed: {e}"))));
                    return;
                }
            };
            // CAP-8: keep the newest message's images (the page, or a view and a question).
            let newest: Vec<&[u8]> = req.messages.last().into_iter().flat_map(|m| m.parts.iter()).filter_map(|p| match p {
                llm::Part::Image(Image::Png(png)) => Some(png.as_slice()),
                _ => None,
            }).collect();
            eprintln!("[{id}] {} message(s), {} image(s), newest {:?} bytes, encoded in {:?}",
                req.messages.len(), req.images().count(), newest.iter().map(|p| p.len()).collect::<Vec<_>>(), t0.elapsed());
            for png in &newest {
                save_capture(&cfg, png);
            }
            llm::run(&cfg, &req, &cancel, &mut |ev| {
                if matches!(ev, LlmEvent::Done | LlmEvent::Error(_)) {
                    eprintln!("[{id}] {ev:?} after {:?}", t0.elapsed());
                }
                let _ = tx.send(Msg::Llm(id, ev));
            });
        });
    }

    fn cancel_request(&mut self, id: u64) {
        if let Some(c) = self.cancels.remove(&id) {
            c.cancel();
        }
    }

    fn current_page(&mut self) -> Option<store::PageKey> {
        if self.cfg.conversations.dir.is_empty() {
            return None;
        }
        let t0 = Instant::now();
        // CV-15b: xochitl's journal says which document is open (0.1 s on the tablet).
        let journal = xochitl_journal();
        let key = store::current_page_from(std::path::Path::new(&self.cfg.conversations.xochitl_dir), &journal);
        match &key {
            Some(k) => eprintln!("rm1-llm: page {} of {} ({}) in {:?}", k.page + 1, k.doc, k.name, t0.elapsed()),
            None => eprintln!("rm1-llm: no open document ({:?}): not saving", store::journal_doc(&journal)),
        }
        key
    }

    fn load_image(&mut self, key: &store::PageKey, name: &str) -> Option<Vec<u8>> {
        if name.contains('/') || self.cfg.conversations.dir.is_empty() {
            return None;
        }
        std::fs::read(store::page_dir(std::path::Path::new(&self.cfg.conversations.dir), key).join(name)).ok()
    }

    fn load_conversation(&mut self, key: &store::PageKey) -> Option<store::Conversation> {
        let c = store::load(std::path::Path::new(&self.cfg.conversations.dir), key);
        if let Some(c) = &c {
            eprintln!("rm1-llm: {} earlier question(s) on this page", c.exchanges.len());
        }
        c
    }

    fn save_conversation(&mut self, key: &store::PageKey, conv: store::Conversation, images: Vec<(String, Image)>) {
        let root = std::path::PathBuf::from(&self.cfg.conversations.dir);
        let key = key.clone();
        std::thread::spawn(move || {
            let pngs: Result<Vec<(String, Vec<u8>)>, String> = images.into_iter().map(|(n, i)| i.png().map(|p| (n, p))).collect();
            let r = pngs.map_err(|e| e.to_string()).and_then(|p| store::save(&root, &key, &conv, &p).map_err(|e| e.to_string()));
            match r {
                Ok(()) => eprintln!("rm1-llm: saved {} question(s) for page {}", conv.exchanges.len(), key.page + 1),
                Err(e) => eprintln!("rm1-llm: saving the conversation failed: {e}"),
            }
        });
    }

    fn clear_conversation(&mut self, key: &store::PageKey) {
        match store::clear(std::path::Path::new(&self.cfg.conversations.dir), key) {
            Ok(()) => eprintln!("rm1-llm: deleted the saved questions for page {}", key.page + 1),
            Err(e) => eprintln!("rm1-llm: deleting failed: {e}"),
        }
    }

    fn mem_available_kb(&self) -> Option<u64> {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
        line.split_whitespace().nth(1)?.parse().ok()
    }

    fn now_unix(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
}

/// CAP-8: keep the last N captures for debugging.
fn save_capture(cfg: &Config, png: &[u8]) {
    if cfg.captures.keep == 0 {
        return;
    }
    let dir = std::path::Path::new(&cfg.captures.dir);
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Several images per request: number them so they sort in order and don't overwrite.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed) % 1000;
    let _ = std::fs::write(dir.join(format!("capture-{secs}-{n:03}.png")), png);
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut files: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "png")).collect();
        files.sort();
        while files.len() > cfg.captures.keep as usize {
            let _ = std::fs::remove_file(files.remove(0));
        }
    }
}

fn install_signals() {
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
}

/// What a reader thread turns its device's events into.
enum Reader {
    Touch(MtTracker),
    Pen(ink::PenTracker),
    Keys,
}

/// IN-11: the pen reader skips what it reads until this time (Unix ms): our own keep-awake
/// nudge, which would otherwise look like the pen coming near and leaving (the palm guard).
static PEN_MUTED_UNTIL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn spawn_reader(mut dev: EvDev, tx: Sender<Msg>, mut kind: Reader) {
    std::thread::spawn(move || {
        loop {
            let events = match dev.read() {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("input read failed: {e}");
                    return;
                }
            };
            if matches!(kind, Reader::Pen(_)) && unix_ms() < PEN_MUTED_UNTIL_MS.load(Ordering::SeqCst) {
                continue;
            }
            for (t, c, v) in events {
                let msg = match &mut kind {
                    Reader::Touch(mt) => mt.feed(t, c, v).map(Msg::Touch),
                    // Pen frames come at ~200 Hz; the app batches its refreshes.
                    Reader::Pen(pen) => pen.feed(t, c, v).map(Msg::Pen),
                    Reader::Keys => (t == touch::EV_KEY && v != 2).then_some(Msg::Key(c, v == 1)),
                };
                if let Some(m) = msg {
                    if tx.send(m).is_err() {
                        return;
                    }
                }
            }
        }
    });
}

fn run(cfg: Config) -> Res {
    let fb = Fb::open("/dev/fb0").map_err(|e| format!("/dev/fb0: {e}"))?;
    let (w, h) = fb.size();
    let panel = load_panel(&cfg, w, h)?;
    let open = |name: &str| -> Result<EvDev, String> {
        let p = device::find_device(name).map_err(|e| e.to_string())?;
        EvDev::open(&p).map_err(|e| format!("{p}: {e}"))
    };
    let touch_dev = open(&cfg.input.touch_name)?;
    let keys_dev = open(&cfg.input.buttons_name)?;
    let pen_dev = if cfg.input.grab_pen { open(&cfg.input.pen_name).ok() } else { None };
    let map = TouchMap {
        x_max: touch_dev.abs_max(touch::ABS_MT_POSITION_X).unwrap_or(767),
        y_max: touch_dev.abs_max(touch::ABS_MT_POSITION_Y).unwrap_or(1023),
        width: w,
        height: h,
    };
    eprintln!("rm1-llm: screen {w}x{h}, touch range {}x{}, endpoint {:?}", map.x_max, map.y_max, cfg.endpoint);
    // For the e2e harness, which taps the buttons.
    for (icon, r) in panel.status_buttons(&rm1_llm::panel::View { pen: true, question: true, ask: true, trash: true, max: Some(false), ..Default::default() }).into_iter().chain(panel.write_buttons()) {
        eprintln!("rm1-llm: button {icon:?} at {} {}", r.x + r.w / 2, panel.rect.y + r.y + r.h / 2);
    }
    let ia = panel.ink_area();
    eprintln!("rm1-llm: ink area {} {} {} {}", ia.x, panel.rect.y + ia.y, ia.w, ia.h);

    let (tx, rx) = mpsc::channel();
    spawn_reader(touch_dev.try_clone().map_err(|e| e.to_string())?, tx.clone(), Reader::Touch(MtTracker::new(map)));
    spawn_reader(keys_dev.try_clone().map_err(|e| e.to_string())?, tx.clone(), Reader::Keys);
    // CV-6..10: the pen writes questions, highlights the page view and is the palm signal.
    if let Some(p) = &pen_dev {
        let pen_map = ink::PenMap {
            x_max: p.abs_max(ink::ABS_X).unwrap_or(20967),
            y_max: p.abs_max(ink::ABS_Y).unwrap_or(15725),
            width: w,
            height: h,
        };
        eprintln!("rm1-llm: pen range {}x{}", pen_map.x_max, pen_map.y_max);
        spawn_reader(p.try_clone().map_err(|e| e.to_string())?, tx.clone(), Reader::Pen(ink::PenTracker::new(pen_map)));
    }
    install_signals();

    let settings = Settings {
        corner_px: cfg.input.corner_px,
        hold_s: cfg.input.hold_s,
        refresh_interval: Duration::from_millis(cfg.ui.refresh_interval_ms),
        panel_timeout: Duration::from_secs(cfg.ui.panel_timeout_s),
        read_wpm: cfg.ui.auto_scroll_wpm,
        scroll_lines: cfg.ui.scroll_lines,
        user_prompt: cfg.first_question(),
        model: cfg.model.clone(),
        wiki: !cfg.wikipedia.url.is_empty(),
        web: !cfg.web.url.is_empty(),
        claude_model: if cfg.claude.url.is_empty() { String::new() } else { cfg.claude.model.clone() },
        mac: cfg.mac.setup(),
    };
    let net = Net::new(cfg.wifi.clone());
    let platform = RealPlatform { cfg, net: net.clone(), tx, touch: touch_dev, keys: keys_dev, pen: pen_dev, cancels: HashMap::new(), mac: None, local: None, local_on: false };
    let mut app = App::new(fb, platform, panel, settings);
    let mut was_active = false;
    while !SHUTDOWN.load(Ordering::SeqCst) {
        let msg = rx.recv_timeout(app.tick_every());
        let now = Instant::now();
        match msg {
            Ok(Msg::Touch(c)) => app.on_touch(now, c),
            Ok(Msg::Key(code, down)) => app.on_key(now, code, down),
            Ok(Msg::Pen(f)) => app.on_pen(now, f),
            Ok(Msg::Llm(id, ev)) => app.on_llm(now, id, ev),
            Ok(Msg::Wiki(id, o)) => app.on_wiki(now, id, o),
            Ok(Msg::Web(id, o)) => app.on_web(now, id, o),
            Ok(Msg::Mac(id, ev)) => app.on_mac(now, id, ev),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        app.on_tick(now);
        net.tick(now);
        if app.is_active() != was_active {
            was_active = app.is_active();
            eprintln!("rm1-llm: panel {}", if was_active { "opened" } else { "closed" });
        }
    }
    app.dismiss();
    eprintln!("rm1-llm: exiting");
    Ok(())
}
