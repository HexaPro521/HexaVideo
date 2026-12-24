//! End-to-end checks against real files made by ffmpeg. Each test makes its
//! own footage so they can run in parallel.

use hexavideo::audio::{Mixer, RATE};
use hexavideo::compose::Renderer;
use hexavideo::decode::Pool;
use hexavideo::export::*;
use hexavideo::ffmpeg;
use hexavideo::model::*;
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
    let f = d.join("p.hexv");
    p.save(&f).unwrap();
    p.save(&f).unwrap();
    assert_eq!(Project::load(&f).unwrap(), p);
    let _ = std::fs::remove_dir_all(d);
}
