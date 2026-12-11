//! Answer panel layout and rendering into an 8-bit grey image (specs/ui.md UI-1..5).
//! Pure: renders into memory; the device layer copies it to the framebuffer.

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn area(&self) -> usize {
        self.w as usize * self.h as usize
    }
}

pub const BORDER: u32 = 2;

pub struct Panel {
    font: FontVec,
    /// Used for characters the main font lacks (maths symbols: the tablet's Noto Sans has no ∫ ∞ ≤).
    fallback: Option<FontVec>,
    size: f32,
    margin: u32,
    pub rect: Rect,
    /// Screen size: the panel is its bottom half, or all of it when maximised (C7).
    screen: (u32, u32),
    /// The fonts' bytes, for drawings (C7).
    font_data: Vec<Vec<u8>>,
}

/// C7: a rendered drawing, grey 0..=255.
#[derive(Debug, PartialEq)]
pub struct Drawing {
    pub w: u32,
    pub h: u32,
    pub grey: Vec<u8>,
}

/// What to show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub status: String,
    pub lines: Vec<String>,
    /// CV-6: show the [✎] button (the answer is complete).
    pub pen: bool,
    /// CV-6: the writing sub-panel is open over the lower half.
    pub writing: bool,
    /// CV-17: show the [🗑] button (this page has saved questions).
    pub trash: bool,
    /// CV-19: show the [↻] button (the visit only opened the saved answers).
    pub ask: bool,
    /// C8: show the [?] button (the shown answer's question has saved images).
    pub question: bool,
    /// C7: the maximise button: None = not shown, Some(false) = maximise, Some(true) = restore.
    pub max: Option<bool>,
    /// C7: a drawing above the text (maximised panel only).
    pub drawing: Option<std::sync::Arc<Drawing>>,
    /// C6: pictures between the lines: (line index on this page, picture).
    pub figures: Vec<(usize, std::sync::Arc<Drawing>)>,
    /// C6: show the [W] button (look something up in Wikipedia).
    pub wiki: bool,
    /// C6: reading Wikipedia: only close and back are offered.
    pub reading: bool,
    /// C5: show the [🌐] button.
    pub web_button: bool,
    /// C11 (CL-1): the Claude switch: None = not shown, Some(on).
    pub claude: Option<bool>,
    /// C12: show the Mac button (the Mac Plus on the tablet, MAC-12).
    pub mac_button: bool,
    /// C12: show the ∞-Mac button (Infinite Mac over the network).
    pub mac_net_button: bool,
    /// C5 (WEB-4): a web page screen, filling `web_area`.
    pub web: Option<std::sync::Arc<Drawing>>,
}

impl Panel {
    /// UI-1: bottom half of a `width × height` screen.
    pub fn new(font_bytes: Vec<u8>, size: f32, margin: u32, width: u32, height: u32) -> Result<Panel, String> {
        let font_data = vec![font_bytes.clone()];
        let font = FontVec::try_from_vec(font_bytes).map_err(|e| format!("font: {e}"))?;
        let rect = Rect { x: 0, y: height / 2, w: width, h: height - height / 2 };
        Ok(Panel { font, fallback: None, size, margin, rect, screen: (width, height), font_data })
    }

    /// C7: the whole screen (maximised) or its bottom half.
    pub fn set_full(&mut self, full: bool) {
        let (w, h) = self.screen;
        self.rect = if full { Rect { x: 0, y: 0, w, h } } else { Rect { x: 0, y: h / 2, w, h: h - h / 2 } };
    }

    pub fn is_full(&self) -> bool {
        self.rect.y == 0
    }

    /// C7: text lines a drawing takes (45 % of the panel, in whole lines).
    pub fn drawing_lines(&self) -> usize {
        ((self.rect.h as f32 * 0.45) / self.line_height()) as usize
    }

    /// C7: the size a drawing is rendered at: the text width, `drawing_lines` high (less a gap).
    pub fn drawing_size(&self) -> (u32, u32) {
        (self.text_width() as u32, (self.drawing_lines() as f32 * self.line_height()) as u32 - 16)
    }

    /// C7: render a drawing at `drawing_size`, with the panel's fonts.
    pub fn render_drawing(&self, svg: &str) -> Result<Drawing, String> {
        let (w, h) = self.drawing_size();
        let fonts: Vec<&[u8]> = self.font_data.iter().map(Vec::as_slice).collect();
        Ok(Drawing { w, h, grey: crate::drawing::render(svg, &fonts, w, h)? })
    }

    /// C5 (WEB-4): where a web page screen goes, panel coordinates: under the status line, the
    /// full width inside the border (pages bring their own margins).
    pub fn web_area(&self) -> Rect {
        let x = BORDER + 4;
        let y = self.margin + BORDER + self.line_height() as u32 + 8;
        Rect { x, y, w: self.rect.w.saturating_sub(2 * x), h: self.rect.h.saturating_sub(y + BORDER + 4) }
    }

    /// C6: which line on the page (0 = the first under the status line) is at panel row `y`.
    pub fn line_at(&self, y: u32) -> Option<usize> {
        let top = (self.margin + BORDER) as f32 + self.line_height();
        let i = ((y as f32 - top) / self.line_height()).floor();
        (i >= 0.0 && (i as usize) < self.lines_per_page()).then_some(i as usize)
    }

    /// C7: lines of text per page under a drawing.
    pub fn lines_per_page_drawing(&self) -> usize {
        self.lines_per_page().saturating_sub(self.drawing_lines()).max(1)
    }

    pub fn with_fallback(mut self, font_bytes: Vec<u8>) -> Result<Panel, String> {
        self.font_data.push(font_bytes.clone());
        self.fallback = Some(FontVec::try_from_vec(font_bytes).map_err(|e| format!("fallback font: {e}"))?);
        Ok(self)
    }

    fn scaled(&self) -> ab_glyph::PxScaleFont<&FontVec> {
        self.font.as_scaled(PxScale::from(self.size))
    }

    /// UI-14: the font to draw `ch` with (index 0 = main, 1 = fallback) and its glyph id.
    fn pick(&self, ch: char) -> (usize, &FontVec, ab_glyph::GlyphId) {
        let id = self.font.glyph_id(ch);
        if id.0 == 0 {
            if let Some(fb) = &self.fallback {
                let fid = fb.glyph_id(ch);
                if fid.0 != 0 {
                    return (1, fb, fid);
                }
            }
        }
        (0, &self.font, id)
    }

    pub fn line_height(&self) -> f32 {
        let s = self.scaled();
        (s.height() + s.line_gap()).ceil().max(1.0)
    }

    /// Width available for text.
    pub fn text_width(&self) -> f32 {
        self.rect.w.saturating_sub(2 * (self.margin + BORDER)) as f32
    }

    /// Lines of answer text per page (one line is reserved for the status line).
    pub fn lines_per_page(&self) -> usize {
        let usable = self.rect.h.saturating_sub(2 * (self.margin + BORDER)) as f32;
        ((usable / self.line_height()) as usize).saturating_sub(1).max(1)
    }

    /// CV-6: lines per page while the writing sub-panel covers the lower half.
    pub fn lines_per_page_writing(&self) -> usize {
        let usable = self.write_area().y.saturating_sub(self.margin + BORDER) as f32;
        ((usable / self.line_height()) as usize).saturating_sub(1).max(1)
    }

    /// CV-6: the writing sub-panel, in panel coordinates: the lower half of the panel.
    pub fn write_area(&self) -> Rect {
        let y = self.rect.h / 2;
        Rect { x: BORDER, y, w: self.rect.w - 2 * BORDER, h: self.rect.h - BORDER - y }
    }

    /// CV-6: where ink goes: the sub-panel above its button row.
    pub fn ink_area(&self) -> Rect {
        let wa = self.write_area();
        let top = wa.y + 4;
        let bottom = self.write_buttons()[0].1.y - 8;
        Rect { x: wa.x, y: top, w: wa.w, h: bottom - top }
    }

    /// CV-6: [Clear] [Cancel] [Send] at the bottom right of the sub-panel, panel coordinates.
    pub fn write_buttons(&self) -> Vec<(Icon, Rect)> {
        let h = self.icon_size();
        let inset = self.margin.min(24) + BORDER;
        let gap = h / 3;
        let y = self.rect.h - inset - h;
        let mut x = self.rect.w - inset;
        let mut out = Vec::new();
        for icon in [Icon::Send, Icon::Cancel, Icon::Clear] {
            let w = self.measure(icon.label().unwrap()) as u32 + h;
            x -= w;
            out.push((icon, Rect { x, y, w, h }));
            x -= gap;
        }
        out
    }

    /// C12: `text` in black, `scale` times the panel's size, centred in `r` or from its left
    /// edge (cut short with "…" to fit), into a grey image `w × h`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_label(&self, img: &mut [u8], w: usize, h: usize, r: Rect, text: &str, centred: bool, scale: f32) {
        let size = self.size * scale;
        let mut t = text.to_string();
        while self.measure_at(&t, size) > r.w as f32 && t.chars().count() > 1 {
            t.pop();
            t.pop();
            t.push('…');
        }
        let x = if centred { r.x as f32 + (r.w as f32 - self.measure_at(&t, size)) / 2.0 } else { r.x as f32 };
        let s = self.font.as_scaled(PxScale::from(size));
        let baseline = r.y as f32 + (r.h as f32 + s.ascent() + s.descent()) / 2.0;
        self.draw_line_at(img, (w, h), x, baseline, &t, 0, size);
    }

    pub fn measure(&self, text: &str) -> f32 {
        self.measure_at(text, self.size)
    }

    fn measure_at(&self, text: &str, size: f32) -> f32 {
        let mut w = 0.0;
        let mut prev = None;
        for ch in text.chars() {
            let (fi, font, id) = self.pick(ch);
            let s = font.as_scaled(PxScale::from(size));
            if let Some((pf, p)) = prev {
                if pf == fi {
                    w += s.kern(p, id);
                }
            }
            w += s.h_advance(id);
            prev = Some((fi, id));
        }
        w
    }

    /// Render the whole panel: white, black border, status line, text lines.
    /// Returns `rect.w × rect.h` grey bytes (0 = black, 255 = white).
    pub fn render(&self, view: &View) -> Vec<u8> {
        let (w, h) = (self.rect.w as usize, self.rect.h as usize);
        let mut img = vec![255u8; w * h];
        for y in 0..h {
            for x in 0..w {
                if x < BORDER as usize || y < BORDER as usize || x >= w - BORDER as usize || y >= h - BORDER as usize {
                    img[y * w + x] = 0;
                }
            }
        }
        let left = (self.margin + BORDER) as f32;
        let lh = self.line_height();
        let ascent = self.scaled().ascent();
        let mut baseline = (self.margin + BORDER) as f32 + ascent;
        // Status line in a lighter grey so it reads as secondary; after the [?] button if shown.
        let status_left = if view.question { left.max((self.margin.min(24) + BORDER + self.icon_size() * 4 / 3) as f32) } else { left };
        self.draw_line(&mut img, w, h, status_left, baseline, &view.status, 96);
        baseline += lh;
        if let Some(d) = &view.drawing {
            // C7: under the status line, then the text below it.
            let (x0, y0) = (left as usize, (baseline - ascent + 8.0).max(0.0) as usize);
            for y in 0..d.h as usize {
                for x in 0..d.w as usize {
                    if let Some(px) = img.get_mut((y0 + y) * w + x0 + x).filter(|_| x0 + x < w - BORDER as usize && y0 + y < h - BORDER as usize) {
                        *px = d.grey[y * d.w as usize + x];
                    }
                }
            }
            baseline += self.drawing_lines() as f32 * lh;
        }
        if let Some(d) = &view.web {
            // C5: the page picture, clipped to its area.
            let wa = self.web_area();
            let (cw, ch) = ((d.w).min(wa.w) as usize, (d.h).min(wa.h) as usize);
            for y in 0..ch {
                let at = (wa.y as usize + y) * w + wa.x as usize;
                img[at..at + cw].copy_from_slice(&d.grey[y * d.w as usize..y * d.w as usize + cw]);
            }
        }
        let first = baseline;
        for line in &view.lines {
            // C6: headings underlined, captions grey.
            if let Some(t) = line.strip_prefix(crate::reader::HEADING) {
                self.draw_line(&mut img, w, h, left, baseline, t, 0);
                let y = (baseline + 6.0) as usize;
                let x1 = (left + self.measure(t)) as usize;
                for yy in y..(y + 2).min(h) {
                    for x in left as usize..x1.min(w - BORDER as usize) {
                        img[yy * w + x] = 0;
                    }
                }
            } else if let Some(t) = line.strip_prefix(crate::reader::CAPTION) {
                self.draw_line(&mut img, w, h, left, baseline, t, 96);
            } else {
                self.draw_line(&mut img, w, h, left, baseline, line, 0);
            }
            baseline += lh;
        }
        for (i, d) in &view.figures {
            // Centred, from the top of its first line.
            let y0 = (first - ascent + *i as f32 * lh).max(0.0) as usize + 4;
            let x0 = (w.saturating_sub(d.w as usize)) / 2;
            for y in 0..d.h as usize {
                let yy = y0 + y;
                if yy >= h - BORDER as usize {
                    break;
                }
                let row = &d.grey[y * d.w as usize..(y + 1) * d.w as usize];
                img[yy * w + x0..yy * w + x0 + row.len().min(w - x0)].copy_from_slice(&row[..row.len().min(w - x0)]);
            }
        }
        if view.writing {
            self.draw_writing(&mut img, w, h);
        }
        for (icon, r) in self.status_buttons(view) {
            draw_icon(&mut img, w, r, icon, false);
        }
        img
    }

    /// CV-6: blank the lower half, a rule above it, dotted lines to write on, the buttons.
    fn draw_writing(&self, img: &mut [u8], w: usize, h: usize) {
        let wa = self.write_area();
        for y in wa.y..wa.y + wa.h {
            img[y as usize * w + wa.x as usize..y as usize * w + (wa.x + wa.w) as usize].fill(255);
        }
        for y in wa.y..wa.y + BORDER {
            img[y as usize * w..(y as usize + 1) * w].fill(0);
        }
        // Dotted lines: pure black dots, so the fast black-and-white refresh used while writing
        // keeps them (a grey line would flicker to white).
        let ia = self.ink_area();
        let step = (self.line_height() * 1.4) as u32;
        let mut y = ia.y + step;
        while y + 2 < ia.y + ia.h {
            for x in (ia.x + self.margin..ia.x + ia.w - self.margin).step_by(10) {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    img[(y + dy) as usize * w + (x + dx) as usize] = 0;
                }
            }
            y += step;
        }
        for (icon, r) in self.write_buttons() {
            // Outline, then the label centred.
            for yy in r.y..r.y + r.h {
                for xx in r.x..r.x + r.w {
                    let edge = yy < r.y + 3 || yy >= r.y + r.h - 3 || xx < r.x + 3 || xx >= r.x + r.w - 3;
                    if edge {
                        img[yy as usize * w + xx as usize] = 0;
                    }
                }
            }
            let label = icon.label().unwrap();
            let s = self.scaled();
            let x = r.x as f32 + (r.w as f32 - self.measure(label)) / 2.0;
            let baseline = r.y as f32 + (r.h as f32 + s.ascent() + s.descent()) / 2.0;
            self.draw_line(img, w, h, x, baseline, label, 0);
        }
    }

    /// Diameter of the round buttons: a little taller than a line of text.
    pub fn icon_size(&self) -> u32 {
        (self.line_height() * 1.3).clamp(56.0, 120.0) as u32
    }

    /// UI-13, CV-2, CV-6: buttons in the status row, in panel coordinates: close at the top
    /// right, hide to its left, then the pen (when `pen`), then the bin (when `trash`, CV-17).
    /// The status line's buttons for `v`'s flags, panel coordinates: [?] at the left; from the
    /// right: close, hide, maximise/restore, ✎, ↻, 🗑.
    pub fn status_buttons(&self, v: &View) -> Vec<(Icon, Rect)> {
        let (pen, question, ask, trash) = (v.pen, v.question, v.ask, v.trash);
        let d = self.icon_size();
        let inset = self.margin.min(24) + BORDER;
        let close = Rect { x: self.rect.w - inset - d, y: inset, w: d, h: d };
        let mut out = vec![(Icon::Close, close)];
        let max = match v.max {
            Some(true) => Some(Icon::Restore),
            Some(false) => Some(Icon::Max),
            None => None,
        };
        let items = if v.reading {
            vec![(Icon::Back, true)]
        } else {
            vec![(Icon::Hide, true), (max.unwrap_or(Icon::Max), max.is_some()), (Icon::Pen, pen), (if v.claude == Some(true) { Icon::ClaudeOn } else { Icon::Claude }, v.claude.is_some()), (Icon::Wiki, v.wiki), (Icon::Web, v.web_button), (Icon::Mac, v.mac_button), (Icon::MacNet, v.mac_net_button), (Icon::Ask, ask), (Icon::Trash, trash)]
        };
        // Half a button apart; closer when there are many, so they never reach [?] at the left.
        let n = items.iter().filter(|i| i.1).count() as u32;
        let room = close.x.saturating_sub(inset + d + d / 4);
        let step = (d + d / 2).min(room / n.max(1)).max(d + 2);
        for (icon, on) in items {
            if on {
                let x = out.last().unwrap().1.x.saturating_sub(step);
                out.push((icon, Rect { x, ..close }));
            }
        }
        if question {
            // C8: at the left, before the "Q2 · …" it belongs to.
            out.push((Icon::Question, Rect { x: inset, ..close }));
        }
        out
    }

    /// Close button (x, y, diameter) in panel coordinates.
    pub fn close_button(&self) -> (u32, u32, u32) {
        let r = self.status_buttons(&View::default())[0].1;
        (r.x, r.y, r.w)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_line(&self, img: &mut [u8], w: usize, h: usize, x: f32, baseline: f32, text: &str, ink: u8) {
        self.draw_line_at(img, (w, h), x, baseline, text, ink, self.size);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_line_at(&self, img: &mut [u8], (w, h): (usize, usize), x: f32, baseline: f32, text: &str, ink: u8, size: f32) {
        let mut caret = x;
        let mut prev = None;
        for ch in text.chars() {
            let (fi, font, id) = self.pick(ch);
            let s = font.as_scaled(PxScale::from(size));
            if let Some((pf, p)) = prev {
                if pf == fi {
                    caret += s.kern(p, id);
                }
            }
            let glyph = id.with_scale_and_position(size, point(caret, baseline));
            caret += s.h_advance(id);
            prev = Some((fi, id));
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let b = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let px = b.min.x as i64 + gx as i64;
                let py = b.min.y as i64 + gy as i64;
                if px < 0 || py < 0 || px as usize >= w || py as usize >= h {
                    return;
                }
                let i = py as usize * w + px as usize;
                let v = 255.0 - cov.clamp(0.0, 1.0) * (255.0 - ink as f32);
                img[i] = img[i].min(v as u8);
            });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// Circled X.
    Close,
    /// Circled down chevron: hide the panel.
    Hide,
    /// Circled up chevron: show the panel again.
    Show,
    /// Circled pencil: write a follow-up question (CV-6). MAC-19: inverted while writing.
    Pen,
    PenOn,
    /// Circled bin: delete this page's saved questions (CV-17).
    Trash,
    /// Circled arrow (↻): ask about the page again (CV-19).
    Ask,
    /// Circled question mark: show the question that was asked (C8).
    Question,
    /// Corners pointing out / in: the panel takes the whole screen, or goes back (C7).
    Max,
    Restore,
    /// A W: look something up in Wikipedia (C6).
    Wiki,
    /// A globe: the web (C5).
    Web,
    /// A four-point sparkle: questions go to Claude (C11, CL-1): off (outline) and on (inverted).
    Claude,
    ClaudeOn,
    /// An arrow pointing left: back (C6).
    Back,
    /// A smiling computer: the classic Mac (C12), on the tablet.
    Mac,
    /// The same with ∞ on its screen: the Mac over the network, Infinite Mac (C12).
    MacNet,
    /// A phone with a turning arrow: the Mac's screen turns (MAC-17).
    Turn,
    /// Text buttons of the writing sub-panel.
    Clear,
    Cancel,
    Send,
}

impl Icon {
    /// Text buttons have a label instead of a round symbol.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Icon::Clear => Some("Clear"),
            Icon::Cancel => Some("Cancel"),
            Icon::Send => Some("Send"),
            _ => None,
        }
    }
}

/// C12: the Mac button's picture, a smiling compact computer in thin pixel art (the strokes of
/// the other icons fill its face in at this size). Drawn for this app, in the style of the
/// 1980s icons rather than a copy of one.
const MAC_PIXELS: [&str; 19] = [
    ".##############.",
    "#..............#",
    "#.############.#",
    "#.#..........#.#",
    "#.#..........#.#",
    "#.#..#....#..#.#",
    "#.#..#....#..#.#",
    "#.#..........#.#",
    "#.#.#......#.#.#",
    "#.#..######..#.#",
    "#.#..........#.#",
    "#.############.#",
    "#..............#",
    "#..............#",
    "#.##.....#####.#",
    "#..............#",
    "################",
    "#..............#",
    "################",
];

/// The network Mac's button: the same Mac with ∞ on its screen (Infinite Mac).
const MAC_NET_PIXELS: [&str; 19] = [
    ".##############.",
    "#..............#",
    "#.############.#",
    "#.#..........#.#",
    "#.#..........#.#",
    "#.#..##..##..#.#",
    "#.#.#..##..#.#.#",
    "#.#.#..##..#.#.#",
    "#.#..##..##..#.#",
    "#.#..........#.#",
    "#.#..........#.#",
    "#.############.#",
    "#..............#",
    "#..............#",
    "#.##.....#####.#",
    "#..............#",
    "################",
    "#..............#",
    "################",
];

/// MAC-17: the Mac's Turn button: a phone with an arrow turning over it, as phones show
/// screen rotation.
const TURN_PIXELS: [&str; 19] = [
    ".....#####......",
    "...##.....##....",
    "..#.........#...",
    ".#...........#..",
    ".#...........#..",
    ".............#..",
    "...#######...#..",
    "...#.....#.#####",
    "...#.###.#..###.",
    "...#.....#...#..",
    "...#.....#......",
    "...#.....#......",
    "...#.....#......",
    "...#.....#......",
    "...#.....#......",
    "...#.....#......",
    "...#..#..#......",
    "...#.....#......",
    "...#######......",
];

/// Is the point (dx, dy) from the centre of a circle whose inside is `inner` in radius on a
/// black dot of `grid`? Dots are a whole number of screen pixels, so they stay crisp.
fn grid_pixel(grid: &[&str], dx: f32, dy: f32, inner: f32) -> bool {
    let (gw, gh) = (grid[0].len() as f32, grid.len() as f32);
    let s = (inner * 2.0 * 0.78 / gh).floor().max(1.0);
    let (px, py) = ((dx + gw * s / 2.0) / s, (dy + gh * s / 2.0) / s);
    if px < 0.0 || py < 0.0 || px >= gw || py >= gh {
        return false;
    }
    grid[py as usize].as_bytes()[px as usize] == b'#'
}

/// Draw a round button with `icon` into a grey image `w` pixels wide. `filled` paints the disc
/// white first (for buttons floating over the page).
pub fn draw_icon(img: &mut [u8], w: usize, r: Rect, icon: Icon, filled: bool) {
    let d = r.w.min(r.h) as f32;
    let rad = d / 2.0;
    let (cx, cy) = (r.x as f32 + rad, r.y as f32 + rad);
    let stroke = (d / 12.0).max(4.0);
    let a = rad * 0.45;
    let segs: &[((f32, f32), (f32, f32))] = match icon {
        Icon::Close => &[((-1.0, -1.0), (1.0, 1.0)), ((-1.0, 1.0), (1.0, -1.0))],
        Icon::Hide => &[((-1.0, -0.4), (0.0, 0.5)), ((0.0, 0.5), (1.0, -0.4))],
        Icon::Show => &[((-1.0, 0.4), (0.0, -0.5)), ((0.0, -0.5), (1.0, 0.4))],
        // A pencil writing on a line.
        Icon::Pen | Icon::PenOn => &[((-0.7, 0.6), (0.9, -1.0)), ((-1.1, 1.1), (0.4, 1.1))],
        // Lid with handle, tapered body.
        Icon::Trash => &[
            ((-1.0, -0.7), (1.0, -0.7)),
            ((-0.35, -1.0), (0.35, -1.0)),
            ((-0.7, -0.45), (-0.5, 1.1)),
            ((0.7, -0.45), (0.5, 1.1)),
            ((-0.5, 1.1), (0.5, 1.1)),
        ],
        // An arc almost all the way round, arrowhead at its end pointing on.
        Icon::Ask => &[
            ((0.64, -0.64), (0.0, -0.9)),
            ((0.0, -0.9), (-0.64, -0.64)),
            ((-0.64, -0.64), (-0.9, 0.0)),
            ((-0.9, 0.0), (-0.64, 0.64)),
            ((-0.64, 0.64), (0.0, 0.9)),
            ((0.0, 0.9), (0.64, 0.64)),
            ((0.64, 0.64), (0.9, 0.0)),
            ((0.9, 0.0), (0.9, -0.15)),
            ((0.9, -0.35), (0.5, 0.05)),
            ((0.9, -0.35), (1.3, 0.05)),
        ],
        // A hook over a stem, and a dot.
        Icon::Question => &[
            ((-0.6, -0.5), (-0.4, -0.9)),
            ((-0.4, -0.9), (0.0, -1.05)),
            ((0.0, -1.05), (0.4, -0.9)),
            ((0.4, -0.9), (0.6, -0.5)),
            ((0.6, -0.5), (0.4, -0.15)),
            ((0.4, -0.15), (0.0, 0.1)),
            ((0.0, 0.1), (0.0, 0.45)),
            ((0.0, 0.95), (0.0, 1.0)),
        ],
        Icon::Wiki => &[
            ((-1.0, -0.7), (-0.55, 0.8)),
            ((-0.55, 0.8), (0.0, -0.4)),
            ((0.0, -0.4), (0.55, 0.8)),
            ((0.55, 0.8), (1.0, -0.7)),
        ],
        // C12: pixel grids instead (MAC_PIXELS, MAC_NET_PIXELS, TURN_PIXELS).
        Icon::Mac | Icon::MacNet | Icon::Turn => &[],
        // A four-point sparkle (C11).
        Icon::Claude | Icon::ClaudeOn => &[
            ((0.0, -1.25), (0.28, -0.28)),
            ((0.28, -0.28), (1.25, 0.0)),
            ((1.25, 0.0), (0.28, 0.28)),
            ((0.28, 0.28), (0.0, 1.25)),
            ((0.0, 1.25), (-0.28, 0.28)),
            ((-0.28, 0.28), (-1.25, 0.0)),
            ((-1.25, 0.0), (-0.28, -0.28)),
            ((-0.28, -0.28), (0.0, -1.25)),
        ],
        // A globe: outline, a meridian and the equator (C5).
        Icon::Web => &[
            ((1.25, 0.00), (1.15, 0.48)),
            ((1.15, 0.48), (0.88, 0.88)),
            ((0.88, 0.88), (0.48, 1.15)),
            ((0.48, 1.15), (0.00, 1.25)),
            ((0.00, 1.25), (-0.48, 1.15)),
            ((-0.48, 1.15), (-0.88, 0.88)),
            ((-0.88, 0.88), (-1.15, 0.48)),
            ((-1.15, 0.48), (-1.25, 0.00)),
            ((-1.25, 0.00), (-1.15, -0.48)),
            ((-1.15, -0.48), (-0.88, -0.88)),
            ((-0.88, -0.88), (-0.48, -1.15)),
            ((-0.48, -1.15), (-0.00, -1.25)),
            ((-0.00, -1.25), (0.48, -1.15)),
            ((0.48, -1.15), (0.88, -0.88)),
            ((0.88, -0.88), (1.15, -0.48)),
            ((1.15, -0.48), (1.25, -0.00)),
            ((0.50, 0.00), (0.43, 0.62)),
            ((0.43, 0.62), (0.25, 1.08)),
            ((0.25, 1.08), (0.00, 1.25)),
            ((0.00, 1.25), (-0.25, 1.08)),
            ((-0.25, 1.08), (-0.43, 0.62)),
            ((-0.43, 0.62), (-0.50, 0.00)),
            ((-0.50, 0.00), (-0.43, -0.62)),
            ((-0.43, -0.62), (-0.25, -1.08)),
            ((-0.25, -1.08), (-0.00, -1.25)),
            ((-0.00, -1.25), (0.25, -1.08)),
            ((0.25, -1.08), (0.43, -0.63)),
            ((0.43, -0.63), (0.50, -0.00)),
            ((-1.25, 0.00), (1.25, 0.00)),
        ],
        Icon::Back => &[((-0.9, 0.0), (0.9, 0.0)), ((-0.9, 0.0), (-0.3, -0.6)), ((-0.9, 0.0), (-0.3, 0.6))],
        Icon::Max => &[
            ((-0.9, -0.9), (-0.3, -0.9)),
            ((-0.9, -0.9), (-0.9, -0.3)),
            ((0.9, -0.9), (0.3, -0.9)),
            ((0.9, -0.9), (0.9, -0.3)),
            ((-0.9, 0.9), (-0.3, 0.9)),
            ((-0.9, 0.9), (-0.9, 0.3)),
            ((0.9, 0.9), (0.3, 0.9)),
            ((0.9, 0.9), (0.9, 0.3)),
        ],
        Icon::Restore => &[
            ((-0.3, -0.3), (-0.9, -0.3)),
            ((-0.3, -0.3), (-0.3, -0.9)),
            ((0.3, -0.3), (0.9, -0.3)),
            ((0.3, -0.3), (0.3, -0.9)),
            ((-0.3, 0.3), (-0.9, 0.3)),
            ((-0.3, 0.3), (-0.3, 0.9)),
            ((0.3, 0.3), (0.9, 0.3)),
            ((0.3, 0.3), (0.3, 0.9)),
        ],
        Icon::Clear | Icon::Cancel | Icon::Send => &[],
    };
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > rad {
                continue;
            }
            let i = y as usize * w + x as usize;
            if i >= img.len() {
                continue;
            }
            let ring = dist >= rad - stroke;
            let glyph = segs.iter().any(|&((x0, y0), (x1, y1))| {
                seg_dist(dx, dy, x0 * a, y0 * a, x1 * a, y1 * a) <= stroke / 2.0
            }) || match icon {
                Icon::Mac => grid_pixel(&MAC_PIXELS, dx, dy, rad - stroke),
                Icon::MacNet => grid_pixel(&MAC_NET_PIXELS, dx, dy, rad - stroke),
                Icon::Turn => grid_pixel(&TURN_PIXELS, dx, dy, rad - stroke),
                _ => false,
            };
            if icon == Icon::ClaudeOn || icon == Icon::PenOn {
                // CL-1: switched on: a white sparkle in a black disc.
                img[i] = if glyph && !ring { 255 } else { 0 };
            } else if ring || glyph {
                img[i] = 0;
            } else if filled {
                img[i] = 255;
            }
        }
    }
}

fn seg_dist(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let (vx, vy) = (x1 - x0, y1 - y0);
    let t = (((px - x0) * vx + (py - y0) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    let (qx, qy) = (x0 + t * vx - px, y0 + t * vy - py);
    (qx * qx + qy * qy).sqrt()
}

/// Rows `[first, last]` that differ between two renders of the same size (UI-6: refresh only
/// what changed). None if identical.
pub fn changed_rows(a: &[u8], b: &[u8], width: usize) -> Option<(usize, usize)> {
    let rows = a.len() / width;
    let differs = |y: usize| a[y * width..(y + 1) * width] != b[y * width..(y + 1) * width];
    let first = (0..rows).find(|&y| differs(y))?;
    let last = (0..rows).rev().find(|&y| differs(y))?;
    Some((first, last))
}

#[cfg(test)]
pub(crate) fn test_font() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fonts/NotoSans.ttf")).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac1_the_mac_icon_has_an_open_face() {
        // At the tablet's button size: the screen's inside is mostly white, with eyes and a smile.
        let d = 88;
        let mut img = vec![255u8; d * d];
        draw_icon(&mut img, d, Rect { x: 0, y: 0, w: d as u32, h: d as u32 }, Icon::Mac, true);
        let c = d as f32 / 2.0;
        let face: Vec<u8> = (0..d * d).filter(|i| ((i % d) as f32 - c).abs() < 12.0 && ((i / d) as f32 - (c - 12.0)).abs() < 8.0).map(|i| img[i]).collect();
        let black = face.iter().filter(|&&v| v == 0).count() as f32 / face.len() as f32;
        assert!((0.05..0.35).contains(&black), "face {:.0}% black", black * 100.0);
    }

    #[test]
    fn mac12_pixel_icons_are_whole_grids() {
        for g in [&MAC_PIXELS, &MAC_NET_PIXELS, &TURN_PIXELS] {
            assert!(g.iter().all(|r| r.len() == g[0].len() && r.bytes().all(|b| b == b'#' || b == b'.')), "{g:?}");
        }
    }

    #[test]
    fn mac12_all_the_buttons_fit_the_status_row() {
        let p = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap();
        let v = View { pen: true, question: true, ask: true, trash: true, claude: Some(false), wiki: true, web_button: true, mac_button: true, mac_net_button: true, max: Some(false), ..View::default() };
        let b = p.status_buttons(&v);
        assert_eq!(b.len(), 12);
        let q = b.iter().find(|x| x.0 == Icon::Question).unwrap().1;
        for (i, (_, r)) in b.iter().enumerate() {
            for (_, o) in &b[i + 1..] {
                assert!(r.x + r.w <= o.x || o.x + o.w <= r.x, "{r:?} overlaps {o:?}");
            }
            assert!(r.x >= q.x && r.x + r.w <= 1404);
        }
    }

    /// Writes every icon to `$RM1_ICONS` (a PNG) to look at: `RM1_ICONS=/tmp/icons.png cargo
    /// test icon_sheet -- --ignored`.
    #[test]
    #[ignore]
    fn icon_sheet() {
        let Ok(out) = std::env::var("RM1_ICONS") else { return };
        let icons = [Icon::Close, Icon::Pen, Icon::Wiki, Icon::Web, Icon::Mac, Icon::MacNet, Icon::Turn, Icon::Claude, Icon::ClaudeOn, Icon::Trash];
        let d = 88usize;
        let (w, h) = (d * icons.len() + 8 * (icons.len() + 1), d + 16);
        let mut img = vec![255u8; w * h];
        for (k, icon) in icons.iter().enumerate() {
            draw_icon(&mut img, w, Rect { x: (8 + k * (d + 8)) as u32, y: 8, w: d as u32, h: d as u32 }, *icon, true);
        }
        let g4: Vec<u8> = img.iter().map(|v| v / 17).collect();
        std::fs::write(out, crate::capture::encode_png4(&g4, w as u32, h as u32).unwrap()).unwrap();
    }

    fn panel() -> Panel {
        Panel::new(test_font(), 32.0, 40, 1404, 1872).unwrap()
    }

    #[test]
    fn ui1_geometry_bottom_half() {
        let p = panel();
        assert_eq!(p.rect, Rect { x: 0, y: 936, w: 1404, h: 936 });
        assert!(p.lines_per_page() >= 15 && p.lines_per_page() <= 25, "{}", p.lines_per_page());
    }

    #[test]
    fn ui1_render_border_and_text_ink() {
        let p = panel();
        let img = p.render(&View { status: "thinking…".into(), lines: vec!["Hello world".into()], ..View::default() });
        let w = p.rect.w as usize;
        assert_eq!(img.len(), p.rect.area());
        assert_eq!(img[0], 0, "border");
        assert_eq!(img[w * 100 + 1], 0, "left border");
        assert_eq!(img[w * 100 + 10], 255, "inside is white");
        // Some dark pixels in the text area, none beyond the text's last line.
        let lh = p.line_height() as usize;
        let text_rows = 42..42 + 2 * lh;
        let dark = text_rows.clone().flat_map(|y| (10..w - 10).map(move |x| (x, y))).filter(|&(x, y)| img[y * w + x] < 128).count();
        assert!(dark > 100, "text drawn: {dark}");
        let below = (42 + 3 * lh..p.rect.h as usize - 10).flat_map(|y| (10..w - 10).map(move |x| (x, y))).filter(|&(x, y)| img[y * w + x] < 250).count();
        assert_eq!(below, 0);
    }

    #[test]
    fn ui3_measure_is_monotonic_and_fits() {
        let p = panel();
        assert!(p.measure("abc") < p.measure("abcd"));
        let lines = crate::text::wrap(&"word ".repeat(200), p.text_width(), &|s| p.measure(s));
        assert!(lines.iter().all(|l| p.measure(l) <= p.text_width()));
    }

    #[test]
    fn ui6_changed_rows() {
        let a = vec![0u8; 12];
        let mut b = a.clone();
        assert_eq!(changed_rows(&a, &b, 3), None);
        b[4] = 1;
        b[7] = 1;
        assert_eq!(changed_rows(&a, &b, 3), Some((1, 2)));
    }

    #[test]
    fn ui13_close_button_drawn_top_right() {
        let p = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap();
        let img = p.render(&View::default());
        let (bx, by, d) = p.close_button();
        assert!(bx + d < 1404 && bx > 1200 && by < 40, "top right: {bx},{by},{d}");
        let w = 1404usize;
        let dark = |x: u32, y: u32| img[y as usize * w + x as usize] == 0;
        let (cx, cy) = (bx + d / 2, by + d / 2);
        assert!(dark(cx, cy), "centre of the X");
        assert!(dark(cx, by + 1), "top of the ring");
        assert!(!dark(cx, by + d / 4), "gap between ring and X");
    }

    #[test]
    fn cv6_writing_sub_panel_layout() {
        let p = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap();
        let wa = p.write_area();
        let ia = p.ink_area();
        assert_eq!(wa.y, 468);
        assert!(ia.y >= wa.y && ia.y + ia.h < p.write_buttons()[0].1.y, "{ia:?}");
        assert!(ia.h > 250, "room for two lines of writing: {ia:?}");
        assert!(p.lines_per_page_writing() >= 4 && p.lines_per_page_writing() < p.lines_per_page());
        // Buttons in a row at the bottom right, inside the panel, not overlapping.
        let b = p.write_buttons();
        assert_eq!(b.iter().map(|x| x.0).collect::<Vec<_>>(), [Icon::Send, Icon::Cancel, Icon::Clear]);
        assert!(b[0].1.x + b[0].1.w < 1404 && b[1].1.x + b[1].1.w < b[0].1.x && b[2].1.x + b[2].1.w < b[1].1.x);
        // Rendered: the answer's lower half is blanked and the ink area is white between dots.
        let lines = vec!["text".to_string(); 30];
        let img = p.render(&View { lines, writing: true, pen: false, ..View::default() });
        let w = 1404usize;
        let row_dark = |y: u32| (ia.x + 60..ia.x + ia.w - 60).filter(|&x| img[y as usize * w + x as usize] < 128).count();
        assert_eq!(row_dark(ia.y + 10), 0, "no answer text under the ink area");
        assert!(row_dark(wa.y) > 1000, "rule above the sub-panel");
        // Pen button only when asked for.
        let b = |pen, question, ask, trash, max| p.status_buttons(&View { pen, question, ask, trash, max, ..View::default() });
        assert_eq!(b(false, false, false, false, None).len(), 2);
        assert_eq!(b(true, false, false, false, None)[2].0, Icon::Pen);
        let all = b(true, false, false, true, None);
        assert_eq!(all.iter().map(|b| b.0).collect::<Vec<_>>(), [Icon::Close, Icon::Hide, Icon::Pen, Icon::Trash]);
        assert!(all[3].1.x > 900, "status row keeps room for text: {:?}", all[3].1);
        // C8: [?] at the left, the status text after it; the rest still leave room for
        // "Q12 · your question".
        let all = b(true, true, true, true, Some(false));
        assert_eq!(all.iter().map(|b| b.0).collect::<Vec<_>>(), [Icon::Close, Icon::Hide, Icon::Max, Icon::Pen, Icon::Ask, Icon::Trash, Icon::Question]);
        let q = all[6].1;
        assert!(q.x < 40 && q.y == all[0].1.y, "{q:?}");
        let text_left = (p.margin.min(24) + BORDER + p.icon_size() * 4 / 3) as f32;
        assert!(all[5].1.x as f32 > text_left + p.measure("Q12 · your question") + 20.0, "{:?}", all[5].1);
        assert_eq!(b(false, false, false, false, Some(true))[2].0, Icon::Restore);
    }

    #[test]
    fn ui14_fallback_font_draws_maths_symbols() {
        let math = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/fonts/NotoSansMath-Regular.ttf")).unwrap();
        let plain = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap();
        let with = Panel::new(test_font(), 48.0, 40, 1404, 1872).unwrap().with_fallback(math).unwrap();
        // Without the fallback, ∫ and ∞ are the same "missing" box; with it they differ.
        let ink = |p: &Panel, t: &str| p.render(&View { lines: vec![t.into()], ..View::default() });
        assert_eq!(ink(&plain, "∫"), ink(&plain, "∞"));
        assert_ne!(ink(&with, "∫"), ink(&with, "∞"));
        // Characters the main font has are unchanged by the fallback.
        assert_eq!(ink(&plain, "x² [a, b]"), ink(&with, "x² [a, b]"));
    }
}
