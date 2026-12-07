//! rm1-llm command line (specs/app.md). One binary, several modes:
//!
//!   rm1-llm [run]                         daemon: hot corners → capture → ask → panel
//!   rm1-llm capture OUT.png               screen → 4-bit grey PNG
//!   rm1-llm capture --from-raw DUMP --width W --height H --stride S OUT.png
//!   rm1-llm ask IN.png                    send a PNG, stream the answer to stdout
//!   rm1-llm show TEXT|- [--seconds N]     draw the panel with TEXT, restore after N s
//!   rm1-llm devices [--check-grab]        list input devices (and test grabbing)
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

fn usage() -> ! {
    eprintln!(
        "usage: rm1-llm [--config PATH] [run | capture OUT.png | capture --from-raw DUMP --width W \
         --height H --stride S OUT.png | ask IN.png | show TEXT|- [--seconds N] | devices [--check-grab] | wiki search|open|read TEXT | page | svg IN.svg OUT.png [W H]]"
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
        "page" => cmd_page(cfg),
        "svg" => cmd_svg(cfg, rest),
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
}

struct RealPlatform {
    cfg: Config,
    tx: Sender<Msg>,
    touch: EvDev,
    keys: EvDev,
    pen: Option<EvDev>,
    cancels: HashMap<u64, Cancel>,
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
        std::thread::spawn(move || {
            let t0 = Instant::now();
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

    fn start_request(&mut self, id: u64, req: llm::Request) {
        let cfg = self.cfg.clone();
        let tx = self.tx.clone();
        let cancel = Cancel::new();
        self.cancels.insert(id, cancel.clone());
        std::thread::spawn(move || {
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
    };
    let platform = RealPlatform { cfg, tx, touch: touch_dev, keys: keys_dev, pen: pen_dev, cancels: HashMap::new() };
    let mut app = App::new(fb, platform, panel, settings);
    let mut was_active = false;
    while !SHUTDOWN.load(Ordering::SeqCst) {
        let msg = rx.recv_timeout(Duration::from_millis(100));
        let now = Instant::now();
        match msg {
            Ok(Msg::Touch(c)) => app.on_touch(now, c),
            Ok(Msg::Key(code, down)) => app.on_key(now, code, down),
            Ok(Msg::Pen(f)) => app.on_pen(now, f),
            Ok(Msg::Llm(id, ev)) => app.on_llm(now, id, ev),
            Ok(Msg::Wiki(id, o)) => app.on_wiki(now, id, o),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        app.on_tick(now);
        if app.is_active() != was_active {
            was_active = app.is_active();
            eprintln!("rm1-llm: panel {}", if was_active { "opened" } else { "closed" });
        }
    }
    app.dismiss();
    eprintln!("rm1-llm: exiting");
    Ok(())
}
