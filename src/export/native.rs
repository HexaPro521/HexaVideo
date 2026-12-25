//! Export by piping pictures into ffmpeg.

use super::*;
use crate::audio::{Mixer, RATE};
use crate::compose::gpu::{self, Want};
use crate::compose::{Output, Renderer};
use crate::mem::BYTES;
use crate::{ffmpeg, yuv};
use anyhow::Context;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::Ordering::Relaxed;

pub fn formats() -> Vec<Format> {
    Format::ALL.to_vec()
}

/// Try a tiny encode with each hardware encoder; drivers decide what works.
pub fn detect_hardware() -> Vec<(Hw, Format)> {
    let mut v = vec![];
    for &hw in Hw::HARDWARE {
        for f in [Format::H264, Format::Hevc, Format::Av1] {
            let Some(encoder) = hw.encoder(f) else { continue };
            let mut c = ffmpeg::ffmpeg();
            c.args(["-f", "lavfi", "-i", "color=black:s=640x360:r=30:d=0.2", "-c:v", encoder]);
            c.args(["-f", "null", "-"]);
            if ffmpeg::run(c).is_ok() {
                v.push((hw, f));
            } else if f == Format::H264 {
                break; // No such hardware.
            }
        }
    }
    v
}

fn video_args(s: &Settings, fps: f64) -> Result<Vec<String>> {
    let q = s.quality.clamp(0.0, 100.0);
    let map = |worst: f32, best: f32| format!("{:.0}", worst + (best - worst) * q / 100.0);
    let a = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut v = match s.format {
        Format::H264 | Format::Hevc | Format::Av1 => {
            let enc = s.hw.encoder(s.format).context("Encoder not available")?;
            let mut v = a(&["-c:v", enc]);
            match (s.hw, s.format) {
                (Hw::Software, Format::Av1) => v.extend(a(&["-crf", &map(55.0, 18.0), "-preset", "7"])),
                (Hw::Software, f) => {
                    v.extend(a(&["-crf", &map(36.0, 12.0), "-preset", "medium"]));
                    if f == Format::Hevc {
                        v.extend(a(&["-x265-params", "log-level=error"]));
                    }
                }
                (Hw::Nvenc, f) => {
                    let cq = if f == Format::Av1 { map(52.0, 18.0) } else { map(38.0, 14.0) };
                    v.extend(a(&["-preset", "p5", "-rc", "vbr", "-cq", &cq, "-b:v", "0"]));
                }
                (Hw::Amf, f) => {
                    let qp = if f == Format::Av1 { map(180.0, 50.0) } else { map(38.0, 14.0) };
                    v.extend(a(&["-rc", "cqp", "-qp_i", &qp, "-qp_p", &qp]));
                }
                (Hw::Qsv, _) => v.extend(a(&["-global_quality", &map(38.0, 14.0)])),
                // A quality scale exists only on Apple's own chips; a bit rate works everywhere.
                (Hw::VideoToolbox, f) => {
                    let per_pixel = 0.03 * 2f64.powf(s.quality as f64 / 24.0) * if f == Format::H264 { 1.0 } else { 0.6 };
                    let rate = (s.width as f64 * s.height as f64 * fps * per_pixel).max(2e5) as u64;
                    v.extend(a(&["-b:v", &rate.to_string(), "-allow_sw", "1"]));
                }
            }
            if s.format == Format::Hevc {
                v.extend(a(&["-tag:v", "hvc1"]));
            }
            v.extend(a(&["-pix_fmt", if s.hw == Hw::Qsv { "nv12" } else { "yuv420p" }, "-movflags", "+faststart"]));
            v
        }
        Format::ProRes => a(&["-c:v", "prores_ks", "-profile:v", "3", "-vendor", "apl0", "-pix_fmt", "yuv422p10le"]),
        Format::ProRes4444 => {
            a(&["-c:v", "prores_ks", "-profile:v", "4", "-vendor", "apl0", "-pix_fmt", "yuva444p10le"])
        }
        Format::Vp9 => a(&[
            "-c:v", "libvpx-vp9", "-crf", &map(50.0, 15.0), "-b:v", "0", "-row-mt", "1", "-cpu-used", "3", "-pix_fmt",
            "yuva420p",
        ]),
        Format::Gif => a(&["-loop", "0"]),
        Format::PngSequence => a(&["-c:v", "png", "-pix_fmt", "rgba"]),
        _ => vec![],
    };
    if !matches!(s.format, Format::Gif | Format::PngSequence) {
        v.extend(a(&["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]));
    }
    Ok(v)
}

fn audio_args(s: &Settings) -> Vec<String> {
    let k = format!("{}k", s.audio_kbps);
    let v: &[&str] = match s.format {
        Format::Wav | Format::ProRes | Format::ProRes4444 => &["-c:a", "pcm_s24le"],
        Format::Mp3 => &["-c:a", "libmp3lame", "-b:a", &k],
        Format::Vp9 => &["-c:a", "libopus", "-b:a", &k],
        _ => &["-c:a", "aac", "-b:a", &k],
    };
    v.iter().map(|s| s.to_string()).collect()
}

/// Deletes a file when dropped.
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_audio(p: &Project, range: (i64, i64), path: &Path, pr: &Progress) -> Result<()> {
    let fps = p.fps.get();
    let total = ((range.1 - range.0) as f64 / fps * RATE as f64).round() as usize;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut m = Mixer::offline();
    let mut buf = vec![0f32; 8192 * 2];
    let mut at = 0;
    while at < total {
        if pr.cancel.load(Relaxed) {
            bail!("Cancelled");
        }
        let n = 8192.min(total - at);
        m.mix(p, range.0 as f64 / fps + at as f64 / RATE as f64, 1.0, RATE, &mut buf[..n * 2]);
        for s in &buf[..n * 2] {
            f.write_all(&s.to_le_bytes())?;
        }
        at += n;
    }
    f.flush()?;
    Ok(())
}

pub fn export(p: &Project, s: &Settings, pr: &Progress) -> Result<()> {
    let card = gpu::get().is_some();
    let r = attempt(p, s, pr);
    // A graphics card that gave up halfway leaves a broken file: start over
    // without it.
    if r.is_err() && card && gpu::broken() && !pr.cancel.load(Relaxed) {
        pr.done.store(0, Relaxed);
        return attempt(p, s, pr);
    }
    r
}

fn attempt(p: &Project, s: &Settings, pr: &Progress) -> Result<()> {
    let (a, b) = s.range;
    check(p, s)?;
    let sources: Vec<&Media> = p.media.iter().filter(|m| m.path == s.path).collect();
    if !sources.is_empty() {
        bail!("{} is used in this project. Choose another file name.", s.path.display());
    }
    pr.total.store(b - a, Relaxed);

    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let pcm = Temp(ffmpeg::app_dir("cache").join(format!("mix-{stamp}.f32")));
    let sound = s.format.has_audio() && p.tracks.iter().any(|t| t.kind == TrackKind::Audio && !t.clips.is_empty());
    if sound || s.format.audio_only() {
        write_audio(p, s.range, &pcm.0, pr)?;
    }
    let mut c = ffmpeg::ffmpeg();
    c.arg("-y");
    if s.format.audio_only() {
        c.args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"]).arg(&pcm.0);
        c.args(audio_args(s)).arg(&s.path);
        ffmpeg::run(c)?;
        pr.done.store(b - a, Relaxed);
        return Ok(());
    }

    let (w, h) = ((s.width.max(2) / 2 * 2) as usize, (s.height.max(2) / 2 * 2) as usize);
    let planar = matches!(s.format, Format::H264 | Format::Hevc | Format::Av1);
    c.args(["-f", "rawvideo", "-pix_fmt", if planar { "yuv420p" } else { "rgba" }, "-s", &format!("{w}x{h}")]);
    if planar {
        c.args(["-color_range", "tv", "-colorspace", "bt709"]);
    }
    c.args(["-framerate", &format!("{}/{}", p.fps.num, p.fps.den), "-i", "pipe:0"]);
    if sound {
        c.args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"]).arg(&pcm.0);
        c.args(["-map", "0:v", "-map", "1:a"]).args(audio_args(s));
    }
    match s.format {
        Format::Gif => {
            c.args(["-vf", "split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4"]);
        }
        _ if planar || s.format == Format::PngSequence => {}
        _ => {
            c.args(["-vf", "scale=out_color_matrix=bt709:out_range=tv"]);
        }
    }
    c.args(video_args(s, p.fps.get())?);
    let target = if s.format == Format::PngSequence {
        let stem = s.path.file_stem().unwrap_or_default().to_string_lossy().replace('%', "%%");
        s.path.with_file_name(format!("{stem}_%05d.png"))
    } else {
        s.path.clone()
    };
    c.arg(&target).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = c.spawn().context("Could not start ffmpeg")?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = stderr.read_to_end(&mut v);
        String::from_utf8_lossy(&v).into_owned()
    });
    // Write on another thread so rendering and encoding overlap.
    let (tx, rx) = crossbeam_channel::bounded::<Output>(if crate::mem::TIGHT { 1 } else { 4 });
    let writer = std::thread::spawn(move || {
        for f in rx {
            let ok = match f {
                Output::Rgba(px) => {
                    let f = if planar {
                        let y = yuv::from_rgba(&px, w, h);
                        BYTES.give(px);
                        y
                    } else {
                        px
                    };
                    let ok = stdin.write_all(&f).is_ok();
                    BYTES.give(f);
                    ok
                }
                Output::Later(r) => r.with(|b| stdin.write_all(b).is_ok()).unwrap_or(false),
                Output::Screen(_) => false,
            };
            if !ok {
                return;
            }
        }
    });
    let card = gpu::get().is_some();
    let mut r = Renderer::default();
    let ahead = p.fps.get() as i64;
    for f in a..b {
        if pr.cancel.load(Relaxed) {
            break;
        }
        let img = r.start(p, f, w, h, s.format.alpha(), if planar { Want::Yuv } else { Want::Rgba });
        r.prewarm(p, f, ahead, w);
        if tx.send(img).is_err() {
            break;
        }
        pr.done.store(f - a + 1, Relaxed);
    }
    drop(tx);
    let cancelled = pr.cancel.load(Relaxed);
    if cancelled {
        let _ = child.kill();
    }
    let _ = writer.join();
    let status = child.wait()?;
    let err = errors.join().unwrap_or_default();
    if cancelled {
        if s.format != Format::PngSequence {
            let _ = std::fs::remove_file(&s.path);
        }
        bail!("Cancelled");
    }
    if !status.success() {
        bail!("{}", ffmpeg::last_lines(&err));
    }
    if card && gpu::broken() {
        bail!("The graphics card stopped responding.");
    }
    Ok(())
}

/// Save one frame as a picture.
pub fn still(p: &Project, frame: i64, path: &Path) -> Result<()> {
    let img = Renderer::default().render(p, frame, p.width as usize, p.height as usize, false);
    let mut c = ffmpeg::ffmpeg();
    c.args(["-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{}x{}", p.width, p.height), "-i", "pipe:0"]);
    c.args(["-frames:v", "1", "-update", "1", "-q:v", "2"]).arg(path);
    c.stdin(Stdio::piped()).stderr(Stdio::piped());
    let mut ch = c.spawn()?;
    ch.stdin.take().unwrap().write_all(&img)?;
    let o = ch.wait_with_output()?;
    if !o.status.success() {
        bail!("{}", ffmpeg::last_lines(&String::from_utf8_lossy(&o.stderr)));
    }
    Ok(())
}

pub fn start(p: Arc<Project>, settings: Settings) -> Running {
    let progress = Arc::new(Progress::default());
    let (tx, result) = crossbeam_channel::bounded(1);
    let (pr, s) = (progress.clone(), settings.clone());
    std::thread::spawn(move || {
        let _ = tx.send(export(&p, &s, &pr));
    });
    Running { progress, result, started: web_time::Instant::now(), settings }
}
