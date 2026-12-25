//! The compositor: turns a project and a frame number into a picture. Preview
//! and export both go through here, so they always agree.

use crate::animate;
use crate::decode::{Img, Pool};
use crate::effects::{self, Buf, Effect, Px};
use crate::mem::BYTES;
use crate::model::*;
use crate::shape::ShapeRenderer;
use crate::text::TextRenderer;
use rayon::prelude::*;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
pub mod gpu;

#[derive(Default)]
pub struct Renderer {
    pub pool: Pool,
    text: TextRenderer,
    shape: ShapeRenderer,
    #[cfg(not(target_arch = "wasm32"))]
    gpu: Option<gpu::Compositor>,
    /// Never use the graphics card.
    pub on_cpu: bool,
    /// Corners, in project pixels, of every layer in the last picture.
    pub boxes: Vec<(Id, [[f32; 2]; 4])>,
}

/// How a transition modifies a layer while it runs.
#[derive(Clone, Copy)]
struct Mod {
    opacity: f32,
    /// Mix towards a colour.
    tint: ([f32; 3], f32),
    wipe: Option<(TransitionKind, f32)>,
    /// Shift as a fraction of the frame.
    shift: [f32; 2],
    zoom: f32,
    /// Blur radius as a fraction of the frame width.
    blur: f32,
}

const PLAIN: Mod = Mod { opacity: 1.0, tint: ([0.0; 3], 0.0), wipe: None, shift: [0.0; 2], zoom: 1.0, blur: 0.0 };

/// State of the clip that appears (`incoming`) or leaves at progress `p`.
/// `alone` means there is no clip on the other side of the cut.
fn transition(kind: TransitionKind, p: f32, incoming: bool, alone: bool) -> Mod {
    use TransitionKind::*;
    let mut m = PLAIN;
    let e = p * p * (3.0 - 2.0 * p);
    match kind {
        Dissolve => {
            if incoming {
                m.opacity = p
            }
        }
        DipToBlack | DipToWhite => {
            let c = if kind == DipToBlack { [0.0; 3] } else { [1.0; 3] };
            if alone {
                m.tint = (c, 1.0 - p);
            } else if incoming {
                m.opacity = if p >= 0.5 { 1.0 } else { 0.0 };
                m.tint = (c, 2.0 - 2.0 * p);
            } else {
                m.tint = (c, (2.0 * p).min(1.0));
            }
        }
        WipeLeft | WipeRight | WipeUp | WipeDown | Iris | Clock => {
            if incoming {
                m.wipe = Some((kind, p))
            }
        }
        SlideLeft | SlideRight | SlideUp | SlideDown => {
            if incoming {
                let d = 1.0 - e;
                m.shift = match kind {
                    SlideLeft => [d, 0.0],
                    SlideRight => [-d, 0.0],
                    SlideUp => [0.0, d],
                    _ => [0.0, -d],
                };
            }
        }
        PushLeft | PushRight => {
            let dir = if kind == PushLeft { 1.0 } else { -1.0 };
            m.shift[0] = dir * if incoming { 1.0 - e } else { -e };
        }
        Zoom => {
            if incoming {
                m.zoom = 0.6 + 0.4 * e;
                m.opacity = p;
            } else {
                m.zoom = 1.0 + 0.6 * e;
            }
        }
        Blur => {
            m.blur = 0.04 * if incoming { 1.0 - p } else { p };
            if incoming {
                m.opacity = p
            }
        }
    }
    m
}

enum Src {
    Img(Arc<Img>),
    Buf(Buf),
    Solid([u8; 4], [u8; 4]),
}

/// Where and how a layer lands on the canvas, in canvas pixels.
struct Quad {
    /// Centre, rotation, anchor and size of the whole picture.
    cx: f32,
    cy: f32,
    sn: f32,
    cs: f32,
    ax: f32,
    ay: f32,
    dw: f32,
    dh: f32,
    /// Edges of the visible part, relative to the picture's centre.
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    /// Pixels it can touch: x from, x to, y from, y to.
    area: [usize; 4],
    flip_h: bool,
    flip_v: bool,
    opacity: f32,
    blend: Blend,
    tint: ([f32; 3], f32),
    wipe: Option<(TransitionKind, f32)>,
}

impl Quad {
    fn axis_aligned(&self) -> bool {
        self.sn.abs() < 1e-5
    }
}

enum Canvas {
    Cpu(Buf),
    #[cfg(not(target_arch = "wasm32"))]
    Gpu(Box<gpu::Compositor>),
}

impl Canvas {
    fn size(&self) -> (usize, usize) {
        match self {
            Canvas::Cpu(b) => (b.w, b.h),
            #[cfg(not(target_arch = "wasm32"))]
            Canvas::Gpu(g) => (g.w, g.h),
        }
    }
}

/// A rendered frame.
pub enum Output {
    /// RGBA8 with straight alpha.
    Rgba(Vec<u8>),
    /// Still being worked on by the graphics card.
    #[cfg(not(target_arch = "wasm32"))]
    Later(gpu::Readback),
    /// A texture on the graphics card.
    #[cfg(not(target_arch = "wasm32"))]
    Screen(Arc<gpu::Screen>),
}

/// Fit scale of a picture inside the frame.
pub fn fit(p: &Project, w: u32, h: u32) -> f32 {
    (p.width as f32 / w.max(1) as f32).min(p.height as f32 / h.max(1) as f32)
}

/// Decode size: no larger than what ends up on screen, in coarse steps so that
/// animated scaling doesn't restart the decoder.
fn decode_size(p: &Project, m: &Media, c: &Clip, unit: f32) -> (u32, u32) {
    let peak = animate::peak_zoom(c);
    let need = fit(p, m.width, m.height) * c.scale.max().max(1.0) / 100.0 * unit * peak;
    let k = [0.125f32, 0.25, 0.375, 0.5, 0.75].into_iter().find(|k| *k >= need * 0.98);
    // An exact match with the output avoids resampling twice in the common case.
    let k = if c.scale.animated() || peak > 1.0 || need > 1.0 { k.unwrap_or(1.0) } else { need.max(0.01) };
    let even = |v: u32| (((v as f32 * k) / 2.0).round() as u32 * 2).max(2);
    if k >= 1.0 { (m.width.max(2), m.height.max(2)) } else { (even(m.width), even(m.height)) }
}

impl Renderer {
    /// Render to straight-alpha RGBA8. With `transparent` unset the background
    /// colour fills whatever the clips leave open.
    pub fn render(&mut self, p: &Project, frame: i64, w: usize, h: usize, transparent: bool) -> Vec<u8> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(gpu::Done::Later(r)) = self.on_gpu(p, frame, w, h, transparent, gpu::Want::Rgba) {
            let mut out = BYTES.take(w * h * 4);
            if r.with(|b| out.copy_from_slice(b)).is_some() {
                return out;
            }
        }
        self.by_cpu(p, frame, w, h, transparent)
    }

    /// Like `render`, but in whatever form is fastest to get.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start(&mut self, p: &Project, frame: i64, w: usize, h: usize, transparent: bool, want: gpu::Want) -> Output {
        match self.on_gpu(p, frame, w, h, transparent, want) {
            Some(gpu::Done::Later(r)) => Output::Later(r),
            Some(gpu::Done::Screen(s)) => Output::Screen(s),
            None => Output::Rgba(self.by_cpu(p, frame, w, h, transparent)),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_gpu(&mut self, p: &Project, frame: i64, w: usize, h: usize, clear: bool, want: gpu::Want) -> Option<gpu::Done> {
        let card = if self.on_cpu { None } else { gpu::get() };
        self.pool.raw = card.is_some();
        let mut g = Box::new(self.gpu.take().or_else(|| card.map(gpu::Compositor::new)).filter(|_| card.is_some())?);
        let errors = g.errors();
        g.begin(w, h, backdrop(p, clear));
        let mut canvas = Canvas::Gpu(g);
        self.paint(&mut canvas, p, frame);
        let Canvas::Gpu(mut g) = canvas else { return None };
        let done = g.finish(want, errors);
        // Too large for this card: don't try every frame.
        self.on_cpu = done.is_none();
        self.gpu = Some(*g);
        done
    }

    fn by_cpu(&mut self, p: &Project, frame: i64, w: usize, h: usize, transparent: bool) -> Vec<u8> {
        let first = backdrop(p, transparent);
        let mut canvas = Buf::new(w, h);
        canvas.px.par_chunks_mut(w).for_each(|r| r.fill(first));
        let mut canvas = Canvas::Cpu(canvas);
        self.paint(&mut canvas, p, frame);
        #[cfg_attr(target_arch = "wasm32", allow(irrefutable_let_patterns))]
        let Canvas::Cpu(canvas) = canvas else { unreachable!() };
        let mut out = BYTES.take(w * h * 4);
        out.par_chunks_mut(w * 4).zip(canvas.px.par_chunks(w)).for_each(|(o, r)| {
            for (o, p) in o.chunks_exact_mut(4).zip(r) {
                let a = p[3].max(1e-6);
                let q = if p[3] >= 0.9999 { *p } else { [p[0] / a, p[1] / a, p[2] / a, p[3]] };
                (0..4).for_each(|c| o[c] = (q[c] * 255.0 + 0.5) as u8);
            }
        });
        out
    }

    fn paint(&mut self, canvas: &mut Canvas, p: &Project, frame: i64) {
        self.pool.begin();
        self.boxes.clear();
        for (track, i, c) in visible(p, frame) {
            let local = (frame - c.start) as f64;
            // A cut with a transition also shows the end of the previous clip.
            let prev = Project::neighbour_before(track, i);
            let mut m = PLAIN;
            let next_mixes = track.clips.get(i + 1).is_some_and(|n| n.start == c.end() && n.trans_in.is_some() && n.enabled);
            match (c.trans_in, c.trans_out) {
                (Some(t), _) if local < t.dur as f64 => {
                    let pr = ((local + 0.5) / t.dur as f64) as f32;
                    if let Some(a) = prev {
                        let am = transition(t.kind, pr, false, false);
                        self.layer(canvas, p, a, (frame - a.start) as f64, am);
                    }
                    m = transition(t.kind, pr, true, prev.is_none());
                }
                (_, Some(t)) if local >= (c.dur - t.dur) as f64 && !next_mixes => {
                    let pr = ((c.dur as f64 - local - 0.5) / t.dur as f64) as f32;
                    m = transition(t.kind, pr, true, true);
                }
                _ => {}
            }
            self.layer(canvas, p, c, local, m);
        }
    }

    /// Open decoders for clips that start within `ahead` frames.
    pub fn prewarm(&mut self, p: &Project, frame: i64, ahead: i64, w: usize) {
        let unit = w as f32 / p.width as f32;
        for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.muted) {
            let i = t.clips.partition_point(|c| c.start <= frame);
            let Some(c) = t.clips.get(i).filter(|c| c.enabled && c.start <= frame + ahead) else { continue };
            let ClipKind::Video { media } = c.kind else { continue };
            if let Some(m) = p.media(media) {
                let (dw, dh) = decode_size(p, m, c, unit);
                self.pool.prewarm(m, c.src_time(0.0, p.fps.get()), dw, dh);
            }
        }
    }

    fn layer(&mut self, canvas: &mut Canvas, p: &Project, c: &Clip, local: f64, tr: Mod) {
        let (cw, ch) = canvas.size();
        let unit = cw as f32 / p.width as f32;
        let fps = p.fps.get();
        // An adjustment layer covers the frame: there is nothing to move.
        let moves = !matches!(c.kind, ClipKind::Adjustment);
        let an = if moves { animate::motion(c, local) } else { animate::STILL };
        let mut opacity = c.opacity.at(local) / 100.0 * tr.opacity * an.opacity;
        if c.fade_in > 0 && local < c.fade_in as f64 {
            opacity *= ((local + 0.5) / c.fade_in as f64) as f32;
        }
        if c.fade_out > 0 && local >= (c.dur - c.fade_out) as f64 {
            opacity *= ((c.dur as f64 - local - 0.5) / c.fade_out as f64).max(0.0) as f32;
        }
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return;
        }
        if matches!(c.kind, ClipKind::Adjustment) {
            return match canvas {
                Canvas::Cpu(b) => adjust(b, &c.effects, local, unit, opacity),
                #[cfg(not(target_arch = "wasm32"))]
                Canvas::Gpu(g) => g.adjust(&c.effects, local, unit, opacity),
            };
        }

        // Empty border of the picture, in project pixels.
        let mut margin = [0.0; 2];
        // Fetch the picture and its size in project pixels.
        let (src, mut dw, mut dh) = match &c.kind {
            ClipKind::Video { media } | ClipKind::Image { media } => {
                let Some(m) = p.media(*media) else { return };
                let img = if m.kind == MediaKind::Image {
                    self.pool.image(m)
                } else {
                    let (w, h) = decode_size(p, m, c, unit);
                    self.pool.frame(m, c.src_time(local, fps), w, h)
                };
                let f = fit(p, m.width, m.height);
                let Some(img) = img else {
                    return match canvas {
                        Canvas::Cpu(b) => missing(b),
                        #[cfg(not(target_arch = "wasm32"))]
                        Canvas::Gpu(g) => g.missing(),
                    };
                };
                (Src::Img(img), m.width as f32 * f, m.height as f32 * f)
            }
            ClipKind::Text(t) => {
                let k = (c.scale.max() / 100.0 * animate::peak_zoom(c)).clamp(0.25, 4.0);
                let reveal = t.reveal.at(local) / 100.0 * an.letters;
                let img = self.text.render(t, p.width, unit * k, reveal);
                let (w, h) = (img.w as f32 / (unit * k), img.h as f32 / (unit * k));
                (Src::Img(img), w, h)
            }
            ClipKind::Shape(s) => {
                let k = (c.scale.max() / 100.0 * animate::peak_zoom(c)).clamp(0.25, 4.0);
                let ((img, m), k) = self.shape.render(s, local, unit * k);
                margin = m.map(|v| v / k);
                let (w, h) = (img.w as f32 / k, img.h as f32 / k);
                (Src::Img(img), w, h)
            }
            ClipKind::Solid { top, bottom } => (Src::Solid(*top, *bottom), p.width as f32, p.height as f32),
            ClipKind::Adjustment | ClipKind::Audio { .. } => return,
        };
        let scale = (c.scale.at(local) / 100.0 * tr.zoom * an.zoom).max(0.0);
        if scale < 1e-4 {
            return;
        }
        // Radii of effects are given in on-screen pixels, whatever the clip's scale.
        let src_w = if let Src::Img(i) = &src { i.w } else { cw };
        let fx_unit = src_w as f32 / dw / scale.max(0.01);
        dw *= scale * unit * an.squash;
        dh *= scale * unit;

        // Inverse mapping from canvas pixels to 0..1 source coordinates.
        let (sn, cs) = (c.rotation.at(local) + an.turn).to_radians().sin_cos();
        let (ax, ay) = (c.anchor_x.at(local) * scale * unit * an.squash, c.anchor_y.at(local) * scale * unit);
        let cx = cw as f32 * (0.5 + tr.shift[0] + an.shift[0]) + c.x.at(local) * unit;
        let cy = ch as f32 * (0.5 + tr.shift[1] + an.shift[1]) + c.y.at(local) * unit;
        let crop = [0, 1, 2, 3].map(|i| (c.crop[i].at(local) / 100.0).clamp(0.0, 1.0));
        // Edges of the visible part, in pixels relative to the picture's centre.
        let (l, t) = ((crop[0] - 0.5) * dw, (crop[1] - 0.5) * dh);
        let (r, b) = ((0.5 - crop[2]) * dw, (0.5 - crop[3]) * dh);
        let r = l + (r - l) * an.shown;
        if r <= l || b <= t {
            return;
        }
        let turned = |(x, y): (f32, f32)| {
            let (x, y) = (x - ax, y - ay);
            (cx + x * cs - y * sn, cy + x * sn + y * cs)
        };
        let corners = [(l, t), (r, t), (r, b), (l, b)].map(turned);
        // The box to grab leaves out the empty border.
        let (mx, my) = (dw / 2.0 - margin[0] * scale * unit * an.squash, dh / 2.0 - margin[1] * scale * unit);
        let (il, it, ir, ib) = (l.max(-mx).min(r), t.max(-my).min(b), r.min(mx).max(l), b.min(my).max(t));
        let grab = [(il, it), (ir, it), (ir, ib), (il, ib)].map(turned);
        self.boxes.push((c.id, grab.map(|(x, y)| [x / unit, y / unit])));
        let lo = |f: fn(&(f32, f32)) -> f32, n: usize| {
            (corners.iter().map(f).fold(f32::MAX, f32::min) - 1.0).clamp(0.0, n as f32) as usize
        };
        let hi = |f: fn(&(f32, f32)) -> f32, n: usize| {
            (corners.iter().map(f).fold(f32::MIN, f32::max) + 2.0).clamp(0.0, n as f32) as usize
        };
        let (x0, x1, y0, y1) = (lo(|c| c.0, cw), hi(|c| c.0, cw), lo(|c| c.1, ch), hi(|c| c.1, ch));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let area = [x0, x1, y0, y1];
        let (flip_h, flip_v, blend) = (c.flip_h, c.flip_v, c.blend);
        let q = Quad {
            cx, cy, sn, cs, ax, ay, dw, dh, l, t, r, b, area, flip_h, flip_v, opacity, blend, tint: tr.tint, wipe: tr.wipe,
        };
        // The blur of a transition or animation, in project pixels.
        let soft = tr.blur.max(an.blur) * p.width as f32;
        match canvas {
            Canvas::Cpu(canvas) => {
                let mut src = src;
                if soft > 0.0 || c.effects.iter().any(|e| e.enabled) {
                    let mut b = to_buf(src, cw, ch);
                    for e in &c.effects {
                        effects::apply(&mut b, e, local, fx_unit);
                    }
                    if soft > 0.0 {
                        effects::blur(&mut b, soft * fx_unit);
                    }
                    src = Src::Buf(b);
                } else if let Src::Img(i) = &src {
                    src = Src::Img(as_rgba(i));
                }
                draw(canvas, &src, &q);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Canvas::Gpu(g) => g.layer(&src, &c.effects, local, fx_unit, soft, &q),
        }
    }
}

/// What the canvas starts as, premultiplied.
fn backdrop(p: &Project, transparent: bool) -> Px {
    let bg = p.background.map(|c| c as f32 / 255.0);
    if transparent { [0.0; 4] } else { [bg[0], bg[1], bg[2], 1.0] }
}

fn as_rgba(i: &Arc<Img>) -> Arc<Img> {
    match i.yuv {
        Some(m) => Arc::new(Img { px: crate::yuv::to_rgba(&i.px, i.w, i.h, m), yuv: None, ..**i }),
        None => i.clone(),
    }
}

fn draw(canvas: &mut Buf, src: &Src, q: &Quad) {
    let (cw, ch) = (canvas.w as f32, canvas.h as f32);
    let axis_aligned = q.axis_aligned();
    let (tint, tk) = q.tint;
    let [x0, x1, y0, y1] = q.area;
    canvas.px.par_chunks_mut(canvas.w).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
        let py = y as f32 + 0.5 - q.cy;
        for (x, d) in row.iter_mut().enumerate().take(x1).skip(x0) {
            let px = x as f32 + 0.5 - q.cx;
            let (qx, qy) = (px * q.cs + py * q.sn + q.ax, -px * q.sn + py * q.cs + q.ay);
            // Distance to the nearest edge gives anti-aliased coverage.
            let edge = (qx - q.l).min(q.r - qx).min(qy - q.t).min(q.b - qy);
            let mut cov = if axis_aligned && edge > 0.499 { 1.0 } else { (edge + 0.5).clamp(0.0, 1.0) };
            if cov <= 0.0 {
                continue;
            }
            if let Some((k, pr)) = q.wipe {
                cov *= wipe(k, pr, (x as f32 + 0.5) / cw, (y as f32 + 0.5) / ch, cw / ch);
            }
            let (mut u, mut v) = (qx / q.dw + 0.5, qy / q.dh + 0.5);
            if q.flip_h {
                u = 1.0 - u;
            }
            if q.flip_v {
                v = 1.0 - v;
            }
            let mut s = sample(src, u, v);
            if tk > 0.0 {
                (0..3).for_each(|i| s[i] += (tint[i] * s[3] - s[i]) * tk);
            }
            let k = cov * q.opacity;
            blend_px(q.blend, d, s.map(|c| c * k));
        }
    });
}

/// Clips on screen at a frame, bottom to top.
fn visible(p: &Project, frame: i64) -> impl Iterator<Item = (&Track, usize, &Clip)> {
    let solo = p.tracks.iter().any(|t| t.kind == TrackKind::Video && t.solo);
    p.tracks.iter().filter(move |t| t.kind == TrackKind::Video && !t.muted && (!solo || t.solo)).filter_map(move |t| {
        let i = t.clips.partition_point(|c| c.start <= frame).checked_sub(1)?;
        let c = &t.clips[i];
        (c.enabled && c.end() > frame).then_some((t, i, c))
    })
}

fn to_buf(src: Src, w: usize, h: usize) -> Buf {
    match src {
        Src::Buf(b) => b,
        Src::Img(i) => {
            let i = as_rgba(&i);
            let mut b = Buf::new(i.w, i.h);
            b.px.par_chunks_mut(i.w).zip(i.px.par_chunks(i.w * 4)).for_each(|(o, r)| {
                o.iter_mut().zip(r.chunks_exact(4)).for_each(|(o, p)| *o = [p[0], p[1], p[2], p[3]].map(|v| v as f32 / 255.0));
            });
            b
        }
        Src::Solid(a, b) => {
            let row = |y: usize| {
                let t = (y as f32 + 0.5) / h as f32;
                [0, 1, 2, 3].map(|c| (a[c] as f32 + (b[c] as f32 - a[c] as f32) * t) / 255.0)
            };
            Buf { w, h, px: (0..h).flat_map(|y| std::iter::repeat_n(row(y), w)).collect() }
        }
    }
}

/// Bilinear sample, returned with premultiplied alpha.
#[inline]
fn sample(src: &Src, u: f32, v: f32) -> Px {
    #[inline]
    fn grid(u: f32, n: usize) -> (usize, usize, f32) {
        let x = (u * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let i = x as usize;
        (i, (i + 1).min(n - 1), x - i as f32)
    }
    #[inline]
    fn lerp4(a: Px, b: Px, c: Px, d: Px, fx: f32, fy: f32) -> Px {
        let mut o = [0f32; 4];
        for i in 0..4 {
            let t = a[i] + (b[i] - a[i]) * fx;
            let m = c[i] + (d[i] - c[i]) * fx;
            o[i] = t + (m - t) * fy;
        }
        o
    }
    match src {
        Src::Img(i) => {
            let (x0, x1, fx) = grid(u, i.w);
            let (y0, y1, fy) = grid(v, i.h);
            let opaque = !i.alpha;
            let at = |x: usize, y: usize| -> Px {
                let o = (y * i.w + x) * 4;
                let p: &[u8; 4] = i.px[o..o + 4].try_into().unwrap();
                const K: f32 = 1.0 / 255.0;
                if opaque {
                    return [p[0] as f32 * K, p[1] as f32 * K, p[2] as f32 * K, 1.0];
                }
                let a = p[3] as f32 * K;
                [p[0] as f32 * K * a, p[1] as f32 * K * a, p[2] as f32 * K * a, a]
            };
            // Exactly on a pixel: the usual case for unscaled footage.
            if fx < 0.002 && fy < 0.002 {
                return at(x0, y0);
            }
            lerp4(at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1), fx, fy)
        }
        Src::Buf(b) => {
            let (x0, x1, fx) = grid(u, b.w);
            let (y0, y1, fy) = grid(v, b.h);
            let at = |x: usize, y: usize| {
                let p = b.px[y * b.w + x];
                [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
            };
            lerp4(at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1), fx, fy)
        }
        Src::Solid(a, b) => {
            let c = [0, 1, 2, 3].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * v.clamp(0.0, 1.0)) / 255.0);
            [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
        }
    }
}

/// Coverage of the incoming clip at a point of the frame.
fn wipe(kind: TransitionKind, p: f32, x: f32, y: f32, aspect: f32) -> f32 {
    const SOFT: f32 = 0.02;
    let d = match kind {
        TransitionKind::WipeLeft => 1.0 - x,
        TransitionKind::WipeRight => x,
        TransitionKind::WipeUp => 1.0 - y,
        TransitionKind::WipeDown => y,
        TransitionKind::Iris => {
            let max = (aspect * aspect + 1.0).sqrt();
            (((x * 2.0 - 1.0) * aspect).powi(2) + (y * 2.0 - 1.0).powi(2)).sqrt() / max
        }
        _ => {
            let a = ((x - 0.5) * aspect).atan2(0.5 - y) / std::f32::consts::TAU;
            if a < 0.0 { a + 1.0 } else { a }
        }
    };
    ((p * (1.0 + SOFT) - d) / SOFT).clamp(0.0, 1.0)
}

/// Composite a premultiplied source pixel onto a premultiplied destination.
#[inline]
fn blend_px(mode: Blend, d: &mut Px, s: Px) {
    let (sa, da) = (s[3], d[3]);
    if mode == Blend::Normal {
        let k = 1.0 - sa;
        (0..4).for_each(|i| d[i] = s[i] + d[i] * k);
        return;
    }
    if sa <= 0.0 {
        return;
    }
    for i in 0..3 {
        let cs = s[i] / sa;
        let cb = if da > 0.0 { d[i] / da } else { 0.0 };
        let hard = |a: f32, b: f32| if a <= 0.5 { 2.0 * a * b } else { 1.0 - 2.0 * (1.0 - a) * (1.0 - b) };
        let m = match mode {
            Blend::Normal => cs,
            Blend::Add => (cs + cb).min(1.0),
            Blend::Multiply => cs * cb,
            Blend::Screen => cs + cb - cs * cb,
            Blend::Overlay => hard(cb, cs),
            Blend::HardLight => hard(cs, cb),
            Blend::SoftLight => {
                if cs <= 0.5 {
                    cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
                } else {
                    let g = if cb <= 0.25 { ((16.0 * cb - 12.0) * cb + 4.0) * cb } else { cb.sqrt() };
                    cb + (2.0 * cs - 1.0) * (g - cb)
                }
            }
            Blend::Darken => cs.min(cb),
            Blend::Lighten => cs.max(cb),
            Blend::Difference => (cs - cb).abs(),
            // Both jump at the end of the range; rounding must not decide the side.
            Blend::ColorDodge => if cb <= 0.001 { 0.0 } else { (cb / (1.0 - cs).max(1e-5)).min(1.0) },
            Blend::ColorBurn => if cb >= 0.999 { 1.0 } else { 1.0 - ((1.0 - cb) / cs.max(1e-5)).min(1.0) },
        };
        d[i] = s[i] * (1.0 - da) + d[i] * (1.0 - sa) + sa * da * m;
    }
    d[3] = sa + da * (1.0 - sa);
}

fn adjust(canvas: &mut Buf, fx: &[Effect], local: f64, unit: f32, opacity: f32) {
    if !fx.iter().any(|e| e.enabled) {
        return;
    }
    let mut b = canvas.copy();
    b.px.par_iter_mut().with_min_len(4096).for_each(|p| {
        let a = p[3].max(1e-6);
        (0..3).for_each(|c| p[c] = (p[c] / a).min(1.0));
    });
    for e in fx {
        effects::apply(&mut b, e, local, unit);
    }
    canvas.px.par_iter_mut().zip(&b.px).with_min_len(4096).for_each(|(d, s)| {
        let s = [s[0] * s[3], s[1] * s[3], s[2] * s[3], s[3]];
        (0..4).for_each(|c| d[c] += (s[c] - d[c]) * opacity);
    });
}

/// Red hatching where footage could not be read.
fn missing(canvas: &mut Buf) {
    let w = canvas.w;
    canvas.px.par_chunks_mut(w).enumerate().for_each(|(y, r)| {
        r.iter_mut().enumerate().for_each(|(x, p)| {
            *p = if (x + y) / 16 % 2 == 0 { [0.35, 0.05, 0.08, 1.0] } else { [0.2, 0.03, 0.05, 1.0] }
        });
    });
}
