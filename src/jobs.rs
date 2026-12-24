//! Background work: importing, thumbnails, proxies and start-up probing.

use crate::decode::{Img, Scrub, ScrubTable};
use crate::export::{Format, Hw};
use crate::model::*;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::Jobs;
#[cfg(target_arch = "wasm32")]
pub mod web;
#[cfg(target_arch = "wasm32")]
pub use web::Jobs;

/// Widest picture that is safe to use as a texture.
const MAX_STRIP: usize = if cfg!(target_arch = "wasm32") { 4096 } else { 8000 };

/// Evenly spaced thumbnails side by side in one picture.
pub struct Strip {
    pub thumb_w: usize,
    pub h: usize,
    pub count: usize,
    pub secs_per: f64,
    pub px: Vec<u8>,
}

pub enum Msg {
    Imported(PathBuf, Result<Media, String>),
    Strip(PathBuf, Strip),
    Proxy(Id, Result<PathBuf, String>),
    Hardware(Vec<(Hw, Format)>),
    Fonts(Vec<String>),
    /// Files chosen in a dialog that does not block.
    Picked(crate::platform::Pick, Vec<PathBuf>),
    Failed(String),
}

/// Turn small frames spread over a file into a timeline picture and a table for
/// scrubbing.
fn arrange(frames: Vec<Arc<Img>>, secs_per: f64) -> Option<(Strip, Scrub)> {
    let (w, h) = frames.first().map(|f| (f.w, f.h))?;
    // The timeline gets every n-th one at half size, within the texture size
    // every GPU supports.
    let (tw, th) = (w / 2, h / 2);
    let every = frames.len().div_ceil((MAX_STRIP / tw).min(80));
    let count = frames.len().div_ceil(every);
    let mut px = vec![0u8; tw * th * count * 4];
    for (i, f) in frames.iter().step_by(every).enumerate() {
        for (y, x) in (0..th).flat_map(|y| (0..tw).map(move |x| (y, x))) {
            let d = (y * tw * count + i * tw + x) * 4;
            let s = (y * 2 * w + x * 2) * 4;
            for k in 0..4 {
                let sum = [0, 4, w * 4, w * 4 + 4].iter().map(|o| f.px[s + o + k] as u32).sum::<u32>();
                px[d + k] = (sum / 4) as u8;
            }
        }
    }
    let strip = Strip { thumb_w: tw, h: th, count, secs_per: secs_per * every as f64, px };
    Some((strip, Scrub { secs_per, frames }))
}
