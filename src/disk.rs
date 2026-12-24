//! Small files: settings, projects, subtitles, LUTs. On the desktop this is the
//! file system. In a browser it is a table in memory that the page loads before
//! the app starts and keeps in the browser's private storage.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use super::*;
    pub fn read(p: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(p)
    }
    /// Write beside the target, then swap, so a crash can't truncate a file.
    pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
        let mut tmp = p.as_os_str().to_owned();
        tmp.push(".tmp");
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, p)
    }
    pub fn exists(p: &Path) -> bool {
        p.exists()
    }
    pub fn remove(p: &Path) {
        let _ = std::fs::remove_file(p);
    }
    /// Only browsers keep projects of their own.
    pub fn list(_: &str) -> Vec<PathBuf> {
        vec![]
    }
    pub fn app_file(name: &str) -> PathBuf {
        crate::ffmpeg::app_dir("").join(name)
    }
    /// Footage that moved along with the project file is found next to it.
    pub fn find_media(project: &Path, name: &str) -> Option<PathBuf> {
        Some(project.parent()?.join(name)).filter(|c| c.exists())
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashMap};
    thread_local! {
        static FILES: RefCell<HashMap<PathBuf, Vec<u8>>> = Default::default();
        static MEDIA: RefCell<BTreeSet<PathBuf>> = Default::default();
    }
    pub fn read(p: &Path) -> io::Result<Vec<u8>> {
        FILES.with_borrow(|f| f.get(p).cloned()).ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
        put(p, data.to_vec());
        crate::web::store(&p.to_string_lossy(), data);
        Ok(())
    }
    /// Add a file without storing it.
    pub fn put(p: &Path, data: Vec<u8>) {
        FILES.with_borrow_mut(|f| f.insert(p.into(), data));
    }
    /// Note media that the page holds.
    pub fn put_media(p: &Path) {
        MEDIA.with_borrow_mut(|m| m.insert(p.into()));
    }
    pub fn exists(p: &Path) -> bool {
        MEDIA.with_borrow(|m| m.contains(p)) || FILES.with_borrow(|f| f.contains_key(p))
    }
    /// Projects in a folder (or anywhere, for an empty name).
    pub fn list(dir: &str) -> Vec<PathBuf> {
        let ours = |p: &&PathBuf| p.starts_with(dir) && p.extension().is_some_and(|e| e == "hexv");
        let mut v: Vec<PathBuf> = FILES.with_borrow(|f| f.keys().filter(ours).cloned().collect());
        v.sort();
        v
    }
    pub fn remove(p: &Path) {
        FILES.with_borrow_mut(|f| f.remove(p));
        crate::web::unstore(&p.to_string_lossy());
    }
    pub fn app_file(name: &str) -> PathBuf {
        Path::new("app").join(name)
    }
    pub fn find_media(_: &Path, name: &str) -> Option<PathBuf> {
        MEDIA.with_borrow(|m| m.iter().find(|p| p.file_name().is_some_and(|n| n == name)).cloned())
    }
}

pub use imp::*;

pub fn read_text(p: &Path) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&read(p)?).into_owned())
}
