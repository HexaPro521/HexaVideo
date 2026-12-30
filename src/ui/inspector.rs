//! Right panel: properties of the selected clip.

use super::*;
use egui::{DragValue, vec2};

/// One animatable value: a label, a number and a keyframe button.
pub(super) fn param(ui: &mut egui::Ui, label: &str, p: &mut Param, frame: i64, range: (f32, f32), default: f32, suffix: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(104.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(104.0);
            let l = ui.add(egui::Label::new(label).sense(egui::Sense::click()));
            if l.on_hover_text("Double-click to reset").double_clicked() {
                *p = default.into();
            }
        });
        let mut v = p.at(frame as f64);
        let span = (range.1 - range.0).abs();
        let w = ui.available_width() - 30.0;
        let bounded = span <= 400.0;
        let changed = if bounded {
            ui.spacing_mut().slider_width = (w - 66.0).max(30.0);
            named(ui.add(egui::Slider::new(&mut v, range.0..=range.1).suffix(suffix).max_decimals(2)), label).changed()
        } else {
            let d = DragValue::new(&mut v).range(range.0..=range.1).speed(1.0).suffix(suffix).max_decimals(1);
            named(ui.add_sized([w.max(60.0), 20.0], d), label).changed()
        };
        if changed {
            p.set(frame, v);
        }
        let on = p.key_at(frame).is_some();
        let c = if on {
            theme::ACCENT
        } else if p.animated() {
            Color32::from_rgb(160, 118, 60)
        } else {
            theme::DIM
        };
        let b = egui::Button::new(RichText::new(if p.animated() { "◆" } else { "◇" }).color(c)).frame(false);
        let r = named(ui.add(b), &format!("{label} keyframe"));
        let r = r.on_hover_text("Click: add or remove a keyframe here\nRight-click: animation options");
        if r.clicked() {
            p.toggle_key(frame);
        }
        r.context_menu(|ui| {
            ui.set_min_width(130.0);
            let i = p.keys.partition_point(|k| k.frame <= frame);
            if i > 0 {
                ui.label(RichText::new("Motion after this key").color(theme::DIM));
                for e in Ease::ALL {
                    if ui.selectable_label(p.keys[i - 1].ease == e, e.label()).clicked() {
                        p.keys[i - 1].ease = e;
                        ui.close();
                    }
                }
                ui.separator();
            }
            if ui.button("Remove all keyframes").clicked() {
                *p = p.at(frame as f64).into();
                ui.close();
            }
            if ui.button("Reset").clicked() {
                *p = default.into();
                ui.close();
            }
        });
    });
}

pub(super) fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(104.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(104.0);
            ui.label(label);
        });
        named(add(ui), label);
    });
}

pub(super) fn section(ui: &mut egui::Ui, name: &str, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(RichText::new(name).strong()).default_open(open).show_unindented(ui, |ui| {
        add(ui);
        ui.add_space(4.0);
    });
}

fn transition_row(ui: &mut egui::Ui, label: &str, t: &mut Option<Transition>, max: i64, fps: f64, audio: bool) {
    row(ui, label, |ui| {
        let name = match t {
            None => "None",
            Some(_) if audio => "Crossfade",
            Some(t) => t.kind.label(),
        };
        let combo = egui::ComboBox::from_id_salt(label).width(112.0).selected_text(name).show_ui(ui, |ui| {
            if ui.selectable_label(t.is_none(), "None").clicked() {
                *t = None;
            }
            let kinds = if audio { &TransitionKind::ALL[..1] } else { &TransitionKind::ALL[..] };
            for k in kinds {
                let n = if audio { "Crossfade" } else { k.label() };
                if ui.selectable_label(t.is_some_and(|t| t.kind == *k), n).clicked() {
                    let dur = t.map_or((fps * 0.8).round() as i64, |t| t.dur).clamp(1, max);
                    *t = Some(Transition { kind: *k, dur });
                }
            }
        });
        if let Some(t) = t {
            let mut s = t.dur as f64 / fps;
            let d = DragValue::new(&mut s).speed(0.02).range(0.04..=max as f64 / fps).suffix(" s").max_decimals(2);
            if named(ui.add(d), "Transition length").changed() {
                t.dur = ((s * fps).round() as i64).clamp(1, max);
            }
        }
        combo.response
    });
}

/// Returns whether another animation was picked.
fn animation_row<K: Copy + PartialEq>(
    ui: &mut egui::Ui, label: &str, all: &[K], name: impl Fn(K) -> &'static str, now: Option<(K, &mut i64)>, max: i64, fps: f64,
) -> Option<Option<K>> {
    let mut picked = None;
    row(ui, label, |ui| {
        let kind = now.as_ref().map(|n| n.0);
        let combo = egui::ComboBox::from_id_salt((label, "animation")).width(112.0).selected_text(kind.map_or("None", &name));
        let combo = combo.show_ui(ui, |ui| {
            if ui.selectable_label(kind.is_none(), "None").clicked() {
                picked = Some(None);
            }
            for k in all {
                if ui.selectable_label(kind == Some(*k), name(*k)).clicked() {
                    picked = Some(Some(*k));
                }
            }
        });
        if let Some((_, dur)) = now {
            let mut s = *dur as f64 / fps;
            let d = DragValue::new(&mut s).speed(0.02).range(0.04..=max as f64 / fps).suffix(" s").max_decimals(2);
            if named(ui.add(d), "Animation length").changed() {
                *dur = ((s * fps).round() as i64).clamp(1, max.max(1));
            }
        }
        combo.response
    });
    picked
}

fn shape_ui(ui: &mut egui::Ui, s: &mut ShapeProps, f: i64, fps: f64) {
    let line = s.kind == ShapeKind::Line;
    let num = |ui: &mut egui::Ui, n: &str, v: &mut f32, r: std::ops::RangeInclusive<f32>, suffix: &str| {
        row(ui, n, |ui| ui.add(DragValue::new(v).range(r).speed(0.5).max_decimals(1).suffix(suffix)));
    };
    row(ui, "Shape", |ui| {
        let c = egui::ComboBox::from_id_salt("shape").width(130.0).selected_text(s.kind.label());
        c.show_ui(ui, |ui| {
            for k in ShapeKind::ALL {
                if ui.selectable_label(s.kind == k, k.label()).clicked() {
                    // A line has no inside, and other shapes need a height.
                    if k == ShapeKind::Line && s.outline.max() <= 0.0 {
                        s.outline = 12.0.into();
                    }
                    if s.kind == ShapeKind::Line {
                        s.outline = 0.0.into();
                        if s.height.max() < 1.0 {
                            s.height = (s.width.at(f as f64) * 0.5).round().into();
                        }
                    }
                    s.kind = k;
                }
            }
        })
        .response
    });
    let size = (1.0, 8000.0);
    param(ui, if line { "Length" } else { "Width" }, &mut s.width, f, size, 400.0, " px");
    if !line {
        param(ui, "Height", &mut s.height, f, size, 400.0, " px");
    }
    if s.kind.corners() {
        param(ui, "Round corners", &mut s.round, f, (0.0, 2000.0), 0.0, " px");
    }
    if matches!(s.kind, ShapeKind::Polygon | ShapeKind::Star) {
        let n = if s.kind == ShapeKind::Star { "Points" } else { "Corners" };
        row(ui, n, |ui| ui.add(DragValue::new(&mut s.points).range(3..=60).speed(0.05)));
    }
    if s.kind == ShapeKind::Star {
        num(ui, "Inner size", &mut s.inner, 2.0..=100.0, " %");
    }
    if !line {
        ui.checkbox(&mut s.fill, "Fill");
    }
    if s.fill || line {
        row(ui, "Color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut s.color));
        ui.checkbox(&mut s.gradient, "Gradient");
        if s.gradient {
            row(ui, "Second color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut s.color2));
            num(ui, "Direction", &mut s.angle, -360.0..=360.0, "°");
        }
    }
    param(ui, if line { "Thickness" } else { "Outline" }, &mut s.outline, f, (0.0, 400.0), 0.0, " px");
    if s.outline.max() > 0.0 {
        if !line {
            row(ui, "Outline color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut s.outline_color));
        }
        num(ui, "Dashes", &mut s.dash, 0.0..=1000.0, " px");
        param(ui, "Drawn", &mut s.drawn, f, (0.0, 100.0), 100.0, " %");
        let b = ui.button("Draw it in").on_hover_text("Draws the outline during the first second");
        if b.clicked() {
            s.drawn = 100.0.into();
            s.drawn.set_key(0, 0.0);
            s.drawn.set_key(fps.round() as i64, 100.0);
        }
    }
    ui.checkbox(&mut s.shadow, "Shadow");
    if s.shadow {
        row(ui, "Shadow color", |ui| ui.color_edit_button_srgba_unmultiplied(&mut s.shadow_color));
        num(ui, "Shadow X", &mut s.shadow_offset[0], -200.0..=200.0, " px");
        num(ui, "Shadow Y", &mut s.shadow_offset[1], -200.0..=200.0, " px");
        num(ui, "Shadow blur", &mut s.shadow_blur, 0.0..=200.0, " px");
    }
}

impl App {
    pub(super) fn inspector_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.primary() else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading("Nothing selected");
                ui.label(RichText::new("Click a clip to edit its properties.").color(theme::DIM));
            });
            return;
        };
        let Some((t, i)) = self.p.locate(id) else { return };
        let locked = self.p.tracks[t].locked;
        // Work on a copy so the rest of the project stays readable.
        let mut c = self.p.tracks[t].clips[i].clone();
        let fps = self.p.fps.get();
        let f = (self.playhead - c.start).clamp(0, c.dur - 1);
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let mut speed = None;
        let mut animated = None;
        let (mut to_points, mut around) = (false, None);

        ui.horizontal(|ui| {
            named(ui.checkbox(&mut c.enabled, ""), "Enabled").on_hover_text("Enabled");
            named(ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(f32::INFINITY)), "Clip name");
        });
        if self.sel.len() > 1 {
            ui.label(RichText::new(format!("{} clips selected, showing the first", self.sel.len())).color(theme::DIM));
        }
        ui.separator();
        ui.push_id(id, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.add_enabled_ui(!locked, |ui| {
                    if let ClipKind::Text(t) = &mut c.kind {
                        section(ui, "Text", true, |ui| self.text_ui(ui, t, f));
                    }
                    if let ClipKind::Shape(s) = &mut c.kind {
                        section(ui, "Shape", true, |ui| shape_ui(ui, s, f, fps));
                    }
                    if let ClipKind::Path(s) = &mut c.kind {
                        to_points = self.path_ui(ui, s, f, c.dur);
                    }
                    if let ClipKind::Solid { top, bottom } = &mut c.kind {
                        section(ui, "Color", true, |ui| {
                            row(ui, "Top", |ui| ui.color_edit_button_srgba_unmultiplied(top));
                            row(ui, "Bottom", |ui| ui.color_edit_button_srgba_unmultiplied(bottom));
                        });
                    }
                    if !c.kind.is_audio() {
                        section(ui, "Transform", true, |ui| {
                            if !matches!(c.kind, ClipKind::Adjustment) {
                                param(ui, "Position X", &mut c.x, f, (-10000.0, 10000.0), 0.0, " px");
                                param(ui, "Position Y", &mut c.y, f, (-10000.0, 10000.0), 0.0, " px");
                                param(ui, "Scale", &mut c.scale, f, (0.0, 2000.0), 100.0, " %");
                                param(ui, "Rotation", &mut c.rotation, f, (-3600.0, 3600.0), 0.0, "°");
                                param(ui, "Anchor X", &mut c.anchor_x, f, (-10000.0, 10000.0), 0.0, " px");
                                param(ui, "Anchor Y", &mut c.anchor_y, f, (-10000.0, 10000.0), 0.0, " px");
                            }
                            param(ui, "Opacity", &mut c.opacity, f, (0.0, 100.0), 100.0, " %");
                            if !matches!(c.kind, ClipKind::Adjustment) {
                                row(ui, "Blend mode", |ui| {
                                    let b = egui::ComboBox::from_id_salt("blend").selected_text(format!("{:?}", c.blend));
                                    b.show_ui(ui, |ui| {
                                        for b in Blend::ALL {
                                            ui.selectable_value(&mut c.blend, b, format!("{b:?}"));
                                        }
                                    })
                                    .response
                                });
                                let path = matches!(c.kind, ClipKind::Path(_));
                                if !path {
                                    ui.horizontal(|ui| {
                                    ui.toggle_value(&mut c.flip_h, "Flip H");
                                    ui.toggle_value(&mut c.flip_v, "Flip V");
                                    if let Some(m) = c.kind.media().and_then(|m| self.p.media(m)) {
                                        let (w, h) = (m.width as f32, m.height as f32);
                                        let fit = (pw / w).min(ph / h);
                                        if ui.button("Fit").clicked() {
                                            c.scale = 100.0.into();
                                        }
                                        if ui.button("Fill").clicked() {
                                            c.scale = ((pw / w).max(ph / h) / fit * 100.0).into();
                                        }
                                        if ui.button("1:1").on_hover_text("One source pixel per project pixel").clicked() {
                                            c.scale = (100.0 / fit).into();
                                        }
                                    }
                                    });
                                }
                            }
                        });
                        if !matches!(c.kind, ClipKind::Adjustment | ClipKind::Path(_)) {
                            section(ui, "Path", c.follow.is_some(), |ui| around = self.follow_ui(ui, &mut c, f));
                            section(ui, "Crop", false, |ui| {
                                for (i, n) in ["Left", "Top", "Right", "Bottom"].into_iter().enumerate() {
                                    param(ui, n, &mut c.crop[i], f, (0.0, 100.0), 0.0, " %");
                                }
                            });
                        }
                    }
                    if c.kind.is_audio() {
                        section(ui, "Sound", true, |ui| {
                            param(ui, "Volume", &mut c.volume, f, (-60.0, 30.0), 0.0, " dB");
                            param(ui, "Pan", &mut c.pan, f, (-100.0, 100.0), 0.0, "");
                            let eq = |ui: &mut egui::Ui, n: &str, v: &mut f32, r: std::ops::RangeInclusive<f32>, s: &str| {
                                row(ui, n, |ui| {
                                    ui.spacing_mut().slider_width = (ui.available_width() - 96.0).max(30.0);
                                    ui.add(egui::Slider::new(v, r).suffix(s).max_decimals(1))
                                });
                            };
                            eq(ui, "Bass", &mut c.bass, -18.0..=18.0, " dB");
                            eq(ui, "Treble", &mut c.treble, -18.0..=18.0, " dB");
                            eq(ui, "Low cut", &mut c.low_cut, 0.0..=400.0, " Hz");
                            if ui.button("Normalize to -1 dB").clicked() {
                                match audio::clip_peak_db(&self.p, &c) {
                                    Some(d) => c.volume = (-1.0 - d).clamp(-60.0, 30.0).into(),
                                    None => self.toast = Some(("The clip is silent or still being prepared.".into(), false, Instant::now())),
                                }
                            }
                        });
                    }
                    if c.kind.timed() {
                        section(ui, "Speed", false, |ui| {
                            if c.speed <= 0.0 {
                                ui.label(RichText::new("Freeze frame").color(theme::DIM));
                                return;
                            }
                            let mut v = c.speed * 100.0;
                            row(ui, "Speed", |ui| {
                                let d = DragValue::new(&mut v).range(5.0..=2000.0).speed(1.0).suffix(" %").max_decimals(1);
                                // Applied when the drag or typing ends: each step changes the length.
                                let r = ui.add(d.update_while_editing(false));
                                let key = egui::Id::unique("speed-draft");
                                if r.dragged() {
                                    ui.data_mut(|d| d.insert_temp(key, v));
                                    ui.label(format!("{v:.0} %"));
                                } else if r.drag_stopped() {
                                    speed = ui.data_mut(|d| d.remove_temp::<f64>(key));
                                } else if r.changed() {
                                    speed = Some(v);
                                }
                                r
                            });
                            ui.horizontal(|ui| {
                                for s in [25, 50, 100, 200, 400] {
                                    if ui.small_button(format!("{s}%")).clicked() {
                                        speed = Some(s as f64);
                                    }
                                }
                            });
                            ui.checkbox(&mut c.reverse, "Reverse");
                            if c.kind.is_audio() {
                                ui.checkbox(&mut c.keep_pitch, "Keep pitch");
                            }
                        });
                    }
                    if !c.kind.is_audio() && !matches!(c.kind, ClipKind::Adjustment) {
                        section(ui, "Animation", true, |ui| {
                            use animate::Pick;
                            let dur = c.dur;
                            let now = c.anim_in.as_mut().map(|a| (a.kind, &mut a.dur));
                            match animation_row(ui, "In", &MoveKind::ALL, |k| k.label(false), now, dur, fps) {
                                Some(Some(k)) => animated = Some(Pick::In(k)),
                                Some(None) => c.anim_in = None,
                                None => {}
                            }
                            let now = c.anim_out.as_mut().map(|a| (a.kind, &mut a.dur));
                            match animation_row(ui, "Out", &MoveKind::ALL, |k| k.label(true), now, dur, fps) {
                                Some(Some(k)) => animated = Some(Pick::Out(k)),
                                Some(None) => c.anim_out = None,
                                None => {}
                            }
                            let now = c.anim_loop.as_mut().map(|a| (a.kind, &mut a.dur));
                            match animation_row(ui, "Loop", &LoopKind::ALL, LoopKind::label, now, dur.max((fps * 60.0) as i64), fps) {
                                Some(Some(k)) => animated = Some(Pick::Loop(k)),
                                Some(None) => c.anim_loop = None,
                                None => {}
                            }
                            if let Some(a) = animated {
                                a.put(&mut c, fps);
                            }
                        });
                    }
                    section(ui, "Fades and transitions", false, |ui| {
                        let (dur, audio) = (c.dur, c.kind.is_audio());
                        let (fin, fout) = (c.fade_in, c.fade_out);
                        for (n, other, v) in [("Fade in", fout, &mut c.fade_in), ("Fade out", fin, &mut c.fade_out)] {
                            row(ui, n, |ui| {
                                let mut s = *v as f64 / fps;
                                let max = (dur - other).max(0) as f64 / fps;
                                let d = DragValue::new(&mut s).speed(0.02).range(0.0..=max).suffix(" s").max_decimals(2);
                                let r = ui.add(d);
                                if r.changed() {
                                    *v = (s * fps).round() as i64;
                                }
                                r
                            });
                        }
                        transition_row(ui, "Start", &mut c.trans_in, dur, fps, audio);
                        transition_row(ui, "End", &mut c.trans_out, dur, fps, audio);
                    });
                    if !c.kind.is_audio() {
                        self.effects_ui(ui, &mut c, f);
                    }
                });
            });
        });
        if locked {
            return;
        }
        // Reversing must affect linked sound and picture alike.
        let was = self.p.tracks[t].clips[i].reverse;
        if c.reverse != was {
            for l in self.p.with_links(&[id].into()) {
                if let Some(x) = self.p.clip_mut(l) {
                    x.reverse = c.reverse;
                }
            }
        }
        self.p.tracks[t].clips[i] = c;
        if to_points {
            self.to_points(id);
        }
        if let Some(k) = around {
            self.sel = [id].into();
            self.add_path(self.playhead, k);
            return;
        }
        if let Some(a) = animated {
            self.show_animation(id, a);
        }
        if let Some((clip, i)) = self.lut_for.take() {
            self.pick(Pick::Lut(clip, i));
        }
        if let Some(s) = speed {
            let ids = self.linked();
            self.p.set_speed(&ids, s / 100.0, true);
        }
    }

    fn effects_ui(&mut self, ui: &mut egui::Ui, c: &mut Clip, f: i64) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Effects").strong());
            ui.menu_button("+ Add", |ui| {
                egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for k in EffectKind::ALL {
                        if ui.button(k.label()).clicked() {
                            c.effects.push(Effect::new(k));
                            ui.close();
                        }
                    }
                });
            });
        });
        let mut act = None;
        let n = c.effects.len();
        for (i, e) in c.effects.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                egui::Frame::new().fill(theme::BG).corner_radius(4).inner_margin(6).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut e.enabled, RichText::new(e.kind.label()).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✖").on_hover_text("Remove").clicked() {
                                act = Some((i, i));
                            }
                            if i + 1 < n && ui.small_button("⬇").on_hover_text("Apply later").clicked() {
                                act = Some((i, i + 1));
                            }
                            if i > 0 && ui.small_button("⬆").on_hover_text("Apply earlier").clicked() {
                                act = Some((i, i - 1));
                            }
                        });
                    });
                    if e.kind.uses_color() {
                        row(ui, "Key color", |ui| ui.color_edit_button_srgb(&mut e.color));
                    }
                    if e.kind == EffectKind::Lut {
                        let name = e.file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
                        if ui.button(name.unwrap_or("Choose .cube file...".into())).clicked() {
                            self.lut_for = Some((c.id, i));
                        }
                    }
                    for (s, p) in e.kind.specs().iter().zip(&mut e.params) {
                        if (s.min, s.max) == (0.0, 1.0) {
                            let mut on = p.value >= 0.5;
                            if ui.checkbox(&mut on, s.name).changed() {
                                *p = if on { 1.0 } else { 0.0 }.into();
                            }
                        } else {
                            param(ui, s.name, p, f, (s.min, s.max), s.default, "");
                        }
                    }
                });
            });
        }
        match act {
            Some((a, b)) if a == b => drop(c.effects.remove(a)),
            Some((a, b)) => c.effects.swap(a, b),
            None => {}
        }
    }

    fn text_ui(&mut self, ui: &mut egui::Ui, t: &mut TextProps, f: i64) {
        named(ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(3).desired_width(f32::INFINITY)), "Title text");
        row(ui, "Font", |ui| {
            egui::ComboBox::from_id_salt("font").width(150.0).selected_text(library::elide(&t.font, 20)).show_ui(ui, |ui| {
                for n in &self.fonts {
                    if ui.selectable_label(*n == t.font, n).clicked() {
                        t.font = n.clone();
                    }
                }
            })
            .response
        });
        let num = |ui: &mut egui::Ui, n: &str, v: &mut f32, r: std::ops::RangeInclusive<f32>, speed: f64| {
            row(ui, n, |ui| ui.add(DragValue::new(v).range(r).speed(speed).max_decimals(2)));
        };
        row(ui, "Style", |ui| {
            ui.toggle_value(&mut t.bold, RichText::new("B").strong());
            ui.toggle_value(&mut t.italic, RichText::new("I").italics());
            let r = ui.color_edit_button_srgba_unmultiplied(&mut t.color);
            for (a, n) in [(Align::Left, "Left"), (Align::Center, "Mid"), (Align::Right, "Right")] {
                ui.selectable_value(&mut t.align, a, n);
            }
            r
        });
        num(ui, "Size", &mut t.size, 4.0..=1000.0, 0.5);
        num(ui, "Line height", &mut t.line_height, 0.5..=4.0, 0.01);
        num(ui, "Letter spacing", &mut t.letter_spacing, -50.0..=200.0, 0.2);
        num(ui, "Wrap width %", &mut t.wrap, 5.0..=400.0, 0.5);
        param(ui, "Reveal", &mut t.reveal, f, (0.0, 100.0), 100.0, " %");
        row(ui, "Outline", |ui| {
            let r = ui.add(DragValue::new(&mut t.outline).range(0.0..=40.0).speed(0.1).max_decimals(1));
            named(ui.color_edit_button_srgba_unmultiplied(&mut t.outline_color), "Outline color");
            r
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut t.shadow, "Shadow");
            if t.shadow {
                named(ui.color_edit_button_srgba_unmultiplied(&mut t.shadow_color), "Shadow color");
                ui.add(DragValue::new(&mut t.shadow_offset[0]).range(-200.0..=200.0).prefix("x "));
                ui.add(DragValue::new(&mut t.shadow_offset[1]).range(-200.0..=200.0).prefix("y "));
                ui.add(DragValue::new(&mut t.shadow_blur).range(0.0..=200.0).prefix("blur "));
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut t.background, "Box");
            if t.background {
                named(ui.color_edit_button_srgba_unmultiplied(&mut t.background_color), "Box color");
                ui.add(DragValue::new(&mut t.background_pad).range(0.0..=400.0).prefix("pad "));
                ui.add(DragValue::new(&mut t.background_radius).range(0.0..=400.0).prefix("round "));
            }
        });
    }
}
