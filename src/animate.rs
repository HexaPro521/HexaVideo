//! Ready-made animations: how a clip appears, leaves, and moves in between.
//! They come on top of the clip's own position, keyframes and transitions.

use crate::model::{Clip, ClipKind};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

/// Ways to appear. Leaving is the same thing backwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MoveKind {
    Fade,
    Rise,
    Left,
    Right,
    Top,
    Bottom,
    Grow,
    Settle,
    Pop,
    Bounce,
    Spin,
    Flip,
    Focus,
    Wipe,
    Typewriter,
}

impl MoveKind {
    pub const ALL: [MoveKind; 15] = {
        use MoveKind::*;
        [Fade, Rise, Left, Right, Top, Bottom, Grow, Settle, Pop, Bounce, Spin, Flip, Focus, Wipe, Typewriter]
    };

    pub fn label(self, leaving: bool) -> &'static str {
        use MoveKind::*;
        let (a, b) = match self {
            Fade => ("Fade in", "Fade out"),
            Rise => ("Rise", "Sink"),
            Left => ("From the left", "To the left"),
            Right => ("From the right", "To the right"),
            Top => ("From the top", "To the top"),
            Bottom => ("From the bottom", "To the bottom"),
            Grow => ("Grow", "Shrink"),
            Settle => ("Settle", "Fly past"),
            Pop => ("Pop up", "Pop away"),
            Bounce => ("Drop and bounce", "Bounce away"),
            Spin => ("Spin in", "Spin out"),
            Flip => ("Flip in", "Flip out"),
            Focus => ("Focus", "Blur away"),
            Wipe => ("Wipe in", "Wipe out"),
            Typewriter => ("Typewriter", "Erase text"),
        };
        if leaving { b } else { a }
    }

    pub fn seconds(self) -> f64 {
        match self {
            MoveKind::Typewriter => 1.5,
            MoveKind::Bounce => 1.0,
            _ => 0.6,
        }
    }
}

/// What a clip does all the time it is on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopKind {
    ZoomIn,
    ZoomOut,
    Pulse,
    Float,
    Sway,
    Shake,
    Spin,
    Blink,
}

impl LoopKind {
    pub const ALL: [LoopKind; 8] = {
        use LoopKind::*;
        [ZoomIn, ZoomOut, Pulse, Float, Sway, Shake, Spin, Blink]
    };

    pub fn label(self) -> &'static str {
        use LoopKind::*;
        match self {
            ZoomIn => "Slow zoom in",
            ZoomOut => "Slow zoom out",
            Pulse => "Pulse",
            Float => "Float",
            Sway => "Sway",
            Shake => "Shake",
            Spin => "Keep spinning",
            Blink => "Blink",
        }
    }

    /// Runs once over the clip instead of repeating.
    pub fn once(self) -> bool {
        matches!(self, LoopKind::ZoomIn | LoopKind::ZoomOut)
    }

    /// Length of one round.
    pub fn seconds(self) -> f64 {
        match self {
            LoopKind::Pulse | LoopKind::Blink => 1.2,
            LoopKind::Shake => 0.5,
            LoopKind::Spin => 4.0,
            _ => 3.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub kind: MoveKind,
    pub dur: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Loop {
    pub kind: LoopKind,
    /// Frames for one round.
    pub dur: i64,
    /// Frames already done when the clip starts, so that cuts don't show.
    #[serde(default)]
    pub phase: i64,
}

/// Any of them, as picked from the library.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    In(MoveKind),
    Out(MoveKind),
    Loop(LoopKind),
}

impl Pick {
    pub fn label(self) -> &'static str {
        match self {
            Pick::In(k) => k.label(false),
            Pick::Out(k) => k.label(true),
            Pick::Loop(k) => k.label(),
        }
    }

    pub fn put(self, c: &mut Clip, fps: f64) {
        // Leave time to look at the clip.
        let frames = |s: f64| ((s * fps).round() as i64).min(c.dur / 2).max(1);
        match self {
            Pick::In(kind) => c.anim_in = Some(Move { kind, dur: frames(kind.seconds()) }),
            Pick::Out(kind) => c.anim_out = Some(Move { kind, dur: frames(kind.seconds()) }),
            Pick::Loop(kind) => {
                let dur = if kind.once() { c.dur } else { ((kind.seconds() * fps).round() as i64).max(2) };
                c.anim_loop = Some(Loop { kind, dur, phase: 0 });
            }
        }
        c.clamp_edges();
    }
}

/// How a layer differs from its usual self.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub opacity: f32,
    /// Fraction of the frame.
    pub shift: [f32; 2],
    pub zoom: f32,
    /// Width, as a fraction.
    pub squash: f32,
    /// Degrees.
    pub turn: f32,
    /// Radius as a fraction of the frame width.
    pub blur: f32,
    /// Visible part, from the left.
    pub shown: f32,
    /// Part of the letters.
    pub letters: f32,
}

pub const STILL: Motion =
    Motion { opacity: 1.0, shift: [0.0; 2], zoom: 1.0, squash: 1.0, turn: 0.0, blur: 0.0, shown: 1.0, letters: 1.0 };

impl Motion {
    fn and(self, o: Motion) -> Motion {
        Motion {
            opacity: self.opacity * o.opacity,
            shift: [self.shift[0] + o.shift[0], self.shift[1] + o.shift[1]],
            zoom: self.zoom * o.zoom,
            squash: self.squash * o.squash,
            turn: self.turn + o.turn,
            blur: self.blur.max(o.blur),
            shown: self.shown.min(o.shown),
            letters: self.letters.min(o.letters),
        }
    }
}

fn bounce(p: f32) -> f32 {
    let (n, d) = (7.5625, 2.75);
    let f = |p: f32, rest: f32| n * p * p + rest;
    if p < 1.0 / d {
        f(p, 0.0)
    } else if p < 2.0 / d {
        f(p - 1.5 / d, 0.75)
    } else if p < 2.5 / d {
        f(p - 2.25 / d, 0.9375)
    } else {
        f(p - 2.625 / d, 0.984375)
    }
}

/// From absent (`p` = 0) to in place (`p` = 1).
pub fn moving(kind: MoveKind, p: f32, text: bool) -> Motion {
    use MoveKind::*;
    let p = p.clamp(0.0, 1.0);
    if p >= 1.0 {
        return STILL;
    }
    // Quick at first, then gently into place.
    let left = (1.0 - p).powi(3);
    let soon = (p * 2.5).min(1.0);
    let m = STILL;
    match kind {
        Fade => Motion { opacity: p, ..m },
        Rise => Motion { opacity: soon, shift: [0.0, 0.12 * left], ..m },
        Left => Motion { shift: [-left, 0.0], ..m },
        Right => Motion { shift: [left, 0.0], ..m },
        Top => Motion { shift: [0.0, -left], ..m },
        Bottom => Motion { shift: [0.0, left], ..m },
        Grow => Motion { zoom: 1.0 - left, opacity: soon, ..m },
        Settle => Motion { zoom: 1.0 + 0.8 * left, opacity: soon, ..m },
        Pop => {
            // Overshoots by a tenth.
            let q = p - 1.0;
            Motion { zoom: (1.0 + 2.70158 * q * q * q + 1.70158 * q * q).max(0.0), opacity: (p * 5.0).min(1.0), ..m }
        }
        Bounce => Motion { shift: [0.0, bounce(p) - 1.0], ..m },
        Spin => Motion { zoom: 1.0 - left, turn: -360.0 * left, opacity: soon, ..m },
        Flip => Motion { squash: (left * PI / 2.0).cos(), opacity: soon, ..m },
        Focus => Motion { blur: 0.05 * left, opacity: soon, ..m },
        Typewriter if text => Motion { letters: p, ..m },
        Wipe | Typewriter => Motion { shown: 1.0 - left, ..m },
    }
}

/// `t` counts rounds.
pub fn looping(kind: LoopKind, t: f32) -> Motion {
    use LoopKind::*;
    let wave = |n: f32| (TAU * n * t).sin();
    let m = STILL;
    match kind {
        ZoomIn => Motion { zoom: 1.0 + 0.2 * t.clamp(0.0, 1.0), ..m },
        ZoomOut => Motion { zoom: 1.2 - 0.2 * t.clamp(0.0, 1.0), ..m },
        Pulse => Motion { zoom: 1.0 + 0.04 * (1.0 - (TAU * t).cos()), ..m },
        Float => Motion { shift: [0.0, -0.02 * wave(1.0)], ..m },
        Sway => Motion { turn: 5.0 * wave(1.0), ..m },
        Shake => Motion {
            shift: [0.005 * (wave(3.0) + 0.6 * wave(7.0)), 0.007 * (wave(5.0) - 0.6 * wave(2.0))],
            turn: 0.6 * wave(4.0),
            ..m
        },
        Spin => Motion { turn: 360.0 * t.rem_euclid(1.0), ..m },
        Blink => Motion { opacity: 0.5 + 0.5 * (TAU * t).cos(), ..m },
    }
}

/// Everything a clip does at `local` frames after its start.
pub fn motion(c: &Clip, local: f64) -> Motion {
    let text = matches!(c.kind, ClipKind::Text(_));
    let mut m = STILL;
    if let Some(a) = c.anim_in {
        m = m.and(moving(a.kind, ((local + 0.5) / a.dur as f64) as f32, text));
    }
    if let Some(a) = c.anim_out {
        m = m.and(moving(a.kind, ((c.dur as f64 - local - 0.5) / a.dur as f64) as f32, text));
    }
    if let Some(a) = c.anim_loop {
        m = m.and(looping(a.kind, ((local + a.phase as f64) / a.dur as f64) as f32));
    }
    m
}

/// The most a clip is enlarged for longer than a moment; pictures are fetched
/// at the size this needs.
pub fn peak_zoom(c: &Clip) -> f32 {
    match c.anim_loop.map(|a| a.kind) {
        Some(LoopKind::ZoomIn | LoopKind::ZoomOut) => 1.2,
        Some(LoopKind::Pulse) => 1.08,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_end_in_place_without_a_jump() {
        for k in MoveKind::ALL {
            for text in [false, true] {
                assert_eq!(moving(k, 1.0, text), STILL);
                let m = moving(k, 0.999, text);
                let far = [m.opacity - 1.0, m.shift[0], m.shift[1], m.zoom - 1.0, m.squash - 1.0, m.turn / 360.0, m.blur];
                assert!(far.iter().all(|v| v.abs() < 0.01) && m.shown > 0.99 && m.letters > 0.99, "{k:?} {m:?}");
                // Hardly anything to see at the start.
                let m = moving(k, 0.0, text);
                let gone = m.opacity * m.zoom * m.squash * m.shown * m.letters < 1e-3;
                assert!(gone || m.shift.iter().any(|v| v.abs() >= 1.0), "{k:?} {m:?}");
            }
        }
        for k in LoopKind::ALL.into_iter().filter(|k| !k.once()) {
            let (a, b) = (looping(k, 0.0), looping(k, 0.99999));
            assert!((a.zoom - b.zoom).abs() < 1e-3 && (a.opacity - b.opacity).abs() < 1e-3, "{k:?}");
            assert!((a.turn - b.turn + 180.0).rem_euclid(360.0) - 180.0 < 0.1, "{k:?}");
            assert!((0..2).all(|i| (a.shift[i] - b.shift[i]).abs() < 1e-3), "{k:?}");
        }
    }

    #[test]
    fn cuts_do_not_show_in_loops() {
        for kind in LoopKind::ALL {
            let mut p = crate::model::Project::default();
            let id = p.place_generated("a", ClipKind::Solid { top: [255; 4], bottom: [255; 4] }, 10, 100);
            Pick::Loop(kind).put(p.clip_mut(id).unwrap(), 30.0);
            Pick::In(MoveKind::Pop).put(p.clip_mut(id).unwrap(), 30.0);
            Pick::Out(MoveKind::Fade).put(p.clip_mut(id).unwrap(), 30.0);
            let whole = p.clip(id).unwrap().clone();
            let right = *p.split(&[id].into(), 57).iter().next().unwrap();
            let (l, r) = (p.clip(id).unwrap(), p.clip(right).unwrap());
            assert!(l.anim_in.is_some() && l.anim_out.is_none() && r.anim_in.is_none() && r.anim_out.is_some());
            for f in 10..110 {
                let c = if f < 57 { l } else { r };
                assert_eq!(motion(c, (f - c.start) as f64), motion(&whole, (f - 10) as f64), "{kind:?} at {f}");
            }
        }
    }

    #[test]
    fn slow_zoom_follows_the_length_of_its_clip() {
        let mut p = crate::model::Project::default();
        let id = p.place_generated("a", ClipKind::Adjustment, 0, 100);
        Pick::Loop(LoopKind::ZoomIn).put(p.clip_mut(id).unwrap(), 30.0);
        p.trim(&[id].into(), crate::edit::Edge::End, 50, false);
        assert_eq!(p.clip(id).unwrap().anim_loop.unwrap().dur, 150);
        let c = p.clip_mut(id).unwrap();
        Pick::In(MoveKind::Fade).put(c, 30.0);
        c.dur = 5;
        c.clamp_edges();
        assert_eq!(c.anim_in.unwrap().dur, 5);
    }

    #[test]
    fn older_projects_still_open() {
        let c = Clip::new(1, "a", ClipKind::Adjustment, 0, 10);
        let s = serde_json::to_string(&c).unwrap();
        assert!(!s.contains("anim_"), "clips without animations are saved as before");
        assert_eq!(serde_json::from_str::<Clip>(&s).unwrap(), c);
    }
}
