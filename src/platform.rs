//! File dialogs and hand-over. On the desktop a dialog blocks and answers at
//! once; in a browser the answer arrives later as `Msg::Picked`.

use std::path::{Path, PathBuf};

/// The app's own file type. Older versions called it `.hexv`, and files the program keeps for
/// itself still have that name, so that those of older versions are found.
pub const PROJECT_EXT: &str = hexa_ui::VIDEO.ext;

pub const WEB: bool = cfg!(target_arch = "wasm32");

/// Why files are being chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Media,
    Project,
    Srt,
    /// For the effect at an index of a clip.
    Lut(crate::model::Id, usize),
    Relink(crate::model::Id),
}

impl Pick {
    pub fn tag(self) -> String {
        match self {
            Pick::Media => "media".into(),
            Pick::Project => "project".into(),
            Pick::Srt => "srt".into(),
            Pick::Lut(c, i) => format!("lut:{c}:{i}"),
            Pick::Relink(m) => format!("relink:{m}"),
        }
    }
    pub fn from_tag(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split(':').collect();
        Some(match p[..] {
            ["media"] => Pick::Media,
            ["project"] => Pick::Project,
            ["srt"] => Pick::Srt,
            ["lut", c, i] => Pick::Lut(c.parse().ok()?, i.parse().ok()?),
            ["relink", m] => Pick::Relink(m.parse().ok()?),
            _ => return None,
        })
    }
    fn extensions(self) -> &'static [&'static str] {
        match self {
            Pick::Media | Pick::Relink(_) => &[
                "mp4", "mov", "mkv", "avi", "webm", "m4v", "mts", "m2ts", "ts", "wmv", "flv", "mpg", "mpeg", "3gp",
                "mxf", "gif", "mp3", "wav", "flac", "aac", "m4a", "ogg", "opus", "wma", "aiff", "png", "jpg", "jpeg",
                "bmp", "webp", "tif", "tiff", "heic", "avif",
            ],
            Pick::Project => &[PROJECT_EXT, "hexv"],
            Pick::Srt => &["srt"],
            Pick::Lut(..) => &["cube"],
        }
    }
}

/// Ask for files. `None` when the answer comes later.
#[cfg(not(target_arch = "wasm32"))]
pub fn pick(what: Pick) -> Option<Vec<PathBuf>> {
    let d = rfd::FileDialog::new();
    let d = match what {
        Pick::Media | Pick::Relink(_) => d.add_filter("Media", what.extensions()).add_filter("All files", &["*"]),
        Pick::Project => d.add_filter("HexaVideo project", what.extensions()),
        Pick::Srt => d.add_filter("SubRip", what.extensions()),
        Pick::Lut(..) => d.add_filter("LUT", what.extensions()),
    };
    Some(if what == Pick::Media { d.pick_files().unwrap_or_default() } else { d.pick_file().into_iter().collect() })
}

#[cfg(target_arch = "wasm32")]
pub fn pick(what: Pick) -> Option<Vec<PathBuf>> {
    let accept = match what {
        Pick::Media | Pick::Relink(_) => "video/*,audio/*,image/*,.mkv,.mov".into(),
        _ => what.extensions().iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(","),
    };
    crate::web::pick(&what.tag(), &accept, what == Pick::Media);
    None
}

/// Where to save. Browsers decide that themselves, so they just get the name.
pub fn save_as(name: &str, label: &str, ext: &str, dir: Option<&Path>) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut d = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(name);
        if ext == "png" {
            d = d.add_filter("JPEG image", &["jpg"]);
        }
        if let Some(dir) = dir {
            d = d.set_directory(dir);
        }
        d.save_file()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (label, ext, dir);
        Some(name.into())
    }
}

/// Write a small file where the user asked for it.
pub fn save(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    return crate::disk::write(path, data);
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::deliver(&path.to_string_lossy(), data);
        Ok(())
    }
}

/// Open a file or folder with the system's own program.
#[cfg(not(target_arch = "wasm32"))]
pub fn reveal(path: &Path, select: bool) {
    use std::process::Command;
    let c = if cfg!(windows) {
        let mut c = Command::new("explorer");
        if select {
            c.arg("/select,");
        }
        c.arg(path).spawn()
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        if select {
            c.arg("-R");
        }
        c.arg(path).spawn()
    } else {
        // There is no common way to select a file, so show its folder.
        let folder = path.parent().filter(|_| select).unwrap_or(path);
        Command::new("xdg-open").arg(folder).spawn()
    };
    // Collect the finished process, or it lingers on Unix.
    if let Ok(mut c) = c {
        std::thread::spawn(move || c.wait());
    }
}
#[cfg(target_arch = "wasm32")]
pub fn reveal(_: &Path, _: bool) {}

/// Whether the web version runs inside the phone app.
pub fn in_app() -> bool {
    #[cfg(target_arch = "wasm32")]
    return crate::web::is_app();
    #[cfg(not(target_arch = "wasm32"))]
    false
}

/// Name of a shortcut on this system's keyboard.
pub fn keys(s: &str) -> String {
    if cfg!(target_os = "macos") { s.replace("Ctrl", "Cmd") } else { s.into() }
}
