//! Drawn shapes: their settings, their outlines and how they become pictures.

use crate::decode::Img;
use crate::model::Param;
use crate::text::{col, over, shadow};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::sync::Arc;
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder, Pixmap, Point, Shader,
    SpreadMode, Stroke, StrokeDash, Transform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Triangle,
    Diamond,
    Polygon,
    Star,
    Heart,
    Arrow,
    DoubleArrow,
    Line,
    Bubble,
    Plus,
    Check,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 13] = {
        use ShapeKind::*;
        [Rectangle, Ellipse, Line, Arrow, DoubleArrow, Triangle, Diamond, Polygon, Star, Heart, Bubble, Plus, Check]
    };

    pub fn label(self) -> &'static str {
        use ShapeKind::*;
        match self {
            Rectangle => "Rectangle",
            Ellipse => "Circle",
            Triangle => "Triangle",
            Diamond => "Diamond",
            Polygon => "Polygon",
            Star => "Star",
            Heart => "Heart",
            Arrow => "Arrow",
            DoubleArrow => "Double arrow",
            Line => "Line",
            Bubble => "Speech bubble",
            Plus => "Plus",
            Check => "Check mark",
        }
    }

    /// Whether it has corners that can be rounded.
    pub fn corners(self) -> bool {
        !matches!(self, ShapeKind::Ellipse | ShapeKind::Heart | ShapeKind::Line)
    }
}

/// Lengths are in project pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeProps {
    pub kind: ShapeKind,
    pub width: Param,
    pub height: Param,
    pub fill: bool,
    pub color: [u8; 4],
    pub gradient: bool,
    pub color2: [u8; 4],
    /// Direction of the gradient in degrees; 0 goes right, 90 goes down.
    pub angle: f32,
    /// Width of the outline, centred on the edge; for a line its thickness.
    pub outline: Param,
    pub outline_color: [u8; 4],
    /// Length of dashes; 0 draws a solid outline.
    pub dash: f32,
    /// Radius of the corners.
    pub round: Param,
    /// Corners of a polygon or points of a star.
    pub points: u32,
    /// How far a star is cut in, in percent.
    pub inner: f32,
    /// How much of the outline has been drawn, in percent.
    pub drawn: Param,
    pub shadow: bool,
    pub shadow_color: [u8; 4],
    pub shadow_offset: [f32; 2],
    pub shadow_blur: f32,
}

impl Default for ShapeProps {
    fn default() -> Self {
        Self {
            kind: ShapeKind::Rectangle,
            width: 400.0.into(),
            height: 400.0.into(),
            fill: true,
            color: [255, 170, 51, 255],
            gradient: false,
            color2: [255, 82, 110, 255],
            angle: 90.0,
            outline: 0.0.into(),
            outline_color: [255; 4],
            dash: 0.0,
            round: 0.0.into(),
            points: 6,
            inner: 50.0,
            drawn: 100.0.into(),
            shadow: false,
            shadow_color: [0, 0, 0, 160],
            shadow_offset: [0.0, 10.0],
            shadow_blur: 20.0,
        }
    }
}

impl ShapeProps {
    /// A new shape for a frame of this height.
    pub fn new(kind: ShapeKind, frame_h: u32) -> Self {
        let k = frame_h as f32 / 1080.0;
        let (w, h) = match kind {
            ShapeKind::Rectangle | ShapeKind::Bubble => (560.0, 340.0),
            ShapeKind::Arrow | ShapeKind::DoubleArrow => (520.0, 240.0),
            ShapeKind::Line => (700.0, 0.0),
            _ => (380.0, 380.0),
        };
        Self {
            kind,
            width: (w * k).round().into(),
            height: (h * k).round().into(),
            outline: if kind == ShapeKind::Line { (12.0 * k).round().max(1.0) } else { 0.0 }.into(),
            round: if kind == ShapeKind::Bubble { (40.0 * k).round() } else { 0.0 }.into(),
            points: if kind == ShapeKind::Star { 5 } else { 6 },
            shadow_offset: [0.0, (10.0 * k).round()],
            shadow_blur: (20.0 * k).round(),
            ..Default::default()
        }
    }

    pub fn params_mut(&mut self) -> [&mut Param; 5] {
        [&mut self.width, &mut self.height, &mut self.outline, &mut self.round, &mut self.drawn]
    }

    /// The same with every animated value fixed at one moment.
    fn at(&self, local: f64) -> Self {
        let mut s = self.clone();
        for p in s.params_mut() {
            *p = p.at(local).into();
        }
        s
    }
}

type P = [f32; 2];

/// The edge as a fine polyline around the origin, and whether it is closed.
fn edge(s: &ShapeProps, k: f32) -> (Vec<P>, bool) {
    let (w, h) = ((s.width.value * k).max(0.01), (s.height.value * k).max(0.01));
    let r = (s.round.value * k).max(0.0);
    // Corners given in fractions of the box.
    let boxed = |v: &[P]| v.iter().map(|p| [(p[0] - 0.5) * w, (p[1] - 0.5) * h]).collect::<Vec<P>>();
    let ring = |n: usize, f: &dyn Fn(usize) -> f32| -> Vec<P> {
        (0..n).map(|i| (TAU * i as f32 / n as f32, f(i))).map(|(a, r)| [a.sin() * r, -a.cos() * r]).collect()
    };
    let n = s.points.clamp(3, 60) as usize;
    let v = match s.kind {
        ShapeKind::Line => return (vec![[-w / 2.0, 0.0], [w / 2.0, 0.0]], false),
        ShapeKind::Ellipse => return (fill_box(ring(steps(w.max(h)), &|_| 1.0), w, h), true),
        ShapeKind::Heart => {
            let n = steps(w.max(h));
            let at = |i: usize| {
                let t = TAU * i as f32 / n as f32;
                let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                [16.0 * t.sin().powi(3), -y]
            };
            return (fill_box((0..n).map(at).collect(), w, h), true);
        }
        ShapeKind::Rectangle => boxed(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
        ShapeKind::Triangle => boxed(&[[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]]),
        ShapeKind::Diamond => boxed(&[[0.5, 0.0], [1.0, 0.5], [0.5, 1.0], [0.0, 0.5]]),
        ShapeKind::Polygon => fill_box(ring(n, &|_| 1.0), w, h),
        ShapeKind::Star => {
            let inner = (s.inner / 100.0).clamp(0.02, 1.0);
            fill_box(ring(2 * n, &|i| if i % 2 == 0 { 1.0 } else { inner }), w, h)
        }
        ShapeKind::Plus => {
            // Arms are equally thick, whatever the proportions.
            let (x, y, t) = (w / 2.0, h / 2.0, w.min(h) / 6.0);
            vec![[-t, -y], [t, -y], [t, -t], [x, -t], [x, t], [t, t], [t, y], [-t, y], [-t, t], [-x, t], [-x, -t], [-t, -t]]
        }
        ShapeKind::Check => boxed(&[[0.0, 0.56], [0.14, 0.4], [0.37, 0.64], [0.86, 0.06], [1.0, 0.21], [0.37, 0.94]]),
        ShapeKind::Arrow => {
            // The head keeps its proportions when the arrow gets longer.
            let (x, y, t) = (w / 2.0, h / 2.0, h / 5.0);
            let n = x - (h * 0.8).min(w * 0.6);
            vec![[-x, -t], [n, -t], [n, -y], [x, 0.0], [n, y], [n, t], [-x, t]]
        }
        ShapeKind::DoubleArrow => {
            let (x, y, t) = (w / 2.0, h / 2.0, h / 5.0);
            let n = x - (h * 0.8).min(w * 0.4);
            vec![[-x, 0.0], [-n, -y], [-n, -t], [n, -t], [n, -y], [x, 0.0], [n, y], [n, t], [-n, t], [-n, y]]
        }
        ShapeKind::Bubble => {
            let (x, y) = (w / 2.0, h / 2.0);
            let low = y - h * 0.2;
            // Only the box is rounded, and the tail starts after its corner.
            let tail = -x + r.min(low + y).min(w * 0.3).max(w * 0.12);
            let v = [[-x, -y], [x, -y], [x, low], [tail + w * 0.16, low], [tail - w * 0.02, y], [tail, low], [-x, low]];
            return (rounded(&v, |i| if matches!(i, 3..=5) { 0.0 } else { r }), true);
        }
    };
    (rounded(&v, |_| r), true)
}

fn steps(size: f32) -> usize {
    (size.sqrt() * 6.0).clamp(48.0, 400.0) as usize
}

/// Stretch to the box around the origin.
fn fill_box(mut v: Vec<P>, w: f32, h: f32) -> Vec<P> {
    for (c, size) in [w, h].into_iter().enumerate() {
        let lo = v.iter().map(|p| p[c]).fold(f32::MAX, f32::min);
        let hi = v.iter().map(|p| p[c]).fold(f32::MIN, f32::max);
        v.iter_mut().for_each(|p| p[c] = ((p[c] - lo) / (hi - lo) - 0.5) * size);
    }
    v
}

/// Replace corners by arcs, as large as the sides allow.
fn rounded(v: &[P], radius: impl Fn(usize) -> f32) -> Vec<P> {
    let n = v.len();
    let mut out = vec![];
    for i in 0..n {
        let (a, p, b) = (v[(i + n - 1) % n], v[i], v[(i + 1) % n]);
        let r = radius(i);
        let (u, w) = ([a[0] - p[0], a[1] - p[1]], [b[0] - p[0], b[1] - p[1]]);
        let (lu, lw) = (u[0].hypot(u[1]), w[0].hypot(w[1]));
        let half = ((u[0] * w[0] + u[1] * w[1]) / (lu * lw).max(1e-6)).clamp(-1.0, 1.0).acos() / 2.0;
        if r < 0.05 || lu < 1e-3 || lw < 1e-3 || half < 1e-3 || half > 1.57 {
            out.push(p);
            continue;
        }
        let d = (r / half.tan()).min(lu / 2.0).min(lw / 2.0);
        let (s, e) = ([p[0] + u[0] / lu * d, p[1] + u[1] / lu * d], [p[0] + w[0] / lw * d, p[1] + w[1] / lw * d]);
        // A rational curve with this weight is a true arc.
        let k = half.sin();
        for j in 0..=16 {
            let t = j as f32 / 16.0;
            let (x, y, z) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t) * k, t * t);
            out.push([0, 1].map(|c| (x * s[c] + y * p[c] + z * e[c]) / (x + y + z)));
        }
    }
    out
}

/// The first part of a polyline, by length.
fn cut(mut v: Vec<P>, closed: bool, part: f32) -> Vec<P> {
    if closed {
        v.push(v[0]);
    }
    let len = |a: P, b: P| (b[0] - a[0]).hypot(b[1] - a[1]);
    let mut left = v.windows(2).map(|q| len(q[0], q[1])).sum::<f32>() * part;
    let mut out = vec![v[0]];
    for q in v.windows(2) {
        let l = len(q[0], q[1]);
        if l >= left {
            let t = left / l.max(1e-6);
            out.push([0, 1].map(|c| q[0][c] + (q[1][c] - q[0][c]) * t));
            break;
        }
        left -= l;
        out.push(q[1]);
    }
    out
}

fn path(v: &[P], closed: bool, mid: P) -> Option<Path> {
    let mut b = PathBuilder::new();
    for (i, p) in v.iter().enumerate() {
        let (x, y) = (p[0] + mid[0], p[1] + mid[1]);
        if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) }
    }
    if closed {
        b.close();
    }
    b.finish()
}

fn color(c: [u8; 4], a: f32) -> Color {
    let mut c = Color::from_rgba8(c[0], c[1], c[2], c[3]);
    c.apply_opacity(a);
    c
}

/// A drawn shape and the empty margin around its box, in picture pixels.
pub type Drawn = (Arc<Img>, [f32; 2]);

#[derive(Default)]
pub struct ShapeRenderer {
    cache: Vec<(ShapeProps, f32, Drawn)>,
}

impl ShapeRenderer {
    /// Draw at `scale` picture pixels per project pixel, or fewer if it would
    /// get too large; also returns the scale that was used.
    pub fn render(&mut self, s: &ShapeProps, local: f64, scale: f32) -> (Drawn, f32) {
        let now = s.at(local);
        let scale = scale.min(4096.0 / now.width.value.max(now.height.value).max(1.0));
        if let Some(i) = self.cache.iter().position(|c| c.0 == now && c.1 == scale) {
            let hit = self.cache.remove(i);
            let r = hit.2.clone();
            self.cache.push(hit);
            return (r, scale);
        }
        let r = draw(&now, scale);
        if self.cache.len() >= 16 {
            self.cache.remove(0);
        }
        self.cache.push((now, scale, r.clone()));
        (r, scale)
    }
}

/// Draw a shape without animated values.
pub fn draw(s: &ShapeProps, k: f32) -> Drawn {
    let line = s.kind == ShapeKind::Line;
    let width = (s.outline.value * k).max(0.0);
    let round = s.round.value > 0.0 || !s.kind.corners();
    let part = (s.drawn.value / 100.0).clamp(0.0, 1.0);
    // Room for pointed corners of the outline and for the shadow.
    let mut pad = if round { width / 2.0 } else { width * 2.0 };
    if s.shadow {
        pad += (s.shadow_blur * 1.5 + s.shadow_offset[0].abs().max(s.shadow_offset[1].abs())) * k;
    }
    let pad = pad.ceil() + 2.0;
    let (bw, bh) = (s.width.value.max(0.0) * k, if line { 0.0 } else { s.height.value.max(0.0) * k });
    let side = |v: f32| ((v + 2.0 * pad).ceil() as usize).clamp(4, 8192);
    let (w, h) = (side(bw), side(bh));
    let mid = [w as f32 / 2.0, h as f32 / 2.0];
    let (v, closed) = edge(s, k);

    let mut map = Pixmap::new(w as u32, h as u32).unwrap();
    let inside = |a: f32| -> Shader<'static> {
        if !s.gradient {
            return Shader::SolidColor(color(s.color, a));
        }
        // From one side of the box to the other in this direction.
        let (sn, cs) = s.angle.to_radians().sin_cos();
        let reach = (bw * cs.abs() + bh * sn.abs()).max(1.0) / 2.0;
        let at = |d: f32| Point::from_xy(mid[0] + cs * reach * d, mid[1] + sn * reach * d);
        let stops = vec![GradientStop::new(0.0, color(s.color, a)), GradientStop::new(1.0, color(s.color2, a))];
        LinearGradient::new(at(-1.0), at(1.0), stops, SpreadMode::Pad, Transform::identity())
            .unwrap_or(Shader::SolidColor(color(s.color, a)))
    };
    // While the outline is being drawn, the inside waits for the end.
    let filled = ((part - 0.7) / 0.3).clamp(0.0, 1.0);
    if s.fill && !line && filled > 0.0 {
        if let Some(p) = path(&v, true, mid) {
            let paint = Paint { shader: inside(filled), ..Default::default() };
            map.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    if width > 0.0 && part > 0.0 {
        let whole = part >= 1.0;
        let p = if whole { path(&v, closed, mid) } else { path(&cut(v, closed, part), false, mid) };
        let shader = if line { inside(1.0) } else { Shader::SolidColor(color(s.outline_color, 1.0)) };
        let dash = (s.dash > 0.0).then(|| StrokeDash::new(vec![s.dash * k, s.dash * k * 0.7 + width], 0.0)).flatten();
        let stroke = Stroke {
            width,
            line_cap: if round { LineCap::Round } else { LineCap::Butt },
            line_join: if round { LineJoin::Round } else { LineJoin::Miter },
            miter_limit: 4.0,
            dash,
        };
        if let Some(p) = p {
            map.stroke_path(&p, &Paint { shader, ..Default::default() }, &stroke, Transform::identity(), None);
        }
    }
    let mut out: Vec<[f32; 4]> = vec![[0.0; 4]; w * h];
    let ink = map.pixels().iter().map(|p| [p.red(), p.green(), p.blue(), p.alpha()].map(|v| v as f32 / 255.0));
    if s.shadow {
        let mask: Vec<f32> = map.pixels().iter().map(|p| p.alpha() as f32 / 255.0).collect();
        shadow(&mut out, &mask, w, h, col(s.shadow_color), s.shadow_offset.map(|v| v * k), s.shadow_blur * k);
    }
    out.iter_mut().zip(ink).for_each(|(d, i)| over(d, i));
    // A line would be too thin to grab.
    let slack = if line { (width / 2.0).max(8.0 * k).min(mid[1]) } else { 0.0 };
    let margin = [mid[0] - bw / 2.0, mid[1] - bh / 2.0 - slack];
    (Arc::new(crate::text::finish(out, w, h)), margin)
}
