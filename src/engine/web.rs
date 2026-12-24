//! Renders between two paints of the interface, as there is only one thread.

use super::*;
use std::cell::RefCell;

struct State {
    r: Renderer,
    request: Option<Request>,
    /// The shown picture still lacks something.
    open: bool,
}

pub struct Engine(RefCell<State>);

impl Engine {
    pub fn new(_: egui::Context, scrub: ScrubTable) -> Self {
        let mut r = Renderer::default();
        r.pool.scrub = scrub;
        Self(RefCell::new(State { r, request: None, open: false }))
    }

    pub fn request(&self, q: Request) {
        let mut s = self.0.borrow_mut();
        s.request = Some(q);
        s.open = true;
        crate::web::repaint();
    }

    pub fn busy(&self) -> bool {
        self.0.borrow().open
    }

    pub fn take(&self) -> Option<Picture> {
        let s = &mut *self.0.borrow_mut();
        if !s.open {
            return None;
        }
        let q = s.request.as_ref()?;
        let t = web_time::Instant::now();
        let px = s.r.render(&q.project, q.frame, q.w, q.h, false);
        s.open = s.r.pool.quality != Draft::Exact;
        let useless = s.r.pool.quality == Draft::Useless;
        if q.playing {
            s.r.prewarm(&q.project, q.frame, q.project.fps.get() as i64, q.w);
        }
        if useless {
            return None;
        }
        Some(Picture { w: q.w, h: q.h, image: Output::Rgba(px), boxes: s.r.boxes.clone(), ms: t.elapsed().as_secs_f32() * 1000.0 })
    }
}
