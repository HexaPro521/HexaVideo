//! The program monitor: picture, on-screen handles and transport controls.

use super::*;
use egui::{Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

#[derive(Default)]
pub struct State {
    /// Resolution the preview is rendered at.
    pub size: (usize, usize),
    guides: bool,
    drag: Option<Grab>,
}

#[derive(Clone)]
struct Grab {
    id: Id,
    mode: Mode,
    from: Pos2,
    /// Clip as it was when the drag began.
    clip: Clip,
    center: Pos2,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Move,
    Scale,
    Rotate,
    /// The side of a shape: 0 top, 1 right, 2 bottom, 3 left.
    Side(usize),
}

/// The middle of a side.
fn middle(b: &[Pos2; 4], i: usize) -> Pos2 {
    b[i] + (b[(i + 1) % 4] - b[i]) / 2.0
}

impl App {
    pub(super) fn viewer_ui(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let bar = if self.fullscreen { 0.0 } else { 44.0 };
        let area = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - bar)).shrink(if bar > 0.0 { 10.0 } else { 0.0 });
        if area.width() < 20.0 || area.height() < 20.0 {
            return;
        }
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let k = (area.width() / pw).min(area.height() / ph);
        let r = Rect::from_center_size(area.center(), vec2(pw * k, ph * k));

        // Render no more pixels than are visible, in a few steps so that small
        // changes of the layout don't restart the decoders.
        let ppp = ui.ctx().pixels_per_point();
        let q = if self.prefs.quality > 0.0 {
            self.prefs.quality
        } else {
            // One thread does everything in a browser.
            let (moving, still) = if WEB { (640.0, 1280.0) } else { (1920.0, pw) };
            let limit = if self.playing.is_some() { moving } else { still } / pw.max(ph);
            let limit = if WEB { limit } else { limit * pw.max(ph) / pw };
            let need = (k * ppp).min(limit).min(1.0);
            [0.125, 0.25, 0.3333, 0.5, 0.6667].into_iter().find(|s| *s >= need * 0.9).unwrap_or(1.0f32)
        };
        let even = |v: f32| ((v * q / 2.0).round() as usize * 2).max(2);
        self.viewer.size = (even(pw), even(ph));

        let p = ui.painter_at(full);
        p.rect_filled(r, 0.0, Color32::BLACK);
        if let Some(t) = self.shown() {
            p.image(t, r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        if self.viewer.guides {
            for (s, a) in [(0.9, 90), (0.8, 60)] {
                let g = Rect::from_center_size(r.center(), r.size() * s);
                p.rect_stroke(g, 0.0, (1.0, Color32::from_white_alpha(a)), StrokeKind::Middle);
            }
            for i in 1..3 {
                let f = i as f32 / 3.0;
                let s = Stroke::new(1.0, Color32::from_white_alpha(45));
                p.vline(r.left() + r.width() * f, r.y_range(), s);
                p.hline(r.x_range(), r.top() + r.height() * f, s);
            }
        }
        if self.fullscreen {
            let resp = ui.allocate_rect(full, Sense::click());
            if resp.clicked() {
                if self.playing.is_some() { self.stop() } else { self.play(1.0) }
            }
            if self.touch || self.compact {
                let b = Rect::from_min_size(pos2(full.right() - 76.0, full.top() + 12.0), vec2(64.0, 34.0));
                if ui.put(b, egui::Button::new("Close")).clicked() {
                    self.set_fullscreen(&ui.ctx().clone(), false);
                }
            }
            return;
        }
        if self.tool != Tool::Path {
            self.finish_pen();
        }
        if self.playing.is_none() {
            self.handles(ui, r, k);
        }
        let bar_rect = Rect::from_min_max(pos2(full.left(), full.bottom() - bar), full.max);
        ui.painter().rect_filled(bar_rect, 0.0, theme::PANEL);
        let inner = bar_rect.shrink2(vec2(10.0, 6.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| self.transport(ui));
    }

    fn handles(&mut self, ui: &mut egui::Ui, r: Rect, k: f32) {
        let resp = ui.interact(r, ui.scope_id().with("canvas"), Sense::click_and_drag());
        if resp.clicked() || resp.drag_started() {
            self.keys.sel = None;
        }
        if self.tool == Tool::Path {
            return self.pen_ui(ui, &resp, r, k);
        }
        let (points, busy) = self.points_ui(ui, &resp, r, k);
        if busy {
            return;
        }
        let to = |q: [f32; 2]| r.min + vec2(q[0], q[1]) * k;
        let inside = |b: &[Pos2; 4], q: Pos2| {
            let side = |a: Pos2, c: Pos2| (c.x - a.x) * (q.y - a.y) - (c.y - a.y) * (q.x - a.x);
            let s: Vec<f32> = (0..4).map(|i| side(b[i], b[(i + 1) % 4])).collect();
            s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
        };
        let sel = self.primary();
        let on = sel.filter(|_| !points).and_then(|id| self.boxes.iter().find(|b| b.0 == id)).map(|b| (b.0, b.1.map(to)));
        let rot = on.map(|(_, b)| {
            let top = b[0] + (b[1] - b[0]) / 2.0;
            let c = b[0] + (b[2] - b[0]) / 2.0;
            // Keep the handle reachable for clips that fill the frame.
            let out = (top - c).normalized() * 24.0;
            let h = top + out;
            if r.contains(h) { h } else { top - out }
        });
        // A shape can be stretched by its sides.
        let sides: &[usize] = match sel.and_then(|id| self.p.clip(id)).map(|c| &c.kind) {
            Some(ClipKind::Shape(s)) if s.kind == ShapeKind::Line => &[1, 3],
            Some(ClipKind::Shape(_)) => &[0, 1, 2, 3],
            _ => &[],
        };
        if let Some((_, b)) = on {
            let p = ui.painter_at(r.expand(12.0));
            p.add(egui::Shape::closed_line(b.to_vec(), Stroke::new(1.5, theme::ACCENT)));
            for c in b {
                p.rect_filled(Rect::from_center_size(c, Vec2::splat(9.0)), 1.0, theme::ACCENT);
            }
            for i in sides {
                p.circle(middle(&b, *i), 4.0, Color32::WHITE, (1.5, theme::ACCENT));
            }
            p.circle(rot.unwrap(), 5.0, theme::PANEL, (1.5, theme::ACCENT));
        }
        let mode_at = |q: Pos2| -> Option<Mode> {
            let (_, b) = on?;
            let reach = if self.touch { 22.0 } else { 11.0 };
            if rot?.distance(q) < reach {
                Some(Mode::Rotate)
            } else if b.iter().any(|c| c.distance(q) < reach) {
                Some(Mode::Scale)
            } else if let Some(i) = sides.iter().find(|i| middle(&b, **i).distance(q) < reach) {
                Some(Mode::Side(*i))
            } else if inside(&b, q) {
                Some(Mode::Move)
            } else {
                None
            }
        };
        if let Some(m) = resp.hover_pos().and_then(mode_at) {
            ui.ctx().set_cursor_icon(match m {
                Mode::Move => egui::CursorIcon::Move,
                Mode::Scale => egui::CursorIcon::ResizeNwSe,
                Mode::Rotate => egui::CursorIcon::Alias,
                Mode::Side(_) => egui::CursorIcon::Crosshair,
            });
        }
        let topmost = |q: Pos2, s: &Self| s.boxes.iter().rev().find(|b| inside(&b.1.map(to), q)).map(|b| b.0);
        if resp.clicked() {
            if let Some(q) = resp.interact_pointer_pos() {
                self.sel = topmost(q, self).into_iter().collect();
            }
        }
        if resp.drag_started() {
            let q = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
            let hit = mode_at(q).map(|m| (sel.unwrap(), m)).or_else(|| topmost(q, self).map(|id| (id, Mode::Move)));
            if let Some((id, mode)) = hit {
                let locked = self.p.locate(id).is_none_or(|(t, _)| self.p.tracks[t].locked);
                if let (Some(c), false) = (self.p.clip(id).cloned(), locked) {
                    self.sel = [id].into();
                    let local = (self.playhead - c.start) as f64;
                    let mut center = r.center() + vec2(c.x.at(local), c.y.at(local)) * k;
                    if let (Mode::Side(_), Some((_, b))) = (mode, on) {
                        center = b[0] + (b[2] - b[0]) / 2.0;
                    }
                    self.viewer.drag = Some(Grab { id, mode, from: q, clip: c, center });
                }
            }
        }
        if let (Some(g), Some(q)) = (self.viewer.drag.clone(), resp.interact_pointer_pos()) {
            let f = self.playhead - g.clip.start;
            let local = f as f64;
            let free = ui.input(|i| i.modifiers.alt);
            let shift = ui.input(|i| i.modifiers.shift);
            let Some(c) = self.p.clip_mut(g.id) else { return };
            match g.mode {
                Mode::Move => {
                    let mut d = (q - g.from) / k;
                    if shift {
                        if d.x.abs() > d.y.abs() { d.y = 0.0 } else { d.x = 0.0 }
                    }
                    // Stick to the centre of the frame.
                    let snap = |v: f32| if v.abs() < 8.0 / k && !free { 0.0 } else { v.round() };
                    c.x.set(f, snap(g.clip.x.at(local) + d.x));
                    c.y.set(f, snap(g.clip.y.at(local) + d.y));
                }
                Mode::Scale => {
                    let ratio = q.distance(g.center) / g.from.distance(g.center).max(1.0);
                    let v = g.clip.scale.at(local) * ratio;
                    let v = if (v - 100.0).abs() < 1.5 && !free { 100.0 } else { v };
                    c.scale.set(f, v.clamp(1.0, 2000.0));
                }
                Mode::Side(i) => {
                    let (ClipKind::Shape(was), ClipKind::Shape(s)) = (&g.clip.kind, &mut c.kind) else { return };
                    // Both sides move, so the shape stays where it is.
                    let along = (g.from - g.center).normalized();
                    let ratio = (q - g.center).dot(along) / (g.from - g.center).length().max(1.0);
                    let (old, new) = if i % 2 == 1 { (&was.width, &mut s.width) } else { (&was.height, &mut s.height) };
                    new.set(f, (old.at(local) * ratio).round().clamp(1.0, 8000.0));
                }
                Mode::Rotate => {
                    let d = (q - g.center).angle() - (g.from - g.center).angle();
                    let mut v = g.clip.rotation.at(local) + d.to_degrees();
                    let step = if shift { 15.0 } else { 90.0 };
                    let near = (v / step).round() * step;
                    if shift || ((v - near).abs() < 2.0 && !free) {
                        v = near;
                    }
                    c.rotation.set(f, (v * 10.0).round() / 10.0);
                }
            }
        }
        if resp.drag_stopped() {
            self.viewer.drag = None;
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let w = ui.available_width();
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new(self.p.timecode(self.playhead)).monospace().size(16.0).color(theme::ACCENT));
            if w > 430.0 {
                let d = self.p.timecode(self.p.duration());
                ui.label(RichText::new(format!("/ {d}")).monospace().color(theme::DIM));
            }
            ui.add_space(6.0);
            if ui.button("⏮").on_hover_text("Previous edit (Up)").clicked() {
                self.jump(-1);
            }
            let icon = if self.playing.is_some() { "⏸" } else { "▶" };
            if ui.add(egui::Button::new(RichText::new(icon).size(16.0)).min_size(vec2(36.0, 26.0))).on_hover_text("Play / pause (Space)").clicked() {
                if self.playing.is_some() { self.stop() } else { self.play(1.0) }
            }
            if ui.button("⏭").on_hover_text("Next edit (Down)").clicked() {
                self.jump(1);
            }
            if !self.compact {
                ui.toggle_value(&mut self.looping, "Loop").on_hover_text("Loop the in/out range");
            }
            if let Some(r) = self.playing.filter(|r| *r != 1.0) {
                ui.label(format!("{r}x"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if w > 330.0 {
                    self.meter(ui);
                }
                if w > 560.0 {
                    ui.toggle_value(&mut self.viewer.guides, "Guides").on_hover_text("Safe areas and thirds");
                    let name = |q: f32| match q {
                        0.0 => "Auto",
                        1.0 => "Full",
                        0.5 => "1/2",
                        _ => "1/4",
                    };
                    let old = (self.prefs.quality, self.prefs.proxies);
                    let combo = egui::ComboBox::from_id_salt("quality").width(58.0).selected_text(name(self.prefs.quality)).show_ui(ui, |ui| {
                        for q in [0.0, 1.0, 0.5, 0.25] {
                            ui.selectable_value(&mut self.prefs.quality, q, name(q));
                        }
                        ui.separator();
                        ui.checkbox(&mut self.prefs.proxies, "Use proxies");
                    });
                    named(combo.response, "Preview resolution");
                    if old != (self.prefs.quality, self.prefs.proxies) {
                        self.save_prefs();
                    }
                }
            });
        });
    }

    fn meter(&mut self, ui: &mut egui::Ui) {
        let (r, resp) = ui.allocate_exact_size(vec2(if self.compact { 50.0 } else { 90.0 }, 16.0), Sense::hover());
        let l = self.player.levels();
        let p = ui.painter();
        for (i, v) in l.into_iter().enumerate() {
            let row = Rect::from_min_size(r.min + vec2(0.0, i as f32 * 9.0), vec2(r.width(), 7.0));
            p.rect_filled(row, 1.0, theme::BG);
            let k = ((20.0 * v.max(1e-5).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
            let c = if v > 0.89 {
                theme::PLAYHEAD
            } else if v > 0.5 {
                Color32::from_rgb(235, 200, 80)
            } else {
                Color32::from_rgb(90, 200, 120)
            };
            p.rect_filled(Rect::from_min_size(row.min, vec2(row.width() * k, 7.0)), 1.0, c);
        }
        resp.on_hover_text("Output level");
    }
}
