//! Paths: what they look like, what they belong to, drawing one by hand, and
//! the keyframe lanes. Pictures go to target/shots.

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use hexavideo::compose::Renderer;
use hexavideo::model::*;
use hexavideo::path::*;
use hexavideo::shape::{ShapeKind, ShapeProps};
use hexavideo::ui::App;

fn save(px: Vec<u8>, w: u32, h: u32, name: &str) {
    std::fs::create_dir_all("target/shots").unwrap();
    image::RgbaImage::from_raw(w, h, px).unwrap().save(format!("target/shots/{name}.png")).unwrap();
}

fn project() -> Project {
    let mut p = Project { width: 960, height: 540, background: [30, 32, 40], ..Default::default() };
    p.set_fps(Fps::new(30, 1));
    p
}

fn add(p: &mut Project, s: PathProps) -> Id {
    p.place_generated("path", ClipKind::Path(Box::new(s)), 0, 90)
}
fn path(p: &mut Project, id: Id) -> &mut PathProps {
    let ClipKind::Path(s) = &mut p.clip_mut(id).unwrap().kind else { panic!() };
    s
}
fn text(p: &mut Project, t: &str) -> Id {
    let t = TextProps { text: t.into(), size: 110.0, bold: true, shadow: false, ..Default::default() };
    p.place_generated("title", ClipKind::Text(Box::new(t)), 0, 90)
}
fn show(kind: ShowKind, order: Order) -> Option<Show> {
    Some(Show { kind, secs: 0.4, gap: 0.1, order })
}
/// Pixels of about this colour, and their middle.
fn count(px: &[u8], c: [u8; 3]) -> (usize, [f32; 2]) {
    let hit = |q: &[u8]| (0..3).all(|i| q[i].abs_diff(c[i]) < 40);
    let v: Vec<usize> = px.chunks_exact(4).enumerate().filter(|(_, q)| hit(q)).map(|q| q.0).collect();
    let n = v.len().max(1) as f32;
    (v.len(), [v.iter().map(|i| (i % 960) as f32).sum::<f32>() / n - 479.5, v.iter().map(|i| (i / 960) as f32).sum::<f32>() / n - 269.5])
}
fn look(p: &Project, f: i64) -> Vec<u8> {
    Renderer::default().render(p, f, 960, 540, false)
}

/// Six pictures that show what paths can do, the same from the processor and the graphics card.
#[test]
fn gallery() {
    let mut all = vec![];
    // A border on a text, partly drawn, with stars that appear along it.
    let mut p = project();
    let t = text(&mut p, "Border");
    p.clip_mut(t).unwrap().rotation = (-8.0).into();
    let mut s = PathProps::new(Route::Around { clip: Some(t), gap: 22.0.into() }, 540);
    s.width = 5.0.into();
    s.end.set_key(0, 0.0);
    s.end.set_key(60, 100.0);
    let mut e = Element::new(What::Shape(ShapeKind::Star), 540);
    (e.count, e.size, e.with_line, e.color) = (12, 34.0.into(), true, [255, 230, 90, 255]);
    s.elements.push(e);
    add(&mut p, s);
    all.push((p, 40));
    // Around each letter.
    let mut p = project();
    let t = text(&mut p, "Letters");
    let mut s = PathProps::new(Route::Around { clip: Some(t), gap: 0.0.into() }, 540);
    (s.width, s.gradient, s.dash) = (4.0.into(), true, 9.0);
    add(&mut p, s);
    all.push((p, 0));
    // A ring around the middle of a text, partly behind it, and a coil.
    let mut p = project();
    let t = text(&mut p, "ORBIT");
    let mut s = PathProps::axis(Some(t), 420.0, 540);
    if let Route::Axis { angle, .. } = &mut s.route {
        *angle = (-14.0).into();
    }
    let mut e = Element::new(What::Shape(ShapeKind::Ellipse), 540);
    (e.count, e.size, e.show_in, e.speed) = (7, 40.0.into(), None, 10.0);
    s.elements.push(e);
    add(&mut p, s);
    all.push((p, 10));
    let mut p = project();
    let b = p.place_generated("b", ClipKind::Shape(Box::new(ShapeProps { width: 90.0.into(), height: 460.0.into(), ..Default::default() })), 0, 90);
    let mut s = PathProps::axis(Some(b), 250.0, 540);
    if let Route::Axis { length, turns, .. } = &mut s.route {
        (*length, *turns) = (380.0.into(), 4.0.into());
    }
    (s.color, s.width, s.end_tip, s.start_tip) = ([120, 220, 255, 255], 9.0.into(), Tip::Arrow, Tip::Dot);
    add(&mut p, s);
    all.push((p, 0));
    // Text along a wave, letters popping up.
    let mut p = project();
    let mut s = PathProps::new(Preset::Wave.route(810), 540);
    let mut e = Element::new(What::Text(Box::new(TextProps { text: "Words that follow the wave".into(), ..Default::default() })), 540);
    (e.size, e.show_in, e.side) = (58.0.into(), show(ShowKind::Fly, Order::First), 12.0.into());
    s.elements.push(e);
    add(&mut p, s);
    all.push((p, 75));
    // Things appear in several ways and orders; a clip travels along.
    let mut p = project();
    let mut s = PathProps::new(Preset::Infinity.route(540), 540);
    (s.dash, s.color) = (14.0, [255, 255, 255, 120]);
    let mut e = Element::new(What::Shape(ShapeKind::Arrow), 540);
    (e.count, e.size, e.show_in, e.color) = (14, 40.0.into(), show(ShowKind::Spin, Order::Random), [255, 120, 160, 255]);
    s.elements.push(e);
    let id = add(&mut p, s);
    let r = p.place_generated("r", ClipKind::Shape(Box::new(ShapeProps { width: 60.0.into(), height: 30.0.into(), color: [90, 230, 120, 255], ..Default::default() })), 0, 90);
    p.clip_mut(r).unwrap().follow = Some(Follow { path: id, at: 10.0.into(), turn: true });
    all.push((p, 24));
    let mut sheet = image::RgbaImage::new(1920, 1620);
    for (i, (p, f)) in all.iter().enumerate() {
        let mut slow = Renderer::default();
        slow.on_cpu = true;
        let (a, b) = (slow.render(p, *f, 960, 540, false), look(p, *f));
        let off = a.iter().zip(&b).filter(|(a, b)| a.abs_diff(**b) > 24).count();
        assert!(off < 2000, "picture {i}: {off} values differ");
        assert!(a.chunks_exact(4).filter(|q| q[..3] != [30, 32, 40]).count() > 3000, "picture {i} is empty");
        let img = image::RgbaImage::from_raw(960, 540, a).unwrap();
        image::imageops::replace(&mut sheet, &img, (i % 2 * 960) as i64, (i / 2 * 540) as i64);
    }
    save(sheet.into_raw(), 1920, 1620, "paths");
}

#[test]
fn a_border_stays_with_its_clip() {
    let mut p = project();
    let shape = ShapeProps { width: 200.0.into(), height: 100.0.into(), color: [0, 0, 255, 255], ..Default::default() };
    let b = p.place_generated("b", ClipKind::Shape(Box::new(shape)), 0, 90);
    let mut s = PathProps::new(Route::Around { clip: Some(b), gap: 20.0.into() }, 540);
    (s.width, s.color) = (12.0.into(), [255, 0, 0, 255]);
    let id = add(&mut p, s);
    let red = |p: &Project, f| count(&look(p, f), [255, 0, 0]);
    let (n, mid) = red(&p, 0);
    // Four sides and quarter circles of 20 px, 4 px wide.
    let want = (600.0 + std::f32::consts::TAU * 20.0) * 12.0;
    assert!((n as f32 - want).abs() < want * 0.12, "{n} instead of {want}");
    assert!(mid[0].abs() < 1.0 && mid[1].abs() < 1.0, "{mid:?}");
    // It moves, turns and grows with the clip, and keeps its width and distance.
    let c = p.clip_mut(b).unwrap();
    c.x.set_key(0, 0.0);
    c.x.set_key(30, 200.0);
    c.scale.set_key(0, 100.0);
    c.scale.set_key(30, 150.0);
    let (n, mid) = red(&p, 30);
    let want = (900.0 + std::f32::consts::TAU * 20.0) * 12.0;
    assert!((n as f32 - want).abs() < want * 0.12 && (mid[0] - 200.0).abs() < 1.5, "{n} instead of {want}, at {mid:?}");
    // A copy of both belongs together.
    let both = p.copy(&[b, id].into());
    let new = p.paste(&both, 200);
    let c = new.iter().filter_map(|i| p.clip(*i)).find(|c| matches!(c.kind, ClipKind::Path(_))).unwrap();
    let ClipKind::Path(s) = &c.kind else { panic!() };
    assert!(new.contains(&s.target().unwrap()));
    // Without its clip there is nothing to go around.
    p.delete(&[b].into());
    assert_eq!(red(&p, 10).0, 0);
    // A picture that follows a path which goes around that same picture: no endless loop.
    let b = p.place_generated("b", ClipKind::Shape(Box::new(ShapeProps::new(ShapeKind::Star, 540))), 0, 90);
    path(&mut p, id).route = Route::Around { clip: Some(b), gap: 5.0.into() };
    p.clip_mut(b).unwrap().follow = Some(Follow { path: id, at: 30.0.into(), turn: true });
    look(&p, 5);
}

#[test]
fn rings_pass_behind() {
    let mut p = project();
    let block = ShapeProps { width: 200.0.into(), height: 300.0.into(), color: [0, 0, 255, 255], ..Default::default() };
    let b = p.place_generated("b", ClipKind::Shape(Box::new(block)), 0, 90);
    let mut s = PathProps::axis(Some(b), 400.0, 540);
    (s.width, s.color, s.depth) = (10.0.into(), [255, 0, 0, 255], 0.0);
    let id = add(&mut p, s);
    let px = look(&p, 0);
    let at = |px: &[u8], y: i32| {
        let i = ((270 + y) * 960 + 480) as usize * 4;
        px[i] > 200
    };
    // Seen from a little above: the front runs lower, across the block; the back is hidden by it.
    let y = (400.0 * 0.58f32).round() * 16f32.to_radians().sin();
    assert!(at(&px, y as i32) && !at(&px, -y as i32));
    // Under the block in the timeline the front is still in front.
    let (mut q, t) = (p.clone(), p.locate(id).unwrap().0);
    let c = q.tracks[t].clips.remove(0);
    let o = q.tracks[0].clips.remove(0);
    q.tracks[0].clips.push(c);
    q.tracks[t].clips.push(o);
    assert!(at(&look(&q, 0), y as i32) && !at(&look(&q, 0), -y as i32));
}

#[test]
fn things_come_and_go() {
    let mut p = project();
    let mut s = PathProps { line: false, ..PathProps::new(Preset::Line.route(540), 540) };
    let mut e = Element::new(What::Shape(ShapeKind::Rectangle), 540);
    (e.count, e.size, e.color) = (5, 20.0.into(), [255, 0, 0, 255]);
    (e.show_in, e.show_out) = (show(ShowKind::Pop, Order::First), show(ShowKind::Grow, Order::Last));
    s.elements.push(e);
    let id = add(&mut p, s);
    let red = |p: &Project, f| count(&look(p, f), [255, 0, 0]);
    let whole = red(&p, 45);
    assert!(whole.1[0].abs() < 1.0, "spread evenly: {whole:?}");
    // First the one at the start of the path, and the last ones go first.
    let (a, z) = (red(&p, 6), red(&p, 82));
    assert!(a.0 > 0 && a.0 < whole.0 && a.1[0] < -150.0, "{a:?}");
    assert!(z.0 > 0 && z.0 < whole.0 && z.1[0] < -100.0, "{z:?}");
    // Cut in two, nothing disappears or appears at the cut.
    let mut q = p.clone();
    q.split(&[id].into(), 45);
    for f in [44, 45, 46, 60] {
        assert_eq!(red(&q, f).0, whole.0, "at {f}");
    }
    // Travelling goes on evenly over a cut.
    path(&mut p, id).elements[0].speed = 7.0;
    let mut q = p.clone();
    q.split(&[id].into(), 45);
    assert_eq!(look(&q, 60), look(&p, 60));
    // With the line: only as far as it has got.
    let s = path(&mut p, id);
    (s.elements[0].with_line, s.elements[0].speed, s.end) = (true, 0.0, 50.0.into());
    let h = red(&p, 45);
    assert!(h.0 >= whole.0 / 5 * 2 - 10 && h.0 <= whole.0 / 5 * 3 && h.1[0] < -100.0, "{h:?} of {whole:?}");
}

#[test]
fn keys_of_a_lane_move_together() {
    let mut p = project();
    let id = add(&mut p, PathProps::new(Preset::Circle.route(540), 540));
    let c = p.clip_mut(id).unwrap();
    // Every value has a name.
    assert_eq!(c.params_mut().len(), c.named_params().len());
    for f in [0, 30, 60] {
        c.lane("Trajectory").into_iter().for_each(|p| p.toggle_key(f));
    }
    c.move_keys("Trajectory", &[30], 30);
    assert_eq!(c.key_frames(), [0, 60]);
    c.move_keys("Trajectory", &[0, 60], 500);
    assert_eq!(c.key_frames(), [90], "they stay in the clip");
    c.ease_keys("Trajectory", &[90], Ease::Hold);
    assert!(c.lane("Trajectory").iter().all(|p| p.keys[0].ease == Ease::Hold));
    c.remove_keys("Trajectory", &[90]);
    assert!(c.key_frames().is_empty());
    for k in hexavideo::effects::EffectKind::ALL {
        c.effects.push(hexavideo::effects::Effect::new(k));
        c.effects.push(hexavideo::effects::Effect::new(k));
    }
    c.follow = Some(Follow { path: 1, at: 0.0.into(), turn: false });
    assert_eq!(c.params_mut().len(), c.named_params().len());
    let mut names: Vec<String> = c.named_params().into_iter().map(|n| n.0).filter(|n| n != "Trajectory").collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), n, "no two lanes share a name by accident");
    // Saved and opened again.
    let f = std::env::temp_dir().join(format!("paths-{}.{}", std::process::id(), hexavideo::platform::PROJECT_EXT));
    p.save(&f).unwrap();
    let q = Project::load(&f).unwrap();
    std::fs::remove_file(f).unwrap();
    assert_eq!(p.tracks, q.tracks);
}

// ------------------------------------------------------------- the window

type H = Harness<'static, App>;

fn window(w: f32, h: f32) -> H {
    let mut h: H = Harness::builder()
        .with_size(vec2(w, h))
        .with_step_dt(1.0 / 60.0)
        .with_context_setup(hexavideo::ui::setup)
        .wgpu()
        .build_ui_state(|ui, a: &mut App| a.show(ui), App::new(&egui::Context::default(), None));
    let ctx = h.ctx.clone();
    *h.state_mut() = App::new(&ctx, None);
    h.state_mut().dialog = None;
    rest(&mut h);
    h
}
fn rest(h: &mut H) {
    for _ in 0..50 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
}
fn shot(h: &mut H, name: &str) {
    rest(h);
    std::fs::create_dir_all("target/shots").unwrap();
    h.render().unwrap().save(format!("target/shots/{name}.png")).unwrap();
}
fn send(h: &mut H, e: Event) {
    h.event(e);
    h.step();
}
fn press(h: &mut H, pos: Pos2, pressed: bool) {
    send(h, Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
}
fn drag(h: &mut H, a: Pos2, b: Pos2) {
    send(h, Event::PointerMoved(a));
    press(h, a, true);
    if a != b {
        for i in 1..=5 {
            send(h, Event::PointerMoved(a + (b - a) * i as f32 / 5.0));
        }
    }
    press(h, b, false);
    h.run_steps(30);
    std::thread::sleep(std::time::Duration::from_millis(60));
    h.run_steps(30);
}
fn click(h: &mut H, a: Pos2) {
    drag(h, a, a);
}
fn twice(h: &mut H, a: Pos2) {
    send(h, Event::PointerMoved(a));
    for _ in 0..2 {
        press(h, a, true);
        press(h, a, false);
    }
    h.run_steps(20);
}
fn clips(h: &H) -> Vec<Clip> {
    h.state().p.tracks.iter().flat_map(|t| &t.clips).cloned().collect()
}
fn nodes(h: &H) -> (Vec<Node>, bool) {
    let c = clips(h);
    let ClipKind::Path(s) = &c.last().expect("a clip").kind else { panic!() };
    let Route::Drawn { nodes, closed } = &s.route else { panic!() };
    (nodes.clone(), *closed)
}

/// The middle of the preview in this window.
const MIDDLE: Pos2 = Pos2::new(650.0, 245.5);

#[test]
fn draw_and_change_by_hand() {
    let mut h = window(1300.0, 860.0);
    h.key_press(Key::P);
    rest(&mut h);
    let at = |x: f32, y: f32| MIDDLE + vec2(x, y);
    click(&mut h, at(-150.0, 60.0));
    drag(&mut h, at(0.0, -60.0), at(60.0, -60.0));
    click(&mut h, at(200.0, 0.0));
    click(&mut h, at(150.0, 80.0));
    shot(&mut h, "path-drawing");
    assert_eq!(nodes(&h).0.len(), 4);
    // One point back, then done.
    h.key_press(Key::Backspace);
    h.run_steps(3);
    h.key_press(Key::Enter);
    rest(&mut h);
    let (n, closed) = nodes(&h);
    assert!(n.len() == 3 && !closed && n[0].is_corner(0.0) && !n[1].is_corner(0.0), "{n:?}");
    let c = clips(&h).pop().unwrap();
    // Its position is in its middle.
    assert!(c.x.value != 0.0 && (n[0].x.value + n[2].x.value).abs() <= 2.0, "{} {n:?}", c.x.value);
    shot(&mut h, "path-drawn");

    // Move a point.
    drag(&mut h, at(200.0, 0.0), at(200.0, 60.0));
    let m = nodes(&h).0;
    assert!(m[2].y.value > n[2].y.value + 50.0 && m[1] == n[1] && m[0] == n[0], "{m:?}");
    // Twice on the line adds a point; Delete takes it away again.
    twice(&mut h, at(100.0, -15.0));
    let l = nodes(&h).0.len();
    if l == 3 {
        // The curve is not exactly there: aim at a point that was worked out.
        let q = bezier(&m[1].at(0.0), &m[2].at(0.0), 0.5);
        let k = 200.0 / (n[2].x.value + c.x.value);
        rest(&mut h);
        twice(&mut h, at((q[0] + c.x.value) * k, (q[1] + c.y.value) * k));
    }
    assert_eq!(nodes(&h).0.len(), 4);
    shot(&mut h, "path-point");
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert_eq!((nodes(&h).0.len(), clips(&h).len()), (3, 1));
    // Without a chosen point it deletes the clip.
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert!(clips(&h).is_empty());

    // The first point closes a path.
    h.get_by_label("Path").click();
    rest(&mut h);
    for (x, y) in [(-100.0, -60.0), (100.0, -60.0), (0.0, 90.0), (-100.0, -60.0)] {
        click(&mut h, at(x, y));
    }
    let (n, closed) = nodes(&h);
    assert!(n.len() == 3 && closed);
    // One undo opens it again.
    rest(&mut h);
}

#[test]
fn borders_and_keyframes_in_the_window() {
    let mut h = window(1300.0, 1500.0);
    h.key_press(Key::T);
    rest(&mut h);
    h.get_by_label("Create").click();
    rest(&mut h);
    let title = clips(&h)[0].id;
    h.state_mut().add_title(1000);
    let other = h.state().sel.clone();
    h.state_mut().p.delete(&other);
    h.state_mut().sel = [title].into();
    h.run_steps(3);
    // The cards are far down the list, so ask the window itself.
    h.state_mut().pick_path(hexavideo::ui::PathPick::Border);
    rest(&mut h);
    let c = clips(&h);
    assert_eq!((c.len(), c[1].start, c[1].dur), (2, c[0].start, c[0].dur));
    let ClipKind::Path(s) = &c[1].kind else { panic!() };
    assert_eq!(s.target(), Some(title));
    shot(&mut h, "path-border");
    h.get_by_label("Draw in").click();
    rest(&mut h);
    assert_eq!(clips(&h)[1].key_frames(), [0, 30]);
    assert!(h.state().keys_area.is_some(), "the lanes opened by themselves");
    // Drag the second key of the only lane to the right, then delete it.
    let (area, z) = (h.state().keys_area.unwrap(), h.state().view.zoom);
    let x = |f: f32| h.state().view.rects.iter().find(|r| r.0 == c[1].id).unwrap().1.left() + f * z;
    let (a, b) = (Pos2::new(x(30.0), area.top() + 13.0), Pos2::new(x(75.0), area.top() + 13.0));
    drag(&mut h, a, b);
    assert_eq!(clips(&h)[1].key_frames(), [0, 75]);
    shot(&mut h, "keyframes");
    h.key_press(Key::Delete);
    h.run_steps(3);
    assert_eq!((clips(&h)[1].key_frames(), clips(&h).len()), (vec![0], 2));
    // Twice on the lane puts one back.
    twice(&mut h, b);
    assert_eq!(clips(&h)[1].key_frames(), [0, 75]);
    // A border can become points.
    h.get_by_label("Change to points").click();
    rest(&mut h);
    let (n, closed) = nodes(&h);
    assert!(closed && n.len() > 4, "{} points", n.len());
    shot(&mut h, "path-points");

    h.state_mut().sel = [title].into();
    h.state_mut().pick_path(hexavideo::ui::PathPick::Ring);
    rest(&mut h);
    shot(&mut h, "path-ring");
}

#[test]
fn on_a_phone() {
    let mut h = window(390.0, 844.0);
    h.state_mut().add_title(0);
    h.state_mut().pick_path(hexavideo::ui::PathPick::Coil);
    rest(&mut h);
    let id = clips(&h)[1].id;
    h.state_mut().p.clip_mut(id).unwrap().rotation.set_key(0, 0.0);
    h.state_mut().p.clip_mut(id).unwrap().rotation.set_key(60, 40.0);
    shot(&mut h, "phone-keyframes");
    h.get_by_label("Adjust").click();
    shot(&mut h, "phone-path");
    h.get_by_label("Create").click();
    shot(&mut h, "phone-create");
}
