//! Rendering the timeline to a file.

use crate::model::*;
use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64};

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    H264,
    Hevc,
    Av1,
    ProRes,
    ProRes4444,
    Vp9,
    Gif,
    PngSequence,
    Wav,
    Mp3,
    Aac,
}

impl Format {
    pub const ALL: [Format; 11] = [
        Format::H264,
        Format::Hevc,
        Format::Av1,
        Format::ProRes,
        Format::ProRes4444,
        Format::Vp9,
        Format::Gif,
        Format::PngSequence,
        Format::Wav,
        Format::Mp3,
        Format::Aac,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Format::H264 => "MP4 - H.264 (plays everywhere)",
            Format::Hevc => "MP4 - H.265 / HEVC (smaller)",
            Format::Av1 => "MP4 - AV1 (smallest)",
            Format::ProRes => "MOV - ProRes 422 HQ (editing)",
            Format::ProRes4444 => "MOV - ProRes 4444 (transparency)",
            Format::Vp9 if cfg!(target_arch = "wasm32") => "WebM - VP9",
            Format::Vp9 => "WebM - VP9 (transparency)",
            Format::Gif => "Animated GIF",
            Format::PngSequence => "PNG image sequence (transparency)",
            Format::Wav => "WAV audio",
            Format::Mp3 => "MP3 audio",
            Format::Aac => "M4A / AAC audio",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Format::H264 | Format::Hevc | Format::Av1 => "mp4",
            Format::ProRes | Format::ProRes4444 => "mov",
            Format::Vp9 => "webm",
            Format::Gif => "gif",
            Format::PngSequence => "png",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
            Format::Aac => "m4a",
        }
    }
    pub fn audio_only(self) -> bool {
        matches!(self, Format::Wav | Format::Mp3 | Format::Aac)
    }
    pub fn has_audio(self) -> bool {
        !matches!(self, Format::Gif | Format::PngSequence)
    }
    pub fn alpha(self) -> bool {
        match self {
            Format::ProRes4444 | Format::PngSequence => true,
            // Browsers have no encoder for transparency.
            Format::Vp9 => cfg!(not(target_arch = "wasm32")),
            _ => false,
        }
    }
    pub fn has_quality(self) -> bool {
        matches!(self, Format::H264 | Format::Hevc | Format::Av1 | Format::Vp9)
    }
    pub fn from_ext(e: &str) -> Option<Self> {
        Format::ALL.into_iter().find(|f| f.ext() == e.to_ascii_lowercase())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hw {
    Software,
    Nvenc,
    Amf,
    Qsv,
    VideoToolbox,
}

impl Hw {
    /// Encoders that can exist on this system.
    pub const HARDWARE: &'static [Hw] =
        if cfg!(target_os = "macos") { &[Hw::VideoToolbox] } else { &[Hw::Nvenc, Hw::Amf, Hw::Qsv] };
    pub fn label(self) -> &'static str {
        match self {
            Hw::Software => "CPU (best quality)",
            Hw::Nvenc => "NVIDIA NVENC (fast)",
            Hw::Amf => "AMD AMF (fast)",
            Hw::Qsv => "Intel Quick Sync (fast)",
            Hw::VideoToolbox => "Apple hardware (fast)",
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn encoder(self, f: Format) -> Option<&'static str> {
        Some(match (self, f) {
            (Hw::Software, Format::H264) => "libx264",
            (Hw::Software, Format::Hevc) => "libx265",
            (Hw::Software, Format::Av1) => "libsvtav1",
            (Hw::Nvenc, Format::H264) => "h264_nvenc",
            (Hw::Nvenc, Format::Hevc) => "hevc_nvenc",
            (Hw::Nvenc, Format::Av1) => "av1_nvenc",
            (Hw::Amf, Format::H264) => "h264_amf",
            (Hw::Amf, Format::Hevc) => "hevc_amf",
            (Hw::Amf, Format::Av1) => "av1_amf",
            (Hw::Qsv, Format::H264) => "h264_qsv",
            (Hw::Qsv, Format::Hevc) => "hevc_qsv",
            (Hw::Qsv, Format::Av1) => "av1_qsv",
            (Hw::VideoToolbox, Format::H264) => "h264_videotoolbox",
            (Hw::VideoToolbox, Format::Hevc) => "hevc_videotoolbox",
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub path: PathBuf,
    pub format: Format,
    pub hw: Hw,
    pub width: u32,
    pub height: u32,
    /// 0..=100; mapped to each encoder's own scale.
    pub quality: f32,
    pub audio_kbps: u32,
    /// Frames, end exclusive.
    pub range: (i64, i64),
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicI64,
    pub total: AtomicI64,
    pub cancel: AtomicBool,
}

/// Problems worth reporting before any work starts.
fn check(p: &Project, s: &Settings) -> Result<()> {
    if s.range.1 <= s.range.0 {
        bail!("There is nothing to export: the timeline or the selected range is empty.");
    }
    let clips = p.tracks.iter().flat_map(|t| &t.clips);
    let mut media = clips.filter_map(|c| p.media(c.kind.media()?));
    if let Some(m) = media.find(|m| !crate::disk::exists(&m.path)) {
        bail!("The file {} is missing. Relink it in the media panel first.", m.name);
    }
    Ok(())
}

pub struct Running {
    pub progress: Arc<Progress>,
    pub result: crossbeam_channel::Receiver<Result<()>>,
    pub started: web_time::Instant,
    pub settings: Settings,
}
