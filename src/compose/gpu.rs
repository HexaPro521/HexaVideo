//! The compositor on the graphics card, through Vulkan, Direct3D 12 or Metal.
//!
//! A frame is recorded as a list of compute steps and submitted in one go.
//! Whatever goes wrong here, the caller can still render on the processor.

use super::{Quad, Src};
use crate::decode::Img;
use crate::effects::{self, ColorSetup, Effect, EffectKind, Lut};
use crate::mem::TIGHT;
use crate::model::TransitionKind;
use crate::yuv;
use eframe::wgpu;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, Weak};

/// Steps, in the order of `Gpu::pipes`.
#[derive(Clone, Copy)]
enum Step {
    Fill,
    Load,
    YuvIn,
    Draw,
    Pixel,
    Merge,
    BoxBlur,
    BlockRows,
    BlockFill,
    Resolve,
    YuvOut,
}

const ENTRIES: [&str; 11] = [
    "fill", "load", "yuv_in", "draw", "pixel", "merge", "box_blur", "block_rows", "block_fill", "resolve", "yuv_out",
];

/// Bytes of parameters per step; also the alignment every device accepts.
const PARAMS: usize = 256;

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub name: String,
    layout: wgpu::BindGroupLayout,
    pipes: Vec<wgpu::ComputePipeline>,
    nothing: wgpu::Buffer,
    largest: u64,
    /// The window draws with the same device, so it can show our textures.
    pub shared: bool,
}

type Handles = (wgpu::Adapter, wgpu::Device, wgpu::Queue);

static WINDOW: OnceLock<Handles> = OnceLock::new();
static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
static BROKEN: AtomicBool = AtomicBool::new(false);

/// Use the window's device. Call before anything is rendered.
pub fn share(rs: &eframe::egui_wgpu::RenderState) {
    let _ = WINDOW.set((rs.adapter.clone(), rs.device.clone(), rs.queue.clone()));
}

/// The graphics card, if there is one that is worth using. The first call
/// takes a moment.
pub fn get() -> Option<&'static Gpu> {
    let g = GPU.get_or_init(|| {
        let g = Gpu::start();
        if g.is_none() {
            BROKEN.store(true, Relaxed);
        }
        g
    });
    g.as_ref().filter(|_| !broken())
}

/// What pictures are made with, once that is known.
pub fn describe() -> Option<&'static str> {
    let g = GPU.get()?;
    Some(g.as_ref().filter(|_| !broken()).map_or("CPU", |g| &g.name))
}

/// The card failed; everything is rendered on the processor from now on.
pub fn broken() -> bool {
    BROKEN.load(Relaxed)
}

/// Take the card away, as a driver crash would. For tests.
#[doc(hidden)]
pub fn lose() {
    if let Some(Some(g)) = GPU.get() {
        g.device.destroy();
    }
}

/// Ask for as much as the card can do: 4K pictures exceed the usual limits.
pub fn limits(a: &wgpu::Adapter) -> wgpu::Limits {
    let has = a.limits();
    wgpu::Limits {
        max_storage_buffer_binding_size: has.max_storage_buffer_binding_size,
        max_buffer_size: has.max_buffer_size,
        max_texture_dimension_2d: has.max_texture_dimension_2d.min(16384),
        ..Default::default()
    }
}

/// 32-bit Windows drivers hand misaligned data to the reports of debug builds,
/// which stops the program.
fn flags() -> wgpu::InstanceFlags {
    let f = if TIGHT { wgpu::InstanceFlags::empty() } else { wgpu::InstanceFlags::from_build_config() };
    f.with_env()
}

/// How the window should set up its device.
pub fn window_setup() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut c = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(n) = &mut c.wgpu_setup {
        n.instance_descriptor.flags = flags();
        // wgpu 30 lays out Direct3D 12 drawing pipelines for 64 bits only.
        // Compute pipelines are fine, so pictures may still be made with it.
        if TIGHT && cfg!(windows) && wgpu::Backends::from_env().is_none() {
            n.instance_descriptor.backends = wgpu::Backends::VULKAN | wgpu::Backends::GL;
        }
        let usual = n.device_descriptor.clone();
        n.device_descriptor = Arc::new(move |a| {
            let mut d = usual(a);
            // Leave weak devices to the defaults; `start` turns them down.
            if limits(a).check_limits(&a.limits()) {
                d.required_limits = limits(a);
            }
            d
        });
    }
    c
}

fn own_device() -> Option<Handles> {
    let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        flags: flags(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
        ..Default::default()
    }))
    .ok()?;
    let d = wgpu::DeviceDescriptor { required_limits: limits(&adapter), ..Default::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&d)).ok()?;
    Some((adapter, device, queue))
}

impl Gpu {
    fn start() -> Option<Self> {
        // `off` uses the processor, `any` also accepts emulated cards.
        let mode = std::env::var("HEXAVIDEO_GPU").unwrap_or_default();
        if mode == "off" {
            return None;
        }
        let api = |a: &wgpu::Adapter| match a.get_info().backend {
            wgpu::Backend::Vulkan => Some("Vulkan"),
            wgpu::Backend::Dx12 => Some("DirectX 12"),
            wgpu::Backend::Metal => Some("Metal"),
            _ => None,
        };
        // A window drawn with OpenGL leaves the pictures to a device of their own.
        let shared = WINDOW.get().filter(|w| api(&w.0).is_some()).cloned();
        let is_shared = shared.is_some();
        let (adapter, device, queue) = shared.or_else(own_device)?;
        let info = adapter.get_info();
        let api = api(&adapter)?;
        if info.device_type == wgpu::DeviceType::Cpu && mode != "any" {
            return None;
        }
        let have = device.limits();
        let largest = have.max_storage_buffer_binding_size.min(have.max_buffer_size);

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("compositor"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu.wgsl").into()),
        });
        let entry = |binding, ty, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: dynamic, min_binding_size: None },
            count: None,
        };
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform, true),
                entry(1, storage(true), false),
                entry(2, storage(false), false),
                entry(3, storage(true), false),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |name: &&str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(*name),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(*name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipes = ENTRIES.iter().map(make).collect();
        let nothing = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        if let Some(e) = pollster::block_on(scope.pop()) {
            eprintln!("The graphics card can't be used: {e}");
            return None;
        }
        let name = format!("{api}, {}", info.name);
        Some(Self { device, queue, name, layout, pipes, nothing, largest, shared: is_shared })
    }
}

/// What a finished frame should become.
#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    /// RGBA8 in memory.
    Rgba,
    /// Planar YUV in memory, for the encoders.
    Yuv,
    /// A texture for the window.
    Screen,
}

/// A frame that stays on the card.
pub struct Screen {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

/// A frame on its way back to main memory.
pub struct Readback {
    buf: wgpu::Buffer,
    len: usize,
    index: wgpu::SubmissionIndex,
    mapped: crossbeam_channel::Receiver<bool>,
    back: crossbeam_channel::Sender<wgpu::Buffer>,
}

impl Readback {
    /// Wait for the frame and look at its bytes. `None` if the card failed.
    pub fn with<R>(self, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        if broken() {
            return None;
        }
        let wait = wgpu::PollType::Wait {
            submission_index: Some(self.index.clone()),
            timeout: Some(std::time::Duration::from_secs(20)),
        };
        let done = GPU.get()?.as_ref()?.device.poll(wait).is_ok();
        let r = (done && self.mapped.recv_timeout(std::time::Duration::from_secs(1)) == Ok(true))
            .then(|| self.buf.get_mapped_range(..).ok().map(|v| f(&v[..self.len])))
            .flatten();
        if r.is_none() {
            BROKEN.store(true, Relaxed);
            return None;
        }
        self.buf.unmap();
        let _ = self.back.send(self.buf);
        r
    }
}

pub enum Done {
    Later(Readback),
    Screen(Arc<Screen>),
}

struct Run {
    step: Step,
    s: wgpu::Buffer,
    d: wgpu::Buffer,
    a: wgpu::Buffer,
    groups: (u32, u32),
}

struct Upload {
    img: Weak<Img>,
    buf: wgpu::Buffer,
    used: u64,
}

/// A picture being worked on: four 16-bit floats per pixel.
#[derive(Clone)]
pub struct Half {
    buf: wgpu::Buffer,
    w: usize,
    h: usize,
}

/// Records frames and keeps buffers between them.
pub struct Compositor {
    gpu: &'static Gpu,
    pub w: usize,
    pub h: usize,
    canvas: Option<Half>,
    runs: Vec<Run>,
    params: Vec<u8>,
    /// Not used by the current frame. Data sent to the card arrives before
    /// any step runs, so uploads may only go to these.
    idle: Vec<wgpu::Buffer>,
    /// Used by earlier steps of the current frame, but no longer needed.
    free: Vec<wgpu::Buffer>,
    /// To be recycled after the current frame.
    spent: Vec<wgpu::Buffer>,
    uploads: Vec<Upload>,
    luts: Vec<(Arc<Lut>, wgpu::Buffer)>,
    uniform: Option<wgpu::Buffer>,
    returned: (crossbeam_channel::Sender<wgpu::Buffer>, crossbeam_channel::Receiver<wgpu::Buffer>),
    readbacks: Vec<wgpu::Buffer>,
    screens: Vec<Arc<Screen>>,
    tick: u64,
    too_big: bool,
}

const STORAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_SRC).union(wgpu::BufferUsages::COPY_DST);

/// Memory for pictures that might be used again.
const KEEP: u64 = if TIGHT { 48 << 20 } else { 256 << 20 };

impl Compositor {
    pub fn new(gpu: &'static Gpu) -> Self {
        Self {
            gpu,
            w: 0,
            h: 0,
            canvas: None,
            runs: vec![],
            params: vec![],
            idle: vec![],
            free: vec![],
            spent: vec![],
            uploads: vec![],
            luts: vec![],
            uniform: None,
            returned: crossbeam_channel::unbounded(),
            readbacks: vec![],
            screens: vec![],
            tick: 0,
            too_big: false,
        }
    }

    pub fn errors(&self) -> [wgpu::ErrorScopeGuard; 2] {
        [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::OutOfMemory].map(|f| self.gpu.device.push_error_scope(f))
    }

    fn create(&self, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
    }

    /// A buffer of at least this size with unspecified contents.
    fn take(&mut self, bytes: usize, for_upload: bool) -> wgpu::Buffer {
        let mut size = (bytes as u64).next_multiple_of(4).max(16);
        if size > self.gpu.largest {
            self.too_big = true;
            size = 16;
        }
        let lists = if for_upload { [Some(&mut self.idle), None] } else { [Some(&mut self.free), Some(&mut self.idle)] };
        for l in lists.into_iter().flatten() {
            if let Some(i) = l.iter().position(|b| b.size() >= size && b.size() <= size * 2) {
                return l.swap_remove(i);
            }
        }
        self.create(size, STORAGE)
    }

    fn half(&mut self, w: usize, h: usize) -> Half {
        Half { buf: self.take(w * h * 8, false), w, h }
    }

    fn give(&mut self, b: Half) {
        self.free.push(b.buf);
    }

    fn run(&mut self, step: Step, s: &wgpu::Buffer, d: &wgpu::Buffer, params: &[[f32; 4]], groups: (usize, usize)) {
        let none = self.gpu.nothing.clone();
        self.run_with(step, s, d, &none, params, groups);
    }

    fn run_with(
        &mut self,
        step: Step,
        s: &wgpu::Buffer,
        d: &wgpu::Buffer,
        a: &wgpu::Buffer,
        params: &[[f32; 4]],
        groups: (usize, usize),
    ) {
        let at = self.params.len();
        self.params.extend(params.iter().flatten().flat_map(|v| v.to_le_bytes()));
        self.params.resize(at + PARAMS, 0);
        let groups = (groups.0 as u32, groups.1 as u32);
        self.runs.push(Run { step, s: s.clone(), d: d.clone(), a: a.clone(), groups });
    }

    fn in_place(&mut self, step: Step, b: &Half, params: &[[f32; 4]]) {
        let none = self.gpu.nothing.clone();
        self.run(step, &none, &b.buf, params, tiles(b.w, b.h));
    }

    /// Start a frame filled with a premultiplied colour.
    pub fn begin(&mut self, w: usize, h: usize, color: [f32; 4]) {
        self.tick += 1;
        (self.w, self.h) = (w, h);
        self.too_big = false;
        self.runs.clear();
        self.params.clear();
        // Pictures from the last frames stay; older ones only if they are
        // still around and there is room.
        let (tick, mut kept) = (self.tick, 0);
        self.uploads.sort_by_key(|u| std::cmp::Reverse(u.used));
        for u in std::mem::take(&mut self.uploads) {
            kept += u.buf.size();
            if u.used + 2 >= tick || (u.img.strong_count() > 0 && kept < KEEP) {
                self.uploads.push(u);
            } else {
                self.idle.push(u.buf);
            }
        }
        let extra = self.idle.len().saturating_sub(if TIGHT { 6 } else { 16 });
        self.idle.drain(..extra);
        let c = self.half(w, h);
        self.in_place(Step::Fill, &c, &[[w as f32, h as f32, 0.0, 0.0], color]);
        self.canvas = Some(c);
    }

    pub fn missing(&mut self) {
        let c = self.canvas.clone().unwrap();
        let p = [[c.w as f32, c.h as f32, 1.0, 0.0], [0.35, 0.05, 0.08, 1.0], [0.2, 0.03, 0.05, 1.0]];
        self.in_place(Step::Fill, &c, &p);
    }

    /// The picture as RGBA8 on the card.
    fn upload(&mut self, img: &Arc<Img>) -> wgpu::Buffer {
        if let Some(u) = self.uploads.iter_mut().find(|u| std::ptr::eq(u.img.as_ptr(), Arc::as_ptr(img))) {
            u.used = self.tick;
            return u.buf.clone();
        }
        let raw = self.take(img.px.len(), true);
        if !self.too_big {
            // Sizes must be a multiple of four.
            let (body, tail) = img.px.split_at(img.px.len() / 4 * 4);
            self.gpu.queue.write_buffer(&raw, 0, body);
            if !tail.is_empty() {
                let mut last = [0; 4];
                last[..tail.len()].copy_from_slice(tail);
                self.gpu.queue.write_buffer(&raw, body.len() as u64, &last);
            }
        }
        let buf = match img.yuv {
            None => raw,
            Some(matrix) => {
                let out = self.take(img.w * img.h * 4, false);
                let [ys, rv, gu, gv, bu] = yuv::factors(matrix).map(|v| v as f32);
                let p = [[img.w as f32, img.h as f32, 0.0, 0.0], [ys, rv, gu, gv], [bu, 0.0, 0.0, 0.0]];
                self.run(Step::YuvIn, &raw, &out, &p, tiles(img.w, img.h));
                self.spent.push(raw);
                out
            }
        };
        self.uploads.push(Upload { img: Arc::downgrade(img), buf: buf.clone(), used: self.tick });
        buf
    }

    /// Put a layer on the canvas. `blur` is a radius in project pixels.
    pub(super) fn layer(&mut self, src: &Src, fx: &[Effect], frame: f64, fx_unit: f32, blur: f32, q: &Quad) {
        let canvas = self.canvas.clone().unwrap();
        let mut grad = [[0.0; 4]; 2];
        let mut opaque = false;
        let work = blur > 0.0 || fx.iter().any(|e| e.enabled);
        // Kind, buffer and size of what is drawn.
        let (mut kind, mut buf, mut size) = match src {
            Src::Img(i) => {
                opaque = !i.alpha;
                (0.0, self.upload(i), (i.w, i.h))
            }
            Src::Solid(a, b) => {
                grad = [*a, *b].map(|c| c.map(|v| v as f32 / 255.0));
                (2.0, self.gpu.nothing.clone(), (canvas.w, canvas.h))
            }
            Src::Buf(_) => return,
        };
        let mut temp = None;
        if work {
            let b = self.half(size.0, size.1);
            let head = [size.0 as f32, size.1 as f32, 2.0, 0.0];
            if kind == 2.0 {
                self.in_place(Step::Fill, &b, &[head, grad[0], grad[1]]);
            } else {
                self.run(Step::Load, &buf, &b.buf, &[head], tiles(b.w, b.h));
            }
            for e in fx {
                self.effect(&b, e, frame, fx_unit);
            }
            if blur > 0.0 {
                self.blur(&b, blur * fx_unit);
            }
            (kind, buf, size, opaque) = (1.0, b.buf.clone(), (b.w, b.h), false);
            temp = Some(b);
        }
        let flag = |b: bool| if b { 1.0 } else { 0.0 };
        let (wipe, progress) = q.wipe.map_or((-1.0, 0.0), |(k, p)| {
            let k = match k {
                TransitionKind::WipeLeft => 0.0,
                TransitionKind::WipeRight => 1.0,
                TransitionKind::WipeUp => 2.0,
                TransitionKind::WipeDown => 3.0,
                TransitionKind::Iris => 4.0,
                _ => 5.0,
            };
            (k, p)
        });
        let [x0, x1, y0, y1] = q.area;
        let p = [
            [canvas.w as f32, canvas.h as f32, x0 as f32, y0 as f32],
            [x1 as f32, y1 as f32, kind, size.0 as f32],
            [size.1 as f32, flag(opaque), flag(q.flip_h), flag(q.flip_v)],
            [q.cx, q.cy, q.sn, q.cs],
            [q.ax, q.ay, q.dw, q.dh],
            [q.l, q.t, q.r, q.b],
            [q.opacity, q.blend as u32 as f32, flag(q.axis_aligned()), wipe],
            [progress, q.tint.1, 0.0, 0.0],
            [q.tint.0[0], q.tint.0[1], q.tint.0[2], 0.0],
            grad[0],
            grad[1],
        ];
        self.run(Step::Draw, &buf, &canvas.buf, &p, tiles(x1 - x0, y1 - y0));
        if let Some(b) = temp {
            self.give(b);
        }
    }

    pub fn adjust(&mut self, fx: &[Effect], frame: f64, unit: f32, opacity: f32) {
        if !fx.iter().any(|e| e.enabled) {
            return;
        }
        let canvas = self.canvas.clone().unwrap();
        let b = self.half(canvas.w, canvas.h);
        self.merge(4.0, &canvas, &b, [0.0; 4]);
        for e in fx {
            self.effect(&b, e, frame, unit);
        }
        self.merge(3.0, &b, &canvas, [opacity, 0.0, 0.0, 0.0]);
        self.give(b);
    }

    fn merge(&mut self, kind: f32, s: &Half, d: &Half, p: [f32; 4]) {
        self.run(Step::Merge, &s.buf, &d.buf, &[[d.w as f32, d.h as f32, kind, 0.0], p], tiles(d.w, d.h));
    }

    fn copy(&mut self, b: &Half) -> Half {
        let c = self.half(b.w, b.h);
        self.merge(0.0, b, &c, [0.0; 4]);
        c
    }

    fn pixel(&mut self, b: &Half, kind: u32, p: &[[f32; 4]]) {
        let mut all = vec![[b.w as f32, b.h as f32, kind as f32, 0.0]];
        all.extend(p);
        self.in_place(Step::Pixel, b, &all);
    }

    /// The same as `effects::apply`.
    fn effect(&mut self, b: &Half, e: &Effect, frame: f64, unit: f32) {
        if !e.enabled {
            return;
        }
        let v: Vec<f32> = e.params.iter().map(|p| p.at(frame)).collect();
        let pct = |i: usize| v[i] / 100.0;
        let on = |i: usize| if v[i] >= 0.5 { 1.0 } else { 0.0 };
        let (w, h) = (b.w as f32, b.h as f32);
        let kind = e.kind as u32;
        match e.kind {
            EffectKind::Color => {
                let c = ColorSetup::new(&v);
                let row = |r: [f32; 3]| [r[0], r[1], r[2], 0.0];
                let hue = if c.hue { 1.0 } else { 0.0 };
                self.pixel(b, kind, &[
                    row(c.gain),
                    [c.hi, c.sh, c.contrast, c.inv_gamma],
                    [c.sat, c.vib, hue, 0.0],
                    row(c.m[0]),
                    row(c.m[1]),
                    row(c.m[2]),
                ]);
            }
            EffectKind::Balance => {
                let row = |i: usize| [pct(i) * 0.4, pct(i + 1) * 0.4, pct(i + 2) * 0.4, 0.0];
                self.pixel(b, kind, &[row(0), row(3), row(6)]);
            }
            EffectKind::Lut => {
                let Some(l) = e.file.as_deref().and_then(effects::lut) else { return };
                let buf = self.lut(&l);
                let p = [
                    [w, h, kind as f32, 0.0],
                    [pct(0), l.n as f32, 0.0, 0.0],
                    [l.lo[0], l.lo[1], l.lo[2], 0.0],
                    [l.hi[0], l.hi[1], l.hi[2], 0.0],
                ];
                let none = self.gpu.nothing.clone();
                self.run_with(Step::Pixel, &none, &b.buf, &buf, &p, tiles(b.w, b.h));
            }
            EffectKind::BlackWhite | EffectKind::Sepia | EffectKind::Invert => {
                self.pixel(b, kind, &[[pct(0), 0.0, 0.0, 0.0]]);
            }
            EffectKind::Posterize => self.pixel(b, kind, &[[v[0].round().max(2.0) - 1.0, 0.0, 0.0, 0.0]]),
            EffectKind::ChromaKey => {
                let (k, dir) = effects::key_color(e.color);
                self.pixel(b, kind, &[[pct(0) * 0.6, pct(1) * 0.5 + 0.005, pct(2), 0.0], [k[0], k[1], dir[0], dir[1]]]);
            }
            EffectKind::LumaKey => self.pixel(b, kind, &[[pct(0), pct(1), on(2), 0.0]]),
            EffectKind::Mask => {
                let (rx, ry) = (w * pct(2) / 2.0, h * pct(3) / 2.0);
                let feather = (pct(5) * w.min(h) * 0.5).max(1.0);
                let ellipse = if pct(4) >= 0.995 { 1.0 } else { 0.0 };
                self.pixel(b, kind, &[
                    [w * (0.5 + pct(0) / 2.0), h * (0.5 + pct(1) / 2.0), rx, ry],
                    [feather, rx.min(ry) * pct(4), ellipse, on(6)],
                ]);
            }
            EffectKind::Vignette => self.pixel(b, kind, &[[pct(0), 0.3 + pct(1) * 0.9, pct(2), 0.0]]),
            EffectKind::Grain => {
                let seed = f32::from_bits(frame.max(0.0) as u32);
                self.pixel(b, kind, &[[pct(0) * 0.35, unit.max(0.25), seed, 0.0]]);
            }
            EffectKind::Blur => self.blur(b, v[0] * unit),
            EffectKind::Sharpen => {
                let soft = self.copy(b);
                self.blur(&soft, (v[1] * unit).max(0.4));
                self.merge(1.0, &soft, b, [pct(0), 0.0, 0.0, 0.0]);
                self.give(soft);
            }
            EffectKind::Glow => {
                let g = self.copy(b);
                self.pixel(&g, 22, &[[pct(2), 0.0, 0.0, 0.0]]);
                self.blur(&g, v[1] * unit);
                self.merge(2.0, &g, b, [pct(0), 0.0, 0.0, 0.0]);
                self.give(g);
            }
            EffectKind::Pixelate => {
                let n = (v[0] * unit).round().max(1.0) as usize;
                if n > 1 {
                    let t = self.half(b.w, b.h);
                    let groups = (b.w.div_ceil(n).div_ceil(8), b.h.div_ceil(8));
                    let p = [[w, h, n as f32, 0.0]];
                    self.run(Step::BlockRows, &b.buf, &t.buf, &p, groups);
                    self.run(Step::BlockFill, &t.buf, &b.buf, &p, groups);
                    self.give(t);
                }
            }
            EffectKind::RgbSplit => {
                let c = self.copy(b);
                self.merge(5.0, &c, b, [(v[0] * unit).round(), (v[1] * unit).round(), 0.0, 0.0]);
                self.give(c);
            }
            EffectKind::Mirror => self.pixel(b, kind, &[[on(0), 0.0, 0.0, 0.0]]),
        }
    }

    fn blur(&mut self, b: &Half, r: f32) {
        let Some(radius) = effects::box_radius(r) else { return };
        self.pixel(b, 20, &[]);
        let t = self.half(b.w, b.h);
        let whole = radius.floor();
        let shape = [whole, radius - whole, 1.0 / (2.0 * radius + 1.0), 0.0];
        let (w, h) = (b.w as f32, b.h as f32);
        let rows = ([w, 1.0, h, w], b.h.div_ceil(64));
        let columns = ([h, w, w, 1.0], b.w.div_ceil(64));
        // Six passes end where they began.
        for (i, (line, groups)) in [rows, rows, rows, columns, columns, columns].into_iter().enumerate() {
            let (s, d) = if i % 2 == 0 { (b, &t) } else { (&t, b) };
            self.run(Step::BoxBlur, &s.buf, &d.buf, &[line, shape], (groups, 1));
        }
        self.give(t);
        self.pixel(b, 21, &[]);
    }

    fn lut(&mut self, l: &Arc<Lut>) -> wgpu::Buffer {
        if let Some((_, b)) = self.luts.iter().find(|(k, _)| Arc::ptr_eq(k, l)) {
            return b.clone();
        }
        if self.luts.len() >= 8 {
            self.luts.remove(0);
        }
        let bytes: Vec<u8> = l.data.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        if bytes.len() as u64 > self.gpu.largest {
            self.too_big = true;
            return self.gpu.nothing.clone();
        }
        let b = self.create(bytes.len() as u64, STORAGE);
        self.gpu.queue.write_buffer(&b, 0, &bytes);
        self.luts.push((l.clone(), b.clone()));
        b
    }

    /// Send the recorded frame to the card. `None` if it can't be done there.
    pub fn finish(&mut self, want: Want, errors: [wgpu::ErrorScopeGuard; 2]) -> Option<Done> {
        let canvas = self.canvas.take().unwrap();
        let (w, h) = (canvas.w, canvas.h);
        // Rows of a texture copy must be a multiple of 256 bytes.
        let stride = if want == Want::Screen { w.next_multiple_of(64) } else { w };
        let bytes = self.take(stride * h * 4, false);
        let p = [[w as f32, h as f32, stride as f32, 0.0]];
        self.run(Step::Resolve, &canvas.buf, &bytes, &p, tiles(w, h));
        let (mut out, mut len) = (bytes.clone(), w * h * 4);
        if want == Want::Yuv {
            len = yuv::size(w, h);
            out = self.take(len, false);
            let words = len.div_ceil(4);
            let across = words.div_ceil(64).min(4096);
            let (k, [yr, yg, yb]) = yuv::output_factors();
            let p = [
                [w as f32, h as f32, words as f32, (across * 64) as f32],
                [yr as f32, yg as f32, yb as f32, 0.0],
                k,
            ];
            self.run(Step::YuvOut, &bytes, &out, &p, (across, words.div_ceil(across * 64)));
            self.free.push(bytes);
        }
        self.free.push(canvas.buf);
        let result = if self.too_big { None } else { Some(self.submit(want, &out, stride, len)) };
        self.runs.clear();
        self.free.push(out);
        self.idle.append(&mut self.free);
        self.idle.append(&mut self.spent);
        let mut failed = false;
        for e in errors.into_iter().rev() {
            if let Some(e) = pollster::block_on(e.pop()) {
                eprintln!("The graphics card failed: {e}");
                failed = true;
            }
        }
        if failed {
            BROKEN.store(true, Relaxed);
            return None;
        }
        result
    }

    fn submit(&mut self, want: Want, out: &wgpu::Buffer, stride: usize, len: usize) -> Done {
        let gpu = self.gpu;
        let need = self.params.len() as u64;
        if self.uniform.as_ref().is_none_or(|u| u.size() < need) {
            let usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
            self.uniform = Some(self.create(need.next_power_of_two(), usage));
        }
        let uniform = self.uniform.clone().unwrap();
        gpu.queue.write_buffer(&uniform, 0, &self.params);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for (i, r) in self.runs.iter().enumerate() {
                let entry = |binding, b| wgpu::BindGroupEntry { binding, resource: b };
                let window = wgpu::BufferBinding {
                    buffer: &uniform,
                    offset: 0,
                    size: std::num::NonZeroU64::new(PARAMS as u64),
                };
                let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &gpu.layout,
                    entries: &[
                        entry(0, wgpu::BindingResource::Buffer(window)),
                        entry(1, r.s.as_entire_binding()),
                        entry(2, r.d.as_entire_binding()),
                        entry(3, r.a.as_entire_binding()),
                    ],
                });
                pass.set_pipeline(&gpu.pipes[r.step as usize]);
                pass.set_bind_group(0, &group, &[(i * PARAMS) as u32]);
                pass.dispatch_workgroups(r.groups.0, r.groups.1, 1);
            }
        }
        if want == Want::Screen {
            let s = self.screen();
            let layout =
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride as u32 * 4), rows_per_image: None };
            enc.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo { buffer: out, layout },
                s.texture.as_image_copy(),
                s.texture.size(),
            );
            let index = gpu.queue.submit([enc.finish()]);
            // Keeps frames from piling up, and the time shown honest.
            let timeout = Some(std::time::Duration::from_secs(20));
            if gpu.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout }).is_err() {
                BROKEN.store(true, Relaxed);
            }
            return Done::Screen(s);
        }
        self.readbacks.extend(self.returned.1.try_iter());
        let size = (len as u64).next_multiple_of(4);
        self.readbacks.retain(|b| b.size() == size);
        let usage = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
        let buf = self.readbacks.pop().unwrap_or_else(|| self.create(size, usage));
        enc.copy_buffer_to_buffer(out, 0, &buf, 0, size);
        let index = gpu.queue.submit([enc.finish()]);
        let (tx, mapped) = crossbeam_channel::bounded(1);
        buf.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r.is_ok());
        });
        Done::Later(Readback { buf, len, index, mapped, back: self.returned.0.clone() })
    }

    /// A texture that is no longer on screen, or a new one.
    fn screen(&mut self) -> Arc<Screen> {
        let size = wgpu::Extent3d { width: self.w as u32, height: self.h as u32, depth_or_array_layers: 1 };
        self.screens.retain(|s| s.texture.size() == size);
        if let Some(s) = self.screens.iter().find(|s| Arc::strong_count(s) == 1) {
            return s.clone();
        }
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("preview"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let s = Arc::new(Screen { texture, view });
        self.screens.push(s.clone());
        s
    }
}

fn tiles(w: usize, h: usize) -> (usize, usize) {
    (w.div_ceil(8), h.div_ceil(8))
}
