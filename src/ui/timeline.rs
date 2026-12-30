//! The timeline: ruler, tracks and all mouse editing.

use super::*;
use crate::audio::{Conform, PEAK, RATE};
use egui::{Align2, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

const RULER: f32 = 26.0;

pub struct View {
    /// Points per frame.
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
    pub fit_pending: bool,
    /// Zoom out if needed so this frame becomes visible.
    pub reveal: Option<i64>,
    /// Where the visible clips were last drawn.
    pub rects: Vec<(Id, Rect)>,
    width: f32,
    drag: Option<Drag>,
    pub(super) snapped: Option<i64>,
    /// On the way to another part or scale.
    glide: Option<Glide>,
    /// Where each clip was drawn last; none before the first time.
    placed: Option<HashMap<Id, Placed>>,
    /// Clips that were just removed.
    gone: Vec<(Placed, f64)>,
}

/// Zoom and first visible frame, from and to.
#[derive(Clone, Copy)]
struct Glide {
    from: (f32, f32),
    to: (f32, f32),
    since: Option<f64>,
}

#[derive(Clone, Copy)]
struct Placed {
    track: Id,
    start: i64,
    dur: i64,
    /// Place on the timeline in points, down from the first track.
    y: f32,
    h: f32,
    color: Color32,
    /// Where it still seems to be: frames, points and since when.
    off: (f32, f32, f64),
    born: f64,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 4.0, x: 0.0, y: 0.0, fit_pending: false, reveal: None, rects: vec![], width: 800.0, drag: None, snapped: None, glide: None, placed: None, gone: vec![] }
    }
}

impl View {
    pub fn zoom_by(&mut self, k: f32, anchor: i64) {
        self.glide = None;
        let at = anchor as f32 * self.zoom - self.x;
        let z = (self.zoom * k).clamp(0.002, 60.0);
        self.x = (anchor as f32 * z - at.clamp(0.0, self.width)).max(0.0);
        self.zoom = z;
    }

    /// The same, but gradually.
    pub fn glide_by(&mut self, k: f32, anchor: i64) {
        // Pressing again continues from where the last press leads.
        let now = (self.zoom, self.x);
        if let Some(g) = self.glide {
            (self.zoom, self.x) = (g.to.0, g.to.1 * g.to.0);
        }
        self.zoom_by(k, anchor);
        let to = (self.zoom, self.x);
        (self.zoom, self.x) = now;
        self.go(to.0, to.1);
    }

    fn go(&mut self, zoom: f32, x: f32) {
        self.glide = Some(Glide { from: (self.zoom, self.x / self.zoom), to: (zoom, x / zoom), since: None });
    }

    fn step(&mut self, ctx: &egui::Context) {
        if self.drag.is_some() {
            self.glide = None;
        }
        let Some(g) = &mut self.glide else { return };
        let since = *g.since.get_or_insert(ctx.input(|i| i.time));
        let k = motion::progress(ctx, since, motion::TRAVEL);
        // The visible stretch of time changes evenly.
        let z = if k < 1.0 { 1.0 / egui::lerp(1.0 / g.from.0..=1.0 / g.to.0, k) } else { g.to.0 };
        (self.zoom, self.x) = (z, egui::lerp(g.from.1..=g.to.1, k) * z);
        if k >= 1.0 {
            self.glide = None;
        }
    }
}

#[derive(Clone)]
enum Drag {
    /// Every variant that edits keeps the project from before the gesture and
    /// reapplies the whole change to it on each move.
    Move { orig: Arc<Project>, ids: Selection, from: i64, track: usize },
    Trim { orig: Arc<Project>, ids: Selection, edge: Edge, from: i64 },
    Slip { orig: Arc<Project>, ids: Selection, from: i64 },
    Fade { id: Id, edge: Edge },
    Marquee { from: Pos2, base: Selection },
    Scrub,
    Pan { from: Pos2, x: f32, y: f32 },
}

enum Hit {
    Body,
    Edge(Edge),
    Fade(Edge),
}

fn clip_color(k: &ClipKind) -> Color32 {
    match k {
        ClipKind::Video { .. } => Color32::from_rgb(52, 88, 140),
        ClipKind::Image { .. } => Color32::from_rgb(110, 80, 140),
        ClipKind::Audio { .. } => Color32::from_rgb(34, 98, 84),
        ClipKind::Text(_) => Color32::from_rgb(150, 82, 56),
        ClipKind::Shape(_) => Color32::from_rgb(140, 104, 40),
        ClipKind::Path(_) => Color32::from_rgb(54, 112, 108),
        ClipKind::Solid { .. } => Color32::from_rgb(96, 98, 112),
        ClipKind::Adjustment => Color32::from_rgb(132, 62, 104),
    }
}

impl App {
    /// Width of the track headers.
    fn head(&self) -> f32 {
        if self.compact { 84.0 } else { 132.0 }
    }

    pub(super) fn timeline_ui(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let bar = Rect::from_min_size(full.min, vec2(full.width(), if self.compact { 42.0 } else { 32.0 }));
        ui.painter().rect_filled(bar, 0.0, theme::PANEL);
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(8.0, 4.0))), |ui| self.toolbar(ui));

        let ruler = Rect::from_min_max(pos2(full.left() + self.head(), bar.bottom()), pos2(full.right(), bar.bottom() + RULER));
        let keys = self.keys_height(full.bottom() - ruler.bottom());
        let area = Rect::from_min_max(ruler.left_bottom(), full.max - vec2(0.0, keys));
        let heads = Rect::from_min_max(pos2(full.left(), ruler.bottom()), pos2(area.left(), area.bottom()));
        if area.width() < 20.0 || area.height() < 10.0 {
            return;
        }
        self.view.width = area.width();
        let total = self.p.duration();
        if self.view.fit_pending {
            self.view.fit_pending = false;
            let zoom = if total > 0 { ((area.width() - 60.0) / total as f32).clamp(0.002, 60.0) } else { self.view.zoom };
            self.view.go(zoom, 0.0);
            // A project that was just opened starts out that way.
            if self.view.placed.is_none() {
                (self.view.zoom, self.view.x, self.view.glide) = (zoom, 0.0, None);
            }
        }
        if let Some(e) = self.view.reveal.take() {
            if e as f32 * self.view.zoom - self.view.x > area.width() {
                self.view.go(self.view.zoom.min((area.width() - 60.0) / e as f32), 0.0);
            }
        }
        self.view.step(ui.ctx());
        // Follow the playhead a page at a time.
        if self.playing.is_some() && self.view.glide.is_none() {
            let x = self.playhead as f32 * self.view.zoom - self.view.x;
            if x < 0.0 || x > area.width() - 20.0 {
                self.view.go(self.view.zoom, (self.playhead as f32 * self.view.zoom - 40.0).max(0.0));
            }
        }

        // Video tracks from the top one down, then audio.
        let na = self.p.first_audio();
        let order: Vec<usize> = (0..na).rev().chain(na..self.p.tracks.len()).collect();
        let mut rows: Vec<(usize, Rect)> = vec![];
        let mut y = area.top() + 4.0 - self.view.y;
        for t in order {
            if t == na {
                y += 6.0;
            }
            let h = self.p.tracks[t].height;
            rows.push((t, Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), h))));
            y += h + 2.0;
        }
        let content = y + self.view.y - area.top();

        let resp = ui.interact(area, ui.scope_id().with("tracks"), Sense::click_and_drag());
        let rresp = ui.interact(ruler, ui.scope_id().with("ruler"), Sense::click_and_drag());
        self.scroll(ui, area.union(heads).union(ruler), content - area.height() + 20.0);

        self.draw_ruler(ui, ruler);
        let p = ui.painter_at(area);
        let mut rects = vec![];
        self.place(ui.ctx(), area, &rows);
        for (t, r) in &rows {
            let locked = self.p.tracks[*t].locked;
            p.rect_filled(*r, 0.0, if locked { Color32::from_gray(24) } else { theme::BG });
        }
        for (g, since) in &self.view.gone {
            let k = motion::progress(ui.ctx(), *since, motion::TRAVEL);
            let x = self.fx(area, g.start)..=self.fx(area, g.start + g.dur);
            let r = Rect::from_x_y_ranges(x, area.top() - self.view.y + g.y..=area.top() - self.view.y + g.y + g.h);
            let r = Rect::from_center_size(r.center(), vec2(r.width(), r.height() * (1.0 - 0.3 * k)));
            p.rect_filled(r, 3.0, g.color.gamma_multiply(0.8 * (1.0 - k)));
        }
        let (now, placed) = (ui.input(|i| i.time), self.view.placed.take().unwrap_or_default());
        for (t, r) in &rows {
            let tr = &self.p.tracks[*t];
            for (i, c) in tr.clips.iter().enumerate() {
                let cr = self.clip_rect(area, *r, c);
                let (mut at, mut p) = (cr, p.clone());
                if let Some(g) = placed.get(&c.id) {
                    let left = 1.0 - motion::progress(ui.ctx(), g.off.2, motion::TRAVEL);
                    at = at.translate(vec2(g.off.0 * self.view.zoom, g.off.1) * left);
                    let k = motion::progress(ui.ctx(), g.born, motion::TRAVEL);
                    if k < 1.0 {
                        at = Rect::from_center_size(at.center(), vec2(at.width(), at.height() * (0.75 + 0.25 * k)));
                        p.multiply_opacity(k);
                    }
                }
                if at.right() >= area.left() && at.left() <= area.right() {
                    self.draw_clip(&p, area, at, c, tr, i);
                }
                if cr.right() >= area.left() && cr.left() <= area.right() {
                    rects.push((c.id, cr));
                }
            }
        }
        self.view.placed = Some(placed);
        self.view.gone.retain(|g| now - g.1 < motion::TRAVEL as f64);
        self.view.rects = rects;
        if self.p.duration() == 0 {
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.compact { "Tap Media to add a clip" } else { "Double-click media or drag it here to start editing" },
                FontId::proportional(14.0),
                theme::DIM,
            );
        }
        self.range_shade(&p, area);
        self.heads(ui, heads, &rows);
        self.interact(ui, &resp, &rresp, area, &rows);
        self.drop_target(ui, &resp, area, &rows);

        self.keys_area = None;
        if keys > 0.0 {
            self.keys_ui(ui, Rect::from_min_max(pos2(full.left(), area.bottom()), full.max), area);
        }

        // Playhead and snap line on top of everything.
        let long = Rect::from_min_max(area.min, pos2(area.right(), full.bottom()));
        let p = ui.painter_at(long.union(ruler));
        if let Some(f) = self.view.snapped {
            p.vline(self.fx(area, f), long.y_range(), Stroke::new(1.0, theme::ACCENT));
        }
        let x = self.fx(area, self.playhead);
        p.vline(x, ruler.top() + 12.0..=long.bottom(), Stroke::new(1.5, theme::PLAYHEAD));
        let y = ruler.top() + 10.0;
        p.add(egui::Shape::convex_polygon(
            vec![pos2(x - 6.0, y), pos2(x + 6.0, y), pos2(x + 6.0, y + 7.0), pos2(x, y + 14.0), pos2(x - 6.0, y + 7.0)],
            theme::PLAYHEAD,
            Stroke::NONE,
        ));
    }

    /// Compare the clips with where they were drawn last, so that they travel
    /// to a new place, appear and disappear gradually.
    fn place(&mut self, ctx: &egui::Context, area: Rect, rows: &[(usize, Rect)]) {
        let now = ctx.input(|i| i.time);
        // A clip in the hand must not lag behind.
        let still = self.view.drag.is_some() || !motion::on(ctx);
        let Some(old) = self.view.placed.take().or_else(|| self.p.tracks.iter().all(|t| t.clips.is_empty()).then(HashMap::new)) else {
            self.view.placed = Some(self.placed(area, rows, f64::NEG_INFINITY));
            return;
        };
        let mut new = self.placed(area, rows, if still { f64::NEG_INFINITY } else { now });
        for (id, c) in &mut new {
            let Some(o) = old.get(id) else {
                // The second half of a cut was already there.
                if old.values().any(|o| o.track == c.track && o.start <= c.start && o.start + o.dur >= c.start + c.dur) {
                    c.born = f64::NEG_INFINITY;
                }
                continue;
            };
            c.born = o.born;
            c.off = o.off;
            let moved = (o.track, o.start) != (c.track, c.start);
            if still || o.dur != c.dur {
                c.off = (0.0, 0.0, f64::NEG_INFINITY);
            } else if moved {
                let left = 1.0 - motion::progress(ctx, o.off.2, motion::TRAVEL);
                let dy = if o.track != c.track { o.y - c.y } else { 0.0 };
                c.off = ((o.start - c.start) as f32 + o.off.0 * left, dy + o.off.1 * left, now);
            }
        }
        if still {
            self.view.gone.clear();
        } else {
            self.view.gone.extend(old.iter().filter(|(id, _)| !new.contains_key(id)).map(|(_, o)| (*o, now)));
        }
        self.view.placed = Some(new);
    }

    fn placed(&self, area: Rect, rows: &[(usize, Rect)], born: f64) -> HashMap<Id, Placed> {
        let mut all = HashMap::new();
        for (t, r) in rows {
            let track = &self.p.tracks[*t];
            for c in &track.clips {
                let y = r.top() - area.top() + self.view.y;
                let off = (0.0, 0.0, f64::NEG_INFINITY);
                let color = clip_color(&c.kind);
                all.insert(c.id, Placed { track: track.id, start: c.start, dur: c.dur, y, h: r.height(), color, off, born });
            }
        }
        all
    }

    pub(super) fn fx(&self, area: Rect, f: i64) -> f32 {
        area.left() + f as f32 * self.view.zoom - self.view.x
    }

    fn frame_at(&self, area: Rect, x: f32) -> i64 {
        ((x - area.left() + self.view.x) / self.view.zoom).floor() as i64
    }

    fn clip_rect(&self, area: Rect, row: Rect, c: &Clip) -> Rect {
        Rect::from_min_max(pos2(self.fx(area, c.start), row.top()), pos2(self.fx(area, c.end()), row.bottom()))
    }

    /// The same commands in a strip that scrolls sideways.
    fn compact_toolbar(&mut self, ui: &mut egui::Ui) {
        let any = !self.sel.is_empty();
        egui::ScrollArea::horizontal().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let b = |ui: &mut egui::Ui, on: bool, n: &str| ui.add_enabled(on, egui::Button::new(n)).clicked();
                if b(ui, !self.undo.is_empty(), "Undo") {
                    self.undo();
                }
                if b(ui, !self.redo.is_empty(), "Redo") {
                    self.redo();
                }
                if b(ui, self.p.duration() > 0, "Split") {
                    self.split_at_playhead();
                }
                if b(ui, any, "Delete") {
                    self.remove(false);
                }
                if b(ui, any, "Ripple delete") {
                    self.delete(true);
                }
                if b(ui, true, "Fit") {
                    self.view.fit_pending = true;
                }
                if named(ui.button("-"), "Zoom out").clicked() {
                    self.view.glide_by(1.0 / 1.6, self.playhead);
                }
                if named(ui.button("+"), "Zoom in").clicked() {
                    self.view.glide_by(1.6, self.playhead);
                }
                self.keys_button(ui);
                if b(ui, any, "Duplicate") {
                    self.duplicate();
                }
                if b(ui, true, "Freeze") {
                    self.freeze();
                }
                if b(ui, true, "Marker") {
                    self.toggle_marker();
                }
                ui.toggle_value(&mut self.looping, "Loop");
                ui.toggle_value(&mut self.snap, "Snap");
                let slip = self.tool == Tool::Slip;
                if ui.selectable_label(slip, "Slip").clicked() {
                    self.tool = if slip { Tool::Select } else { Tool::Slip };
                }
                let d = egui::DragValue::new(&mut self.p.master_volume).range(-60.0..=12.0).speed(0.1).suffix(" dB");
                named(ui.add(d.max_decimals(1)), "Master volume");
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        if self.compact {
            return self.compact_toolbar(ui);
        }
        ui.horizontal_centered(|ui| {
            let (mut places, mut chosen) = (vec![], None);
            for (t, n, h) in [
                (Tool::Select, "Select", "Move and trim clips (V)"),
                (Tool::Razor, "Razor", "Click a clip to cut it (C)"),
                (Tool::Slip, "Slip", "Drag to shift the footage inside a clip (Y)"),
                (Tool::Path, "Path", "Draw a path in the picture (P)"),
            ] {
                let r = ui.selectable_label(self.tool == t, n).on_hover_text(h);
                if r.clicked() {
                    if t == Tool::Path { self.add_path(self.playhead, paths::PathPick::Pen) } else { self.tool = t }
                }
                if self.tool == t {
                    chosen = Some(places.len());
                }
                places.push(r.rect);
            }
            motion::underline(ui, "tools", &places, chosen);
            ui.separator();
            ui.toggle_value(&mut self.snap, "Snap").on_hover_text("Snap to edges, markers and the playhead (N)");
            ui.separator();
            if ui.button("Split").on_hover_text("Split at the playhead (S)").clicked() {
                self.split_at_playhead();
            }
            if ui.button("Delete").on_hover_text("Del. Shift+Del closes the gap").clicked() {
                let ripple = ui.input(|i| i.modifiers.shift);
                self.remove(ripple);
            }
            if ui.button("Title").on_hover_text("Add a title at the playhead (T)").clicked() {
                self.add_title(self.playhead);
            }
            ui.menu_button("Shape", |ui| self.shape_menu(ui)).response.on_hover_text("Add a shape at the playhead");
            if ui.button("Marker").on_hover_text("Add or remove a marker (M)").clicked() {
                self.toggle_marker();
            }
            self.keys_button(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Fit").on_hover_text("Show the whole timeline (\\)").clicked() {
                    self.view.fit_pending = true;
                }
                let mut z = self.view.zoom.ln();
                ui.spacing_mut().slider_width = 130.0;
                let s = egui::Slider::new(&mut z, (0.01f32).ln()..=(40f32).ln()).show_value(false);
                if named(ui.add(s), "Zoom").on_hover_text(platform::keys("Zoom (Ctrl+wheel)")).changed() {
                    self.view.zoom_by(z.exp() / self.view.zoom, self.playhead);
                }
                ui.label(RichText::new("Zoom").color(theme::DIM));
                ui.add_space(8.0);
                let d = egui::DragValue::new(&mut self.p.master_volume).range(-60.0..=12.0).speed(0.1).suffix(" dB");
                named(ui.add(d.max_decimals(1)), "Master volume").on_hover_text("Master volume");
                ui.label(RichText::new("Master").color(theme::DIM));
            });
        });
    }

    pub(super) fn scroll(&mut self, ui: &egui::Ui, zone: Rect, max_y: f32) {
        self.view.y = self.view.y.clamp(0.0, max_y.max(0.0));
        let Some(q) = ui.ctx().pointer_hover_pos().filter(|q| zone.contains(*q)) else { return };
        if !ui.rect_contains_pointer(zone) {
            return;
        }
        let (d, z, shift) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta(), i.modifiers.shift));
        if z != 1.0 || d != egui::Vec2::ZERO {
            self.view.glide = None;
        }
        if z != 1.0 {
            let left = zone.left() + self.head();
            let at = (q.x - left).max(0.0);
            let f = (at + self.view.x) / self.view.zoom;
            self.view.zoom = (self.view.zoom * z).clamp(0.002, 60.0);
            self.view.x = (f * self.view.zoom - at).max(0.0);
        } else if d != egui::Vec2::ZERO {
            // A plain wheel scrolls through time unless there are tracks to scroll to.
            let vertical = max_y > 0.0 && !shift && d.x == 0.0;
            if vertical {
                self.view.y = (self.view.y - d.y).clamp(0.0, max_y);
            } else {
                let dx = if d.x != 0.0 { d.x } else { d.y };
                let end = (self.p.duration() as f32 * self.view.zoom - self.view.width * 0.3).max(0.0);
                self.view.x = (self.view.x - dx).clamp(0.0, end.max(self.view.x));
            }
        }
    }

    fn draw_ruler(&self, ui: &egui::Ui, r: Rect) {
        let p = ui.painter_at(r);
        p.rect_filled(r, 0.0, theme::PANEL);
        let fps = self.p.fps.get().round().max(1.0) as i64;
        let steps = [1, 2, 5, 10, fps, 2 * fps, 5 * fps, 10 * fps, 30 * fps, 60 * fps, 300 * fps, 600 * fps, 3600 * fps];
        let step = steps.into_iter().find(|s| *s as f32 * self.view.zoom >= 86.0).unwrap_or(3600 * fps).max(1);
        let first = self.frame_at(r, r.left()).max(0) / step;
        let mut i = first;
        loop {
            let x = self.fx(r, i * step);
            if x > r.right() {
                break;
            }
            p.vline(x, r.bottom() - 9.0..=r.bottom(), Stroke::new(1.0, theme::DIM));
            p.text(pos2(x + 4.0, r.top() + 3.0), Align2::LEFT_TOP, self.p.timecode(i * step), FontId::monospace(10.0), theme::DIM);
            for k in 1..4 {
                let x = x + step as f32 * self.view.zoom * k as f32 / 4.0;
                p.vline(x, r.bottom() - 4.0..=r.bottom(), Stroke::new(1.0, theme::LINE));
            }
            i += 1;
        }
        if self.p.in_point.is_some() || self.p.out_point.is_some() {
            let (a, b) = self.p.range();
            let bar = Rect::from_x_y_ranges(self.fx(r, a)..=self.fx(r, b), r.bottom() - 4.0..=r.bottom());
            p.rect_filled(bar, 0.0, theme::ACCENT);
        }
        for m in &self.p.markers {
            let x = self.fx(r, m.frame);
            let c = Color32::from_rgb(m.color[0], m.color[1], m.color[2]);
            let pts = vec![pos2(x - 5.0, r.top()), pos2(x + 5.0, r.top()), pos2(x, r.top() + 9.0)];
            p.add(egui::Shape::convex_polygon(pts, c, Stroke::NONE));
        }
    }

    fn range_shade(&self, p: &egui::Painter, area: Rect) {
        let dark = Color32::from_black_alpha(90);
        if let Some(a) = self.p.in_point {
            p.rect_filled(Rect::from_min_max(area.min, pos2(self.fx(area, a), area.bottom())), 0.0, dark);
        }
        if let Some(b) = self.p.out_point {
            p.rect_filled(Rect::from_min_max(pos2(self.fx(area, b), area.top()), area.max), 0.0, dark);
        }
    }

    fn draw_clip(&self, p: &egui::Painter, area: Rect, r: Rect, c: &Clip, tr: &Track, index: usize) {
        let base = clip_color(&c.kind);
        let selected = self.sel.contains(&c.id);
        let vis = r.intersect(area);
        let p = p.with_clip_rect(vis.expand(1.0));
        p.rect_filled(r, 3.0, base);
        let fps = self.p.fps.get();
        let media = c.kind.media().and_then(|m| self.p.media(m));
        let lost = media.is_some_and(|m| self.missing.contains(&m.path));
        let body = Rect::from_min_max(pos2(r.left(), r.top() + 16.0), pos2(r.right(), r.bottom() - 1.0));

        if let (false, Some(m)) = (c.kind.is_audio(), media) {
            if let Some((s, t)) = self.strips.get(&m.path).and_then(|s| Some((s, s.tex.as_ref()?))) {
                let tw = (body.height() * s.aspect).max(4.0);
                let mut i = ((vis.left() - r.left()) / tw).floor().max(0.0);
                while r.left() + i * tw < vis.right() {
                    let x = r.left() + i * tw;
                    let local = ((i + 0.5) * tw / self.view.zoom).min(c.dur as f32) as f64;
                    let k = ((c.src_time(local, fps) / s.secs_per) as usize).min(s.count - 1) as f32;
                    let n = s.count as f32;
                    let uv = Rect::from_min_max(pos2(k / n, 0.0), pos2((k + 1.0) / n, 1.0));
                    p.image(t.id(), Rect::from_min_size(pos2(x, body.top()), vec2(tw, body.height())), uv, Color32::WHITE);
                    i += 1.0;
                }
            }
        }
        if let (true, Some(m)) = (c.kind.is_audio(), media) {
            match Store::global().get(&m.path, 1.0) {
                Conform::Ready(a) => {
                    let (mid, half) = (body.center().y, body.height() / 2.0);
                    let per = c.speed / fps * RATE as f64 / PEAK as f64 / self.view.zoom as f64;
                    let start = c.src_in * RATE as f64 / PEAK as f64;
                    let len = c.dur as f64 * self.view.zoom as f64;
                    let color = Color32::from_rgb(120, 214, 178);
                    let mut x = vis.left().floor().max(r.left());
                    while x < vis.right() {
                        let l = (x - r.left()) as f64;
                        let l = if c.reverse { len - l - 1.0 } else { l }.max(0.0);
                        let i0 = (start + l * per) as usize;
                        let i1 = ((start + (l + 1.0) * per) as usize).max(i0 + 1).min(a.peaks.len());
                        if i0 < i1 {
                            let g = audio::db(c.volume.at((x - r.left()) as f64 / self.view.zoom as f64));
                            let (lo, hi) = a.peaks[i0..i1].iter().fold((0i8, 0i8), |v, q| (v.0.min(q[0]), v.1.max(q[1])));
                            let y = |v: i8| mid - (v as f32 / 127.0 * g).clamp(-1.0, 1.0) * half;
                            p.vline(x + 0.5, y(hi) - 0.5..=y(lo) + 0.5, Stroke::new(1.0, color));
                        }
                        x += 1.0;
                    }
                }
                Conform::Pending => {
                    p.text(body.center(), Align2::CENTER_CENTER, "Preparing sound...", FontId::proportional(11.0), theme::TEXT);
                }
                Conform::Failed => {
                    p.text(body.center(), Align2::CENTER_CENTER, "No sound", FontId::proportional(11.0), theme::ERROR);
                }
            }
        }

        // Fades drawn as the part that is cut away.
        let shade = Color32::from_black_alpha(130);
        let z = self.view.zoom;
        if c.fade_in > 0 {
            let x = r.left() + c.fade_in as f32 * z;
            p.add(egui::Shape::convex_polygon(vec![body.left_top(), pos2(x, body.top()), body.left_bottom()], shade, Stroke::NONE));
        }
        if c.fade_out > 0 {
            let x = r.right() - c.fade_out as f32 * z;
            p.add(egui::Shape::convex_polygon(vec![pos2(x, body.top()), body.right_top(), body.right_bottom()], shade, Stroke::NONE));
        }
        let covered = tr.clips.get(index + 1).is_some_and(|n| n.start == c.end() && n.trans_in.is_some());
        let zones = [(c.trans_in, true), (c.trans_out.filter(|_| !covered), false)];
        for (t, at_start) in zones.into_iter().filter_map(|(t, s)| Some((t?, s))) {
            let w = t.dur as f32 * z;
            let x = if at_start { r.left() } else { r.right() - w };
            let q = Rect::from_min_size(pos2(x, body.top()), vec2(w, body.height()));
            p.rect_filled(q, 2.0, theme::ACCENT.gamma_multiply(0.27));
            p.rect_stroke(q, 2.0, (1.0, theme::ACCENT), StrokeKind::Inside);
            let (a, b) = if at_start { (q.left_bottom(), q.right_top()) } else { (q.left_top(), q.right_bottom()) };
            p.line_segment([a, b], (1.0, theme::ACCENT));
        }
        // Animations: a bar along the bottom that points where the clip comes to rest.
        for (a, at_start) in [(c.anim_in, true), (c.anim_out, false)] {
            let Some(a) = a else { continue };
            let w = (a.dur as f32 * z).min(r.width());
            let (from, to) = if at_start { (r.left(), r.left() + w) } else { (r.right(), r.right() - w) };
            let y = r.bottom() - 1.0;
            p.add(egui::Shape::convex_polygon(vec![pos2(from, y), pos2(to, y), pos2(to, y - 5.0)], theme::MOTION, Stroke::NONE));
        }
        if !c.enabled || tr.muted {
            p.rect_filled(r, 3.0, Color32::from_black_alpha(140));
        }
        let mut name = c.name.clone();
        if let ClipKind::Text(t) = &c.kind {
            name = t.text.replace('\n', " ");
        }
        if c.speed != 1.0 && c.speed > 0.0 {
            name += &format!("  {:.0}%", c.speed * 100.0);
        }
        if c.reverse {
            name += "  reversed";
        }
        if c.effects.iter().any(|e| e.enabled) {
            name += "  fx";
        }
        if let Some(a) = c.anim_loop {
            name += &format!("  {}", a.kind.label().to_lowercase());
        }
        if lost {
            name = format!("MISSING: {name}");
        }
        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 16.0)), 3.0, base.gamma_multiply(0.85).to_opaque());
        // Keep the name readable when the clip starts off screen.
        let tx = r.left().max(area.left()) + 5.0;
        let col = if lost { theme::ERROR } else { Color32::WHITE };
        p.text(pos2(tx, r.top() + 1.5), Align2::LEFT_TOP, name, FontId::proportional(11.0), col);
        if selected {
            for f in c.key_frames() {
                let o = pos2(r.left() + f as f32 * z, r.bottom() - 6.0);
                if vis.contains(o) {
                    let d = [vec2(0.0, -4.0), vec2(4.0, 0.0), vec2(0.0, 4.0), vec2(-4.0, 0.0)].map(|v| o + v).to_vec();
                    p.add(egui::Shape::convex_polygon(d, theme::ACCENT, Stroke::new(1.0, Color32::BLACK)));
                }
            }
        }
        let lit = motion::glow(p.ctx(), egui::Id::unique(("selected", c.id)), selected);
        if lit < 1.0 {
            p.rect_stroke(r, 3.0, (1.0, Color32::from_black_alpha(160)), StrokeKind::Inside);
        }
        if lit > 0.0 {
            p.rect_stroke(r, 3.0, (2.0, theme::ACCENT.gamma_multiply(lit)), StrokeKind::Inside);
        }
        if selected {
            if r.width() > 50.0 {
                for x in [r.left() + c.fade_in as f32 * z, r.right() - c.fade_out as f32 * z] {
                    p.circle(pos2(x.clamp(r.left() + 5.0, r.right() - 5.0), body.top() + 4.0), 4.0, Color32::WHITE, (1.0, Color32::BLACK));
                }
            }
        }
    }

    fn heads(&mut self, ui: &mut egui::Ui, zone: Rect, rows: &[(usize, Rect)]) {
        ui.painter_at(zone).rect_filled(zone, 0.0, theme::PANEL);
        let mut remove = None;
        let mut add = None;
        for (t, row) in rows {
            let r = Rect::from_min_max(pos2(zone.left(), row.top()), pos2(zone.right() - 2.0, row.bottom()));
            if !r.intersects(zone) {
                continue;
            }
            let tr = &mut self.p.tracks[*t];
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 3.0))).id_salt(tr.id));
            child.set_clip_rect(zone);
            child.painter().rect_filled(r, 0.0, theme::RAISED);
            child.spacing_mut().item_spacing = vec2(3.0, 2.0);
            child.spacing_mut().button_padding = vec2(4.0, 1.0);
            let audio = tr.kind == TrackKind::Audio;
            let compact = self.compact;
            if compact {
                child.spacing_mut().interact_size.y = 22.0;
                if r.height() > 44.0 {
                    child.label(RichText::new(&tr.name).size(11.0).color(theme::DIM));
                }
            }
            child.horizontal(|ui| {
                let name = egui::TextEdit::singleline(&mut tr.name).frame(egui::Frame::NONE).desired_width(38.0);
                if !compact {
                    named(ui.add(name), "Track name");
                }
                let (n, h) = if audio { ("M", "Mute") } else { ("H", "Hide") };
                ui.toggle_value(&mut tr.muted, n).on_hover_text(h);
                ui.toggle_value(&mut tr.solo, "S").on_hover_text("Solo: only this track");
                ui.toggle_value(&mut tr.locked, "L").on_hover_text("Lock: protect from changes");
            });
            if audio && r.height() > if compact { 80.0 } else { 40.0 } {
                let d = egui::DragValue::new(&mut tr.volume).range(-60.0..=12.0).speed(0.1).suffix(" dB").max_decimals(1);
                named(child.add(d), "Track volume").on_hover_text("Track volume");
            }
            let bg = ui.interact(r.intersect(zone), ui.scope_id().with(("head", tr.id)), Sense::click());
            bg.context_menu(|ui| {
                if ui.button("Add video track").clicked() {
                    add = Some(TrackKind::Video);
                    ui.close();
                }
                if ui.button("Add audio track").clicked() {
                    add = Some(TrackKind::Audio);
                    ui.close();
                }
                if ui.add_enabled(!tr.locked, egui::Button::new("Delete track")).clicked() {
                    remove = Some(*t);
                    ui.close();
                }
            });
            // Drag the lower edge to change the height.
            let grip = Rect::from_min_max(pos2(r.left(), r.bottom() - 3.0), pos2(r.right(), r.bottom() + 3.0));
            let g = ui.interact(grip.intersect(zone), ui.scope_id().with(("grip", tr.id)), Sense::drag());
            if g.hovered() || g.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            tr.height = (tr.height + g.drag_delta().y).clamp(28.0, 220.0);
        }
        if let Some(k) = add {
            self.p.add_track(k);
        }
        if let Some(t) = remove {
            let kind = self.p.tracks[t].kind;
            if self.p.tracks.iter().filter(|x| x.kind == kind).count() > 1 {
                self.p.tracks.remove(t);
            } else {
                self.say("The last track of a kind can't be deleted.");
            }
        }
    }

    /// Clip and part of it under the pointer.
    fn hit(&self, area: Rect, rows: &[(usize, Rect)], q: Pos2) -> Option<(usize, Id, Hit)> {
        let (t, row) = rows.iter().find(|(_, r)| r.y_range().contains(q.y))?;
        let wide = if self.touch { 3.0 } else { 1.0 };
        let near = |c: &&Clip| self.clip_rect(area, *row, c).expand2(vec2(3.0 * wide, 0.0)).contains(q);
        let clips = &self.p.tracks[*t].clips;
        // Prefer the clip actually under the pointer over one whose edge is near.
        let c = clips.iter().find(|c| self.clip_rect(area, *row, c).contains(q)).or_else(|| clips.iter().find(near))?;
        let r = self.clip_rect(area, *row, c);
        if self.sel.contains(&c.id) && r.width() > 50.0 && (q.y - r.top() - 20.0).abs() < 7.0 * wide.min(1.6) {
            let fx = [r.left() + c.fade_in as f32 * self.view.zoom, r.right() - c.fade_out as f32 * self.view.zoom];
            for (x, e) in fx.into_iter().zip([Edge::Start, Edge::End]) {
                let x = x.clamp(r.left() + 5.0, r.right() - 5.0);
                // Edge trimming keeps the outermost few points for itself.
                if (q.x - x).abs() < 6.0 * wide && q.x > r.left() + 2.0 && q.x < r.right() - 2.0 {
                    return Some((*t, c.id, Hit::Fade(e)));
                }
            }
        }
        let grab = (r.width() / 4.0).clamp(2.0, 7.0 * wide);
        let h = if q.x < r.left() + grab {
            Hit::Edge(Edge::Start)
        } else if q.x > r.right() - grab {
            Hit::Edge(Edge::End)
        } else {
            Hit::Body
        };
        Some((*t, c.id, h))
    }

    /// Snap a frame offset so that one of `edges` lands on a snap point.
    fn snap_offset(&mut self, orig: &Project, except: &Selection, edges: &[i64], d: i64) -> i64 {
        self.view.snapped = None;
        if !self.snap {
            return d;
        }
        let reach = (9.0 / self.view.zoom).max(0.5) as f64;
        let pts = orig.snap_points(except, self.playhead);
        let mut best: Option<(i64, i64)> = None;
        for e in edges {
            let want = e + d;
            let i = pts.partition_point(|p| *p < want);
            for p in pts[i.saturating_sub(1)..(i + 1).min(pts.len())].iter() {
                let off = p - want;
                if off.abs() as f64 <= reach && best.is_none_or(|b| off.abs() < b.0.abs()) {
                    best = Some((off, *p));
                }
            }
        }
        match best {
            Some((off, p)) => {
                self.view.snapped = Some(p);
                d + off
            }
            None => d,
        }
    }

    fn interact(&mut self, ui: &mut egui::Ui, resp: &egui::Response, ruler: &egui::Response, area: Rect, rows: &[(usize, Rect)]) {
        let (mods, press) = ui.input(|i| (i.modifiers, i.pointer.press_origin()));
        let pos = ui.ctx().pointer_interact_pos();

        // Ruler: scrubbing.
        if ruler.drag_started() || ruler.clicked() {
            self.view.drag = Some(Drag::Scrub);
        }
        if let (Some(Drag::Scrub), Some(q)) = (&self.view.drag, pos) {
            let raw = ((q.x - area.left() + self.view.x) / self.view.zoom).round() as i64;
            let f = if mods.shift { self.snap_offset(&self.p.clone(), &Selection::new(), &[0], raw) } else { raw };
            if f != self.playhead {
                self.seek(f);
            }
            if !ui.input(|i| i.pointer.any_down()) {
                self.view.drag = None;
                self.view.snapped = None;
            }
            return;
        }

        if let Some(q) = resp.hover_pos().filter(|_| self.view.drag.is_none()) {
            let icon = match (self.tool, self.hit(area, rows, q)) {
                (Tool::Razor, Some(_)) => Some(CursorIcon::Crosshair),
                (Tool::Slip, Some(_)) => Some(CursorIcon::ResizeColumn),
                (_, Some((_, _, Hit::Edge(_)))) => Some(CursorIcon::ResizeHorizontal),
                (_, Some((_, _, Hit::Fade(_)))) => Some(CursorIcon::PointingHand),
                _ => None,
            };
            if let Some(i) = icon {
                ui.ctx().set_cursor_icon(i);
            }
        }

        let links = |s: &Self, id: Id| -> Selection {
            if mods.alt { [id].into() } else { s.p.with_links(&[id].into()) }
        };
        if resp.clicked() || resp.drag_started() {
            // From here on Delete means the clip again.
            (self.keys.sel, self.paths.node) = (None, None);
        }
        if resp.clicked() {
            let q = resp.interact_pointer_pos().unwrap_or_default();
            let hit = self.hit(area, rows, q);
            match (self.tool, hit) {
                (Tool::Razor, Some((_, id, _))) => {
                    let mut at = ((q.x - area.left() + self.view.x) / self.view.zoom).round() as i64;
                    if self.snap && (self.fx(area, self.playhead) - q.x).abs() < 8.0 {
                        at = self.playhead;
                    }
                    let ids = links(self, id);
                    self.p.split(&ids, at);
                }
                (_, Some((_, id, _))) => {
                    let ids = links(self, id);
                    if mods.command || mods.shift {
                        if self.sel.contains(&id) {
                            self.sel.retain(|i| !ids.contains(i));
                        } else {
                            self.sel.extend(ids);
                        }
                    } else {
                        self.sel = ids;
                    }
                }
                (_, None) => {
                    self.sel.clear();
                    self.seek(self.frame_at(area, q.x));
                }
            }
        }
        if resp.double_clicked() {
            if let Some((_, id, _)) = resp.interact_pointer_pos().and_then(|q| self.hit(area, rows, q)) {
                if let Some(s) = self.p.clip(id).map(|c| c.start) {
                    self.seek(s);
                }
            }
        }
        if resp.secondary_clicked() {
            if let Some((_, id, _)) = resp.interact_pointer_pos().and_then(|q| self.hit(area, rows, q)) {
                if !self.sel.contains(&id) {
                    self.sel = links(self, id);
                }
            }
        }
        let gap = resp.interact_pointer_pos().filter(|_| resp.secondary_clicked());
        if let Some(q) = gap {
            let at = self.frame_at(area, q.x);
            let t = rows.iter().find(|(_, r)| r.y_range().contains(q.y)).map(|r| r.0);
            ui.data_mut(|d| d.insert_temp(egui::Id::unique("gap"), t.map(|t| (t, at))));
        }
        resp.context_menu(|ui| {
            self.clip_menu(ui);
            ui.separator();
            let g = ui.data(|d| d.get_temp::<Option<(usize, i64)>>(egui::Id::unique("gap"))).flatten();
            let free = g.filter(|(t, at)| self.p.tracks.get(*t).is_some_and(|t| t.clip_at(*at).is_none()));
            if ui.add_enabled(free.is_some(), egui::Button::new("Close gap here")).clicked() {
                let (t, at) = free.unwrap();
                self.p.close_gap(t, at);
                ui.close();
            }
        });

        // A second finger turns whatever was going on into a pinch.
        if let Some(m) = ui.input(|i| i.multi_touch()) {
            if let Some(Drag::Move { orig, .. } | Drag::Trim { orig, .. } | Drag::Slip { orig, .. }) = self.view.drag.take() {
                self.p = (*orig).clone();
            }
            self.view.snapped = None;
            self.view.glide = None;
            self.view.x = (self.view.x - m.translation_delta.x).max(0.0);
            return;
        }
        if resp.drag_started_by(egui::PointerButton::Middle) {
            self.view.drag = pos.map(|from| Drag::Pan { from, x: self.view.x, y: self.view.y });
        } else if resp.drag_started_by(egui::PointerButton::Primary) {
            let q = press.unwrap_or_default();
            let from = self.frame_at(area, q.x);
            let orig = Arc::new(self.p.clone());
            let hit = self.hit(area, rows, q);
            // Fingers have no wheel: only a selected clip can be dragged, and
            // dragging anywhere else moves the view.
            if self.touch && self.tool != Tool::Slip && !hit.as_ref().is_some_and(|h| self.sel.contains(&h.1)) {
                self.view.drag = Some(Drag::Pan { from: q, x: self.view.x, y: self.view.y });
                return;
            }
            self.view.drag = Some(match hit {
                Some((t, id, hit)) if !self.p.tracks[t].locked && self.tool != Tool::Razor => {
                    if !self.sel.contains(&id) {
                        self.sel = links(self, id);
                    }
                    match hit {
                        _ if self.tool == Tool::Slip => Drag::Slip { orig, ids: links(self, id), from },
                        Hit::Fade(edge) => Drag::Fade { id, edge },
                        Hit::Edge(edge) => {
                            // Only trim linked clips whose edge lines up.
                            let key = |c: &Clip| if edge == Edge::Start { c.start } else { c.end() };
                            let at = self.p.clip(id).map(key);
                            let mut ids = links(self, id);
                            ids.retain(|i| self.p.clip(*i).map(key) == at);
                            Drag::Trim { orig, ids, edge, from }
                        }
                        Hit::Body => {
                            let ids = if mods.alt { self.sel.clone() } else { self.linked() };
                            Drag::Move { orig, ids, from, track: t }
                        }
                    }
                }
                Some(_) => return,
                None => {
                    let base = if mods.command || mods.shift { self.sel.clone() } else { Selection::new() };
                    Drag::Marquee { from: q, base }
                }
            });
        }

        let Some(drag) = self.view.drag.clone() else { return };
        if !ui.input(|i| i.pointer.any_down()) {
            self.view.drag = None;
            self.view.snapped = None;
            return;
        }
        let Some(q) = pos else { return };
        // Dragging against the border scrolls.
        if !matches!(drag, Drag::Pan { .. }) {
            let over = (q.x - area.right()).max(0.0) - (area.left() - q.x).max(0.0);
            if over != 0.0 {
                self.view.x = (self.view.x + over.clamp(-20.0, 20.0)).max(0.0);
                ui.ctx().request_repaint();
            }
        }
        let now = self.frame_at(area, q.x);
        match drag {
            Drag::Pan { from, x, y } => {
                self.view.x = (x - (q.x - from.x)).max(0.0);
                self.view.y = (y - (q.y - from.y)).max(0.0);
            }
            Drag::Move { orig, ids, from, track } => {
                let edges: Vec<i64> = ids.iter().filter_map(|i| orig.clip(*i)).flat_map(|c| [c.start, c.end()]).collect();
                let d = self.snap_offset(&orig, &ids, &edges, now - from);
                let to = rows.iter().find(|(_, r)| r.y_range().contains(q.y)).map(|r| r.0);
                let same_kind = |t: &usize| orig.tracks[*t].kind == orig.tracks[track].kind;
                let dt = to.filter(same_kind).map_or(0, |t| t as i32 - track as i32);
                self.p = (*orig).clone();
                self.p.move_clips(&ids, d, dt);
            }
            Drag::Trim { orig, ids, edge, from } => {
                let key = |c: &Clip| if edge == Edge::Start { c.start } else { c.end() };
                let edges: Vec<i64> = ids.iter().filter_map(|i| orig.clip(*i)).map(key).collect();
                let d = self.snap_offset(&orig, &ids, &edges, now - from);
                self.p = (*orig).clone();
                self.p.trim(&ids, edge, d, mods.command);
                let c = ids.iter().filter_map(|i| self.p.clip(*i)).next();
                if let Some(c) = c {
                    let o = orig.clip(c.id).map_or(0, |o| c.dur - o.dur);
                    let t = format!("{}  ({}{})", self.p.timecode(c.dur), if o < 0 { "-" } else { "+" }, self.p.timecode(o.abs()));
                    tip(ui, q, &t);
                }
            }
            Drag::Slip { orig, ids, from } => {
                self.p = (*orig).clone();
                self.p.slip(&ids, from - now);
                if let Some(c) = ids.iter().filter_map(|i| self.p.clip(*i)).next() {
                    tip(ui, q, &format!("Source in {}", self.p.timecode((c.src_in * self.p.fps.get()).round() as i64)));
                }
            }
            Drag::Fade { id, edge } => {
                let Some(c) = self.p.clip_mut(id) else { return };
                let v = match edge {
                    Edge::Start => {
                        c.fade_in = (now - c.start).clamp(0, c.dur - c.fade_out);
                        c.fade_in
                    }
                    Edge::End => {
                        c.fade_out = (c.end() - now - 1).clamp(0, c.dur - c.fade_in);
                        c.fade_out
                    }
                };
                tip(ui, q, &format!("Fade {:.2} s", v as f64 / self.p.fps.get()));
            }
            Drag::Marquee { from, base } => {
                let m = Rect::from_two_pos(from, q);
                let mut s = base;
                for (t, row) in rows {
                    for c in &self.p.tracks[*t].clips {
                        if self.clip_rect(area, *row, c).intersects(m) {
                            s.insert(c.id);
                        }
                    }
                }
                self.sel = s;
                let p = ui.painter_at(area);
                p.rect(m, 0.0, Color32::from_white_alpha(18), (1.0, theme::ACCENT), StrokeKind::Inside);
            }
            Drag::Scrub => {}
        }
    }

    fn drop_target(&mut self, ui: &egui::Ui, resp: &egui::Response, area: Rect, rows: &[(usize, Rect)]) {
        let Some(q) = ui.ctx().pointer_interact_pos().filter(|q| area.contains(*q)) else { return };
        let Some(hover) = resp.dnd_hover_payload::<Payload>().or_else(|| egui::DragAndDrop::payload::<Payload>(ui.ctx())) else {
            return;
        };
        let raw = self.frame_at(area, q.x).max(0);
        let row = rows.iter().find(|(_, r)| r.y_range().contains(q.y)).copied();
        let hit = self.hit(area, rows, q).map(|h| h.1);
        let p = ui.painter_at(area);
        let placing = matches!(*hover, Payload::Media(_) | Payload::Title | Payload::Shape(_) | Payload::Path(_) | Payload::Solid | Payload::Adjustment);
        let mut at = raw;
        if placing {
            let len = match &*hover {
                Payload::Media(id) => self.p.media(*id).map_or(1, |m| {
                    let secs = if m.kind == MediaKind::Image { 5.0 } else { m.duration };
                    (secs * self.p.fps.get()) as i64
                }),
                _ => (5.0 * self.p.fps.get()) as i64,
            };
            at = self.snap_offset(&self.p.clone(), &Selection::new(), &[0, len], raw).max(0);
            let y = row.map_or(area.y_range(), |r| r.1.y_range());
            let g = Rect::from_x_y_ranges(self.fx(area, at)..=self.fx(area, at + len), y);
            p.rect(g, 3.0, theme::ACCENT.gamma_multiply(0.2), (1.5, theme::ACCENT), StrokeKind::Inside);
        } else if let (Some(id), Some((_, r))) = (hit, row) {
            let c = self.p.clip(id).unwrap();
            let mut g = self.clip_rect(area, r, c);
            if matches!(*hover, Payload::Transition(_)) {
                // Show which end will receive it.
                let w = (g.width() / 2.0).min(40.0);
                if q.x < g.center().x { g.set_right(g.left() + w) } else { g.set_left(g.right() - w) }
            }
            p.rect(g, 3.0, theme::ACCENT.gamma_multiply(0.24), (2.0, theme::ACCENT), StrokeKind::Inside);
        }
        if resp.dnd_release_payload::<Payload>().is_none() {
            return;
        }
        self.view.snapped = None;
        match &*hover {
            Payload::Media(id) => {
                let insert = ui.input(|i| i.modifiers.command);
                self.sel = self.p.place_media(*id, row.map(|r| r.0), at, insert);
                self.after_place();
            }
            Payload::Title => self.add_title(at),
            Payload::Shape(k) => self.add_shape(at, *k),
            Payload::Path(k) => self.add_path(at, *k),
            Payload::Solid => self.add_solid(at),
            Payload::Adjustment => self.add_adjustment(at),
            Payload::Effect(k) => {
                if let Some(id) = hit {
                    self.sel = self.p.with_links(&[id].into());
                    self.add_effect(&[id].into(), *k);
                }
            }
            Payload::Animate(a) => {
                if let Some(id) = hit {
                    self.sel = self.p.with_links(&[id].into());
                    self.add_animation(&[id].into(), *a);
                }
            }
            Payload::Transition(k) => {
                if let Some(id) = hit {
                    self.add_transition(id, raw, *k);
                }
            }
        }
    }
}

pub(super) fn tip(ui: &egui::Ui, q: Pos2, s: &str) {
    let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drag-tip")));
    let g = p.layout_no_wrap(s.into(), FontId::monospace(12.0), theme::TEXT);
    let r = Rect::from_min_size(q + vec2(14.0, -30.0), g.size() + vec2(12.0, 8.0));
    p.rect(r, 4.0, theme::BG, (1.0, theme::LINE), StrokeKind::Inside);
    p.galley(r.min + vec2(6.0, 4.0), g, theme::TEXT);
}
