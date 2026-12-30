//! Paths: a line drawn by hand, around a clip or around an axis, with things
//! along it. Lengths are project pixels, measured from the middle of the frame.

use crate::decode::Img;
use crate::model::{Clip, Id, Param, TextProps};
use crate::shape::ShapeKind;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Paint, PathBuilder, Pixmap, PixmapPaint, Point,
    Shader, SpreadMode, Stroke, StrokeDash, Transform,
};

pub type P = [f32; 2];

/// A point of a drawn path. The handles are relative to it; both at zero make a corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Node {
    pub x: Param,
    pub y: Param,
    pub ix: Param,
    pub iy: Param,
    pub ox: Param,
    pub oy: Param,
}

impl Node {
    pub fn corner(p: P) -> Self {
        Self { x: p[0].into(), y: p[1].into(), ..Default::default() }
    }
    /// A smooth point: the line leaves in direction `o` and arrives from the other side.
    pub fn smooth(p: P, o: P) -> Self {
        Self { ix: (-o[0]).into(), iy: (-o[1]).into(), ox: o[0].into(), oy: o[1].into(), ..Self::corner(p) }
    }
    pub fn params_mut(&mut self) -> [&mut Param; 6] {
        [&mut self.x, &mut self.y, &mut self.ix, &mut self.iy, &mut self.ox, &mut self.oy]
    }
    /// The point, the handle before it and the one after it.
    pub fn at(&self, f: f64) -> [P; 3] {
        let p = [self.x.at(f), self.y.at(f)];
        [p, [p[0] + self.ix.at(f), p[1] + self.iy.at(f)], [p[0] + self.ox.at(f), p[1] + self.oy.at(f)]]
    }
    pub fn is_corner(&self, f: f64) -> bool {
        let [p, a, b] = self.at(f);
        p == a && p == b
    }
}

/// Where the line goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Route {
    Drawn { nodes: Vec<Node>, closed: bool },
    /// The outline of another clip, at a distance.
    Around { clip: Option<Id>, gap: Param },
    /// A ring or a coil around an axis, partly behind it.
    Axis {
        /// What it surrounds; none surrounds the clip's own position.
        clip: Option<Id>,
        radius: Param,
        /// Along the axis; 0 makes a ring.
        length: Param,
        turns: Param,
        /// 0 looks at it from the side, 90 along the axis.
        tilt: Param,
        /// 0 is an upright axis.
        angle: Param,
        /// Turns everything about the axis, in degrees.
        spin: Param,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Tip {
    #[default]
    None,
    Arrow,
    Dot,
}
impl Tip {
    pub const ALL: [Tip; 3] = [Tip::None, Tip::Arrow, Tip::Dot];
}

/// How a thing on the path appears; it disappears the other way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShowKind {
    Fade,
    Pop,
    Grow,
    Spin,
    Fly,
    Slide,
}
impl ShowKind {
    pub const ALL: [ShowKind; 6] = [ShowKind::Fade, ShowKind::Pop, ShowKind::Grow, ShowKind::Spin, ShowKind::Fly, ShowKind::Slide];
    pub fn label(self) -> &'static str {
        match self {
            ShowKind::Fade => "Fade",
            ShowKind::Pop => "Pop",
            ShowKind::Grow => "Grow",
            ShowKind::Spin => "Spin",
            ShowKind::Fly => "Fly to the path",
            ShowKind::Slide => "Slide along it",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    First,
    Last,
    Middle,
    Random,
}
impl Order {
    pub const ALL: [Order; 4] = [Order::First, Order::Last, Order::Middle, Order::Random];
    pub fn label(self) -> &'static str {
        match self {
            Order::First => "From the start",
            Order::Last => "From the end",
            Order::Middle => "From the middle",
            Order::Random => "Random",
        }
    }
    /// The turn of thing `i` out of `n`.
    fn turn(self, i: usize, n: usize) -> f32 {
        match self {
            Order::First => i as f32,
            Order::Last => (n - 1 - i) as f32,
            Order::Middle => (i as f32 - (n - 1) as f32 / 2.0).abs(),
            Order::Random => {
                let h = |i: usize| (i as u32 + 1).wrapping_mul(2654435761).rotate_left(13).wrapping_mul(2246822519);
                (0..n).filter(|j| (h(*j), *j) < (h(i), i)).count() as f32
            }
        }
    }
    fn last(self, n: usize) -> f32 {
        if self == Order::Middle { (n - 1) as f32 / 2.0 } else { (n - 1) as f32 }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub kind: ShowKind,
    /// Seconds that one thing takes, and from one to the next.
    pub secs: f32,
    pub gap: f32,
    pub order: Order,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum What {
    Shape(ShapeKind),
    /// The letters of a text follow the path one by one.
    Text(Box<TextProps>),
    Picture(Id),
}

/// Things along a path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Element {
    pub what: What,
    pub count: u32,
    pub size: Param,
    pub color: [u8; 4],
    /// The part of the path they are spread over, in percent.
    pub from: Param,
    pub to: Param,
    /// Moves all of them along the path, in percent.
    pub shift: Param,
    /// The same without keyframes: percent of the path per second.
    pub speed: f32,
    /// Distance from the path; positive is on the left of its direction.
    pub side: Param,
    /// They turn with the path.
    pub turn: bool,
    pub angle: Param,
    pub show_in: Option<Show>,
    pub show_out: Option<Show>,
    /// They appear when the end of the line gets to them, and go with its start.
    pub with_line: bool,
}

impl Default for Element {
    fn default() -> Self {
        Self {
            what: What::Shape(ShapeKind::Ellipse),
            count: 8,
            size: 48.0.into(),
            color: [255, 255, 255, 255],
            from: 0.0.into(),
            to: 100.0.into(),
            shift: 0.0.into(),
            speed: 0.0,
            side: 0.0.into(),
            turn: true,
            angle: 0.0.into(),
            show_in: None,
            show_out: None,
            with_line: false,
        }
    }
}

impl Element {
    pub fn new(what: What, frame_h: u32) -> Self {
        let k = frame_h as f32 / 1080.0;
        let show = |kind| Some(Show { kind, secs: 0.4, gap: 0.08, order: Order::First });
        let mut e = Self { size: (48.0 * k).round().into(), show_in: show(ShowKind::Pop), show_out: show(ShowKind::Fade), ..Default::default() };
        match &mut what.clone() {
            What::Text(_) => {
                e.size = (72.0 * k).round().into();
                e.side = (18.0 * k).round().into();
            }
            What::Picture(_) => (e.count, e.size) = (3, (160.0 * k).round().into()),
            What::Shape(_) => {}
        }
        e.what = what;
        e
    }
    pub fn label(&self) -> String {
        match &self.what {
            What::Shape(k) => k.label().into(),
            What::Text(t) => format!("Text: {}", t.text.replace('\n', " ")),
            What::Picture(_) => "Picture".into(),
        }
    }
    fn named(&mut self) -> [(&'static str, &mut Param); 6] {
        [
            ("Size", &mut self.size),
            ("Spread from", &mut self.from),
            ("Spread to", &mut self.to),
            ("Travel", &mut self.shift),
            ("Distance", &mut self.side),
            ("Angle", &mut self.angle),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PathProps {
    pub route: Route,
    /// Whether the line itself is drawn.
    pub line: bool,
    pub width: Param,
    pub color: [u8; 4],
    pub gradient: bool,
    pub color2: [u8; 4],
    pub dash: f32,
    pub start_tip: Tip,
    pub end_tip: Tip,
    /// The part of the line that is drawn, in percent, and how far that part is moved along.
    pub start: Param,
    pub end: Param,
    pub offset: Param,
    /// How much smaller and fainter the back of a ring is, in percent.
    pub depth: f32,
    pub elements: Vec<Element>,
    /// Frames cut off before the clip, so that things keep travelling evenly.
    pub phase: i64,
}

impl Default for PathProps {
    fn default() -> Self {
        Self {
            route: Route::Drawn { nodes: vec![], closed: false },
            line: true,
            width: 8.0.into(),
            color: [255, 170, 51, 255],
            gradient: false,
            color2: [255, 82, 110, 255],
            dash: 0.0,
            start_tip: Tip::None,
            end_tip: Tip::None,
            start: 0.0.into(),
            end: 100.0.into(),
            offset: 0.0.into(),
            depth: 50.0,
            elements: vec![],
            phase: 0,
        }
    }
}

/// Ready-made lines to start from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    Line,
    Curve,
    Wave,
    Zigzag,
    Circle,
    Rectangle,
    Spiral,
    Infinity,
}
impl Preset {
    pub const ALL: [Preset; 8] = {
        use Preset::*;
        [Line, Curve, Wave, Zigzag, Circle, Rectangle, Spiral, Infinity]
    };
    pub fn label(self) -> &'static str {
        use Preset::*;
        match self {
            Line => "Straight path",
            Curve => "Curved path",
            Wave => "Wave path",
            Zigzag => "Zigzag path",
            Circle => "Circle path",
            Rectangle => "Box path",
            Spiral => "Spiral path",
            Infinity => "Infinity path",
        }
    }
    pub fn route(self, frame_h: u32) -> Route {
        let k = frame_h as f32 / 1080.0;
        let s = |x: f32, y: f32, ox: f32, oy: f32| Node::smooth([x * k, y * k], [ox * k, oy * k]);
        let c = |x: f32, y: f32| Node::corner([x * k, y * k]);
        // Handles of this length make four points a circle.
        const Q: f32 = 0.552_284_8;
        let (nodes, closed) = match self {
            Preset::Line => (vec![c(-500.0, 0.0), c(500.0, 0.0)], false),
            Preset::Curve => (vec![s(-500.0, 150.0, 200.0, -300.0), s(500.0, 150.0, 200.0, 300.0)], false),
            Preset::Wave => ((0..5).map(|i| s(-600.0 + 300.0 * i as f32, if i % 2 == 0 { 100.0 } else { -100.0 }, 150.0, 0.0)).collect(), false),
            Preset::Zigzag => ((0..7).map(|i| c(-600.0 + 200.0 * i as f32, if i % 2 == 0 { 100.0 } else { -100.0 })).collect(), false),
            Preset::Circle => {
                let (r, q) = (300.0, 300.0 * Q);
                (vec![s(0.0, -r, q, 0.0), s(r, 0.0, 0.0, q), s(0.0, r, -q, 0.0), s(-r, 0.0, 0.0, -q)], true)
            }
            Preset::Rectangle => (vec![c(-450.0, -260.0), c(450.0, -260.0), c(450.0, 260.0), c(-450.0, 260.0)], true),
            Preset::Spiral => {
                let n = 13;
                let at = |i: f32| {
                    let (a, r) = (i * PI / 2.0, 20.0 + 27.0 * i);
                    [a.cos() * r, a.sin() * r]
                };
                let node = |i: usize| {
                    let i = i as f32;
                    let (a, b) = (at(i - 0.01), at(i + 0.01));
                    let l = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
                    let q = (20.0 + 27.0 * i) * Q;
                    s(at(i)[0], at(i)[1], (b[0] - a[0]) / l * q, (b[1] - a[1]) / l * q)
                };
                ((0..n).map(node).collect(), false)
            }
            Preset::Infinity => (
                vec![s(0.0, 0.0, 150.0, -150.0), s(450.0, 0.0, 0.0, 150.0), s(0.0, 0.0, -150.0, -150.0), s(-450.0, 0.0, 0.0, 150.0)],
                true,
            ),
        };
        Route::Drawn { nodes, closed }
    }
}

impl PathProps {
    pub fn new(route: Route, frame_h: u32) -> Self {
        Self { route, width: (8.0 * frame_h as f32 / 1080.0).round().max(2.0).into(), ..Default::default() }
    }
    /// A ring around a clip of this size.
    pub fn axis(clip: Option<Id>, wide: f32, frame_h: u32) -> Self {
        let route = Route::Axis {
            clip,
            radius: (wide * 0.58).round().into(),
            length: 0.0.into(),
            turns: 1.0.into(),
            tilt: 16.0.into(),
            angle: 0.0.into(),
            spin: 0.0.into(),
        };
        Self::new(route, frame_h)
    }
    pub fn closed(&self) -> bool {
        match &self.route {
            Route::Drawn { closed, .. } => *closed,
            Route::Around { .. } => true,
            Route::Axis { length, turns, .. } => length.max() == 0.0 && turns.max().fract() == 0.0,
        }
    }
    /// The clip it belongs to.
    pub fn target(&self) -> Option<Id> {
        match &self.route {
            Route::Around { clip, .. } | Route::Axis { clip, .. } => *clip,
            Route::Drawn { .. } => None,
        }
    }
    pub fn target_mut(&mut self) -> Option<&mut Id> {
        match &mut self.route {
            Route::Around { clip, .. } | Route::Axis { clip, .. } => clip.as_mut(),
            Route::Drawn { .. } => None,
        }
    }
    /// Everything that can have keyframes, with its name.
    pub fn named_params(&mut self) -> Vec<(String, &mut Param)> {
        let mut v: Vec<(String, &mut Param)> = vec![
            ("Line start".into(), &mut self.start),
            ("Line end".into(), &mut self.end),
            ("Line offset".into(), &mut self.offset),
            ("Thickness".into(), &mut self.width),
        ];
        match &mut self.route {
            Route::Drawn { nodes, .. } => {
                v.extend(nodes.iter_mut().flat_map(Node::params_mut).map(|p| ("Trajectory".to_string(), p)));
            }
            Route::Around { gap, .. } => v.push(("Gap".into(), gap)),
            Route::Axis { radius, length, turns, tilt, angle, spin, .. } => {
                let all = [("Radius", radius), ("Length", length), ("Turns", turns), ("Tilt", tilt), ("Axis angle", angle), ("Spin", spin)];
                v.extend(all.map(|(n, p)| (n.to_string(), p)));
            }
        }
        let many = self.elements.len() > 1;
        for (i, e) in self.elements.iter_mut().enumerate() {
            let n = if many { format!("{}. ", i + 1) } else { String::new() };
            v.extend(e.named().map(|(l, p)| (format!("{n}{l}"), p)));
        }
        v
    }
}

// ------------------------------------------------------------------ geometry

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub p: P,
    /// 1 is nearest to the viewer, -1 farthest away.
    pub z: f32,
}

/// The finished line: one or more pieces with their lengths.
#[derive(Clone, Debug, Default)]
pub struct Course {
    /// Points, and how far along everything each of them is.
    pieces: Vec<(Vec<Pt>, Vec<f32>)>,
    pub closed: bool,
    pub total: f32,
}

fn dist(a: P, b: P) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}
fn mix(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

impl Course {
    pub fn new(lines: Vec<Vec<Pt>>, closed: bool) -> Self {
        let mut c = Self { closed, ..Default::default() };
        for mut l in lines {
            l.retain(|p| p.p[0].is_finite() && p.p[1].is_finite());
            if closed && l.len() > 2 && l.first() != l.last() {
                l.push(l[0]);
            }
            if l.len() < 2 {
                continue;
            }
            let mut at = vec![c.total];
            for q in l.windows(2) {
                c.total += dist(q[0].p, q[1].p);
                at.push(c.total);
            }
            c.pieces.push((l, at));
        }
        c
    }

    /// Point and direction (radians) at a distance.
    pub fn at(&self, d: f32) -> Option<(Pt, f32)> {
        let d = d.clamp(0.0, self.total);
        let (l, at) = self.pieces.iter().find(|p| *p.1.last().unwrap() >= d).or(self.pieces.last())?;
        let i = at.partition_point(|v| *v < d).clamp(1, l.len() - 1);
        let (a, b) = (l[i - 1], l[i]);
        let t = ((d - at[i - 1]) / (at[i] - at[i - 1]).max(1e-6)).clamp(0.0, 1.0);
        // Turn gradually at the points of a curve that was made of short lines.
        let dir = |i: usize| (i > 0 && i < l.len()).then(|| (l[i].p[1] - l[i - 1].p[1]).atan2(l[i].p[0] - l[i - 1].p[0]));
        let here = dir(i)?;
        let near = |o: Option<f32>, k: f32| {
            let turn = o.map_or(0.0, |o| (o - here + PI).rem_euclid(TAU) - PI);
            if turn.abs() < 0.5 { turn * k } else { 0.0 }
        };
        let wrap = |i: Option<usize>| i.and_then(dir);
        let turn = if t < 0.5 { near(wrap(i.checked_sub(1)), 0.5 - t) } else { near(wrap(Some(i + 1)), t - 0.5) };
        Some((Pt { p: mix(a.p, b.p, t), z: a.z + (b.z - a.z) * t }, here + turn))
    }

    /// The lines between two distances.
    fn cut(&self, from: f32, to: f32) -> Vec<Vec<Pt>> {
        let mut out = vec![];
        for (l, at) in &self.pieces {
            let (a, b) = (from.max(at[0]), to.min(*at.last().unwrap()));
            if b <= a {
                continue;
            }
            let point = |d: f32| {
                let i = at.partition_point(|v| *v < d).clamp(1, l.len() - 1);
                let t = ((d - at[i - 1]) / (at[i] - at[i - 1]).max(1e-6)).clamp(0.0, 1.0);
                Pt { p: mix(l[i - 1].p, l[i].p, t), z: l[i - 1].z + (l[i].z - l[i - 1].z) * t }
            };
            let mut v = vec![point(a)];
            v.extend(l.iter().zip(at).filter(|(_, d)| **d > a && **d < b).map(|p| *p.0));
            v.push(point(b));
            out.push(v);
        }
        out
    }

    /// The visible part, from `start` to `end` as shares of the whole, moved by `offset`.
    /// The second value tells whether the lines are whole and closed.
    fn part(&self, start: f32, end: f32, offset: f32) -> (Vec<Vec<Pt>>, bool) {
        if end <= start || self.total <= 0.0 {
            return (vec![], false);
        }
        if self.closed && end - start >= 0.99999 {
            return (self.cut(0.0, self.total), true);
        }
        let (mut a, mut b) = (start + offset, end + offset);
        if !self.closed {
            return (self.cut(a.max(0.0) * self.total, b.min(1.0) * self.total), false);
        }
        let k = a.floor();
        (a, b) = (a - k, b - k);
        if b <= 1.0 {
            return (self.cut(a * self.total, b * self.total), false);
        }
        let (mut first, mut rest) = (self.cut(a * self.total, self.total), self.cut(0.0, (b - 1.0) * self.total));
        if self.pieces.len() == 1 && !first.is_empty() && !rest.is_empty() {
            first[0].extend(rest.remove(0));
        }
        first.append(&mut rest);
        (first, false)
    }

    /// Smallest and largest coordinates.
    fn bounds(&self) -> Option<[P; 2]> {
        let mut b: Option<[P; 2]> = None;
        for q in self.pieces.iter().flat_map(|p| &p.0) {
            grow(&mut b, q.p, 0.0);
        }
        b
    }

    /// The same, turned, scaled and moved.
    pub fn moved(&self, f: impl Fn(P) -> P) -> Self {
        let line = |l: &Vec<Pt>| l.iter().map(|q| Pt { p: f(q.p), z: q.z }).collect();
        Self::new(self.pieces.iter().map(|p| line(&p.0)).collect(), self.closed)
    }

    pub fn lines(&self) -> usize {
        self.pieces.len()
    }

    /// Points to go on drawing with: the longest piece as few smooth nodes.
    pub fn to_nodes(&self) -> Vec<Node> {
        let Some((l, at)) = self.pieces.iter().max_by(|a, b| (a.1.last().unwrap() - a.1[0]).total_cmp(&(b.1.last().unwrap() - b.1[0]))) else {
            return vec![];
        };
        let (from, len) = (at[0], at.last().unwrap() - at[0]);
        // Corners stay; between them, a point each time the line has turned enough.
        let mut marks = vec![0usize];
        let mut turned = 0.0f32;
        for i in 1..l.len() - 1 {
            let d = |a: Pt, b: Pt| (b.p[1] - a.p[1]).atan2(b.p[0] - a.p[0]);
            turned += ((d(l[i], l[i + 1]) - d(l[i - 1], l[i]) + PI).rem_euclid(TAU) - PI).abs();
            if turned > 0.8 && at[i] - at[*marks.last().unwrap()] > len / 60.0 {
                marks.push(i);
                turned = 0.0;
            }
        }
        if !self.closed {
            marks.push(l.len() - 1);
        }
        let n = marks.len();
        (0..n)
            .map(|i| {
                let p = l[marks[i]].p;
                let d = at[marks[i]];
                let next = if i + 1 < n { at[marks[i + 1]] } else if self.closed { from + len } else { d };
                let prev = if i > 0 { at[marks[i - 1]] } else if self.closed { at[marks[n - 1]] - len } else { d };
                let side = |a: f32, b: f32| {
                    let w = |v: f32| from + (v - from).rem_euclid(len.max(1e-3));
                    let q = |v: f32| self.at(if self.closed { w(v) } else { v }).map_or(p, |q| q.0.p);
                    let e = (len / 400.0).max(0.5);
                    let (s, t) = if self.closed { (q(d - e), q(d + e)) } else { (q((d - e).max(from)), q((d + e).min(from + len))) };
                    let l = dist(s, t).max(1e-6);
                    [(t[0] - s[0]) / l * (b - a) / 3.0, (t[1] - s[1]) / l * (b - a) / 3.0]
                };
                let (i, o) = (side(prev, d), side(d, next));
                Node { x: p[0].into(), y: p[1].into(), ix: (-i[0]).into(), iy: (-i[1]).into(), ox: o[0].into(), oy: o[1].into() }
            })
            .collect()
    }
}

fn grow(b: &mut Option<[P; 2]>, p: P, r: f32) {
    let [lo, hi] = b.get_or_insert([p, p]);
    for i in 0..2 {
        lo[i] = lo[i].min(p[i] - r);
        hi[i] = hi[i].max(p[i] + r);
    }
}

/// A point on the curve between two nodes.
pub fn bezier(a: &[P; 3], b: &[P; 3], t: f32) -> P {
    let u = 1.0 - t;
    let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    [0, 1].map(|c| k[0] * a[0][c] + k[1] * a[2][c] + k[2] * b[1][c] + k[3] * b[0][c])
}

/// The line through the nodes.
pub fn drawn(nodes: &[Node], closed: bool, f: f64) -> Course {
    let v: Vec<[P; 3]> = nodes.iter().map(|n| n.at(f)).collect();
    let mut out: Vec<Pt> = vec![];
    let n = v.len();
    let pairs = if closed && n > 1 { n } else { n.saturating_sub(1) };
    for i in 0..pairs {
        let (a, b) = (&v[i], &v[(i + 1) % n]);
        let straight = a[0] == a[2] && b[0] == b[1];
        let steps = if straight { 1 } else { ((dist(a[0], a[2]) + dist(a[2], b[1]) + dist(b[1], b[0])) / 8.0).clamp(12.0, 120.0) as usize };
        if i == 0 {
            out.push(Pt { p: a[0], z: 0.0 });
        }
        out.extend((1..=steps).map(|s| Pt { p: bezier(a, b, s as f32 / steps as f32), z: 0.0 }));
    }
    Course::new(vec![out], closed)
}

/// Every frame at which the trajectory has a keyframe, or just the given one.
fn moments(nodes: &[Node], now: i64) -> (Vec<i64>, bool) {
    let mut all = nodes.to_vec();
    let mut v: Vec<i64> = all.iter_mut().flat_map(Node::params_mut).flat_map(|p| p.keys.iter().map(|k| k.frame)).collect();
    v.sort_unstable();
    v.dedup();
    if v.is_empty() { (vec![now], false) } else { (v, true) }
}

fn put(p: &mut Param, f: i64, v: f32, key: bool) {
    if key { p.set_key(f, v) } else { *p = v.into() }
}

/// Add a point on the line after point `i`, without changing the line.
pub fn insert(nodes: &mut Vec<Node>, i: usize, t: f32, now: i64) {
    let j = (i + 1) % nodes.len();
    let (frames, key) = moments(nodes, now);
    let was = nodes.clone();
    let mut new = Node::default();
    for f in frames {
        let (a, b) = (was[i].at(f as f64), was[j].at(f as f64));
        let straight = a[0] == a[2] && b[0] == b[1];
        let (q, r, s) = (mix(a[0], a[2], t), mix(a[2], b[1], t), mix(b[1], b[0], t));
        let (u, v) = (mix(q, r, t), mix(r, s, t));
        let p = if straight { mix(a[0], b[0], t) } else { mix(u, v, t) };
        let h = |q: P, p: P| if straight { [0.0; 2] } else { [q[0] - p[0], q[1] - p[1]] };
        let (hi, ho) = (h(u, p), h(v, p));
        for (n, v) in new.params_mut().into_iter().zip([p[0], p[1], hi[0], hi[1], ho[0], ho[1]]) {
            put(n, f, v, key);
        }
        if !straight {
            let (o, e) = (h(q, a[0]), h(s, b[0]));
            put(&mut nodes[i].ox, f, o[0], key);
            put(&mut nodes[i].oy, f, o[1], key);
            put(&mut nodes[j].ix, f, e[0], key);
            put(&mut nodes[j].iy, f, e[1], key);
        }
    }
    nodes.insert(i + 1, new);
}

/// Make a point a corner, or let the line bend through it.
pub fn bend(nodes: &mut [Node], closed: bool, i: usize, smooth: bool, now: i64) {
    let n = nodes.len();
    let (frames, key) = moments(nodes, now);
    let was = nodes.to_vec();
    for f in frames {
        let at = |i: usize| was[i].at(f as f64)[0];
        let p = at(i);
        let prev = if i > 0 { at(i - 1) } else if closed { at(n - 1) } else { p };
        let next = if i + 1 < n { at(i + 1) } else if closed { at(0) } else { p };
        let l = dist(prev, next).max(1e-3);
        let u = if smooth { [(next[0] - prev[0]) / l, (next[1] - prev[1]) / l] } else { [0.0; 2] };
        let (a, b) = (dist(prev, p) / 3.0, dist(p, next) / 3.0);
        let v = [-u[0] * a, -u[1] * a, u[0] * b, u[1] * b];
        for (h, v) in nodes[i].params_mut().into_iter().skip(2).zip(v) {
            put(h, f, v, key);
        }
    }
}

/// A ring or coil around the origin.
pub fn around_axis(radius: f32, length: f32, turns: f32, tilt: f32, angle: f32, spin: f32) -> Course {
    let (st, ct) = tilt.to_radians().sin_cos();
    let (sa, ca) = angle.to_radians().sin_cos();
    let turns = turns.clamp(-100.0, 100.0);
    let n = ((turns.abs() * 96.0).ceil() as usize).clamp(2, 9600);
    let point = |i: usize| {
        let t = i as f32 / n as f32;
        let (s, c) = (TAU * turns * t + spin.to_radians()).sin_cos();
        let (x, y) = (radius * c, (t - 0.5) * length * ct + radius * s * st);
        Pt { p: [x * ca - y * sa, x * sa + y * ca], z: s }
    };
    let ring = length == 0.0 && turns != 0.0 && turns.fract() == 0.0;
    Course::new(vec![(0..=n).map(point).collect()], ring)
}

/// The outlines of what can be seen of a picture, `gap` picture pixels away, around its middle.
pub fn trace(img: &Img, gap: f32) -> Vec<Vec<P>> {
    let pad = gap.ceil() as usize + 3;
    let (w, h) = (img.w + 2 * pad, img.h + 2 * pad);
    let mut f = vec![0f32; w * h];
    for y in 0..img.h {
        for x in 0..img.w {
            f[(y + pad) * w + x + pad] = img.px[(y * img.w + x) * 4 + 3] as f32 / 255.0;
        }
    }
    let mut level = 0.5;
    if gap > 0.25 {
        far(&mut f, w, h);
        f.iter_mut().for_each(|v| *v = -*v);
        level = -gap;
    }
    // March along the border between low and high, with the high side on one hand.
    let at = |x: usize, y: usize| f[y * w + x];
    let mut next: HashMap<usize, (usize, P)> = HashMap::new();
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let v = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
            let on = v.map(|v| v > level);
            let n = on.iter().filter(|b| **b).count();
            if n == 0 || n == 4 {
                continue;
            }
            // Edges: top, right, bottom, left.
            let id = [2 * (y * w + x), 2 * (y * w + x + 1) + 1, 2 * ((y + 1) * w + x), 2 * (y * w + x) + 1];
            let cross = |i: usize| {
                let c = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
                let (a, b) = (v[i], v[(i + 1) % 4]);
                let q = mix(c[i], c[(i + 1) % 4], ((level - a) / (b - a)).clamp(0.0, 1.0));
                [q[0] + x as f32 + 0.5 - w as f32 / 2.0, q[1] + y as f32 + 0.5 - h as f32 / 2.0]
            };
            // Leave a high stretch of the cell's border and come back to where it began.
            for i in 0..4 {
                if on[i] && !on[(i + 1) % 4] {
                    let mut j = i;
                    while on[(j + 3) % 4] {
                        j = (j + 3) % 4;
                    }
                    let back = (j + 3) % 4;
                    next.insert(id[back], (id[i], cross(back)));
                }
            }
        }
    }
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut out: Vec<Vec<P>> = vec![];
    for s in starts {
        let mut line = vec![];
        let mut e = s;
        while let Some((n, p)) = next.remove(&e) {
            line.push(p);
            e = n;
        }
        // Clockwise around the outside, so that text reads from left to right on top.
        line.reverse();
        let area: f32 = (0..line.len()).map(|i| (line[i], line[(i + 1) % line.len()])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f32>() / 2.0;
        // Holes are followed only by a line right at the edge.
        if line.len() < 8 || area.abs() < 6.0 || (gap > 0.25 && area < 0.0) {
            continue;
        }
        // Even out the steps of the pixels, and start at the top left.
        for _ in 0..2 {
            let n = line.len();
            line = (0..n).map(|i| [0, 1].map(|c| (line[(i + n - 1) % n][c] + 2.0 * line[i][c] + line[(i + 1) % n][c]) / 4.0)).collect();
        }
        let first = (0..line.len()).min_by(|a, b| (line[*a][0] + line[*a][1]).total_cmp(&(line[*b][0] + line[*b][1]))).unwrap();
        line.rotate_left(first);
        out.push(line);
    }
    let left = |l: &Vec<P>| l.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    out.sort_by(|a, b| left(a).total_cmp(&left(b)));
    out
}

/// Replace coverage by the distance to the covered part (Felzenszwalb and Huttenlocher).
fn far(f: &mut [f32], w: usize, h: usize) {
    const NONE: f32 = 1e12;
    // A partly covered pixel is that much nearer.
    f.iter_mut().for_each(|v| *v = if *v > 0.02 { (1.0 - *v) * (1.0 - *v) } else { NONE });
    let line = |f: &mut [f32]| {
        let n = f.len();
        let (mut v, mut z) = (vec![0usize; n], vec![0f32; n + 1]);
        let mut k = 0;
        (z[0], z[1]) = (f32::MIN, f32::MAX);
        let g = f.to_vec();
        for q in 1..n {
            let meet = |p: usize| ((g[q] as f64 + (q * q) as f64 - g[p] as f64 - (p * p) as f64) / (2 * (q - p)) as f64) as f32;
            let mut s = meet(v[k]);
            while s <= z[k] && k > 0 {
                k -= 1;
                s = meet(v[k]);
            }
            k += 1;
            (v[k], z[k], z[k + 1]) = (q, s, f32::MAX);
        }
        k = 0;
        for (q, o) in f.iter_mut().enumerate() {
            while z[k + 1] < q as f32 {
                k += 1;
            }
            let d = q as f32 - v[k] as f32;
            *o = d * d + g[v[k]];
        }
    };
    f.par_chunks_mut(w).for_each(line);
    let mut t: Vec<f32> = (0..w * h).into_par_iter().map(|i| f[(i % h) * w + i / h]).collect();
    t.par_chunks_mut(h).for_each(line);
    f.par_iter_mut().enumerate().for_each(|(i, v)| *v = t[(i % w) * h + i / w].sqrt());
}

// ------------------------------------------------------------------- drawing

/// Which half of a ring to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    All,
    Behind,
    Front,
}
impl Part {
    fn has(self, z: f32) -> bool {
        match self {
            Part::All => true,
            Part::Behind => z < 0.0,
            Part::Front => z >= 0.0,
        }
    }
}

/// A picture for one thing on the path.
#[derive(Clone)]
pub struct Sprite {
    pub img: Arc<Pixmap>,
    /// Picture pixels per project pixel at full size.
    pub k: f32,
    /// Middle of the picture from the point on the path.
    pub off: P,
    /// Where a letter belongs in its text, and the length of the text.
    pub along: Option<(f32, f32)>,
}

struct Placed {
    sprite: Sprite,
    at: P,
    turn: f32,
    scale: f32,
    opacity: f32,
    z: f32,
}

/// What time it is for a path clip.
#[derive(Clone, Copy)]
pub struct When {
    pub local: f64,
    pub dur: i64,
    pub fps: f64,
}

/// How far things are from their place: opacity, size, turn, lift and slide in sizes.
fn show(kind: ShowKind, p: f32) -> (f32, f32, f32, f32, f32) {
    let e = 1.0 - (1.0 - p).powi(3);
    match kind {
        _ if p >= 1.0 => (1.0, 1.0, 0.0, 0.0, 0.0),
        ShowKind::Fade => (p, 1.0, 0.0, 0.0, 0.0),
        ShowKind::Pop => {
            let q = p - 1.0;
            ((p * 4.0).min(1.0), (1.0 + 2.7 * q * q * q + 1.7 * q * q).max(0.0), 0.0, 0.0, 0.0)
        }
        ShowKind::Grow => (1.0, e, 0.0, 0.0, 0.0),
        ShowKind::Spin => (1.0, e, (e - 1.0) * 270.0, 0.0, 0.0),
        ShowKind::Fly => (p, 1.0, 0.0, (1.0 - e) * 3.0, 0.0),
        ShowKind::Slide => (p, 1.0, 0.0, 0.0, (e - 1.0) * 3.0),
    }
}

fn spread(e: &Element, sprites: &[Sprite], course: &Course, s: &PathProps, t: When, out: &mut Vec<Placed>) {
    let text = matches!(e.what, What::Text(_));
    let n = if text { sprites.len() } else { e.count.clamp(1, 500) as usize };
    if n == 0 || sprites.is_empty() || course.total <= 0.0 {
        return;
    }
    let pct = |p: &Param| p.at(t.local) / 100.0;
    let secs = (t.local / t.fps) as f32;
    let (from, to) = (pct(&e.from), pct(&e.to));
    let travel = pct(&e.shift) + e.speed / 100.0 * ((t.local + s.phase as f64) / t.fps) as f32;
    let round = course.closed && (to - from).abs() > 0.9999;
    let size = e.size.at(t.local).max(0.0);
    let full = size / e.size.max().max(1e-3);
    // However many there are, half of the clip is enough for all of them to come or go.
    let long = (t.dur as f64 / t.fps) as f32;
    let gap = |a: &Show| a.gap.min((long * 0.5 - a.secs).max(0.0) / a.order.last(n).max(1.0));
    let (first, last, moved) = (pct(&s.start), pct(&s.end), pct(&s.offset));
    for i in 0..n {
        let sprite = &sprites[i % sprites.len()];
        let mut at = match sprite.along {
            Some((x, _)) => from + x * full / course.total,
            None if round => from + (to - from) * i as f32 / n as f32,
            None if n == 1 => from,
            None => from + (to - from) * i as f32 / (n - 1) as f32,
        } + travel;
        if course.closed || e.speed != 0.0 {
            // Exactly the end of an open line is not its start.
            if !(0.0..=1.0).contains(&at) {
                at = at.rem_euclid(1.0);
            }
        } else if !(-1e-4..=1.0001).contains(&at) {
            continue;
        }
        let (mut opacity, mut scale, mut turn, mut lift, mut slide) = (1.0f32, full, 0.0, 0.0, 0.0);
        let mut apply = |kind: ShowKind, p: f32| {
            let v = show(kind, p.clamp(0.0, 1.0));
            opacity *= v.0;
            scale *= v.1;
            turn += v.2;
            lift += v.3;
            slide += v.4;
        };
        let mut gone = false;
        if e.with_line {
            // Over the length of about one thing, once the line is there.
            let q = if course.closed { (at - moved).rem_euclid(1.0) } else { at - moved };
            let reach = (size * 1.5 / course.total).max(1e-4);
            let (p, q) = ((last - q) / reach + f32::from(last >= 1.0), (q - first) / reach + f32::from(first <= 0.0));
            gone = p <= 0.0 || q <= 0.0;
            apply(e.show_in.map_or(ShowKind::Pop, |s| s.kind), p);
            apply(e.show_out.map_or(ShowKind::Pop, |s| s.kind), q);
        } else {
            if let Some(a) = e.show_in {
                let p = (secs - a.order.turn(i, n) * gap(&a) + 0.5 / t.fps as f32) / a.secs.max(0.01);
                gone |= p <= 0.0;
                apply(a.kind, p);
            }
            if let Some(a) = e.show_out {
                let left = long - secs - 0.5 / t.fps as f32;
                let p = (left - (a.order.last(n) - a.order.turn(i, n)) * gap(&a)) / a.secs.max(0.01);
                gone |= p <= 0.0;
                apply(a.kind, p);
            }
        }
        let along = at * course.total + slide * size;
        let along = if course.closed { along.rem_euclid(course.total) } else { along };
        let Some((q, dir)) = course.at(along).filter(|_| !gone) else { continue };
        let side = e.side.at(t.local) + lift * size;
        let back = s.depth.clamp(0.0, 100.0) / 100.0;
        let turn = turn.to_radians() + e.angle.at(t.local).to_radians() + if e.turn { dir } else { 0.0 };
        out.push(Placed {
            sprite: sprite.clone(),
            at: [q.p[0] + dir.sin() * side, q.p[1] - dir.cos() * side],
            turn,
            scale: scale * (1.0 + 0.5 * back * q.z),
            opacity: opacity * (1.0 + 0.6 * back * q.z.min(0.0)) * if text { 1.0 } else { e.color[3] as f32 / 255.0 },
            z: q.z,
        });
    }
}

fn line(v: &[Pt], closed: bool, k: f32, o: P) -> Option<tiny_skia::Path> {
    let mut b = PathBuilder::new();
    for (i, q) in v.iter().enumerate() {
        let (x, y) = (q.p[0] * k - o[0], q.p[1] * k - o[1]);
        if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) }
    }
    if closed {
        b.close();
    }
    b.finish()
}

/// Split where the line passes from the front to the back.
fn halves(v: Vec<Pt>) -> Vec<Vec<Pt>> {
    let mut out: Vec<Vec<Pt>> = vec![];
    for q in v {
        match out.last_mut() {
            Some(l) if (l.last().unwrap().z < 0.0) == (q.z < 0.0) => l.push(q),
            Some(l) => {
                // Both sides reach the same point.
                let a = *l.last().unwrap();
                l.push(Pt { p: q.p, z: a.z });
                out.push(vec![q]);
            }
            None => out.push(vec![q]),
        }
    }
    out.retain(|l| l.len() > 1);
    out
}

/// A finished picture: the middle of it, in project pixels, and its empty border in picture pixels.
pub struct Painted {
    pub img: Arc<Img>,
    pub middle: P,
    pub margin: P,
    pub k: f32,
}

/// Draw a path at `k` picture pixels per project pixel. `sprites` has the pictures for each element.
pub fn paint(s: &PathProps, course: &Course, sprites: &[Vec<Sprite>], t: When, k: f32, part: Part) -> Option<Painted> {
    let mut things = vec![];
    for (e, v) in s.elements.iter().zip(sprites) {
        spread(e, v, course, s, t, &mut things);
    }
    let width = s.width.at(t.local).max(0.0);
    let pct = |p: &Param| p.at(t.local) / 100.0;
    let (mut lines, mut whole) = (vec![], false);
    if s.line && width > 0.0 {
        (lines, whole) = course.part(pct(&s.start), pct(&s.end), pct(&s.offset));
    }
    // The size does not depend on how much is drawn, so nothing trembles.
    let mut b = course.bounds();
    let reach = width * if s.start_tip == Tip::None && s.end_tip == Tip::None { 0.5 } else { 3.6 };
    if let Some([lo, hi]) = &mut b {
        for i in 0..2 {
            lo[i] -= reach;
            hi[i] += reach;
        }
    }
    let own = b?;
    for a in &things {
        let r = a.sprite.off[0].hypot(a.sprite.off[1]) + (a.sprite.img.width() as f32).hypot(a.sprite.img.height() as f32) / 2.0 / a.sprite.k;
        grow(&mut b, a.at, r * a.scale);
    }
    let [lo, hi] = b?;
    let k = k.min(4096.0 / (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1.0));
    // Whole pixels, so that the picture stands still while things on it come and go.
    let o = lo.map(|v| (v * k).floor() - 2.0);
    let (w, h) = (((hi[0] * k).ceil() - o[0]) as u32 + 2, ((hi[1] * k).ceil() - o[1]) as u32 + 2);
    let middle = [(o[0] + w as f32 / 2.0) / k, (o[1] + h as f32 / 2.0) / k];
    let mut map = Pixmap::new(w, h)?;

    let ring = matches!(s.route, Route::Axis { .. });
    let dim = |z: f32| if ring && z < 0.0 { 1.0 - 0.6 * s.depth.clamp(0.0, 100.0) / 100.0 } else { 1.0 };
    let shader = |a: f32| -> Shader<'static> {
        let c = |c: [u8; 4]| {
            let mut c = Color::from_rgba8(c[0], c[1], c[2], c[3]);
            c.apply_opacity(a);
            c
        };
        if !s.gradient {
            return Shader::SolidColor(c(s.color));
        }
        let to = |p: P| Point::from_xy(p[0] * k - o[0], p[1] * k - o[1]);
        let stops = vec![GradientStop::new(0.0, c(s.color)), GradientStop::new(1.0, c(s.color2))];
        LinearGradient::new(to(own[0]), to([own[1][0], own[1][1].max(own[0][1] + 0.01)]), stops, SpreadMode::Pad, Transform::identity())
            .unwrap_or(Shader::SolidColor(c(s.color)))
    };
    let dash = (s.dash > 0.0).then(|| StrokeDash::new(vec![s.dash * k, s.dash * k * 0.7 + width * k], 0.0)).flatten();
    let stroke = Stroke { width: width * k, line_cap: LineCap::Round, line_join: LineJoin::Round, miter_limit: 4.0, dash };
    let ends = lines.first().and_then(|l| Some((*l.first()?, *l.get(1)?))).zip(lines.last().and_then(|l| Some((*l.last()?, *l.get(l.len() - 2)?))));
    let mut runs: Vec<(Vec<Pt>, bool)> = vec![];
    for l in lines {
        if ring { runs.extend(halves(l).into_iter().map(|l| (l, false))) } else { runs.push((l, whole)) }
    }
    things.sort_by(|a, b| a.z.total_cmp(&b.z));
    for back in [true, false] {
        if !part.has(if back { -1.0 } else { 1.0 }) {
            continue;
        }
        for (l, closed) in runs.iter().filter(|r| (r.0[0].z < 0.0) == back) {
            if let Some(p) = line(l, *closed, k, o) {
                let paint = Paint { shader: shader(dim(l[0].z)), ..Default::default() };
                map.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        if let Some((a, b)) = ends.filter(|_| !whole) {
            for ((q, before), tip) in [(a, s.start_tip), (b, s.end_tip)] {
                if (q.z < 0.0) != back || tip == Tip::None {
                    continue;
                }
                let d = dist(before.p, q.p).max(1e-6);
                let u = [(q.p[0] - before.p[0]) / d, (q.p[1] - before.p[1]) / d];
                let mut b = PathBuilder::new();
                let at = |along: f32, side: f32| {
                    let m = |c: usize, n: f32| (q.p[c] + (u[c] * along + n * side) * width) * k - o[c];
                    (m(0, -u[1]), m(1, u[0]))
                };
                if tip == Tip::Dot {
                    let c = at(0.0, 0.0);
                    b.push_circle(c.0, c.1, width * 1.6 * k);
                } else {
                    let v = [at(3.2, 0.0), at(-0.4, 1.9), at(-0.4, -1.9)];
                    b.move_to(v[0].0, v[0].1);
                    b.line_to(v[1].0, v[1].1);
                    b.line_to(v[2].0, v[2].1);
                    b.close();
                }
                if let Some(p) = b.finish() {
                    let paint = Paint { shader: shader(dim(q.z)), ..Default::default() };
                    map.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        for a in things.iter().filter(|a| (a.z < 0.0) == back && a.scale > 1e-4) {
            let m = &a.sprite.img;
            let f = a.scale * k / a.sprite.k;
            let t = Transform::from_translate(a.sprite.off[0] * a.sprite.k - m.width() as f32 / 2.0, a.sprite.off[1] * a.sprite.k - m.height() as f32 / 2.0)
                .post_scale(f, f)
                .post_rotate(a.turn.to_degrees())
                .post_translate(a.at[0] * k - o[0], a.at[1] * k - o[1]);
            let p = PixmapPaint { opacity: a.opacity.clamp(0.0, 1.0), quality: FilterQuality::Bilinear, ..Default::default() };
            map.draw_pixmap(0, 0, m.as_ref().as_ref(), &p, t, None);
        }
    }
    let mut px = map.take();
    px.par_chunks_mut(4 * w as usize).for_each(|r| {
        for p in r.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a > 0 && a < 255 {
                (0..3).for_each(|i| p[i] = ((p[i] as u32 * 255 + a / 2) / a).min(255) as u8);
            }
        }
    });
    let img = Arc::new(Img { w: w as usize, h: h as usize, px, alpha: true, yuv: None });
    Some(Painted { img, middle, margin: [2.0, 2.0], k })
}

/// A picture with premultiplied colours, at most `most` pixels large.
pub fn pixmap(i: &Img, most: f32) -> Option<Arc<Pixmap>> {
    // Whole steps, averaged: enough for the drawing to do the rest.
    let n = ((i.w.max(i.h) as f32 / most.max(1.0)).floor() as usize).max(1);
    let (w, h) = ((i.w / n).max(1), (i.h / n).max(1));
    let mut m = Pixmap::new(w as u32, h as u32)?;
    m.data_mut().par_chunks_mut(w * 4).enumerate().for_each(|(y, r)| {
        for (x, o) in r.chunks_exact_mut(4).enumerate() {
            let mut s = [0u32; 4];
            let mut c = 0;
            for v in y * n..((y + 1) * n).min(i.h) {
                for u in x * n..((x + 1) * n).min(i.w) {
                    let p = &i.px[(v * i.w + u) * 4..][..4];
                    let a = if i.alpha { p[3] as u32 } else { 255 };
                    (0..3).for_each(|j| s[j] += p[j] as u32 * a / 255);
                    s[3] += a;
                    c += 1;
                }
            }
            (0..4).for_each(|j| o[j] = (s[j] / c.max(1)) as u8);
        }
    });
    Some(Arc::new(m))
}

/// A clip that moves along a path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Follow {
    pub path: Id,
    /// Percent of the way.
    pub at: Param,
    pub turn: bool,
}

/// Change which clips others belong to, after copies got new numbers.
pub fn rename(c: &mut Clip, ids: &HashMap<Id, Id>) {
    let new = |i: &mut Id| {
        if let Some(n) = ids.get(i) {
            *i = *n;
        }
    };
    if let Some(f) = &mut c.follow {
        new(&mut f.path);
    }
    if let crate::model::ClipKind::Path(p) = &mut c.kind {
        if let Some(t) = p.target_mut() {
            new(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_cuts() {
        let Route::Drawn { nodes, closed } = Preset::Circle.route(1080) else { panic!() };
        let c = drawn(&nodes, closed, 0.0);
        assert!((c.total - TAU * 300.0).abs() < 3.0, "{}", c.total);
        // A quarter further is the right side, going down.
        let (q, dir) = c.at(c.total / 4.0).unwrap();
        assert!(dist(q.p, [300.0, 0.0]) < 1.0 && (dir - PI / 2.0).abs() < 0.05, "{q:?} {dir}");
        let len = |v: &[Vec<Pt>]| v.iter().flat_map(|l| l.windows(2)).map(|q| dist(q[0].p, q[1].p)).sum::<f32>() / c.total;
        for (s, e, o) in [(0.0, 0.5, 0.0), (0.2, 0.6, 0.7), (0.0, 0.5, -0.25), (0.0, 0.3, 5.9)] {
            let (v, whole) = c.part(s, e, o);
            assert!(!whole && (len(&v) - (e - s)).abs() < 0.001 && v.len() == 1, "{s} {e} {o}");
        }
        assert!(c.part(0.0, 1.0, 0.3).1 && c.part(0.5, 0.5, 0.0).0.is_empty());
        for p in Preset::ALL {
            let Route::Drawn { nodes, closed } = p.route(1080) else { panic!() };
            assert!(drawn(&nodes, closed, 0.0).total > 500.0, "{p:?}");
        }
    }

    #[test]
    fn new_points_leave_the_line_alone() {
        let Route::Drawn { mut nodes, closed } = Preset::Circle.route(1080) else { panic!() };
        // Also while it changes over time.
        nodes.iter_mut().flat_map(Node::params_mut).for_each(|p| p.toggle_key(0));
        nodes[1].x.set_key(30, 500.0);
        nodes.iter_mut().flat_map(Node::params_mut).for_each(|p| (p.key_at(30).is_none()).then(|| p.toggle_key(30)).unwrap_or(()));
        let old: Vec<Course> = [0.0, 30.0].map(|f| drawn(&nodes, closed, f)).into();
        insert(&mut nodes, 3, 0.3, 0);
        insert(&mut nodes, 0, 0.5, 0);
        assert_eq!(nodes.len(), 6);
        for (f, o) in [0.0, 30.0].into_iter().zip(old) {
            assert!((drawn(&nodes, closed, f).total - o.total).abs() < 1.0);
        }
        bend(&mut nodes, closed, 2, false, 0);
        assert!(nodes[2].is_corner(0.0) && nodes[2].is_corner(30.0));
        bend(&mut nodes, closed, 2, true, 0);
        assert!(!nodes[2].is_corner(12.0));
    }

    #[test]
    fn traces_keep_their_distance() {
        let (w, h) = (200, 120);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let d = (x as f32 + 0.5 - 60.0).hypot(y as f32 + 0.5 - 60.0);
                let ring = (30.0 - d + 0.5).clamp(0.0, 1.0) * (d - 15.0 + 0.5).clamp(0.0, 1.0);
                let box_ = f32::from((140..180).contains(&x) && (40..80).contains(&y));
                px[(y * w + x) * 4 + 3] = (ring.max(box_) * 255.0) as u8;
            }
        }
        let i = Img { w, h, px, alpha: true, yuv: None };
        // The ring has an edge outside and inside.
        let t = trace(&i, 0.0);
        assert_eq!(t.len(), 3);
        for gap in [0.0, 10.0, 24.0] {
            let t = trace(&i, gap);
            for p in &t[0] {
                let d = (p[0] + 40.0).hypot(p[1]);
                assert!((d - 30.0 - gap).abs() < 0.8, "{d} for {gap}");
            }
            assert_eq!(t.len(), if gap == 0.0 { 3 } else { 2 });
        }
        assert_eq!(trace(&i, 30.0).len(), 1, "they grow together");
    }

    #[test]
    fn rings_go_around() {
        let c = around_axis(100.0, 0.0, 1.0, 20.0, 0.0, 0.0);
        assert!(c.closed);
        let front = c.pieces[0].0.iter().filter(|p| p.z > 0.05).collect::<Vec<_>>();
        assert!(front.iter().all(|p| p.p[1] > 0.0), "the front is lower, seen from above");
        assert!(!around_axis(100.0, 300.0, 3.0, 20.0, 0.0, 0.0).closed);
        // A lying axis: the ring stands upright.
        let b = around_axis(100.0, 0.0, 1.0, 0.0, 90.0, 0.0).bounds().unwrap();
        assert!(b[1][0] < 0.1 && b[1][1] > 99.0, "{b:?}");
    }

    #[test]
    fn traced_lines_become_points() {
        let c = around_axis(200.0, 0.0, 1.0, 90.0, 0.0, 0.0);
        let n = c.to_nodes();
        assert!((6..=12).contains(&n.len()), "{}", n.len());
        let d = drawn(&n, true, 0.0);
        assert!((d.total - c.total).abs() < 6.0, "{} {}", d.total, c.total);
    }

    #[test]
    fn every_order_has_its_turn() {
        for o in Order::ALL {
            let mut v: Vec<f32> = (0..7).map(|i| o.turn(i, 7)).collect();
            v.sort_by(f32::total_cmp);
            assert!(v[0] == 0.0 && *v.last().unwrap() == o.last(7), "{o:?} {v:?}");
        }
        for k in ShowKind::ALL {
            let v = show(k, 0.999);
            assert!((v.0 - 1.0).abs() < 0.01 && (v.1 - 1.0).abs() < 0.01 && v.2.abs() < 1.0 && v.3.abs() < 0.01 && v.4.abs() < 0.01, "{k:?}");
        }
    }
}
