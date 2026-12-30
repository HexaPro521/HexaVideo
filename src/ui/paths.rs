//! Paths in the window: drawing them, moving their points, and their settings.

use super::inspector::{param, row, section};
use super::*;
use crate::path::{self, Element, Node, Order, P, PathProps, Preset, Route, Show, ShowKind, Tip, What};
use egui::{DragValue, Pos2, Rect, Stroke, pos2, vec2};

/// What the library offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathPick {
    Pen,
    Border,
    Ring,
    Coil,
    Ready(Preset),
}

impl PathPick {
    pub const FIRST: [PathPick; 4] = [PathPick::Pen, PathPick::Border, PathPick::Ring, PathPick::Coil];
    pub fn all() -> impl Iterator<Item = PathPick> {
        Self::FIRST.into_iter().chain(Preset::ALL.map(PathPick::Ready))
    }
    pub fn label(self) -> &'static str {
        match self {
            PathPick::Pen => "Draw a path",
            PathPick::Border => "Border path",
            PathPick::Ring => "Ring on an axis",
            PathPick::Coil => "Coil on an axis",
            PathPick::Ready(p) => p.label(),
        }
    }
    /// As a small picture.
    pub fn sample(self, ctx: &egui::Context) -> egui::TextureHandle {
        let mut s = match self {
            PathPick::Pen => PathProps::new(Preset::Curve.route(1080), 1080),
            PathPick::Border => PathProps::new(Preset::Rectangle.route(1080), 1080),
            PathPick::Ready(p) => PathProps::new(p.route(1080), 1080),
            PathPick::Ring | PathPick::Coil => PathProps::axis(None, 1000.0, 1080),
        };
        if let (PathPick::Coil, Route::Axis { length, turns, .. }) = (self, &mut s.route) {
            (*length, *turns) = (800.0.into(), 3.0.into());
        }
        let c = theme::ACCENT;
        (s.color, s.width) = ([c.r(), c.g(), c.b(), 255], 80.0.into());
        if self == PathPick::Border {
            s.dash = 100.0;
        }
        let img = crate::compose::Renderer::path_picture(&s, 22.0 * 3.0 / 1300.0);
        let (size, px) = img.map_or(([1, 1], vec![0; 4]), |i| ([i.w, i.h], i.px.clone()));
        ctx.load_texture(self.label(), egui::ColorImage::from_rgba_unmultiplied(size, &px), egui::TextureOptions::LINEAR)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Node(usize),
    In(usize),
    Out(usize),
    Whole,
}

pub struct State {
    /// The path that is being drawn.
    pen: Option<Id>,
    pressed: bool,
    /// Show the points of a drawn path instead of its box.
    pub points: bool,
    /// The chosen point of the selected path.
    pub node: Option<usize>,
    drag: Option<(Part, Clip, Pos2)>,
}

impl Default for State {
    fn default() -> Self {
        Self { pen: None, pressed: false, points: true, node: None, drag: None }
    }
}

/// Between the points of a path and the screen.
#[derive(Clone, Copy)]
struct Map {
    middle: Pos2,
    k: f32,
    at: P,
    anchor: P,
    scale: f32,
    sn: f32,
    cs: f32,
}

impl Map {
    fn new(r: Rect, k: f32, c: &Clip, f: f64) -> Self {
        let (sn, cs) = c.rotation.at(f).to_radians().sin_cos();
        let (at, anchor) = ([c.x.at(f), c.y.at(f)], [c.anchor_x.at(f), c.anchor_y.at(f)]);
        Self { middle: r.center(), k, at, anchor, scale: (c.scale.at(f) / 100.0).max(1e-3), sn, cs }
    }
    fn to(&self, q: P) -> Pos2 {
        let (x, y) = ((q[0] - self.anchor[0]) * self.scale, (q[1] - self.anchor[1]) * self.scale);
        self.middle + vec2(self.at[0] + x * self.cs - y * self.sn, self.at[1] + x * self.sn + y * self.cs) * self.k
    }
    fn from(&self, q: Pos2) -> P {
        let v = (q - self.middle) / self.k;
        let (x, y) = (v.x - self.at[0], v.y - self.at[1]);
        [(x * self.cs + y * self.sn) / self.scale + self.anchor[0], (-x * self.sn + y * self.cs) / self.scale + self.anchor[1]]
    }
}

/// Nearest place on the line: its distance on the screen, the point before it and how far after that.
fn nearest(nodes: &[Node], closed: bool, f: f64, m: &Map, q: Pos2) -> Option<(f32, usize, f32)> {
    let v: Vec<[P; 3]> = nodes.iter().map(|n| n.at(f)).collect();
    let n = v.len();
    let pairs = if closed && n > 1 { n } else { n.saturating_sub(1) };
    let mut best: Option<(f32, usize, f32)> = None;
    for i in 0..pairs {
        for s in 0..=48 {
            let t = s as f32 / 48.0;
            let d = m.to(path::bezier(&v[i], &v[(i + 1) % n], t));
            // Between two samples counts as well.
            let e = m.to(path::bezier(&v[i], &v[(i + 1) % n], (t + 1.0 / 48.0).min(1.0)));
            let l = (e - d).length_sq().max(1e-6);
            let u = ((q - d).dot(e - d) / l).clamp(0.0, 1.0);
            let far = (d + (e - d) * u).distance(q);
            if best.is_none_or(|b| far < b.0) {
                best = Some((far, i, (t + u / 48.0).min(1.0)));
            }
        }
    }
    best
}

impl App {
    /// The list of paths, for menus.
    pub(super) fn path_menu(&mut self, ui: &mut egui::Ui) {
        for k in PathPick::all() {
            if ui.button(k.label()).clicked() {
                self.add_path(self.playhead, k);
                ui.close();
            }
        }
    }

    /// A selected clip that something can go around.
    fn body(&self) -> Option<Id> {
        let fits = |c: &&Clip| !c.kind.is_audio() && !matches!(c.kind, ClipKind::Adjustment | ClipKind::Path(_));
        self.sel.iter().filter_map(|i| self.p.clip(*i)).find(fits).map(|c| c.id)
    }

    /// Add something from the library at the playhead.
    pub fn pick_path(&mut self, pick: PathPick) {
        self.add_path(self.playhead, pick);
    }

    pub(super) fn add_path(&mut self, at: i64, pick: PathPick) {
        let h = self.p.height;
        let body = self.body();
        // How large it is without its own scale.
        let size = body.and_then(|id| {
            let b = self.boxes.iter().find(|b| b.0 == id)?.1;
            let c = self.p.clip(id)?;
            let k = c.scale.at((self.playhead - c.start) as f64).max(1.0) / 100.0;
            let d = |a: P, b: P| (b[0] - a[0]).hypot(b[1] - a[1]) / k;
            Some([d(b[0], b[1]), d(b[1], b[2])])
        });
        let size = size.unwrap_or([h as f32 * 0.5, h as f32 * 0.4]);
        let (s, on) = match pick {
            PathPick::Pen => {
                self.stop();
                self.tool = Tool::Path;
                self.sel.clear();
                self.sheet = None;
                return;
            }
            PathPick::Ready(p) => (PathProps::new(p.route(h), h), None),
            PathPick::Border => {
                let Some(id) = body else {
                    self.say("Select a title, shape, picture or video first, then add a border to it.");
                    return;
                };
                let gap = (h as f32 / 1080.0 * 14.0).round().into();
                (PathProps::new(Route::Around { clip: Some(id), gap }, h), body)
            }
            PathPick::Ring => (PathProps::axis(body, size[0], h), body),
            PathPick::Coil => {
                let mut s = PathProps::axis(body, size[0], h);
                if let Route::Axis { length, turns, .. } = &mut s.route {
                    (*length, *turns) = (size[1].max(size[0] * 0.3).round().into(), 4.0.into());
                }
                (s, body)
            }
        };
        let k = ClipKind::Path(Box::new(s));
        let id = match on.and_then(|i| self.p.clip(i)).map(|c| (c.start, c.dur, c.name.clone())) {
            // It lasts as long as what it belongs to.
            Some((start, dur, name)) => self.p.place_generated(&format!("{}: {name}", pick.label()), k, start, dur),
            None => self.p.place_generated(pick.label(), k, at, (5.0 * self.p.fps.get()) as i64),
        };
        self.sel = [id].into();
        self.paths.node = None;
    }

    // ------------------------------------------------------------ the tool

    fn pen_nodes(&mut self) -> Option<(&mut Vec<Node>, &mut bool)> {
        let c = self.p.clip_mut(self.paths.pen?)?;
        match &mut c.kind {
            ClipKind::Path(s) => match &mut s.route {
                Route::Drawn { nodes, closed } => Some((nodes, closed)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Put the pen away. The position of the new path is its middle.
    pub(super) fn finish_pen(&mut self) {
        if self.tool == Tool::Path {
            self.tool = Tool::Select;
        }
        self.paths.pressed = false;
        let nodes = self.pen_nodes().map(|n| n.0.clone());
        let Some(id) = self.paths.pen.take() else { return };
        let Some(nodes) = nodes else { return };
        if nodes.len() < 2 {
            self.p.delete(&[id].into());
            return;
        }
        let edge = |i: usize, f: fn(f32, f32) -> f32| nodes.iter().map(|n| n.at(0.0)[0][i]).reduce(f).unwrap_or(0.0);
        let mid = [0, 1].map(|i| ((edge(i, f32::min) + edge(i, f32::max)) / 2.0).round());
        if let Some(c) = self.p.clip_mut(id) {
            (c.x, c.y) = (mid[0].into(), mid[1].into());
            if let ClipKind::Path(s) = &mut c.kind {
                if let Route::Drawn { nodes, .. } = &mut s.route {
                    nodes.iter_mut().for_each(|n| (n.x.value, n.y.value) = (n.x.value - mid[0], n.y.value - mid[1]));
                }
            }
        }
        self.sel = [id].into();
        (self.paths.points, self.paths.node) = (true, None);
    }

    /// Take back the last point.
    pub(super) fn pen_back(&mut self) {
        if let Some((n, _)) = self.pen_nodes() {
            n.pop();
            if n.is_empty() {
                self.finish_pen();
                self.tool = Tool::Path;
            }
        }
    }

    pub(super) fn pen_ui(&mut self, ui: &mut egui::Ui, resp: &egui::Response, r: Rect, k: f32) {
        let reach = if self.touch { 20.0 } else { 10.0 };
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        let to = |q: P| r.center() + vec2(q[0], q[1]) * k;
        let from = |q: Pos2| [((q.x - r.center().x) / k).round(), ((q.y - r.center().y) / k).round()];
        let now = self.pen_nodes().map(|n| n.0.clone());
        if now.is_none() {
            // Taken back, or not begun.
            self.paths.pen = None;
        }
        let nodes = now.unwrap_or_default();
        let pos = ui.ctx().pointer_interact_pos();
        let (down, press) = ui.input(|i| (i.pointer.primary_down(), i.pointer.primary_pressed()));
        if let Some(q) = pos.filter(|_| press && resp.is_pointer_button_down_on()) {
            let first = nodes.first().map(|n| to(n.at(0.0)[0]));
            let last = nodes.last().map(|n| to(n.at(0.0)[0]));
            if nodes.len() > 2 && first.is_some_and(|f| f.distance(q) < reach) {
                if let Some((_, closed)) = self.pen_nodes() {
                    *closed = true;
                }
                return self.finish_pen();
            }
            // A second click on the last point ends the line.
            if nodes.len() > 1 && last.is_some_and(|l| l.distance(q) < reach * 0.7) {
                return self.finish_pen();
            }
            self.paths.pressed = true;
            match self.pen_nodes() {
                Some((n, _)) => n.push(Node::corner(from(q))),
                None => {
                    let s = PathProps::new(Route::Drawn { nodes: vec![Node::corner(from(q))], closed: false }, self.p.height);
                    let d = (5.0 * self.p.fps.get()) as i64;
                    self.paths.pen = Some(self.p.place_generated("Path", ClipKind::Path(Box::new(s)), self.playhead, d));
                }
            }
        }
        if self.paths.pressed {
            if let (Some(q), Some((n, _))) = (pos, self.pen_nodes()) {
                if let Some(n) = n.last_mut() {
                    let p = [n.x.value, n.y.value];
                    if to(p).distance(q) > 5.0 {
                        let q = from(q);
                        *n = Node::smooth(p, [q[0] - p[0], q[1] - p[1]]);
                    }
                }
            }
            self.paths.pressed = down;
        }
        let nodes = self.pen_nodes().map(|n| n.0.clone()).unwrap_or_default();
        let p = ui.painter_at(r.expand(12.0));
        let m = Map { middle: r.center(), k, at: [0.0; 2], anchor: [0.0; 2], scale: 1.0, sn: 0.0, cs: 1.0 };
        draw_points(&p, &nodes, false, 0.0, &m, nodes.len().checked_sub(1));
        // Where the line would go next.
        if let (Some(l), Some(q), false) = (nodes.last(), resp.hover_pos(), self.paths.pressed) {
            let a = l.at(0.0);
            let b = [from(q); 3];
            let v: Vec<Pos2> = (0..=24).map(|i| to(path::bezier(&a, &b, i as f32 / 24.0))).collect();
            p.add(egui::Shape::line(v, Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.6))));
        }
        let text = if nodes.is_empty() {
            "Click to set the first point. Drag to make a curve."
        } else if self.touch {
            "Tap for a corner, drag for a curve. Tap the first point to close it."
        } else {
            "Click for a corner, drag for a curve. The first point closes it, Enter ends it."
        };
        let g = p.layout(text.into(), egui::FontId::proportional(13.0), Color32::WHITE, r.width() - 90.0);
        let b = Rect::from_min_size(r.min + vec2(8.0, 8.0), g.size() + vec2(16.0, 10.0));
        p.rect_filled(b, 5.0, Color32::from_black_alpha(190));
        p.galley(b.min + vec2(8.0, 5.0), g, Color32::WHITE);
        let done = Rect::from_min_size(pos2(r.right() - 66.0, r.top() + 8.0), vec2(58.0, 28.0));
        if ui.put(done, egui::Button::new("Done")).clicked() {
            self.finish_pen();
        }
    }

    // ---------------------------------------------------------- the points

    /// The selected drawn path whose points can be moved, and the frame in it.
    fn drawn(&self) -> Option<(Id, i64)> {
        let c = self.p.clip(self.primary()?).filter(|_| self.sel.len() == 1 && self.paths.points)?;
        let f = self.playhead - c.start;
        let ClipKind::Path(s) = &c.kind else { return None };
        (matches!(s.route, Route::Drawn { .. }) && (0..c.dur).contains(&f)).then_some((c.id, f))
    }

    /// Delete the chosen point. Returns whether there was one.
    pub(super) fn delete_node(&mut self) -> bool {
        if self.tool == Tool::Path && self.paths.pen.is_some() {
            self.pen_back();
            return true;
        }
        let Some(((id, _), i)) = self.drawn().zip(self.paths.node) else { return false };
        let Some(c) = self.p.clip_mut(id) else { return false };
        if let ClipKind::Path(s) = &mut c.kind {
            if let Route::Drawn { nodes, .. } = &mut s.route {
                if nodes.len() > 2 && i < nodes.len() {
                    nodes.remove(i);
                } else {
                    self.say("A path needs two points.");
                }
            }
        }
        self.paths.node = None;
        true
    }

    /// Shows the points of the selected path and moves them. Tells whether
    /// they replace its box, and whether they used the pointer.
    pub(super) fn points_ui(&mut self, ui: &egui::Ui, resp: &egui::Response, r: Rect, k: f32) -> (bool, bool) {
        let Some((id, f)) = self.drawn() else {
            self.paths.drag = None;
            return (false, false);
        };
        let Some((t, i)) = self.p.locate(id) else { return (false, false) };
        let locked = self.p.tracks[t].locked;
        let c = self.p.tracks[t].clips[i].clone();
        let ClipKind::Path(s) = &c.kind else { return (false, false) };
        let Route::Drawn { nodes, closed } = &s.route else { return (false, false) };
        let (local, closed) = (f as f64, *closed);
        self.paths.node = self.paths.node.filter(|n| *n < nodes.len());
        let m = Map::new(r, k, &c, local);
        draw_points(&ui.painter_at(r.expand(12.0)), nodes, closed, local, &m, self.paths.node);
        if locked {
            return (true, false);
        }
        let reach = if self.touch { 20.0 } else { 9.0 };
        let hit = |q: Pos2, chosen: Option<usize>| -> Option<Part> {
            if let Some(i) = chosen {
                let [p, a, b] = nodes[i].at(local);
                if b != p && m.to(b).distance(q) < reach {
                    return Some(Part::Out(i));
                }
                if a != p && m.to(a).distance(q) < reach {
                    return Some(Part::In(i));
                }
            }
            let near = (0..nodes.len()).map(|i| (i, m.to(nodes[i].at(local)[0]).distance(q))).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = near.filter(|n| n.1 < reach) {
                return Some(Part::Node(i));
            }
            nearest(nodes, closed, local, &m, q).filter(|n| n.0 < reach).map(|_| Part::Whole)
        };
        if let Some(h) = resp.hover_pos().and_then(|q| hit(q, self.paths.node)) {
            ui.ctx().set_cursor_icon(if h == Part::Whole { egui::CursorIcon::Move } else { egui::CursorIcon::PointingHand });
        }
        let mut busy = false;
        if let Some(q) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
            let h = hit(q, self.paths.node);
            busy = h.is_some();
            match h {
                Some(Part::Node(i)) => {
                    self.paths.node = Some(i);
                    if resp.double_clicked() {
                        self.edit_nodes(id, |n, closed| {
                            let smooth = n[i].is_corner(local);
                            path::bend(n, closed, i, smooth, f)
                        });
                    }
                }
                Some(Part::Whole) if resp.double_clicked() => {
                    if let Some((_, i, t)) = nearest(nodes, closed, local, &m, q) {
                        self.edit_nodes(id, |n, _| path::insert(n, i, t, f));
                        self.paths.node = Some(i + 1);
                    }
                }
                Some(Part::Whole) | None => self.paths.node = None,
                _ => {}
            }
        }
        if resp.drag_started() {
            let q = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
            self.paths.drag = hit(q, self.paths.node).map(|h| (h, c.clone(), q));
            if let Some((Part::Node(i), ..)) = self.paths.drag {
                self.paths.node = Some(i);
            }
        }
        if let (Some((part, was, start)), Some(q)) = (self.paths.drag.clone(), resp.interact_pointer_pos()) {
            busy = true;
            let (alt, shift) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
            let mut d = (q - start) / k;
            if shift {
                if d.x.abs() > d.y.abs() { d.y = 0.0 } else { d.x = 0.0 }
            }
            let old = Map::new(r, k, &was, local);
            let (a, b) = (old.from(start), old.from(start + d * k));
            let by = [b[0] - a[0], b[1] - a[1]];
            let ClipKind::Path(s) = &was.kind else { return (true, true) };
            let Route::Drawn { nodes: before, .. } = &s.route else { return (true, true) };
            match part {
                Part::Whole => {
                    if let Some(c) = self.p.clip_mut(id) {
                        c.x.set(f, (was.x.at(local) + d.x).round());
                        c.y.set(f, (was.y.at(local) + d.y).round());
                    }
                }
                Part::Node(i) => {
                    let p = before[i].at(local)[0];
                    self.edit_nodes(id, |n, _| {
                        n[i].x.set(f, (p[0] + by[0]).round());
                        n[i].y.set(f, (p[1] + by[1]).round());
                    });
                }
                Part::In(i) | Part::Out(i) => {
                    let out = matches!(part, Part::Out(_));
                    let [p, hi, ho] = before[i].at(local);
                    let rel = |h: P| [h[0] - p[0], h[1] - p[1]];
                    let (own, other) = if out { (rel(ho), rel(hi)) } else { (rel(hi), rel(ho)) };
                    let own = [own[0] + by[0], own[1] + by[1]];
                    self.edit_nodes(id, |n, _| {
                        let n = &mut n[i];
                        let (a, b) = if out { ((&mut n.ox, &mut n.oy), (&mut n.ix, &mut n.iy)) } else { ((&mut n.ix, &mut n.iy), (&mut n.ox, &mut n.oy)) };
                        a.0.set(f, own[0].round());
                        a.1.set(f, own[1].round());
                        // The other side keeps its length, unless Alt breaks the line there.
                        let (l, o) = (own[0].hypot(own[1]), other[0].hypot(other[1]));
                        if !alt && l > 0.5 && o > 0.0 {
                            b.0.set(f, -own[0] / l * o);
                            b.1.set(f, -own[1] / l * o);
                        }
                    });
                }
            }
        }
        if resp.drag_stopped() {
            self.paths.drag = None;
        }
        (true, busy)
    }

    fn edit_nodes(&mut self, id: Id, f: impl FnOnce(&mut Vec<Node>, bool)) {
        if let Some(ClipKind::Path(s)) = self.p.clip_mut(id).map(|c| &mut c.kind) {
            if let Route::Drawn { nodes, closed } = &mut s.route {
                f(nodes, *closed);
            }
        }
    }

    // -------------------------------------------------------- the settings

    /// Clips that a path can belong to, and paths that a clip can follow.
    fn named_clips(&self, paths: bool) -> Vec<(Id, String)> {
        let fits = |c: &&Clip| match c.kind {
            ClipKind::Path(_) => paths,
            ClipKind::Adjustment | ClipKind::Audio { .. } => false,
            _ => !paths,
        };
        self.p.tracks.iter().flat_map(|t| &t.clips).filter(fits).map(|c| (c.id, c.name.clone())).collect()
    }

    /// For every clip with a picture: going along a path, and paths around it.
    pub(super) fn follow_ui(&mut self, ui: &mut egui::Ui, c: &mut Clip, f: i64) -> Option<PathPick> {
        let paths = self.named_clips(true);
        let now = c.follow.as_ref().map(|f| f.path);
        let name = |id: Id| paths.iter().find(|p| p.0 == id).map_or("(gone)", |p| &p.1);
        row(ui, "Follow", |ui| {
            let combo = egui::ComboBox::from_id_salt("follow").width(150.0).selected_text(library::elide(now.map_or("No path", name), 22));
            combo
                .show_ui(ui, |ui| {
                    if ui.selectable_label(now.is_none(), "No path").clicked() {
                        c.follow = None;
                    }
                    for (id, n) in &paths {
                        if ui.selectable_label(now == Some(*id), n).clicked() {
                            // Its position now counts from the path.
                            if c.follow.is_none() {
                                (c.x, c.y) = (0.0.into(), 0.0.into());
                            }
                            let at = c.follow.take().map_or(0.0.into(), |f| f.at);
                            c.follow = Some(path::Follow { path: *id, at, turn: true });
                        }
                    }
                    if paths.is_empty() {
                        ui.label(RichText::new("Add a path first").color(theme::DIM));
                    }
                })
                .response
        });
        if let Some(w) = &mut c.follow {
            param(ui, "Along the path", &mut w.at, f, (0.0, 100.0), 0.0, " %");
            ui.horizontal(|ui| {
                ui.checkbox(&mut w.turn, "Turn with it");
                if ui.button("Travel along it").on_hover_text("From its start to its end while the clip lasts").clicked() {
                    run(&mut w.at, c.dur, 0.0, 100.0);
                }
            });
        }
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.label("Add");
            for (p, n) in [(PathPick::Border, "Border"), (PathPick::Ring, "Ring"), (PathPick::Coil, "Coil")] {
                if named(ui.button(n), &format!("Add {}", p.label().to_lowercase())).clicked() {
                    pick = Some(p);
                }
            }
        });
        pick
    }

    /// Returns whether the line should become points.
    pub(super) fn path_ui(&mut self, ui: &mut egui::Ui, s: &mut PathProps, f: i64, dur: i64) -> bool {
        let fps = self.p.fps.get();
        let px = (-8000.0, 8000.0);
        let bodies = self.named_clips(false);
        let owner = |ui: &mut egui::Ui, clip: &mut Option<Id>, none: &str| {
            row(ui, "Around", |ui| {
                let name = clip.map_or(none, |i| bodies.iter().find(|b| b.0 == i).map_or("(gone)", |b| &b.1));
                egui::ComboBox::from_id_salt("around").width(150.0).selected_text(library::elide(name, 22)).show_ui(ui, |ui| {
                    ui.selectable_value(clip, None, none);
                    for (id, n) in &bodies {
                        ui.selectable_value(clip, Some(*id), n);
                    }
                })
                .response
            });
        };
        let mut to_points = false;
        section(ui, "Path", true, |ui| match &mut s.route {
            Route::Drawn { nodes, closed } => {
                ui.horizontal(|ui| {
                    ui.toggle_value(&mut self.paths.points, "Edit points").on_hover_text("Move the points in the picture, or move and scale the whole path");
                    ui.checkbox(closed, "Closed");
                });
                match self.paths.node.filter(|n| *n < nodes.len() && self.paths.points) {
                    Some(i) => {
                        ui.label(RichText::new(format!("Point {} of {}", i + 1, nodes.len())).color(theme::DIM));
                        param(ui, "Point X", &mut nodes[i].x, f, px, 0.0, " px");
                        param(ui, "Point Y", &mut nodes[i].y, f, px, 0.0, " px");
                        let corner = nodes[i].is_corner(f as f64);
                        ui.horizontal(|ui| {
                            for (n, smooth) in [("Corner", false), ("Curve", true)] {
                                if ui.selectable_label(corner != smooth, n).clicked() && corner == smooth {
                                    path::bend(nodes, *closed, i, smooth, f);
                                }
                            }
                            if ui.button("Add after").clicked() {
                                // After the last point of an open line there is only the way back.
                                let i = if i + 1 == nodes.len() && !*closed { i.saturating_sub(1) } else { i };
                                path::insert(nodes, i, 0.5, f);
                                self.paths.node = Some(i + 1);
                            }
                            if nodes.len() > 2 && ui.button("Remove").clicked() {
                                nodes.remove(i);
                                self.paths.node = None;
                            }
                        });
                    }
                    None => {
                        let t = if self.touch { "Tap a point to change it. Tap the line twice to add one." } else { "Click a point to change it. Double-click the line to add one, or a point to bend it." };
                        ui.label(RichText::new(t).color(theme::DIM));
                    }
                }
                // All points together, so that the whole shape of the line can change.
                let animated = nodes.iter_mut().flat_map(Node::params_mut).any(|p| p.animated());
                let here = nodes.iter_mut().flat_map(Node::params_mut).any(|p| p.key_at(f).is_some());
                ui.horizontal(|ui| {
                    let n = if here { "Remove trajectory key" } else { "Keyframe trajectory" };
                    if ui.button(n).on_hover_text("Remembers where all points are now. Do it again at another moment, and the path changes in between.").clicked() {
                        for p in nodes.iter_mut().flat_map(Node::params_mut) {
                            if p.key_at(f).is_some() == here {
                                p.toggle_key(f);
                            }
                        }
                    }
                    if animated && ui.button("Remove all").clicked() {
                        nodes.iter_mut().flat_map(Node::params_mut).for_each(|p| *p = p.at(f as f64).into());
                    }
                });
            }
            Route::Around { clip, gap } => {
                owner(ui, clip, "Nothing");
                param(ui, "Gap", gap, f, (0.0, 200.0), 0.0, " px");
                to_points = ui.button("Change to points").on_hover_text("Turns it into a drawn path, whose points can be moved").clicked();
            }
            Route::Axis { clip, radius, length, turns, tilt, angle, spin } => {
                owner(ui, clip, "Its own middle");
                param(ui, "Radius", radius, f, (0.0, 8000.0), 300.0, " px");
                param(ui, "Length", length, f, px, 0.0, " px");
                param(ui, "Turns", turns, f, (0.0, 30.0), 1.0, "");
                param(ui, "Tilt", tilt, f, (-90.0, 90.0), 16.0, "°");
                param(ui, "Axis angle", angle, f, (-180.0, 180.0), 0.0, "°");
                param(ui, "Spin", spin, f, (-3600.0, 3600.0), 0.0, "°");
                row(ui, "Depth", |ui| ui.add(egui::Slider::new(&mut s.depth, 0.0..=100.0).suffix(" %").max_decimals(0)));
                ui.horizontal(|ui| {
                    if ui.button("Spin around").on_hover_text("One turn about the axis while the clip lasts").clicked() {
                        run(spin, dur, 0.0, 360.0);
                    }
                    to_points = ui.button("Change to points").on_hover_text("Turns it into a drawn path, whose points can be moved").clicked();
                });
            }
        });
        section(ui, "Line", true, |ui| {
            ui.checkbox(&mut s.line, "Show the line");
            if !s.line {
                return;
            }
            param(ui, "Thickness", &mut s.width, f, (0.0, 200.0), 8.0, " px");
            row(ui, "Color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut s.color));
            ui.checkbox(&mut s.gradient, "Gradient");
            if s.gradient {
                row(ui, "Second color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut s.color2));
            }
            row(ui, "Dashes", |ui| ui.add(DragValue::new(&mut s.dash).range(0.0..=1000.0).speed(0.5).max_decimals(1).suffix(" px")));
            for (n, t) in [("Tip at start", &mut s.start_tip), ("Tip at end", &mut s.end_tip)] {
                row(ui, n, |ui| {
                    egui::ComboBox::from_id_salt(n)
                        .width(90.0)
                        .selected_text(format!("{t:?}"))
                        .show_ui(ui, |ui| Tip::ALL.map(|k| ui.selectable_value(t, k, format!("{k:?}"))))
                        .response
                });
            }
            param(ui, "Line start", &mut s.start, f, (0.0, 100.0), 0.0, " %");
            param(ui, "Line end", &mut s.end, f, (0.0, 100.0), 100.0, " %");
            param(ui, "Line offset", &mut s.offset, f, (-1000.0, 1000.0), 0.0, " %");
            let second = (fps.round() as i64).min((dur - 1).max(1));
            ui.horizontal(|ui| {
                if ui.button("Draw in").on_hover_text("The line draws itself during the first second").clicked() {
                    s.end = 100.0.into();
                    s.end.set_key(0, 0.0);
                    s.end.set_key(second, 100.0);
                }
                if ui.button("Draw out").on_hover_text("The line vanishes from its start during the last second").clicked() {
                    s.start = 0.0.into();
                    s.start.set_key(dur - 1 - second, 0.0);
                    s.start.set_key(dur - 1, 100.0);
                }
                if ui.button("Run").on_hover_text("A piece of the line runs along the path").clicked() {
                    (s.start, s.end) = (0.0.into(), 25.0.into());
                    let whole = if s.closed() { (0.0, 100.0) } else { (-25.0, 100.0) };
                    run(&mut s.offset, dur, whole.0, whole.1);
                }
            });
        });
        section(ui, "Along the path", true, |ui| self.elements_ui(ui, s, f));
        to_points
    }

    fn elements_ui(&mut self, ui: &mut egui::Ui, s: &mut PathProps, f: i64) {
        let h = self.p.height;
        let pictures: Vec<(Id, String)> = self.p.media.iter().filter(|m| m.kind == MediaKind::Image).map(|m| (m.id, m.name.clone())).collect();
        ui.horizontal_wrapped(|ui| {
            let mut add = |what: What| s.elements.push(Element::new(what, h));
            ui.menu_button("+ Shapes", |ui| {
                for k in ShapeKind::ALL {
                    if ui.button(k.label()).clicked() {
                        add(What::Shape(k));
                        ui.close();
                    }
                }
            });
            if ui.button("+ Text").clicked() {
                let t = TextProps { text: "Text along the path".into(), shadow: false, ..Default::default() };
                add(What::Text(Box::new(t)));
            }
            ui.menu_button("+ Picture", |ui| {
                for (id, n) in &pictures {
                    if ui.button(library::elide(n, 30)).clicked() {
                        add(What::Picture(*id));
                        ui.close();
                    }
                }
                if pictures.is_empty() {
                    ui.label(RichText::new("Import a picture first").color(theme::DIM));
                }
            });
        });
        let mut act = None;
        for (i, e) in s.elements.iter_mut().enumerate() {
            ui.push_id(("along", i), |ui| {
                egui::Frame::new().fill(theme::BG).corner_radius(4).inner_margin(6).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(library::elide(&e.label(), 24)).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if named(ui.small_button("✖"), &format!("Remove thing {}", i + 1)).on_hover_text("Remove").clicked() {
                                act = Some((i, true));
                            }
                            if ui.small_button("Copy").on_hover_text("Add the same again").clicked() {
                                act = Some((i, false));
                            }
                        });
                    });
                    self.element_ui(ui, e, f);
                });
            });
        }
        match act {
            Some((i, true)) => drop(s.elements.remove(i)),
            Some((i, false)) => s.elements.insert(i + 1, s.elements[i].clone()),
            None => {}
        }
    }

    fn element_ui(&mut self, ui: &mut egui::Ui, e: &mut Element, f: i64) {
        let text = matches!(e.what, What::Text(_));
        match &mut e.what {
            What::Shape(k) => {
                row(ui, "Shape", |ui| {
                    let c = egui::ComboBox::from_id_salt("thing").width(120.0).selected_text(k.label());
                    c.show_ui(ui, |ui| ShapeKind::ALL.map(|s| ui.selectable_value(k, s, s.label()))).response
                });
                row(ui, "Color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut e.color));
            }
            What::Text(t) => {
                named(ui.add(egui::TextEdit::singleline(&mut t.text).desired_width(f32::INFINITY)), "Text on the path");
                row(ui, "Font", |ui| {
                    egui::ComboBox::from_id_salt("path font").width(140.0).selected_text(library::elide(&t.font, 20)).show_ui(ui, |ui| {
                        for n in &self.fonts {
                            if ui.selectable_label(*n == t.font, n).clicked() {
                                t.font = n.clone();
                            }
                        }
                    })
                    .response
                });
                row(ui, "Style", |ui| {
                    ui.toggle_value(&mut t.bold, RichText::new("B").strong());
                    ui.toggle_value(&mut t.italic, RichText::new("I").italics());
                    named(ui.color_edit_button_srgba_unmultiplied(&mut t.color), "Text color")
                });
                row(ui, "Outline", |ui| {
                    let r = ui.add(DragValue::new(&mut t.outline).range(0.0..=40.0).speed(0.1).max_decimals(1));
                    named(ui.color_edit_button_srgba_unmultiplied(&mut t.outline_color), "Outline color");
                    r
                });
                row(ui, "Letter spacing", |ui| ui.add(DragValue::new(&mut t.letter_spacing).range(-50.0..=200.0).speed(0.2).max_decimals(1)));
            }
            What::Picture(_) => {}
        }
        if !text {
            row(ui, "How many", |ui| ui.add(DragValue::new(&mut e.count).range(1..=500).speed(0.1)));
        }
        param(ui, "Size", &mut e.size, f, (0.0, 2000.0), 48.0, " px");
        if text {
            param(ui, "Start at", &mut e.from, f, (0.0, 100.0), 0.0, " %");
        } else {
            param(ui, "Spread from", &mut e.from, f, (0.0, 100.0), 0.0, " %");
            param(ui, "Spread to", &mut e.to, f, (0.0, 100.0), 100.0, " %");
        }
        param(ui, "Travel", &mut e.shift, f, (-1000.0, 1000.0), 0.0, " %");
        row(ui, "Speed", |ui| ui.add(DragValue::new(&mut e.speed).range(-500.0..=500.0).speed(0.2).max_decimals(1).suffix(" % / s")));
        param(ui, "Distance", &mut e.side, f, (-2000.0, 2000.0), 0.0, " px");
        param(ui, "Angle", &mut e.angle, f, (-3600.0, 3600.0), 0.0, "°");
        ui.checkbox(&mut e.turn, "Turn with the path");
        for (n, v) in [("Appear", &mut e.show_in), ("Disappear", &mut e.show_out)] {
            row(ui, n, |ui| {
                let c = egui::ComboBox::from_id_salt(n).width(130.0).selected_text(v.map_or("At once", |s| s.kind.label()));
                c.show_ui(ui, |ui| {
                    if ui.selectable_label(v.is_none(), "At once").clicked() {
                        *v = None;
                    }
                    for k in ShowKind::ALL {
                        if ui.selectable_label(v.is_some_and(|s| s.kind == k), k.label()).clicked() {
                            let old = v.unwrap_or(Show { kind: k, secs: 0.4, gap: 0.08, order: Order::First });
                            *v = Some(Show { kind: k, ..old });
                        }
                    }
                })
                .response
            });
            if let (Some(s), false) = (v.as_mut(), e.with_line) {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    let d = |v| DragValue::new(v).range(0.0..=30.0).speed(0.01).max_decimals(2).suffix(" s");
                    named(ui.add(d(&mut s.secs)), &format!("{n} length")).on_hover_text("How long one takes");
                    named(ui.add(d(&mut s.gap).prefix("+ ")), &format!("{n} delay")).on_hover_text("Time from one to the next");
                    let c = egui::ComboBox::from_id_salt((n, "order")).width(100.0).selected_text(s.order.label());
                    c.show_ui(ui, |ui| Order::ALL.map(|o| ui.selectable_value(&mut s.order, o, o.label())));
                });
            }
        }
        ui.checkbox(&mut e.with_line, "Appear with the line").on_hover_text("Each one appears when the end of the line gets to it, and leaves with its start");
    }

    /// Turn a border or ring into a drawn path.
    pub(super) fn to_points(&mut self, id: Id) {
        let at = self.p.clip(id).map_or(0, |c| self.playhead.clamp(c.start, c.end() - 1));
        let made = crate::compose::Renderer::default().as_points(&self.p, id, at);
        let Some((mut nodes, closed, base, lines)) = made else {
            self.say("There is no line to change yet.");
            return;
        };
        nodes.iter_mut().flat_map(Node::params_mut).for_each(|p| p.value = (p.value * 10.0).round() / 10.0);
        let Some(c) = self.p.clip_mut(id) else { return };
        for (p, b) in [(&mut c.x, base[0]), (&mut c.y, base[1])] {
            p.value += b;
            p.keys.iter_mut().for_each(|k| k.value += b);
        }
        if let ClipKind::Path(s) = &mut c.kind {
            s.route = Route::Drawn { nodes, closed };
        }
        if lines > 1 {
            self.say(format!("The border had {lines} lines. The longest one was kept; a larger gap joins them first."));
        }
        (self.paths.points, self.paths.node) = (true, None);
    }
}

/// An even change during the whole clip.
fn run(p: &mut Param, dur: i64, from: f32, to: f32) {
    *p = from.into();
    p.set_key(0, from);
    p.set_key((dur - 1).max(1), to);
    p.keys[0].ease = Ease::Linear;
}

fn draw_points(p: &egui::Painter, nodes: &[Node], closed: bool, f: f64, m: &Map, chosen: Option<usize>) {
    let v: Vec<[P; 3]> = nodes.iter().map(|n| n.at(f)).collect();
    let n = v.len();
    let pairs = if closed && n > 1 { n } else { n.saturating_sub(1) };
    for i in 0..pairs {
        let l: Vec<Pos2> = (0..=32).map(|s| m.to(path::bezier(&v[i], &v[(i + 1) % n], s as f32 / 32.0))).collect();
        p.add(egui::Shape::line(l.clone(), Stroke::new(3.0, Color32::from_black_alpha(120))));
        p.add(egui::Shape::line(l, Stroke::new(1.5, theme::ACCENT)));
    }
    if let Some([c, a, b]) = chosen.and_then(|i| v.get(i)) {
        for h in [a, b].into_iter().filter(|h| *h != c) {
            p.line_segment([m.to(*c), m.to(*h)], Stroke::new(1.0, Color32::WHITE));
            p.circle(m.to(*h), 4.5, theme::PANEL, (1.5, Color32::WHITE));
        }
    }
    for (i, q) in v.iter().enumerate() {
        let r = Rect::from_center_size(m.to(q[0]), vec2(9.0, 9.0));
        let (fill, edge) = if chosen == Some(i) { (Color32::WHITE, theme::ACCENT) } else { (theme::ACCENT, Color32::BLACK) };
        let round = if nodes[i].is_corner(f) { 1.0 } else { 4.5 };
        p.rect(r, round, fill, (1.0, edge), egui::StrokeKind::Outside);
    }
}
