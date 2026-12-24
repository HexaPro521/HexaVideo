//! Video effects. Each works in place on a float buffer with straight alpha.

use crate::mem::PIXELS;
use crate::model::Param;
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

pub type Px = [f32; 4];

pub struct Buf {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Px>,
}

impl Buf {
    /// Contents are unspecified.
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: PIXELS.take(w * h) }
    }
    pub fn copy(&self) -> Self {
        let mut b = Self::new(self.w, self.h);
        b.px.par_chunks_mut(65536).zip(self.px.par_chunks(65536)).for_each(|(d, s)| d.copy_from_slice(s));
        b
    }
}

impl Drop for Buf {
    fn drop(&mut self) {
        PIXELS.give(std::mem::take(&mut self.px));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EffectKind {
    Color,
    Balance,
    Lut,
    BlackWhite,
    Sepia,
    Invert,
    Posterize,
    ChromaKey,
    LumaKey,
    Mask,
    Vignette,
    Grain,
    Blur,
    Sharpen,
    Glow,
    Pixelate,
    RgbSplit,
    Mirror,
}

pub struct Spec {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

const fn s(name: &'static str, min: f32, max: f32, default: f32) -> Spec {
    Spec { name, min, max, default }
}

impl EffectKind {
    pub const ALL: [EffectKind; 18] = {
        use EffectKind::*;
        [
            Color, Balance, Lut, BlackWhite, Sepia, Invert, Posterize, ChromaKey, LumaKey, Mask, Vignette, Grain,
            Blur, Sharpen, Glow, Pixelate, RgbSplit, Mirror,
        ]
    };

    pub fn label(self) -> &'static str {
        use EffectKind::*;
        match self {
            Color => "Color correction",
            Balance => "Color balance",
            Lut => "LUT (.cube)",
            BlackWhite => "Black & white",
            Sepia => "Sepia",
            Invert => "Invert",
            Posterize => "Posterize",
            ChromaKey => "Chroma key",
            LumaKey => "Luma key",
            Mask => "Mask",
            Vignette => "Vignette",
            Grain => "Film grain",
            Blur => "Gaussian blur",
            Sharpen => "Sharpen",
            Glow => "Glow",
            Pixelate => "Pixelate",
            RgbSplit => "RGB split",
            Mirror => "Mirror",
        }
    }

    pub fn specs(self) -> &'static [Spec] {
        use EffectKind::*;
        match self {
            Color => const {
                &[
                    s("Exposure", -4.0, 4.0, 0.0),
                    s("Contrast", -100.0, 100.0, 0.0),
                    s("Highlights", -100.0, 100.0, 0.0),
                    s("Shadows", -100.0, 100.0, 0.0),
                    s("Temperature", -100.0, 100.0, 0.0),
                    s("Tint", -100.0, 100.0, 0.0),
                    s("Saturation", -100.0, 100.0, 0.0),
                    s("Vibrance", -100.0, 100.0, 0.0),
                    s("Hue", -180.0, 180.0, 0.0),
                    s("Gamma", 0.2, 4.0, 1.0),
                ]
            },
            Balance => const {
                &[
                    s("Shadows red", -100.0, 100.0, 0.0),
                    s("Shadows green", -100.0, 100.0, 0.0),
                    s("Shadows blue", -100.0, 100.0, 0.0),
                    s("Midtones red", -100.0, 100.0, 0.0),
                    s("Midtones green", -100.0, 100.0, 0.0),
                    s("Midtones blue", -100.0, 100.0, 0.0),
                    s("Highlights red", -100.0, 100.0, 0.0),
                    s("Highlights green", -100.0, 100.0, 0.0),
                    s("Highlights blue", -100.0, 100.0, 0.0),
                ]
            },
            Lut | BlackWhite | Sepia | Invert => const { &[s("Amount", 0.0, 100.0, 100.0)] },
            Posterize => const { &[s("Levels", 2.0, 32.0, 6.0)] },
            ChromaKey => const {
                &[
                    s("Tolerance", 0.0, 100.0, 30.0),
                    s("Softness", 0.0, 100.0, 15.0),
                    s("Spill removal", 0.0, 100.0, 70.0),
                ]
            },
            LumaKey => const {
                &[s("Threshold", 0.0, 100.0, 20.0), s("Softness", 0.0, 100.0, 10.0), s("Key out bright", 0.0, 1.0, 0.0)]
            },
            Mask => const {
                &[
                    s("Center X", -100.0, 100.0, 0.0),
                    s("Center Y", -100.0, 100.0, 0.0),
                    s("Width", 0.0, 200.0, 60.0),
                    s("Height", 0.0, 200.0, 60.0),
                    s("Roundness", 0.0, 100.0, 100.0),
                    s("Feather", 0.0, 100.0, 10.0),
                    s("Invert", 0.0, 1.0, 0.0),
                ]
            },
            Vignette => const {
                &[s("Amount", -100.0, 100.0, 50.0), s("Size", 0.0, 100.0, 50.0), s("Softness", 1.0, 100.0, 50.0)]
            },
            Grain => const { &[s("Amount", 0.0, 100.0, 20.0)] },
            Blur => const { &[s("Radius", 0.0, 300.0, 20.0)] },
            Sharpen => const { &[s("Amount", 0.0, 300.0, 60.0), s("Radius", 0.5, 20.0, 2.0)] },
            Glow => const {
                &[s("Amount", 0.0, 200.0, 60.0), s("Radius", 1.0, 200.0, 30.0), s("Threshold", 0.0, 100.0, 60.0)]
            },
            Pixelate => const { &[s("Block size", 1.0, 300.0, 24.0)] },
            RgbSplit => const { &[s("Offset X", -200.0, 200.0, 8.0), s("Offset Y", -200.0, 200.0, 0.0)] },
            Mirror => const { &[s("Vertical", 0.0, 1.0, 0.0)] },
        }
    }

    pub fn uses_color(self) -> bool {
        self == EffectKind::ChromaKey
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub kind: EffectKind,
    pub enabled: bool,
    pub params: Vec<Param>,
    #[serde(default)]
    pub color: [u8; 3],
    #[serde(default)]
    pub file: Option<PathBuf>,
}

impl Effect {
    pub fn new(kind: EffectKind) -> Self {
        let params = kind.specs().iter().map(|s| s.default.into()).collect();
        Self { kind, enabled: true, params, color: [0, 200, 40], file: None }
    }

    /// Bring a loaded effect in line with the current parameter list.
    pub fn normalize(&mut self) {
        let specs = self.kind.specs();
        self.params.truncate(specs.len());
        for s in &specs[self.params.len()..] {
            self.params.push(s.default.into());
        }
    }
}

fn luma(p: &Px) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn each(b: &mut Buf, f: impl Fn(&mut Px) + Sync) {
    b.px.par_chunks_mut(b.w.max(1)).for_each(|row| row.iter_mut().for_each(&f));
}

/// Like `each`, with the pixel's coordinates.
fn each_xy(b: &mut Buf, f: impl Fn(usize, usize, &mut Px) + Sync) {
    b.px.par_chunks_mut(b.w.max(1))
        .enumerate()
        .for_each(|(y, row)| row.iter_mut().enumerate().for_each(|(x, p)| f(x, y, p)));
}

/// `frame` is the clip-relative frame; `unit` is buffer pixels per project pixel.
pub fn apply(b: &mut Buf, e: &Effect, frame: f64, unit: f32) {
    if !e.enabled || b.px.is_empty() {
        return;
    }
    let v: Vec<f32> = e.params.iter().map(|p| p.at(frame)).collect();
    let pct = |i: usize| v[i] / 100.0;
    match e.kind {
        EffectKind::Color => color(b, &v),
        EffectKind::Balance => {
            let v: Vec<f32> = v.iter().map(|x| x / 100.0 * 0.4).collect();
            each(b, |p| {
                let l = luma(p).clamp(0.0, 1.0);
                let sh = (1.0 - l) * (1.0 - l);
                let hi = l * l;
                let mid = 1.0 - sh - hi;
                for c in 0..3 {
                    p[c] = (p[c] + v[c] * sh + v[3 + c] * mid + v[6 + c] * hi).clamp(0.0, 1.0);
                }
            });
        }
        EffectKind::Lut => {
            if let Some(l) = e.file.as_deref().and_then(lut) {
                let a = pct(0);
                each(b, |p| {
                    let o = l.sample([p[0], p[1], p[2]]);
                    (0..3).for_each(|c| p[c] = mix(p[c], o[c], a));
                });
            }
        }
        EffectKind::BlackWhite => {
            let a = pct(0);
            each(b, |p| {
                let l = luma(p);
                (0..3).for_each(|c| p[c] = mix(p[c], l, a));
            });
        }
        EffectKind::Sepia => {
            let a = pct(0);
            each(b, |p| {
                let l = luma(p);
                let t = [l * 1.08 + 0.04, l * 0.93, l * 0.72];
                (0..3).for_each(|c| p[c] = mix(p[c], t[c].min(1.0), a));
            });
        }
        EffectKind::Invert => {
            let a = pct(0);
            each(b, |p| (0..3).for_each(|c| p[c] = mix(p[c], 1.0 - p[c], a)));
        }
        EffectKind::Posterize => {
            let n = v[0].round().max(2.0) - 1.0;
            each(b, |p| (0..3).for_each(|c| p[c] = (p[c] * n).round() / n));
        }
        EffectKind::ChromaKey => chroma(b, e.color, pct(0), pct(1), pct(2)),
        EffectKind::LumaKey => {
            let (t, soft, bright) = (pct(0), pct(1), v[2] >= 0.5);
            each(b, |p| {
                let l = if bright { 1.0 - luma(p) } else { luma(p) };
                p[3] *= smooth(t - 0.001, t + soft, l);
            });
        }
        EffectKind::Mask => {
            let (w, h) = (b.w as f32, b.h as f32);
            let (cx, cy) = (w * (0.5 + pct(0) / 2.0), h * (0.5 + pct(1) / 2.0));
            let (rx, ry) = (w * pct(2) / 2.0, h * pct(3) / 2.0);
            let feather = (pct(5) * w.min(h) * 0.5).max(1.0);
            let corner = rx.min(ry) * pct(4);
            // A fully rounded mask is an ellipse rather than a pill.
            let ellipse = pct(4) >= 0.995;
            let inv = v[6] >= 0.5;
            each_xy(b, |x, y, p| {
                let (dx, dy) = ((x as f32 + 0.5 - cx).abs(), (y as f32 + 0.5 - cy).abs());
                let d = if ellipse {
                    let k = ((dx / rx.max(1e-3)).powi(2) + (dy / ry.max(1e-3)).powi(2)).sqrt();
                    (k - 1.0) * rx.min(ry)
                } else {
                    let (qx, qy) = (dx - rx + corner, dy - ry + corner);
                    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner
                };
                let a = 1.0 - smooth(-feather, 0.0, d);
                p[3] *= if inv { 1.0 - a } else { a };
            });
        }
        EffectKind::Vignette => {
            let (w, h) = (b.w as f32, b.h as f32);
            let (a, size, soft) = (pct(0), 0.3 + pct(1) * 0.9, pct(2));
            each_xy(b, |x, y, p| {
                let (dx, dy) = ((x as f32 + 0.5) / w * 2.0 - 1.0, (y as f32 + 0.5) / h * 2.0 - 1.0);
                let k = smooth(size, size + soft, (dx * dx + dy * dy).sqrt()) * a;
                for c in &mut p[..3] {
                    *c = if k >= 0.0 { *c * (1.0 - k) } else { mix(*c, 1.0, -k) };
                }
            });
        }
        EffectKind::Grain => {
            let a = pct(0) * 0.35;
            let seed = frame.max(0.0) as u32;
            let cell = unit.max(0.25);
            each_xy(b, |x, y, p| {
                let mut n = (((x as f32 / cell) as u32).wrapping_mul(0x9E37_79B1))
                    ^ (((y as f32 / cell) as u32).wrapping_mul(0x85EB_CA77))
                    ^ seed.wrapping_mul(0xC2B2_AE3D);
                n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
                n = (n ^ (n >> 12)).wrapping_mul(0x297A_2D39);
                n ^= n >> 15;
                let g = (n as f32 / u32::MAX as f32 - 0.5) * a;
                (0..3).for_each(|c| p[c] = (p[c] + g).clamp(0.0, 1.0));
            });
        }
        EffectKind::Blur => blur(b, v[0] * unit),
        EffectKind::Sharpen => {
            let mut soft = b.copy();
            blur(&mut soft, (v[1] * unit).max(0.4));
            let a = pct(0);
            b.px.par_iter_mut().zip(&soft.px).with_min_len(4096).for_each(|(p, s)| {
                (0..3).for_each(|c| p[c] = (p[c] + (p[c] - s[c]) * a).clamp(0.0, 1.0));
            });
        }
        EffectKind::Glow => {
            let t = pct(2);
            let mut g = b.copy();
            each(&mut g, |p| {
                let k = smooth(t - 0.1, t + 0.1, luma(p));
                (0..3).for_each(|c| p[c] *= k);
            });
            blur(&mut g, v[1] * unit);
            let a = pct(0);
            b.px.par_iter_mut().zip(&g.px).with_min_len(4096).for_each(|(p, s)| {
                (0..3).for_each(|c| p[c] = 1.0 - (1.0 - p[c]) * (1.0 - (s[c] * a).min(1.0)));
            });
        }
        EffectKind::Pixelate => {
            let n = (v[0] * unit).round().max(1.0) as usize;
            if n > 1 {
                let copy = b.copy();
                let (w, src) = (b.w, &copy.px);
                let h = b.h;
                b.px.par_chunks_mut(w * n).enumerate().for_each(|(by, band)| {
                    for bx in (0..w).step_by(n) {
                        let (mut sum, mut cnt) = ([0f32; 4], 0f32);
                        for y in by * n..((by + 1) * n).min(h) {
                            for p in &src[y * w + bx..y * w + (bx + n).min(w)] {
                                (0..3).for_each(|c| sum[c] += p[c] * p[3]);
                                sum[3] += p[3];
                                cnt += 1.0;
                            }
                        }
                        let a = sum[3].max(1e-6);
                        let avg = [sum[0] / a, sum[1] / a, sum[2] / a, sum[3] / cnt];
                        band.chunks_mut(w).for_each(|r| r[bx..(bx + n).min(w)].fill(avg));
                    }
                });
            }
        }
        EffectKind::RgbSplit => {
            let (dx, dy) = ((v[0] * unit).round() as i64, (v[1] * unit).round() as i64);
            let copy = b.copy();
            let (w, h, src) = (b.w as i64, b.h as i64, &copy.px);
            let at = |x: i64, y: i64| src[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
            each_xy(b, |x, y, p| {
                let (x, y) = (x as i64, y as i64);
                p[0] = at(x + dx, y + dy)[0];
                p[2] = at(x - dx, y - dy)[2];
            });
        }
        EffectKind::Mirror => {
            let w = b.w;
            if v[0] >= 0.5 {
                let half = b.h / 2;
                let (top, bottom) = b.px.split_at_mut((b.h - half) * w);
                bottom.chunks_mut(w).enumerate().for_each(|(i, r)| r.copy_from_slice(&top[(half - 1 - i) * w..][..w]));
            } else {
                b.px.par_chunks_mut(w).for_each(|r| (0..w / 2).for_each(|x| r[w - 1 - x] = r[x]));
            }
        }
    }
}

/// Color correction with its parameters worked out.
pub(crate) struct ColorSetup {
    pub gain: [f32; 3],
    pub hi: f32,
    pub sh: f32,
    pub contrast: f32,
    pub inv_gamma: f32,
    pub sat: f32,
    pub vib: f32,
    pub hue: bool,
    pub m: [[f32; 3]; 3],
}

impl ColorSetup {
    pub fn new(v: &[f32]) -> Self {
        let gain = 2f32.powf(v[0] / 2.2);
        let contrast = if v[1] >= 0.0 { 1.0 + v[1] / 100.0 * 1.5 } else { 1.0 + v[1] / 100.0 };
        let (hi, sh) = (v[2] / 100.0 * 0.5, v[3] / 100.0 * 0.5);
        let (temp, tint) = (v[4] / 100.0 * 0.2, v[5] / 100.0 * 0.15);
        let wb = [1.0 + temp + tint * 0.5, 1.0 - tint, 1.0 - temp + tint * 0.5];
        let (sat, vib) = (1.0 + v[6] / 100.0, v[7] / 100.0);
        let inv_gamma = 1.0 / v[9].max(0.01);
        let (sn, cs) = v[8].to_radians().sin_cos();
        // Hue rotation about the grey axis, preserving luma.
        let m = [
            [0.213 + cs * 0.787 - sn * 0.213, 0.715 - cs * 0.715 - sn * 0.715, 0.072 - cs * 0.072 + sn * 0.928],
            [0.213 - cs * 0.213 + sn * 0.143, 0.715 + cs * 0.285 + sn * 0.140, 0.072 - cs * 0.072 - sn * 0.283],
            [0.213 - cs * 0.213 - sn * 0.787, 0.715 - cs * 0.715 + sn * 0.715, 0.072 + cs * 0.928 + sn * 0.072],
        ];
        let hue = v[8] != 0.0;
        Self { gain: wb.map(|w| gain * w), hi, sh, contrast, inv_gamma, sat, vib, hue, m }
    }
}

fn color(b: &mut Buf, v: &[f32]) {
    let ColorSetup { gain, hi, sh, contrast, inv_gamma, sat, vib, hue, m } = ColorSetup::new(v);
    each(b, |p| {
        let mut c = [p[0] * gain[0], p[1] * gain[1], p[2] * gain[2]];
        if hi != 0.0 || sh != 0.0 {
            let l = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).clamp(0.0, 1.0);
            let k = 1.0 + hi * smooth(0.4, 1.0, l) + sh * (1.0 - smooth(0.0, 0.6, l));
            c.iter_mut().for_each(|x| *x *= k);
        }
        if contrast != 1.0 {
            c.iter_mut().for_each(|x| *x = (*x - 0.5) * contrast + 0.5);
        }
        if inv_gamma != 1.0 {
            c.iter_mut().for_each(|x| *x = x.max(0.0).powf(inv_gamma));
        }
        if hue {
            c = [0, 1, 2].map(|i| m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2]);
        }
        let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let mut k = sat;
        if vib != 0.0 {
            // Vibrance mostly affects colours that are not saturated yet.
            let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
            k *= 1.0 + vib * (1.0 - (mx - mn).clamp(0.0, 1.0));
        }
        (0..3).for_each(|i| p[i] = (l + (c[i] - l) * k).clamp(0.0, 1.0));
    });
}

fn cbcr(r: f32, g: f32, b: f32) -> [f32; 2] {
    [-0.1146 * r - 0.3854 * g + 0.5 * b, 0.5 * r - 0.4542 * g - 0.0458 * b]
}

/// Chroma of a key colour, and the direction it lies in.
pub(crate) fn key_color(key: [u8; 3]) -> ([f32; 2], [f32; 2]) {
    let k = cbcr(key[0] as f32 / 255.0, key[1] as f32 / 255.0, key[2] as f32 / 255.0);
    let len = k[0].hypot(k[1]).max(1e-4);
    (k, [k[0] / len, k[1] / len])
}

fn chroma(b: &mut Buf, key: [u8; 3], tol: f32, soft: f32, spill: f32) {
    let (k, dir) = key_color(key);
    let (t, s) = (tol * 0.6, soft * 0.5 + 0.005);
    each(b, |p| {
        let c = cbcr(p[0], p[1], p[2]);
        let d = (c[0] - k[0]).hypot(c[1] - k[1]);
        p[3] *= smooth(t, t + s, d);
        // Pull remaining colour that points towards the key back to neutral.
        let along = (c[0] * dir[0] + c[1] * dir[1]).max(0.0) * spill;
        if along > 0.0 {
            let (cb, cr) = (dir[0] * along, dir[1] * along);
            p[0] = (p[0] - 1.5748 * cr).clamp(0.0, 1.0);
            p[1] = (p[1] + 0.1873 * cb + 0.4681 * cr).clamp(0.0, 1.0);
            p[2] = (p[2] - 1.8556 * cb).clamp(0.0, 1.0);
        }
    });
}

/// Radius of each of the three box passes that make up a blur, if it shows.
pub(crate) fn box_radius(r: f32) -> Option<f32> {
    let sigma = (r / 2.0).max(0.2);
    (r >= 0.3).then(|| ((12.0 * sigma * sigma / 3.0 + 1.0).sqrt() - 1.0) / 2.0)
}

/// Gaussian blur approximated by three box passes; `r` is about two sigma.
pub fn blur(b: &mut Buf, r: f32) {
    let Some(radius) = box_radius(r) else { return };
    each(b, |p| (0..3).for_each(|c| p[c] *= p[3]));
    let mut tmp = Buf::new(b.h, b.w);
    // Blur rows and transpose, twice, which brings the image back upright.
    box3_transpose(&b.px, &mut tmp.px, b.w, b.h, radius);
    box3_transpose(&tmp.px, &mut b.px, b.h, b.w, radius);
    each(b, |p| {
        let a = p[3].max(1e-6);
        (0..3).for_each(|c| p[c] /= a);
    });
}

fn box3_transpose(src: &[Px], dst: &mut [Px], w: usize, h: usize, radius: f32) {
    let rows: Vec<Vec<Px>> = src
        .par_chunks(w)
        .map(|row| {
            let mut a = row.to_vec();
            let mut t = vec![[0f32; 4]; w];
            for _ in 0..3 {
                box_row(&a, &mut t, radius);
                std::mem::swap(&mut a, &mut t);
            }
            a
        })
        .collect();
    dst.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        col.iter_mut().zip(&rows).for_each(|(p, r)| *p = r[x]);
    });
}

/// Box filter with a fractional radius and clamped edges.
fn box_row(a: &[Px], out: &mut [Px], radius: f32) {
    let n = a.len() as i64;
    let r = radius.floor() as i64;
    let f = radius - r as f32;
    let norm = 1.0 / (2.0 * radius + 1.0);
    let at = |i: i64| &a[i.clamp(0, n - 1) as usize];
    let mut sum = [0f32; 4];
    for i in -r..=r {
        (0..4).for_each(|c| sum[c] += at(i)[c]);
    }
    for i in 0..n {
        let (lo, hi) = (at(i - r - 1), at(i + r + 1));
        let o = &mut out[i as usize];
        (0..4).for_each(|c| o[c] = ((sum[c] + (lo[c] + hi[c]) * f) * norm).max(0.0));
        let gone = at(i - r);
        (0..4).for_each(|c| sum[c] += hi[c] - gone[c]);
    }
}

// ---------------------------------------------------------------------- LUTs

pub struct Lut {
    pub(crate) n: usize,
    pub(crate) lo: [f32; 3],
    pub(crate) hi: [f32; 3],
    pub(crate) data: Vec<[f32; 3]>,
}

impl Lut {
    pub fn parse(text: &str) -> Option<Self> {
        let mut l = Lut { n: 0, lo: [0.0; 3], hi: [1.0; 3], data: vec![] };
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let mut it = line.split_whitespace();
            let head = it.next()?;
            let mut three = |first: Option<&str>| -> Option<[f32; 3]> {
                let a = match first {
                    Some(f) => f.parse().ok()?,
                    None => it.next()?.parse().ok()?,
                };
                Some([a, it.next()?.parse().ok()?, it.next()?.parse().ok()?])
            };
            match head {
                "LUT_3D_SIZE" => l.n = it.next()?.parse().ok()?,
                "DOMAIN_MIN" => l.lo = three(None)?,
                "DOMAIN_MAX" => l.hi = three(None)?,
                "LUT_1D_SIZE" => return None,
                _ if head.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') => {
                    l.data.push(three(Some(head))?)
                }
                _ => {}
            }
        }
        ((2..=256).contains(&l.n) && l.data.len() == l.n.pow(3)).then_some(l)
    }

    pub fn sample(&self, c: Px3) -> Px3 {
        let m = (self.n - 1) as f32;
        let mut i = [0usize; 3];
        let mut f = [0f32; 3];
        for k in 0..3 {
            let x = ((c[k] - self.lo[k]) / (self.hi[k] - self.lo[k]).max(1e-6)).clamp(0.0, 1.0) * m;
            i[k] = (x as usize).min(self.n - 2);
            f[k] = x - i[k] as f32;
        }
        let mut out = [0f32; 3];
        for corner in 0..8usize {
            let bit = |k: usize| corner >> k & 1;
            let w: f32 = (0..3).map(|k| if bit(k) == 1 { f[k] } else { 1.0 - f[k] }).product();
            let p = &self.data[(i[0] + bit(0)) + self.n * ((i[1] + bit(1)) + self.n * (i[2] + bit(2)))];
            (0..3).for_each(|k| out[k] += p[k] * w);
        }
        out
    }
}

type Px3 = [f32; 3];
type LutCache = Mutex<HashMap<PathBuf, Option<Arc<Lut>>>>;

static CACHE: LazyLock<LutCache> = LazyLock::new(Default::default);

/// Read the file again next time.
pub fn forget_lut(path: &Path) {
    CACHE.lock().remove(path);
}

pub fn lut(path: &Path) -> Option<Arc<Lut>> {
    let mut c = CACHE.lock();
    if !c.contains_key(path) {
        let l = crate::disk::read_text(path).ok().and_then(|t| Lut::parse(&t)).map(Arc::new);
        c.insert(path.to_path_buf(), l);
    }
    c[path].clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(w: usize, h: usize, f: impl Fn(usize, usize) -> Px) -> Buf {
        Buf { w, h, px: (0..w * h).map(|i| f(i % w, i / w)).collect() }
    }

    #[test]
    fn neutral_defaults_change_nothing() {
        for k in [EffectKind::Color, EffectKind::Balance] {
            let mut b = buf(16, 16, |x, y| [x as f32 / 15.0, y as f32 / 15.0, 0.3, 1.0]);
            let o = b.px.clone();
            apply(&mut b, &Effect::new(k), 0.0, 1.0);
            for (a, b) in b.px.iter().zip(&o) {
                (0..4).for_each(|c| assert!((a[c] - b[c]).abs() < 1e-5));
            }
        }
    }

    #[test]
    fn every_effect_survives_odd_sizes() {
        for k in EffectKind::ALL {
            for (w, h) in [(1, 1), (1, 7), (7, 1), (33, 17)] {
                for scale in [0.1, 1.0] {
                    let mut b = buf(w, h, |x, y| [x as f32 / w as f32, 0.5, y as f32 / h as f32, 0.7]);
                    apply(&mut b, &Effect::new(k), 3.0, scale);
                    assert!(b.px.iter().flatten().all(|v| v.is_finite()), "{k:?}");
                }
            }
        }
    }

    #[test]
    fn blur_keeps_energy_and_is_symmetric() {
        let mut b = buf(65, 65, |x, y| if (x, y) == (32, 32) { [1.0; 4] } else { [0.0, 0.0, 0.0, 0.0] });
        blur(&mut b, 9.0);
        let sum: f32 = b.px.iter().map(|p| p[3]).sum();
        assert!((sum - 1.0).abs() < 1e-3, "{sum}");
        assert!((b.px[32 * 65 + 28][3] - b.px[36 * 65 + 32][3]).abs() < 1e-6);
    }

    #[test]
    fn green_screen_is_removed_and_skin_kept() {
        let mut b = buf(2, 1, |x, _| if x == 0 { [0.0, 0.78, 0.16, 1.0] } else { [0.85, 0.6, 0.5, 1.0] });
        apply(&mut b, &Effect::new(EffectKind::ChromaKey), 0.0, 1.0);
        assert!(b.px[0][3] < 0.01 && b.px[1][3] > 0.99, "{:?}", b.px);
        assert!((b.px[1][0] - 0.85).abs() < 0.05);
    }

    #[test]
    fn identity_lut() {
        let mut t = String::from("TITLE \"x\"\nLUT_3D_SIZE 3\n");
        for i in 0..27 {
            t += &format!("{} {} {}\n", (i % 3) as f32 / 2.0, (i / 3 % 3) as f32 / 2.0, (i / 9) as f32 / 2.0);
        }
        let o = Lut::parse(&t).unwrap().sample([0.2, 0.7, 0.9]);
        assert!((o[0] - 0.2).abs() < 1e-5 && (o[1] - 0.7).abs() < 1e-5 && (o[2] - 0.9).abs() < 1e-5);
        assert!(Lut::parse("LUT_3D_SIZE 3\n0 0 0").is_none());
    }
}
