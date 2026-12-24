//! Jobs are carried out by the page.

use super::*;
use crate::web;
use std::cell::RefCell;
use std::path::Path;

thread_local! {
    static BUSY: RefCell<Vec<PathBuf>> = const { RefCell::new(vec![]) };
    static SCRUB: ScrubTable = Default::default();
}

pub struct Jobs {
    out: Sender<Msg>,
    pub msgs: Receiver<Msg>,
    ctx: egui::Context,
    pub scrub: ScrubTable,
}

impl Jobs {
    pub fn new(ctx: egui::Context) -> Self {
        let (out, msgs) = unbounded();
        web::connect(ctx.clone(), out.clone());
        Self { out, msgs, ctx, scrub: SCRUB.with(|s| s.clone()) }
    }

    pub fn context(&self) -> egui::Context {
        self.ctx.clone()
    }

    pub fn active(&self) -> Vec<String> {
        let name = |p: &PathBuf| format!("Thumbnails for {}", p.file_name().unwrap_or_default().to_string_lossy());
        BUSY.with_borrow(|b| b.iter().map(name).collect())
    }

    pub fn startup(&self) {
        let _ = self.out.send(Msg::Fonts(crate::text::families()));
    }

    /// Files reach us through the page, which imports media by itself.
    pub fn import(&self, _: PathBuf) {}

    pub fn proxy(&self, _: &Media) {}

    pub fn strip(&self, m: &Media) {
        let h = 144usize;
        let w = ((h as f64 * m.width as f64 / m.height as f64 / 4.0).round() as usize * 4).clamp(16, 512);
        let count = if m.kind == MediaKind::Image { 1 } else { ((m.duration / 0.5).ceil() as u32).clamp(1, 60) };
        BUSY.with_borrow_mut(|b| b.push(m.path.clone()));
        let secs_per = (m.duration / count as f64).max(0.04);
        web::thumbs(&m.path.to_string_lossy(), w as u32, h as u32, count, secs_per);
    }
}

pub fn finish_thumbs(path: &str, w: usize, h: usize, secs_per: f64, alpha: bool, data: &[u8]) {
    let path = Path::new(path).to_path_buf();
    BUSY.with_borrow_mut(|b| b.retain(|p| *p != path));
    let frames = data.chunks_exact((w * h * 4).max(1)).map(|p| Arc::new(Img { w, h, px: p.to_vec(), alpha, yuv: None }));
    if let Some((strip, scrub)) = arrange(frames.collect(), secs_per) {
        SCRUB.with(|s| s.lock().insert(path.clone(), Arc::new(scrub)));
        web::send(Msg::Strip(path, strip));
    }
    web::repaint();
}
