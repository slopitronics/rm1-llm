//! C7: drawings in answers. The model may write one SVG (`<svg …>…</svg>`, possibly inside a
//! markdown code fence) in its answer; the panel shows the text without it and renders the drawing
//! with resvg, in greys, with the tablet's own font.
use resvg::{tiny_skia, usvg};

/// What an answer holds: its text without the drawing, and the drawing's state.
#[derive(Debug, Clone, PartialEq)]
pub enum Svg {
    None,
    /// Started but not finished (still streaming, or cut off).
    Partial,
    Complete(String),
}

/// Split an answer into its text (drawing and any ```svg fence removed) and its drawing.
pub fn split(answer: &str) -> (String, Svg) {
    let Some(start) = answer.find("<svg") else { return (answer.to_string(), Svg::None) };
    // Drop a ```svg / ```xml / ``` fence opening just before it.
    let before = &answer[..start];
    let cut_start = before.rfind("```").filter(|&i| before[i..].lines().count() <= 2 && before[i + 3..].trim().chars().all(|c| c.is_ascii_alphabetic())).unwrap_or(start);
    match answer[start..].find("</svg>") {
        Some(end) => {
            let end = start + end + "</svg>".len();
            let mut rest = &answer[end..];
            let t = rest.trim_start();
            if let Some(after) = t.strip_prefix("```") {
                rest = after;
            }
            let text = format!("{}{}", answer[..cut_start].trim_end(), if answer[..cut_start].trim().is_empty() { rest.trim_start().to_string() } else { format!("\n{}", rest.trim_start_matches([' ', '\t']).trim_start_matches('\n')) });
            (text, Svg::Complete(answer[start..end].to_string()))
        }
        None => (answer[..cut_start].trim_end().to_string(), Svg::Partial),
    }
}

/// The answer as it goes back to the model in later turns: the drawing replaced by a note
/// (it's long, and the model doesn't need its own SVG again).
pub fn for_history(answer: &str) -> String {
    match split(answer) {
        (text, Svg::Complete(_)) | (text, Svg::Partial) => format!("[I drew a diagram here.]\n{text}"),
        (text, Svg::None) => text,
    }
}

/// Render `svg` to fit `w × h` (centred, on white), grey 0..=255. The first font is used for
/// all text; the others fill in characters it lacks (maths symbols).
pub fn render(svg: &str, fonts: &[&[u8]], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut opt = usvg::Options::default();
    {
        let db = opt.fontdb_mut();
        for f in fonts {
            db.load_font_data(f.to_vec());
        }
        let family = db.faces().next().and_then(|f| f.families.first()).map(|(n, _)| n.clone()).unwrap_or_else(|| "Noto Sans".into());
        // Generic families default to Arial, Times…; the tablet has only its own font.
        db.set_sans_serif_family(&family);
        db.set_serif_family(&family);
        db.set_monospace_family(&family);
        db.set_cursive_family(&family);
        db.set_fantasy_family(&family);
        opt.font_family = family;
    }
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| format!("drawing: {e}"))?;
    let size = tree.size();
    let s = (w as f32 / size.width()).min(h as f32 / size.height());
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or("drawing: empty size")?;
    pm.fill(tiny_skia::Color::WHITE);
    let (dx, dy) = ((w as f32 - size.width() * s) / 2.0, (h as f32 - size.height() * s) / 2.0);
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s).post_translate(dx, dy), &mut pm.as_mut());
    // Premultiplied RGBA on an opaque white fill: plain RGB. Luma, like the screen capture.
    Ok(pm.data().chunks_exact(4).map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 200"><rect x="10" y="10" width="180" height="80" fill="none" stroke="black" stroke-width="4"/><text x="40" y="60" font-family="sans-serif" font-size="30">P1</text></svg>"#;

    #[test]
    fn c7_split_finds_the_drawing() {
        let a = format!("Here's the idea.\n```svg\n{SVG}\n```\nThe box is P1.");
        let (text, svg) = split(&a);
        assert_eq!(text, "Here's the idea.\nThe box is P1.");
        assert_eq!(svg, Svg::Complete(SVG.into()));
        let (text, svg) = split(&format!("{SVG}\n\nThe box."));
        assert_eq!((text.as_str(), svg), ("The box.", Svg::Complete(SVG.into())));
        assert_eq!(split("Before.\n<svg viewBox=\"0 0 1 1\"><rect"), ("Before.".into(), Svg::Partial));
        assert_eq!(split("No drawing."), ("No drawing.".into(), Svg::None));
        assert_eq!(for_history(&format!("{SVG}\nThe box.")), "[I drew a diagram here.]\nThe box.");
    }

    #[test]
    fn c7_render_draws_shapes_and_text() {
        let font = crate::panel::test_font();
        let img = render(SVG, &[&font], 800, 400).unwrap();
        assert_eq!(img.len(), 800 * 400);
        // The box's top edge (y = 8..12 in the viewBox, ×2) is dark; the middle of the box
        // where the text isn't is white.
        assert!(img[20 * 800 + 200] < 60, "box edge");
        assert!(img[150 * 800 + 360] > 200, "inside the box");
        // The text: some dark pixels around (80..140, 80..120) ×2.
        let dark = (90..120).flat_map(|y| (80..160).map(move |x| (x, y))).filter(|&(x, y)| img[y * 800 + x] < 100).count();
        assert!(dark > 50, "text drawn: {dark}");
        assert!(render("<svg", &[&font], 10, 10).is_err());
        // ∫ isn't in the main font: drawn from the maths font.
        let math = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/fonts/NotoSansMath-Regular.ttf")).unwrap();
        let s = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text x="30" y="80" font-family="sans-serif" font-size="70">∫</text></svg>"#;
        let ink = |img: &[u8]| img.iter().filter(|&&v| v < 100).count();
        let with = render(s, &[&font, &math], 100, 100).unwrap();
        let without = render(s, &[&font], 100, 100).unwrap();
        assert!(ink(&with) > 100, "{}", ink(&with));
        assert_ne!(with, without);
    }
}
