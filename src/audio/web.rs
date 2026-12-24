//! Sound decoded by the page and kept in memory; playback by queueing short
//! buffers on the browser's audio clock.

use super::*;
use crate::web;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use wasm_bindgen::prelude::*;

type Key = (PathBuf, u32);

/// Sound that is still arriving, at its own sample rate.
struct Incoming {
    rate: f64,
    data: Vec<[i16; 2]>,
}

thread_local! {
    static MAP: RefCell<HashMap<Key, Conform>> = Default::default();
    static INCOMING: RefCell<HashMap<PathBuf, Incoming>> = Default::default();
}

pub struct Store;

fn key(path: &Path, stretch: f64) -> Key {
    (path.into(), (stretch * 1000.0).round() as u32)
}

impl Store {
    pub fn global() -> &'static Store {
        &Store
    }

    pub fn get(&self, path: &Path, stretch: f64) -> Conform {
        let k = key(path, stretch);
        if let Some(c) = MAP.with_borrow(|m| m.get(&k).cloned()) {
            return c;
        }
        if !crate::disk::exists(path) {
            return Conform::Failed;
        }
        MAP.with_borrow_mut(|m| m.insert(k.clone(), Conform::Pending));
        if k.1 == 1000 {
            web::load_audio(&path.to_string_lossy());
        } else {
            wasm_bindgen_futures::spawn_local(async move {
                let source = loop {
                    match Store.get(&k.0, 1.0) {
                        Conform::Ready(c) => break Some(c),
                        Conform::Failed => break None,
                        Conform::Pending => web::arrival().await,
                    }
                };
                let done = match source {
                    Some(c) => Conform::Ready(Arc::new(stretched(&c, k.1 as f64 / 1000.0).await)),
                    None => Conform::Failed,
                };
                MAP.with_borrow_mut(|m| m.insert(k, done));
                web::repaint();
            });
        }
        Conform::Pending
    }

    /// Never blocks; exporting waits for all sound beforehand.
    pub fn wait(&self, path: &Path, stretch: f64) -> Option<Arc<Conformed>> {
        match self.get(path, stretch) {
            Conform::Ready(c) => Some(c),
            _ => None,
        }
    }

    pub fn pending(&self) -> usize {
        MAP.with_borrow(|m| m.values().filter(|c| matches!(c, Conform::Pending)).count())
    }

    pub fn retry_failed(&self) {
        MAP.with_borrow_mut(|m| m.retain(|_, c| !matches!(c, Conform::Failed)));
    }
}

/// Everything the project needs to be heard is ready (or known to be missing).
pub fn ready(p: &Project) -> bool {
    p.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.kind.is_audio() && c.speed > 0.0).all(|c| {
        let Some(m) = c.kind.media().and_then(|m| p.media(m)) else { return true };
        let s = if c.keep_pitch { c.speed } else { 1.0 };
        !matches!(Store.get(&m.path, s), Conform::Pending)
    })
}

/// Interleaved stereo starting at `at` seconds.
#[wasm_bindgen]
pub fn on_audio(path: &str, rate: f64, at: f64, samples: &[f32]) {
    INCOMING.with_borrow_mut(|m| {
        let inc = m.entry(path.into()).or_insert_with(|| Incoming { rate, data: vec![] });
        let first = (at * inc.rate).round() as i64;
        let mut s = samples.chunks_exact(2);
        // Fill holes with silence and drop what lies before the start, so sound
        // stays in step with the picture. Small jitter is just rounding.
        let gap = first - inc.data.len() as i64;
        if gap > 32 {
            inc.data.resize(first as usize, [0; 2]);
        } else if gap < -32 {
            s.by_ref().take(-gap as usize).for_each(drop);
        }
        inc.data.extend(s.map(|c| [0, 1].map(|i| (c[i].clamp(-1.0, 1.0) * 32767.0) as i16)));
    });
}

#[wasm_bindgen]
pub fn on_audio_end(path: &str, ok: bool) {
    let inc = INCOMING.with_borrow_mut(|m| m.remove(Path::new(path)));
    let done = match inc {
        Some(i) if ok => Conform::Ready(Arc::new(Conformed::new(resample(&i)))),
        _ => Conform::Failed,
    };
    MAP.with_borrow_mut(|m| m.insert(key(Path::new(path), 1.0), done));
    web::repaint();
}

fn push(out: &mut Vec<u8>, s: [f32; 2]) {
    for v in s {
        out.extend(((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
}

/// To `RATE`, with a windowed sinc looked up from a table.
fn resample(i: &Incoming) -> Vec<u8> {
    let step = i.rate / RATE as f64;
    if (step - 1.0).abs() < 1e-9 {
        return i.data.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    }
    const TAPS: i64 = 16;
    const PHASES: usize = 256;
    let cut = (1.0 / step).min(1.0);
    let half = TAPS as f64 / 2.0;
    let table: Vec<[f32; TAPS as usize]> = (0..=PHASES)
        .map(|p| {
            let f = p as f64 / PHASES as f64;
            let w: Vec<f64> = (0..TAPS)
                .map(|k| {
                    let x = k as f64 - half + 1.0 - f;
                    let a = std::f64::consts::PI * x * cut;
                    let sinc = if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
                    sinc * (0.5 + 0.5 * (std::f64::consts::PI * x / half).cos()).max(0.0)
                })
                .collect();
            let sum: f64 = w.iter().sum();
            std::array::from_fn(|k| (w[k] / sum) as f32)
        })
        .collect();
    let n = (i.data.len() as f64 / step) as usize;
    let mut out = Vec::with_capacity(n * 4);
    for k in 0..n {
        let pos = k as f64 * step;
        let base = pos as i64;
        let w = &table[((pos - base as f64) * PHASES as f64).round() as usize];
        let mut s = [0f32; 2];
        for (t, w) in w.iter().enumerate() {
            if let Some(v) = i.data.get((base + t as i64 - TAPS / 2 + 1) as usize) {
                s[0] += v[0] as f32 * w;
                s[1] += v[1] as f32 * w;
            }
        }
        push(&mut out, s.map(|v| v / 32768.0));
    }
    out
}

/// Change the length without changing the pitch: overlapping grains, each moved
/// a little so that its waveform lines up with the one before.
async fn stretched(c: &Conformed, speed: f64) -> Conformed {
    const HOP: usize = 960;
    const SEEK: i64 = 480;
    let n = (c.frames as f64 / speed) as usize;
    let mut out: Vec<u8> = Vec::with_capacity(n * 4 + HOP * 4);
    let mono = |i: i64| {
        let s = c.at(i);
        s[0] + s[1]
    };
    // Where the previous grain would have carried on.
    let mut follow = 0i64;
    let mut grain = 0usize;
    while out.len() < n * 4 {
        let ideal = (grain as f64 * HOP as f64 * speed) as i64;
        let mut best = (ideal, f32::MIN);
        if grain > 0 {
            let score = |at: i64, every: usize| {
                let (mut dot, mut e) = (0f32, 1e-6f32);
                for k in (0..HOP as i64).step_by(every) {
                    let (a, b) = (mono(follow + k), mono(at + k));
                    dot += a * b;
                    e += b * b;
                }
                dot / e.sqrt()
            };
            for d in (-SEEK..=SEEK).step_by(12) {
                let s = score(ideal + d, 8);
                if s > best.1 {
                    best = (ideal + d, s);
                }
            }
            let rough = best.0;
            best.1 = f32::MIN;
            for d in -11..=11 {
                let s = score(rough + d, 4);
                if s > best.1 {
                    best = (rough + d, s);
                }
            }
        }
        for k in 0..HOP as i64 {
            let f = 0.5 - 0.5 * (std::f32::consts::PI * k as f32 / HOP as f32).cos();
            let (a, b) = (c.at(follow + k), c.at(best.0 + k));
            push(&mut out, [0, 1].map(|i| a[i] + (b[i] - a[i]) * f));
        }
        follow = best.0 + HOP as i64;
        grain += 1;
        if grain % 100 == 0 {
            web::breathe().await;
        }
    }
    out.truncate(n * 4);
    Conformed::new(out)
}

pub struct Player {
    project: Arc<Project>,
    mixer: Mixer,
    playing: bool,
    base: f64,
    rate: f64,
    /// Audio clock time that corresponds to `base`.
    zero: f64,
    /// Output samples queued since then.
    queued: u64,
    /// When each queued block sounds, and how loud it is.
    peaks: Vec<(f64, [f32; 2])>,
}

const BLOCK: usize = 2048;

impl Player {
    pub fn new() -> Self {
        Self {
            project: Default::default(),
            mixer: Mixer::default(),
            playing: false,
            base: 0.0,
            rate: 1.0,
            zero: 0.0,
            queued: 0,
            peaks: vec![],
        }
    }

    pub fn has_device(&self) -> bool {
        true
    }

    pub fn set_project(&mut self, p: Arc<Project>) {
        self.project = p;
    }

    pub fn play(&mut self, from: f64, rate: f64) {
        web::audio_stop();
        (self.playing, self.base, self.rate, self.queued) = (true, from, rate, 0);
        self.peaks.clear();
        self.zero = web::audio_start();
        self.pump();
    }

    pub fn stop(&mut self) {
        web::audio_stop();
        self.playing = false;
        self.peaks.clear();
    }

    /// Keep a quarter of a second queued.
    pub fn pump(&mut self) {
        if !self.playing {
            return;
        }
        let now = web::audio_time();
        // After a stall, skip what should have been heard already.
        let due = ((now - self.zero) * RATE as f64) as i64;
        if due > self.queued as i64 {
            self.queued = due as u64;
        }
        let mut buf = vec![0f32; BLOCK * 2];
        while (self.queued as f64 / RATE as f64) < now - self.zero + 0.25 {
            let t = self.queued as f64 / RATE as f64;
            self.mixer.mix(&self.project, self.base + t * self.rate, self.rate, RATE, &mut buf);
            web::audio_push(&buf, self.zero + t);
            let peak = |c: usize| buf.iter().skip(c).step_by(2).fold(0f32, |m, v| m.max(v.abs()));
            self.peaks.push((self.zero + t, [peak(0), peak(1)]));
            self.queued += BLOCK as u64;
        }
        let old = now - BLOCK as f64 / RATE as f64;
        self.peaks.retain(|p| p.0 > old);
    }

    pub fn position(&self) -> f64 {
        self.base + (web::audio_time() - self.zero).max(0.0) * self.rate
    }

    pub fn levels(&self) -> [f32; 2] {
        self.peaks.first().map_or([0.0; 2], |p| p.1)
    }
}
