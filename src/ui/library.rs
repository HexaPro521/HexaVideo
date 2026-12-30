//! Left panel: media bin, effects, transitions and generators.

use super::*;
use egui::{Align2, FontId, Rect, Sense, StrokeKind, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    Media,
    Effects,
    Transitions,
    Animate,
    Create,
}

impl Tab {
    pub const ALL: [(Tab, &str); 5] = [
        (Tab::Media, "Media"),
        (Tab::Effects, "Effects"),
        (Tab::Transitions, "Transitions"),
        (Tab::Animate, "Animate"),
        (Tab::Create, "Create"),
    ];
}

#[derive(Default)]
pub struct State {
    pub tab: Tab,
    filter: String,
    /// Which animations are listed: in, out or loop.
    group: usize,
    /// Small pictures of the shapes.
    shapes: HashMap<ShapeKind, egui::TextureHandle>,
    paths: HashMap<paths::PathPick, egui::TextureHandle>,
}

pub fn elide(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max.saturating_sub(1)).collect::<String>() + "…" }
}

fn length(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// A little block that acts out the animation while the pointer is over it.
fn demo(ui: &egui::Ui, r: Rect, a: animate::Pick, moving: bool) {
    let t = if moving { ui.input(|i| i.time) } else { 0.0 };
    let m = match a {
        _ if !moving => animate::STILL,
        animate::Pick::In(k) => animate::moving(k, ((t % 1.6) / 0.9) as f32, false),
        animate::Pick::Out(k) => animate::moving(k, ((1.6 - t % 1.6) / 0.9) as f32, false),
        animate::Pick::Loop(k) => animate::looping(k, ((t / k.seconds()) % 1.0) as f32),
    };
    let p = ui.painter_at(r);
    p.rect_filled(r, 3.0, theme::BG);
    let c = r.center() + vec2(m.shift[0] * r.width(), m.shift[1] * r.height());
    let half = vec2(8.0 * m.zoom * m.squash, 6.0 * m.zoom);
    let turn = egui::emath::Rot2::from_angle(m.turn.to_radians());
    let right = half.x * (2.0 * m.shown - 1.0);
    let q = [(-half.x, -half.y), (right, -half.y), (right, half.y), (-half.x, half.y)].map(|(x, y)| c + turn * vec2(x, y));
    let color = theme::MOTION.gamma_multiply(m.opacity * (1.0 - 12.0 * m.blur));
    p.add(egui::Shape::convex_polygon(q.to_vec(), color, egui::Stroke::NONE));
    if moving {
        ui.ctx().request_repaint();
    }
}

/// A shape as a small picture, three times as fine as it is shown.
fn sample(ctx: &egui::Context, kind: ShapeKind) -> egui::TextureHandle {
    let mut s = ShapeProps::new(kind, 1080);
    let k = 22.0 / s.width.value.max(s.height.value);
    if kind == ShapeKind::Line {
        s.outline = (2.5 / k).into();
    }
    let c = theme::ACCENT;
    s.color = [c.r(), c.g(), c.b(), 255];
    let (img, _) = crate::shape::draw(&s, 3.0 * k);
    let img = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.px);
    ctx.load_texture(kind.label(), img, egui::TextureOptions::LINEAR)
}

impl App {
    pub(super) fn library_ui(&mut self, ui: &mut egui::Ui) {
        if !self.compact {
            ui.horizontal(|ui| {
                // All of them must fit the usual width.
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().button_padding.x = 5.0;
                let places = Tab::ALL.map(|(t, n)| ui.selectable_value(&mut self.library.tab, t, n).rect);
                motion::underline(ui, "library", &places, Some(self.library.tab as usize));
            });
            ui.separator();
        }
        // On a phone the whole sheet moves instead.
        let key = if self.compact { 0 } else { self.library.tab as i64 };
        motion::enter(ui, "library", key, vec2(18.0, 0.0), |ui| self.tab_ui(ui));
    }

    fn tab_ui(&mut self, ui: &mut egui::Ui) {
        let hint = |ui: &mut egui::Ui, drag: &str, tap: &str| {
            ui.label(RichText::new(if self.compact { tap } else { drag }).color(theme::DIM));
        };
        match self.library.tab {
            Tab::Media => self.media_ui(ui),
            Tab::Effects => {
                hint(ui, "Drag onto a clip, or click to add to the selected clips.", "Tap to add to the selected clips.");
                self.cards(ui, EffectKind::ALL.map(|k| (k.label(), Payload::Effect(k))).to_vec());
            }
            Tab::Transitions => {
                hint(ui, "Drag onto the start or end of a clip.", "Tap to add to the end of the selected clip that is nearest the playhead.");
                self.cards(ui, TransitionKind::ALL.map(|k| (k.label(), Payload::Transition(k))).to_vec());
            }
            Tab::Animate => {
                hint(ui, "Drag onto a clip, or click to add to the selected clips.", "Tap to add to the selected clips.");
                ui.horizontal(|ui| {
                    let mut places = vec![];
                    for (i, n) in ["In", "Out", "Loop"].into_iter().enumerate() {
                        let b = egui::Button::selectable(self.library.group == i, n).min_size(vec2(56.0, 0.0));
                        let r = ui.add(b);
                        if r.clicked() {
                            self.library.group = i;
                        }
                        places.push(r.rect);
                    }
                    motion::underline(ui, "group", &places, Some(self.library.group));
                });
                let all: Vec<_> = match self.library.group {
                    0 => MoveKind::ALL.map(animate::Pick::In).to_vec(),
                    1 => MoveKind::ALL.map(animate::Pick::Out).to_vec(),
                    _ => LoopKind::ALL.map(animate::Pick::Loop).to_vec(),
                };
                let cards = all.into_iter().map(|a| (a.label(), Payload::Animate(a))).collect();
                motion::enter(ui, "group", self.library.group as i64, vec2(18.0, 0.0), |ui| self.cards(ui, cards));
            }
            Tab::Create => {
                hint(ui, "Drag to the timeline, or click to add at the playhead.", "Tap to add at the playhead.");
                let mut cards = vec![
                    ("Title", Payload::Title),
                    ("Color / gradient", Payload::Solid),
                    ("Adjustment layer", Payload::Adjustment),
                ];
                cards.extend(ShapeKind::ALL.map(|k| (k.label(), Payload::Shape(k))));
                cards.extend(paths::PathPick::all().map(|k| (k.label(), Payload::Path(k))));
                self.cards(ui, cards);
            }
        }
    }

    fn cards(&mut self, ui: &mut egui::Ui, items: Vec<(&'static str, Payload)>) {
        // Fingers scroll the list by dragging, so nothing in it can be dragged.
        let sense = if self.compact { Sense::click() } else { Sense::click_and_drag() };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let w = (ui.available_width() - 6.0) / 2.0;
            ui.horizontal_wrapped(|ui| {
                for (name, payload) in items {
                    let (r, resp) = ui.allocate_exact_size(vec2(w - 3.0, if self.compact { 42.0 } else { 34.0 }), sense);
                    // Lights up under the pointer and gives way when pressed.
                    let lit = motion::glow(ui.ctx(), resp.id.with("lit"), resp.hovered());
                    let down = motion::glow(ui.ctx(), resp.id.with("down"), resp.is_pointer_button_down_on());
                    let fill = motion::mix(theme::RAISED, ui.visuals().widgets.hovered.bg_fill, lit);
                    let r = r.shrink(1.5 * down);
                    ui.painter().rect_filled(r, 4.0, fill);
                    let mut middle = r.center();
                    if let Payload::Animate(a) = payload {
                        let box_ = Rect::from_min_size(r.min, vec2(38.0, r.height())).shrink(3.0);
                        demo(ui, box_, a, resp.hovered());
                        middle.x += 17.0;
                    }
                    let icon = match payload {
                        Payload::Shape(k) => Some(self.library.shapes.entry(k).or_insert_with(|| sample(ui.ctx(), k))),
                        Payload::Path(k) => Some(self.library.paths.entry(k).or_insert_with(|| k.sample(ui.ctx()))),
                        _ => None,
                    };
                    if let Some(t) = icon {
                        let at = Rect::from_center_size(pos2(r.left() + 20.0, r.center().y), t.resolution_vec2() / 3.0);
                        ui.painter().image(t.id(), at, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        middle.x += 14.0;
                    }
                    ui.painter().text(middle, Align2::CENTER_CENTER, name, FontId::proportional(13.0), theme::TEXT);
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                    if !self.compact {
                        resp.dnd_set_drag_payload(payload.clone());
                    }
                    if resp.clicked() {
                        self.apply_payload(payload);
                        if !self.sel.is_empty() {
                            self.sheet = None;
                        }
                    }
                }
            });
        });
    }

    fn apply_payload(&mut self, p: Payload) {
        let at = self.playhead;
        match p {
            Payload::Title => self.add_title(at),
            Payload::Shape(k) => self.add_shape(at, k),
            Payload::Path(k) => self.add_path(at, k),
            Payload::Solid => self.add_solid(at),
            Payload::Adjustment => self.add_adjustment(at),
            Payload::Effect(k) => self.add_effect(&self.sel.clone(), k),
            Payload::Animate(a) => self.add_animation(&self.sel.clone(), a),
            Payload::Transition(k) => {
                if self.sel.is_empty() {
                    self.say("Select a clip first, or drag the transition onto one.");
                }
                for id in self.sel.clone() {
                    self.add_transition(id, at, k);
                }
            }
            Payload::Media(id) => {
                self.sel = self.p.place_media(id, None, at, false);
                self.after_place();
            }
        }
    }

    pub(super) fn after_place(&mut self) {
        if let Some(e) = self.sel.iter().filter_map(|i| self.p.clip(*i)).map(Clip::end).max() {
            self.view.reveal = Some(e);
        }
    }

    fn media_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("+ Import").on_hover_text(platform::keys("Ctrl+I, or drop files anywhere")).clicked() {
                self.import_dialog();
            }
            let search = egui::TextEdit::singleline(&mut self.library.filter).hint_text("Search");
            named(ui.add(search.desired_width(f32::INFINITY)), "Search media");
        });
        if self.p.media.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading("No media yet");
                ui.label(RichText::new("Drop videos, music and pictures here,\nor use Import.").color(theme::DIM));
            });
            return;
        }
        let filter = self.library.filter.to_lowercase();
        let mut act: Option<(Id, u8)> = None;
        let sense = if self.compact { Sense::click() } else { Sense::click_and_drag() };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for m in self.p.media.iter().filter(|m| m.name.to_lowercase().contains(&filter)) {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), sense);
                let p = ui.painter_at(r);
                let lit = motion::glow(ui.ctx(), resp.id.with("lit"), resp.hovered());
                if lit > 0.0 {
                    p.rect_filled(r, 4.0, theme::RAISED.gamma_multiply(lit));
                }
                let lost = self.missing.contains(&m.path);
                let th = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(85.0, 48.0));
                p.rect_filled(th, 3.0, theme::BG);
                match self.strips.get(&m.path).and_then(|s| Some((s, s.tex.as_ref()?))) {
                    Some((s, t)) => {
                        // Hovering scrubs through the thumbnails.
                        let k = resp.hover_pos().map_or(0.1, |h| (h.x - r.left()) / r.width());
                        let i = ((k * s.count as f32) as usize).min(s.count - 1) as f32;
                        let n = s.count as f32;
                        let uv = Rect::from_min_max(pos2(i / n, 0.0), pos2((i + 1.0) / n, 1.0));
                        let k = (th.width() / s.aspect).min(th.height());
                        p.image(t.id(), Rect::from_center_size(th.center(), vec2(k * s.aspect, k)), uv, Color32::WHITE);
                    }
                    None => {
                        let icon = if m.kind == MediaKind::Audio { "Audio" } else { "..." };
                        p.text(th.center(), Align2::CENTER_CENTER, icon, FontId::proportional(13.0), theme::DIM);
                    }
                }
                let x = th.right() + 8.0;
                let chars = ((r.right() - x) / 7.0) as usize;
                let name_color = if lost { theme::ERROR } else { theme::TEXT };
                p.text(pos2(x, r.top() + 8.0), Align2::LEFT_TOP, elide(&m.name, chars), FontId::proportional(13.5), name_color);
                let info = if lost {
                    if self.compact { "File missing: tap to find it" } else { "File missing: right-click to relink" }.into()
                } else {
                    match m.kind {
                        MediaKind::Audio => format!("{}  {}", length(m.duration), m.acodec),
                        MediaKind::Image => format!("{}x{}", m.width, m.height),
                        MediaKind::Video => {
                            let px = if m.proxy.is_some() { "  proxy" } else { "" };
                            format!("{}  {}x{}  {} fps{px}", length(m.duration), m.width, m.height, m.fps.label())
                        }
                    }
                };
                p.text(pos2(x, r.top() + 30.0), Align2::LEFT_TOP, info, FontId::proportional(11.5), theme::DIM);
                p.rect_stroke(th, 3.0, (1.0, theme::LINE), StrokeKind::Inside);
                let name = m.name.clone();
                resp.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if !self.compact {
                    resp.dnd_set_drag_payload(Payload::Media(m.id));
                }
                let resp = resp.on_hover_text(m.path.to_string_lossy());
                if self.compact && resp.clicked() {
                    act = Some((m.id, if lost { 5 } else { 8 }));
                } else if !self.compact && resp.double_clicked() {
                    act = Some((m.id, 0));
                }
                resp.context_menu(|ui| {
                    let mut b = |ui: &mut egui::Ui, on: bool, n: &str, k: u8| {
                        if ui.add_enabled(on, egui::Button::new(n)).clicked() {
                            act = Some((m.id, k));
                            ui.close();
                        }
                    };
                    b(ui, !lost, "Place at playhead (overwrite)", 0);
                    b(ui, !lost, "Insert at playhead (push clips)", 1);
                    b(ui, !lost, "Append to the end", 2);
                    ui.separator();
                    if !WEB {
                        b(ui, m.kind == MediaKind::Video && !lost && !m.alpha && m.proxy.is_none(), "Create proxy", 3);
                    }
                    b(ui, m.kind == MediaKind::Video, "Match project to this clip", 4);
                    b(ui, true, "Relink file...", 5);
                    if !WEB {
                        b(ui, !lost, if cfg!(target_os = "macos") { "Show in Finder" } else if cfg!(windows) { "Show in Explorer" } else { "Show in folder" }, 6);
                    }
                    ui.separator();
                    b(ui, true, "Remove from project", 7);
                });
            }
        });
        let Some((id, what)) = act else { return };
        let Some(m) = self.p.media(id).cloned() else { return };
        match what {
            0..=2 => {
                let at = if what == 2 { self.p.duration() } else { self.playhead };
                self.sel = self.p.place_media(id, None, at, what == 1);
                self.after_place();
            }
            3 => self.jobs.proxy(&m),
            4 => {
                (self.p.width, self.p.height) = (m.width / 2 * 2, m.height / 2 * 2);
                self.p.set_fps(m.fps);
            }
            5 => self.pick(Pick::Relink(id)),
            6 => platform::reveal(&m.path, true),
            // A tap: pictures follow each other, sound starts at the playhead.
            8 => {
                if m.kind == MediaKind::Audio {
                    let (at, end) = (self.playhead, self.playhead + (m.duration * self.p.fps.get()) as i64);
                    let free = |t: &Track| {
                        t.kind == TrackKind::Audio && !t.locked && t.clips.iter().all(|c| c.end() <= at || c.start >= end)
                    };
                    let t = self.p.tracks.iter().position(free);
                    let t = t.unwrap_or_else(|| self.p.add_track(TrackKind::Audio));
                    self.sel = self.p.place_media(id, Some(t), at, false);
                } else {
                    let end = self.p.duration();
                    self.sel = self.p.place_media(id, None, end, false);
                }
                self.after_place();
                self.sheet = None;
            }
            _ => {
                let used = self.p.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.kind.media() == Some(id)).count();
                for t in &mut self.p.tracks {
                    t.clips.retain(|c| c.kind.media() != Some(id));
                }
                self.p.media.retain(|m| m.id != id);
                if used > 0 {
                    self.say(format!("Removed {} and {used} clips that used it. {} brings them back.", m.name, platform::keys("Ctrl+Z")));
                }
            }
        }
    }
}
