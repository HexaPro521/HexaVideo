//! Renders on a thread of its own.

use super::*;
use crate::compose::gpu::{self, Want};
use parking_lot::{Condvar, Mutex};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Default)]
struct Shared {
    request: Mutex<(Option<Request>, bool)>,
    busy: std::sync::atomic::AtomicBool,
    wake: Condvar,
    picture: Mutex<Option<Picture>>,
}

pub struct Engine(Arc<Shared>);

/// How long the playhead must rest before a slow, exact picture is made.
const REST: std::time::Duration = std::time::Duration::from_millis(70);

impl Engine {
    pub fn new(ctx: egui::Context, scrub: ScrubTable) -> Self {
        let s: Arc<Shared> = Default::default();
        let me = s.clone();
        std::thread::spawn(move || {
            let mut r = Renderer::default();
            r.pool.scrub = scrub;
            loop {
                let q = {
                    let mut g = me.request.lock();
                    while g.0.is_none() && !g.1 {
                        me.busy.store(false, Relaxed);
                        me.wake.wait(&mut g);
                    }
                    if g.1 {
                        return;
                    }
                    me.busy.store(true, Relaxed);
                    g.0.take().unwrap()
                };
                let t = std::time::Instant::now();
                r.pool.use_proxies = q.proxies;
                let publish = |image: Output, boxes: &[Corners]| {
                    let ms = t.elapsed().as_secs_f32() * 1000.0;
                    *me.picture.lock() = Some(Picture { w: q.w, h: q.h, image, boxes: boxes.to_vec(), ms });
                    ctx.request_repaint();
                };
                // The window can only show textures of its own device.
                let ours = gpu::get().is_some_and(|g| g.shared);
                let render = |r: &mut Renderer| {
                    if ours {
                        r.start(&q.project, q.frame, q.w, q.h, false, Want::Screen)
                    } else {
                        Output::Rgba(r.render(&q.project, q.frame, q.w, q.h, false))
                    }
                };
                // While scrubbing, show something at once and refine it later.
                r.pool.draft = !q.playing;
                let mut px = render(&mut r);
                if r.pool.quality != Draft::Exact {
                    if r.pool.quality == Draft::Rough {
                        publish(px, &r.boxes);
                    }
                    let mut g = me.request.lock();
                    if g.0.is_none() && !g.1 {
                        me.wake.wait_for(&mut g, REST);
                    }
                    if g.0.is_some() || g.1 {
                        continue;
                    }
                    drop(g);
                    r.pool.draft = false;
                    px = render(&mut r);
                }
                publish(px, &r.boxes);
                if q.playing {
                    r.prewarm(&q.project, q.frame, q.project.fps.get() as i64, q.w);
                }
            }
        });
        Self(s)
    }

    pub fn request(&self, r: Request) {
        self.0.request.lock().0 = Some(r);
        self.0.wake.notify_one();
    }

    /// Whether a picture is still on its way.
    pub fn busy(&self) -> bool {
        self.0.request.lock().0.is_some() || self.0.busy.load(Relaxed) || self.0.picture.lock().is_some()
    }

    /// The newest finished picture, once.
    pub fn take(&self) -> Option<Picture> {
        self.0.picture.lock().take()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.0.request.lock().1 = true;
        self.0.wake.notify_one();
    }
}
