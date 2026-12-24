//! Locating and talking to the ffmpeg / ffprobe executables.

use crate::model::*;
use anyhow::{Context, Result, bail};
use parking_lot::RwLock;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

static DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Where this system wants programs to keep their files.
fn user_data() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        Some(var("HOME")?.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| Some(var("HOME")?.join(".local/share")))
    }
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Per-user folder for caches, settings and autosaves (HEXAVIDEO_DATA overrides it).
pub fn app_dir(sub: &str) -> PathBuf {
    let base = match std::env::var_os("HEXAVIDEO_DATA") {
        Some(d) => PathBuf::from(d),
        None => user_data().unwrap_or_else(std::env::temp_dir).join("HexaVideo"),
    };
    let d = base.join(sub);
    let _ = std::fs::create_dir_all(&d);
    d
}

fn has_tools(d: &Path) -> bool {
    d.join(exe("ffmpeg")).is_file() && d.join(exe("ffprobe")).is_file()
}

/// Look beside our exe, in the user's saved choice, on PATH, then in the usual places.
pub fn locate() -> bool {
    let mut c: Vec<PathBuf> = vec![];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        c.push(d.join("ffmpeg"));
        c.push(d);
    }
    if let Ok(s) = std::fs::read_to_string(app_dir("").join("ffmpeg_dir.txt")) {
        c.push(s.trim().into());
    }
    if let Some(p) = std::env::var_os("PATH") {
        c.extend(std::env::split_paths(&p));
    }
    // Programs started from the Finder or a dock don't get the shell's PATH.
    let usual: &[&str] = if cfg!(windows) {
        &[r"C:\ffmpeg\bin", r"C:\Program Files\ffmpeg\bin"]
    } else {
        &["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "/usr/bin", "/home/linuxbrew/.linuxbrew/bin", "/snap/bin"]
    };
    c.extend(usual.iter().map(PathBuf::from));
    let hit = c.into_iter().find(|d| d.is_absolute() && has_tools(d));
    let ok = hit.is_some();
    *DIR.write() = hit;
    ok
}

/// Remember a folder the user picked. False if the tools aren't in it.
pub fn set_dir(d: &Path) -> bool {
    let Some(d) = [d.to_path_buf(), d.join("bin")].into_iter().find(|d| has_tools(d)) else { return false };
    let _ = std::fs::write(app_dir("").join("ffmpeg_dir.txt"), d.to_string_lossy().as_bytes());
    *DIR.write() = Some(d);
    true
}

fn tool(name: &str) -> Command {
    let path = match &*DIR.read() {
        Some(d) => d.join(exe(name)),
        None => exe(name).into(),
    };
    let mut c = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.stdin(Stdio::null());
    c
}

pub fn ffmpeg() -> Command {
    let mut c = tool("ffmpeg");
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    c
}

/// Run to completion, returning stdout, or the error text ffmpeg printed.
pub fn run(mut c: Command) -> Result<Vec<u8>> {
    let o = c.output().context("Could not start ffmpeg")?;
    if !o.status.success() {
        bail!("{}", last_lines(&String::from_utf8_lossy(&o.stderr)));
    }
    Ok(o.stdout)
}

pub fn last_lines(s: &str) -> String {
    let l: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    if l.is_empty() { "ffmpeg failed without a message".into() } else { l[l.len().saturating_sub(6)..].join("\n") }
}

fn ratio(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.split_once(['/', ':'])?;
    let (a, b) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0 && b > 0).then_some((a, b))
}

pub fn probe(path: &Path) -> Result<Media> {
    let mut c = tool("ffprobe");
    c.args(["-v", "error", "-print_format", "json", "-show_streams", "-show_format"]).arg(path);
    let j: serde_json::Value = serde_json::from_slice(&run(c)?)?;
    let none = vec![];
    let streams = j["streams"].as_array().unwrap_or(&none);
    let num = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok());
    let v = streams.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
    let a = streams.iter().find(|s| s["codec_type"] == "audio");
    let format = j["format"]["format_name"].as_str().unwrap_or("");
    let mut duration = num(&j["format"]["duration"]).unwrap_or(0.0);
    let mut m = Media {
        id: 0,
        path: path.to_path_buf(),
        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        kind: MediaKind::Audio,
        duration,
        start: num(&j["format"]["start_time"]).unwrap_or(0.0),
        width: 0,
        height: 0,
        fps: Fps::new(30, 1),
        has_audio: a.is_some(),
        vstream: 0,
        vcodec: String::new(),
        acodec: a.and_then(|a| a["codec_name"].as_str()).unwrap_or("").into(),
        matrix: "bt709".into(),
        hdr: false,
        alpha: false,
        yuv420: false,
        proxy: None,
    };
    if let Some(v) = v {
        m.vstream = v["index"].as_u64().unwrap_or(0) as usize;
        // Compressed sound can begin with samples before zero that only warm up
        // the decoder. They must not shift the picture.
        if m.start < 0.0 {
            m.start = num(&v["start_time"]).unwrap_or(0.0).min(0.0);
        }
        m.vcodec = v["codec_name"].as_str().unwrap_or("").into();
        let (mut w, mut h) = (v["width"].as_u64().unwrap_or(0) as u32, v["height"].as_u64().unwrap_or(0) as u32);
        if w == 0 || h == 0 {
            bail!("The video stream has no picture size.");
        }
        m.matrix = match v["color_space"].as_str() {
            Some("smpte170m" | "bt470bg") => "bt601",
            Some("bt2020nc" | "bt2020c") => "bt2020",
            Some("bt709") => "bt709",
            _ if h >= 720 || w >= 1280 => "bt709",
            _ => "bt601",
        }
        .into();
        m.hdr = matches!(v["color_transfer"].as_str(), Some("smpte2084" | "arib-std-b67"));
        if let Some((sn, sd)) = v["sample_aspect_ratio"].as_str().and_then(ratio) {
            w = (w as f64 * sn as f64 / sd as f64).round() as u32;
        }
        let rot = v["side_data_list"].as_array().into_iter().flatten().find_map(|s| s["rotation"].as_f64());
        if rot.is_some_and(|r| (r.abs() / 90.0).round() as i64 % 2 == 1) {
            std::mem::swap(&mut w, &mut h);
        }
        (m.width, m.height) = (w.max(1), h.max(1));
        let pix = v["pix_fmt"].as_str().unwrap_or("");
        m.alpha = ["rgba", "argb", "bgra", "abgr", "yuva", "gbrap", "ya8", "ya16", "pal8"].iter().any(|a| pix.contains(a))
            || v["tags"]["alpha_mode"] == "1"
            || v["tags"]["ALPHA_MODE"] == "1";
        m.yuv420 = !m.alpha && !m.hdr && (pix.contains("420") || pix.starts_with("nv12") || pix.starts_with("p01"));
        let rate = |k: &str| v[k].as_str().and_then(ratio);
        // r_frame_rate can be a timebase artefact (e.g. 90000/1), so prefer the average.
        let (n, d) = rate("avg_frame_rate").or_else(|| rate("r_frame_rate")).unwrap_or((25, 1));
        m.fps = Fps::new(n, d).snap(n > 100_000);
        let still = format.contains("_pipe") || format == "image2";
        if still {
            m.kind = MediaKind::Image;
            m.duration = 0.0;
            m.has_audio = false;
            return Ok(m);
        }
        m.kind = MediaKind::Video;
        if duration <= 0.0 {
            duration = num(&v["duration"]).unwrap_or(0.0);
        }
    } else if a.is_none() {
        bail!("No video or audio found in this file.");
    }
    if duration <= 0.0 {
        // Streams without a duration header (some recordings): measure by demuxing.
        let mut c = tool("ffprobe");
        c.args(["-v", "error", "-show_entries", "packet=pts_time,duration_time", "-of", "csv=p=0"]).arg(path);
        let out = String::from_utf8_lossy(&run(c)?).into_owned();
        duration = out
            .lines()
            .filter_map(|l| {
                let mut p = l.split(',').map(|x| x.parse::<f64>().unwrap_or(0.0));
                Some(p.next()? + p.next().unwrap_or(0.0))
            })
            .fold(0.0, f64::max);
    }
    if duration <= 0.0 {
        bail!("Could not determine the duration of this file.");
    }
    m.duration = duration;
    Ok(m)
}

/// Channel count of the first audio stream.
pub fn audio_channels(path: &Path) -> Option<u32> {
    let mut c = tool("ffprobe");
    c.args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=channels", "-of", "csv=p=0"]).arg(path);
    String::from_utf8_lossy(&run(c).ok()?).lines().next()?.trim_end_matches(',').trim().parse().ok()
}

/// Decoder options that must precede `-i`.
pub fn input_args(m: &Media) -> Vec<&'static str> {
    // ffmpeg's native VP8/9 decoders drop the alpha plane.
    match (m.alpha, m.vcodec.as_str()) {
        (true, "vp9") => vec!["-c:v", "libvpx-vp9"],
        (true, "vp8") => vec!["-c:v", "libvpx"],
        _ => vec![],
    }
}

/// Filter chain turning a stream into square-pixel sRGB-ish RGBA of a given size.
pub fn rgba_filter(m: &Media, w: u32, h: u32) -> String {
    let scale = format!("scale={w}:{h}:flags=bicubic:in_color_matrix={}", m.matrix);
    if m.hdr {
        format!(
            "scale={w}:{h}:flags=bicubic,zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,\
             tonemap=hable:desat=0,zscale=t=bt709:m=gbr:r=pc,format=rgba"
        )
    } else {
        format!("{scale},format=rgba")
    }
}
