//! C6: Wikipedia on the tablet: search results and articles laid out as panel lines, with
//! pictures between them (specs/wikipedia.md WIKI-10..).
use crate::panel::{Drawing, Panel};
use crate::wiki::{Article, Block, Hit};
use std::sync::Arc;

/// Work for the Wikipedia server, done off the UI thread (`Platform::wiki`).
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    Find(String),
    Read { path: String, title: String },
}

/// What came back.
#[derive(Debug)]
pub enum Outcome {
    Hits(Vec<Hit>),
    Article(Article),
    Failed(String),
}

/// The search words as the model read them: the first line, without quotes or a full stop.
/// None if it couldn't read them ("?").
pub fn search_words(reply: &str) -> Option<String> {
    let line = reply.lines().map(str::trim).find(|l| !l.is_empty())?;
    let w = line.trim_matches(|c: char| "\"'“”‘’.".contains(c)).trim();
    (!w.is_empty() && w != "?").then(|| w.to_string())
}

/// Line marks the panel draws differently: a heading (underlined) or a caption (grey).
pub const HEADING: char = '\u{1}';
pub const CAPTION: char = '\u{3}';

/// Content as panel lines. A picture takes some blank lines; `figures` says where it starts.
#[derive(Default)]
pub struct Layout {
    pub lines: Vec<String>,
    pub figures: Vec<(usize, Arc<Drawing>)>,
    /// Per line: which search result a tap on it opens.
    pub targets: Vec<Option<usize>>,
}

impl Layout {
    fn push(&mut self, line: String, target: Option<usize>) {
        self.lines.push(line);
        self.targets.push(target);
    }

    /// Wrapped text, each line with `mark` (if any) in front.
    fn text(&mut self, panel: &Panel, text: &str, mark: Option<char>, target: Option<usize>) {
        for l in crate::text::wrap(text, panel.text_width(), &|s| panel.measure(s)) {
            self.push(mark.map_or(l.clone(), |m| format!("{m}{l}")), target);
        }
    }

    /// A blank line, except at the top of a page or after another.
    fn gap(&mut self, lpp: usize) {
        if !self.lines.len().is_multiple_of(lpp) && self.lines.last().is_some_and(|l| !l.is_empty()) {
            self.push(String::new(), None);
        }
    }

    /// Blank lines up to the next page if `n` lines don't fit on this one.
    fn keep_together(&mut self, n: usize, lpp: usize) {
        let left = lpp - self.lines.len() % lpp;
        if n <= lpp && n > left {
            for _ in 0..left {
                self.push(String::new(), None);
            }
        }
    }
}

/// WIKI-11: the results: each title (as a heading) and its snippet (at most 3 lines); tapping
/// any of its lines opens it.
pub fn results(hits: &[Hit], panel: &Panel, lpp: usize) -> Layout {
    let mut l = Layout::default();
    for (i, h) in hits.iter().enumerate() {
        let mut snippet: Vec<String> = crate::text::wrap(&h.snippet, panel.text_width(), &|s| panel.measure(s)).into_iter().filter(|s| !s.is_empty()).collect();
        if snippet.len() > 3 {
            snippet.truncate(3);
            snippet[2].push('…');
        }
        l.keep_together(1 + snippet.len(), lpp);
        l.text(panel, &h.title, Some(HEADING), Some(i));
        for s in snippet {
            l.push(s, Some(i));
        }
        l.gap(lpp);
    }
    l
}

/// WIKI-12: an article: headings, paragraphs and pictures (scaled to at most twice their size
/// and the text width, never split across pages), captions in grey under them.
pub fn article(a: &Article, panel: &Panel, lpp: usize) -> Layout {
    let lh = panel.line_height();
    let mut l = Layout::default();
    for b in &a.blocks {
        match b {
            Block::Heading(h) => {
                l.gap(lpp);
                l.keep_together(2, lpp);
                l.text(panel, h, Some(HEADING), None);
            }
            Block::Para(p) => {
                l.text(panel, &tex_to_text(p), None, None);
                l.gap(lpp);
            }
            Block::Picture(p) => {
                let max_h = (lpp.saturating_sub(3).max(2) as f32 * lh).floor();
                let s = (panel.text_width() / p.w as f32).min(max_h / p.h as f32).min(2.0);
                let (w, h) = (((p.w as f32 * s) as u32).max(1), ((p.h as f32 * s) as u32).max(1));
                let n = (h as f32 / lh).ceil() as usize;
                let caption = if p.caption.is_empty() { Vec::new() } else { crate::text::wrap(&tex_to_text(&p.caption), panel.text_width(), &|s| panel.measure(s)) };
                let caption = &caption[..caption.len().min(3)];
                l.keep_together(n + caption.len(), lpp);
                l.figures.push((l.lines.len(), Arc::new(Drawing { w, h, grey: resize(&p.grey, p.w, p.h, w, h) })));
                for _ in 0..n {
                    l.push(String::new(), None);
                }
                for c in caption {
                    l.push(format!("{CAPTION}{c}"), None);
                }
                l.gap(lpp);
            }
        }
    }
    l
}

/// WIKI-12: maths in an article comes as TeX (`{\displaystyle a^{2}+b^{2}=c^{2}}`, kept for the
/// model); for reading, common TeX becomes Unicode: a²+b²=c².
pub fn tex_to_text(s: &str) -> String {
    const WORDS: &[(&str, &str)] = &[
        ("\\displaystyle", ""), ("\\textstyle", ""), ("\\left", ""), ("\\right", ""), ("\\,", " "), ("\\;", " "), ("\\!", ""), ("\\quad", " "),
        ("\\cdot", "·"), ("\\times", "×"), ("\\div", "÷"), ("\\pm", "±"), ("\\leq", "≤"), ("\\geq", "≥"), ("\\le", "≤"), ("\\ge", "≥"), ("\\neq", "≠"),
        ("\\approx", "≈"), ("\\equiv", "≡"), ("\\infty", "∞"), ("\\sqrt", "√"), ("\\sum", "∑"), ("\\prod", "∏"), ("\\int", "∫"), ("\\partial", "∂"),
        ("\\rightarrow", "→"), ("\\to", "→"), ("\\leftarrow", "←"), ("\\Rightarrow", "⇒"), ("\\in", "∈"), ("\\forall", "∀"), ("\\exists", "∃"),
        ("\\alpha", "α"), ("\\beta", "β"), ("\\gamma", "γ"), ("\\delta", "δ"), ("\\epsilon", "ε"), ("\\varepsilon", "ε"), ("\\theta", "θ"), ("\\lambda", "λ"),
        ("\\mu", "μ"), ("\\pi", "π"), ("\\sigma", "σ"), ("\\phi", "φ"), ("\\varphi", "φ"), ("\\omega", "ω"), ("\\Delta", "Δ"), ("\\Sigma", "Σ"), ("\\Omega", "Ω"),
        ("\\ldots", "…"), ("\\dots", "…"), ("\\mathbb{R}", "ℝ"), ("\\mathbb{N}", "ℕ"), ("\\mathbb{Z}", "ℤ"),
    ];
    if !s.contains('\\') {
        return s.to_string();
    }
    let mut t = s.to_string();
    // Longest names first, so \leq isn't read as \le + q.
    let mut words = WORDS.to_vec();
    words.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    for (k, v) in words {
        t = t.replace(k, v);
    }
    for cmd in ["\\mathrm", "\\mathbf", "\\mathit", "\\operatorname", "\\text", "\\frac"] {
        t = t.replace(cmd, "");
    }
    // ^{2} → ², _{1} → ₁ (single characters too: ^2).
    const SUP: &[(char, char)] = &[('0', '⁰'), ('1', '¹'), ('2', '²'), ('3', '³'), ('4', '⁴'), ('5', '⁵'), ('6', '⁶'), ('7', '⁷'), ('8', '⁸'), ('9', '⁹'), ('n', 'ⁿ'), ('i', 'ⁱ'), ('+', '⁺'), ('-', '⁻')];
    const SUB: &[(char, char)] = &[('0', '₀'), ('1', '₁'), ('2', '₂'), ('3', '₃'), ('4', '₄'), ('5', '₅'), ('6', '₆'), ('7', '₇'), ('8', '₈'), ('9', '₉'), ('i', 'ᵢ'), ('j', 'ⱼ'), ('n', 'ₙ'), ('k', 'ₖ')];
    let mut out = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        let table = match c {
            '^' => SUP,
            '_' => SUB,
            _ => {
                out.push(c);
                continue;
            }
        };
        let group: String = if chars.peek() == Some(&'{') {
            chars.next();
            let mut g = String::new();
            for d in chars.by_ref() {
                if d == '}' {
                    break;
                }
                g.push(d);
            }
            g
        } else {
            chars.next().map(String::from).unwrap_or_default()
        };
        let mapped: Option<String> = group.chars().map(|g| table.iter().find(|(a, _)| *a == g).map(|(_, b)| *b)).collect();
        match mapped {
            Some(m) => out.push_str(&m),
            None => out.push_str(&format!("{c}({group})")),
        }
    }
    // The braces left are grouping only.
    let out: String = out.replace(['{', '}'], "");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Bilinear when enlarging, box average when shrinking.
pub fn resize(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![255u8; (dw * dh) as usize];
    if sw == 0 || sh == 0 || src.len() < (sw * sh) as usize {
        return out;
    }
    let (fx, fy) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    let px = |x: u32, y: u32| src[(y.min(sh - 1) * sw + x.min(sw - 1)) as usize] as f32;
    for y in 0..dh {
        for x in 0..dw {
            let v = if fx <= 1.0 && fy <= 1.0 {
                let (sx, sy) = (((x as f32 + 0.5) * fx - 0.5).max(0.0), ((y as f32 + 0.5) * fy - 0.5).max(0.0));
                let (x0, y0) = (sx as u32, sy as u32);
                let (ax, ay) = (sx - x0 as f32, sy - y0 as f32);
                let top = px(x0, y0) * (1.0 - ax) + px(x0 + 1, y0) * ax;
                let bot = px(x0, y0 + 1) * (1.0 - ax) + px(x0 + 1, y0 + 1) * ax;
                top * (1.0 - ay) + bot * ay
            } else {
                let (x0, x1) = ((x as f32 * fx) as u32, (((x + 1) as f32 * fx) as u32).max((x as f32 * fx) as u32 + 1).min(sw));
                let (y0, y1) = ((y as f32 * fy) as u32, (((y + 1) as f32 * fy) as u32).max((y as f32 * fy) as u32 + 1).min(sh));
                let mut sum = 0.0;
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        sum += px(xx, yy);
                    }
                }
                sum / ((x1 - x0) * (y1 - y0)).max(1) as f32
            };
            out[(y * dw + x) as usize] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiki::Picture;

    fn panel() -> Panel {
        let mut p = Panel::new(crate::panel::test_font(), 32.0, 40, 1404, 1872).unwrap();
        p.set_full(true);
        p
    }

    #[test]
    fn wiki12_tex_to_text() {
        assert_eq!(tex_to_text("equation: {\\displaystyle a^{2}+b^{2}=c^{2}.} The"), "equation: a²+b²=c². The");
        assert_eq!(tex_to_text("{\\displaystyle x_{1}\\leq \\pi r^{n}}"), "x₁≤ π rⁿ");
        // What has no superscript form stays readable.
        assert_eq!(tex_to_text("{\\displaystyle e^{i\\pi }}"), "e^(iπ )");
        assert_eq!(tex_to_text("no maths"), "no maths");
    }

    #[test]
    fn wiki10_search_words() {
        assert_eq!(search_words("Leslie Lamport\n").as_deref(), Some("Leslie Lamport"));
        assert_eq!(search_words("  \"Paxos algorithm.\"").as_deref(), Some("Paxos algorithm"));
        assert_eq!(search_words("?"), None);
        assert_eq!(search_words(""), None);
    }

    #[test]
    fn wiki11_results_are_tappable_blocks() {
        let p = panel();
        let hit = |t: &str, s: &str| Hit { title: t.into(), path: format!("/content/b/{t}"), snippet: s.into() };
        let long = "word ".repeat(400);
        let l = results(&[hit("Albert Einstein", ""), hit("Peterson's algorithm", &long)], &p, 40);
        assert_eq!(l.lines[0], "\u{1}Albert Einstein");
        assert_eq!(l.targets[0], Some(0));
        assert_eq!(l.lines[1], "");
        assert_eq!(l.lines[2], "\u{1}Peterson's algorithm");
        assert_eq!(l.targets[2..6], [Some(1); 4]);
        assert!(l.lines[5].ends_with('…'), "snippet cut at 3 lines");
        assert_eq!(l.lines.len(), l.targets.len());
    }

    #[test]
    fn wiki12_article_pictures_fit_and_stay_on_one_page() {
        let p = panel();
        let lpp = 40;
        let pic = |w, h, caption: &str| Block::Picture(Picture { w, h, grey: vec![0; (w * h) as usize], caption: caption.into() });
        let a = Article {
            title: "T".into(),
            blocks: vec![
                Block::Para("One. ".repeat(60)),
                Block::Heading("Life".into()),
                pic(250, 318, "Lamport in 2005"),
                pic(250, 2000, ""),
            ],
        };
        let l = article(&a, &p, lpp);
        let lh = p.line_height();
        let heading = l.lines.iter().position(|s| s == "\u{1}Life").unwrap();
        assert!(l.lines[heading - 1].is_empty(), "space before a heading");
        let (at, d) = &l.figures[0];
        assert_eq!((d.w, d.h), (500, 636), "twice its size");
        let n = (636.0 / lh).ceil() as usize;
        assert_eq!(*at / lpp, (*at + n) / lpp, "picture and caption on one page");
        assert_eq!(l.lines[at + n], "\u{3}Lamport in 2005");
        // A tall one is shrunk to fit a page.
        let (_, tall) = &l.figures[1];
        assert!(tall.h as f32 <= (lpp - 3) as f32 * lh && tall.w < 250, "{}x{}", tall.w, tall.h);
        assert_eq!(resize(&[0, 255], 2, 1, 4, 1), [0, 64, 191, 255]);
        assert_eq!(resize(&[0, 255, 0, 255], 4, 1, 2, 1), [128, 128]);
    }
}
