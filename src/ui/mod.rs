//! The editor window.

mod dialogs;
mod inspector;
mod keys;
mod library;
mod motion;
mod paths;
mod theme;
mod timeline;
mod viewer;

use crate::animate::{self, LoopKind, MoveKind};
use crate::audio::{self, Player, Store};
use crate::compose::Output;
use crate::edit::{Copied, Edge, Selection};
use crate::effects::{Effect, EffectKind};
use crate::engine::{Engine, Request};
use crate::export::{Format, Hw, Running};
use crate::jobs::{Jobs, Msg};
use crate::model::*;
use crate::shape::{ShapeKind, ShapeProps};
use crate::platform::{self, Pick, WEB};
use crate::disk;
use eframe::egui::{self, Color32, Key, Modifiers, RichText};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use web_time::Instant;

pub use dialogs::Dialog;
pub use paths::PathPick;
pub use timeline::View;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Select,
    Razor,
    Slip,
    Path,
}

/// Things that can be dragged onto the timeline.
#[derive(Clone, Debug)]
pub enum Payload {
    Media(Id),
    Title,
    Shape(ShapeKind),
    Path(PathPick),
    Solid,
    Adjustment,
    Effect(EffectKind),
    Transition(TransitionKind),
    Animate(animate::Pick),
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    recent: Vec<PathBuf>,
    proxies: bool,
    quality: f32,
    /// Movement of the interface; follows the system until chosen.
    motion: Option<bool>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { recent: vec![], proxies: true, quality: 0.0, motion: None }
    }
}

struct StripTex {
    tex: Option<egui::TextureHandle>,
    count: usize,
    aspect: f32,
    secs_per: f64,
}

pub struct App {
    pub p: Project,
    /// Snapshot shared with the render and audio threads.
    live: Arc<Project>,
    /// Last state on the undo stack.
    committed: Arc<Project>,
    saved: Arc<Project>,
    changed_at: Instant,
    undo: Vec<Arc<Project>>,
    redo: Vec<Arc<Project>>,
    path: Option<PathBuf>,

    pub sel: Selection,
    pub playhead: i64,
    /// Playback speed while playing.
    playing: Option<f64>,
    /// While showing off an animation: where to stop, and where to go then.
    showing: Option<(i64, i64)>,
    looping: bool,
    pub view: View,
    pub tool: Tool,
    snap: bool,
    clipboard: Vec<Copied>,
    attributes: Option<Clip>,

    player: Player,
    engine: Engine,
    jobs: Jobs,
    asked: Option<(Arc<Project>, i64, usize, usize, bool)>,
    picture: Option<egui::TextureHandle>,
    /// The preview when it never left the graphics card, and what draws it.
    #[cfg(not(target_arch = "wasm32"))]
    screen: Option<(egui::TextureId, Arc<crate::compose::gpu::Screen>)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub window: Option<eframe::egui_wgpu::RenderState>,
    boxes: Vec<(Id, [[f32; 2]; 4])>,
    render_ms: f32,
    viewer: viewer::State,
    paths: paths::State,
    keys: keys::State,
    /// Where the keyframe lanes were last drawn.
    pub keys_area: Option<egui::Rect>,
    library: library::State,
    strips: HashMap<PathBuf, StripTex>,
    strips_asked: HashSet<PathBuf>,
    missing: HashSet<PathBuf>,
    missing_checked: Option<Instant>,

    fonts: Vec<String>,
    hardware: Vec<(Hw, Format)>,
    prefs: Prefs,
    pub dialog: Option<Dialog>,
    export: dialogs::ExportForm,
    running: Option<Running>,
    toast: Option<(String, bool, Instant)>,
    fullscreen: bool,
    title: String,
    allow_close: bool,
    /// Media waiting for the replacement that was just chosen.
    relinking: Option<Id>,
    /// Effect whose LUT button was just pressed.
    lut_for: Option<(Id, usize)>,
    /// Input to deliver in the next frame.
    held: Vec<egui::Event>,
    /// Phone layout.
    compact: bool,
    /// Whether the last press came from a finger.
    touch: bool,
    /// Panel opened over the timeline in the phone layout.
    sheet: Option<Sheet>,
    /// Name to offer for a project that has no file yet.
    suggested: String,
    #[cfg(not(target_arch = "wasm32"))]
    session: Option<(std::fs::File, PathBuf)>,
    autosaved: (Instant, Arc<Project>),
}

#[derive(Clone, Copy, PartialEq)]
enum Sheet {
    Library(library::Tab),
    Inspector,
}

/// Give a control without visible text a name for screen readers.
fn named(r: egui::Response, name: &str) -> egui::Response {
    r.ctx.accesskit_node_builder(r.id, |n| n.set_label(name));
    r
}

/// Install the fonts and colours.
pub fn setup(ctx: &egui::Context) {
    theme::fonts(ctx);
    theme::apply(ctx);
}

impl App {
    pub fn new(ctx: &egui::Context, open: Option<PathBuf>) -> Self {
        setup(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        let found = crate::ffmpeg::locate();
        #[cfg(target_arch = "wasm32")]
        let found = true;
        let jobs = Jobs::new(ctx.clone());
        if found {
            jobs.startup();
        }
        let p = Arc::new(Project::default());
        let prefs = disk::read(&disk::app_file("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let prefs: Prefs = prefs;
        motion::set(ctx, prefs.motion.unwrap_or_else(|| !motion::unwanted()));
        let mut s = Self {
            p: (*p).clone(),
            live: p.clone(),
            committed: p.clone(),
            saved: p.clone(),
            changed_at: Instant::now(),
            undo: vec![],
            redo: vec![],
            path: None,
            sel: Selection::new(),
            playhead: 0,
            playing: None,
            showing: None,
            looping: false,
            view: View::default(),
            tool: Tool::Select,
            snap: true,
            clipboard: vec![],
            attributes: None,
            player: Player::new(),
            engine: Engine::new(ctx.clone(), jobs.scrub.clone()),
            jobs,
            asked: None,
            picture: None,
            #[cfg(not(target_arch = "wasm32"))]
            screen: None,
            #[cfg(not(target_arch = "wasm32"))]
            window: None,
            boxes: vec![],
            render_ms: 0.0,
            viewer: Default::default(),
            paths: Default::default(),
            keys: Default::default(),
            keys_area: None,
            library: Default::default(),
            strips: HashMap::new(),
            strips_asked: HashSet::new(),
            missing: HashSet::new(),
            missing_checked: None,
            fonts: vec![TextProps::default().font],
            hardware: vec![],
            prefs,
            dialog: (!found).then_some(Dialog::NoFfmpeg),
            export: Default::default(),
            running: None,
            toast: None,
            fullscreen: false,
            title: String::new(),
            allow_close: false,
            relinking: None,
            held: vec![],
            lut_for: None,
            compact: false,
            touch: false,
            sheet: None,
            suggested: "Untitled".into(),
            #[cfg(not(target_arch = "wasm32"))]
            session: None,
            autosaved: (Instant::now(), p),
        };
        if let Some(f) = open {
            s.open(&f);
        }
        s
    }

    /// Start autosaving, and offer work left behind by a session that crashed.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn enable_autosave(&mut self) {
        let dir = crate::ffmpeg::app_dir("autosave");
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let lock = e.path();
            if lock.extension().is_none_or(|x| x != "lock") {
                continue;
            }
            // A running instance keeps its lock file locked.
            let Ok(f) = std::fs::OpenOptions::new().write(true).open(&lock) else { continue };
            if f.try_lock().is_err() {
                continue;
            }
            drop(f);
            let _ = std::fs::remove_file(&lock);
            let file = lock.with_extension("hexv");
            if file.exists() && self.dialog.is_none() {
                self.dialog = Some(Dialog::Recover(file));
            }
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let lock = dir.join(format!("{stamp}-{}.lock", std::process::id()));
        if let Ok(f) = std::fs::File::create(&lock) {
            if f.try_lock().is_ok() {
                self.session = Some((f, lock.with_extension("hexv")));
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn end_session(&mut self) {
        if let Some((f, auto)) = self.session.take() {
            // Quit without the chance to ask (Cmd+Q, logging out): keep the
            // work, and the next start offers it.
            if self.dirty() && !self.allow_close && self.p.save(&auto).is_ok() {
                return;
            }
            drop(f);
            let _ = std::fs::remove_file(auto.with_extension("lock"));
            let _ = std::fs::remove_file(auto);
        }
    }

    /// Pick up where the last visit ended, with or without unsaved changes.
    #[cfg(target_arch = "wasm32")]
    pub fn enable_autosave(&mut self) {
        let last = disk::read_text(&disk::app_file("last")).ok().filter(|l| !l.is_empty()).map(PathBuf::from);
        match (Project::load(&disk::app_file("autosave.hexv")), last) {
            (Ok(p), last) => {
                self.reset(p, last);
                self.saved = Arc::new(Project::default());
                self.view.fit_pending = true;
                self.autosaved.1 = self.live.clone();
            }
            (_, Some(f)) if disk::exists(&f) => self.open(&f),
            _ => {}
        }
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), false, Instant::now()));
    }
    pub fn fail(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), true, Instant::now()));
    }

    // ---------------------------------------------------------- documents

    fn reset(&mut self, p: Project, path: Option<PathBuf>) {
        self.stop();
        self.p = p;
        self.live = Arc::new(self.p.clone());
        self.committed = self.live.clone();
        self.saved = self.live.clone();
        self.player.set_project(self.live.clone());
        self.undo.clear();
        self.redo.clear();
        self.sel.clear();
        self.playhead = 0;
        self.path = path;
        self.suggested = "Untitled".into();
        self.sheet = None;
        self.view = View::default();
        (self.paths, self.keys) = (Default::default(), Default::default());
        self.missing_checked = None;
        self.asked = None;
        self.export = Default::default();
        Store::global().retry_failed();
    }

    pub fn open(&mut self, f: &Path) {
        match Project::load(f) {
            Ok(p) => {
                self.reset(p, Some(f.to_path_buf()));
                self.remember(f);
                self.view.fit_pending = true;
            }
            Err(e) => self.fail(format!("Could not open {}: {e}", f.display())),
        }
    }

    fn remember(&mut self, f: &Path) {
        self.prefs.recent.retain(|r| r != f);
        self.prefs.recent.insert(0, f.to_path_buf());
        self.prefs.recent.truncate(10);
        self.save_prefs();
    }

    fn save_prefs(&self) {
        if let Ok(j) = serde_json::to_vec_pretty(&self.prefs) {
            let _ = disk::write(&disk::app_file("settings.json"), &j);
        }
    }

    pub fn dirty(&self) -> bool {
        self.p != *self.saved
    }

    /// Name of the project without its extension.
    fn stem(&self) -> String {
        let named = self.path.as_ref().and_then(|p| p.file_stem());
        named.map_or(self.suggested.clone(), |s| s.to_string_lossy().into_owned())
    }

    fn save(&mut self, ask: bool) -> bool {
        match &self.path {
            Some(p) if !ask => self.save_to(p.clone()),
            _ if WEB => {
                self.dialog = Some(Dialog::SaveAs(self.stem(), None));
                false
            }
            _ => match platform::save_as(&format!("{}.{}", self.stem(), platform::PROJECT_EXT), "HexaVideo project", platform::PROJECT_EXT, None) {
                Some(p) => self.save_to(p),
                None => false,
            },
        }
    }

    fn save_to(&mut self, path: PathBuf) -> bool {
        match self.p.save(&path) {
            Ok(()) => {
                self.saved = Arc::new(self.p.clone());
                self.remember(&path);
                self.say(format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()));
                self.path = Some(path);
                true
            }
            Err(e) => {
                self.fail(format!("Could not save: {e}"));
                false
            }
        }
    }

    /// Run a destructive document action, asking first when there are changes.
    fn guarded(&mut self, then: dialogs::Then) {
        if self.dirty() {
            self.dialog = Some(Dialog::Unsaved(then));
        } else {
            self.perform(then);
        }
    }

    fn perform(&mut self, then: dialogs::Then) {
        match then {
            dialogs::Then::New => self.reset(Project::default(), None),
            dialogs::Then::Open(Some(f)) => self.open(&f),
            dialogs::Then::Open(None) if WEB => self.dialog = Some(Dialog::Projects),
            dialogs::Then::Open(None) => self.pick(Pick::Project),
            dialogs::Then::Import(f) => match Project::load(&f) {
                Ok(p) => {
                    self.reset(p, None);
                    self.suggested = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    // It is not stored here until it is saved.
                    self.saved = Arc::new(Project::default());
                    self.view.fit_pending = true;
                }
                Err(e) => self.fail(format!("Could not open that project: {e}")),
            },
            dialogs::Then::Quit => self.allow_close = true,
        }
    }

    pub fn import_dialog(&mut self) {
        self.pick(Pick::Media);
    }

    fn pick(&mut self, what: Pick) {
        if let Some(files) = platform::pick(what) {
            self.picked(what, files);
        }
    }

    fn picked(&mut self, what: Pick, files: Vec<PathBuf>) {
        if what == Pick::Media {
            return self.import(files);
        }
        let Some(f) = files.into_iter().next() else { return };
        match what {
            Pick::Media => {}
            Pick::Project if WEB => self.guarded(dialogs::Then::Import(f)),
            Pick::Project => self.open(&f),
            Pick::Srt => self.import_srt(&f),
            Pick::Lut(clip, i) => {
                crate::effects::forget_lut(&f);
                if crate::effects::lut(&f).is_none() {
                    self.fail("That is not a 3D .cube LUT.");
                } else if let Some(e) = self.p.clip_mut(clip).and_then(|c| c.effects.get_mut(i)) {
                    e.file = Some(f);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Pick::Relink(id) => match crate::ffmpeg::probe(&f) {
                Ok(n) => self.relink(id, n),
                Err(e) => self.fail(e.to_string()),
            },
            // The page reports a relinked file like an import.
            #[cfg(target_arch = "wasm32")]
            Pick::Relink(_) => {}
        }
    }

    fn relink(&mut self, id: Id, n: Media) {
        let Some(m) = self.p.media.iter_mut().find(|m| m.id == id) else { return };
        if m.kind != n.kind {
            return self.fail("That is a different kind of file.");
        }
        *m = Media { id, ..n };
        self.missing_checked = None;
        self.strips_asked.remove(&m.path);
        Store::global().retry_failed();
    }

    pub fn import(&mut self, files: Vec<PathBuf>) {
        for f in files {
            let ext = f.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            match ext.as_str() {
                platform::PROJECT_EXT | "hexv" => return self.guarded(dialogs::Then::Open(Some(f))),
                "srt" => self.import_srt(&f),
                _ if self.p.media.iter().any(|m| m.path == f) => self.say("That file is already in the project."),
                _ => self.jobs.import(f),
            }
        }
    }

    fn import_srt(&mut self, f: &Path) {
        match disk::read(f) {
            Ok(b) => {
                let cues = crate::srt::parse(&String::from_utf8_lossy(&b));
                if cues.is_empty() {
                    return self.fail("No subtitles found in that file.");
                }
                crate::srt::import(&mut self.p, &cues);
                self.say(format!("Added {} subtitles", cues.len()));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    // ----------------------------------------------------------- playback

    fn secs(&self, f: i64) -> f64 {
        f as f64 / self.p.fps.get()
    }

    pub fn play(&mut self, rate: f64) {
        let end = self.p.duration();
        if end == 0 {
            return;
        }
        if rate > 0.0 && self.playhead >= end - 1 {
            self.playhead = 0;
        }
        self.showing = None;
        self.player.play(self.secs(self.playhead) + 1e-6, rate);
        self.playing = Some(rate);
    }

    pub fn stop(&mut self) {
        self.player.stop();
        self.playing = None;
        self.showing = None;
    }

    pub fn seek(&mut self, f: i64) {
        self.playhead = f.max(0);
        self.showing = None;
        if let Some(r) = self.playing {
            self.player.play(self.secs(self.playhead), r);
        }
    }

    fn advance(&mut self) {
        let Some(rate) = self.playing else { return };
        let f = (self.player.position() * self.p.fps.get()).floor() as i64;
        if let Some((end, back)) = self.showing.filter(|s| f >= s.0) {
            self.stop();
            self.playhead = back.min(end);
            return;
        }
        let (a, b) = if self.looping { self.p.range() } else { (0, self.p.duration()) };
        if rate > 0.0 && f >= b {
            if self.looping && b > a {
                self.playhead = a;
                self.play(rate);
            } else {
                self.stop();
                self.playhead = (b - 1).max(0);
            }
        } else if f < 0 {
            self.stop();
            self.playhead = 0;
        } else {
            self.playhead = f;
        }
    }

    // ------------------------------------------------------------ editing

    fn after_history(&mut self) {
        self.live = Arc::new(self.p.clone());
        self.committed = self.live.clone();
        self.player.set_project(self.live.clone());
        let p = &self.p;
        self.sel.retain(|i| p.clip(*i).is_some());
    }

    pub fn undo(&mut self) {
        if self.p != *self.committed {
            self.commit();
        }
        if let Some(s) = self.undo.pop() {
            self.redo.push(self.committed.clone());
            self.p = (*s).clone();
            self.after_history();
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(self.committed.clone());
            self.p = (*s).clone();
            self.after_history();
        }
    }

    fn commit(&mut self) {
        self.undo.push(self.committed.clone());
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.committed = Arc::new(self.p.clone());
    }

    /// Publish edits to the other threads, and record them for undo once the
    /// gesture that made them is over.
    fn track_changes(&mut self, ctx: &egui::Context) {
        if self.p != *self.live {
            self.live = Arc::new(self.p.clone());
            self.player.set_project(self.live.clone());
            self.changed_at = Instant::now();
        }
        if !Arc::ptr_eq(&self.live, &self.committed) {
            if *self.live == *self.committed {
                self.live = self.committed.clone();
                return;
            }
            let busy = ctx.input(|i| i.pointer.any_down())
                || (ctx.egui_wants_keyboard_input() && self.changed_at.elapsed().as_millis() < 700);
            if busy {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            } else {
                self.commit();
                self.live = self.committed.clone();
            }
        }
    }

    fn linked(&self) -> Selection {
        self.p.with_links(&self.sel)
    }

    /// First selected clip, preferring ones with a picture.
    fn primary(&self) -> Option<Id> {
        let mut it = self.sel.iter().filter_map(|i| self.p.clip(*i));
        it.clone().find(|c| !c.kind.is_audio()).or_else(|| it.next()).map(|c| c.id)
    }

    pub fn split_at_playhead(&mut self) {
        let hit = |s: &Self, id: &Id| s.p.clip(*id).is_some_and(|c| c.start < s.playhead && c.end() > s.playhead);
        let sel = self.linked();
        if sel.iter().any(|i| hit(self, i)) {
            self.sel = self.p.split(&sel, self.playhead);
        } else {
            self.p.split_all(self.playhead);
        }
    }

    /// Delete what was chosen last: keyframes, a point of a path, or clips.
    fn remove(&mut self, ripple: bool) {
        if !self.delete_node() && !self.delete_keys() {
            self.delete(ripple);
        }
    }

    fn delete(&mut self, ripple: bool) {
        let s = self.linked();
        if ripple { self.p.ripple_delete(&s) } else { self.p.delete(&s) }
        self.sel.clear();
    }

    /// Trim the clips under the playhead back to it, closing the hole.
    fn trim_to_playhead(&mut self, edge: Edge) {
        let ph = self.playhead;
        let under: Selection = self
            .p
            .tracks
            .iter()
            .filter(|t| !t.locked)
            .filter_map(|t| t.clip_at(ph))
            .filter(|c| c.start < ph)
            .map(|c| c.id)
            .collect();
        let sel = self.linked();
        let ids: Selection = if under.is_disjoint(&sel) { under } else { under.intersection(&sel).copied().collect() };
        let Some(c) = ids.iter().filter_map(|i| self.p.clip(*i)).next().cloned() else { return };
        match edge {
            Edge::Start => {
                self.p.trim(&ids, edge, ph - c.start, true);
                self.seek(c.start);
            }
            Edge::End => self.p.trim(&ids, edge, ph - c.end(), true),
        }
    }

    fn copy(&mut self, ctx: &egui::Context, cut: bool) {
        let s = self.linked();
        if s.is_empty() {
            return;
        }
        self.clipboard = self.p.copy(&s);
        // Windows only sends us a paste event when the clipboard holds text.
        ctx.copy_text("HexaVideo clips".into());
        if cut {
            self.delete(false);
        }
    }

    fn paste(&mut self) {
        let items = self.clipboard.clone();
        if items.is_empty() {
            return;
        }
        self.sel = self.p.paste(&items, self.playhead);
        if let Some(e) = self.sel.iter().filter_map(|i| self.p.clip(*i)).map(Clip::end).max() {
            self.seek(e);
        }
    }

    fn duplicate(&mut self) {
        let s = self.linked();
        if let Some(e) = s.iter().filter_map(|i| self.p.clip(*i)).map(Clip::end).max() {
            let items = self.p.copy(&s);
            self.sel = self.p.paste(&items, e);
        }
    }

    fn paste_attributes(&mut self) {
        let Some(a) = self.attributes.clone() else { return };
        for id in self.linked() {
            let Some(c) = self.p.clip_mut(id) else { continue };
            if c.kind.is_audio() != a.kind.is_audio() {
                continue;
            }
            let mut n = a.clone();
            (n.id, n.link, n.start, n.dur, n.src_in, n.speed) = (c.id, c.link, c.start, c.dur, c.src_in, c.speed);
            (n.reverse, n.keep_pitch, n.enabled) = (c.reverse, c.keep_pitch, c.enabled);
            n.name = std::mem::take(&mut c.name);
            n.kind = c.kind.clone();
            (n.trans_in, n.trans_out) = (c.trans_in, c.trans_out);
            n.clamp_edges();
            *c = n;
        }
    }

    pub fn add_title(&mut self, at: i64) {
        let k = self.p.height as f32 / 1080.0;
        let t = TextProps { size: 96.0 * k, ..Default::default() };
        let d = (4.0 * self.p.fps.get()) as i64;
        self.sel = [self.p.place_generated("Title", ClipKind::Text(Box::new(t)), at, d)].into();
    }

    fn add_shape(&mut self, at: i64, kind: ShapeKind) {
        let d = (5.0 * self.p.fps.get()) as i64;
        let s = ClipKind::Shape(Box::new(ShapeProps::new(kind, self.p.height)));
        self.sel = [self.p.place_generated(kind.label(), s, at, d)].into();
    }

    /// The list of shapes, for menus.
    fn shape_menu(&mut self, ui: &mut egui::Ui) {
        for k in ShapeKind::ALL {
            if ui.button(k.label()).clicked() {
                self.add_shape(self.playhead, k);
                ui.close();
            }
        }
    }

    fn add_solid(&mut self, at: i64) {
        let d = (5.0 * self.p.fps.get()) as i64;
        let k = ClipKind::Solid { top: [36, 60, 110, 255], bottom: [12, 18, 36, 255] };
        self.sel = [self.p.place_generated("Color", k, at, d)].into();
    }

    fn add_adjustment(&mut self, at: i64) {
        let d = (5.0 * self.p.fps.get()) as i64;
        self.sel = [self.p.place_generated("Adjustment", ClipKind::Adjustment, at, d)].into();
    }

    fn add_effect(&mut self, ids: &Selection, k: EffectKind) {
        let mut n = 0;
        for id in ids {
            if let Some(c) = self.p.clip_mut(*id).filter(|c| !c.kind.is_audio()) {
                c.effects.push(Effect::new(k));
                n += 1;
            }
        }
        if n == 0 {
            self.say("Select a clip with a picture first, or drag the effect onto one.");
        }
    }

    fn add_animation(&mut self, ids: &Selection, a: animate::Pick) {
        let fps = self.p.fps.get();
        let mut first = None;
        for id in ids {
            let moves = |c: &&mut Clip| !c.kind.is_audio() && !matches!(c.kind, ClipKind::Adjustment);
            if let Some(c) = self.p.clip_mut(*id).filter(moves) {
                a.put(c, fps);
                first = first.or(Some(*id));
            }
        }
        match first {
            Some(id) => self.show_animation(id, a),
            None => self.say("Select a video, picture or title first, or drag the animation onto one."),
        }
    }

    /// Play the part of the clip where an animation happens, then stop where
    /// the clip can be seen.
    fn show_animation(&mut self, id: Id, a: animate::Pick) {
        let Some(c) = self.p.clip(id) else { return };
        let (start, end, was) = (c.start, c.end(), self.playhead);
        let rest = (self.p.fps.get() * 0.3) as i64;
        let (settled, leaving) = (start + c.anim_in.map_or(0, |a| a.dur), end - c.anim_out.map_or(0, |a| a.dur));
        let back = if was >= settled && was < leaving { was } else { settled.min(leaving - 1).max(start) };
        let (from, to) = match a {
            animate::Pick::In(_) => (start, settled + rest),
            animate::Pick::Out(_) => (leaving - rest, end),
            animate::Pick::Loop(k) => {
                let n = c.anim_loop.map_or(0, |a| a.dur * if k.once() { 1 } else { 2 });
                (settled, settled + n.min((self.p.fps.get() * 4.0) as i64))
            }
        };
        self.playhead = from.max(start);
        self.play(1.0);
        self.showing = Some((to.min(end) - 1, back));
    }

    /// Put a transition on the edge of a clip closest to `at`.
    fn add_transition(&mut self, id: Id, at: i64, kind: TransitionKind) {
        let Some((t, i)) = self.p.locate(id) else { return };
        let dur = (self.p.fps.get() * 0.8).round() as i64;
        let clips = &mut self.p.tracks[t].clips;
        let tr = Some(Transition { kind, dur });
        let (start, end) = (clips[i].start, clips[i].end());
        if at - start <= end - at {
            clips[i].trans_in = tr;
            clips[i].clamp_edges();
        } else if clips.get(i + 1).is_some_and(|n| n.start == end) {
            clips[i + 1].trans_in = tr;
            clips[i + 1].clamp_edges();
        } else {
            clips[i].trans_out = tr;
            clips[i].clamp_edges();
        }
    }

    fn freeze(&mut self) {
        let ph = self.playhead;
        let hit = |c: &&Clip| matches!(c.kind, ClipKind::Video { .. }) && c.start <= ph && c.end() > ph;
        let id = self
            .sel
            .iter()
            .filter_map(|i| self.p.clip(*i))
            .find(hit)
            .or_else(|| self.p.tracks.iter().rev().filter_map(|t| t.clip_at(ph)).find(hit))
            .map(|c| c.id);
        match id.and_then(|id| self.p.freeze(id, ph, 2.0)) {
            Some(n) => self.sel = [n].into(),
            None => self.say("Move the playhead over a video clip first."),
        }
    }

    fn save_frame(&mut self) {
        let Some(f) = platform::save_as(&format!("{}.png", self.stem()), "PNG image", "png", None) else { return };
        match crate::export::still(&self.p, self.playhead, &f) {
            Ok(()) if WEB => {}
            Ok(()) => self.say(format!("Saved {}", f.display())),
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Jump to the previous or next edit point.
    fn jump(&mut self, dir: i64) {
        let pts = self.p.snap_points(&Selection::new(), self.playhead);
        let ph = self.playhead;
        let to = if dir > 0 { pts.into_iter().find(|f| *f > ph) } else { pts.into_iter().rev().find(|f| *f < ph) };
        if let Some(f) = to {
            self.seek(f);
        }
    }

    // ------------------------------------------------------------- frame

    fn messages(&mut self, ctx: &egui::Context) {
        /// Encoders whose quality is good enough to be the default.
        const FAST: Hw = if cfg!(target_os = "macos") { Hw::VideoToolbox } else { Hw::Nvenc };
        while let Ok(m) = self.jobs.msgs.try_recv() {
            match m {
                Msg::Imported(_, Ok(mut m)) => {
                    if let Some(id) = self.relinking.take() {
                        self.relink(id, m);
                        continue;
                    }
                    // A file the project is looking for goes back into its place.
                    let lost = |x: &&Media| x.name == m.name && x.kind == m.kind && !disk::exists(&x.path);
                    if let Some(id) = self.p.media.iter().find(lost).map(|x| x.id) {
                        self.relink(id, m);
                        continue;
                    }
                    if self.p.media.iter().any(|x| x.path == m.path) {
                        self.say("That file is already in the project.");
                        continue;
                    }
                    // The first video decides the format of a fresh project.
                    let fresh = !self.p.media.iter().any(|m| m.kind == MediaKind::Video) && self.p.duration() == 0;
                    if fresh && m.kind == MediaKind::Video {
                        (self.p.width, self.p.height) = (m.width / 2 * 2, m.height / 2 * 2);
                        self.p.set_fps(m.fps);
                        self.say(format!("Project set to {}x{} at {} fps", self.p.width, self.p.height, m.fps.label()));
                    }
                    m.id = self.p.new_id();
                    if m.has_audio {
                        Store::global().get(&m.path, 1.0);
                    }
                    self.p.media.push(m);
                }
                Msg::Imported(f, Err(e)) => {
                    self.fail(format!("Could not import {}: {e}", f.file_name().unwrap_or_default().to_string_lossy()))
                }
                Msg::Strip(path, s) => {
                    let tex = (s.count > 0).then(|| {
                        let img = egui::ColorImage::from_rgba_unmultiplied([s.thumb_w * s.count, s.h], &s.px);
                        ctx.load_texture("strip", img, egui::TextureOptions::LINEAR)
                    });
                    let aspect = s.thumb_w as f32 / s.h.max(1) as f32;
                    self.strips.insert(path, StripTex { tex, count: s.count, aspect, secs_per: s.secs_per });
                }
                Msg::Proxy(id, Ok(f)) => {
                    if let Some(m) = self.p.media.iter_mut().find(|m| m.id == id) {
                        m.proxy = Some(f);
                    }
                }
                Msg::Proxy(_, Err(e)) => self.fail(format!("Proxy failed: {e}")),
                Msg::Hardware(h) => {
                    if self.export.hw == Hw::Software && h.contains(&(FAST, Format::H264)) {
                        self.export.hw = FAST;
                    }
                    self.hardware = h;
                }
                Msg::Fonts(f) => self.fonts = f,
                Msg::Picked(Pick::Relink(id), _) => self.relinking = Some(id),
                Msg::Picked(what, files) => self.picked(what, files),
                Msg::Failed(e) => self.fail(e),
            }
        }
        for m in &self.p.media {
            if m.kind != MediaKind::Audio && self.strips_asked.insert(m.path.clone()) && disk::exists(&m.path) {
                self.jobs.strip(m);
            }
        }
        // Keep an eye on files that disappear or come back.
        if self.missing_checked.is_none_or(|t| t.elapsed().as_secs() >= 3) {
            self.missing = self.p.media.iter().filter(|m| !disk::exists(&m.path)).map(|m| m.path.clone()).collect();
            self.missing_checked = Some(Instant::now());
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.running.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let ctrl = Modifiers::COMMAND;
        let shift = Modifiers::SHIFT;
        let none = Modifiers::NONE;
        // More specific combinations come first: egui matches loosely on shift.
        let key = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if self.tool == Tool::Path && (key(none, Key::Enter) || key(none, Key::Escape)) {
            self.finish_pen();
        }
        if key(ctrl | shift, Key::S) {
            self.save(true);
        }
        if key(ctrl, Key::S) {
            self.save(false);
        }
        if key(ctrl, Key::O) {
            self.guarded(dialogs::Then::Open(None));
        }
        if key(ctrl, Key::N) {
            self.guarded(dialogs::Then::New);
        }
        if key(ctrl, Key::I) {
            self.import_dialog();
        }
        if key(ctrl, Key::E) {
            self.dialog = Some(Dialog::Export);
        }
        if key(ctrl | shift, Key::Z) || key(ctrl, Key::Y) {
            self.redo();
        }
        if key(ctrl, Key::Z) {
            self.undo();
        }
        if key(ctrl, Key::A) {
            self.sel = self.p.tracks.iter().filter(|t| !t.locked).flat_map(|t| &t.clips).map(|c| c.id).collect();
        }
        if key(ctrl, Key::D) {
            self.duplicate();
        }
        if key(ctrl, Key::K) || key(none, Key::S) {
            self.split_at_playhead();
        }
        if key(ctrl, Key::L) {
            let s = self.linked();
            let any = s.iter().any(|i| self.p.clip(*i).is_some_and(|c| c.link != 0));
            if any { self.p.unlink(&s) } else { self.p.link(&s) }
        }
        let events = ctx.input(|i| i.events.clone());
        for e in events {
            match e {
                egui::Event::Copy => self.copy(ctx, false),
                egui::Event::Cut => self.copy(ctx, true),
                egui::Event::Paste(_) => self.paste(),
                _ => {}
            }
        }
        if key(shift, Key::Delete) || key(shift, Key::Backspace) {
            self.remove(true);
        }
        if key(none, Key::Delete) || key(none, Key::Backspace) {
            self.remove(false);
        }
        if key(none, Key::Space) {
            if self.playing.is_some() { self.stop() } else { self.play(1.0) }
        }
        if key(none, Key::K) {
            self.stop();
        }
        if key(none, Key::L) {
            let r = self.playing.filter(|r| *r > 0.0).map_or(1.0, |r| (r * 2.0).min(8.0));
            self.play(r);
        }
        if key(none, Key::J) {
            let r = self.playing.filter(|r| *r < 0.0).map_or(-1.0, |r| (r * 2.0).max(-8.0));
            self.play(r);
        }
        let sec = self.p.fps.get().round() as i64;
        for (k, d) in [(Key::ArrowLeft, -1), (Key::ArrowRight, 1)] {
            if key(shift, k) {
                self.seek(self.playhead + d * sec);
            }
            if key(none, k) {
                self.stop();
                self.seek(self.playhead + d);
            }
        }
        if key(none, Key::ArrowUp) {
            self.jump(-1);
        }
        if key(none, Key::ArrowDown) {
            self.jump(1);
        }
        if key(none, Key::Home) {
            self.seek(0);
        }
        if key(none, Key::End) {
            self.seek(self.p.duration());
        }
        if key(none, Key::I) {
            self.p.in_point = Some(self.playhead);
            self.p.out_point = self.p.out_point.filter(|o| *o > self.playhead);
        }
        if key(none, Key::O) {
            self.p.out_point = Some(self.playhead + 1);
            self.p.in_point = self.p.in_point.filter(|i| *i <= self.playhead);
        }
        if key(none, Key::X) {
            (self.p.in_point, self.p.out_point) = (None, None);
        }
        if key(none, Key::M) {
            self.toggle_marker();
        }
        if key(none, Key::Q) {
            self.trim_to_playhead(Edge::Start);
        }
        if key(none, Key::W) {
            self.trim_to_playhead(Edge::End);
        }
        if key(none, Key::V) {
            self.tool = Tool::Select;
        }
        if key(none, Key::C) {
            self.tool = Tool::Razor;
        }
        if key(none, Key::Y) {
            self.tool = Tool::Slip;
        }
        if key(none, Key::P) {
            self.add_path(self.playhead, PathPick::Pen);
        }
        if key(none, Key::N) {
            self.snap = !self.snap;
        }
        if key(none, Key::T) {
            self.add_title(self.playhead);
        }
        if key(none, Key::F) {
            self.set_fullscreen(ctx, !self.fullscreen);
        }
        if key(none, Key::Escape) {
            if self.fullscreen {
                self.set_fullscreen(ctx, false);
            }
            self.sel.clear();
        }
        if key(none, Key::Plus) || key(none, Key::Equals) {
            self.view.glide_by(1.4, self.playhead);
        }
        if key(none, Key::Minus) {
            self.view.glide_by(1.0 / 1.4, self.playhead);
        }
        if key(none, Key::Backslash) {
            self.view.fit_pending = true;
        }
        if key(none, Key::F1) {
            self.dialog = Some(Dialog::Shortcuts);
        }
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, on: bool) {
        self.fullscreen = on;
        #[cfg(not(target_arch = "wasm32"))]
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            crate::web::fullscreen(on);
        }
    }

    fn toggle_marker(&mut self) {
        let f = self.playhead;
        match self.p.markers.iter().position(|m| m.frame == f) {
            Some(i) => drop(self.p.markers.remove(i)),
            None => {
                let name = format!("Marker {}", self.p.markers.len() + 1);
                self.p.markers.push(Marker { frame: f, name, color: [90, 200, 250] });
                self.p.markers.sort_by_key(|m| m.frame);
            }
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        let item = |ui: &mut egui::Ui, name: &str, keys: &str| {
            let r = ui.add(egui::Button::new(name).shortcut_text(RichText::new(platform::keys(keys)).color(theme::DIM)));
            if r.clicked() {
                ui.close();
            }
            r.clicked()
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if item(ui, "New project", "Ctrl+N") {
                    self.guarded(dialogs::Then::New);
                }
                if item(ui, "Open project...", "Ctrl+O") {
                    self.guarded(dialogs::Then::Open(None));
                }
                if WEB && item(ui, "Open project file...", "") {
                    self.pick(Pick::Project);
                }
                if !WEB {
                    ui.menu_button("Open recent", |ui| {
                        if self.prefs.recent.is_empty() {
                            ui.weak("Nothing yet");
                        }
                        for r in self.prefs.recent.clone() {
                            if item(ui, &r.to_string_lossy(), "") {
                                self.guarded(dialogs::Then::Open(Some(r)));
                            }
                        }
                    });
                }
                if item(ui, "Save", "Ctrl+S") {
                    self.save(false);
                }
                if item(ui, "Save as...", "Ctrl+Shift+S") {
                    self.save(true);
                }
                if WEB && item(ui, "Download project file", "") {
                    match serde_json::to_vec_pretty(&self.p) {
                        Ok(j) => drop(platform::save(Path::new(&format!("{}.{}", self.stem(), platform::PROJECT_EXT)), &j)),
                        Err(e) => self.fail(e.to_string()),
                    }
                }
                ui.separator();
                if item(ui, "Import media...", "Ctrl+I") {
                    self.import_dialog();
                }
                if item(ui, "Import subtitles (SRT)...", "") {
                    self.pick(Pick::Srt);
                }
                if item(ui, "Export titles as SRT...", "") {
                    self.export_srt();
                }
                ui.separator();
                if item(ui, "Export video...", "Ctrl+E") {
                    self.dialog = Some(Dialog::Export);
                }
                if item(ui, "Save current frame...", "") {
                    self.save_frame();
                }
                ui.separator();
                if item(ui, "Project settings...", "") {
                    self.dialog = Some(Dialog::settings(&self.p));
                }
                if !WEB && item(ui, "Exit", "") {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.add_enabled_ui(!self.undo.is_empty(), |ui| {
                    if item(ui, "Undo", "Ctrl+Z") {
                        self.undo();
                    }
                });
                ui.add_enabled_ui(!self.redo.is_empty(), |ui| {
                    if item(ui, "Redo", "Ctrl+Y") {
                        self.redo();
                    }
                });
                ui.separator();
                self.clip_menu(ui);
            });
            ui.menu_button("Timeline", |ui| {
                if item(ui, "Add title", "T") {
                    self.add_title(self.playhead);
                }
                if item(ui, "Add color / gradient", "") {
                    self.add_solid(self.playhead);
                }
                ui.menu_button("Add shape", |ui| self.shape_menu(ui));
                ui.menu_button("Add path", |ui| self.path_menu(ui));
                if item(ui, "Add adjustment layer", "") {
                    self.add_adjustment(self.playhead);
                }
                ui.separator();
                if item(ui, "Add video track", "") {
                    self.p.add_track(TrackKind::Video);
                }
                if item(ui, "Add audio track", "") {
                    self.p.add_track(TrackKind::Audio);
                }
                ui.separator();
                if item(ui, "Add / remove marker", "M") {
                    self.toggle_marker();
                }
                if item(ui, "Markers and chapters...", "") {
                    self.dialog = Some(Dialog::Chapters);
                }
                if item(ui, "Set in point", "I") {
                    self.p.in_point = Some(self.playhead);
                }
                if item(ui, "Set out point", "O") {
                    self.p.out_point = Some(self.playhead + 1);
                }
                if item(ui, "Clear in / out", "X") {
                    (self.p.in_point, self.p.out_point) = (None, None);
                }
                ui.separator();
                if item(ui, "Full screen preview", "F") {
                    self.set_fullscreen(ui.ctx(), true);
                }
                if item(ui, "Zoom to fit", "\\") {
                    self.view.fit_pending = true;
                }
                ui.separator();
                let mut moving = motion::on(ui.ctx());
                if ui.checkbox(&mut moving, "Interface animations").changed() {
                    motion::set(ui.ctx(), moving);
                    self.prefs.motion = Some(moving);
                    self.save_prefs();
                }
            });
            ui.menu_button("Help", |ui| {
                if item(ui, "Keyboard shortcuts", "F1") {
                    self.dialog = Some(Dialog::Shortcuts);
                }
                #[cfg(not(target_arch = "wasm32"))]
                if item(ui, "Open cache folder", "") {
                    platform::reveal(&crate::ffmpeg::app_dir("cache"), false);
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if hexa_ui::primary_sized(ui, &hexa_ui::VIDEO, "Export", egui::vec2(64.0, 22.0)).clicked() {
                    self.dialog = Some(Dialog::Export);
                }
                let star = if self.dirty() { " *" } else { "" };
                let name = RichText::new(self.stem() + star).color(theme::DIM);
                ui.add(egui::Label::new(name).truncate());
            });
        });
    }

    fn export_srt(&mut self) {
        let has = |t: &&Track| t.clips.iter().any(|c| matches!(c.kind, ClipKind::Text(_)));
        let picked = self.sel.iter().filter_map(|i| self.p.locate(*i)).map(|(t, _)| &self.p.tracks[t]).find(has);
        let Some(t) = picked.or_else(|| self.p.tracks.iter().rev().find(has)) else {
            return self.say("There are no titles to export.");
        };
        let text = crate::srt::export(&self.p, t);
        if let Some(f) = platform::save_as("subtitles.srt", "SubRip", "srt", None) {
            match platform::save(&f, text.as_bytes()) {
                Ok(()) => self.say(format!("Saved {}", f.display())),
                Err(e) => self.fail(e.to_string()),
            }
        }
    }

    /// Clip commands, shared by the Edit menu and the timeline's context menu.
    fn clip_menu(&mut self, ui: &mut egui::Ui) {
        let any = !self.sel.is_empty();
        let mut item = |on: bool, name: &str, keys: &str| {
            let b = egui::Button::new(name).shortcut_text(RichText::new(platform::keys(keys)).color(theme::DIM));
            let c = ui.add_enabled(on, b).clicked();
            if c {
                ui.close();
            }
            c
        };
        if item(any, "Cut", "Ctrl+X") {
            self.copy(&self.jobs_ctx(), true);
        }
        if item(any, "Copy", "Ctrl+C") {
            self.copy(&self.jobs_ctx(), false);
        }
        if item(!self.clipboard.is_empty(), "Paste", "Ctrl+V") {
            self.paste();
        }
        if item(any, "Duplicate", "Ctrl+D") {
            self.duplicate();
        }
        if item(any, "Copy attributes", "") {
            self.attributes = self.primary().and_then(|i| self.p.clip(i)).cloned();
        }
        if item(any && self.attributes.is_some(), "Paste attributes", "") {
            self.paste_attributes();
        }
        if item(true, "Split at playhead", "S") {
            self.split_at_playhead();
        }
        if item(any, "Delete", "Del") {
            self.delete(false);
        }
        if item(any, "Ripple delete", "Shift+Del") {
            self.delete(true);
        }
        if item(any, "Link / unlink", "Ctrl+L") {
            let s = self.linked();
            let on = s.iter().any(|i| self.p.clip(*i).is_some_and(|c| c.link != 0));
            if on { self.p.unlink(&s) } else { self.p.link(&s) }
        }
        if item(any, "Enable / disable", "") {
            for i in self.linked() {
                if let Some(c) = self.p.clip_mut(i) {
                    c.enabled = !c.enabled;
                }
            }
        }
        if item(true, "Insert freeze frame", "") {
            self.freeze();
        }
        if item(any, "Add dissolve at start", "") {
            for i in self.linked() {
                if let Some(s) = self.p.clip(i).map(|c| c.start) {
                    self.add_transition(i, s, TransitionKind::Dissolve);
                }
            }
        }
        if item(any, "Cut out silence", "") {
            self.cut_silence();
        }
        if item(any, "Quieter while others sound", "") {
            self.duck();
        }
        if item(any, "Normalize volume", "") {
            for i in self.linked() {
                if let Some(d) = self.p.clip(i).filter(|c| c.kind.is_audio()).and_then(|c| audio::clip_peak_db(&self.p, c)) {
                    if let Some(c) = self.p.clip_mut(i) {
                        c.volume = (-1.0 - d).clamp(-60.0, 30.0).into();
                    }
                }
            }
        }
    }

    /// Lowers the selected sound, such as music, while something sounds on other tracks, such as a voice.
    pub fn duck(&mut self) {
        let sounds: Vec<Id> = self.linked().into_iter().filter(|i| self.p.clip(*i).is_some_and(|c| c.kind.is_audio())).collect();
        let (mut times, mut waiting) = (0, false);
        for id in &sounds {
            match audio::duck(&self.p, *id, 12.0) {
                None => waiting = true,
                Some((_, 0)) => {}
                Some((v, n)) => {
                    times += n;
                    if let Some(c) = self.p.clip_mut(*id) {
                        c.volume = v;
                    }
                }
            }
        }
        let say = match (sounds.is_empty(), waiting, times) {
            (true, ..) => "Select the music first.".into(),
            (_, true, _) => "The sound is still being prepared. Try again in a moment.".into(),
            (_, _, 0) => "Nothing sounds on another track at the same time.".into(),
            (_, _, n) => format!("Quieter in {n} place{}. The volume has keyframes that you can change.", if n == 1 { "" } else { "s" }),
        };
        self.toast = Some((say, false, Instant::now()));
    }

    /// Removes the pauses from the selected clips, and from the pictures linked to them.
    pub fn cut_silence(&mut self) {
        let mut left = self.linked();
        let sounds: Vec<Id> = left.iter().copied().filter(|i| self.p.clip(*i).is_some_and(|c| c.kind.is_audio())).collect();
        let (mut cuts, mut waiting, mut done) = (0, false, vec![]);
        for id in &sounds {
            let Some(c) = self.p.clip(*id) else { continue };
            // Two sounds of one recording are cut together.
            if c.link != 0 && done.contains(&c.link) {
                continue;
            }
            done.push(c.link);
            let Some(spans) = audio::pauses(&self.p, c) else {
                waiting = true;
                continue;
            };
            // Something that is silent all the way through is not a pause.
            if spans.is_empty() || spans == [(c.start, c.end())] {
                continue;
            }
            cuts += spans.len();
            let group = self.p.with_links(&[*id].into());
            left.extend(self.p.cut_out(&group, &spans));
        }
        left.retain(|i| self.p.clip(*i).is_some());
        self.sel = left;
        let say = match (sounds.is_empty(), waiting, cuts) {
            (true, ..) => "Select a clip with sound first.".into(),
            (_, true, 0) => "The sound is still being prepared. Try again in a moment.".into(),
            (_, _, 0) => "There are no pauses of half a second or more.".into(),
            (_, _, 1) => "1 pause cut out.".into(),
            (_, _, n) => format!("{n} pauses cut out."),
        };
        self.toast = Some((say, false, Instant::now()));
    }

    fn jobs_ctx(&self) -> egui::Context {
        self.jobs.context()
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut act = self.jobs.active();
            let n = Store::global().pending();
            if n > 0 {
                act.push(format!("Preparing sound ({n})"));
            }
            if let Some((s, bad, t)) = &self.toast {
                let life = if *bad { 12.0 } else { 5.0 };
                let age = t.elapsed().as_secs_f32();
                if age < life {
                    let (come, go) = (age / 0.2, (life - age) / 0.4);
                    let k = if motion::on(ui.ctx()) { come.min(go).min(1.0) } else { 1.0 };
                    let was = ui.opacity();
                    ui.multiply_opacity(k);
                    ui.colored_label(if *bad { theme::ERROR } else { theme::ACCENT }, s.lines().next().unwrap_or(""))
                        .on_hover_text(s);
                    ui.set_opacity(was);
                    if k < 1.0 {
                        ui.ctx().request_repaint();
                    } else {
                        ui.ctx().request_repaint_after_secs((life - 0.4 - age).clamp(0.02, 1.0));
                    }
                } else {
                    self.toast = None;
                }
            } else if let Some(a) = act.first() {
                ui.spinner();
                ui.label(RichText::new(a).color(theme::DIM));
                if act.len() > 1 {
                    ui.label(RichText::new(format!("and {} more", act.len() - 1)).color(theme::DIM));
                }
                ui.ctx().request_repaint_after_secs(0.3);
            } else if !self.player.has_device() {
                ui.colored_label(theme::ERROR, "No audio output device: playback is silent");
            } else {
                ui.label(RichText::new("Ready").color(theme::DIM));
            }
            if self.compact {
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let t = format!(
                    "{}x{}  {} fps   preview {:.0} ms",
                    self.p.width,
                    self.p.height,
                    self.p.fps.label(),
                    self.render_ms
                );
                let r = ui.add(egui::Label::new(RichText::new(t).color(theme::DIM)).sense(egui::Sense::click()));
                #[cfg(not(target_arch = "wasm32"))]
                let r = match crate::compose::gpu::describe() {
                    Some(d) => r.on_hover_text(format!("Pictures are made with: {d}")),
                    None => r,
                };
                if r.clicked() {
                    self.dialog = Some(Dialog::settings(&self.p));
                }
            });
        });
    }

    fn show_picture(&mut self, ctx: &egui::Context, image: Output, size: [usize; 2]) {
        match image {
            Output::Rgba(px) => {
                let img = egui::ColorImage::from_rgba_unmultiplied(size, &px);
                match &mut self.picture {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => self.picture = Some(ctx.load_texture("preview", img, egui::TextureOptions::LINEAR)),
                }
                #[cfg(not(target_arch = "wasm32"))]
                self.drop_screen();
            }
            #[cfg(not(target_arch = "wasm32"))]
            Output::Screen(s) => {
                let Some(w) = &self.window else { return };
                let filter = eframe::wgpu::FilterMode::Linear;
                let mut r = w.renderer.write();
                let id = match &self.screen {
                    Some((id, _)) => {
                        r.update_egui_texture_from_wgpu_texture(&w.device, &s.view, filter, *id);
                        *id
                    }
                    None => r.register_native_texture(&w.device, &s.view, filter),
                };
                drop(r);
                self.screen = Some((id, s));
            }
            #[cfg(not(target_arch = "wasm32"))]
            Output::Later(_) => {}
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn drop_screen(&mut self) {
        if let (Some((id, _)), Some(w)) = (self.screen.take(), &self.window) {
            w.renderer.write().free_texture(&id);
        }
    }

    /// The newest preview picture.
    fn shown(&self) -> Option<egui::TextureId> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((id, _)) = &self.screen {
            return Some(*id);
        }
        self.picture.as_ref().map(|t| t.id())
    }

    fn ask_preview(&mut self, w: usize, h: usize) {
        let px = self.prefs.proxies;
        let same = self.asked.as_ref().is_some_and(|a| {
            Arc::ptr_eq(&a.0, &self.live) && (a.1, a.2, a.3, a.4) == (self.playhead, w, h, px)
        });
        if !same {
            self.asked = Some((self.live.clone(), self.playhead, w, h, px));
            self.engine.request(Request {
                project: self.live.clone(),
                frame: self.playhead,
                w,
                h,
                playing: self.playing.is_some(),
                proxies: px,
            });
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn autosave(&mut self) {
        let Some((_, file)) = &self.session else { return };
        if self.autosaved.0.elapsed().as_secs() < 30 {
            return;
        }
        self.autosaved.0 = Instant::now();
        if self.dirty() && !Arc::ptr_eq(&self.autosaved.1, &self.live) && self.p.save(file).is_ok() {
            self.autosaved.1 = self.live.clone();
        }
    }

    /// Tabs and phone apps vanish without notice, so keep the backup fresh.
    #[cfg(target_arch = "wasm32")]
    fn autosave(&mut self) {
        if Arc::ptr_eq(&self.autosaved.1, &self.live) {
            return;
        }
        // Not on every change, but without waiting for something else to draw.
        let wait = 2.0 - self.autosaved.0.elapsed().as_secs_f32();
        if wait > 0.0 {
            self.jobs_ctx().request_repaint_after_secs(wait);
            return;
        }
        self.autosaved.0 = Instant::now();
        self.autosaved.1 = self.live.clone();
        let (file, last) = (disk::app_file("autosave.hexv"), disk::app_file("last"));
        let path = self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = disk::write(&last, path.as_bytes());
        if self.dirty() {
            let _ = self.p.save(&file);
        } else {
            disk::remove(&file);
        }
    }

    /// The phone's back button closes whatever is open.
    #[cfg(target_arch = "wasm32")]
    fn back(&mut self, ctx: &egui::Context) {
        if self.running.is_some() {
            self.say("An export is running.");
        } else if self.dialog.take().is_some() || self.sheet.take().is_some() {
        } else if self.fullscreen {
            self.set_fullscreen(ctx, false);
        } else if !self.sel.is_empty() {
            self.sel.clear();
        } else {
            crate::web::leave();
        }
    }

    /// Nothing is being imported, prepared or rendered.
    pub fn idle(&self) -> bool {
        self.jobs.active().is_empty() && self.jobs.msgs.is_empty() && Store::global().pending() == 0 && !self.engine.busy()
    }

    /// Phone layout: picture on top, timeline below, and a row of tabs that
    /// open the other panels in place of the timeline (beside it when wide).
    fn compact_ui(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let pad = |m: i8| egui::Frame::new().fill(theme::PANEL).inner_margin(m);
        let wide = size.x > size.y;
        egui::Panel::top("menu").frame(pad(4)).show(ui, |ui| self.menu(ui));
        egui::Panel::bottom("tabs").frame(pad(4)).show(ui, |ui| {
            let mut tabs = library::Tab::ALL.map(|(t, n)| (Sheet::Library(t), n)).to_vec();
            tabs.push((Sheet::Inspector, "Adjust"));
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 1.0;
            // Longer names get more room.
            let share = |name: &str| name.len() as f32 + 4.0;
            let room = ui.available_width() - 2.0 * (tabs.len() - 1) as f32;
            let unit = room / tabs.iter().map(|t| share(t.1)).sum::<f32>();
            ui.horizontal(|ui| {
                let (mut places, mut chosen) = (vec![], None);
                for (i, (s, name)) in tabs.into_iter().enumerate() {
                    let on = self.sheet == Some(s);
                    let w = unit * share(name);
                    let text = RichText::new(name).size(12.0);
                    let b = egui::Button::selectable(on, text).truncate().min_size(egui::vec2(w, 34.0));
                    let r = ui.add_sized([w, 34.0], b);
                    if r.clicked() {
                        self.sheet = (!on).then_some(s);
                    }
                    places.push(r.rect);
                    if self.sheet == Some(s) {
                        chosen = Some(i);
                    }
                }
                motion::underline(ui, "sheets", &places, chosen);
            });
        });
        let busy = self.toast.is_some() || !self.jobs.active().is_empty() || Store::global().pending() > 0;
        if busy {
            egui::Panel::bottom("status").frame(pad(3)).show(ui, |ui| self.status(ui));
        }
        let which = match self.sheet {
            None => 0,
            Some(Sheet::Library(t)) => 1 + t as i64,
            Some(Sheet::Inspector) => 9,
        };
        let sheet = |s: &mut Self, ui: &mut egui::Ui| match s.sheet {
            Some(Sheet::Library(t)) => {
                s.library.tab = t;
                s.library_ui(ui);
            }
            Some(Sheet::Inspector) => s.inspector_ui(ui),
            None => {}
        };
        let half = ((size.y - 90.0) * if wide { 0.5 } else { 0.55 }).max(120.0);
        if wide && self.sheet.is_some() {
            let w = (size.x * 0.42).min(380.0);
            egui::Panel::right("side").resizable(false).exact_size(w).frame(pad(6)).show(ui, |ui| motion::enter(ui, "sheet", which, egui::vec2(0.0, 24.0), |ui| sheet(self, ui)));
        }
        let below = egui::Panel::bottom("lower").resizable(false).exact_size(half);
        if !wide && self.sheet.is_some() {
            below.frame(pad(6)).show(ui, |ui| motion::enter(ui, "sheet", which, egui::vec2(0.0, 24.0), |ui| sheet(self, ui)));
        } else {
            // Beside an open sheet the timeline never went away.
            let key = if wide { 0 } else { which };
            let name = if wide { "timeline" } else { "sheet" };
            below
                .frame(egui::Frame::new().fill(theme::BG))
                .show(ui, |ui| motion::enter(ui, name, key, egui::Vec2::ZERO, |ui| self.timeline_ui(ui)));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG)).show(ui, |ui| self.viewer_ui(ui));
    }

    /// One pass of the whole interface.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        #[cfg(target_arch = "wasm32")]
        if crate::web::take_back() {
            self.back(&ctx);
        }
        self.messages(&ctx);
        self.player.pump();
        self.advance();
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.touch = ctx.input(|i| i.any_touches());
        }
        let size = ctx.content_rect().size();
        let compact = size.x < 860.0 || size.y < 520.0;
        if compact != self.compact {
            self.compact = compact;
            theme::density(&ctx, compact);
        }
        self.shortcuts(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        // In a browser the page takes dropped files itself, without loading
        // them into memory.
        if !WEB && !dropped.is_empty() {
            self.import(dropped);
        }
        if let Some(pic) = self.engine.take() {
            self.show_picture(&ctx, pic.image, [pic.w, pic.h]);
            self.boxes = pic.boxes;
            self.render_ms = pic.ms;
        }

        let pad = |m: i8| egui::Frame::new().fill(theme::PANEL).inner_margin(m);
        if self.fullscreen {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::BLACK)).show(ui, |ui| self.viewer_ui(ui));
        } else if self.compact {
            hexa_ui::strip(ui, &hexa_ui::VIDEO);
            self.compact_ui(ui, size);
        } else {
            hexa_ui::strip(ui, &hexa_ui::VIDEO);
            egui::Panel::top("menu").frame(pad(5)).show(ui, |ui| self.menu(ui));
            egui::Panel::bottom("status").frame(pad(4)).show(ui, |ui| self.status(ui));
            egui::Panel::bottom("timeline")
                .resizable(true)
                .default_size(330.0)
                .size_range(160.0..=900.0)
                .frame(egui::Frame::new().fill(theme::BG))
                .show(ui, |ui| self.timeline_ui(ui));
            egui::Panel::left("library")
                .resizable(true)
                .default_size(310.0)
                .size_range(220.0..=600.0)
                .frame(pad(8))
                .show(ui, |ui| self.library_ui(ui));
            egui::Panel::right("inspector")
                .resizable(true)
                .default_size(310.0)
                .size_range(260.0..=560.0)
                .frame(pad(8))
                .show(ui, |ui| {
                    let key = self.primary().map_or(0, |i| i as i64);
                    motion::enter(ui, "inspector", key, egui::Vec2::ZERO, |ui| self.inspector_ui(ui))
                });
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BG))
                .show(ui, |ui| self.viewer_ui(ui));
        }
        self.dialogs_ui(&ctx);
        self.track_changes(&ctx);
        let (w, h) = self.viewer.size;
        if w > 0 {
            self.ask_preview(w, h);
        }
        self.autosave();
        if self.playing.is_some() {
            ctx.request_repaint();
        } else if self.running.is_some() {
            ctx.request_repaint_after_secs(0.2);
        } else {
            ctx.request_repaint_after_secs(3.0);
        }
        let title = format!(
            "{}{} - HexaVideo",
            self.path.as_ref().and_then(|p| p.file_name()).map_or("Untitled".into(), |s| s.to_string_lossy()),
            if self.dirty() { " *" } else { "" }
        );
        if title != self.title {
            #[cfg(not(target_arch = "wasm32"))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            #[cfg(target_arch = "wasm32")]
            crate::web::title(&title);
            self.title = title;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if self.running.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.say("An export is running. Cancel it before closing.");
            } else if self.dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.dialog = Some(Dialog::Unsaved(dialogs::Then::Quit));
            }
        }
        if self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    /// When frames are slow, several actions can arrive in one. egui does not
    /// see a tap that starts and ends in the same frame as a click, and
    /// shortcuts would run in a fixed order instead of the one they were
    /// pressed in. So hand over one action at a time.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let mut events = std::mem::take(&mut self.held);
        events.append(&mut raw.events);
        let (mut down, mut keys) = (false, 0);
        let cut = events.iter().position(|e| match e {
            egui::Event::PointerButton { pressed: true, .. } => {
                down = true;
                false
            }
            egui::Event::PointerButton { pressed: false, .. } => down,
            egui::Event::Key { pressed: true, repeat: false, .. } => {
                keys += 1;
                keys > 1
            }
            _ => false,
        });
        if let Some(i) = cut {
            self.held = events.split_off(i);
            ctx.request_repaint();
        }
        raw.events = events;
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn on_exit(&mut self) {
        self.end_session();
    }
}
