//! Frame-accurate random access to video.
//!
//! A source is read as a constant-rate sequence at its own frame rate, so a
//! frame is identified by an index. `Pool` keeps a few decoders running and
//! hands requests to whichever is best placed to answer them.

use crate::mem::BYTES;
use crate::model::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::Pool;
#[cfg(target_arch = "wasm32")]
pub mod web;
#[cfg(target_arch = "wasm32")]
pub use web::Pool;

/// Index of the frame on screen at a time.
fn index(m: &Media, secs: f64) -> i64 {
    (secs * m.fps.get() + 1e-4).floor() as i64
}

/// RGBA8, straight alpha, unless `yuv` is set.
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    pub alpha: bool,
    /// Planar YUV 4:2:0 with this colour matrix.
    pub yuv: Option<&'static str>,
}

impl Drop for Img {
    fn drop(&mut self) {
        BYTES.give(std::mem::take(&mut self.px));
    }
}

/// Small frames of a whole file kept in memory, for instant scrubbing.
pub struct Scrub {
    pub secs_per: f64,
    pub frames: Vec<Arc<Img>>,
}

pub type ScrubTable = Arc<parking_lot::Mutex<HashMap<PathBuf, Arc<Scrub>>>>;

/// What a draft render had to make do with.
#[derive(Clone, Copy, PartialEq, PartialOrd, Default)]
pub enum Draft {
    #[default]
    Exact,
    /// Some pictures are small stand-ins.
    Rough,
    /// Some pictures were not available at all.
    Useless,
}
