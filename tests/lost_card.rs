//! The graphics card disappearing halfway must not cost the user their export.
//! Alone in this file because the loss lasts for the whole process.

use hexavideo::compose::{Renderer, gpu};
use hexavideo::export::{Format, Hw, Progress, Settings, export};
use hexavideo::ffmpeg;
use hexavideo::model::*;
use std::sync::atomic::Ordering::Relaxed;

#[test]
fn export_survives_a_lost_card() {
    assert!(ffmpeg::locate());
    if gpu::get().is_none() {
        println!("no usable graphics card: skipped");
        return;
    }
    let d = std::env::temp_dir().join(format!("hexavideo-lost-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut p = Project { width: 640, height: 360, ..Default::default() };
    let solid = ClipKind::Solid { top: [200, 30, 30, 255], bottom: [200, 30, 30, 255] };
    p.overwrite(0, Clip::new(900, "a", solid, 0, 1500));
    let s = Settings {
        path: d.join("out.mp4"),
        format: Format::H264,
        hw: Hw::Software,
        width: 640,
        height: 360,
        quality: 40.0,
        audio_kbps: 128,
        range: p.range(),
    };
    let pr = Progress::default();
    std::thread::scope(|t| {
        t.spawn(|| {
            while pr.done.load(Relaxed) < 60 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            gpu::lose();
        });
        export(&p, &s, &pr).unwrap();
    });
    assert!(gpu::broken(), "the card was lost while exporting");
    let m = ffmpeg::probe(&s.path).unwrap();
    assert_eq!((m.duration * m.fps.get()).round() as i64, 1500);
    // Later pictures come from the processor.
    let px = Renderer::default().render(&p, 1, 64, 36, false);
    assert_eq!(px[..4], [200, 30, 30, 255]);
    let _ = std::fs::remove_dir_all(&d);
}
