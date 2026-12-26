//! Drives the real interface without a window: import, edit with the mouse and
//! keyboard, play, and look at what was drawn. Pictures go to target/shots.

use eframe::egui::{self, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use hexavideo::compose::gpu;
use hexavideo::ffmpeg;
use hexavideo::model::*;
use hexavideo::ui::App;
use std::time::{Duration, Instant};

type H = Harness<'static, App>;

fn wait(h: &mut H, what: &str, ok: impl Fn(&App) -> bool) {
    let t = Instant::now();
    while !ok(h.state()) {
        assert!(t.elapsed() < Duration::from_secs(20), "timed out: {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    h.step();
}

fn settle(h: &mut H, ms: u64) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn shot(h: &mut H, name: &str) -> image::RgbaImage {
    settle(h, 100);
    wait(h, "background work", App::idle);
    h.run_steps(3);
    let i = h.render().unwrap();
    std::fs::create_dir_all("target/shots").unwrap();
    i.save(format!("target/shots/{name}.png")).unwrap();
    i
}

fn button(h: &mut H, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    h.event_modifiers(egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers }, modifiers);
    h.step();
}

fn drag(h: &mut H, a: Pos2, b: Pos2, m: Modifiers) {
    h.hover_at(a);
    h.step();
    button(h, a, true, m);
    for i in 1..=6 {
        h.event_modifiers(egui::Event::PointerMoved(a + (b - a) * i as f32 / 6.0), m);
        h.step();
    }
    button(h, b, false, m);
    h.run_steps(3);
}

fn click(h: &mut H, a: Pos2) {
    h.hover_at(a);
    h.step();
    button(h, a, true, Modifiers::NONE);
    button(h, a, false, Modifiers::NONE);
    // Keep separate clicks from counting as a double click.
    settle(h, 60);
    h.run_steps(30);
}

fn rect(h: &H, track: usize, i: usize) -> egui::Rect {
    let id = h.state().p.tracks[track].clips[i].id;
    h.state().view.rects.iter().find(|r| r.0 == id).expect("clip on screen").1
}

fn spans(h: &H, t: usize) -> Vec<(i64, i64)> {
    h.state().p.tracks[t].clips.iter().map(|c| (c.start, c.end())).collect()
}

#[test]
fn editing_session() {
    assert!(ffmpeg::locate());
    let dir = std::env::temp_dir().join(format!("hexavideo-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("City walk.mp4");
    let mut c = ffmpeg::ffmpeg();
    c.args(["-y", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=8", "-f", "lavfi", "-i"]);
    // Nearly inaudible: this test plays through the real sound card.
    c.args(["aevalsrc='0.004*sin(2*PI*330*t)*(1+sin(5*t))':s=48000:d=8", "-pix_fmt", "yuv420p"]).arg(&clip);
    ffmpeg::run(c).unwrap();

    // The test kit prefers an emulated card, which the program would turn down.
    // SAFETY: nothing else runs yet that could read the environment.
    unsafe { std::env::set_var("HEXAVIDEO_GPU", "any") };
    // One device for the window and the pictures, as in the real program.
    let mut setup = egui_kittest::wgpu::default_wgpu_setup();
    if let (eframe::egui_wgpu::WgpuSetup::CreateNew(n), eframe::egui_wgpu::WgpuSetup::CreateNew(ours)) =
        (&mut setup, gpu::window_setup().wgpu_setup)
    {
        n.device_descriptor = ours.device_descriptor;
        n.instance_descriptor.flags = ours.instance_descriptor.flags;
        n.instance_descriptor.backends = ours.instance_descriptor.backends;
    }
    let window = egui_kittest::wgpu::create_render_state(setup, eframe::egui_wgpu::RendererOptions::PREDICTABLE);
    gpu::share(&window);
    let mut h: H = Harness::builder()
        .with_size(vec2(1500.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .with_context_setup(hexavideo::ui::setup)
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(window.clone()))
        .build_ui_state(|ui, a: &mut App| a.show(ui), App::new(&egui::Context::default(), None));
    h.input_mut().max_texture_side = Some(8192); // What the real window gets.
    let ctx = h.ctx.clone();
    *h.state_mut() = App::new(&ctx, None);
    h.state_mut().window = Some(window);
    // Whatever this computer prefers, test with movement.
    ctx.all_styles_mut(|s| s.animation_time = 0.12);
    h.run_steps(3);
    shot(&mut h, "1-empty");
    println!("pictures are made with: {:?}", gpu::describe());
    assert!(gpu::get().is_none_or(|g| g.shared));

    h.state_mut().import(vec![clip.clone(), dir.join("nothing.mp4")]);
    wait(&mut h, "import", |a| a.p.media.len() == 1);
    assert_eq!((h.state().p.width, h.state().p.height), (1280, 720));
    assert_eq!(h.state().p.fps, Fps::new(25, 1));

    // Double-click puts the clip and its sound on the timeline.
    let at = h.get_by_label("City walk.mp4").rect().center();
    for _ in 0..2 {
        button(&mut h, at, true, Modifiers::NONE);
        button(&mut h, at, false, Modifiers::NONE);
    }
    wait(&mut h, "placing", |a| a.p.duration() > 0);
    assert_eq!((spans(&h, 0), spans(&h, 2)), (vec![(0, 200)], vec![(0, 200)]));
    settle(&mut h, 300); // The timeline zooms to show all of it.

    // Split with the keyboard, then remove the middle and close the gap.
    h.state_mut().seek(50);
    h.key_press(Key::S);
    h.run_steps(3);
    h.state_mut().seek(100);
    h.state_mut().sel.clear();
    h.key_press(Key::S);
    h.run_steps(3);
    assert_eq!(spans(&h, 0), [(0, 50), (50, 100), (100, 200)]);
    let q = rect(&h, 0, 1).center();
    click(&mut h, q);
    assert_eq!(h.state().sel.len(), 2, "linked sound is selected too");
    h.key_press_modifiers(Modifiers::SHIFT, Key::Delete);
    h.run_steps(3);
    assert_eq!(spans(&h, 0), [(0, 50), (50, 150)]);
    assert_eq!(spans(&h, 2), [(0, 50), (50, 150)]);

    // Undo and redo.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(spans(&h, 0).len(), 3);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    h.run_steps(3);
    assert_eq!(spans(&h, 0).len(), 2);

    // Drag the second clip right, and up a track.
    let r = rect(&h, 0, 1);
    let z = h.state().view.zoom;
    drag(&mut h, r.center(), r.center() + vec2(40.0 * z, -60.0), Modifiers::NONE);
    assert_eq!(spans(&h, 1), [(90, 190)]);
    assert_eq!(spans(&h, 3), [(90, 190)], "sound follows");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(spans(&h, 0), [(0, 50), (50, 150)], "a drag is one undo step");

    // Trim the end; ripple-trim the start.
    let r = rect(&h, 0, 1);
    drag(&mut h, r.right_center() - vec2(2.0, 0.0), r.right_center() - vec2(2.0 + 30.0 * z, 0.0), Modifiers::NONE);
    assert_eq!(spans(&h, 0), [(0, 50), (50, 120)]);
    assert_eq!(spans(&h, 2), [(0, 50), (50, 120)]);
    let r = rect(&h, 0, 0);
    let a = r.left_center() + vec2(2.0, 0.0);
    drag(&mut h, a, a + vec2(20.0 * z, 0.0), Modifiers::COMMAND);
    assert_eq!(spans(&h, 0), [(0, 30), (30, 100)]);

    // A transition from the library, a title and an effect.
    h.get_by_label("Transitions").click();
    h.run_steps(3);
    let from = h.get_by_label("Cross dissolve").rect().center();
    let r = rect(&h, 0, 1);
    drag(&mut h, from, r.left_center() + vec2(12.0, 0.0), Modifiers::NONE);
    let t = h.state().p.tracks[0].clips[1].trans_in.expect("transition was dropped");
    assert_eq!((t.kind, t.dur), (TransitionKind::Dissolve, 20));
    h.state_mut().seek(40);
    h.key_press(Key::T);
    h.run_steps(3);
    assert_eq!(h.state().p.tracks[1].clips.len(), 1);
    let img = shot(&mut h, "2-title");
    let white = img.pixels().filter(|p| p.0[0] > 250 && p.0[1] > 250 && p.0[2] > 250).count();
    assert!(white > 800, "the title shows in the viewer ({white})");

    // Move the title on the canvas: aim at the middle of the picture.
    let canvas = Pos2::new(729.0, 264.0);
    drag(&mut h, canvas, canvas + vec2(0.0, 90.0), Modifiers::NONE);
    let ClipKind::Text(_) = &h.state().p.tracks[1].clips[0].kind else { panic!() };
    assert!(h.state().p.tracks[1].clips[0].y.value > 50.0, "{:?}", h.state().p.tracks[1].clips[0].y);

    let r = rect(&h, 0, 1);
    click(&mut h, r.center());
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Effects").click();
    h.run_steps(3);
    h.get_by_label("Color correction").click();
    h.run_steps(3);
    assert_eq!(h.state().p.tracks[0].clips[1].effects.len(), 1);
    shot(&mut h, "3-effect");

    // An animation from the library plays once, then the title is in place.
    h.get_by_label("Animate").click();
    h.run_steps(3);
    let title = h.state().p.tracks[1].clips[0].id;
    h.state_mut().sel = [title].into();
    h.get_by_label("Drop and bounce").click();
    h.run_steps(2);
    let a = h.state().p.tracks[1].clips[0].anim_in.expect("animation was added");
    assert_eq!((a.kind, a.dur), (hexavideo::animate::MoveKind::Bounce, 25));
    let start = h.state().p.tracks[1].clips[0].start;
    settle(&mut h, 200);
    shot(&mut h, "4-animate");
    wait(&mut h, "showing the animation", |a| a.playhead == start + 25);
    settle(&mut h, 300);
    assert_eq!(h.state().playhead, start + 25, "it stops there");

    // Playback follows the clock and stops at the end.
    h.state_mut().seek(0);
    h.key_press(Key::Space);
    let t = Instant::now();
    settle(&mut h, 1500);
    let (f, want) = (h.state().playhead as f64, t.elapsed().as_secs_f64() * 25.0);
    assert!((f - want).abs() < 8.0, "at frame {f}, expected about {want:.1}");
    wait(&mut h, "end of playback", |a| a.playhead == a.p.duration() - 1);

    // Markers get names, and become a list of chapters.
    h.state_mut().seek(50);
    h.key_press(Key::M);
    h.run_steps(3);
    h.get_all_by_label("Timeline").find(|n| n.rect().bottom() < 40.0).unwrap().click();
    h.run_steps(20);
    h.get_by_label_contains("Markers and chapters...").click();
    h.run_steps(20);
    h.get_by_label("Name of marker 1").focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("Bridge".into()));
    h.run_steps(3);
    shot(&mut h, "7-chapters");
    assert_eq!(hexavideo::srt::chapters(&h.state().p), "0:00 Start\n0:02 Bridge\n");
    h.get_by_label("Copy chapters").click();
    h.run_steps(3);
    h.get_by_label("Remove").click();
    h.run_steps(3);
    assert!(h.state().p.markers.is_empty());
    h.key_press(Key::Escape);
    h.run_steps(20);
    assert!(h.state().dialog.is_none());

    for (key, name) in [(Key::E, "5-export"), (Key::F1, "6-keys")] {
        let m = if key == Key::E { Modifiers::COMMAND } else { Modifiers::NONE };
        h.key_press_modifiers(m, key);
        h.run_steps(3);
        assert!(h.state().dialog.is_some());
        shot(&mut h, name);
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(h.state().dialog.is_none(), "escape closes the dialog");
    }
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}
