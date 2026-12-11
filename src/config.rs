//! Config file (specs/app.md APP-3..5). TOML, every key optional, unknown keys rejected.

use serde::Deserialize;
use std::path::Path;

pub const DEFAULT_PATH: &str = "/home/root/rm1-llm/config.toml";

/// specs/llm-client.md LLM-16. Tuned on real pages with `tools/ask.py` (2026-12-06); the
/// "Marked: … Asked: …" line makes the model locate the circled words before answering, which
/// fixed handwriting next to a circle being read as a question about nearby text.
pub const DEFAULT_SYSTEM_PROMPT: &str = "You help someone reading a book or document on an e-ink \
tablet. You get a screenshot of the page they are reading. Ignore the reader app's own interface: \
the small round button in the top-left corner, zoom labels such as '1.2x', toolbars and page \
numbers; these are never marks.

The reader talks to you by writing on the page with a pen. First find their pen marks (circles, \
underlines, brackets, arrows) and read any handwritten words. Then:
- Handwriting next to or connected to a mark is a question about the marked thing. Answer that \
question directly. For example, 'who?' next to a circled name means 'who is this person?': say who \
they are and what they are known for. 'why?', 'example?', 'how?' work the same way.
- A mark without handwriting: explain exactly the marked part, using the rest of the page as \
context.
- Handwriting without a mark: answer it as a question about the page.
- Nothing marked or written: explain the subject of the page as a good tutor would: the key ideas, \
definitions, equations and figures, and why they matter.
Use your own knowledge, not only the page: names, history, background, examples.

Pen marks and handwriting are the reader's; printed text never is. A circle encloses printed \
words; handwriting is usually written beside or below the mark, outside it. Before answering, work \
out exactly which printed words are inside or under each mark.

If the reader marked something, start with one short line: 'Marked: \"<the printed words inside \
the mark>\".' If they also wrote something, continue that line with ' Asked: <the handwritten \
question, as a full question>.' For example: 'Marked: \"Peterson's\". Asked: who is Peterson?'. \
Leave out 'Asked' when nothing is written. Then answer.

Plain text only: no markdown, no LaTeX, no tables; write maths with Unicode symbols (∫, ², ≤, ∑). \
Keep it short enough to read on half a screen.";

pub const DEFAULT_USER_PROMPT: &str = "Help me understand this. Be concise.";

/// CV-7, CV-10b: added to the system prompt from the first follow-up question on (tested on Super
/// VL, 2026-12-06).
pub const DEFAULT_FOLLOW_UP_PROMPT: &str = "Follow-up questions: the reader may ask more about the same page. \
A follow-up may come with an image of the part of the page they are looking at (possibly zoomed in), \
where their NEW marks are drawn in grey; black ink on that image is from earlier. It usually comes \
with an image of their handwritten question. Start your answer with one line \
'Q: <their question as you read it, naming what the grey mark covers>', then answer.";

/// C7 (specs/drawings.md DRAW-2): added to the system prompt when drawings are on.
pub const DEFAULT_DRAWING_PROMPT: &str = "Drawings: besides plain text, the reader's screen can \
show ONE drawing with your answer. Draw only when the reader's question asks for one (a picture, \
diagram, graph, sketch, figure, timeline, \"draw\", \"show me\"); otherwise answer in text. When you \
draw, write it as SVG, from <svg to </svg>, after the Q line and before your text, which should \
refer to it. Rules:
- viewBox=\"0 0 1300 800\" and use all of it; white background; black and greys only (e-ink, no colour);
- lines at least 3 wide; text at least 30 high, sans-serif; make every box wide enough for its label;
- arrows: define <marker id=\"arrow\"> holding a filled triangle <path> and put \
marker-end=\"url(#arrow)\" on the lines;
- graphs: compute the points and draw a <polyline>; label the axes;
- simple and correct beats detailed; no images, no scripts, no external fonts.";

/// DRAW-12 (user, 2026-12-09): the first answer on a page is text only (drawings took long and
/// came for any figure on the page). Added to the system prompt of first questions.
pub const FIRST_TEXT_ONLY_PROMPT: &str = "Answer in text only, no SVG or other drawing code. If a \
structure helps, a short line such as A → B → C is enough. The reader can ask for a drawing in a \
follow-up.";

/// C7: was added to the first question when drawings are on (the system prompt alone made Super
/// VL draw on 1 of 4 test pages, this on 2, 2026-12-07). Not sent since DRAW-12; kept so old
/// configs still load.
pub const DEFAULT_DRAWING_ASK: &str = "Draw it if a picture helps.";

/// C4 (specs/wikipedia.md WIKI-2): added to the system prompt when lookups are on. Tried on Super
/// VL with fixture pages (`tools/spike_tools.py`, 2026-12-06): it looked up only the "who?" page.
pub const DEFAULT_WIKIPEDIA_PROMPT: &str = "You can look things up in an offline copy of Wikipedia \
with the tools search_wikipedia and open_article. Use them when you are not sure of a fact you need \
(who someone is, dates, names, details of a result) and the page doesn't say; don't use them for what \
the page itself explains or for well-known basics. At most two lookups, then answer.";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Base URL of an OpenAI-compatible API, e.g. `http://192.168.1.5:8000/v1`.
    /// Empty means "not configured": the panel says so instead of sending.
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
    pub system_prompt: String,
    pub user_prompt: String,
    /// Appended to the system prompt for follow-up questions (CV-7).
    pub follow_up_prompt: String,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub timeouts: Timeouts,
    pub request: Request,
    pub ui: Ui,
    pub input: Input,
    pub captures: Captures,
    pub conversations: Conversations,
    pub wikipedia: Wikipedia,
    pub drawing: DrawingCfg,
    pub web: Web,
    pub wifi: Wifi,
    pub claude: Claude,
    pub mac: Mac,
}

/// C5 (specs/web.md): the sandboxed page renderer on the homelab (tools/web/).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Web {
    /// e.g. `http://192.168.1.25:8091`. Empty: no web button.
    pub url: String,
    /// A page load, a tap that follows a link, or Back (the renderer waits for the page).
    pub timeout_s: f32,
    /// WEB-12: the addresses opened, for the shortcuts on the 🌐 writing page. Empty: none kept.
    pub history: String,
}

impl Default for Web {
    fn default() -> Self {
        Web { url: String::new(), timeout_s: 30.0, history: "/home/root/rm1-llm/web-history.txt".into() }
    }
}

/// C12 (specs/mac.md): a classic Mac, from the service on the homelab (tools/mac/), or the Mac
/// Plus emulator on the tablet (tools/minivmac/, MAC-12).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Mac {
    /// The network Mac, e.g. `http://192.168.1.25:8093`. Empty: none.
    pub url: String,
    /// MAC-12: the local emulator. Missing file or empty: none.
    pub emulator: String,
    /// MAC-14: its folder: `vMac.ROM` (a Mac Plus ROM) and disks `disk1.dsk`, `disk2.dsk`, …
    pub dir: String,
    /// MAC-12: its speed: 0 = a real Mac Plus, 1 = 2×, … 5 = 32×, 6 = as fast as it goes.
    pub speed: u8,
    /// MAC-17: open the Mac in landscape (the tablet turned a quarter left).
    pub landscape: bool,
    /// MAC-18: open the Mac at this zoom: 2, 3 or 4.
    pub zoom: u32,
    /// MAC-16: library disks, read-only over HTTP (tools/macdisk/), e.g.
    /// `http://192.168.1.25:8094`. Empty: none.
    pub disks_url: String,
    /// MAC-4: at least this long between fast updates of the Mac screen.
    pub fast_every_ms: u64,
    /// MAC-4: a clean refresh once the Mac has been still this long.
    pub clean_after_ms: u64,
    /// MAC-5: at most one pointer move this often while the pen hovers.
    pub move_every_ms: u64,
}

impl Default for Mac {
    fn default() -> Self {
        Mac {
            url: String::new(),
            emulator: "/home/root/rm1-llm/rm1-minivmac".into(),
            dir: "/home/root/rm1-llm/mac".into(),
            speed: 0,
            disks_url: String::new(),
            landscape: false,
            zoom: 2,
            fast_every_ms: 120,
            clean_after_ms: 3000,
            move_every_ms: 40,
        }
    }
}

impl Mac {
    /// Where a Mac can run, as found now; None: no Mac button.
    pub fn setup(&self) -> Option<crate::mac::Setup> {
        let file = |p: &str| !p.is_empty() && std::path::Path::new(p).is_file();
        self.setup_with(file(&self.emulator), file(&format!("{}/vMac.ROM", self.dir)))
    }

    /// MAC-12: the local Mac if its emulator is there; first if its ROM is there too (without
    /// one, it opens on a screen that says where the ROM goes). Then the network Mac.
    pub fn setup_with(&self, emulator: bool, rom: bool) -> Option<crate::mac::Setup> {
        use crate::mac::Source;
        let mut sources = Vec::new();
        if emulator && rom {
            sources.push(Source::Local);
        }
        if !self.url.is_empty() {
            sources.push(Source::Network);
        }
        if emulator && !rom {
            sources.push(Source::Local);
        }
        (!sources.is_empty()).then(|| crate::mac::Setup { tuning: self.tuning(), sources })
    }

    pub fn tuning(&self) -> crate::mac::Tuning {
        use std::time::Duration;
        crate::mac::Tuning {
            fast_every: Duration::from_millis(self.fast_every_ms),
            clean_after: Duration::from_millis(self.clean_after_ms),
            move_every: Duration::from_millis(self.move_every_ms),
            orientation: if self.landscape { crate::mac::Orientation::Landscape } else { crate::mac::Orientation::Portrait },
            zoom: self.zoom,
        }
    }
}

/// C11 (specs/claude.md): the Claude button's endpoint, the shim on the dev box.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Claude {
    /// e.g. `http://192.168.1.25:8092/v1`. Empty: no Claude button.
    pub url: String,
    /// The model name sent, and saved with the answer.
    pub model: String,
    /// CL-6: how long to wait for the answer (the shim gives up at 300 s and says so).
    pub timeout_s: f32,
}

impl Default for Claude {
    fn default() -> Self {
        Claude { url: String::new(), model: "claude".into(), timeout_s: 330.0 }
    }
}

/// Wi-Fi on demand (specs/wifi.md).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Wifi {
    /// NET-1: a request switches Wi-Fi on when it's off; NET-3: off again when quiet.
    pub on_demand: bool,
    /// NET-3: switched off after this long with no request (only if the app switched it on).
    pub off_after_s: f32,
    /// NET-2: how long a request waits for the server once Wi-Fi is switched on.
    pub wait_s: f32,
}

impl Default for Wifi {
    fn default() -> Self {
        Wifi { on_demand: true, off_after_s: 120.0, wait_s: 30.0 }
    }
}

/// C7 (specs/drawings.md): the model may add one SVG drawing to an answer.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DrawingCfg {
    pub enabled: bool,
    /// Added to the system prompt.
    pub prompt: String,
    /// Added to the first question (after `user_prompt`).
    pub ask: String,
    /// The token cap while drawings are on (if higher than `max_tokens`): thinking, the SVG and
    /// the text took 5,400–6,400 tokens on a page with a drawing (Super VL, 2026-12-07).
    pub max_tokens: u32,
}

impl Default for DrawingCfg {
    fn default() -> Self {
        DrawingCfg { enabled: true, prompt: DEFAULT_DRAWING_PROMPT.into(), ask: DEFAULT_DRAWING_ASK.into(), max_tokens: 8192 }
    }
}

/// C6 (WIKI-10): the system prompt for reading handwritten search words. Super VL, thinking off:
/// 0.7–1.2 s, read correctly on 4 of the user's notes (2026-12-07).
pub const READ_WORDS_PROMPT: &str = "The image is handwriting: words someone wants to look up in \
Wikipedia. Reply with only those words, as search terms (fix obvious spelling), nothing else. If it \
isn't readable, reply with a single ?.";

/// C5 (WEB-1): reading a handwritten web address or web search.
pub const READ_WEB_PROMPT: &str = "The image is handwriting: a web address, or words someone wants \
to search the web for. Reply with only that, nothing else: a web address exactly as written (lower \
case, no spaces), or the search words (fix obvious spelling). If it isn't readable, reply with a \
single ?.";

/// C5 (WEB-7): reading handwriting to type into a box on a web page.
pub const READ_TYPING_PROMPT: &str = "The image is handwriting: text someone wants to type into a \
box on a web page. Reply with only that text, as written (fix obvious spelling), nothing else. If \
it isn't readable, reply with a single ?.";

/// C12 (MAC-19): reading handwriting to type into the classic Mac.
pub const READ_MAC_PROMPT: &str = "The image is handwriting: text someone wants to type on a \
computer. Reply with only that text, exactly as written: keep its capitals, punctuation and line \
breaks, and fix only obvious slips of the pen. No quotes, no comments. If it isn't readable, \
reply with a single ?.";

impl Config {
    /// C6 (WIKI-10), C5 (WEB-1, WEB-7): this config for reading handwriting: no tools, no
    /// drawing, no thinking.
    pub fn for_reading_words(&self, purpose: crate::llm::ReadFor) -> Config {
        let mut c = self.clone();
        c.system_prompt = match purpose {
            crate::llm::ReadFor::Wiki => READ_WORDS_PROMPT,
            crate::llm::ReadFor::Web => READ_WEB_PROMPT,
            crate::llm::ReadFor::Typing => READ_TYPING_PROMPT,
            crate::llm::ReadFor::Mac => READ_MAC_PROMPT,
        }
        .into();
        c.follow_up_prompt.clear();
        c.drawing.enabled = false;
        c.wikipedia.url.clear();
        // MAC-19: a few lines of text for the Mac; a few words otherwise.
        c.max_tokens = Some(if purpose == crate::llm::ReadFor::Mac { 512 } else { 64 });
        c.temperature = Some(0.0);
        let kw = c.request.extra.entry("chat_template_kwargs").or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(t) = kw {
            t.insert("enable_thinking".into(), toml::Value::Boolean(false));
        }
        c
    }

    /// CL-1, CL-2: this config for a Claude request: the shim's endpoint and model, no
    /// Wikipedia tools, no vLLM-only options, a long wait (the shim sends keep-alives).
    pub fn for_claude(&self) -> Config {
        let mut c = self.clone();
        c.endpoint = self.claude.url.clone();
        c.model = self.claude.model.clone();
        c.wikipedia.url.clear();
        c.request.extra.clear();
        c.timeouts.first_token_s = self.claude.timeout_s;
        c.timeouts.stall_s = c.timeouts.stall_s.max(30.0);
        c
    }

    /// The first question's text: the user prompt (DRAW-12: no drawing nudge).
    pub fn first_question(&self) -> String {
        self.user_prompt.clone()
    }

    /// DRAW-12: a first question (no follow-up): no drawings, and say so.
    pub fn for_first_question(&self) -> Config {
        let mut c = self.clone();
        if c.drawing.enabled {
            c.drawing.enabled = false;
            c.system_prompt.push_str("\n\n");
            c.system_prompt.push_str(FIRST_TEXT_ONLY_PROMPT);
        }
        c
    }
}

/// C4 (specs/wikipedia.md): a kiwix-serve on the LAN the model can look things up in.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Wikipedia {
    /// e.g. `http://192.168.1.25:8090`. Empty: no lookups (the model isn't offered the tools).
    pub url: String,
    /// The book (`.zim` file name without `.zim`). Empty: the server's first book.
    pub book: String,
    /// Tool calls per answer; later calls are told to answer instead.
    pub max_lookups: u32,
    /// How much of an article the model reads.
    pub article_chars: usize,
    pub timeout_s: f32,
    /// LLM-13a: the model stream may go quiet this long while lookups are offered (vLLM holds
    /// back text it might parse as a tool call). Never shorter than `[timeouts] stall_s`.
    pub stall_s: f32,
    pub prompt: String,
    /// C6: reading an article on the tablet: how much text, and how many pictures.
    pub read_chars: usize,
    pub read_images: usize,
}

impl Default for Wikipedia {
    fn default() -> Self {
        Wikipedia {
            url: String::new(),
            book: String::new(),
            max_lookups: 2,
            article_chars: 4000,
            timeout_s: 10.0,
            stall_s: 120.0,
            prompt: DEFAULT_WIKIPEDIA_PROMPT.into(),
            read_chars: 60_000,
            read_images: 12,
        }
    }
}

/// CV-14, CV-15: where conversations are saved, and where xochitl keeps its documents
/// (read-only). An empty `dir` turns saving off.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Conversations {
    pub dir: String,
    pub xochitl_dir: String,
}

impl Default for Conversations {
    fn default() -> Self {
        Conversations {
            dir: "/home/root/rm1-llm/conversations".into(),
            xochitl_dir: "/home/root/.local/share/remarkable/xochitl".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Timeouts {
    pub connect_s: f32,
    pub first_token_s: f32,
    pub stall_s: f32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Request {
    /// Merged into the top level of the request body as-is (LLM-1a).
    pub extra: toml::Table,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Ui {
    pub font_path: String,
    pub font_size: f32,
    /// UI-14: for characters the main font lacks. Missing file → warning, no fallback.
    pub fallback_font_path: String,
    pub margin_px: u32,
    pub refresh_interval_ms: u64,
    pub panel_timeout_s: u64,
    /// UI-15: auto-scroll pace in words per minute; 0 turns auto-scroll off.
    pub auto_scroll_wpm: f32,
    /// UI-15: lines moved per auto-scroll step.
    pub scroll_lines: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    pub corner_px: u32,
    pub hold_s: f32,
    pub grab_pen: bool,
    pub touch_name: String,
    pub buttons_name: String,
    pub pen_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Captures {
    pub keep: u32,
    pub dir: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            endpoint: String::new(),
            model: "nemotron-super-vl".into(),
            api_key: None,
            system_prompt: DEFAULT_SYSTEM_PROMPT.into(),
            user_prompt: DEFAULT_USER_PROMPT.into(),
            follow_up_prompt: DEFAULT_FOLLOW_UP_PROMPT.into(),
            max_tokens: Some(4096),
            temperature: Some(0.2),
            timeouts: Timeouts::default(),
            request: Request::default(),
            ui: Ui::default(),
            input: Input::default(),
            captures: Captures::default(),
            conversations: Conversations::default(),
            wikipedia: Wikipedia::default(),
            web: Web::default(),
            wifi: Wifi::default(),
            claude: Claude::default(),
            mac: Mac::default(),
            drawing: DrawingCfg::default(),
        }
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts { connect_s: 3.0, first_token_s: 60.0, stall_s: 30.0 }
    }
}

impl Default for Ui {
    fn default() -> Self {
        Ui {
            font_path: "/usr/share/fonts/ttf/noto/NotoSans-VariableFont_wdth,wght.ttf".into(),
            font_size: 48.0,
            fallback_font_path: "/home/root/rm1-llm/fonts/NotoSansMath-Regular.ttf".into(),
            margin_px: 40,
            refresh_interval_ms: 300,
            panel_timeout_s: 600,
            auto_scroll_wpm: 220.0,
            scroll_lines: 3,
        }
    }
}

impl Default for Input {
    fn default() -> Self {
        Input {
            corner_px: 340,
            hold_s: 3.0,
            grab_pen: true,
            touch_name: "cyttsp5_mt".into(),
            buttons_name: "gpio-keys".into(),
            pen_name: "Wacom I2C Digitizer".into(),
        }
    }
}

impl Default for Captures {
    fn default() -> Self {
        Captures { keep: 0, dir: "/home/root/rm1-llm/captures".into() }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    /// File exists but can't be read.
    Io(String),
    /// File doesn't parse; message includes line/column from the TOML parser.
    Parse(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(m) => write!(f, "config: {m}"),
            ConfigError::Parse(m) => write!(f, "config: {m}"),
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))
    }

    /// APP-4: a missing file gives defaults (endpoint empty); a bad file is an error.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(ConfigError::Io(format!("{}: {e}", path.display()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app3_empty_file_gives_defaults() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.endpoint, "");
        assert_eq!(c.input.corner_px, 340);
        assert_eq!(c.input.hold_s, 3.0);
        assert_eq!(c.timeouts.connect_s, 3.0);
    }

    #[test]
    fn app3_partial_sections_keep_other_defaults() {
        let c = Config::parse("endpoint = \"http://x:8000/v1\"\n[ui]\nfont_size = 40\n").unwrap();
        assert_eq!(c.endpoint, "http://x:8000/v1");
        assert_eq!(c.ui.font_size, 40.0);
        assert_eq!(c.ui.margin_px, 40);
    }

    #[test]
    fn app3_unknown_key_is_an_error_with_line() {
        let e = Config::parse("endpoint = \"a\"\nenpdoint = \"b\"\n").unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("enpdoint"), "{msg}");
        assert!(msg.contains("line 2"), "{msg}");
    }

    #[test]
    fn llm1a_extra_table_parses() {
        let c = Config::parse(
            "[request.extra]\nchat_template_kwargs = { enable_thinking = true }\n",
        )
        .unwrap();
        assert!(c.request.extra.contains_key("chat_template_kwargs"));
    }

    #[test]
    fn app4_missing_file_gives_defaults() {
        let c = Config::load(Path::new("/nonexistent/rm1-llm.toml")).unwrap();
        assert!(c.endpoint.is_empty());
    }

    #[test]
    fn app5_example_config_parses() {
        let text = include_str!("../config.example.toml");
        let c = Config::parse(text).unwrap();
        assert!(!c.endpoint.is_empty());
    }

    #[test]
    fn mac12_where_the_mac_runs() {
        use crate::mac::Source::{Local, Network};
        let net = Mac { url: "http://h:8093".into(), ..Mac::default() };
        let sources = |m: &Mac, e, r| m.setup_with(e, r).map(|s| s.sources);
        assert_eq!(sources(&net, true, true), Some(vec![Local, Network]));
        assert_eq!(sources(&net, true, false), Some(vec![Network, Local]), "no ROM yet: the network Mac first");
        assert_eq!(sources(&net, false, true), Some(vec![Network]));
        assert_eq!(sources(&Mac::default(), true, false), Some(vec![Local]));
        assert_eq!(sources(&Mac::default(), false, false), None, "no Mac button");
    }
}
