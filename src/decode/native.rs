//! Decoding through streaming ffmpeg processes. Each `Source` is one running
//! ffmpeg that produces frames ahead of time.

use super::*;
use crate::mem::TIGHT;
use crate::{ffmpeg, yuv};
use crossbeam_channel::{Receiver, bounded};
use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Child, Stdio};

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    w: u32,
    h: u32,
}

struct Source {
    key: Key,
    child: Child,
    rx: Receiver<Vec<u8>>,
    /// Index of the next frame the stream will deliver.
    next: i64,
    start: i64,
    /// What the pictures are, see `Img::yuv`.
    yuv: Option<&'static str>,
    ended: bool,
    cache: BTreeMap<i64, Arc<Img>>,
    used: u64,
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Source {
    fn open(m: &Media, key: Key, start: i64, raw: bool) -> anyhow::Result<Self> {
        let start = start.max(0);
        let mut c = ffmpeg::ffmpeg();
        let using_proxy = key.path != m.path;
        if !using_proxy {
            c.args(ffmpeg::input_args(m));
        }
        if start > 0 {
            // Seek a little early; the fps filter below drops the surplus.
            c.args(["-ss", &format!("{:.6}", ((start as f64 - 1.5) / m.fps.get()).max(0.0))]);
        }
        // Original timestamps put every seek on the same absolute frame grid.
        c.arg("-copyts");
        c.arg("-i").arg(&key.path);
        c.args(["-map", &if using_proxy { "0:v:0".into() } else { format!("0:{}", m.vstream) }]);
        let mut pm = m.clone();
        if using_proxy {
            (pm.hdr, pm.matrix, pm.start, pm.yuv420) = (false, "bt709".into(), 0.0, true);
        }
        let planar = pm.yuv420 && key.w % 2 == 0 && key.h % 2 == 0;
        c.args([
            "-vf",
            &format!(
                // tpad: without a duration on the last frame, fps would drop it.
                "setpts=PTS-({:.6})/TB,tpad=stop=2:stop_mode=clone,fps={}/{}:start_time={:.6}:round=near,{}",
                pm.start,
                m.fps.num,
                m.fps.den,
                start as f64 / m.fps.get(),
                if planar {
                    format!("scale={}:{}:flags=bicubic:out_range=tv,format=yuv420p", key.w, key.h)
                } else {
                    ffmpeg::rgba_filter(&pm, key.w, key.h)
                }
            ),
            "-f",
            "rawvideo",
            "pipe:1",
        ]);
        c.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = c.spawn()?;
        let mut out = child.stdout.take().unwrap();
        let (w, h) = (key.w as usize, key.h as usize);
        let matrix = match pm.matrix.as_str() {
            "bt601" => "bt601",
            "bt2020" => "bt2020",
            _ => "bt709",
        };
        let yuv = (planar && raw).then_some(matrix);
        let bytes = if planar { yuv::size(w, h) } else { w * h * 4 };
        let (tx, rx) = bounded(if TIGHT { 1 } else { 3 });
        std::thread::spawn(move || {
            loop {
                let mut b = BYTES.take(bytes);
                if out.read_exact(&mut b).is_err() {
                    break;
                }
                let px = if planar && !raw {
                    let px = yuv::to_rgba(&b, w, h, matrix);
                    BYTES.give(b);
                    px
                } else {
                    b
                };
                if tx.send(px).is_err() {
                    break;
                }
            }
        });
        Ok(Self { key, child, rx, next: start, start, yuv, ended: false, cache: BTreeMap::new(), used: 0 })
    }

    fn cache_limit(&self) -> i64 {
        let (bytes, least) = if TIGHT { (40_000_000, 2) } else { (256_000_000, 4) };
        (bytes / (self.key.w as i64 * self.key.h as i64 * 4)).clamp(least, 48)
    }

    /// Advance the stream through `idx`; past the end the last frame repeats.
    fn read_to(&mut self, idx: i64, alpha: bool) -> Option<Arc<Img>> {
        while self.next <= idx && !self.ended {
            match self.rx.recv() {
                Ok(px) => {
                    let img = Img { w: self.key.w as usize, h: self.key.h as usize, px, alpha, yuv: self.yuv };
                    self.cache.insert(self.next, Arc::new(img));
                    self.next += 1;
                    while self.cache.len() as i64 > self.cache_limit() {
                        self.cache.pop_first();
                    }
                }
                Err(_) => self.ended = true,
            }
        }
        self.cache.range(..=idx).next_back().map(|(_, f)| f.clone())
    }
}

#[derive(Default)]
pub struct Pool {
    pub scrub: ScrubTable,
    /// Never wait for a decoder to start; note the shortfall in `quality`.
    pub draft: bool,
    pub quality: Draft,
    /// Hand out YUV pictures as they are, to be converted on the graphics card.
    pub raw: bool,
    sources: Vec<Source>,
    images: HashMap<PathBuf, (u64, Arc<Img>)>,
    /// First index past the end, learned when a stream finishes.
    ends: HashMap<PathBuf, i64>,
    tick: u64,
    pub use_proxies: bool,
}

const MAX_SOURCES: usize = if TIGHT { 6 } else { 12 };
const MAX_IMAGES: usize = if TIGHT { 3 } else { 24 };

impl Pool {
    /// Call once per rendered frame; streams used in the current tick aren't recycled.
    pub fn begin(&mut self) {
        self.tick += 1;
        self.quality = Draft::Exact;
    }

    /// Forget everything, e.g. when files changed on disk.
    pub fn clear(&mut self) {
        self.sources.clear();
        self.images.clear();
        self.ends.clear();
    }

    fn key(&self, m: &Media, w: u32, h: u32) -> Key {
        let path = m.proxy.as_ref().filter(|_| self.use_proxies).unwrap_or(&m.path).clone();
        Key { path, w: w.max(2), h: h.max(2) }
    }

    pub fn frame(&mut self, m: &Media, secs: f64, w: u32, h: u32) -> Option<Arc<Img>> {
        let key = self.key(m, w, h);
        let mut idx = index(m, secs).max(0);
        if let Some(end) = self.ends.get(&key.path) {
            idx = idx.min(end - 1);
        }
        let tick = self.tick;
        let same = |s: &&mut Source| s.key == key;
        if let Some(s) = self.sources.iter_mut().filter(same).find(|s| s.cache.contains_key(&idx)) {
            s.used = tick;
            return s.cache.get(&idx).cloned();
        }
        // Decoding forward this far is cheaper than starting a new process.
        let reach = (m.fps.get() * 1.0) as i64 + 1;
        let ahead = |s: &Source| s.next <= idx && idx - s.next <= reach && !s.ended;
        let best = (0..self.sources.len())
            .filter(|i| self.sources[*i].key == key && ahead(&self.sources[*i]))
            .min_by_key(|i| idx - self.sources[*i].next);
        let i = match best {
            Some(i) => i,
            None if self.draft => {
                let s = self.scrub.lock().get(&m.path).cloned();
                let f = s.and_then(|s| s.frames.get(((secs / s.secs_per) as usize).min(s.frames.len().max(1) - 1)).cloned());
                let q = if f.is_some() { Draft::Rough } else { Draft::Useless };
                if q > self.quality {
                    self.quality = q;
                }
                return f;
            }
            None => {
                // Going backwards: decode a run up to the frame so that the next
                // steps back come from the cache.
                let back = self.sources.iter().position(|s| {
                    s.key == key && s.used != tick && idx < s.start.max(s.next - s.cache.len() as i64) && s.start - idx <= 3
                });
                let mut start = idx;
                if let Some(b) = back {
                    start = (idx - self.sources[b].cache_limit() + 1).max(0);
                    self.sources.remove(b);
                }
                self.spawn(m, key.clone(), start)?
            }
        };
        self.sources[i].used = tick;
        let mut out = self.sources[i].read_to(idx, m.alpha);
        if self.sources[i].ended {
            if out.is_none() && idx > 0 {
                // Started past the last frame; the container overstated its length.
                self.sources.remove(i);
                let mut from = idx;
                for step in [m.fps.get() as i64 + 1, 10 * m.fps.get() as i64, i64::MAX / 2] {
                    from = (from - step).max(0);
                    let i = self.spawn(m, key.clone(), from)?;
                    self.sources[i].used = tick;
                    out = self.sources[i].read_to(idx, m.alpha);
                    if out.is_some() || from == 0 {
                        self.note_end(i, idx);
                        break;
                    }
                    self.sources.remove(i);
                }
            } else {
                self.note_end(i, idx);
            }
        }
        out
    }

    fn note_end(&mut self, i: usize, idx: i64) {
        let s = &self.sources[i];
        if s.next <= idx && !s.cache.is_empty() {
            self.ends.insert(s.key.path.clone(), s.next);
        }
    }

    fn spawn(&mut self, m: &Media, key: Key, start: i64) -> Option<usize> {
        while self.sources.len() >= MAX_SOURCES {
            let (i, s) = self.sources.iter().enumerate().min_by_key(|(_, s)| s.used)?;
            if s.used == self.tick {
                break;
            }
            self.sources.remove(i);
        }
        self.sources.push(Source::open(m, key, start, self.raw).ok()?);
        Some(self.sources.len() - 1)
    }

    /// Start decoding ahead of a clip that is about to play.
    pub fn prewarm(&mut self, m: &Media, secs: f64, w: u32, h: u32) {
        let key = self.key(m, w, h);
        let idx = index(m, secs).max(0);
        let ready = |s: &Source| {
            s.key == key && (s.cache.contains_key(&idx) || (s.next <= idx && idx - s.next < 2 * m.fps.get() as i64))
        };
        if let Some(s) = self.sources.iter_mut().find(|s| ready(s)) {
            s.used = self.tick;
        } else if let Some(i) = self.spawn(m, key, idx) {
            self.sources[i].used = self.tick;
        }
    }

    pub fn image(&mut self, m: &Media) -> Option<Arc<Img>> {
        let tick = self.tick;
        if let Some((t, i)) = self.images.get_mut(&m.path) {
            *t = tick;
            return Some(i.clone());
        }
        if self.draft {
            self.quality = Draft::Useless;
            return None;
        }
        let k = (4096.0 / m.width.max(m.height) as f64).min(1.0);
        let (w, h) = (((m.width as f64 * k) as u32).max(1), ((m.height as f64 * k) as u32).max(1));
        let mut c = ffmpeg::ffmpeg();
        c.arg("-i").arg(&m.path).args(["-map", &format!("0:{}", m.vstream), "-frames:v", "1", "-vf"]);
        c.args([&ffmpeg::rgba_filter(m, w, h), "-f", "rawvideo", "pipe:1"]);
        let px = ffmpeg::run(c).ok().filter(|p| p.len() == (w * h * 4) as usize)?;
        while self.images.len() >= MAX_IMAGES {
            let old = self.images.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| k.clone())?;
            self.images.remove(&old);
        }
        let img = Arc::new(Img { w: w as usize, h: h as usize, px, alpha: m.alpha, yuv: None });
        self.images.insert(m.path.clone(), (tick, img.clone()));
        Some(img)
    }
}
