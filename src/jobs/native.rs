//! Jobs run on a few worker threads.

use super::*;
use crate::export::detect_hardware;
use crate::ffmpeg::{self, app_dir};
use parking_lot::Mutex;
use std::hash::{Hash, Hasher};
use std::path::Path;

type Job = Box<dyn FnOnce() + Send>;

pub struct Jobs {
    queue: Sender<(String, Job)>,
    out: Sender<Msg>,
    pub msgs: Receiver<Msg>,
    active: Arc<Mutex<Vec<String>>>,
    ctx: egui::Context,
    pub scrub: ScrubTable,
}

impl Jobs {
    pub fn new(ctx: egui::Context) -> Self {
        let (queue, rx) = unbounded::<(String, Job)>();
        let (out, msgs) = unbounded();
        let active: Arc<Mutex<Vec<String>>> = Default::default();
        for _ in 0..3 {
            let (rx, active, ctx) = (rx.clone(), active.clone(), ctx.clone());
            std::thread::spawn(move || {
                for (label, job) in rx {
                    job();
                    let mut a = active.lock();
                    if let Some(i) = a.iter().position(|l| *l == label) {
                        a.remove(i);
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { queue, out, msgs, active, ctx, scrub: Default::default() }
    }

    pub fn context(&self) -> egui::Context {
        self.ctx.clone()
    }

    /// Descriptions of queued and running jobs.
    pub fn active(&self) -> Vec<String> {
        self.active.lock().clone()
    }

    fn push(&self, label: String, f: impl FnOnce() -> Msg + Send + 'static) {
        self.active.lock().push(label.clone());
        let (out, ctx) = (self.out.clone(), self.ctx.clone());
        let job: Job = Box::new(move || {
            let _ = out.send(f());
            ctx.request_repaint();
        });
        let _ = self.queue.send((label, job));
    }

    pub fn startup(&self) {
        let (out, ctx) = (self.out.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = out.send(Msg::Fonts(crate::text::families()));
            // Leave the machine to the first imports before trying encoders.
            std::thread::sleep(std::time::Duration::from_secs(4));
            let _ = out.send(Msg::Hardware(detect_hardware()));
            ctx.request_repaint();
        });
    }

    pub fn import(&self, path: PathBuf) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.push(format!("Importing {name}"), move || {
            let r = ffmpeg::probe(&path).map_err(|e| e.to_string());
            Msg::Imported(path, r)
        });
    }

    pub fn strip(&self, m: &Media) {
        let (m, scrub) = (m.clone(), self.scrub.clone());
        self.push(format!("Thumbnails for {}", m.name), move || {
            let s = match strip(&m) {
                Ok((s, small)) => {
                    scrub.lock().insert(m.path.clone(), Arc::new(small));
                    s
                }
                Err(_) => Strip { thumb_w: 0, h: 0, count: 0, secs_per: 1.0, px: vec![] },
            };
            Msg::Strip(m.path, s)
        });
    }

    pub fn proxy(&self, m: &Media) {
        let m = m.clone();
        self.push(format!("Proxy for {}", m.name), move || Msg::Proxy(m.id, proxy(&m).map_err(|e| e.to_string())));
    }
}

/// Small frames spread over the file, both as a picture for the timeline and
/// one by one for scrubbing.
fn strip(m: &Media) -> anyhow::Result<(Strip, Scrub)> {
    let h = 144usize;
    let w = ((h as f64 * m.width as f64 / m.height as f64 / 4.0).round() as usize * 4).clamp(16, 512);
    let still = m.kind == MediaKind::Image;
    let count = if still { 1 } else { ((m.duration / 0.4).ceil() as usize).clamp(1, if crate::mem::TIGHT { 80 } else { 240 }) };
    let secs_per = (m.duration / count as f64).max(0.04);
    let mut c = ffmpeg::ffmpeg();
    if m.duration > 60.0 {
        // Key frames alone are plenty for long footage and far faster to read.
        c.args(["-skip_frame", "nokey"]);
    }
    c.args(ffmpeg::input_args(m)).arg("-i").arg(&m.path);
    let fps = if still { String::new() } else { format!("fps={:.8}:start_time=0,", 1.0 / secs_per) };
    c.args(["-map", &format!("0:{}", m.vstream), "-frames:v", &count.to_string()]);
    c.args(["-vf", &format!("{fps}{}", ffmpeg::rgba_filter(m, w as u32, h as u32)), "-f", "rawvideo", "pipe:1"]);
    let data = ffmpeg::run(c)?;
    let frames: Vec<Arc<Img>> =
        data.chunks_exact(w * h * 4).map(|p| Arc::new(Img { w, h, px: p.to_vec(), alpha: m.alpha, yuv: None })).collect();
    arrange(frames, secs_per).ok_or_else(|| anyhow::anyhow!("no picture"))
}

fn hash_name(path: &Path) -> anyhow::Result<String> {
    let meta = std::fs::metadata(path)?;
    let mut h = std::hash::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()).hash(&mut h);
    Ok(format!("{:016x}", h.finish()))
}

/// Small, quick to seek stand-in used only for the preview.
fn proxy(m: &Media) -> anyhow::Result<PathBuf> {
    let out = app_dir("proxies").join(hash_name(&m.path)? + ".mp4");
    if out.exists() {
        return Ok(out);
    }
    let tmp = out.with_extension("tmp.mp4");
    let k = (960.0 / m.width.max(m.height) as f64).min(1.0);
    let even = |v: u32| ((v as f64 * k / 2.0).round() as u32 * 2).max(2);
    let mut c = ffmpeg::ffmpeg();
    c.arg("-y").arg("-i").arg(&m.path).args(["-map", &format!("0:{}", m.vstream), "-an", "-vf"]);
    c.arg(format!(
        "fps={}/{}:start_time=0:round=near,{},scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        m.fps.num,
        m.fps.den,
        ffmpeg::rgba_filter(m, even(m.width), even(m.height))
    ));
    c.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "22", "-g", "12", "-bf", "0", "-colorspace", "bt709"]);
    c.arg(&tmp);
    ffmpeg::run(c)?;
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}
