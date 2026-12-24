//! The boundary with the page. `web/media.js` provides `hexa.*`, built on
//! WebCodecs, and calls the exported functions below with its results.

use crate::jobs::Msg;
use crate::model::*;
use crate::platform::Pick;
use crossbeam_channel::Sender;
use eframe::egui;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn store(path: &str, data: &[u8]);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn unstore(path: &str);
    /// Hand a finished file to the user.
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn deliver(name: &str, data: &[u8]);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn deliver_png(name: &str, w: u32, h: u32, rgba: &[u8]);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn pick(kind: &str, accept: &str, multiple: bool);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn fullscreen(on: bool);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn is_app() -> bool;
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn title(text: &str);
    /// Leave the phone app.
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn leave();
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn thumbs(path: &str, w: u32, h: u32, count: u32, secs_per: f64);

    #[wasm_bindgen(js_namespace = hexa)]
    pub fn open_stream(id: u32, path: &str, w: u32, h: u32, first: f64, fps: f64);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn want(id: u32, index: f64);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn close_stream(id: u32);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn load_image(path: &str, w: u32, h: u32);

    #[wasm_bindgen(js_namespace = hexa)]
    pub fn load_audio(path: &str);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn audio_start() -> f64;
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn audio_push(samples: &[f32], when: f64);
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn audio_time() -> f64;
    #[wasm_bindgen(js_namespace = hexa)]
    pub fn audio_stop();

    /// Resolves when the page has delivered something, or after a while.
    #[wasm_bindgen(js_namespace = hexa)]
    pub async fn arrival();
    /// Lets the page paint and react.
    #[wasm_bindgen(js_namespace = hexa)]
    pub async fn breathe();

    #[wasm_bindgen(js_namespace = hexa, catch)]
    pub async fn export_start(settings: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = hexa, catch)]
    pub async fn export_frame(data: js_sys::Uint8Array, index: f64) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = hexa, catch)]
    pub async fn export_audio(samples: js_sys::Float32Array, at: f64) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = hexa, catch)]
    pub async fn export_finish() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = hexa)]
    pub async fn export_abort();
}

/// Start the editor on a canvas.
#[wasm_bindgen]
pub async fn start(canvas: web_sys::HtmlCanvasElement) -> Result<(), JsValue> {
    let _ = eframe::WebLogger::init(log::LevelFilter::Warn);
    let make: eframe::AppCreator<'static> = Box::new(|cc| {
        let mut app = crate::ui::App::new(&cc.egui_ctx, None);
        app.enable_autosave();
        Ok(Box::new(app))
    });
    eframe::WebRunner::new().start(canvas, eframe::WebOptions::default(), make).await
}

#[wasm_bindgen]
pub fn on_back() {
    BACK.set(true);
    repaint();
}

pub fn take_back() -> bool {
    BACK.replace(false)
}

thread_local! {
    static EXPORTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CTX: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
    static OUT: RefCell<Option<Sender<Msg>>> = const { RefCell::new(None) };
    /// Messages that arrived before the app was ready.
    static EARLY: RefCell<Vec<Msg>> = const { RefCell::new(vec![]) };
}

pub fn connect(ctx: egui::Context, out: Sender<Msg>) {
    EARLY.take().into_iter().for_each(|m| drop(out.send(m)));
    CTX.set(Some(ctx));
    OUT.set(Some(out));
}

/// Drawing the interface would only slow an export down.
pub fn exporting(on: bool) {
    EXPORTING.set(on);
}

pub fn repaint() {
    CTX.with_borrow(|c| {
        match c {
            Some(c) if EXPORTING.get() => c.request_repaint_after_secs(0.25),
            Some(c) => c.request_repaint(),
            None => {}
        }
    });
}

pub fn send(m: Msg) {
    OUT.with_borrow(|o| match o {
        Some(o) => drop(o.send(m)),
        None => EARLY.with_borrow_mut(|e| e.push(m)),
    });
    repaint();
}

/// A stored file, handed over before the app starts, or one the user picked.
#[wasm_bindgen]
pub fn on_file(path: &str, data: Vec<u8>) {
    crate::disk::put(Path::new(path), data);
}

/// Media the page has kept from an earlier visit.
#[wasm_bindgen]
pub fn on_media(path: &str) {
    crate::disk::put_media(Path::new(path));
}

#[derive(serde::Deserialize)]
struct Probe {
    path: String,
    kind: String,
    duration: f64,
    width: u32,
    height: u32,
    fps: f64,
    has_audio: bool,
    vcodec: String,
    acodec: String,
    alpha: bool,
}

#[wasm_bindgen]
pub fn on_import(json: &str) {
    let Ok(p) = serde_json::from_str::<Probe>(json) else { return send(Msg::Failed("Import failed".into())) };
    let path = PathBuf::from(&p.path);
    crate::disk::put_media(&path);
    let mut m = Media {
        id: 0,
        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        path: path.clone(),
        kind: match p.kind.as_str() {
            "video" => MediaKind::Video,
            "image" => MediaKind::Image,
            _ => MediaKind::Audio,
        },
        duration: p.duration,
        start: 0.0,
        width: p.width,
        height: p.height,
        fps: Fps::new((p.fps * 1000.0).round().max(1.0) as u32, 1000).snap(true),
        has_audio: p.has_audio,
        vstream: 0,
        vcodec: p.vcodec,
        acodec: p.acodec,
        matrix: "bt709".into(),
        hdr: false,
        alpha: p.alpha,
        yuv420: false,
        proxy: None,
    };
    m.width = m.width.max(1);
    m.height = m.height.max(1);
    send(Msg::Imported(path, Ok(m)));
}

#[wasm_bindgen]
pub fn on_error(text: String) {
    send(Msg::Failed(text));
}

#[wasm_bindgen]
pub fn on_picked(kind: &str, paths: Vec<String>) {
    if let Some(k) = Pick::from_tag(kind) {
        send(Msg::Picked(k, paths.into_iter().map(PathBuf::from).collect()));
    }
}

#[wasm_bindgen]
pub fn on_thumbs(path: &str, w: usize, h: usize, secs_per: f64, alpha: bool, data: Vec<u8>) {
    crate::jobs::web::finish_thumbs(path, w, h, secs_per, alpha, &data);
}

/// What the page can encode, as names of `Format`.
#[wasm_bindgen]
pub fn on_formats(names: Vec<String>) {
    crate::export::set_available(&names);
}

/// Text of an error thrown by the page.
pub fn message(e: JsValue) -> anyhow::Error {
    let s = js_sys::Reflect::get(&e, &"message".into()).ok().and_then(|m| m.as_string());
    anyhow::anyhow!("{}", s.unwrap_or_else(|| format!("{e:?}")))
}
