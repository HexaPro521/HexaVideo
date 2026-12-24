//! Export through the browser's encoders.

use super::*;
use crate::audio::{self, Mixer, RATE};
use crate::compose::Renderer;
use crate::decode::Draft;
use crate::mem::BYTES;
use crate::{web, yuv};
use std::cell::RefCell;
use std::sync::atomic::Ordering::Relaxed;

thread_local! {
    static AVAILABLE: RefCell<Vec<Format>> = const { RefCell::new(vec![]) };
}

pub fn set_available(names: &[String]) {
    let v = Format::ALL.into_iter().filter(|f| names.iter().any(|n| *n == format!("{f:?}"))).collect();
    AVAILABLE.set(v);
}

pub fn formats() -> Vec<Format> {
    AVAILABLE.with_borrow(Clone::clone)
}

pub fn start(p: Arc<Project>, settings: Settings) -> Running {
    let progress = Arc::new(Progress::default());
    let (tx, result) = crossbeam_channel::bounded(1);
    let (pr, s) = (progress.clone(), settings.clone());
    wasm_bindgen_futures::spawn_local(async move {
        web::exporting(true);
        let r = export(&p, &s, &pr).await;
        web::exporting(false);
        if r.is_err() {
            web::export_abort().await;
        }
        let _ = tx.send(r);
        web::repaint();
    });
    Running { progress, result, started: web_time::Instant::now(), settings }
}

async fn export(p: &Project, s: &Settings, pr: &Progress) -> Result<()> {
    check(p, s)?;
    let (a, b) = s.range;
    pr.total.store(b - a, Relaxed);
    while !audio::web::ready(p) {
        if pr.cancel.load(Relaxed) {
            bail!("Cancelled");
        }
        web::arrival().await;
    }
    let (w, h) = ((s.width.max(2) / 2 * 2) as usize, (s.height.max(2) / 2 * 2) as usize);
    let fps = p.fps.get();
    let video = !s.format.audio_only();
    let sound = s.format.audio_only() || p.tracks.iter().any(|t| t.kind == TrackKind::Audio && !t.clips.is_empty());
    let setup = serde_json::json!({
        "name": s.path.to_string_lossy(), "format": format!("{:?}", s.format), "video": video, "audio": sound,
        "w": w, "h": h, "fps": fps, "quality": s.quality, "kbps": s.audio_kbps,
    });
    web::export_start(&setup.to_string()).await.map_err(web::message)?;

    let mut r = Renderer::default();
    let mut mixer = Mixer::offline();
    let total = ((b - a) as f64 / fps * RATE as f64).round() as usize;
    let mut done = 0usize;
    let mut buf = vec![0f32; 9600 * 2];
    let ahead = fps as i64 / 2;
    for f in a..b {
        // Sound runs slightly ahead so the file is well interleaved.
        let upto = if sound { (((f - a) as f64 / fps + 0.5) * RATE as f64) as usize } else { 0 };
        while done < upto.min(total) {
            let n = 9600.min(total - done);
            let at = done as f64 / RATE as f64;
            mixer.mix(p, a as f64 / fps + at, 1.0, RATE, &mut buf[..n * 2]);
            web::export_audio(js_sys::Float32Array::from(&buf[..n * 2]), at).await.map_err(web::message)?;
            done += n;
        }
        if video {
            let since = web_time::Instant::now();
            let img = loop {
                let img = r.render(p, f, w, h, false);
                if r.pool.quality == Draft::Exact {
                    break img;
                }
                BYTES.give(img);
                if since.elapsed().as_secs() > 30 {
                    bail!("Decoding stopped at frame {f}. The device may be out of memory; try a smaller size.");
                }
                web::arrival().await;
                if pr.cancel.load(Relaxed) {
                    bail!("Cancelled");
                }
            };
            r.prewarm(p, f, ahead, w);
            let y = yuv::from_rgba(&img, w, h);
            BYTES.give(img);
            let js = js_sys::Uint8Array::from(&y[..]);
            BYTES.give(y);
            web::export_frame(js, (f - a) as f64).await.map_err(web::message)?;
        }
        pr.done.store(f - a + 1, Relaxed);
        if video || f % 15 == 0 {
            web::repaint();
            web::breathe().await;
        }
        if pr.cancel.load(Relaxed) {
            bail!("Cancelled");
        }
    }
    web::export_finish().await.map_err(web::message)?;
    Ok(())
}

/// Save one frame as a PNG. Finishes later, once the picture has been decoded.
pub fn still(p: &Project, frame: i64, path: &std::path::Path) -> Result<()> {
    let (p, name) = (p.clone(), path.to_string_lossy().into_owned());
    wasm_bindgen_futures::spawn_local(async move {
        let mut r = Renderer::default();
        let since = web_time::Instant::now();
        loop {
            let px = r.render(&p, frame, p.width as usize, p.height as usize, false);
            if r.pool.quality == Draft::Exact {
                return web::deliver_png(&name, p.width, p.height, &px);
            }
            if since.elapsed().as_secs() > 30 {
                return web::on_error("The frame could not be read.".into());
            }
            web::arrival().await;
        }
    });
    Ok(())
}
