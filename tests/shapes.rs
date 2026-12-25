//! Drawn shapes: how they look, how large they are, and adding and stretching
//! one with the mouse. Pictures go to target/shots.

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use hexavideo::compose::Renderer;
use hexavideo::model::*;
use hexavideo::shape::{ShapeKind, ShapeProps, draw};
use hexavideo::ui::App;

fn save(px: Vec<u8>, w: u32, h: u32, name: &str) {
    std::fs::create_dir_all("target/shots").unwrap();
    image::RgbaImage::from_raw(w, h, px).unwrap().save(format!("target/shots/{name}.png")).unwrap();
}

fn project(w: u32, h: u32) -> Project {
    let mut p = Project { width: w, height: h, ..Default::default() };
    p.set_fps(Fps::new(30, 1));
    p
}

/// Every shape in several styles.
#[test]
fn sheet() {
    let (cols, rows, size) = (ShapeKind::ALL.len(), 5, 150);
    let (w, h) = (cols * size, rows * size);
    let mut p = project(w as u32, h as u32);
    p.background = [40, 44, 60];
    for row in 0..rows {
        for (i, kind) in ShapeKind::ALL.into_iter().enumerate() {
            let mut s = ShapeProps::new(kind, 300);
            match row {
                1 => {
                    (s.round, s.gradient, s.shadow) = (12.0.into(), true, true);
                    s.shadow_offset = [4.0, 6.0];
                }
                2 => (s.fill, s.outline) = (false, 6.0.into()),
                3 => (s.fill, s.outline, s.dash, s.round) = (false, 4.0.into(), 12.0, 8.0.into()),
                4 => (s.outline, s.drawn) = (5.0.into(), 60.0.into()),
                _ => {}
            }
            let id = p.place_generated("s", ClipKind::Shape(Box::new(s)), 0, 10);
            let c = p.clip_mut(id).unwrap();
            let mid = |i: usize, all: usize| (i as f32 + 0.5) * size as f32 - all as f32 / 2.0;
            (c.x, c.y) = (mid(i, w).into(), mid(row, h).into());
            c.scale = 75.0.into();
        }
    }
    let px = Renderer::default().render(&p, 0, w, h, false);
    // Every one of them can be seen.
    for row in 0..rows {
        for (i, k) in ShapeKind::ALL.into_iter().enumerate() {
            let at = |x: usize, y: usize| &px[((row * size + y) * w + i * size + x) * 4..][..3];
            let n = (0..size * size).filter(|j| at(j % size, j / size) != [40, 44, 60]).count();
            assert!(n > 200, "{k:?} in row {row}: {n} pixels");
        }
    }
    save(px, w as u32, h as u32, "shapes");
}

/// Covered area in pixels.
fn area(p: &Project, f: i64) -> f64 {
    let px = Renderer::default().render(p, f, p.width as usize, p.height as usize, true);
    px.chunks_exact(4).map(|c| c[3] as f64 / 255.0).sum()
}

#[test]
fn sizes_are_exact() {
    let mut p = project(400, 300);
    let shape = |kind, w: f32, h: f32| ShapeProps { kind, width: w.into(), height: h.into(), ..Default::default() };
    let id = p.place_generated("s", ClipKind::Shape(Box::new(shape(ShapeKind::Rectangle, 200.0, 100.0))), 0, 60);
    let mut look = |s: ShapeProps, f: i64| {
        p.clip_mut(id).unwrap().kind = ClipKind::Shape(Box::new(s));
        area(&p, f)
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < b * 0.01, "{a} instead of {b}");
    near(look(shape(ShapeKind::Rectangle, 200.0, 100.0), 0), 20000.0);
    near(look(shape(ShapeKind::Ellipse, 200.0, 100.0), 0), 20000.0 * std::f64::consts::FRAC_PI_4);
    near(look(shape(ShapeKind::Triangle, 200.0, 100.0), 0), 10000.0);
    near(look(shape(ShapeKind::Diamond, 200.0, 100.0), 0), 10000.0);
    // Fully rounded, a square is a circle.
    let round = ShapeProps { round: 500.0.into(), ..shape(ShapeKind::Rectangle, 100.0, 100.0) };
    near(look(round, 0), 10000.0 * std::f64::consts::FRAC_PI_4);
    near(look(ShapeProps { outline: 10.0.into(), ..shape(ShapeKind::Line, 200.0, 0.0) }, 0), 2000.0 + 25.0 * std::f64::consts::PI);
    // Its size and its outline can be animated.
    let mut s = shape(ShapeKind::Rectangle, 100.0, 100.0);
    s.width.set_key(0, 100.0);
    s.width.set_key(30, 300.0);
    near(look(s.clone(), 0), 10000.0);
    near(look(s, 30), 30000.0);
    let mut s = ShapeProps { fill: false, outline: 10.0.into(), ..shape(ShapeKind::Rectangle, 100.0, 100.0) };
    s.drawn.set_key(0, 0.0);
    s.drawn.set_key(40, 100.0);
    assert_eq!(look(s.clone(), 0), 0.0);
    near(look(s.clone(), 20), 2000.0); // Halfway, as keys ease in and out.
    near(look(s, 40), 4000.0);
}

/// Odd settings must not stop the program.
#[test]
fn extremes_are_fine() {
    for kind in ShapeKind::ALL {
        for (w, h) in [(0.0, 0.0), (1.0, 8000.0), (8000.0, 1.0), (300.0, 300.0)] {
            for (round, outline, dash, drawn) in [(0.0, 0.0, 0.0, 100.0), (2000.0, 400.0, 0.1, 0.0), (5.0, 3.0, 1000.0, 0.01)] {
                let s = ShapeProps {
                    kind, width: w.into(), height: h.into(), round: round.into(), outline: outline.into(), dash,
                    drawn: drawn.into(), gradient: true, inner: 2.0, points: 60, ..Default::default()
                };
                draw(&s, 0.3);
            }
        }
    }
}

#[test]
fn projects_keep_their_shapes() {
    let mut p = project(640, 360);
    p.place_generated("s", ClipKind::Shape(Box::new(ShapeProps::new(ShapeKind::Star, 360))), 0, 60);
    let f = std::env::temp_dir().join(format!("shapes-{}.{}", std::process::id(), hexavideo::platform::PROJECT_EXT));
    p.save(&f).unwrap();
    let q = Project::load(&f).unwrap();
    std::fs::remove_file(f).unwrap();
    assert_eq!(p.tracks, q.tracks);
}

#[test]
fn add_and_stretch() {
    let mut h: Harness<'static, App> = Harness::builder()
        .with_size(vec2(1300.0, 860.0))
        .with_step_dt(1.0 / 60.0)
        .with_context_setup(hexavideo::ui::setup)
        .wgpu()
        .build_ui_state(|ui, a: &mut App| a.show(ui), App::new(&egui::Context::default(), None));
    let ctx = h.ctx.clone();
    *h.state_mut() = App::new(&ctx, None);
    h.state_mut().dialog = None;
    let rest = |h: &mut Harness<'static, App>| {
        for _ in 0..60 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    };
    rest(&mut h);
    h.get_by_label("Create").click();
    rest(&mut h);
    h.get_by_label("Star").click();
    rest(&mut h);
    let shape = |h: &Harness<'static, App>| {
        let c = h.state().p.tracks.iter().flat_map(|t| &t.clips).next().expect("a clip was added").clone();
        let ClipKind::Shape(s) = c.kind else { panic!("not a shape") };
        assert_eq!((c.x.value, c.y.value, c.scale.value), (0.0, 0.0, 100.0));
        (s.kind, s.width.value, s.height.value)
    };
    assert_eq!(shape(&h), (ShapeKind::Star, 380.0, 380.0));
    h.render().unwrap().save("target/shots/shape-added.png").unwrap();
    // Find the white handle in the middle of the right side.
    let img = h.render().unwrap();
    let mid = MIDDLE;
    let x = (mid.x as u32 + 20..mid.x as u32 + 250).find(|x| (0..3).all(|i| img.get_pixel(*x, mid.y as u32).0[i] > 250)).expect("a handle") as f32;
    let from = Pos2::new(x + 3.0, mid.y);
    let to = mid + (from - mid) * 1.5;
    let mut send = |e: Event| {
        h.event(e);
        h.step();
    };
    send(Event::PointerMoved(from));
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    send(button(from, true));
    for i in 1..=5 {
        send(Event::PointerMoved(from + (to - from) * i as f32 / 5.0));
    }
    send(button(to, false));
    rest(&mut h);
    h.render().unwrap().save("target/shots/shape-stretched.png").unwrap();
    let (_, w, tall) = shape(&h);
    assert!((w - 570.0).abs() < 12.0 && tall == 380.0, "{w} x {tall}");
}

/// The middle of the preview in this window.
const MIDDLE: Pos2 = Pos2::new(650.0, 245.5);
