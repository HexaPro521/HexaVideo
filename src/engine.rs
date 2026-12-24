//! Preview rendering. Only the newest request matters, so the picture may skip
//! frames but never falls behind the sound.

use crate::compose::{Output, Renderer};
use crate::decode::{Draft, ScrubTable};
use crate::model::*;
use eframe::egui;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::Engine;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::Engine;

#[derive(Clone)]
pub struct Request {
    pub project: Arc<Project>,
    pub frame: i64,
    pub w: usize,
    pub h: usize,
    pub playing: bool,
    pub proxies: bool,
}

/// A layer and its corners in project pixels.
pub type Corners = (Id, [[f32; 2]; 4]);

pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub image: Output,
    pub boxes: Vec<Corners>,
    pub ms: f32,
}
