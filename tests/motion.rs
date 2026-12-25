//! Movement of the interface: things travel, arrive, and then stop asking for
//! frames. Pictures go to target/shots.

use eframe::egui::{self, Key, Modifiers, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use hexavideo::ui::{App, Dialog};
use std::time::Duration;

type H = Harness<'static, App>;

fn shot(h: &mut H, name: &str) -> image::RgbaImage {
    let i = h.render().unwrap();
    std::fs::create_dir_all("target/shots").unwrap();
    i.save(format!("target/shots/{name}.png")).unwrap();
    i
}

/// Pixels that differ clearly, outside the bottom line with its timings.
fn changed(a: &image::RgbaImage, b: &image::RgbaImage) -> usize {
    let far = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| (0..3).any(|i| a.0[i].abs_diff(b.0[i]) > 12);
    a.enumerate_pixels().zip(b.pixels()).filter(|((_, y, a), b)| *y < 830 && far(a, b)).count()
}

/// How long the interface would sleep if nothing happened.
fn rest(h: &H) -> Duration {
    h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

/// Act, look early and late, and check that it moved and came to rest.
fn moves(h: &mut H, name: &str, act: impl FnOnce(&mut H)) {
    act(h);
    h.run_steps(4);
    assert!(rest(h) < Duration::from_millis(50), "{name}: still moving");
    let early = shot(h, &format!("motion-{name}-a"));
    // Long enough on any computer: background work and messages end too.
    for _ in 0..60 {
        h.step();
        std::thread::sleep(Duration::from_millis(8));
    }
    let late = shot(h, &format!("motion-{name}-b"));
    let n = changed(&early, &late);
    println!("{name}: {n} pixels moved");
    assert!(n > 150, "{name}: {n} pixels");
    assert!(rest(h) > Duration::from_millis(50), "{name}: asks for frames forever ({:?})", rest(h));
}

#[test]
fn interface_moves_and_rests() {
    let mut h: H = Harness::builder()
        .with_size(vec2(1300.0, 860.0))
        .with_step_dt(1.0 / 60.0)
        .with_context_setup(hexavideo::ui::setup)
        .wgpu()
        .build_ui_state(|ui, a: &mut App| a.show(ui), App::new(&egui::Context::default(), None));
    let ctx = h.ctx.clone();
    *h.state_mut() = App::new(&ctx, None);
    h.state_mut().dialog = None;
    let motion = |on: bool| ctx.all_styles_mut(|s| s.animation_time = if on { 0.12 } else { 0.0 });
    motion(true);
    h.run_steps(40);

    moves(&mut h, "appear", |h| {
        for i in 0..4 {
            h.state_mut().add_title(i * 200);
            h.state_mut().playhead = 0;
        }
    });
    moves(&mut h, "fit", |h| h.key_press(Key::Backslash));
    let starts = |h: &H| -> Vec<i64> { h.state().p.tracks.iter().flat_map(|t| &t.clips).map(|c| c.start).collect() };
    let was = starts(&h);
    assert_eq!(was.len(), 4);
    let first = h.state().p.tracks.iter().flat_map(|t| &t.clips).next().unwrap().id;
    h.state_mut().sel = [first].into();
    h.run_steps(30);
    moves(&mut h, "close-gap", |h| h.key_press_modifiers(Modifiers::SHIFT, Key::Delete));
    let now = starts(&h);
    assert!(now.len() == 3 && now[0] < was[1], "{was:?} {now:?}");
    moves(&mut h, "undo", |h| h.key_press_modifiers(Modifiers::COMMAND, Key::Z));
    assert_eq!(starts(&h), was);
    moves(&mut h, "zoom", |h| h.key_press(Key::Equals));
    moves(&mut h, "tab", |h| h.get_by_label("Animate").click());
    moves(&mut h, "dialog", |h| h.key_press(Key::F1));
    assert!(matches!(h.state().dialog, Some(Dialog::Shortcuts)));
    moves(&mut h, "close", |h| h.key_press(Key::Escape));
    assert!(h.state().dialog.is_none());

    // Without movement everything is in place at once.
    motion(false);
    h.key_press(Key::F1);
    h.run_steps(4);
    let a = shot(&mut h, "motion-off-a");
    h.run_steps(30);
    let b = shot(&mut h, "motion-off-b");
    assert_eq!(changed(&a, &b), 0);
}
