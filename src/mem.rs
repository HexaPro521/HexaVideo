//! Recycling of frame buffers. Fresh memory is surprisingly slow: the system
//! has to map and clear every page of it, for hundreds of megabytes per frame.

use parking_lot::Mutex;

pub struct Recycler<T: 'static>(Mutex<Vec<Vec<T>>>);

pub static BYTES: Recycler<u8> = Recycler(Mutex::new(Vec::new()));
pub static PIXELS: Recycler<[f32; 4]> = Recycler(Mutex::new(Vec::new()));

/// A 32-bit program can only address 2 to 4 GB, so it keeps less around.
/// (Browsers have limits of their own.)
pub const TIGHT: bool = cfg!(all(target_pointer_width = "32", not(target_arch = "wasm32")));

const KEEP: usize = if TIGHT { 3 } else { 8 };

impl<T: Copy + Default> Recycler<T> {
    /// A buffer of `n` items with unspecified contents.
    pub fn take(&self, n: usize) -> Vec<T> {
        let mut g = self.0.lock();
        let hit = g.iter().position(|b| b.len() >= n && b.len() <= n * 2);
        let old = hit.map(|i| g.swap_remove(i));
        drop(g);
        match old {
            Some(mut b) => {
                b.truncate(n);
                b
            }
            None => vec![T::default(); n],
        }
    }

    pub fn give(&self, b: Vec<T>) {
        // Small buffers are cheap to allocate.
        if b.len() * size_of::<T>() < 1 << 18 {
            return;
        }
        let mut g = self.0.lock();
        if g.len() >= KEEP {
            g.remove(0);
        }
        g.push(b);
    }
}
