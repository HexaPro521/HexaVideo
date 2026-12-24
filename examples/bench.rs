//! Measures preview and export speed on a layered timeline:
//! `cargo run --release --example bench -- footage.mp4 out_folder`

use hexavideo::compose::{Output, Renderer, gpu};
use hexavideo::effects::{Effect, EffectKind};
use hexavideo::export::{Format, Hw, Progress, Settings, export};
use hexavideo::{ffmpeg, model::*};
use std::path::PathBuf;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(ffmpeg::locate() && a.len() == 2, "usage: bench footage out_folder");
    let mut m = ffmpeg::probe(a[0].as_ref())?;
    let mut p = Project { width: m.width, height: m.height, ..Default::default() };
    p.set_fps(m.fps);
    m.id = p.new_id();
    let id = m.id;
    p.media.push(m);
    p.place_media(id, None, 0, false);
    let cut = p.duration() / 2;
    p.split_all(cut);
    p.tracks[0].clips[1].trans_in = Some(Transition { kind: TransitionKind::Dissolve, dur: 25 });
    let mut fx = Effect::new(EffectKind::Color);
    fx.params[1] = 20.0.into();
    fx.params[6] = 25.0.into();
    p.tracks[0].clips[0].effects.push(fx);
    // Picture in picture with a drop-in title.
    let mut pip = p.tracks[0].clips[0].clone();
    pip.id = p.new_id();
    pip.link = 0;
    pip.effects.clear();
    pip.scale = 30.0.into();
    pip.x = (p.width as f32 * 0.32).into();
    pip.y = (p.height as f32 * -0.3).into();
    p.overwrite(1, pip);
    let title = TextProps { size: p.height as f32 / 10.0, ..Default::default() };
    p.place_generated("Title", ClipKind::Text(Box::new(title)), 10, cut - 10);
    let out = PathBuf::from(&a[1]);
    p.save(&out.join("bench.hexv"))?;

    let k = (1920.0 / p.width as f64).min(1.0) * 0.6667;
    let (w, h) = ((p.width as f64 * k) as usize / 2 * 2, (p.height as f64 * k) as usize / 2 * 2);
    let mut r = Renderer::default();
    r.render(&p, 0, w, h, false);
    let n = p.duration().min(200);
    let t = Instant::now();
    let mut worst = 0f32;
    for f in 1..n {
        let q = Instant::now();
        r.render(&p, f, w, h, false);
        r.prewarm(&p, f, 30, w);
        worst = worst.max(q.elapsed().as_secs_f32() * 1000.0);
    }
    println!("preview {w}x{h}: {:.0} fps, slowest frame {worst:.0} ms", (n - 1) as f64 / t.elapsed().as_secs_f64());
    let (w, h) = (p.width as usize, p.height as usize);
    r.render(&p, 0, w, h, false);
    let mut pic = vec![];
    // The best of several: other programs only ever make it slower.
    let best = |f: &mut dyn FnMut()| {
        let one = |f: &mut dyn FnMut()| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        };
        (0..15).map(|_| one(f)).fold(f64::MAX, f64::min)
    };
    let ms = best(&mut || pic = r.render(&p, 0, w, h, false));
    println!("compositing alone {w}x{h}: {ms:.1} ms, with {}", gpu::describe().unwrap_or("CPU"));
    let mut wait = f64::MAX;
    let ms = best(&mut || match r.start(&p, 0, w, h, false, gpu::Want::Yuv) {
        Output::Later(l) => {
            let t = Instant::now();
            l.with(|b| assert!(b[0] > 0));
            wait = wait.min(t.elapsed().as_secs_f64() * 1e3);
        }
        Output::Rgba(px) => drop(hexavideo::yuv::from_rgba(&px, w, h)),
        _ => {}
    });
    let wait = if wait < f64::MAX { format!(", of which waiting for the card {wait:.1} ms") } else { String::new() };
    println!("the same for an encoder: {ms:.1} ms{wait}");
    let t = Instant::now();
    let yuv = hexavideo::yuv::from_rgba(&pic, w, h);
    let mid = t.elapsed();
    hexavideo::yuv::to_rgba(&yuv, w, h, "bt709");
    println!("to YUV {:.1} ms, from YUV {:.1} ms", mid.as_secs_f64() * 1e3, (t.elapsed() - mid).as_secs_f64() * 1e3);
    let mut pool = hexavideo::decode::Pool::default();
    let m = &p.media[0];
    pool.frame(m, 0.0, m.width, m.height);
    let t = Instant::now();
    (1..60).for_each(|i| drop(pool.frame(m, i as f64 / m.fps.get(), m.width, m.height)));
    println!("decoding alone: {:.0} fps", 59.0 / t.elapsed().as_secs_f64());
    drop((r, pool));
    let mut r = Renderer::default();
    r.render(&p, 0, w, h, false);
    let half = p.duration() / 2;
    for (name, from) in [("three layers", 1), ("one layer", half + 40)] {
        r.render(&p, from - 1, w, h, false);
        let t = Instant::now();
        (from..from + 30).for_each(|f| hexavideo::mem::BYTES.give(r.render(&p, f, w, h, false)));
        println!("render {name}: {:.1} ms per frame", t.elapsed().as_secs_f64() * 1e3 / 30.0);
    }
    drop(r);
    for hw in [Hw::Nvenc, Hw::Software] {
        let s = Settings {
            path: out.join(format!("bench-{hw:?}.mp4")),
            format: Format::H264,
            hw,
            width: p.width,
            height: p.height,
            quality: 65.0,
            audio_kbps: 192,
            range: p.range(),
        };
        let t = Instant::now();
        match export(&p, &s, &Progress::default()) {
            Ok(()) => println!("export {hw:?} {}x{}: {:.0} fps", p.width, p.height, p.duration() as f64 / t.elapsed().as_secs_f64()),
            Err(e) => println!("export {hw:?}: {e}"),
        }
    }
    Ok(())
}
