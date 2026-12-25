//! Sound files on disk and playback through the system's sound card.

use super::*;
use crate::ffmpeg::{self, app_dir};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Instant;

/// Stretch factor in thousandths, so it can be a map key.
type StoreKey = (PathBuf, u32);

/// Shared table of conformed audio. Missing entries are produced on demand.
#[derive(Default)]
pub struct Store {
    map: Mutex<HashMap<StoreKey, Conform>>,
    done: Condvar,
    slots: Mutex<usize>,
    slot_free: Condvar,
}

impl Store {
    pub fn global() -> &'static Arc<Store> {
        static S: std::sync::LazyLock<Arc<Store>> = std::sync::LazyLock::new(Default::default);
        &S
    }

    /// Current state; starts the work when nobody has asked before.
    pub fn get(self: &Arc<Self>, path: &Path, stretch: f64) -> Conform {
        let key = (path.to_path_buf(), (stretch * 1000.0).round() as u32);
        let mut m = self.map.lock();
        if let Some(c) = m.get(&key) {
            return c.clone();
        }
        m.insert(key.clone(), Conform::Pending);
        drop(m);
        let me = self.clone();
        std::thread::spawn(move || {
            {
                let mut n = me.slots.lock();
                while *n >= 3 {
                    me.slot_free.wait(&mut n);
                }
                *n += 1;
            }
            let r = conform(&key.0, key.1).and_then(|p| open(&p));
            *me.slots.lock() -= 1;
            me.slot_free.notify_one();
            me.map.lock().insert(key, r.map_or(Conform::Failed, |c| Conform::Ready(Arc::new(c))));
            me.done.notify_all();
        });
        Conform::Pending
    }

    pub fn wait(self: &Arc<Self>, path: &Path, stretch: f64) -> Option<Arc<Conformed>> {
        loop {
            match self.get(path, stretch) {
                Conform::Ready(c) => return Some(c),
                Conform::Failed => return None,
                Conform::Pending => {
                    let mut m = self.map.lock();
                    let key = (path.to_path_buf(), (stretch * 1000.0).round() as u32);
                    if matches!(m.get(&key), Some(Conform::Pending)) {
                        self.done.wait(&mut m);
                    }
                }
            }
        }
    }

    pub fn pending(&self) -> usize {
        self.map.lock().values().filter(|c| matches!(c, Conform::Pending)).count()
    }

    /// Allow failed files to be tried again.
    pub fn retry_failed(&self) {
        self.map.lock().retain(|_, c| !matches!(c, Conform::Failed));
    }
}

fn conform(path: &Path, stretch: u32) -> anyhow::Result<PathBuf> {
    let meta = std::fs::metadata(path)?;
    let mut h = std::hash::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), stretch).hash(&mut h);
    let out = app_dir("cache").join(format!("{:016x}.pcm", h.finish()));
    if out.exists() {
        return Ok(out);
    }
    let tmp = out.with_extension(format!("{}.tmp", std::process::id()));
    // `first_pts=0` keeps sound that starts late in sync with the picture.
    let mut af = format!("aresample={RATE}:async=1:first_pts=0");
    if ffmpeg::audio_channels(path) == Some(1) {
        // The default mono to stereo mix is 3 dB quieter than the original.
        af += ",pan=stereo|c0=c0|c1=c0";
    }
    if stretch != 1000 {
        let mut r = stretch as f64 / 1000.0;
        while r > 2.0 {
            af += ",atempo=2.0";
            r /= 2.0;
        }
        while r < 0.5 {
            af += ",atempo=0.5";
            r /= 0.5;
        }
        af += &format!(",atempo={r:.6}");
    }
    let mut c = ffmpeg::ffmpeg();
    c.arg("-y").arg("-i").arg(path);
    c.args(["-map", "0:a:0", "-af", &af, "-ac", "2", "-ar", "48000", "-f", "s16le"]).arg(&tmp);
    if let Err(e) = ffmpeg::run(c) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

fn open(p: &Path) -> anyhow::Result<Conformed> {
    let f = std::fs::File::open(p)?;
    if f.metadata()?.len() < 4 {
        return Ok(Conformed { map: None, frames: 0, peaks: vec![] });
    }
    #[cfg(target_pointer_width = "32")]
    return Ok(Conformed::new(super::paged::Paged::open(f)?));
    // SAFETY: cache files are written under a temporary name, renamed when
    // complete and never modified afterwards.
    #[cfg(not(target_pointer_width = "32"))]
    Ok(Conformed::new(unsafe { memmap2::Mmap::map(&f)? }))
}

// ------------------------------------------------------------------ playback

struct Transport {
    playing: bool,
    /// Timeline second at which the queue was last (re)started.
    base: f64,
    rate: f64,
    /// Next second to be mixed.
    mix_pos: f64,
    /// Changes on every seek so late mixes are discarded.
    epoch: u64,
    queue: VecDeque<f32>,
    /// Sample frames handed to the device since `base`.
    played: u64,
    last: Option<(Instant, u64)>,
    started: Instant,
    project: Arc<Project>,
}

pub struct Player {
    t: Arc<Mutex<Transport>>,
    wake: Arc<Condvar>,
    quit: Arc<AtomicBool>,
    meter: Arc<[AtomicU32; 2]>,
    device_rate: u32,
    has_device: bool,
    _stream: Option<cpal::Stream>,
}

impl Player {
    pub fn new() -> Self {
        let t = Arc::new(Mutex::new(Transport {
            playing: false,
            base: 0.0,
            rate: 1.0,
            mix_pos: 0.0,
            epoch: 0,
            queue: VecDeque::new(),
            played: 0,
            last: None,
            started: Instant::now(),
            project: Arc::new(Project::default()),
        }));
        let wake = Arc::new(Condvar::new());
        let quit = Arc::new(AtomicBool::new(false));
        let meter = Arc::new([AtomicU32::new(0), AtomicU32::new(0)]);
        let stream = open_device(t.clone(), wake.clone(), meter.clone());
        let (rate, stream) = match stream {
            Ok((r, s)) => (r, Some(s)),
            Err(e) => {
                eprintln!("No audio output: {e}");
                (RATE, None)
            }
        };
        let s = Self { t, wake, quit, meter, device_rate: rate, has_device: stream.is_some(), _stream: stream };
        if s.has_device {
            let (t, wake, quit) = (s.t.clone(), s.wake.clone(), s.quit.clone());
            std::thread::spawn(move || mix_loop(t, wake, quit, rate));
        }
        s
    }

    /// Browsers need regular attention here; threads do the work on the desktop.
    pub fn pump(&mut self) {}

    pub fn has_device(&self) -> bool {
        self.has_device
    }

    pub fn set_project(&mut self, p: Arc<Project>) {
        self.t.lock().project = p;
    }

    pub fn play(&mut self, from: f64, rate: f64) {
        let mut t = self.t.lock();
        (t.playing, t.base, t.rate, t.mix_pos, t.played) = (true, from, rate, from, 0);
        t.epoch += 1;
        t.queue.clear();
        t.last = None;
        t.started = Instant::now();
        self.wake.notify_all();
    }

    pub fn stop(&mut self) {
        let mut t = self.t.lock();
        t.playing = false;
        t.epoch += 1;
        t.queue.clear();
        self.meter.iter().for_each(|m| m.store(0, Relaxed));
    }

    /// Timeline position in seconds, following the sound card's clock.
    pub fn position(&self) -> f64 {
        let t = self.t.lock();
        if !self.has_device {
            return t.base + t.started.elapsed().as_secs_f64() * t.rate;
        }
        let Some((when, n)) = t.last else { return t.base };
        // Interpolate between device callbacks for smooth motion.
        let since = (when.elapsed().as_secs_f64() * self.device_rate as f64).min(n as f64);
        t.base + (t.played as f64 - n as f64 + since) / self.device_rate as f64 * t.rate
    }

    /// Current peak levels, left and right.
    pub fn levels(&self) -> [f32; 2] {
        [0, 1].map(|i| f32::from_bits(self.meter[i].load(Relaxed)))
    }
}

impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.quit.store(true, Relaxed);
        self.wake.notify_all();
    }
}

fn mix_loop(t: Arc<Mutex<Transport>>, wake: Arc<Condvar>, quit: Arc<AtomicBool>, rate: u32) {
    let mut mixer = Mixer::default();
    const N: usize = 1024;
    let mut buf = vec![0f32; N * 2];
    while !quit.load(Relaxed) {
        let (project, pos, speed, epoch) = {
            let mut g = t.lock();
            if !g.playing || g.queue.len() / 2 > rate as usize / 10 {
                wake.wait_for(&mut g, std::time::Duration::from_millis(50));
                continue;
            }
            (g.project.clone(), g.mix_pos, g.rate, g.epoch)
        };
        mixer.mix(&project, pos, speed, rate, &mut buf);
        let mut g = t.lock();
        if g.epoch == epoch {
            g.queue.extend(&buf);
            g.mix_pos = pos + N as f64 * speed / rate as f64;
        }
    }
}

fn open_device(
    t: Arc<Mutex<Transport>>,
    wake: Arc<Condvar>,
    meter: Arc<[AtomicU32; 2]>,
) -> anyhow::Result<(u32, cpal::Stream)> {
    let dev = cpal::default_host().default_output_device().ok_or_else(|| anyhow::anyhow!("no output device"))?;
    let cfg = dev.default_output_config()?;
    anyhow::ensure!(cfg.sample_format() == cpal::SampleFormat::F32, "unsupported format {:?}", cfg.sample_format());
    let config: cpal::StreamConfig = cfg.into();
    let (ch, rate) = (config.channels as usize, config.sample_rate);
    let stream = dev.build_output_stream(
        config,
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            out.fill(0.0);
            let mut g = t.lock();
            if !g.playing {
                return;
            }
            let n = (out.len() / ch).min(g.queue.len() / 2);
            let mut peak = [0f32; 2];
            for f in out.chunks_mut(ch).take(n) {
                let s = [g.queue.pop_front().unwrap_or(0.0), g.queue.pop_front().unwrap_or(0.0)];
                (0..2).for_each(|i| peak[i] = peak[i].max(s[i].abs()));
                if ch == 1 {
                    f[0] = (s[0] + s[1]) / 2.0;
                } else {
                    f[..2].copy_from_slice(&s);
                }
            }
            if n > 0 {
                g.played += n as u64;
                g.last = Some((Instant::now(), n as u64));
            }
            drop(g);
            wake.notify_all();
            for i in 0..2 {
                let old = f32::from_bits(meter[i].load(Relaxed)) * 0.9;
                meter[i].store(peak[i].max(old).to_bits(), Relaxed);
            }
        },
        |e| eprintln!("Audio stream: {e}"),
        None,
    )?;
    stream.play()?;
    Ok((rate, stream))
}
