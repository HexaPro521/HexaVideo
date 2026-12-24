//! Conversion between RGBA and planar YUV 4:2:0 (8 bit, studio range).
//! Pipes to and from ffmpeg carry YUV because it is less than half the data.

use crate::mem::BYTES;
use rayon::prelude::*;

fn weights(matrix: &str) -> (f32, f32) {
    match matrix {
        "bt601" => (0.299, 0.114),
        "bt2020" => (0.2627, 0.0593),
        _ => (0.2126, 0.0722),
    }
}

/// Bytes in a frame. Both sides must be even.
pub fn size(w: usize, h: usize) -> usize {
    w * h * 3 / 2
}

/// 16.16 fixed point: luma, red from V, green from U and V, blue from U.
pub fn factors(matrix: &str) -> [i32; 5] {
    let (kr, kb) = weights(matrix);
    let kg = 1.0 - kr - kb;
    let c = 255.0 / 224.0 * 2.0;
    [
        255.0 / 219.0,
        c * (1.0 - kr),
        c * (1.0 - kb) * kb / kg,
        c * (1.0 - kr) * kr / kg,
        c * (1.0 - kb),
    ]
    .map(fixed)
}

fn fixed(v: f32) -> i32 {
    (v * 65536.0).round() as i32
}

/// BT.709 weights with the chroma range, and those of luma in fixed point.
pub fn output_factors() -> ([f32; 4], [i32; 3]) {
    let (kr, kb) = weights("bt709");
    let k = [kr, 1.0 - kr - kb, kb];
    ([k[0], k[1], k[2], 224.0 / 255.0], k.map(|v| fixed(v * 219.0 / 255.0)))
}

pub fn to_rgba(yuv: &[u8], w: usize, h: usize, matrix: &str) -> Vec<u8> {
    let [ys, rv, gu, gv, bu] = factors(matrix);
    let (cw, ch) = (w / 2, h / 2);
    let (y_plane, rest) = yuv.split_at(w * h);
    let (u_plane, v_plane) = rest.split_at(cw * ch);
    let mut out = BYTES.take(w * h * 4);
    out.par_chunks_mut(w * 4).enumerate().for_each_init(
        || (vec![0i32; cw + 1], vec![0i32; cw + 1]),
        |(u, v), (y, row)| {
            // Chroma rows sit between pairs of luma rows: blend 3:1.
            let near = y / 2;
            let far = if y % 2 == 0 { near.saturating_sub(1) } else { (near + 1).min(ch - 1) };
            for (dst, plane) in [(&mut *u, u_plane), (&mut *v, v_plane)] {
                let (a, b) = (&plane[near * cw..][..cw], &plane[far * cw..][..cw]);
                for ((d, a), b) in dst.iter_mut().zip(a).zip(b) {
                    *d = *a as i32 * 3 + *b as i32 - 512;
                }
                dst[cw] = dst[cw - 1];
            }
            let line = &y_plane[y * w..][..w];
            for (x, (px, l)) in row.chunks_exact_mut(4).zip(line).enumerate() {
                let i = x / 2;
                // Horizontally, even pixels share the chroma position.
                let (cu, cv) = if x % 2 == 0 { (u[i] * 2, v[i] * 2) } else { (u[i] + u[i + 1], v[i] + v[i + 1]) };
                let l = (*l as i32 - 16) * ys + 32768;
                let clip = |v: i32| (v >> 16).clamp(0, 255) as u8;
                px[0] = clip(l + (rv >> 3) * cv);
                px[1] = clip(l - (gu >> 3) * cu - (gv >> 3) * cv);
                px[2] = clip(l + (bu >> 3) * cu);
                px[3] = 255;
            }
        },
    );
    out
}

/// BT.709 output for the encoders.
pub fn from_rgba(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let ([kr, kg, kb, k], [yr, yg, yb]) = output_factors();
    let (cw, ch) = (w / 2, h / 2);
    let mut out = BYTES.take(size(w, h));
    let (y_plane, rest) = out.split_at_mut(w * h);
    let (u_plane, v_plane) = rest.split_at_mut(cw * ch);
    y_plane.par_chunks_mut(w).zip(rgba.par_chunks(w * 4)).for_each(|(o, r)| {
        for (o, p) in o.iter_mut().zip(r.chunks_exact(4)) {
            *o = ((p[0] as i32 * yr + p[1] as i32 * yg + p[2] as i32 * yb + 32768) >> 16) as u8 + 16;
        }
    });
    u_plane.par_chunks_mut(cw).zip(v_plane.par_chunks_mut(cw)).enumerate().for_each(|(cy, (u, v))| {
        let rows = [&rgba[cy * 2 * w * 4..][..w * 4], &rgba[(cy * 2 + 1) * w * 4..][..w * 4]];
        for cx in 0..cw {
            // 1-2-1 across, centred on the even pixel, averaged over two rows.
            let x = cx * 2;
            let mut s = [0i32; 3];
            for r in rows {
                for (x, m) in [(x.saturating_sub(1), 1), (x, 2), (x + 1, 1)] {
                    (0..3).for_each(|c| s[c] += r[x * 4 + c] as i32 * m);
                }
            }
            let [r, g, b] = s.map(|v| v as f32 / 8.0);
            let l = kr * r + kg * g + kb * b;
            u[cx] = ((b - l) / (2.0 * (1.0 - kb)) * k + 128.5) as u8;
            v[cx] = ((r - l) / (2.0 * (1.0 - kr)) * k + 128.5) as u8;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let (w, h) = (64, 32);
        // Slow gradients survive chroma subsampling almost unchanged.
        let src: Vec<u8> =
            (0..w * h).flat_map(|i| [(i % w * 4) as u8, (i / w * 8) as u8, (255 - i % w * 4) as u8, 255]).collect();
        let back = to_rgba(&from_rgba(&src, w, h), w, h, "bt709");
        for (i, (a, b)) in src.iter().zip(&back).enumerate() {
            // The last column has no chroma sample to its right.
            let tolerance = if i / 4 % w == w - 1 { 9 } else { 6 };
            assert!((*a as i32 - *b as i32).abs() <= tolerance, "byte {i}: {a} vs {b}");
        }
        let grey = |v: u8| to_rgba(&from_rgba(&[v, v, v, 255].repeat(4), 2, 2), 2, 2, "bt709")[0];
        assert_eq!((grey(0), grey(255)), (0, 255));
    }
}
