//! The project document: everything that is saved, undone and rendered.
//! Timeline positions are whole frames at the project frame rate.

use crate::animate::{Loop, Move};
use crate::effects::Effect;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type Id = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Fps {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }
    pub fn get(self) -> f64 {
        self.num as f64 / self.den.max(1) as f64
    }
    /// The standard rate closest to a measured one, or the rate itself.
    /// `loose` is for footage whose frames are not evenly spaced.
    pub fn snap(self, loose: bool) -> Self {
        let f = self.get();
        let off = |c: &Fps| (c.get() - f).abs();
        let best = COMMON_FPS.iter().copied().min_by(|a, b| off(a).total_cmp(&off(b)));
        let near = |d: f64| best.filter(|c| off(c) < d);
        near(0.004).or_else(|| near(0.3).filter(|_| loose)).unwrap_or(if (1.0..=240.0).contains(&f) {
            self
        } else {
            Fps::new(30, 1)
        })
    }
    pub fn label(self) -> String {
        let v = self.get();
        if (v - v.round()).abs() < 1e-6 { format!("{v:.0}") } else { format!("{v:.3}") }
    }
}

pub const COMMON_FPS: &[Fps] = &[
    Fps::new(24000, 1001),
    Fps::new(24, 1),
    Fps::new(25, 1),
    Fps::new(30000, 1001),
    Fps::new(30, 1),
    Fps::new(50, 1),
    Fps::new(60000, 1001),
    Fps::new(60, 1),
    Fps::new(120, 1),
];

// ---------------------------------------------------------------- parameters

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Ease {
    Linear,
    Hold,
    In,
    Out,
    #[default]
    InOut,
}

impl Ease {
    pub const ALL: [Ease; 5] = [Ease::Linear, Ease::InOut, Ease::In, Ease::Out, Ease::Hold];
    pub fn apply(self, t: f64) -> f64 {
        match self {
            Ease::Linear => t,
            Ease::Hold => 0.0,
            Ease::In => t * t * t,
            Ease::Out => 1.0 - (1.0 - t).powi(3),
            Ease::InOut => t * t * (3.0 - 2.0 * t),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Ease::Linear => "Linear",
            Ease::Hold => "Hold",
            Ease::In => "Ease in",
            Ease::Out => "Ease out",
            Ease::InOut => "Smooth",
        }
    }
}

/// `frame` is relative to the start of the clip that owns the parameter.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub frame: i64,
    pub value: f32,
    /// Shape of the segment from this key to the next one.
    pub ease: Ease,
}

/// A number that may be animated with keyframes (kept sorted by frame).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Param {
    pub value: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
}

impl From<f32> for Param {
    fn from(value: f32) -> Self {
        Self { value, keys: vec![] }
    }
}

impl Param {
    pub fn animated(&self) -> bool {
        !self.keys.is_empty()
    }

    pub fn at(&self, frame: f64) -> f32 {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else {
            return self.value;
        };
        if frame <= first.frame as f64 {
            return first.value;
        }
        if frame >= last.frame as f64 {
            return last.value;
        }
        let i = self.keys.partition_point(|k| k.frame as f64 <= frame);
        let (a, b) = (self.keys[i - 1], self.keys[i]);
        let t = (frame - a.frame as f64) / (b.frame - a.frame) as f64;
        a.value + (b.value - a.value) * a.ease.apply(t) as f32
    }

    /// Set the value at a frame: writes a key when animated, else the constant.
    pub fn set(&mut self, frame: i64, value: f32) {
        if self.animated() { self.set_key(frame, value) } else { self.value = value }
    }

    pub fn set_key(&mut self, frame: i64, value: f32) {
        match self.keys.binary_search_by_key(&frame, |k| k.frame) {
            Ok(i) => self.keys[i].value = value,
            Err(i) => {
                let ease = if i > 0 { self.keys[i - 1].ease } else { Ease::default() };
                self.keys.insert(i, Key { frame, value, ease });
            }
        }
    }

    pub fn key_at(&self, frame: i64) -> Option<usize> {
        self.keys.binary_search_by_key(&frame, |k| k.frame).ok()
    }

    pub fn toggle_key(&mut self, frame: i64) {
        if let Some(i) = self.key_at(frame) {
            self.value = self.keys[i].value;
            self.keys.remove(i);
        } else {
            let v = self.at(frame as f64);
            self.set_key(frame, v);
        }
    }

    pub fn shift(&mut self, d: i64) {
        self.keys.iter_mut().for_each(|k| k.frame += d);
    }

    /// Largest value the parameter ever takes.
    pub fn max(&self) -> f32 {
        self.keys.iter().map(|k| k.value).reduce(f32::max).unwrap_or(self.value)
    }

    fn rescale(&mut self, r: f64) {
        self.keys.iter_mut().for_each(|k| k.frame = (k.frame as f64 * r).round() as i64);
        self.keys.dedup_by_key(|k| k.frame);
    }
}

// --------------------------------------------------------------------- media

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub id: Id,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    /// Seconds.
    pub duration: f64,
    /// First timestamp in the container, which counts as time zero.
    #[serde(default)]
    pub start: f64,
    /// Display size, after rotation and pixel aspect correction.
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    pub has_audio: bool,
    pub vstream: usize,
    pub vcodec: String,
    pub acodec: String,
    /// Colour matrix name understood by ffmpeg's scale filter.
    pub matrix: String,
    pub hdr: bool,
    pub alpha: bool,
    /// Stored as 4:2:0, so it can be piped that way without loss.
    #[serde(default)]
    pub yuv420: bool,
    #[serde(default)]
    pub proxy: Option<PathBuf>,
}

// --------------------------------------------------------------------- clips

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    HardLight,
    Darken,
    Lighten,
    Difference,
    ColorDodge,
    ColorBurn,
}

impl Blend {
    pub const ALL: [Blend; 12] = [
        Blend::Normal,
        Blend::Add,
        Blend::Multiply,
        Blend::Screen,
        Blend::Overlay,
        Blend::SoftLight,
        Blend::HardLight,
        Blend::Darken,
        Blend::Lighten,
        Blend::Difference,
        Blend::ColorDodge,
        Blend::ColorBurn,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionKind {
    Dissolve,
    DipToBlack,
    DipToWhite,
    WipeLeft,
    WipeRight,
    WipeUp,
    WipeDown,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    PushLeft,
    PushRight,
    Iris,
    Clock,
    Zoom,
    Blur,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 17] = {
        use TransitionKind::*;
        [
            Dissolve, DipToBlack, DipToWhite, Blur, Zoom, WipeLeft, WipeRight, WipeUp, WipeDown,
            SlideLeft, SlideRight, SlideUp, SlideDown, PushLeft, PushRight, Iris, Clock,
        ]
    };
    pub fn label(self) -> &'static str {
        use TransitionKind::*;
        match self {
            Dissolve => "Cross dissolve",
            DipToBlack => "Dip to black",
            DipToWhite => "Dip to white",
            WipeLeft => "Wipe left",
            WipeRight => "Wipe right",
            WipeUp => "Wipe up",
            WipeDown => "Wipe down",
            SlideLeft => "Slide left",
            SlideRight => "Slide right",
            SlideUp => "Slide up",
            SlideDown => "Slide down",
            PushLeft => "Push left",
            PushRight => "Push right",
            Iris => "Iris",
            Clock => "Clock wipe",
            Zoom => "Zoom",
            Blur => "Blur dissolve",
        }
    }
}

/// `trans_in` runs over the first `dur` frames of a clip. When another clip
/// ends exactly where this one starts, that clip is held on screen (using its
/// unused footage) so the two mix; otherwise the clip appears from nothing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub dur: i64,
}

/// Windows has a familiar one; elsewhere use one that ships with the app.
const DEFAULT_FONT: &str = if cfg!(windows) { "Segoe UI" } else { "Poppins" };

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextProps {
    pub text: String,
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 4],
    pub align: Align,
    pub line_height: f32,
    pub letter_spacing: f32,
    /// Wrap width as a percentage of the frame width.
    pub wrap: f32,
    pub outline: f32,
    pub outline_color: [u8; 4],
    pub shadow: bool,
    pub shadow_offset: [f32; 2],
    pub shadow_blur: f32,
    pub shadow_color: [u8; 4],
    pub background: bool,
    pub background_color: [u8; 4],
    pub background_pad: f32,
    pub background_radius: f32,
    /// Percentage of the characters shown; animate it for a typewriter effect.
    pub reveal: Param,
}

impl Default for TextProps {
    fn default() -> Self {
        Self {
            text: "Your title".into(),
            font: DEFAULT_FONT.into(),
            size: 96.0,
            bold: true,
            italic: false,
            color: [255; 4],
            align: Align::Center,
            line_height: 1.2,
            letter_spacing: 0.0,
            wrap: 90.0,
            outline: 0.0,
            outline_color: [0, 0, 0, 255],
            shadow: true,
            shadow_offset: [4.0, 4.0],
            shadow_blur: 8.0,
            shadow_color: [0, 0, 0, 170],
            background: false,
            background_color: [0, 0, 0, 170],
            background_pad: 24.0,
            background_radius: 12.0,
            reveal: 100.0.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ClipKind {
    Video { media: Id },
    Audio { media: Id },
    Image { media: Id },
    Text(Box<TextProps>),
    Shape(Box<crate::shape::ShapeProps>),
    Path(Box<crate::path::PathProps>),
    /// Vertical gradient from the first colour to the second.
    Solid { top: [u8; 4], bottom: [u8; 4] },
    /// Applies its effects to everything composited below it.
    Adjustment,
}

impl ClipKind {
    pub fn media(&self) -> Option<Id> {
        match self {
            ClipKind::Video { media } | ClipKind::Audio { media } | ClipKind::Image { media } => Some(*media),
            _ => None,
        }
    }
    pub fn is_audio(&self) -> bool {
        matches!(self, ClipKind::Audio { .. })
    }
    /// Has a limited amount of source footage.
    pub fn timed(&self) -> bool {
        matches!(self, ClipKind::Video { .. } | ClipKind::Audio { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    /// Clips with the same non-zero link move and trim together.
    pub link: Id,
    pub name: String,
    pub kind: ClipKind,
    pub start: i64,
    pub dur: i64,
    /// Earliest source second used by the clip (also when reversed).
    pub src_in: f64,
    /// 0 means a freeze frame of `src_in`.
    pub speed: f64,
    pub reverse: bool,
    pub keep_pitch: bool,
    pub enabled: bool,

    pub x: Param,
    pub y: Param,
    pub scale: Param,
    pub rotation: Param,
    pub opacity: Param,
    pub anchor_x: Param,
    pub anchor_y: Param,
    pub crop: [Param; 4],
    pub flip_h: bool,
    pub flip_v: bool,
    pub blend: Blend,
    pub effects: Vec<Effect>,

    /// Decibels.
    pub volume: Param,
    pub pan: Param,
    pub low_cut: f32,
    pub bass: f32,
    pub treble: f32,

    pub fade_in: i64,
    pub fade_out: i64,
    pub trans_in: Option<Transition>,
    pub trans_out: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_in: Option<Move>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_out: Option<Move>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_loop: Option<Loop>,
    /// Moves along a path clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<crate::path::Follow>,
}

impl Clip {
    pub fn new(id: Id, name: impl Into<String>, kind: ClipKind, start: i64, dur: i64) -> Self {
        Self {
            id,
            link: 0,
            name: name.into(),
            kind,
            start,
            dur: dur.max(1),
            src_in: 0.0,
            speed: 1.0,
            reverse: false,
            keep_pitch: true,
            enabled: true,
            x: 0.0.into(),
            y: 0.0.into(),
            scale: 100.0.into(),
            rotation: 0.0.into(),
            opacity: 100.0.into(),
            anchor_x: 0.0.into(),
            anchor_y: 0.0.into(),
            crop: Default::default(),
            flip_h: false,
            flip_v: false,
            blend: Blend::Normal,
            effects: vec![],
            volume: 0.0.into(),
            pan: 0.0.into(),
            low_cut: 0.0,
            bass: 0.0,
            treble: 0.0,
            fade_in: 0,
            fade_out: 0,
            trans_in: None,
            trans_out: None,
            anim_in: None,
            anim_out: None,
            anim_loop: None,
            follow: None,
        }
    }

    pub fn end(&self) -> i64 {
        self.start + self.dur
    }

    /// Source seconds shown at `local` frames into the clip.
    pub fn src_time(&self, local: f64, fps: f64) -> f64 {
        let t = if self.reverse { self.dur as f64 - 1.0 - local } else { local };
        (self.src_in + t / fps * self.speed).max(0.0)
    }

    pub fn params_mut(&mut self) -> Vec<&mut Param> {
        let mut v = vec![
            &mut self.x,
            &mut self.y,
            &mut self.scale,
            &mut self.rotation,
            &mut self.opacity,
            &mut self.anchor_x,
            &mut self.anchor_y,
            &mut self.volume,
            &mut self.pan,
        ];
        v.extend(self.crop.iter_mut());
        v.extend(self.effects.iter_mut().flat_map(|e| e.params.iter_mut()));
        match &mut self.kind {
            ClipKind::Text(t) => v.push(&mut t.reveal),
            ClipKind::Shape(s) => v.extend(s.params_mut()),
            ClipKind::Path(s) => v.extend(s.named_params().into_iter().map(|p| p.1)),
            _ => {}
        }
        v.extend(self.follow.as_mut().map(|f| &mut f.at));
        v
    }

    /// Everything that can have keyframes, with the name of its lane. Values
    /// that only make sense together share one.
    pub fn named_params(&mut self) -> Vec<(String, &mut Param)> {
        let mut v: Vec<(String, &mut Param)> = vec![];
        let mut add = |n: &str, p| v.push((n.to_string(), p));
        add("Position X", &mut self.x);
        add("Position Y", &mut self.y);
        add("Scale", &mut self.scale);
        add("Rotation", &mut self.rotation);
        add("Opacity", &mut self.opacity);
        add("Anchor X", &mut self.anchor_x);
        add("Anchor Y", &mut self.anchor_y);
        add("Volume", &mut self.volume);
        add("Pan", &mut self.pan);
        for (n, p) in ["Crop left", "Crop top", "Crop right", "Crop bottom"].into_iter().zip(&mut self.crop) {
            add(n, p);
        }
        if let Some(f) = &mut self.follow {
            add("Along the path", &mut f.at);
        }
        let kinds: Vec<_> = self.effects.iter().map(|e| e.kind).collect();
        for (i, e) in self.effects.iter_mut().enumerate() {
            let before = kinds[..i].iter().filter(|k| **k == e.kind).count();
            let n = if before > 0 { format!("{} {}", e.kind.label(), before + 1) } else { e.kind.label().to_string() };
            let names = e.kind.specs();
            v.extend(e.params.iter_mut().enumerate().map(|(j, p)| (format!("{n}: {}", names.get(j).map_or("", |d| d.name)), p)));
        }
        match &mut self.kind {
            ClipKind::Text(t) => v.push(("Reveal".into(), &mut t.reveal)),
            ClipKind::Shape(s) => {
                let n = ["Width", "Height", "Outline", "Round corners", "Drawn"];
                v.extend(n.into_iter().map(String::from).zip(s.params_mut()));
            }
            ClipKind::Path(s) => v.extend(s.named_params()),
            _ => {}
        }
        v
    }

    /// The parameters of one lane.
    pub fn lane(&mut self, name: &str) -> Vec<&mut Param> {
        self.named_params().into_iter().filter(|p| p.0 == name).map(|p| p.1).collect()
    }

    /// Move keyframes of a lane by `d` frames, inside the clip. Others in their way give way.
    pub fn move_keys(&mut self, name: &str, frames: &[i64], d: i64) {
        let end = self.dur;
        for p in self.lane(name) {
            let (moved, mut rest): (Vec<Key>, Vec<Key>) = p.keys.iter().partition(|k| frames.contains(&k.frame));
            for mut k in moved {
                k.frame = (k.frame + d).clamp(0, end);
                rest.retain(|r| r.frame != k.frame);
                rest.push(k);
            }
            rest.sort_by_key(|k| k.frame);
            p.keys = rest;
        }
    }

    pub fn remove_keys(&mut self, name: &str, frames: &[i64]) {
        for p in self.lane(name) {
            for f in frames {
                if p.key_at(*f).is_some() {
                    p.toggle_key(*f);
                }
            }
        }
    }

    pub fn ease_keys(&mut self, name: &str, frames: &[i64], e: Ease) {
        for k in self.lane(name).into_iter().flat_map(|p| &mut p.keys) {
            if frames.contains(&k.frame) {
                k.ease = e;
            }
        }
    }

    /// The part after a cut does not appear again, and the part before it does not leave.
    pub fn cut_at_start(&mut self) {
        (self.trans_in, self.fade_in, self.anim_in) = (None, 0, None);
        if let ClipKind::Path(s) = &mut self.kind {
            s.elements.iter_mut().for_each(|e| e.show_in = e.show_in.filter(|_| e.with_line));
        }
    }
    pub fn cut_at_end(&mut self) {
        (self.trans_out, self.fade_out, self.anim_out) = (None, 0, None);
        if let ClipKind::Path(s) = &mut self.kind {
            s.elements.iter_mut().for_each(|e| e.show_out = e.show_out.filter(|_| e.with_line));
        }
    }

    /// Frames (relative to the clip) that carry any keyframe.
    pub fn key_frames(&self) -> Vec<i64> {
        let mut c = self.clone();
        let mut v: Vec<i64> = c.params_mut().iter().flat_map(|p| p.keys.iter().map(|k| k.frame)).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Move the left edge by `d` frames (positive shortens), keeping content in place.
    pub fn trim_head(&mut self, d: i64, fps: f64) {
        self.start += d;
        self.dur -= d;
        if !self.reverse && self.kind.timed() {
            self.src_in = (self.src_in + d as f64 / fps * self.speed).max(0.0);
        }
        self.params_mut().into_iter().for_each(|p| p.shift(-d));
        if let Some(a) = &mut self.anim_loop {
            a.phase += d;
        }
        if let ClipKind::Path(s) = &mut self.kind {
            s.phase += d;
        }
        self.clamp_edges();
    }

    /// Move the right edge by `d` frames (positive lengthens).
    pub fn trim_tail(&mut self, d: i64, fps: f64) {
        self.dur += d;
        if self.reverse && self.kind.timed() {
            self.src_in = (self.src_in - d as f64 / fps * self.speed).max(0.0);
        }
        self.clamp_edges();
    }

    pub fn clamp_edges(&mut self) {
        self.dur = self.dur.max(1);
        self.fade_in = self.fade_in.clamp(0, self.dur);
        self.fade_out = self.fade_out.clamp(0, self.dur - self.fade_in);
        for t in [&mut self.trans_in, &mut self.trans_out].into_iter().flatten() {
            t.dur = t.dur.clamp(1, self.dur);
        }
        for a in [&mut self.anim_in, &mut self.anim_out].into_iter().flatten() {
            a.dur = a.dur.clamp(1, self.dur);
        }
        if let Some(a) = &mut self.anim_loop {
            a.dur = a.dur.max(1);
        }
    }
}

// -------------------------------------------------------------------- tracks

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub kind: TrackKind,
    pub name: String,
    /// Sorted by start, never overlapping.
    pub clips: Vec<Clip>,
    /// Hidden (video) or muted (audio).
    pub muted: bool,
    pub solo: bool,
    pub locked: bool,
    pub volume: f32,
    pub height: f32,
}

impl Track {
    pub fn clip_at(&self, frame: i64) -> Option<&Clip> {
        let i = self.clips.partition_point(|c| c.start <= frame);
        self.clips[..i].last().filter(|c| c.end() > frame)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub frame: i64,
    pub name: String,
    pub color: [u8; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    pub background: [u8; 3],
    pub media: Vec<Media>,
    /// Video tracks bottom to top, followed by the audio tracks top to bottom.
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
    pub in_point: Option<i64>,
    pub out_point: Option<i64>,
    pub master_volume: f32,
    pub next_id: Id,
}

impl Default for Project {
    fn default() -> Self {
        let mut p = Self {
            version: 1,
            width: 1920,
            height: 1080,
            fps: Fps::new(30, 1),
            background: [0; 3],
            media: vec![],
            tracks: vec![],
            markers: vec![],
            in_point: None,
            out_point: None,
            master_volume: 0.0,
            next_id: 1,
        };
        for k in [TrackKind::Video, TrackKind::Video, TrackKind::Audio, TrackKind::Audio] {
            p.add_track(k);
        }
        p
    }
}

impl Project {
    pub fn new_id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id - 1
    }

    pub fn media(&self, id: Id) -> Option<&Media> {
        self.media.iter().find(|m| m.id == id)
    }

    /// End of the last clip.
    pub fn duration(&self) -> i64 {
        self.tracks.iter().filter_map(|t| t.clips.last()).map(Clip::end).max().unwrap_or(0)
    }

    /// Range to export: the in/out points where set, else everything.
    pub fn range(&self) -> (i64, i64) {
        let a = self.in_point.unwrap_or(0);
        let b = self.out_point.unwrap_or_else(|| self.duration());
        (a, b.max(a))
    }

    pub fn add_track(&mut self, kind: TrackKind) -> usize {
        let n = self.tracks.iter().filter(|t| t.kind == kind).count() + 1;
        let id = self.new_id();
        let (at, name, height) = match kind {
            TrackKind::Video => (self.first_audio(), format!("V{n}"), 58.0),
            TrackKind::Audio => (self.tracks.len(), format!("A{n}"), 50.0),
        };
        let track = Track {
            id,
            kind,
            name,
            clips: vec![],
            muted: false,
            solo: false,
            locked: false,
            volume: 0.0,
            height,
        };
        self.tracks.insert(at, track);
        at
    }

    /// Index of the first audio track (= number of video tracks).
    pub fn first_audio(&self) -> usize {
        self.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap_or(self.tracks.len())
    }

    pub fn locate(&self, id: Id) -> Option<(usize, usize)> {
        self.tracks
            .iter()
            .enumerate()
            .find_map(|(t, tr)| tr.clips.iter().position(|c| c.id == id).map(|c| (t, c)))
    }

    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.locate(id).map(|(t, c)| &self.tracks[t].clips[c])
    }

    pub fn clip_mut(&mut self, id: Id) -> Option<&mut Clip> {
        self.locate(id).map(|(t, c)| &mut self.tracks[t].clips[c])
    }

    /// Change the frame rate, keeping every edit at the same time in seconds.
    pub fn set_fps(&mut self, fps: Fps) {
        let r = fps.get() / self.fps.get();
        let conv = |f: i64| (f as f64 * r).round() as i64;
        for c in self.tracks.iter_mut().flat_map(|t| &mut t.clips) {
            let end = conv(c.end());
            c.start = conv(c.start);
            c.dur = (end - c.start).max(1);
            c.fade_in = conv(c.fade_in);
            c.fade_out = conv(c.fade_out);
            for t in [&mut c.trans_in, &mut c.trans_out].into_iter().flatten() {
                t.dur = conv(t.dur);
            }
            for a in [&mut c.anim_in, &mut c.anim_out].into_iter().flatten() {
                a.dur = conv(a.dur);
            }
            if let Some(a) = &mut c.anim_loop {
                (a.dur, a.phase) = (conv(a.dur), conv(a.phase));
            }
            if let ClipKind::Path(s) = &mut c.kind {
                s.phase = conv(s.phase);
            }
            c.params_mut().into_iter().for_each(|p| p.rescale(r));
            c.clamp_edges();
        }
        // Rounding very short clips up to one frame may have made them collide.
        for t in &mut self.tracks {
            for i in 1..t.clips.len() {
                t.clips[i].start = t.clips[i].start.max(t.clips[i - 1].end());
            }
        }
        self.markers.iter_mut().for_each(|m| m.frame = conv(m.frame));
        self.in_point = self.in_point.map(conv);
        self.out_point = self.out_point.map(conv);
        self.fps = fps;
    }

    pub fn timecode(&self, frame: i64) -> String {
        let nominal = self.fps.get().round().max(1.0) as i64;
        let f = frame.max(0);
        let s = f / nominal;
        format!("{:02}:{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60, f % nominal)
    }

    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        Ok(crate::disk::write(path, &serde_json::to_vec_pretty(self)?)?)
    }

    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let mut p: Project = serde_json::from_slice(&crate::disk::read(path)?)?;
        anyhow::ensure!(p.version <= 1, "This project was made with a newer version of HexaVideo.");
        for m in p.media.iter_mut().filter(|m| !crate::disk::exists(&m.path)) {
            if let Some(f) = crate::disk::find_media(path, &m.name) {
                // Details such as stream numbers may come from another platform.
                #[cfg(not(target_arch = "wasm32"))]
                if let Ok(n) = crate::ffmpeg::probe(&f) {
                    *m = Media { id: m.id, ..n };
                    continue;
                }
                m.path = f;
            }
        }
        for m in &mut p.media {
            m.proxy.take_if(|p| !crate::disk::exists(p));
        }
        for e in p.tracks.iter_mut().flat_map(|t| &mut t.clips).flat_map(|c| &mut c.effects) {
            e.normalize();
        }
        Ok(p)
    }
}
