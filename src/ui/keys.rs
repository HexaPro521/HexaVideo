//! The keyframes of the selected clip, one lane per value, under the tracks.

use super::*;
use egui::{Align2, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};


#[derive(Default)]
pub struct State {
    /// Shown or hidden by hand; otherwise shown when there are any.
    pub shown: Option<bool>,
    /// The chosen keyframes: the clip, and lanes with frames.
    pub sel: Option<(Id, Vec<(String, i64)>)>,
    y: f32,
    drag: Option<Drag>,
}

#[derive(Clone)]
enum Drag {
    Keys { orig: Box<Clip>, sel: Vec<(String, i64)>, from: i64 },
    Marquee { from: Pos2, base: Vec<(String, i64)> },
    Pan { from: Pos2, x: f32, y: f32 },
}

struct Lane {
    name: String,
    keys: Vec<(i64, Ease)>,
    /// The value whose course is drawn.
    param: Param,
}

/// The values of a clip that move, in a fixed order.
fn lanes(c: &Clip) -> Vec<Lane> {
    let mut c = c.clone();
    let mut out: Vec<Lane> = vec![];
    for (name, p) in c.named_params().into_iter().filter(|p| p.1.animated()) {
        let keys = p.keys.iter().map(|k| (k.frame, k.ease));
        match out.iter_mut().find(|l| l.name == name) {
            Some(l) => {
                l.keys.extend(keys);
                l.keys.sort_by_key(|k| k.0);
                l.keys.dedup_by_key(|k| k.0);
                // Show one that really changes.
                let flat = |p: &Param| p.keys.iter().all(|k| k.value == p.keys[0].value);
                if flat(&l.param) && !flat(p) {
                    l.param = p.clone();
                }
            }
            None => out.push(Lane { keys: keys.collect(), param: p.clone(), name }),
        }
    }
    out
}

/// What can be given keyframes, without what has no effect on this clip.
fn choices(c: &Clip) -> Vec<String> {
    let sound = |n: &str| matches!(n, "Volume" | "Pan");
    let mut v: Vec<String> = vec![];
    for (n, _) in c.clone().named_params() {
        let fits = match &c.kind {
            ClipKind::Audio { .. } => sound(&n),
            ClipKind::Adjustment => n == "Opacity" || n.contains(':'),
            ClipKind::Path(_) => !sound(&n) && !n.starts_with("Crop"),
            _ => !sound(&n),
        };
        if fits && !v.contains(&n) {
            v.push(n);
        }
    }
    v
}

impl App {
    fn lane_height(&self) -> f32 {
        if self.compact { 32.0 } else { 24.0 }
    }

    fn keys_bar(&self) -> f32 {
        if self.compact { 42.0 } else { 26.0 }
    }

    /// Whether the lanes are on screen, for the button that shows them.
    pub(super) fn keys_open(&self) -> bool {
        let Some(c) = self.primary().and_then(|i| self.p.clip(i)) else { return false };
        self.keys.shown.unwrap_or_else(|| c.clone().params_mut().iter().any(|p| p.animated()))
    }

    pub(super) fn keys_button(&mut self, ui: &mut egui::Ui) {
        let mut on = self.keys_open();
        let r = ui.add_enabled_ui(!self.sel.is_empty(), |ui| ui.toggle_value(&mut on, "Keyframes")).inner;
        if r.on_hover_text("Show the keyframes of the selected clip").clicked() {
            self.keys.shown = Some(on);
        }
    }

    /// Room that the lanes take from the tracks.
    pub(super) fn keys_height(&self, room: f32) -> f32 {
        if !self.keys_open() {
            return 0.0;
        }
        let n = self.primary().and_then(|i| self.p.clip(i)).map_or(0, |c| lanes(c).len()).max(1);
        (self.keys_bar() + n as f32 * self.lane_height() + 4.0).min((room * 0.5).max(self.keys_bar() + self.lane_height()))
    }

    /// The chosen keyframes, when their clip is still selected.
    fn chosen(&self) -> Option<(Id, &Vec<(String, i64)>)> {
        let (id, v) = self.keys.sel.as_ref()?;
        (self.primary() == Some(*id) && !v.is_empty() && self.keys_open()).then_some((*id, v))
    }

    /// Delete the chosen keyframes. Returns whether there were any.
    pub(super) fn delete_keys(&mut self) -> bool {
        let Some((id, v)) = self.chosen().map(|c| (c.0, c.1.clone())) else { return false };
        if let Some(c) = self.p.clip_mut(id) {
            v.iter().for_each(|(n, f)| c.remove_keys(n, &[*f]));
        }
        self.keys.sel = None;
        true
    }

    pub(super) fn keys_ui(&mut self, ui: &mut egui::Ui, zone: Rect, area: Rect) {
        let Some(id) = self.primary() else { return };
        let Some((t, i)) = self.p.locate(id) else { return };
        let (locked, c) = (self.p.tracks[t].locked, self.p.tracks[t].clips[i].clone());
        if self.keys.sel.as_ref().is_some_and(|s| s.0 != id) {
            (self.keys.sel, self.keys.y, self.keys.drag) = (None, 0.0, None);
        }
        let all = lanes(&c);
        let lane_h = self.lane_height();
        let now = (self.playhead - c.start).clamp(0, c.dur - 1);
        ui.painter().rect_filled(zone, 0.0, theme::BG);
        let bar = Rect::from_min_size(zone.min, vec2(zone.width(), self.keys_bar()));
        ui.painter().rect_filled(bar, 0.0, theme::PANEL);
        ui.painter().hline(zone.x_range(), zone.top(), Stroke::new(1.0, theme::LINE));
        let mut add = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(8.0, 3.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("Keyframes").strong());
                ui.add_enabled_ui(!locked, |ui| {
                    ui.menu_button("+ Animate", |ui| {
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for n in choices(&c) {
                                if ui.button(&n).clicked() {
                                    add = Some(n);
                                    ui.close();
                                }
                            }
                        });
                    })
                    .response
                    .on_hover_text("Add a keyframe at the playhead")
                });
                let hint = if self.touch { "Tap a lane twice to add one" } else { "Double-click a lane to add one, right-click for its motion" };
                ui.add(egui::Label::new(RichText::new(hint).color(theme::DIM).size(11.0)).truncate());
            });
        });
        if let Some(n) = add {
            self.add_key(id, &n, now);
            return;
        }

        let body = Rect::from_min_max(pos2(area.left(), bar.bottom()), zone.max);
        let names = Rect::from_min_max(pos2(zone.left(), bar.bottom()), pos2(area.left(), zone.bottom()));
        self.keys_area = Some(body);
        let max_y = (all.len() as f32 * lane_h + 4.0 - body.height()).max(0.0);
        let row = |i: usize, y: f32| Rect::from_min_size(pos2(body.left(), body.top() + 2.0 + i as f32 * lane_h - y), vec2(body.width(), lane_h - 1.0));
        let resp = ui.interact(body, ui.scope_id().with("lanes"), Sense::click_and_drag());
        if max_y > 0.0 && ui.rect_contains_pointer(body.union(names)) {
            let (d, z) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
            if z == 1.0 {
                self.keys.y -= d.y;
            }
        } else if ui.rect_contains_pointer(body) {
            self.scroll(ui, body.union(names), 0.0);
        }
        self.keys.y = self.keys.y.clamp(0.0, max_y);
        let y = self.keys.y;
        let p = ui.painter_at(body);
        let left = ui.painter_at(names);
        left.rect_filled(names, 0.0, theme::PANEL);
        if all.is_empty() {
            p.text(body.center(), Align2::CENTER_CENTER, "This clip has no keyframes yet", FontId::proportional(12.0), theme::DIM);
        }
        let x_of = |s: &Self, f: i64| s.fx(area, c.start + f);
        let sel = self.keys.sel.as_ref().map(|s| s.1.clone()).unwrap_or_default();
        let picked = |n: &str, f: i64| sel.iter().any(|s| s.1 == f && s.0 == n);
        let reach = if self.touch { 16.0 } else { 7.0 };
        let hover = resp.hover_pos();
        for (i, l) in all.iter().enumerate() {
            let r = row(i, y);
            if !r.intersects(body) {
                continue;
            }
            p.rect_filled(r, 0.0, Color32::from_gray(26));
            let inside = Rect::from_x_y_ranges(x_of(self, 0)..=x_of(self, c.dur), r.y_range()).intersect(r);
            p.rect_filled(inside, 0.0, theme::RAISED);
            let name = Rect::from_min_max(pos2(names.left() + 8.0, r.top()), pos2(names.right() - 4.0, r.bottom()));
            let mut job = egui::text::LayoutJob::simple_singleline(l.name.clone(), FontId::proportional(11.5), theme::TEXT);
            job.wrap = egui::text::TextWrapping::truncate_at_width(name.width());
            let g = left.layout_job(job);
            left.galley(pos2(name.left(), name.center().y - g.size().y / 2.0), g, theme::TEXT);
            // How the value goes from one to the next.
            let (lo, hi) = l.param.keys.iter().fold((f32::MAX, f32::MIN), |v, k| (v.0.min(k.value), v.1.max(k.value)));
            if hi > lo {
                let level = |v: f32| r.bottom() - 4.0 - (v - lo) / (hi - lo) * (r.height() - 8.0);
                let mut line = vec![];
                let mut x = inside.left();
                while x <= inside.right() {
                    let f = (x - x_of(self, 0)) as f64 / self.view.zoom as f64;
                    line.push(pos2(x, level(l.param.at(f))));
                    x += 2.0;
                }
                p.add(egui::Shape::line(line, Stroke::new(1.0, theme::MOTION.gamma_multiply(0.55))));
            }
            for (f, ease) in &l.keys {
                let o = pos2(x_of(self, *f), r.center().y);
                let on = picked(&l.name, *f);
                let lit = hover.is_some_and(|q| r.y_range().contains(q.y) && (q.x - o.x).abs() < reach);
                let n = if lit || on { 6.0 } else { 5.0 };
                let v = match ease {
                    Ease::Hold => [vec2(-n, -n), vec2(n, -n), vec2(n, n), vec2(-n, n)].map(|v| v * 0.8),
                    _ => [vec2(0.0, -n), vec2(n, 0.0), vec2(0.0, n), vec2(-n, 0.0)],
                };
                let fill = if on { Color32::WHITE } else { theme::ACCENT };
                let edge = Stroke::new(1.0, if on { theme::ACCENT } else { Color32::BLACK });
                p.add(egui::Shape::convex_polygon(v.map(|v| o + v).to_vec(), fill, edge));
            }
        }
        if locked {
            return;
        }

        let lane_at = |q: Pos2| (0..all.len()).find(|i| row(*i, y).expand2(vec2(0.0, 0.5)).contains(pos2(body.center().x, q.y)));
        let hit = |s: &Self, q: Pos2| -> Option<(String, i64)> {
            let l = &all[lane_at(q)?];
            let near = l.keys.iter().map(|k| k.0).min_by(|a, b| (x_of(s, *a) - q.x).abs().total_cmp(&(x_of(s, *b) - q.x).abs()))?;
            ((x_of(s, near) - q.x).abs() < reach).then(|| (l.name.clone(), near))
        };
        let frame = |s: &Self, q: Pos2| ((q.x - x_of(s, 0)) / s.view.zoom).round() as i64;
        let mods = ui.input(|i| i.modifiers);
        let add_to = mods.shift || mods.command;
        if hover.is_some_and(|q| hit(self, q).is_some()) {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let at = resp.interact_pointer_pos();
        if let Some(q) = at.filter(|_| resp.secondary_clicked()) {
            if let Some(k) = hit(self, q) {
                if !sel.contains(&k) {
                    self.keys.sel = Some((id, vec![k]));
                }
            }
        }
        resp.context_menu(|ui| self.keys_menu(ui, id));
        if let Some(q) = at.filter(|_| resp.clicked()) {
            match hit(self, q) {
                Some(k) => {
                    let mut v = if add_to { sel.clone() } else { vec![] };
                    if add_to && v.contains(&k) { v.retain(|s| *s != k) } else { v.push(k.clone()) }
                    self.keys.sel = Some((id, v));
                    if resp.double_clicked() {
                        self.seek(c.start + k.1);
                    }
                }
                None if resp.double_clicked() => {
                    let f = frame(self, q);
                    if let Some(l) = lane_at(q).filter(|_| (0..=c.dur).contains(&f)) {
                        self.add_key(id, &all[l].name, f);
                        self.keys.sel = Some((id, vec![(all[l].name.clone(), f)]));
                    }
                }
                None => {
                    self.keys.sel = None;
                    self.seek(c.start + frame(self, q));
                }
            }
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            let q = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
            self.keys.drag = Some(match hit(self, q) {
                Some(k) => {
                    let v = if sel.contains(&k) { sel.clone() } else { vec![k.clone()] };
                    self.keys.sel = Some((id, v.clone()));
                    Drag::Keys { orig: Box::new(c.clone()), sel: v, from: k.1 }
                }
                None if self.touch => Drag::Pan { from: q, x: self.view.x, y },
                None => Drag::Marquee { from: q, base: if add_to { sel.clone() } else { vec![] } },
            });
        }
        let Some(drag) = self.keys.drag.clone() else { return };
        if !ui.input(|i| i.pointer.any_down()) {
            self.keys.drag = None;
            self.view.snapped = None;
            return;
        }
        let Some(q) = ui.ctx().pointer_interact_pos() else { return };
        match drag {
            Drag::Pan { from, x, y } => {
                self.view.x = (x - (q.x - from.x)).max(0.0);
                self.keys.y = y - (q.y - from.y);
            }
            Drag::Marquee { from, base } => {
                let m = Rect::from_two_pos(from, q);
                let mut v = base;
                for (i, l) in all.iter().enumerate().filter(|(i, _)| row(*i, y).intersects(m.expand(0.1))) {
                    let _ = i;
                    for (f, _) in l.keys.iter().filter(|k| m.x_range().contains(x_of(self, k.0))) {
                        let k = (l.name.clone(), *f);
                        if !v.contains(&k) {
                            v.push(k);
                        }
                    }
                }
                self.keys.sel = Some((id, v));
                p.rect(m, 0.0, Color32::from_white_alpha(18), (1.0, theme::ACCENT), StrokeKind::Inside);
            }
            Drag::Keys { orig, sel, from } => {
                let mut to = frame(self, q);
                self.view.snapped = None;
                if self.snap && !mods.alt {
                    let stops = [0, now, orig.dur - 1].into_iter().chain(orig.key_frames().into_iter().filter(|f| !sel.iter().any(|s| s.1 == *f)));
                    if let Some(s) = stops.filter(|s| ((s - to) as f32 * self.view.zoom).abs() < 6.0).min_by_key(|s| (s - to).abs()) {
                        to = s;
                        self.view.snapped = Some(orig.start + s);
                    }
                }
                let (lo, hi) = (sel.iter().map(|s| s.1).min().unwrap_or(0), sel.iter().map(|s| s.1).max().unwrap_or(0));
                // Together they stay inside the clip.
                let d = (to - from).clamp((-lo).min(0), (orig.dur - hi).max(0));
                let mut c = (*orig).clone();
                let mut names: Vec<&String> = sel.iter().map(|s| &s.0).collect();
                names.sort();
                names.dedup();
                for n in names {
                    let f: Vec<i64> = sel.iter().filter(|s| s.0 == *n).map(|s| s.1).collect();
                    c.move_keys(n, &f, d);
                }
                if let Some(x) = self.p.clip_mut(id) {
                    *x = c;
                }
                self.keys.sel = Some((id, sel.iter().map(|s| (s.0.clone(), s.1 + d)).collect()));
                timeline::tip(ui, q, &self.p.timecode(orig.start + from + d));
            }
        }
    }

    fn add_key(&mut self, id: Id, name: &str, f: i64) {
        if let Some(c) = self.p.clip_mut(id) {
            for p in c.lane(name).into_iter().filter(|p| p.key_at(f).is_none()) {
                p.toggle_key(f);
            }
        }
        self.keys.shown = self.keys.shown.map(|_| true);
    }

    fn keys_menu(&mut self, ui: &mut egui::Ui, id: Id) {
        let Some((_, v)) = self.chosen() else {
            ui.label(RichText::new("Click a keyframe first").color(theme::DIM));
            return;
        };
        let v = v.clone();
        ui.label(RichText::new("Motion after this key").color(theme::DIM));
        let now = self.p.clip(id).and_then(|c| lanes(c).into_iter().find(|l| l.name == v[0].0)).and_then(|l| l.keys.into_iter().find(|k| k.0 == v[0].1));
        for e in Ease::ALL {
            if ui.selectable_label(now.is_some_and(|n| n.1 == e), e.label()).clicked() {
                if let Some(c) = self.p.clip_mut(id) {
                    v.iter().for_each(|(n, f)| c.ease_keys(n, &[*f], e));
                }
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Go to it").clicked() {
            if let Some(s) = self.p.clip(id).map(|c| c.start) {
                self.seek(s + v[0].1);
            }
            ui.close();
        }
        if ui.button(if v.len() > 1 { "Delete keyframes" } else { "Delete keyframe" }).clicked() {
            self.delete_keys();
            ui.close();
        }
    }
}
