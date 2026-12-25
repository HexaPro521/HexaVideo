//! Movement of the interface itself. Everything here only changes how things
//! are drawn: controls react at their final place from the first moment, and
//! nothing asks for another frame once it has come to rest.

use eframe::egui::{self, Color32, Context, Id, Rect, Ui, Vec2, vec2};
use egui::emath::{TSTransform, easing};
use egui::epaint::ClippedShape;
use std::sync::Arc;

/// Seconds for small changes, such as a highlight.
const QUICK: f32 = 0.12;
/// Seconds for things that travel.
pub const TRAVEL: f32 = 0.22;

/// Turn movement on or off, including what egui animates by itself.
pub fn set(ctx: &Context, on: bool) {
    hexa_ui::motion(ctx, on);
}

pub fn on(ctx: &Context) -> bool {
    ctx.global_style().animation_time > 0.0
}

/// Whether the system's owner asked for less movement.
pub fn unwanted() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let q = web_sys::window().and_then(|w| w.match_media("(prefers-reduced-motion: reduce)").ok().flatten());
        q.is_some_and(|q| q.matches())
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, n: u32, out: *mut std::ffi::c_void, flags: u32) -> i32;
        }
        const GET_CLIENT_AREA_ANIMATION: u32 = 0x1042;
        let mut wanted = 1i32;
        // SAFETY: this action writes one BOOL to the pointer.
        let ok = unsafe { SystemParametersInfoW(GET_CLIENT_AREA_ANIMATION, 0, (&raw mut wanted).cast(), 0) };
        ok != 0 && wanted == 0
    }
    #[cfg(not(any(windows, target_arch = "wasm32")))]
    false
}

/// How far something that began at `since` has come, from 0 to 1, slowing
/// down towards the end.
pub fn progress(ctx: &Context, since: f64, secs: f32) -> f32 {
    if !on(ctx) {
        return 1.0;
    }
    let k = ((ctx.input(|i| i.time) - since) as f32 / secs).clamp(0.0, 1.0);
    if k < 1.0 {
        ctx.request_repaint();
    }
    easing::cubic_out(k)
}

/// Fades a highlight in and out.
pub fn glow(ctx: &Context, id: Id, on: bool) -> f32 {
    ctx.animate_bool_responsive(id, on)
}

pub fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    a.lerp_to_gamma(b, k)
}

/// Draw `add` so that it fades and slides into place whenever `key` changes.
/// It comes from `from`, or from the other side when the key goes down.
/// (Up and down stay as they are.)
pub fn enter<R>(ui: &mut Ui, name: &str, key: i64, from: Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    let ctx = ui.ctx().clone();
    let id = Id::unique(("enter", name));
    let now = ctx.input(|i| i.time);
    // Key, direction, start.
    let last = ctx.data(|d| d.get_temp::<(i64, f32, f64)>(id));
    let state = match last {
        Some(s) if s.0 == key => s,
        Some(s) => (key, if key > s.0 { 1.0 } else { -1.0 }, now),
        None => (key, 1.0, f64::NEG_INFINITY),
    };
    ctx.data_mut(|d| d.insert_temp(id, state));
    let k = progress(&ctx, state.2, TRAVEL);
    drawn(ui, 0.2 + 0.8 * k, TSTransform::from_translation(vec2(from.x * state.1, from.y) * (1.0 - k)), add)
}

/// Draw `add` see-through and moved, without letting it leave its panel.
fn drawn<R>(ui: &mut Ui, opacity: f32, t: TSTransform, add: impl FnOnce(&mut Ui) -> R) -> R {
    if opacity >= 1.0 && t == TSTransform::IDENTITY {
        return add(ui);
    }
    let layer = ui.layer_id();
    let first = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
    let (was, room) = (ui.opacity(), ui.clip_rect());
    ui.multiply_opacity(opacity);
    let r = add(ui);
    ui.set_opacity(was);
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for i in first..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                s.transform(t);
                s.clip_rect = s.clip_rect.intersect(room);
            });
        }
    });
    r
}

/// What a dialog last looked like, to fade it out after it is gone.
#[derive(Clone)]
struct Left {
    shapes: Arc<Vec<ClippedShape>>,
    pass: u64,
    since: Option<f64>,
}

/// A dialog that grows into place, again for every new `key`.
pub fn modal<R>(ctx: &Context, name: &str, key: i64, add: impl FnOnce(&mut Ui) -> R) -> egui::ModalResponse<R> {
    let id = Id::unique(name);
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let begun = id.with("begun");
    // Key, start, last pass it was shown in.
    let since = match ctx.data(|d| d.get_temp::<(i64, f64, u64)>(begun)) {
        Some((k, t, p)) if k == key && p + 1 >= pass => t,
        _ => now,
    };
    ctx.data_mut(|d| d.insert_temp(begun, (key, since, pass)));
    let k = progress(ctx, since, TRAVEL);
    let r = egui::Modal::new(id).frame(egui::Frame::NONE).show(ctx, |ui| {
        let c = ctx.content_rect().center().to_vec2();
        let s = 0.94 + 0.06 * k;
        let grow = if k < 1.0 { TSTransform::new(c * (1.0 - s), s) } else { TSTransform::IDENTITY };
        drawn(ui, k, grow, |ui| egui::Frame::popup(ui.style()).show(ui, add).inner)
    });
    let shapes = ctx.graphics(|g| g.get(r.response.layer_id).map(|l| l.all_entries().cloned().collect::<Vec<_>>()));
    if let (true, Some(s)) = (on(ctx), shapes) {
        ctx.data_mut(|d| d.insert_temp(id, Left { shapes: Arc::new(s), pass, since: None }));
    }
    r
}

/// Fade out a dialog that was closed. To be called in every pass.
pub fn farewell(ctx: &Context, name: &str) {
    let id = Id::unique(name);
    let Some(mut l) = ctx.data(|d| d.get_temp::<Left>(id)) else { return };
    if l.pass == ctx.cumulative_pass_nr() {
        return;
    }
    let since = *l.since.get_or_insert(ctx.input(|i| i.time));
    let k = progress(ctx, since, QUICK);
    if k >= 1.0 {
        ctx.data_mut(|d| d.remove::<Left>(id));
        return;
    }
    let mut p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, id.with("left")));
    p.set_opacity(1.0 - k);
    for s in l.shapes.iter() {
        p.with_clip_rect(s.clip_rect).add(s.shape.clone());
    }
    ctx.data_mut(|d| d.insert_temp(id, l));
}

/// A line under the chosen tab that slides to the next one.
pub fn underline(ui: &Ui, name: &str, tabs: &[Rect], chosen: Option<usize>) {
    if tabs.is_empty() {
        return;
    }
    let (ctx, id) = (ui.ctx(), Id::unique(("underline", name)));
    let last = ctx.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
    let i = chosen.unwrap_or(last).min(tabs.len() - 1);
    ctx.data_mut(|d| d.insert_temp(id, i));
    let k = glow(ctx, id.with("shown"), chosen.is_some());
    let time = if on(ctx) { TRAVEL } else { 0.0 };
    // Between tabs rather than between places, so it sticks when they move.
    let at = ctx.animate_value_with_time(id.with("at"), i as f32, time).clamp(0.0, (tabs.len() - 1) as f32);
    let (a, b) = (tabs[at.floor() as usize], tabs[at.ceil() as usize]);
    let f = at.fract();
    let x = egui::lerp(a.left()..=b.left(), f)..=egui::lerp(a.right()..=b.right(), f);
    let y = egui::lerp(a.bottom()..=b.bottom(), f);
    let line = Rect::from_x_y_ranges(x, y - 2.0..=y).shrink2(vec2(4.0, 0.0));
    ui.painter().rect_filled(line, 1.0, super::theme::ACCENT.gamma_multiply(k));
}
