//! Sound read from its file a page at a time, for 32-bit programs: an hour of
//! it is 700 MB, a third of all the memory they can address.

use parking_lot::Mutex;
use std::fs::File;

/// A second and a half. A multiple of the peak size.
const PAGE: usize = 256 * 1024;
/// Enough for a few clips of the same file playing at once.
const PAGES: usize = 8;

type Page = (usize, Box<[u8]>);

pub struct Paged {
    file: File,
    len: usize,
    /// Most recently used last.
    pages: Mutex<Vec<Page>>,
}

#[cfg(windows)]
fn read_at(f: &File, b: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, b, at)
}
#[cfg(unix)]
fn read_at(f: &File, b: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, b, at)
}

impl Paged {
    pub fn open(file: File) -> std::io::Result<Self> {
        // Positions are counted in bytes, which 32 bits allow for six hours.
        let len = file.metadata()?.len().min(usize::MAX as u64 & !7) as usize;
        Ok(Self { file, len, pages: Default::default() })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// What can't be read is silence.
    fn read(&self, page: usize) -> Box<[u8]> {
        let mut b = vec![0; PAGE.min(self.len - page * PAGE)].into_boxed_slice();
        let mut have = 0;
        while have < b.len() {
            match read_at(&self.file, &mut b[have..], (page * PAGE + have) as u64) {
                Ok(n) if n > 0 => have += n,
                _ => break,
            }
        }
        b
    }

    /// A stereo sample, which must exist.
    pub fn frame(&self, i: usize) -> [u8; 4] {
        let (page, at) = (i * 4 / PAGE, i * 4 % PAGE);
        let mut g = self.pages.lock();
        match g.iter().rposition(|p| p.0 == page) {
            Some(k) if k + 1 == g.len() => {}
            Some(k) => {
                let p = g.remove(k);
                g.push(p);
            }
            None => {
                if g.len() >= PAGES {
                    g.remove(0);
                }
                g.push((page, self.read(page)));
            }
        }
        g[g.len() - 1].1[at..at + 4].try_into().unwrap()
    }

    pub fn peaks(&self) -> Vec<[i8; 2]> {
        let whole = self.len / 4 * 4;
        (0..whole.div_ceil(PAGE)).flat_map(|p| super::peaks(&self.read(p)[..PAGE.min(whole - p * PAGE)])).collect()
    }
}

#[cfg(test)]
#[test]
fn reads_like_memory() {
    let data: Vec<u8> = (0..PAGE * 10 + 1234).map(|i| (i as u32).wrapping_mul(2654435761).to_be_bytes()[0]).collect();
    let path = std::env::temp_dir().join(format!("hexavideo-paged-{}", std::process::id()));
    std::fs::write(&path, &data).unwrap();
    let p = Paged::open(File::open(&path).unwrap()).unwrap();
    assert_eq!(p.len(), data.len());
    // Forwards, backwards, and all over the place.
    let n = data.len() / 4;
    for i in (0..n).step_by(997).chain((0..n).rev().step_by(1009)).chain((0..5000).map(|k| k * 7919 % n)).chain([n - 1]) {
        assert_eq!(p.frame(i), data[i * 4..][..4], "sample {i}");
    }
    assert_eq!(p.peaks(), super::peaks(&data[..n * 4]));
    drop(p);
    let _ = std::fs::remove_file(&path);
}
