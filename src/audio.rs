//! Sound: conformed audio files, the mixer, and playback with the master clock.
//!
//! Every media file's sound is decoded once to 48 kHz stereo on disk and memory
//! mapped, which makes scrubbing, reversing and waveforms cheap. 32-bit programs
//! lack the address space for that and read the file in pages.

use crate::model::*;
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{Player, Store};
#[cfg(target_arch = "wasm32")]
pub mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{Player, Store};

#[cfg(all(not(target_arch = "wasm32"), not(target_pointer_width = "32")))]
type Bytes = memmap2::Mmap;
#[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "32"))]
type Bytes = paged::Paged;
#[cfg(all(not(target_arch = "wasm32"), any(test, target_pointer_width = "32")))]
mod paged;
#[cfg(target_arch = "wasm32")]
type Bytes = Vec<u8>;

pub const RATE: u32 = 48000;
/// Samples summarised by one waveform peak.
pub const PEAK: usize = 256;

pub struct Conformed {
    map: Option<Bytes>,
    pub frames: usize,
    /// (min, max) over both channels per `PEAK` samples.
    pub peaks: Vec<[i8; 2]>,
}

impl Conformed {
    /// Interleaved 16-bit stereo samples at `RATE`.
    fn new(data: Bytes) -> Self {
        let frames = data.len() / 4;
        #[cfg(any(target_arch = "wasm32", not(target_pointer_width = "32")))]
        let peaks = peaks(&data[..frames * 4]);
        #[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "32"))]
        let peaks = data.peaks();
        Self { map: Some(data), frames, peaks }
    }

    #[inline]
    fn at(&self, i: i64) -> [f32; 2] {
        if i < 0 || i >= self.frames as i64 {
            return [0.0; 2];
        }
        let Some(m) = &self.map else { return [0.0; 2] };
        #[cfg(any(target_arch = "wasm32", not(target_pointer_width = "32")))]
        let b = &m[i as usize * 4..][..4];
        #[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "32"))]
        let b = m.frame(i as usize);
        [i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0, i16::from_le_bytes([b[2], b[3]]) as f32 / 32768.0]
    }

    /// Cubic interpolation at a fractional position.
    fn sample(&self, pos: f64) -> [f32; 2] {
        let i = pos.floor();
        let t = (pos - i) as f32;
        let i = i as i64;
        if t < 1e-4 {
            return self.at(i);
        }
        let (a, b, c, d) = (self.at(i - 1), self.at(i), self.at(i + 1), self.at(i + 2));
        [0, 1].map(|k| {
            let (a, b, c, d) = (a[k], b[k], c[k], d[k]);
            b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
        })
    }

    /// Loudest sample between two positions, 0..=1.
    pub fn peak(&self, from: usize, to: usize) -> f32 {
        let (a, b) = (from / PEAK, to.div_ceil(PEAK).min(self.peaks.len()));
        let m = self.peaks.get(a..b).unwrap_or(&[]).iter().map(|p| (p[1] as i32).max(-(p[0] as i32))).max();
        m.unwrap_or(0) as f32 / 127.0
    }
}

/// Whole peaks, and one for what remains.
fn peaks(data: &[u8]) -> Vec<[i8; 2]> {
    use rayon::prelude::*;
    let one = |c: &[u8]| {
        let (lo, hi) = c.chunks_exact(2).fold((0i16, 0i16), |(lo, hi), b| {
            let v = i16::from_le_bytes([b[0], b[1]]);
            (lo.min(v), hi.max(v))
        });
        [(lo >> 8) as i8, (hi >> 8) as i8]
    };
    data.par_chunks(PEAK * 4).map(one).collect()
}

#[derive(Clone)]
pub enum Conform {
    Pending,
    Ready(Arc<Conformed>),
    Failed,
}

// --------------------------------------------------------------------- mixer

#[derive(Clone, Copy, Default)]
struct Biquad {
    c: [f32; 5],
    z: [[f32; 2]; 2],
}

impl Biquad {
    fn set(&mut self, kind: u8, freq: f32, gain_db: f32, rate: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * (freq / rate).min(0.49);
        let (sn, cs) = w.sin_cos();
        let al = sn / 2.0 * std::f32::consts::SQRT_2;
        let s = 2.0 * a.sqrt() * al;
        let (b0, b1, b2, a0, a1, a2) = match kind {
            0 => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + al, -2.0 * cs, 1.0 - al),
            1 => (
                a * ((a + 1.0) - (a - 1.0) * cs + s),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                a * ((a + 1.0) - (a - 1.0) * cs - s),
                (a + 1.0) + (a - 1.0) * cs + s,
                -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                (a + 1.0) + (a - 1.0) * cs - s,
            ),
            _ => (
                a * ((a + 1.0) + (a - 1.0) * cs + s),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                a * ((a + 1.0) + (a - 1.0) * cs - s),
                (a + 1.0) - (a - 1.0) * cs + s,
                2.0 * ((a - 1.0) - (a + 1.0) * cs),
                (a + 1.0) - (a - 1.0) * cs - s,
            ),
        };
        self.c = [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0];
    }
    #[inline]
    fn run(&mut self, ch: usize, x: f32) -> f32 {
        let (c, z) = (&self.c, &mut self.z[ch]);
        let y = c[0] * x + z[0];
        z[0] = c[1] * x - c[3] * y + z[1];
        z[1] = c[2] * x - c[4] * y;
        y
    }
}

#[derive(Default)]
pub struct Mixer {
    filters: HashMap<Id, (f64, [Biquad; 3])>,
    /// Block until audio is conformed instead of playing silence.
    wait: bool,
}

pub fn db(v: f32) -> f32 {
    if v <= -60.0 { 0.0 } else { 10f32.powf(v / 20.0) }
}

impl Mixer {
    /// A mixer for rendering to files, which never skips sound still being prepared.
    pub fn offline() -> Self {
        Self { wait: true, ..Default::default() }
    }

    /// Fill `out` (interleaved stereo at `out_rate`) starting at timeline second
    /// `pos`, moving `rate` timeline seconds per second.
    pub fn mix(&mut self, p: &Project, pos: f64, rate: f64, out_rate: u32, out: &mut [f32]) {
        out.fill(0.0);
        let fps = p.fps.get();
        let n = out.len() / 2;
        let step = rate / out_rate as f64;
        let (t0, t1) = (pos, pos + n as f64 * step);
        let (lo, hi) = (t0.min(t1) * fps, t0.max(t1) * fps);
        let solo = p.tracks.iter().any(|t| t.kind == TrackKind::Audio && t.solo);
        for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Audio && !t.muted && (!solo || t.solo)) {
            for (i, c) in t.clips.iter().enumerate() {
                // A crossfade into the next clip extends this one past its end.
                let tail = t
                    .clips
                    .get(i + 1)
                    .filter(|x| x.start == c.end() && x.enabled)
                    .and_then(|x| x.trans_in)
                    .map_or(0, |t| t.dur);
                if c.enabled && c.speed > 0.0 && (c.start as f64) < hi && (c.end() + tail) as f64 > lo {
                    let alone = Project::neighbour_before(t, i).is_none();
                    self.clip(p, c, tail, alone, db(t.volume), pos, step, out_rate, out);
                }
            }
        }
        let master = db(p.master_volume);
        for s in out.iter_mut() {
            let x = *s * master;
            // Soft knee above -1 dB so hot mixes saturate rather than clip.
            let a = x.abs();
            *s = if a <= 0.89 { x } else { x.signum() * (0.89 + 0.11 * ((a - 0.89) / 0.11).tanh()) };
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn clip(&mut self, p: &Project, c: &Clip, tail: i64, alone: bool, gain: f32, pos: f64, step: f64, rate: u32, out: &mut [f32]) {
        let Some(m) = c.kind.media().and_then(|m| p.media(m)) else { return };
        let stretch = if c.keep_pitch { c.speed } else { 1.0 };
        let store = Store::global();
        let get = |s: f64| match (self.wait, store.get(&m.path, s)) {
            (true, _) => store.wait(&m.path, s),
            (_, Conform::Ready(a)) => Some(a),
            _ => None,
        };
        // While the stretched version is being made, play it varispeed.
        let (a, stretch) = match get(stretch) {
            Some(a) => (a, stretch),
            None => match (stretch != 1.0).then(|| get(1.0)).flatten() {
                Some(a) => (a, 1.0),
                None => return,
            },
        };
        let fps = p.fps.get();
        let (dur, end) = (c.dur as f64, (c.dur + tail) as f64);
        let sr = rate as f32;
        let eq = c.low_cut > 0.0 || c.bass != 0.0 || c.treble != 0.0;
        let mut fl = [Biquad::default(); 3];
        if eq {
            // Continue the filter state unless playback jumped.
            if let Some((_, f)) = self.filters.get(&c.id).filter(|f| (f.0 - pos).abs() < step.abs() * 2.0) {
                fl = *f;
            }
            fl[0].set(0, c.low_cut.max(5.0), 0.0, sr);
            fl[1].set(1, 200.0, c.bass, sr);
            fl[2].set(2, 4000.0, c.treble, sr);
        }
        let envelope = |l: f64| -> [f32; 2] {
            let mut g = gain * db(c.volume.at(l));
            if c.fade_in > 0 && l < c.fade_in as f64 {
                g *= (l / c.fade_in as f64) as f32;
            }
            if c.fade_out > 0 && l > dur - c.fade_out as f64 {
                g *= ((dur - l) / c.fade_out as f64).max(0.0) as f32;
            }
            let quarter = std::f64::consts::FRAC_PI_2;
            if let Some(t) = c.trans_in.filter(|t| l < t.dur as f64) {
                let k = (l / t.dur as f64).max(0.0);
                g *= if alone { k } else { (k * quarter).sin() } as f32;
            }
            if l > dur {
                g *= ((l - dur) / tail.max(1) as f64 * quarter).cos().max(0.0) as f32;
            } else if let Some(t) = c.trans_out.filter(|t| tail == 0 && l > dur - t.dur as f64) {
                g *= ((dur - l) / t.dur as f64).max(0.0) as f32;
            }
            let pan = (c.pan.at(l) / 100.0).clamp(-1.0, 1.0);
            [g * (1.0 - pan).min(1.0), g * (1.0 + pan).min(1.0)]
        };
        let local = |i: usize| (pos + i as f64 * step) * fps - c.start as f64;
        const BLOCK: usize = 32;
        let total = out.len() / 2;
        for b in (0..total).step_by(BLOCK) {
            let n = BLOCK.min(total - b);
            let (l0, l1) = (local(b), local(b + n));
            if l0.max(l1) < 0.0 || l0.min(l1) >= end {
                continue;
            }
            let (g0, g1) = (envelope(l0.clamp(0.0, end)), envelope(l1.clamp(0.0, end)));
            for k in 0..n {
                let l = local(b + k);
                if l < 0.0 || l >= end {
                    continue;
                }
                let src = if c.reverse { dur - l } else { l } / fps * c.speed + c.src_in;
                let mut s = if src < 0.0 { [0.0; 2] } else { a.sample(src / stretch * RATE as f64) };
                if eq {
                    for (ch, v) in s.iter_mut().enumerate() {
                        if c.low_cut > 0.0 {
                            *v = fl[0].run(ch, *v);
                        }
                        let low = fl[1].run(ch, *v);
                        *v = fl[2].run(ch, low);
                    }
                }
                let f = k as f32 / n as f32;
                for ch in 0..2 {
                    out[(b + k) * 2 + ch] += s[ch] * (g0[ch] + (g1[ch] - g0[ch]) * f);
                }
            }
        }
        if eq {
            self.filters.insert(c.id, (pos + total as f64 * step, fl));
        }
    }
}

/// Volume keyframes that make a clip quieter by `by` dB while something sounds on the other tracks.
/// `None` while a sound is still being prepared; the number says how often it gets quieter.
pub fn duck(p: &Project, id: Id, by: f32) -> Option<(crate::model::Param, usize)> {
    let (own, i) = p.locate(id)?;
    let c = &p.tracks[own].clips[i];
    let fps = p.fps.get();
    let frames = |s: f64| (s * fps).round().max(1.0) as i64;
    let mut loud = vec![];
    for (n, t) in p.tracks.iter().enumerate() {
        if n == own || t.kind != TrackKind::Audio || t.muted {
            continue;
        }
        for x in t.clips.iter().filter(|x| x.enabled && x.start < c.end() && x.end() > c.start && (x.link == 0 || x.link != c.link)) {
            let mut from = x.start;
            for (a, b) in pauses(p, x)? {
                loud.push((from, a));
                from = b;
            }
            loud.push((from, x.end()));
        }
    }
    loud.retain(|(a, b)| a < b && *a < c.end() && *b > c.start);
    loud.sort();
    // Not up and down again in every short pause.
    let (down, up, near) = (frames(0.3), frames(0.6), frames(1.5));
    let mut spans: Vec<(i64, i64)> = vec![];
    for (a, b) in loud {
        match spans.last_mut() {
            Some(l) if a - l.1 < near => l.1 = l.1.max(b),
            _ => spans.push((a, b)),
        }
    }
    let usual = c.volume.max();
    let low = (usual - by).max(-60.0);
    let mut v = crate::model::Param { value: usual, keys: vec![] };
    for (a, b) in &spans {
        for (f, x) in [(a - down, usual), (*a, low), (*b, low), (b + up, usual)] {
            v.keys.push(crate::model::Key { frame: f - c.start, value: x, ease: crate::model::Ease::InOut });
        }
    }
    // Only what lies in the clip, with the right volume at both ends.
    let (first, last) = (v.at(0.0), v.at(c.dur as f64));
    let before = v.keys.iter().any(|k| k.frame < 0);
    let after = v.keys.iter().any(|k| k.frame > c.dur);
    v.keys.retain(|k| (0..=c.dur).contains(&k.frame));
    if before && v.key_at(0).is_none() {
        v.set_key(0, first);
    }
    if after && v.key_at(c.dur).is_none() {
        v.set_key(c.dur, last);
    }
    Some((v, spans.len()))
}

/// Pauses of at least half a second in a sound clip, as frames of the timeline. A little of each
/// pause stays, so that words are not cut off. `None` while the sound is still being prepared.
pub fn pauses(p: &Project, c: &Clip) -> Option<Vec<(i64, i64)>> {
    let m = p.media(c.kind.media()?)?;
    let Conform::Ready(a) = Store::global().get(&m.path, 1.0) else { return None };
    let fps = p.fps.get();
    let level: Vec<f32> = (0..c.dur)
        .map(|f| {
            let (x, y) = (c.src_time(f as f64, fps), c.src_time(f as f64 + 1.0, fps));
            let at = |t: f64| (t.max(0.0) * RATE as f64) as usize;
            a.peak(at(x.min(y)), at(x.max(y)))
        })
        .collect();
    // Room noise is far below the loudest sound; the peaks themselves have steps of 1/127.
    let quiet = (level.iter().copied().fold(0.0, f32::max) * 0.04).max(1.5 / 127.0);
    let keep = (0.1 * fps).round() as i64;
    let least = (0.5 * fps).round() as i64;
    let mut out = vec![];
    let mut from = 0;
    for (i, l) in level.iter().chain([&1.0]).enumerate() {
        let i = i as i64;
        if *l > quiet {
            if i - from >= least {
                let a = if from == 0 { 0 } else { from + keep };
                let b = if i == c.dur { i } else { i - keep };
                out.push((c.start + a, c.start + b));
            }
            from = i + 1;
        }
    }
    Some(out)
}

/// Peak level of the footage a clip uses, in dB.
pub fn clip_peak_db(p: &Project, c: &Clip) -> Option<f32> {
    let m = p.media(c.kind.media()?)?;
    let Conform::Ready(a) = Store::global().get(&m.path, 1.0) else { return None };
    let from = (c.src_in * RATE as f64) as usize;
    let to = from + (c.dur as f64 / p.fps.get() * c.speed * RATE as f64) as usize;
    let k = a.peak(from, to);
    (k > 0.001).then(|| 20.0 * k.log10())
}
