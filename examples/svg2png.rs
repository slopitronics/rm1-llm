//! C7 spike: render an SVG the model wrote the way the panel would: fit into W×H, on white,
//! greyscale. `cargo run --example svg2png -- in.svg out.png [W H]`
use resvg::{tiny_skia, usvg};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (w, h) = (a.get(2).map_or(1324, |v| v.parse().unwrap()), a.get(3).map_or(800, |v| v.parse().unwrap()));
    let data = std::fs::read(&a[0]).unwrap();
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    // Generic families map to Arial etc. by default; use the tablet's font for all of them.
    opt.font_family = "Noto Sans".into();
    let db = opt.fontdb_mut();
    db.set_sans_serif_family("Noto Sans");
    db.set_serif_family("Noto Sans");
    db.set_monospace_family("Noto Sans");
    let t0 = std::time::Instant::now();
    let tree = match usvg::Tree::from_data(&data, &opt) {
        Ok(t) => t,
        Err(e) => return eprintln!("{}: not a valid SVG: {e}", a[0]),
    };
    let size = tree.size();
    let s = (w as f32 / size.width()).min(h as f32 / size.height());
    let mut pm = tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(tiny_skia::Color::WHITE);
    let dx = (w as f32 - size.width() * s) / 2.0;
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s).post_translate(dx, 0.0), &mut pm.as_mut());
    // Greyscale, 16 levels, as the tablet would show it.
    for px in pm.data_mut().chunks_mut(4) {
        let l = ((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8;
        let g = (l >> 4) * 17;
        px[0] = g;
        px[1] = g;
        px[2] = g;
    }
    pm.save_png(&a[1]).unwrap();
    eprintln!("{} -> {} ({:.0}x{:.0} scaled {s:.2}) in {:?}", a[0], a[1], size.width(), size.height(), t0.elapsed());
}
