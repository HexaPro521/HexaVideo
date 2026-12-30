//! Modal windows: export, settings, confirmations and help.

use super::*;
use crate::export::{self, Settings};
use egui::DragValue;

pub enum Then {
    New,
    Open(Option<PathBuf>),
    /// A project file from outside the browser.
    Import(PathBuf),
    Quit,
}

pub enum Dialog {
    Export,
    Settings { w: u32, h: u32, fps: Fps, bg: [u8; 3] },
    Shortcuts,
    /// The markers, with their names.
    Chapters,
    Unsaved(Then),
    /// Browser only: name for the project, and what to do once it is saved.
    SaveAs(String, Option<Then>),
    /// Browser only: projects stored here.
    Projects,
    DeleteProject(PathBuf),
    Recover(PathBuf),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    NoFfmpeg,
    Done(PathBuf),
    Error(String),
}

impl Dialog {
    /// Tells the kinds apart.
    fn number(&self) -> i64 {
        match self {
            Dialog::Export => 0,
            Dialog::Settings { .. } => 1,
            Dialog::Shortcuts => 2,
            Dialog::Unsaved(_) => 3,
            Dialog::SaveAs(..) => 4,
            Dialog::Projects => 5,
            Dialog::DeleteProject(_) => 6,
            Dialog::Recover(_) => 7,
            Dialog::NoFfmpeg => 8,
            Dialog::Done(_) => 9,
            Dialog::Error(_) => 10,
            Dialog::Chapters => 11,
        }
    }

    pub fn settings(p: &Project) -> Self {
        Dialog::Settings { w: p.width, h: p.height, fps: p.fps, bg: p.background }
    }
}

pub struct ExportForm {
    format: Format,
    pub hw: Hw,
    /// Output height; 0 keeps the project size.
    height: u32,
    quality: f32,
    kbps: u32,
    whole: bool,
}

impl Default for ExportForm {
    fn default() -> Self {
        Self { format: Format::H264, hw: Hw::Software, height: 0, quality: 65.0, kbps: 192, whole: false }
    }
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Space", "Play / pause"),
    ("J  K  L", "Play backwards, stop, forwards (repeat for faster)"),
    ("Left / Right", "One frame (Shift: one second)"),
    ("Up / Down", "Previous / next edit"),
    ("Home / End", "Start / end of the timeline"),
    ("S or Ctrl+K", "Split at the playhead"),
    ("Q / W", "Trim start / end to the playhead and close the gap"),
    ("Del / Shift+Del", "Delete / delete and close the gap"),
    ("V  C  Y  P", "Select, razor, slip and path tools"),
    ("Enter / Backspace", "While drawing a path: end it, or take back a point"),
    ("Alt while bending", "Bend one side of a path's point only"),
    ("T", "Add a title"),
    ("M", "Add or remove a marker"),
    ("I / O / X", "Set in point, out point, clear both"),
    ("N", "Snapping on / off"),
    ("Ctrl+L", "Link / unlink picture and sound"),
    ("Ctrl+C / X / V / D", "Copy, cut, paste, duplicate"),
    ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
    ("Ctrl+wheel, + / -", "Zoom the timeline"),
    ("\\", "Zoom to fit"),
    ("Ctrl while trimming", "Ripple trim"),
    ("Alt while clicking", "Ignore links: select picture or sound only"),
    ("F", "Full screen preview"),
    ("Ctrl+I / Ctrl+E", "Import / export"),
];

impl App {
    pub(super) fn dialogs_ui(&mut self, ctx: &egui::Context) {
        self.export_progress(ctx);
        self.dialog_ui(ctx);
        motion::farewell(ctx, "exporting");
        motion::farewell(ctx, "dialog");
    }

    fn dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialog.take() else { return };
        let mut keep = None;
        let quit_on_cancel = matches!(d, Dialog::Unsaved(_));
        let r = motion::modal(ctx, "dialog", d.number(), |ui| {
            ui.set_width(440f32.min(ctx.content_rect().width() - 40.0));
            keep = self.dialog_body(ui, d);
        });
        // Escape or a click outside dismisses, except where a choice is needed.
        let closable = !matches!(keep, Some(Dialog::NoFfmpeg | Dialog::Recover(_)));
        if r.should_close() && (closable || quit_on_cancel) {
            keep = None;
        }
        if self.dialog.is_none() {
            self.dialog = keep;
        }
    }

    /// Draws the dialog and returns it if it should stay open.
    fn dialog_body(&mut self, ui: &mut egui::Ui, d: Dialog) -> Option<Dialog> {
        let mut open = true;
        match d {
            Dialog::Export => {
                ui.heading("Export");
                ui.add_space(6.0);
                open = self.export_form(ui);
                open.then_some(Dialog::Export)
            }
            Dialog::Settings { mut w, mut h, mut fps, mut bg } => {
                ui.heading("Project settings");
                ui.add_space(6.0);
                egui::Grid::new("settings").num_columns(2).spacing([20.0, 8.0]).show(ui, |ui| {
                    ui.label("Preset");
                    let combo = egui::ComboBox::from_id_salt("preset").selected_text("Choose...").width(220.0).show_ui(ui, |ui| {
                        for (n, a, b) in [
                            ("1080p landscape", 1920, 1080),
                            ("4K landscape", 3840, 2160),
                            ("1440p landscape", 2560, 1440),
                            ("720p landscape", 1280, 720),
                            ("Vertical (Shorts, Reels, TikTok)", 1080, 1920),
                            ("Square", 1080, 1080),
                            ("Portrait 4:5", 1080, 1350),
                            ("Cinema 2.39:1", 2560, 1072),
                        ] {
                            if ui.selectable_label((w, h) == (a, b), n).clicked() {
                                (w, h) = (a, b);
                            }
                        }
                    });
                    named(combo.response, "Preset");
                    ui.end_row();
                    ui.label("Frame size");
                    ui.horizontal(|ui| {
                        named(ui.add(DragValue::new(&mut w).range(16..=8192)), "Width");
                        ui.label("x");
                        named(ui.add(DragValue::new(&mut h).range(16..=8192)), "Height");
                    });
                    ui.end_row();
                    ui.label("Frame rate");
                    let combo = egui::ComboBox::from_id_salt("fps").selected_text(format!("{} fps", fps.label())).show_ui(ui, |ui| {
                        for f in COMMON_FPS {
                            ui.selectable_value(&mut fps, *f, format!("{} fps", f.label()));
                        }
                    });
                    named(combo.response, "Frame rate");
                    ui.end_row();
                    ui.label("Background");
                    named(ui.color_edit_button_srgb(&mut bg), "Background color");
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Apply").clicked() {
                        (self.p.width, self.p.height, self.p.background) = (w / 2 * 2, h / 2 * 2, bg);
                        if fps != self.p.fps {
                            let t = self.secs(self.playhead);
                            self.p.set_fps(fps);
                            self.stop();
                            self.playhead = (t * fps.get()).round() as i64;
                        }
                        open = false;
                    }
                    open &= !ui.button("Cancel").clicked();
                });
                open.then_some(Dialog::Settings { w, h, fps, bg })
            }
            Dialog::Shortcuts => {
                ui.heading("Keyboard shortcuts");
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() - 160.0).show(ui, |ui| {
                    egui::Grid::new("keys").num_columns(2).spacing([20.0, 5.0]).show(ui, |ui| {
                        for (k, what) in SHORTCUTS {
                            ui.label(RichText::new(platform::keys(k)).color(theme::ACCENT));
                            ui.label(*what);
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(8.0);
                open &= !ui.button("Close").clicked();
                open.then_some(Dialog::Shortcuts)
            }
            Dialog::Chapters => {
                ui.heading("Markers and chapters");
                ui.label("Video sites make chapters from this list when it is in the description.");
                ui.add_space(6.0);
                let (mut go, mut gone) = (None, None);
                let times: Vec<String> = self.p.markers.iter().map(|m| self.p.timecode(m.frame)).collect();
                egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() - 220.0).show(ui, |ui| {
                    for (i, (m, t)) in self.p.markers.iter_mut().zip(&times).enumerate() {
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new(t).monospace()).on_hover_text("Go there").clicked() {
                                go = Some(m.frame);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Remove").clicked() {
                                    gone = Some(i);
                                }
                                let r = ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(f32::INFINITY));
                                ui.ctx().accesskit_node_builder(r.id, |a| a.set_label(format!("Name of marker {}", i + 1)));
                            });
                        });
                    }
                });
                if times.is_empty() {
                    ui.weak("There are no markers yet. Press M to set one at the playhead.");
                }
                if let Some(f) = go {
                    self.seek(f);
                }
                if let Some(i) = gone {
                    self.p.markers.remove(i);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!times.is_empty(), egui::Button::new("Copy chapters")).clicked() {
                        ui.ctx().copy_text(crate::srt::chapters(&self.p));
                        self.say("The chapters are copied.");
                    }
                    open &= !ui.button("Close").clicked();
                });
                open.then_some(Dialog::Chapters)
            }
            Dialog::Unsaved(then) => {
                ui.heading("Save changes?");
                ui.label("The project has changes that are not saved.");
                ui.add_space(8.0);
                let mut go = false;
                ui.horizontal(|ui| {
                    if hexa_ui::primary(ui, &hexa_ui::VIDEO, "Save").clicked() {
                        go = self.save(false);
                    }
                    go |= ui.button("Don't save").clicked();
                    open &= !ui.button("Cancel").clicked();
                });
                if go {
                    self.perform(then);
                    return None;
                }
                // The browser version asks for a name first.
                if let Some(Dialog::SaveAs(_, next)) = &mut self.dialog {
                    *next = Some(then);
                    return None;
                }
                open.then_some(Dialog::Unsaved(then))
            }
            Dialog::SaveAs(mut name, then) => {
                ui.heading("Save project");
                ui.label("The project is kept in this browser, together with its media.");
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                let r = named(r, "Project name");
                let clean: String = name.trim().chars().filter(|c| !r#"/\\:*?"<>|"#.contains(*c)).collect();
                let path = Path::new("projects").join(format!("{clean}.hexv"));
                let taken = disk::exists(&path) && self.path.as_ref() != Some(&path);
                if taken {
                    ui.colored_label(theme::ERROR, "This replaces the project that already has this name.");
                }
                ui.add_space(8.0);
                let mut go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.horizontal(|ui| {
                    go |= ui.add_enabled(!clean.is_empty(), egui::Button::new(if taken { "Replace" } else { "Save" })).clicked();
                    open &= !ui.button("Cancel").clicked();
                });
                if go && !clean.is_empty() && self.save_to(path) {
                    if let Some(t) = then {
                        self.perform(t);
                    }
                    return None;
                }
                open.then_some(Dialog::SaveAs(name, then))
            }
            Dialog::Projects => {
                ui.heading("Open project");
                ui.add_space(6.0);
                let list = disk::list("projects");
                if list.is_empty() {
                    ui.weak("No projects are saved in this browser yet.");
                }
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for f in list {
                        ui.horizontal(|ui| {
                            let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                            let w = ui.available_width() - 80.0;
                            if ui.add_sized([w, 28.0], egui::Button::new(&name).truncate()).clicked() {
                                open = false;
                                self.open(&f);
                            }
                            if self.path.as_ref() != Some(&f) {
                                if named(ui.button("Delete"), &format!("Delete {name}")).clicked() {
                                    self.dialog = Some(Dialog::DeleteProject(f.clone()));
                                }
                            }
                        });
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Open a file...").clicked() {
                        open = false;
                        self.pick(Pick::Project);
                    }
                    open &= !ui.button("Cancel").clicked();
                });
                open.then_some(Dialog::Projects)
            }
            Dialog::DeleteProject(f) => {
                ui.heading("Delete this project?");
                ui.label(format!("{} will be removed from this browser.", f.file_stem().unwrap_or_default().to_string_lossy()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let yes = ui.button("Delete").clicked();
                    if yes {
                        disk::remove(&f);
                    }
                    open = !yes && !ui.button("Cancel").clicked();
                });
                Some(if open { Dialog::DeleteProject(f) } else { Dialog::Projects })
            }
            Dialog::Recover(f) => {
                ui.heading("Recover your work?");
                ui.label("HexaVideo closed before the project was saved. An automatic backup was found.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Recover").clicked() {
                        match Project::load(&f) {
                            Ok(p) => {
                                self.reset(p, None);
                                // Nothing on disk matches it yet, so treat it as unsaved.
                                self.saved = Arc::new(Project::default());
                                self.view.fit_pending = true;
                                disk::remove(&f);
                            }
                            Err(e) => self.fail(format!("The backup could not be read: {e}")),
                        }
                        open = false;
                    }
                    if ui.button("Discard").clicked() {
                        disk::remove(&f);
                        open = false;
                    }
                });
                open.then_some(Dialog::Recover(f))
            }
            Dialog::NoFfmpeg => {
                ui.heading("FFmpeg is needed");
                ui.label("HexaVideo uses FFmpeg to read and write media, and could not find it. Install it by running this in a terminal, then press Check again:");
                ui.add_space(4.0);
                // The usual FFmpeg does not run on 32-bit Windows. A 32-bit program
                // on 64-bit Windows can tell by this variable, and may use either.
                let old = cfg!(target_pointer_width = "32") && std::env::var_os("PROCESSOR_ARCHITEW6432").is_none();
                let cmd = if cfg!(windows) && old {
                    "winget install Defisym.FFmpeg.GPL.8.1"
                } else if cfg!(windows) {
                    "winget install Gyan.FFmpeg"
                } else if cfg!(target_os = "macos") {
                    "brew install ffmpeg"
                } else {
                    "sudo apt install ffmpeg"
                };
                ui.horizontal(|ui| {
                    ui.code(cmd);
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(cmd.into());
                    }
                });
                ui.add_space(8.0);
                let mut ok = false;
                #[cfg(not(target_arch = "wasm32"))]
                ui.horizontal(|ui| {
                    ok |= ui.button("Check again").clicked() && crate::ffmpeg::locate();
                    if ui.button("Choose folder...").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            ok = crate::ffmpeg::set_dir(&d);
                        }
                    }
                });
                ok |= WEB;
                if ok {
                    self.jobs.startup();
                    return None;
                }
                Some(Dialog::NoFfmpeg)
            }
            Dialog::Done(f) => {
                ui.heading("Export finished");
                ui.label(f.to_string_lossy());
                if WEB {
                    let app = platform::in_app();
                    ui.weak(if app { "It is in your gallery or music, under HexaVideo." } else { "Your browser saves it with your downloads." });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if !WEB && ui.button("Play").clicked() {
                        platform::reveal(&f, false);
                    }
                    if !WEB && ui.button("Show in folder").clicked() {
                        platform::reveal(&f, true);
                    }
                    open &= !ui.button("Close").clicked();
                });
                open.then_some(Dialog::Done(f))
            }
            Dialog::Error(e) => {
                ui.heading("Export failed");
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| ui.label(&e));
                ui.add_space(8.0);
                open &= !ui.button("Close").clicked();
                open.then_some(Dialog::Error(e))
            }
        }
    }

    fn export_form(&mut self, ui: &mut egui::Ui) -> bool {
        let mut open = true;
        let (pw, ph) = (self.p.width, self.p.height);
        let has_range = self.p.in_point.is_some() || self.p.out_point.is_some();
        let formats = export::formats();
        let e = &mut self.export;
        if !formats.contains(&e.format) {
            match formats.first() {
                Some(f) => e.format = *f,
                None => {
                    ui.label("This browser has no video encoder. A current Chrome, Edge, Safari or Firefox has one.");
                    return !ui.button("Close").clicked();
                }
            }
        }
        let combo_w = (ui.available_width() - 110.0).min(260.0);
        let size = |h: u32| if h == 0 { (pw, ph) } else { (((pw as f64 * h as f64 / ph as f64) / 2.0).round() as u32 * 2, h) };
        egui::Grid::new("export").num_columns(2).spacing([20.0, 8.0]).show(ui, |ui| {
            ui.label("Format");
            let combo = egui::ComboBox::from_id_salt("format").width(combo_w).selected_text(e.format.label()).height(400.0).show_ui(ui, |ui| {
                for f in formats {
                    ui.selectable_value(&mut e.format, f, f.label());
                }
            });
            named(combo.response, "Format");
            ui.end_row();
            if !WEB && matches!(e.format, Format::H264 | Format::Hevc | Format::Av1) {
                if e.hw != Hw::Software && !self.hardware.contains(&(e.hw, e.format)) {
                    e.hw = Hw::Software;
                }
                ui.label("Encoder");
                let combo = egui::ComboBox::from_id_salt("hw").width(combo_w).selected_text(e.hw.label()).show_ui(ui, |ui| {
                    for h in [Hw::Software].into_iter().chain(Hw::HARDWARE.iter().copied()) {
                        if h == Hw::Software || self.hardware.contains(&(h, e.format)) {
                            ui.selectable_value(&mut e.hw, h, h.label());
                        }
                    }
                });
                named(combo.response, "Encoder");
                ui.end_row();
            }
            if !e.format.audio_only() {
                ui.label("Size");
                let name = |h: u32| {
                    let (a, b) = size(h);
                    format!("{a} x {b}{}", if h == 0 { " (project)" } else { "" })
                };
                let combo = egui::ComboBox::from_id_salt("size").width(combo_w).selected_text(name(e.height)).show_ui(ui, |ui| {
                    for h in [0, 2160, 1440, 1080, 720, 480, 360] {
                        ui.selectable_value(&mut e.height, h, name(h));
                    }
                });
                named(combo.response, "Size");
                ui.end_row();
            }
            if e.format.has_quality() {
                ui.label("Quality");
                named(ui.add(egui::Slider::new(&mut e.quality, 0.0..=100.0).fixed_decimals(0)), "Quality");
                ui.end_row();
            }
            if e.format.has_audio() && !matches!(e.format, Format::Wav | Format::ProRes | Format::ProRes4444) {
                ui.label("Sound");
                let combo = egui::ComboBox::from_id_salt("kbps").selected_text(format!("{} kbit/s", e.kbps)).show_ui(ui, |ui| {
                    for k in [96, 128, 192, 256, 320] {
                        ui.selectable_value(&mut e.kbps, k, format!("{k} kbit/s"));
                    }
                });
                named(combo.response, "Sound bitrate");
                ui.end_row();
            }
            if has_range {
                ui.label("Range");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut e.whole, false, "In to out");
                    ui.selectable_value(&mut e.whole, true, "Whole timeline");
                });
                ui.end_row();
            }
        });
        let range = if e.whole { (0, self.p.duration()) } else { self.p.range() };
        let (format, hw, quality, audio_kbps, (width, height)) = (e.format, e.hw, e.quality, e.kbps, size(e.height));
        ui.add_space(4.0);
        ui.label(RichText::new(format!("Length {}", self.p.timecode(range.1 - range.0))).color(theme::DIM));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(range.1 > range.0, |ui| hexa_ui::primary(ui, &hexa_ui::VIDEO, "Export...")).inner.clicked() {
                let name = format!("{}.{}", if self.path.is_some() { self.stem() } else { "video".into() }, format.ext());
                let dir = self.path.as_ref().and_then(|p| p.parent());
                if let Some(path) = platform::save_as(&name, format.label(), format.ext(), dir) {
                    self.stop();
                    let s = Settings { path, format, hw, width, height, quality, audio_kbps, range };
                    self.running = Some(export::start(Arc::new(self.p.clone()), s));
                    open = false;
                }
            }
            open &= !ui.button("Cancel").clicked();
        });
        open
    }

    fn export_progress(&mut self, ctx: &egui::Context) {
        use std::sync::atomic::Ordering::Relaxed;
        let Some(r) = &self.running else { return };
        if let Ok(res) = r.result.try_recv() {
            let path = r.settings.path.clone();
            let cancelled = r.progress.cancel.load(Relaxed);
            self.running = None;
            match res {
                Ok(()) => self.dialog = Some(Dialog::Done(path)),
                Err(_) if cancelled => self.say("Export cancelled"),
                Err(e) => self.dialog = Some(Dialog::Error(e.to_string())),
            }
            return;
        }
        motion::modal(ctx, "exporting", 0, |ui| {
            ui.set_width(400f32.min(ctx.content_rect().width() - 40.0));
            ui.heading("Exporting");
            let (d, t) = (r.progress.done.load(Relaxed), r.progress.total.load(Relaxed).max(1));
            let k = d as f32 / t as f32;
            ui.add(egui::ProgressBar::new(k).show_percentage());
            let el = r.started.elapsed().as_secs_f32();
            ui.label(if d == 0 {
                "Preparing sound...".into()
            } else {
                let left = (el / k - el) as u64;
                format!("Frame {d} of {t}, {:.0} fps, {}:{:02} left", d as f32 / el, left / 60, left % 60)
            });
            if ui.button("Cancel").clicked() {
                r.progress.cancel.store(true, Relaxed);
            }
        });
    }
}
