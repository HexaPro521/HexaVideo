//! Decoding by the browser. A stream delivers frames on its own time, so a
//! request is answered with whatever is there; `quality` tells the caller
//! whether to ask again when more has arrived.

use super::*;
use crate::web;
use std::cell::RefCell;
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

#[derive(Default)]
struct Stream {
    frames: BTreeMap<i64, Arc<Img>>,
    newest: i64,
    /// Frames before this one were skipped to catch up.
    floor: i64,
    ended: bool,
    w: usize,
    h: usize,
    alpha: bool,
}

#[derive(Clone)]
enum Picture {
    Loading,
    Ready(Arc<Img>),
    Broken,
}

thread_local! {
    static STREAMS: RefCell<HashMap<u32, Stream>> = Default::default();
    static IMAGES: RefCell<HashMap<PathBuf, Picture>> = Default::default();
    static NEXT: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}

#[wasm_bindgen]
pub fn on_frame(id: u32, index: f64, skipped: bool, px: Vec<u8>) {
    STREAMS.with_borrow_mut(|s| {
        if let Some(s) = s.get_mut(&id).filter(|s| px.len() == s.w * s.h * 4) {
            s.newest = index as i64;
            if skipped {
                s.floor = s.newest;
                s.frames.clear();
            }
            s.frames.insert(s.newest, Arc::new(Img { w: s.w, h: s.h, px, alpha: s.alpha, yuv: None }));
        }
    });
    web::repaint();
}

#[wasm_bindgen]
pub fn on_stream_end(id: u32) {
    STREAMS.with_borrow_mut(|s| s.get_mut(&id).into_iter().for_each(|s| s.ended = true));
    web::repaint();
}

/// An empty picture means the image could not be read.
#[wasm_bindgen]
pub fn on_image(path: &str, w: usize, h: usize, px: Vec<u8>) {
    let img = if w * h > 0 && px.len() == w * h * 4 {
        Picture::Ready(Arc::new(Img { w, h, px, alpha: true, yuv: None }))
    } else {
        Picture::Broken
    };
    IMAGES.with_borrow_mut(|i| i.insert(path.into(), img));
    web::repaint();
}

struct Source {
    id: u32,
    path: PathBuf,
    size: (u32, u32),
    start: i64,
    /// Highest frame asked for.
    asked: i64,
    used: u64,
}

impl Drop for Source {
    fn drop(&mut self) {
        web::close_stream(self.id);
        STREAMS.with_borrow_mut(|s| s.remove(&self.id));
    }
}

#[derive(Default)]
pub struct Pool {
    pub scrub: ScrubTable,
    /// Unused here: nothing ever waits.
    pub draft: bool,
    pub quality: Draft,
    sources: Vec<Source>,
    tick: u64,
    pub use_proxies: bool,
}

/// Phones have only a few hardware decoders.
const MAX_SOURCES: usize = 5;

impl Pool {
    pub fn begin(&mut self) {
        self.tick += 1;
        self.quality = Draft::Exact;
    }

    pub fn clear(&mut self) {
        self.sources.clear();
    }

    fn worse(&mut self, q: Draft) {
        if q > self.quality {
            self.quality = q;
        }
    }

    pub fn frame(&mut self, m: &Media, secs: f64, w: u32, h: u32) -> Option<Arc<Img>> {
        if !crate::disk::exists(&m.path) {
            return None;
        }
        let idx = index(m, secs).max(0);
        let tick = self.tick;
        let same = |s: &Source| s.path == m.path && s.size == (w, h);
        // A frame is certain once a later one has arrived.
        let look = |s: &Source| {
            STREAMS.with_borrow(|t| {
                let t = &t[&s.id];
                let hit = t.frames.range(..=idx).next_back().map(|f| f.1.clone());
                let sure = idx >= s.start.max(t.floor) && (t.ended || t.newest > idx);
                (hit, sure, t.newest, t.ended)
            })
        };
        let mut near = None;
        for s in self.sources.iter_mut().filter(|s| same(s)) {
            let (hit, sure, newest, ended) = look(s);
            let kept = hit.is_some();
            // The first picture of a stream takes longest.
            let reach = (m.fps.get() * if newest < 0 { 5.0 } else { 1.0 }) as i64 + 1;
            if sure && (kept || ended) {
                s.used = tick;
                s.want(idx, m);
                return hit;
            }
            if idx >= s.start && !ended && idx - newest.max(s.start) <= reach && (kept || newest <= idx) {
                s.used = tick;
                s.want(idx, m);
                near = Some(hit);
                break;
            }
        }
        if near.is_none() {
            // Replace a stream of the same clip rather than add one. Stepping
            // back starts early so that the next steps are ready.
            let old = self.sources.iter().position(|s| same(s) && s.used != tick);
            let mut start = idx;
            if let Some(o) = old.map(|i| self.sources.remove(i)) {
                near = Some(look(&o).0);
                if idx < o.asked && o.asked - idx <= 40 {
                    start = (idx - 10).max(0);
                }
            }
            self.open(m, w, h, start, idx);
        }
        let rough = near.flatten().or_else(|| {
            let s = self.scrub.lock().get(&m.path).cloned()?;
            s.frames.get(((secs / s.secs_per) as usize).min(s.frames.len().max(1) - 1)).cloned()
        });
        self.worse(if rough.is_some() { Draft::Rough } else { Draft::Useless });
        rough
    }

    fn open(&mut self, m: &Media, w: u32, h: u32, start: i64, want: i64) {
        while self.sources.len() >= MAX_SOURCES {
            let i = (0..self.sources.len()).min_by_key(|i| self.sources[*i].used).unwrap_or(0);
            if self.sources[i].used == self.tick {
                break;
            }
            self.sources.remove(i);
        }
        let id = NEXT.replace(NEXT.get() + 1);
        let t = Stream { newest: -1, w: w as usize, h: h as usize, alpha: m.alpha, ..Default::default() };
        STREAMS.with_borrow_mut(|s| s.insert(id, t));
        web::open_stream(id, &m.path.to_string_lossy(), w, h, start as f64, m.fps.get());
        web::want(id, want as f64);
        self.sources.push(Source { id, path: m.path.clone(), size: (w, h), start, asked: want, used: self.tick });
    }

    pub fn prewarm(&mut self, m: &Media, secs: f64, w: u32, h: u32) {
        let idx = index(m, secs).max(0);
        let ready = |s: &Source| {
            s.path == m.path && s.size == (w, h) && s.start <= idx && idx - s.asked < 2 * m.fps.get() as i64 && idx + 40 > s.asked
        };
        if let Some(s) = self.sources.iter_mut().find(|s| ready(s)) {
            s.used = self.tick;
        } else if crate::disk::exists(&m.path) && self.sources.len() < MAX_SOURCES {
            self.open(m, w, h, idx, idx);
        }
    }

    pub fn image(&mut self, m: &Media) -> Option<Arc<Img>> {
        match IMAGES.with_borrow(|i| i.get(&m.path).cloned()) {
            Some(Picture::Ready(i)) => return Some(i),
            Some(Picture::Broken) => return None,
            Some(Picture::Loading) => {
                self.worse(Draft::Useless);
                return None;
            }
            None => {}
        }
        if crate::disk::exists(&m.path) {
            let k = (2048.0 / m.width.max(m.height) as f64).min(1.0);
            let side = |v: u32| ((v as f64 * k) as u32).max(1);
            IMAGES.with_borrow_mut(|i| i.insert(m.path.clone(), Picture::Loading));
            web::load_image(&m.path.to_string_lossy(), side(m.width), side(m.height));
            self.worse(Draft::Useless);
        }
        None
    }
}

impl Source {
    fn want(&mut self, idx: i64, m: &Media) {
        self.asked = self.asked.max(idx);
        web::want(self.id, self.asked as f64);
        // Keep a short history for stepping back; memory is precious here.
        let keep = (48_000_000 / (self.size.0 as i64 * self.size.1 as i64 * 4)).clamp(2, 24);
        let floor = idx - keep.min(m.fps.get() as i64);
        STREAMS.with_borrow_mut(|s| {
            let f = &mut s.get_mut(&self.id).unwrap().frames;
            while f.keys().nth(1).is_some_and(|second| *second <= floor) {
                f.pop_first();
            }
        });
    }
}
