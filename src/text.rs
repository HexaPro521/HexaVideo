//! Title rendering: shaping with cosmic-text, then outline, shadow and box.

use crate::decode::Img;
use crate::effects::{Buf, blur};
use crate::model::*;
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight, Wrap};
use std::collections::BTreeSet;
use std::sync::Arc;

pub struct TextRenderer {
    fonts: FontSystem,
    swash: SwashCache,
    cache: Vec<(TextProps, u32, f32, Arc<Img>)>,
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self { fonts: font_system(), swash: SwashCache::new(), cache: vec![] }
    }
}

/// Fonts that ship with the app, so titles look the same on every platform.
macro_rules! bundled {
    ($($f:literal)*) => { [$(include_bytes!(concat!("../assets/fonts/", $f, ".ttf")) as &[u8]),*] };
}
const BUNDLED: [&[u8]; 10] = bundled!(
    "Poppins-Regular" "Poppins-Bold" "Poppins-Italic" "Poppins-BoldItalic" "Anton-Regular" "BebasNeue-Regular"
    "AbrilFatface-Regular" "Pacifico-Regular" "PermanentMarker-Regular" "SpaceMono-Regular"
);

fn font_system() -> FontSystem {
    #[cfg(not(target_arch = "wasm32"))]
    let mut fs = FontSystem::new();
    #[cfg(target_arch = "wasm32")]
    let mut fs = FontSystem::new_with_locale_and_db("en-US".into(), Default::default());
    for f in BUNDLED {
        fs.db_mut().load_font_data(f.to_vec());
    }
    if cfg!(target_arch = "wasm32") {
        fs.db_mut().set_sans_serif_family("Poppins");
    }
    fs
}

/// Font families installed on this machine.
pub fn families() -> Vec<String> {
    let mut fs = font_system();
    let s: BTreeSet<String> = fs
        .db_mut()
        .faces()
        .filter_map(|f| f.families.first().map(|n| n.0.clone()))
        .filter(|n| !n.starts_with('.') && !n.starts_with('@'))
        .collect();
    s.into_iter().collect()
}

impl TextRenderer {
    /// Render at `scale` output pixels per project pixel. `reveal` is 0..=1.
    pub fn render(&mut self, t: &TextProps, frame_w: u32, scale: f32, reveal: f32) -> Arc<Img> {
        let mut key = t.clone();
        key.reveal = reveal.into();
        if let Some(i) = self.cache.iter().position(|c| c.0 == key && c.1 == frame_w && c.2 == scale) {
            let hit = self.cache.remove(i);
            let img = hit.3.clone();
            self.cache.push(hit);
            return img;
        }
        let img = Arc::new(self.draw(t, frame_w, scale, reveal));
        if self.cache.len() >= 32 {
            self.cache.remove(0);
        }
        self.cache.push((key, frame_w, scale, img.clone()));
        img
    }

    fn draw(&mut self, t: &TextProps, frame_w: u32, scale: f32, reveal: f32) -> Img {
        let size = (t.size * scale).max(1.0);
        let wrap = (frame_w as f32 * t.wrap / 100.0 * scale).max(size);
        let mut buf = Buffer::new(&mut self.fonts, Metrics::new(size, size * t.line_height.max(0.2)));
        buf.set_wrap(Wrap::WordOrGlyph);
        buf.set_size(Some(wrap), None);
        let attrs = Attrs::new()
            .family(Family::Name(&t.font))
            .weight(if t.bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if t.italic { Style::Italic } else { Style::Normal })
            .letter_spacing(t.letter_spacing / t.size.max(1.0));
        let align = match t.align {
            Align::Left => cosmic_text::Align::Left,
            Align::Center => cosmic_text::Align::Center,
            Align::Right => cosmic_text::Align::Right,
        };
        buf.set_text(&t.text, &attrs, Shaping::Advanced, Some(align));
        buf.shape_until_scroll(&mut self.fonts, false);

        // Bounds of the laid out text, independent of how much is revealed.
        let (mut x0, mut x1, mut y1) = (f32::MAX, f32::MIN, size);
        let mut total = 0;
        for r in buf.layout_runs() {
            for g in r.glyphs {
                x0 = x0.min(g.x);
                x1 = x1.max(g.x + g.w);
            }
            total += r.glyphs.len();
            y1 = y1.max(r.line_top + r.line_height);
        }
        if x1 < x0 {
            (x0, x1) = (0.0, size);
        }
        let outline = t.outline.max(0.0) * scale;
        let shadow_reach = if t.shadow {
            t.shadow_blur * 1.5 + t.shadow_offset[0].abs().max(t.shadow_offset[1].abs())
        } else {
            0.0
        };
        let bg_pad = if t.background { t.background_pad.max(0.0) * scale } else { 0.0 };
        // Extra room for italics and swashes that leave their advance box.
        let pad = (bg_pad.max(outline + shadow_reach * scale + size * 0.25)).ceil() + 2.0;
        let w = ((x1 - x0 + 2.0 * pad).ceil() as usize).clamp(2, 8192);
        let h = ((y1 + 2.0 * pad).ceil() as usize).clamp(2, 8192);

        let shown = (total as f32 * reveal.clamp(0.0, 1.0)).round() as usize;
        let mut fill = vec![[0f32; 4]; w * h];
        let base = Color::rgba(t.color[0], t.color[1], t.color[2], 255);
        let mut n = 0;
        for run in buf.layout_runs() {
            for g in run.glyphs {
                n += 1;
                if n > shown {
                    break;
                }
                let p = g.physical((pad - x0, pad + run.line_y), 1.0);
                self.swash.with_pixels(&mut self.fonts, p.cache_key, base, |dx, dy, c| {
                    let (x, y) = (p.x + dx, p.y + dy);
                    if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                        let a = c.a() as f32 / 255.0;
                        let src = [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0].map(|v| v * a);
                        over(&mut fill[y as usize * w + x as usize], src);
                    }
                });
            }
        }

        let mut out = vec![[0f32; 4]; w * h];
        if t.background && shown > 0 {
            let c = col(t.background_color);
            let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
            let (hx, hy) = ((x1 - x0) / 2.0 + bg_pad, y1 / 2.0 + bg_pad);
            let r = (t.background_radius * scale).clamp(0.0, hx.min(hy));
            for (i, p) in out.iter_mut().enumerate() {
                let qx = ((i % w) as f32 + 0.5 - cx).abs() - hx + r;
                let qy = ((i / w) as f32 + 0.5 - cy).abs() - hy + r;
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
                over(p, c.map(|v| v * (0.5 - d).clamp(0.0, 1.0)));
            }
        }
        let shape: Vec<f32> =
            if outline > 0.05 { dilate(&fill, w, h, outline) } else { fill.iter().map(|p| p[3]).collect() };
        if t.shadow {
            let c = col(t.shadow_color);
            shadow(&mut out, &shape, w, h, c, t.shadow_offset.map(|v| v * scale), t.shadow_blur * scale);
        }
        if outline > 0.05 {
            let c = col(t.outline_color);
            out.iter_mut().zip(&shape).for_each(|(p, a)| over(p, c.map(|v| v * a)));
        }
        let ta = t.color[3] as f32 / 255.0;
        out.iter_mut().zip(&fill).for_each(|(p, f)| over(p, f.map(|v| v * ta)));

        finish(out, w, h)
    }

    /// The letters of a text one by one, to be set along a path. `size` is in project pixels.
    pub fn letters(&mut self, t: &TextProps, size: f32, scale: f32) -> Vec<crate::path::Sprite> {
        let px = (size * scale).max(1.0);
        let mut buf = Buffer::new(&mut self.fonts, Metrics::new(px, px * 1.2));
        buf.set_wrap(Wrap::None);
        buf.set_size(None, None);
        let attrs = Attrs::new()
            .family(Family::Name(&t.font))
            .weight(if t.bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if t.italic { Style::Italic } else { Style::Normal })
            .letter_spacing(t.letter_spacing / t.size.max(1.0));
        buf.set_text(&t.text.replace('\n', " "), &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.fonts, false);
        let glyphs: Vec<_> = buf.layout_runs().flat_map(|r| r.glyphs.iter().cloned().collect::<Vec<_>>()).collect();
        let long = glyphs.iter().map(|g| g.x + g.w).fold(0.0, f32::max);
        let outline = (t.outline / t.size.max(1.0) * px).max(0.0);
        let base = Color::rgba(t.color[0], t.color[1], t.color[2], 255);
        let mut out = vec![];
        for g in glyphs {
            let p = g.physical((0.0, 0.0), 1.0);
            let mut dots = vec![];
            self.swash.with_pixels(&mut self.fonts, p.cache_key, base, |x, y, c| {
                if c.a() > 0 {
                    dots.push((p.x + x, p.y + y, c));
                }
            });
            let pad = outline.ceil() as i32 + 1;
            let (Some(x0), Some(x1)) = (dots.iter().map(|d| d.0).min(), dots.iter().map(|d| d.0).max()) else { continue };
            let (y0, y1) = (dots.iter().map(|d| d.1).min().unwrap(), dots.iter().map(|d| d.1).max().unwrap());
            let (w, h) = ((x1 - x0 + 1 + 2 * pad) as usize, (y1 - y0 + 1 + 2 * pad) as usize);
            let mut fill = vec![[0f32; 4]; w * h];
            for (x, y, c) in dots {
                let a = c.a() as f32 / 255.0;
                let src = [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0].map(|v| v * a);
                over(&mut fill[(y - y0 + pad) as usize * w + (x - x0 + pad) as usize], src);
            }
            let mut all = vec![[0f32; 4]; w * h];
            if outline > 0.05 {
                let c = col(t.outline_color);
                all.iter_mut().zip(dilate(&fill, w, h, outline)).for_each(|(p, a)| over(p, c.map(|v| v * a)));
            }
            let a = t.color[3] as f32 / 255.0;
            all.iter_mut().zip(&fill).for_each(|(p, f)| over(p, f.map(|v| v * a)));
            let Some(mut m) = tiny_skia::Pixmap::new(w as u32, h as u32) else { continue };
            for (o, p) in m.data_mut().chunks_exact_mut(4).zip(&all) {
                let a = (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                (0..3).for_each(|i| o[i] = ((p[i].clamp(0.0, 1.0) * 255.0 + 0.5) as u8).min(a));
                o[3] = a;
            }
            let mid = g.x + g.w / 2.0;
            let off = [(x0 - pad) as f32 + w as f32 / 2.0 - mid, (y0 - pad) as f32 + h as f32 / 2.0];
            out.push(crate::path::Sprite {
                img: Arc::new(m),
                k: scale,
                off: off.map(|v| v / scale),
                along: Some((mid / scale, long / scale)),
            });
        }
        out
    }
}

/// Lay a blurred copy of the coverage under everything drawn later.
pub(crate) fn shadow(out: &mut [[f32; 4]], cover: &[f32], w: usize, h: usize, c: [f32; 4], offset: [f32; 2], soft: f32) {
    let mut b = Buf { w, h, px: cover.iter().map(|a| [0.0, 0.0, 0.0, *a]).collect() };
    blur(&mut b, soft);
    let (dx, dy) = (offset[0].round() as i64, offset[1].round() as i64);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let (sx, sy) = (x - dx, y - dy);
            if sx >= 0 && sy >= 0 && sx < w as i64 && sy < h as i64 {
                let a = b.px[(sy * w as i64 + sx) as usize][3];
                over(&mut out[(y * w as i64 + x) as usize], c.map(|v| v * a));
            }
        }
    }
}

/// Premultiplied colours to a picture.
pub(crate) fn finish(out: Vec<[f32; 4]>, w: usize, h: usize) -> Img {
    let mut px = Vec::with_capacity(w * h * 4);
    for p in out {
        let a = p[3].max(1e-6);
        px.extend([p[0] / a, p[1] / a, p[2] / a, p[3]].map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8));
    }
    Img { w, h, px, alpha: true, yuv: None }
}

/// Premultiplied colour.
pub(crate) fn col(c: [u8; 4]) -> [f32; 4] {
    let a = c[3] as f32 / 255.0;
    [c[0] as f32 / 255.0 * a, c[1] as f32 / 255.0 * a, c[2] as f32 / 255.0 * a, a]
}

pub(crate) fn over(d: &mut [f32; 4], s: [f32; 4]) {
    (0..4).for_each(|c| d[c] = s[c] + d[c] * (1.0 - s[3]));
}

/// Grow the coverage mask by `r` pixels with an anti-aliased round edge.
fn dilate(src: &[[f32; 4]], w: usize, h: usize, r: f32) -> Vec<f32> {
    use rayon::prelude::*;
    let n = r.ceil() as i64;
    let mut kernel = vec![];
    for dy in -n..=n {
        for dx in -n..=n {
            let k = (r + 0.5 - ((dx * dx + dy * dy) as f32).sqrt()).clamp(0.0, 1.0);
            // Interior points are covered by the rim, so only keep a ring and the centre.
            if k > 0.0 && (((dx * dx + dy * dy) as f32).sqrt() > r - 2.0 || (dx % 3 == 0 && dy % 3 == 0)) {
                kernel.push((dx, dy, k));
            }
        }
    }
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (dx, dy, k) in &kernel {
            let sy = y as i64 + dy;
            if sy < 0 || sy >= h as i64 {
                continue;
            }
            let line = &src[sy as usize * w..][..w];
            let (a, b) = ((-dx).max(0) as usize, (w as i64 - dx).clamp(0, w as i64) as usize);
            for x in a..b {
                let v = line[(x as i64 + dx) as usize][3] * k;
                if v > row[x] {
                    row[x] = v;
                }
            }
        }
    });
    out
}
