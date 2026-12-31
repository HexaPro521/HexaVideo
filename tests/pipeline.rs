//! End-to-end checks against real files made by ffmpeg. Each test makes its
//! own footage so they can run in parallel.

use hexavideo::animate::{LoopKind, MoveKind, Pick};
use hexavideo::audio::{Mixer, RATE};
use hexavideo::compose::Renderer;
use hexavideo::decode::Pool;
use hexavideo::effects::{Effect, EffectKind};
use hexavideo::export::*;
use hexavideo::ffmpeg;
use hexavideo::model::*;
use hexavideo::shape::{ShapeKind, ShapeProps};
use std::path::PathBuf;

fn dir(name: &str) -> PathBuf {
    assert!(ffmpeg::locate(), "ffmpeg is required");
    let d = std::env::temp_dir().join(format!("hexavideo-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make(args: &str, out: &PathBuf) -> Media {
    let mut c = ffmpeg::ffmpeg();
    c.arg("-y").args(args.split('|')).arg(out);
    ffmpeg::run(c).unwrap();
    ffmpeg::probe(out).unwrap()
}

/// Footage whose frame number is written as eight black/white bars.
fn counter(d: &std::path::Path, rate: &str, codec: &str, name: &str) -> Media {
    let g = "geq=lum='if(bitand(floor(N/pow(2,floor(X*8/W))),1),235,16)':cb=128:cr=128";
    make(
        &format!(
            "-f|lavfi|-i|color=black:s=320x180:r={rate}:d=6,format=yuv420p,{g}|-f|lavfi|-i|sine=440:r=48000:d=6|{codec}"
        ),
        &d.join(name),
    )
}

#[test]
fn music_gets_quieter_under_a_voice() {
    let d = dir("duck");
    // The voice is heard from 1 to 3 and from 6 to 8 seconds.
    let gate = "sine=440:r=48000:d=8,volume='if(between(t,1,3)+gte(t,6),1,0)':eval=frame";
    let voice = make(&format!("-f|lavfi|-i|{gate}|-c:a|pcm_s16le"), &d.join("voice.wav"));
    let music = make("-f|lavfi|-i|sine=200:r=48000:d=10|-c:a|pcm_s16le", &d.join("music.wav"));
    let mut p = Project::default();
    p.set_fps(Fps::new(30, 1));
    let store = hexavideo::audio::Store::global();
    store.wait(&voice.path, 1.0).unwrap();
    store.wait(&music.path, 1.0).unwrap();
    let (v, m) = (add(&mut p, voice), add(&mut p, music));
    let v = *p.place_media(v, None, 0, false).first().unwrap();
    let own = p.locate(v).unwrap().0;
    let other = p.add_track(TrackKind::Audio);
    let other = if other == own { own + 1 } else { other };
    let m = *p.place_media(m, Some(other), 0, false).first().unwrap();
    assert_ne!(p.locate(m).unwrap().0, p.locate(v).unwrap().0);
    let (now, n) = hexavideo::audio::duck(&p, m, 12.0).unwrap();
    assert_eq!(n, 2, "{now:?}");
    for (second, want) in [(0.2, 0.0), (2.0, -12.0), (4.5, 0.0), (7.0, -12.0), (9.5, 0.0)] {
        assert!((now.at(second * 30.0) - want).abs() < 0.1, "at {second}: {} instead of {want}", now.at(second * 30.0));
    }
    // Once more from the result changes nothing.
    p.clip_mut(m).unwrap().volume = now.clone();
    assert_eq!(hexavideo::audio::duck(&p, m, 12.0).unwrap().0.keys, now.keys);
    // A clip that starts under the voice is quiet from the beginning.
    p.clip_mut(m).unwrap().start = 60;
    let (late, _) = hexavideo::audio::duck(&p, m, 12.0).unwrap();
    assert!((late.at(0.0) + 12.0).abs() < 0.1 && late.keys.iter().all(|k| k.frame >= 0));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn pauses_are_cut_out_of_sound_and_picture() {
    let d = dir("pauses");
    // Loud, a pause with faint noise from 1 to 3, loud, and silence from 4 to 5.
    let gate = "sine=440:r=48000:d=5,volume='if(between(t,1,3)+gte(t,4),0.004,1)':eval=frame";
    let m = make(
        &format!("-f|lavfi|-i|color=red:s=160x90:r=30:d=5|-f|lavfi|-i|{gate}|-c:v|libx264|-pix_fmt|yuv420p|-c:a|pcm_s16le"),
        &d.join("p.mov"),
    );
    let mut p = Project::default();
    p.set_fps(Fps::new(30, 1));
    let path = m.path.clone();
    let id = add(&mut p, m);
    let sel = p.place_media(id, None, 0, false);
    hexavideo::audio::Store::global().wait(&path, 1.0).unwrap();
    let sound = sel.iter().filter_map(|i| p.clip(*i)).find(|c| c.kind.is_audio()).unwrap().clone();
    let spans = hexavideo::audio::pauses(&p, &sound).unwrap();
    assert_eq!(spans.len(), 2, "{spans:?}");
    let close = |a: i64, b: i64| (a - b).abs() <= 2;
    assert!(close(spans[0].0, 33) && close(spans[0].1, 87) && close(spans[1].0, 123) && spans[1].1 == 150, "{spans:?}");
    let left = p.cut_out(&sel, &spans);
    assert_eq!(left.len(), 4, "two pieces of sound and two of picture");
    let kept = 150 - spans.iter().map(|(a, b)| b - a).sum::<i64>();
    assert_eq!(p.duration(), kept);
    // Each piece of sound still lies under its picture.
    let all: Vec<&Clip> = left.iter().filter_map(|i| p.clip(*i)).collect();
    for s in all.iter().filter(|c| c.kind.is_audio()) {
        let v = all.iter().find(|c| !c.kind.is_audio() && c.link == s.link).unwrap();
        assert_eq!((v.start, v.dur), (s.start, s.dur));
        assert!((v.src_in - s.src_in).abs() < 0.001);
    }
    let _ = std::fs::remove_dir_all(d);
}

fn read(px: &[u8], w: usize, h: usize) -> i64 {
    (0..8).map(|b| ((px[(h / 2 * w + w * (2 * b + 1) / 16) * 4] > 128) as i64) << b).sum()
}

fn add(p: &mut Project, mut m: Media) -> Id {
    m.id = p.new_id();
    let id = m.id;
    p.media.push(m);
    id
}

fn frame_accuracy(rate: &str, codec: &str, name: &str) {
    let d = dir(name);
    let m = counter(&d, rate, codec, name);
    let n = (m.duration * m.fps.get()).round() as i64;
    let mut pool = Pool::default();
    let mut check = |i: i64, why: &str| {
        pool.begin();
        // Ask for the middle of the frame, and right at its start.
        for off in [0.0, 0.5] {
            let f = pool.frame(&m, (i as f64 + off) / m.fps.get(), 320, 180).expect("frame");
            assert_eq!(read(&f.px, 320, 180), i.min(n - 1) & 255, "{name} (starts at {}): {why} {i}", m.start);
        }
    };
    (0..40).for_each(|i| check(i, "forward"));
    [100, 3, 77, 141, 60, 1, 0].into_iter().for_each(|i| check(i, "seek"));
    (90..120).rev().for_each(|i| check(i, "backward"));
    [n - 1, n + 5, n + 500].into_iter().for_each(|i| check(i, "end"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn accuracy_h264_30() {
    frame_accuracy("30", "-c:v|libx264|-g|48|-pix_fmt|yuv420p", "a.mp4");
}
#[test]
fn accuracy_h264_2997() {
    frame_accuracy("30000/1001", "-c:v|libx264|-g|250|-bf|3", "b.mkv");
}
#[test]
fn accuracy_hevc_2398() {
    frame_accuracy("24000/1001", "-c:v|libx265|-x265-params|log-level=error", "c.mp4");
}
#[test]
fn accuracy_prores_25() {
    frame_accuracy("25", "-c:v|prores_ks", "d.mov");
}
#[test]
fn accuracy_vp9_60() {
    frame_accuracy("60", "-c:v|libvpx-vp9|-deadline|realtime|-cpu-used|8|-t|4", "e.webm");
}

#[test]
fn edited_timeline_exports_the_right_frames() {
    let d = dir("export");
    let m = counter(&d, "30", "-c:v|libx264|-g|60", "src.mp4");
    let mut p = Project { width: 320, height: 180, ..Default::default() };
    let id = add(&mut p, m);
    p.place_media(id, None, 0, false);
    let cut = p.split_all(20);
    p.split_all(50);
    p.ripple_delete(&cut); // Frames 0..20, then 50..
    let last = p.tracks[0].clips[1].id;
    let sel = p.with_links(&[last].into());
    p.trim(&sel, hexavideo::edit::Edge::End, 60 - p.duration(), false);
    p.tracks[0].clips[1].reverse = true;
    let c = &p.tracks[0].clips[1];
    let want: Vec<i64> =
        (0..20).chain((0..c.dur).map(|f| (c.src_time(f as f64, 30.0) * 30.0).round() as i64)).collect();
    assert_eq!((want[19], want[20], want[59]), (19, 89, 50));

    let out = d.join("out.mp4");
    let s = Settings {
        path: out.clone(),
        format: Format::H264,
        hw: Hw::Software,
        width: 320,
        height: 180,
        quality: 90.0,
        audio_kbps: 192,
        range: p.range(),
    };
    export(&p, &s, &Progress::default()).unwrap();
    let r = ffmpeg::probe(&out).unwrap();
    assert!(r.has_audio && (r.duration - 2.0).abs() < 0.05, "{r:?}");
    let mut pool = Pool::default();
    for (i, w) in want.iter().enumerate() {
        pool.begin();
        let f = pool.frame(&r, i as f64 / 30.0, 320, 180).unwrap();
        assert_eq!(read(&f.px, 320, 180), *w, "output frame {i}");
    }
    // Exporting over the source must be refused.
    let bad = Settings { path: p.media[0].path.clone(), ..s };
    assert!(export(&p, &bad, &Progress::default()).is_err());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn colours_survive_the_round_trip() {
    let d = dir("colour");
    let mut p = Project { width: 1280, height: 720, ..Default::default() };
    let kind = ClipKind::Solid { top: [200, 60, 30, 255], bottom: [200, 60, 30, 255] };
    p.place_generated("red", kind, 0, 5);
    for format in [Format::H264, Format::ProRes4444, Format::Vp9] {
        let out = d.join(format!("c.{}", format.ext()));
        let s = Settings {
            path: out.clone(),
            format,
            hw: Hw::Software,
            width: 1280,
            height: 720,
            quality: 90.0,
            audio_kbps: 128,
            range: p.range(),
        };
        export(&p, &s, &Progress::default()).unwrap();
        let m = ffmpeg::probe(&out).unwrap();
        let f = Pool::default().frame(&m, 0.0, 1280, 720).unwrap();
        let c = &f.px[(360 * 1280 + 640) * 4..][..4];
        for (a, b) in c.iter().zip([200, 60, 30, 255]) {
            assert!((*a as i32 - b).abs() <= 4, "{format:?}: {c:?}");
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn compositing() {
    let mut p = Project { width: 200, height: 100, ..Default::default() };
    let solid = |c: [u8; 4]| ClipKind::Solid { top: c, bottom: c };
    p.overwrite(0, Clip::new(900, "a", solid([255, 0, 0, 255]), 0, 10));
    let mut b = Clip::new(901, "b", solid([0, 0, 255, 255]), 10, 10);
    b.trans_in = Some(Transition { kind: TransitionKind::Dissolve, dur: 10 });
    p.overwrite(0, b);
    let mut r = Renderer::default();
    let mut at = |p: &Project, f, x: usize, y: usize| {
        let i = r.render(p, f, 200, 100, false);
        [0, 1, 2].map(|c| i[(y * 200 + x) * 4 + c] as i32)
    };
    assert_eq!(at(&p, 5, 100, 50), [255, 0, 0]);
    let m = at(&p, 15, 100, 50);
    assert!((m[0] - 115).abs() < 3 && (m[2] - 140).abs() < 3, "dissolve {m:?}");
    assert_eq!(at(&p, 25, 100, 50), [0, 0, 0]);
    // A half-size overlay moved right covers x 125..225.
    let mut o = Clip::new(902, "o", solid([0, 255, 0, 255]), 0, 10);
    o.scale = 50.0.into();
    o.x = 75.0.into();
    p.overwrite(1, o);
    assert_eq!(at(&p, 5, 124, 50), [255, 0, 0]);
    assert_eq!(at(&p, 5, 126, 50), [0, 255, 0]);
    assert_eq!(at(&p, 5, 190, 20), [255, 0, 0]);
    p.tracks[1].clips[0].opacity = 50.0.into();
    let m = at(&p, 5, 150, 50);
    assert!((m[0] - 128).abs() < 2 && (m[1] - 128).abs() < 2);
    p.tracks[1].clips[0].blend = Blend::Add;
    p.tracks[1].clips[0].opacity = 100.0.into();
    assert_eq!(at(&p, 5, 150, 50), [255, 255, 0]);
    // Every transition starts on the old clip and finishes on the new one.
    p.tracks[1].clips.clear();
    for k in TransitionKind::ALL {
        p.tracks[0].clips[1].trans_in = Some(Transition { kind: k, dur: 10 });
        let (a, b) = (at(&p, 9, 60, 30), at(&p, 20 - 1, 60, 30));
        assert_eq!(a, [255, 0, 0]);
        assert!(b[2] > 200 && b[0] < 40, "{k:?} ends on {b:?}");
        assert!(at(&p, 10, 60, 30)[0] > 200, "{k:?} start");
    }
    p.place_generated("t", ClipKind::Text(Box::default()), 0, 10);
    let img = Renderer::default().render(&p, 5, 200, 100, false);
    assert!(img.chunks(4).any(|c| c[0] > 240 && c[1] > 240 && c[2] > 240), "title is visible");
}

#[test]
fn sound_is_in_sync_at_every_speed() {
    let d = dir("sound");
    // Silence with a one second tone starting at 2 s.
    let m = make(
        "-f|lavfi|-i|aevalsrc='if(between(t,2,3),0.5*sin(2*PI*440*t),0)':s=44100:d=6",
        &d.join("beep.wav"),
    );
    let mut p = Project::default();
    let id = add(&mut p, m);
    p.place_media(id, None, 0, false);
    let sel = [p.tracks[2].clips[0].id].into();
    let onset = |p: &Project| {
        let mut b = vec![0f32; RATE as usize * 2 * 8];
        Mixer::offline().mix(p, 0.0, 1.0, RATE, &mut b);
        let loud = |s: &f32| s.abs() > 0.1;
        let (a, z) = (b.iter().position(loud).unwrap(), b.iter().rposition(loud).unwrap());
        let peak = b.iter().fold(0f32, |m, s| m.max(s.abs()));
        (a as f64 / 2.0 / RATE as f64, z as f64 / 2.0 / RATE as f64, peak)
    };
    let near = |a: f64, b: f64, tol: f64| assert!((a - b).abs() < tol, "{a} vs {b}");
    let (a, z, peak) = onset(&p);
    near(a, 2.0, 0.002);
    near(z, 3.0, 0.002);
    near(peak as f64, 0.5, 0.01);
    p.set_speed(&sel, 2.0, false);
    let (a, z, _) = onset(&p);
    near(a, 1.0, 0.05);
    near(z, 1.5, 0.05);
    p.set_speed(&sel, 1.0, false);
    p.tracks[2].clips[0].reverse = true;
    let (a, z, _) = onset(&p);
    near(a, 3.0, 0.002);
    near(z, 4.0, 0.002);
    p.tracks[2].clips[0].volume = (-20.0).into();
    p.tracks[2].clips[0].reverse = false;
    let mut b = vec![0f32; RATE as usize];
    Mixer::offline().mix(&p, 2.2, 1.0, RATE, &mut b);
    near(b.iter().fold(0f32, |m, s| m.max(s.abs())) as f64, 0.05, 0.003);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn project_file_round_trip() {
    let d = dir("project");
    let mut p = Project::default();
    p.place_generated("t", ClipKind::Text(Box::default()), 0, 50);
    let c = &mut p.tracks[0].clips[0];
    c.effects.extend(hexavideo::effects::EffectKind::ALL.map(hexavideo::effects::Effect::new));
    c.x.set_key(3, 7.0);
    let f = d.join("p.hexavideo");
    p.save(&f).unwrap();
    p.save(&f).unwrap();
    assert_eq!(Project::load(&f).unwrap(), p);
    let _ = std::fs::remove_dir_all(d);
}

/// The graphics card must make the same pictures as the processor.
#[test]
fn graphics_card_matches_processor() {
    let Some(card) = hexavideo::compose::gpu::get().map(|g| g.name.clone()) else {
        println!("no usable graphics card: skipped");
        return;
    };
    println!("comparing with {card}");
    let d = dir("gpu");
    let m = make("-f|lavfi|-i|testsrc2=s=322x182:r=25:d=1|-pix_fmt|yuv420p", &d.join("a.mp4"));
    let lut = d.join("warm.cube");
    let mut t = String::from("LUT_3D_SIZE 5\n");
    for i in 0..125 {
        let v = |i: i32| i as f32 / 4.0;
        t += &format!("{} {} {}\n", v(i % 5).powf(0.7), v(i / 5 % 5), v(i / 25) * 0.8);
    }
    std::fs::write(&lut, t).unwrap();
    let mut p = Project { width: 320, height: 180, ..Default::default() };
    p.set_fps(Fps::new(25, 1));
    let id = add(&mut p, m);
    p.place_media(id, None, 0, false);
    let base = p.tracks[0].clips[0].clone();
    let mut top = Clip::new(900, "top", ClipKind::Video { media: id }, 0, 25);
    (top.scale, top.rotation, top.x, top.opacity) = (70.0.into(), 20.0.into(), 30.0.into(), 80.0.into());
    top.crop[0] = 10.0.into();
    top.flip_h = true;
    p.overwrite(1, top.clone());
    p.place_generated("t", ClipKind::Text(Box::default()), 0, 25);

    let (mut a, mut b) = (Renderer::default(), Renderer::default());
    b.on_cpu = true;
    let mut compare = |p: &Project, what: &str| {
        for (f, clear) in [(4, false), (9, true)] {
            for (w, h) in [(320, 180), (210, 118)] {
                let (x, y) = (a.render(p, f, w, h, clear), b.render(p, f, w, h, clear));
                assert!(!a.on_cpu, "{what}: fell back to the processor");
                let off = |i: usize| {
                    // Colour means little where there is hardly any opacity.
                    let k = if i % 4 == 3 { 255 } else { x[i / 4 * 4 + 3].min(y[i / 4 * 4 + 3]) as i32 };
                    (x[i] as i32 - y[i] as i32).abs() * k / 255
                };
                let far = (0..x.len()).filter(|i| off(*i) > 2).count();
                let worst = (0..x.len()).map(off).max().unwrap();
                // Edges may round to the other side.
                // These two modes jump where the picture below is fully bright or dark.
                let some = if what.starts_with("ColorBurn") || what.starts_with("ColorDodge") { 300 } else { 2000 };
                assert!(far <= x.len() / some, "{what} at {w}x{h}: {far} values differ, by up to {worst}");
            }
        }
    };
    compare(&p, "plain");
    for m in Blend::ALL {
        p.tracks[1].clips[0].blend = m;
        compare(&p, &format!("{m:?}"));
    }
    p.tracks[1].clips[0].blend = Blend::Normal;
    for k in EffectKind::ALL {
        let mut e = Effect::new(k);
        e.file = Some(lut.clone());
        if k == EffectKind::Color {
            for (i, v) in [0.5, 30.0, 20.0, -30.0, 25.0, 10.0, 30.0, 40.0, 35.0, 1.3].into_iter().enumerate() {
                e.params[i] = v.into();
            }
        }
        if k == EffectKind::Balance {
            (0..9).for_each(|i| e.params[i] = (i as f32 * 12.0 - 50.0).into());
        }
        p.tracks[1].clips[0].effects = vec![e.clone()];
        compare(&p, &format!("{k:?}"));
        if matches!(k, EffectKind::Mask | EffectKind::Mirror) {
            e.params[if k == EffectKind::Mask { 4 } else { 0 }] = 1.0.into();
            p.tracks[1].clips[0].effects = vec![e.clone()];
            compare(&p, &format!("{k:?} variant"));
        }
        // On everything below, through an adjustment layer.
        p.tracks[1].clips[0].effects.clear();
        let mut all = Clip::new(901, "all", ClipKind::Adjustment, 0, 25);
        all.effects = vec![e];
        all.opacity = 60.0.into();
        let mut q = p.clone();
        q.overwrite(1, all);
        compare(&q, &format!("{k:?} adjustment"));
    }
    for kind in ShapeKind::ALL {
        let mut q = p.clone();
        let mut s = ShapeProps::new(kind, 180);
        (s.outline, s.gradient, s.shadow) = (4.0.into(), true, true);
        q.place_generated("s", ClipKind::Shape(Box::new(s)), 0, 25);
        compare(&q, &format!("{kind:?}"));
    }
    // Transitions, between a clip and a gradient.
    let mut q = p.clone();
    let mut first = base;
    first.dur = 2;
    q.tracks[0].clips = vec![first];
    let grad = ClipKind::Solid { top: [200, 40, 90, 255], bottom: [10, 90, 250, 128] };
    q.overwrite(0, Clip::new(902, "g", grad, 2, 20));
    for kind in TransitionKind::ALL {
        q.tracks[0].clips[1].trans_in = Some(Transition { kind, dur: 12 });
        compare(&q, &format!("{kind:?}"));
    }
    // Animations, of a video and a title, halfway through and near the end.
    for a in MoveKind::ALL.map(Pick::In).into_iter().chain(LoopKind::ALL.map(Pick::Loop)) {
        let mut q = p.clone();
        for t in 1..3 {
            a.put(&mut q.tracks[t].clips[0], 25.0);
        }
        compare(&q, &format!("{a:?}"));
    }
}

#[test]
fn animations_move_the_picture() {
    let (w, h) = (200usize, 100usize);
    let white = ClipKind::Solid { top: [255; 4], bottom: [255; 4] };
    let mut p = Project { width: w as u32, height: h as u32, ..Default::default() };
    p.set_fps(Fps::new(30, 1));
    let id = p.place_generated("a", white, 0, 90);
    p.clip_mut(id).unwrap().scale = 40.0.into();
    let mut r = Renderer::default();
    // How much of it can be seen, and where its middle is.
    let mut look = |p: &Project, f: i64| {
        let px = r.render(p, f, w, h, false);
        let (mut n, mut x, mut y) = (0.0, 0.0, 0.0);
        for (i, c) in px.chunks_exact(4).enumerate() {
            let v = c[0] as f64 / 255.0;
            (n, x, y) = (n + v, x + v * (i % w) as f64, y + v * (i / w) as f64);
        }
        if n < 1.0 { (0.0, 0.0, 0.0) } else { (n, x / n, y / n) }
    };
    let rest = look(&p, 45);
    assert!((rest.0 - 3200.0).abs() < 5.0 && (rest.1 - 99.5).abs() < 0.1, "{rest:?}");
    for k in MoveKind::ALL {
        let mut q = p.clone();
        Pick::In(k).put(q.clip_mut(id).unwrap(), 30.0);
        Pick::Out(k).put(q.clip_mut(id).unwrap(), 30.0);
        assert_eq!(look(&q, 45), rest, "{k:?} is over in the middle");
        // In and out mirror each other.
        for f in 0..12 {
            let (a, b) = (look(&q, f), look(&q, 89 - f));
            assert!((a.0 - b.0).abs() < 2.0 && (a.1 - b.1).abs() < 0.1 && (a.2 - b.2).abs() < 0.1, "{k:?} {f}: {a:?} {b:?}");
        }
        assert!(look(&q, 0).0 < 0.3 * rest.0, "{k:?} starts out of sight: {:?}", look(&q, 0));
        let early = look(&q, 3);
        let side = match k {
            MoveKind::Left => early.1 < 80.0,
            MoveKind::Right => early.1 > 119.0,
            MoveKind::Top | MoveKind::Bounce => early.0 == 0.0 || early.2 < 40.0,
            MoveKind::Bottom => early.2 > 59.0,
            _ => true,
        };
        assert!(side, "{k:?} comes from the right side: {early:?}");
    }
    for k in LoopKind::ALL {
        let mut q = p.clone();
        Pick::Loop(k).put(q.clip_mut(id).unwrap(), 30.0);
        let seen: Vec<_> = (0..90).map(|f| look(&q, f)).collect();
        let moved = seen.iter().any(|s| (s.0 - rest.0).abs() > 100.0 || (s.1 - rest.1).abs() > 0.4 || (s.2 - rest.2).abs() > 0.4);
        // Turning keeps both the size and the middle.
        assert!(moved || matches!(k, LoopKind::Spin | LoopKind::Sway), "{k:?} does nothing");
    }
    // A typewriter shows letters one after another.
    let mut q = Project { width: w as u32, height: h as u32, ..Default::default() };
    q.set_fps(Fps::new(30, 1));
    let t = TextProps { size: 30.0, ..Default::default() };
    let id = q.place_generated("t", ClipKind::Text(Box::new(t)), 0, 90);
    Pick::In(MoveKind::Typewriter).put(q.clip_mut(id).unwrap(), 30.0);
    let seen: Vec<_> = [0, 15, 30, 60].map(|f| look(&q, f).0).to_vec();
    assert!(seen.is_sorted() && seen[1] > 0.0 && seen[1] < seen[2] && seen[2] < seen[3], "{seen:?}");
}
