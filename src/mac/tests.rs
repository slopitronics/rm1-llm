use super::*;
use crate::mac::proto::Patch;

const SCREEN: (u32, u32) = (1404, 1872);
const ICON: u32 = 88;

/// No fonts in tests: labels draw nothing.
struct NoLabels;
impl Labels for NoLabels {
    fn label(&self, _: &mut [u8], _: usize, _: usize, _: Rect, _: &str, _: bool, _: f32) {}
}

fn at(t0: Instant, ms: u64) -> Instant {
    t0 + Duration::from_millis(ms)
}

fn session(t0: Instant) -> Session {
    let mut s = Session::new(t0, SCREEN, ICON, Tuning::default(), Source::Network, Some(Source::Local));
    s.open();
    s
}

/// A running 512 × 342 Mac frame, with these pixels (Mac coordinates) black in `rect`.
fn frame(seq: u64, rect: Rect, black: &[(u32, u32)]) -> Event {
    let rb = rect.w.div_ceil(8) as usize;
    let mut bits = vec![0u8; rb * rect.h as usize];
    for &(x, y) in black {
        let (x, y) = (x - rect.x, y - rect.y);
        bits[y as usize * rb + (x / 8) as usize] |= 0x80 >> (x % 8);
    }
    Event::Frame(Frame { seq, state: State::Running, msg: String::new(), size: (512, 342), patch: Some(Patch { rect, bits }) })
}

fn sends(out: &[Out]) -> Vec<Input> {
    out.iter().flat_map(|o| if let Out::Send(v) = o { v.clone() } else { Vec::new() }).collect()
}

fn paints(out: &[Out]) -> Vec<(Rect, Wave)> {
    out.iter().filter_map(|o| if let Out::Paint { rect, wave } = o { Some((*rect, *wave)) } else { None }).collect()
}

fn finger(id: i32, (x, y): (f32, f32)) -> Contact {
    Contact { id, x, y, major: 8 }
}

fn centre_of(s: &Session, label: &str) -> (f32, f32) {
    let r = s.layout().keys.iter().find(|k| k.0.label == label).unwrap_or_else(|| panic!("no key {label}")).1;
    ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32)
}

fn button(s: &Session, b: BarButton) -> (f32, f32) {
    let r = s.layout().buttons.iter().find(|x| x.0 == b).unwrap().1;
    ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32)
}

fn pen(x: f32, y: f32, down: bool) -> PenFrame {
    PenFrame { in_range: true, down, x, y }
}

#[test]
fn mac1_opens_on_the_whole_screen_starting() {
    let t0 = Instant::now();
    let mut s = Session::new(t0, SCREEN, ICON, Tuning::default(), Source::Network, Some(Source::Local));
    assert_eq!(paints(&s.open()), vec![(Rect { x: 0, y: 0, w: 1404, h: 1872 }, Wave::Full)]);
    assert_eq!(s.status(), "Starting the Mac…");
    // The service's loading message, then Wi-Fi trouble, show in the bar.
    let out = s.on_event(at(t0, 10), Event::Frame(Frame { seq: 1, state: State::Starting, msg: "Loading data files… (3/4)".into(), size: (0, 0), patch: None }));
    assert_eq!(paints(&out), vec![(s.layout().status, Wave::Clean)]);
    assert_eq!(s.status(), "Loading data files… (3/4)");
    s.on_event(at(t0, 20), Event::Failed("Mac: Can't reach model server (refused)".into()));
    assert!(s.status().contains("refused"));
}

#[test]
fn mac4_frames_paint_fast_at_most_every_interval_then_clean() {
    let t0 = Instant::now();
    let mut s = session(t0);
    // The first frame lays out the Mac and paints everything; its pixels paint fast.
    let out = s.on_event(at(t0, 0), frame(1, Rect { x: 0, y: 0, w: 512, h: 342 }, &[(10, 5), (11, 6)]));
    let p = paints(&out);
    assert_eq!(p[0], (Rect { x: 0, y: 0, w: 1404, h: 1872 }, Wave::Full));
    assert_eq!(p.last(), Some(&(Rect { x: 190 + 20, y: 126 + 10, w: 4, h: 4 }, Wave::Fast)));
    // Within 120 ms: kept; the tick after it: both changes at once.
    assert!(paints(&s.on_event(at(t0, 50), frame(2, Rect { x: 0, y: 0, w: 512, h: 342 }, &[(10, 5), (11, 6), (100, 100)]))).is_empty());
    assert!(paints(&s.on_event(at(t0, 80), frame(3, Rect { x: 96, y: 96, w: 16, h: 16 }, &[(100, 100), (101, 101)]))).is_empty());
    assert_eq!(paints(&s.on_tick(at(t0, 120))), vec![(Rect { x: 190 + 200, y: 126 + 200, w: 4, h: 4 }, Wave::Fast)]);
    // Still for 3 s: one clean refresh of the Mac, then nothing.
    assert!(paints(&s.on_tick(at(t0, 3000))).is_empty());
    assert_eq!(paints(&s.on_tick(at(t0, 3120))), vec![(s.layout().view.area, Wave::Clean)]);
    assert!(paints(&s.on_tick(at(t0, 9000))).is_empty());
    // A patch that changes nothing paints nothing.
    assert!(paints(&s.on_event(at(t0, 9100), frame(4, Rect { x: 96, y: 96, w: 16, h: 16 }, &[(100, 100), (101, 101)]))).is_empty());
}

#[test]
fn mac2_render_shows_the_mac_scaled_and_the_keys() {
    let t0 = Instant::now();
    let mut s = session(t0);
    s.on_event(t0, frame(1, Rect { x: 0, y: 0, w: 512, h: 342 }, &[(0, 0), (511, 341)]));
    let full = Rect { x: 0, y: 0, w: 1404, h: 1872 };
    let g = s.render(full, &NoLabels);
    let px = |x: u32, y: u32| g[(y * 1404 + x) as usize];
    // Mac (0, 0) is 2 × 2 black at (190, 126); (1, 0) is white; (511, 341) at the far corner.
    assert_eq!((px(190, 126), px(191, 127), px(192, 126)), (0, 0, 255));
    assert_eq!(px(190 + 1023, 126 + 683), 0);
    // The bezel, the bar's top line, a key's outline.
    assert_eq!(px(180, 400), 0);
    assert_eq!(px(700, 936), 0);
    let up = s.layout().keys.iter().find(|k| k.0.label == "↑").unwrap().1;
    assert_eq!(px(up.x, up.y + 20), 0);
    assert_eq!(px(up.x + 20, up.y + 20), 255);
    // A fast paint's area renders just those Mac pixels.
    let r = Rect { x: 190, y: 126, w: 4, h: 2 };
    assert_eq!(s.render(r, &NoLabels), vec![0, 0, 255, 255, 0, 0, 255, 255]);
}

#[test]
fn mac5_pen_hover_moves_the_pointer_and_its_tip_clicks() {
    let t0 = Instant::now();
    let mut s = session(t0);
    // Hover at Mac (100, 50), then again within 40 ms: held back until the tick.
    assert_eq!(sends(&s.on_pen(at(t0, 0), pen(390.0, 226.0, false))), vec![Input::Move { x: 100, y: 50 }]);
    assert!(sends(&s.on_pen(at(t0, 10), pen(392.0, 226.0, false))).is_empty());
    assert!(sends(&s.on_tick(at(t0, 20))).is_empty());
    assert_eq!(sends(&s.on_tick(at(t0, 40))), vec![Input::Move { x: 101, y: 50 }]);
    // Nothing for hovering off the Mac.
    assert!(sends(&s.on_pen(at(t0, 100), pen(100.0, 1000.0, false))).is_empty());
    // Tip down: move there, button down; dragging moves; lifting lets go.
    assert_eq!(sends(&s.on_pen(at(t0, 200), pen(390.0, 226.0, true))), vec![Input::Move { x: 100, y: 50 }, Input::Button(true)]);
    assert_eq!(sends(&s.on_pen(at(t0, 210), pen(400.0, 236.0, true))), vec![Input::Move { x: 105, y: 55 }]);
    assert_eq!(sends(&s.on_pen(at(t0, 220), pen(400.0, 236.0, false))), vec![Input::Button(false)]);
}

#[test]
fn mac7_fingers_hold_keys_slide_between_them_and_chord() {
    let t0 = Instant::now();
    let mut s = session(t0);
    let (right, upright, shift) = (centre_of(&s, "→"), centre_of(&s, "↗"), centre_of(&s, "Shift"));
    assert_eq!(sends(&s.on_touch(at(t0, 0), vec![finger(1, right)], false)), vec![Input::Key("ArrowRight", true)]);
    // Held: no repeats from the tablet (the Mac repeats by itself).
    assert!(sends(&s.on_touch(at(t0, 10), vec![finger(1, right)], false)).is_empty());
    // Slide up to ↗: ↑ joins.
    assert_eq!(sends(&s.on_touch(at(t0, 20), vec![finger(1, upright)], false)), vec![Input::Key("ArrowUp", true)]);
    // The other thumb holds Shift: modifiers go down before keys.
    assert_eq!(sends(&s.on_touch(at(t0, 30), vec![finger(1, upright), finger(2, shift)], false)), vec![Input::Key("Shift", true)]);
    // All lifted: keys up, then modifiers.
    assert_eq!(
        sends(&s.on_touch(at(t0, 40), vec![], false)),
        vec![Input::Key("ArrowRight", false), Input::Key("ArrowUp", false), Input::Key("Shift", false)]
    );
}

#[test]
fn mac7_keyboard_modifiers_latch_for_the_next_key() {
    let t0 = Instant::now();
    let mut s = session(t0);
    let board = button(&s, BarButton::Board);
    s.on_touch(at(t0, 0), vec![finger(1, board)], false);
    let out = s.on_touch(at(t0, 10), vec![], false);
    assert_eq!(paints(&out), vec![(Rect { x: 0, y: 952, w: 1404, h: 920 }, Wave::Clean)], "the keys and the button");
    let (cmd, q) = (centre_of(&s, "Cmd"), centre_of(&s, "q"));
    assert!(sends(&s.on_touch(at(t0, 20), vec![finger(2, cmd)], false)).is_empty());
    s.on_touch(at(t0, 30), vec![], false);
    assert_eq!(s.status(), "Next key with Cmd");
    assert_eq!(sends(&s.on_touch(at(t0, 40), vec![finger(3, q)], false)), vec![Input::Key("Meta", true), Input::Key("KeyQ", true)]);
    assert_eq!(sends(&s.on_touch(at(t0, 50), vec![], false)), vec![Input::Key("KeyQ", false), Input::Key("Meta", false)]);
    assert_eq!(s.status(), "Starting the Mac…", "the latch is used up");
    // Tapped twice: dropped.
    for t in [60, 80] {
        s.on_touch(at(t0, t), vec![finger(t as i32, cmd)], false);
        s.on_touch(at(t0, t + 10), vec![], false);
    }
    assert_eq!(sends(&s.on_touch(at(t0, 100), vec![finger(9, q)], false)), vec![Input::Key("KeyQ", true)]);
}

#[test]
fn mac6_hardware_buttons_are_arrows() {
    let t0 = Instant::now();
    let mut s = session(t0);
    use crate::app::{KEY_HOME, KEY_LEFT, KEY_POWER};
    assert_eq!(sends(&s.on_key(t0, KEY_LEFT, true)), vec![Input::Key("ArrowLeft", true)]);
    assert_eq!(sends(&s.on_key(t0, KEY_HOME, true)), vec![Input::Key("ArrowDown", true)]);
    assert_eq!(sends(&s.on_key(t0, KEY_LEFT, false)), vec![Input::Key("ArrowLeft", false)]);
    assert!(s.on_key(t0, KEY_POWER, true).is_empty());
    // A touch key and a button on the same arrow: up only when both are.
    let down = centre_of(&s, "↓");
    assert!(sends(&s.on_touch(t0, vec![finger(1, down)], false)).is_empty());
    assert!(sends(&s.on_key(t0, KEY_HOME, false)).is_empty());
    assert_eq!(sends(&s.on_touch(t0, vec![], false)), vec![Input::Key("ArrowDown", false)]);
}

#[test]
fn mac7_palms_and_big_contacts_are_ignored_but_the_pen_presses_keys() {
    let t0 = Instant::now();
    let mut s = session(t0);
    let right = centre_of(&s, "→");
    assert!(sends(&s.on_touch(t0, vec![finger(1, right)], true)).is_empty(), "the pen is near: a palm");
    assert!(sends(&s.on_touch(t0, vec![finger(1, right)], false)).is_empty(), "still that palm");
    assert!(sends(&s.on_touch(t0, vec![Contact { id: 2, x: right.0, y: right.1, major: 30 }], false)).is_empty());
    s.on_touch(t0, vec![], false);
    assert_eq!(sends(&s.on_pen(t0, pen(right.0, right.1, true))), vec![Input::Key("ArrowRight", true)]);
    assert_eq!(sends(&s.on_pen(t0, pen(right.0, right.1, false))), vec![Input::Key("ArrowRight", false)]);
}

#[test]
fn mac5_a_finger_on_the_mac_is_the_mouse_too() {
    let t0 = Instant::now();
    let mut s = session(t0);
    assert_eq!(sends(&s.on_touch(t0, vec![finger(1, (390.0, 226.0))], false)), vec![Input::Move { x: 100, y: 50 }, Input::Button(true)]);
    // A second finger on the Mac doesn't take the mouse; the pen's hover doesn't move it.
    assert!(sends(&s.on_touch(t0, vec![finger(1, (390.0, 226.0)), finger(2, (600.0, 300.0))], false)).is_empty());
    assert!(sends(&s.on_pen(t0, pen(700.0, 400.0, false))).is_empty());
    assert_eq!(sends(&s.on_touch(t0, vec![], false)), vec![Input::Button(false)]);
}

#[test]
fn mac1_close_lets_go_of_everything_and_exits() {
    let t0 = Instant::now();
    let mut s = session(t0);
    let (right, close) = (centre_of(&s, "→"), button(&s, BarButton::Close));
    s.on_touch(t0, vec![finger(1, right)], false);
    s.on_touch(t0, vec![finger(1, right), finger(2, close)], false);
    // Slid off the button before lifting: nothing.
    s.on_touch(t0, vec![finger(1, right), finger(2, (5.0, 1000.0))], false);
    assert!(!s.on_touch(t0, vec![finger(1, right)], false).contains(&Out::Exit));
    s.on_touch(t0, vec![finger(1, right), finger(3, close)], false);
    let out = s.on_touch(t0, vec![finger(1, right)], false);
    assert_eq!(out, vec![Out::Send(vec![Input::Key("ArrowRight", false)]), Out::Exit]);
}

#[test]
fn mac4_clean_button_repaints_everything_with_a_flash() {
    let t0 = Instant::now();
    let mut s = session(t0);
    let clean = button(&s, BarButton::Clean);
    s.on_touch(t0, vec![finger(1, clean)], false);
    assert_eq!(paints(&s.on_touch(t0, vec![], false)), vec![(Rect { x: 0, y: 0, w: 1404, h: 1872 }, Wave::Full)]);
}

#[test]
fn mac10_logs_rates() {
    let t0 = Instant::now();
    let mut s = session(t0);
    s.on_event(t0, frame(1, Rect { x: 0, y: 0, w: 8, h: 1 }, &[(1, 0)]));
    let out = s.on_tick(at(t0, 10_000));
    assert!(out.iter().any(|o| matches!(o, Out::Log(l) if l.starts_with("mac: 0.1 frames/s"))), "{out:?}");
}

#[test]
fn mac12_switch_lets_go_and_asks_for_the_other_mac() {
    let t0 = Instant::now();
    let mut s = session(t0);
    s.on_event(at(t0, 0), frame(1, Rect { x: 0, y: 0, w: 512, h: 342 }, &[]));
    assert_eq!(s.status(), "Infinite Mac");
    s.on_key(at(t0, 10), crate::app::KEY_LEFT, true);
    let b = button(&s, BarButton::Switch);
    s.on_touch(at(t0, 20), vec![finger(1, b)], false);
    let out = s.on_touch(at(t0, 30), Vec::new(), false);
    assert_eq!(sends(&out), vec![Input::Key("ArrowLeft", false)], "keys up before leaving");
    assert_eq!(out.last(), Some(&Out::Switch(Source::Local)));
    // With one place to run, no Switch button.
    let s = Session::new(t0, SCREEN, ICON, Tuning::default(), Source::Local, None);
    assert!(s.layout().buttons.iter().all(|b| b.0 != BarButton::Switch));
}

/// A view point of `s` as the screen sees it (what touch and pen report).
fn on_screen_at(s: &Session, (x, y): (f32, f32)) -> (f32, f32) {
    let r = s.rotation().to_screen(Rect { x: x as u32, y: y as u32, w: 1, h: 1 });
    (r.x as f32 + 0.5, r.y as f32 + 0.5)
}

fn on_pen_at(s: &Session, x: f32, y: f32) -> PenFrame {
    let (x, y) = on_screen_at(s, (x, y));
    pen(x, y, true)
}

fn tap_button(s: &mut Session, t: Instant, b: BarButton) -> Vec<Out> {
    let at = on_screen_at(s, button(s, b));
    s.on_touch(t, vec![finger(9, at)], false);
    s.on_touch(t, vec![], false)
}

#[test]
fn mac17_turn_lays_out_landscape_and_maps_touch_and_pen() {
    let t0 = Instant::now();
    let mut s = session(t0);
    s.on_event(at(t0, 0), frame(1, Rect { x: 0, y: 0, w: 512, h: 342 }, &[(0, 0)]));
    s.on_key(at(t0, 5), crate::app::KEY_LEFT, true);
    let out = tap_button(&mut s, at(t0, 10), BarButton::Turn);
    assert_eq!(sends(&out), vec![Input::Key("ArrowLeft", false)], "let go first");
    assert_eq!(paints(&out).last(), Some(&(Rect { x: 0, y: 0, w: 1404, h: 1872 }, Wave::Full)));
    assert_eq!(s.view_prefs(), (Orientation::Landscape, 2));
    assert_eq!(s.layout().screen, (1872, 1404));
    // A finger on the landscape ↑ (where the screen reports it) presses ↑.
    let up = on_screen_at(&s, centre_of(&s, "↑"));
    assert_eq!(sends(&s.on_touch(at(t0, 20), vec![finger(1, up)], false)), vec![Input::Key("ArrowUp", true)]);
    s.on_touch(at(t0, 30), vec![], false);
    // The pen hovering at the shown Mac's top-left corner points at Mac (0, 0).
    let m = s.layout().view.shown();
    let (x, y) = on_screen_at(&s, (m.x as f32, m.y as f32));
    assert_eq!(sends(&s.on_pen(at(t0, 2000), pen(x, y, false))), vec![Input::Move { x: 0, y: 0 }]);
    // Rendered for the screen, the Mac's black pixel (0, 0) is where the screen shows it.
    let r = s.rotation().to_screen(Rect { x: m.x, y: m.y, w: 2, h: 2 });
    assert!(s.render(r, &NoLabels).iter().all(|&v| v == 0), "a 2 × 2 black square at {r:?}");
    // And back.
    tap_button(&mut s, at(t0, 3000), BarButton::Turn);
    assert_eq!(s.layout().screen, (1404, 1872));
}

#[test]
fn mac18_zoom_crops_and_the_window_follows_the_pen() {
    let t0 = Instant::now();
    let mut s = session(t0);
    s.on_event(at(t0, 0), frame(1, Rect { x: 0, y: 0, w: 512, h: 342 }, &[(500, 10)]));
    let out = tap_button(&mut s, at(t0, 10), BarButton::Zoom);
    assert_eq!(s.view_prefs().1, 3);
    assert_eq!(paints(&out)[0], (s.layout().view.area, Wave::Clean));
    tap_button(&mut s, at(t0, 20), BarButton::Zoom);
    assert_eq!(s.view_prefs().1, 4);
    assert_eq!(s.layout().view.window(), Rect { x: 0, y: 0, w: 343, h: 226 }, "from the top left");
    // The pen near the right edge: the window moves right, all of it painted fast.
    let m = s.layout().view.shown();
    let out = s.on_pen(at(t0, 2000), pen((m.x + m.w - 4) as f32, (m.y + 40) as f32, false));
    assert!(paints(&out).contains(&(s.layout().view.area, Wave::Fast)));
    assert_eq!(s.layout().view.window().x, 512 - 343);
    // Mac pixel (500, 10), off the window at first, is on the screen now.
    let r = s.layout().view.on_screen(Rect { x: 500, y: 10, w: 1, h: 1 }).unwrap();
    assert!(s.render(r, &NoLabels).iter().all(|&v| v == 0));
    tap_button(&mut s, at(t0, 3000), BarButton::Zoom);
    assert_eq!(s.view_prefs().1, 2, "round to 2× again");
    assert!(s.layout().view.whole());
}

/// Writes the whole screen in each arrangement to `$RM1_MAC_SHEET/*.png`, with the Mac showing
/// the 1-bit PNG `$RM1_MAC_PNG` (512 × 342), to look at:
/// `RM1_MAC_SHEET=/tmp RM1_MAC_PNG=boot.png cargo test mac_screens -- --ignored`.
#[test]
#[ignore]
fn mac_screens() {
    let (Ok(dir), Ok(png)) = (std::env::var("RM1_MAC_SHEET"), std::env::var("RM1_MAC_PNG")) else { return };
    let (w, h, buf) = crate::capture::decode_png_g4(&std::fs::read(png).unwrap()).unwrap();
    let black: Vec<(u32, u32)> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| buf[(y * w + x) as usize] < 8).collect();
    let panel = crate::panel::Panel::new(crate::panel::test_font(), 32.0, 40, 1404, 1872).unwrap();
    let t0 = Instant::now();
    for (name, turn, zooms, write) in [
        ("portrait-2x", false, 0, false),
        ("portrait-4x", false, 2, false),
        ("landscape-3x", true, 1, false),
        ("landscape-4x", true, 2, false),
        ("portrait-write", false, 0, true),
        ("landscape-write", true, 1, true),
    ] {
        let mut s = session(t0);
        s.on_event(at(t0, 0), frame(1, Rect { x: 0, y: 0, w, h }, &black));
        if turn {
            tap_button(&mut s, at(t0, 10), BarButton::Turn);
        }
        for i in 0..zooms {
            tap_button(&mut s, at(t0, 20 + i), BarButton::Zoom);
        }
        if write {
            tap_button(&mut s, at(t0, 30), BarButton::Write);
            let ink = s.writing().unwrap().ink;
            // A scribble, and a note.
            for i in 0..40u64 {
                let (x, y) = (ink.x as f32 + 60.0 + 8.0 * i as f32, ink.y as f32 + 60.0 + 30.0 * ((i as f32) / 3.0).sin());
                let f = on_pen_at(&s, x, y);
                s.on_pen(at(t0, 100 + i), f);
            }
            s.on_read(Ok("Hello, Mac".into()));
        }
        let px = s.render(Rect { x: 0, y: 0, w: 1404, h: 1872 }, &panel);
        let (img, iw, ih) = if turn {
            // Upright, as the reader sees it.
            let mut up = vec![0u8; px.len()];
            for y in 0..1872usize {
                for x in 0..1404usize {
                    up[(1403 - x) * 1872 + y] = px[y * 1404 + x];
                }
            }
            (up, 1872, 1404)
        } else {
            (px, 1404, 1872)
        };
        let g4: Vec<u8> = img.iter().map(|v| v / 17).collect();
        std::fs::write(format!("{dir}/{name}.png"), crate::capture::encode_png4(&g4, iw, ih).unwrap()).unwrap();
    }
}

#[test]
fn mac19_write_type_and_the_text_is_typed() {
    let t0 = Instant::now();
    let mut s = session(t0);
    s.on_event(at(t0, 0), frame(1, Rect { x: 0, y: 0, w: 512, h: 342 }, &[]));
    let out = tap_button(&mut s, at(t0, 10), BarButton::Write);
    let w = s.writing().expect("the writing area").clone();
    assert_eq!(w.area, s.layout().write);
    assert!(paints(&out).iter().any(|(r, _)| r.y <= w.area.y && r.y + r.h >= w.area.y + w.area.h));
    // The keys it covers are gone; its own Space is a key like any.
    let space = w.keys.iter().find(|k| k.0.label == "Space").unwrap().1;
    let sp = ((space.x + 5) as f32, (space.y + 5) as f32);
    assert_eq!(sends(&s.on_touch(at(t0, 20), vec![finger(1, sp)], false)), vec![Input::Key("Space", true)]);
    s.on_touch(at(t0, 30), vec![], false);
    let shift = s.layout().keys.iter().find(|k| k.0.label == "Shift").unwrap().1;
    assert!(sends(&s.on_touch(at(t0, 40), vec![finger(2, ((shift.x + 5) as f32, (shift.y + 5) as f32))], false)).is_empty());
    s.on_touch(at(t0, 50), vec![], false);
    // The pen writes (it doesn't click or move the Mac), the ink painted fast.
    let (x, y) = ((w.ink.x + 100) as f32, (w.ink.y + 100) as f32);
    let mut out = Vec::new();
    for (i, dx) in [0.0, 20.0, 40.0, 60.0].iter().enumerate() {
        out.extend(s.on_pen(at(t0, 100 + 60 * i as u64), pen(x + dx, y + dx / 2.0, true)));
    }
    out.extend(s.on_pen(at(t0, 400), pen(x + 60.0, y + 30.0, false)));
    out.extend(s.on_tick(at(t0, 500)));
    assert!(sends(&out).is_empty(), "{:?}", sends(&out));
    assert!(paints(&out).iter().any(|&(r, wave)| wave == Wave::Fast && r.x <= x as u32 && r.y <= y as u32));
    assert_eq!(s.writing().unwrap().strokes.len(), 1);
    // Type: the writing goes to be read, and is wiped.
    let ty = s.writing().unwrap().buttons.iter().find(|b| b.0 == writing::WriteButton::Type).unwrap().1;
    let tp = ((ty.x + 5) as f32, (ty.y + 5) as f32);
    s.on_pen(at(t0, 600), pen(tp.0, tp.1, true));
    let out = s.on_pen(at(t0, 650), pen(tp.0, tp.1, false));
    let Some(Out::Read { grey, w: iw, h: ih }) = out.iter().find(|o| matches!(o, Out::Read { .. })) else { panic!("{out:?}") };
    assert_eq!(grey.len(), (*iw * *ih) as usize);
    assert!(s.writing().unwrap().strokes.is_empty() && s.writing().unwrap().reading);
    assert_eq!(s.writing().unwrap().note, "Reading your writing…");
    // The reading comes: typed, and shown.
    let out = s.on_read(Ok("Hi!\n".into()));
    assert_eq!(sends(&out), vec![Input::Type("KeyH", true), Input::Type("KeyI", false), Input::Type("Digit1", true)]);
    assert_eq!(s.writing().unwrap().note, "Typed: Hi!");
    assert_eq!(s.on_read(Ok("?".into())).len(), 1, "nothing typed, the note painted");
    assert_eq!(s.writing().unwrap().note, "Couldn't read that: write again");
    // ✎ again: the keys come back.
    tap_button(&mut s, at(t0, 800), BarButton::Write);
    assert!(s.writing().is_none());
    assert_eq!(sends(&s.on_touch(at(t0, 900), vec![finger(3, ((shift.x + 5) as f32, (shift.y + 5) as f32))], false)), vec![Input::Key("Shift", true)]);
}
