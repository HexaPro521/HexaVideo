// The compositor's arithmetic, matching the CPU version in compose.rs,
// effects.rs and yuv.rs. Pictures live in storage buffers: "half" ones hold
// four 16-bit floats per pixel, "bytes" ones hold RGBA8.

@group(0) @binding(0) var<uniform> P: array<vec4f, 16>;
@group(0) @binding(1) var<storage, read> S: array<u32>;
@group(0) @binding(2) var<storage, read_write> D: array<u32>;
@group(0) @binding(3) var<storage, read> A: array<u32>;

fn src(i: u32) -> vec4f { return vec4f(unpack2x16float(S[2u * i]), unpack2x16float(S[2u * i + 1u])); }
fn dst(i: u32) -> vec4f { return vec4f(unpack2x16float(D[2u * i]), unpack2x16float(D[2u * i + 1u])); }
fn put(i: u32, v: vec4f) {
    D[2u * i] = pack2x16float(v.xy);
    D[2u * i + 1u] = pack2x16float(v.zw);
}
fn luma(c: vec3f) -> f32 { return dot(c, vec3f(0.2126, 0.7152, 0.0722)); }
fn smooth_(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / max(b - a, 1e-5), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// P0: width, height, kind. P1, P2: colours.
@compute @workgroup_size(8, 8)
fn fill(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    let h = u32(P[0].y);
    if g.x >= w || g.y >= h { return; }
    var c = P[1];
    if P[0].z == 1.0 {
        if ((g.x + g.y) / 16u) % 2u == 1u { c = P[2]; }
    } else if P[0].z == 2.0 {
        c = P[1] + (P[2] - P[1]) * ((f32(g.y) + 0.5) / P[0].y);
    }
    put(g.y * w + g.x, c);
}

// Bytes to half.
@compute @workgroup_size(8, 8)
fn load(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    if g.x >= w || g.y >= u32(P[0].y) { return; }
    let i = g.y * w + g.x;
    put(i, unpack4x8unorm(S[i]));
}

fn byte(i: u32) -> i32 { return i32((S[i >> 2u] >> ((i & 3u) * 8u)) & 255u); }

// Planar YUV to bytes. P1: ys, rv, gu, gv. P2: bu.
@compute @workgroup_size(8, 8)
fn yuv_in(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    let h = u32(P[0].y);
    if g.x >= w || g.y >= h { return; }
    let cw = w / 2u;
    let ch = h / 2u;
    let near = g.y / 2u;
    var far = min(near + 1u, ch - 1u);
    if g.y % 2u == 0u { far = max(near, 1u) - 1u; }
    let i = g.x / 2u;
    var j = i;
    if g.x % 2u == 1u { j = min(i + 1u, cw - 1u); }
    let u = w * h;
    let v = u + cw * ch;
    let a = near * cw;
    let b = far * cw;
    let cu = 3 * (byte(u + a + i) + byte(u + a + j)) + byte(u + b + i) + byte(u + b + j) - 1024;
    let cv = 3 * (byte(v + a + i) + byte(v + a + j)) + byte(v + b + i) + byte(v + b + j) - 1024;
    let k = vec4i(P[1]);
    let l = (byte(g.y * w + g.x) - 16) * k.x + 32768;
    let r = clamp((l + (k.y >> 3u) * cv) >> 16u, 0, 255);
    let gr = clamp((l - (k.z >> 3u) * cu - (k.w >> 3u) * cv) >> 16u, 0, 255);
    let bl = clamp((l + (i32(P[2].x) >> 3u) * cu) >> 16u, 0, 255);
    D[g.y * w + g.x] = u32(r) | (u32(gr) << 8u) | (u32(bl) << 16u) | 0xff000000u;
}

// One source pixel, premultiplied.
fn texel(x: u32, y: u32) -> vec4f {
    let i = y * u32(P[1].w) + x;
    var c: vec4f;
    if P[1].z == 1.0 { c = src(i); } else { c = unpack4x8unorm(S[i]); }
    if P[2].y == 1.0 { return vec4f(c.rgb, 1.0); }
    return vec4f(c.rgb * c.a, c.a);
}

fn sample(uv: vec2f) -> vec4f {
    if P[1].z == 2.0 {
        let c = P[9] + (P[10] - P[9]) * clamp(uv.y, 0.0, 1.0);
        return vec4f(c.rgb * c.a, c.a);
    }
    let last = vec2f(P[1].w, P[2].x) - 1.0;
    let q = clamp(uv * vec2f(P[1].w, P[2].x) - 0.5, vec2f(0.0), last);
    let a = vec2u(q);
    let b = min(a + 1u, vec2u(last));
    let f = q - vec2f(a);
    if P[1].z == 0.0 && f.x < 0.002 && f.y < 0.002 { return texel(a.x, a.y); }
    let t = mix(texel(a.x, a.y), texel(b.x, a.y), f.x);
    let m = mix(texel(a.x, b.y), texel(b.x, b.y), f.x);
    return mix(t, m, f.y);
}

// Coverage of the incoming clip of a transition.
fn wipe(kind: u32, p: f32, x: f32, y: f32, aspect: f32) -> f32 {
    var d: f32;
    switch kind {
        case 0u: { d = 1.0 - x; }
        case 1u: { d = x; }
        case 2u: { d = 1.0 - y; }
        case 3u: { d = y; }
        case 4u: { d = length(vec2f((x * 2.0 - 1.0) * aspect, y * 2.0 - 1.0)) / sqrt(aspect * aspect + 1.0); }
        default: {
            d = atan2((x - 0.5) * aspect, 0.5 - y) / 6.283185307;
            if d < 0.0 { d += 1.0; }
        }
    }
    return clamp((p * 1.02 - d) / 0.02, 0.0, 1.0);
}

fn hard(a: f32, b: f32) -> f32 {
    if a <= 0.5 { return 2.0 * a * b; }
    return 1.0 - 2.0 * (1.0 - a) * (1.0 - b);
}

fn blend(mode: u32, cs: f32, cb: f32) -> f32 {
    switch mode {
        case 1u: { return min(cs + cb, 1.0); }
        case 2u: { return cs * cb; }
        case 3u: { return cs + cb - cs * cb; }
        case 4u: { return hard(cb, cs); }
        case 5u: {
            if cs <= 0.5 { return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb); }
            var q = sqrt(max(cb, 0.0));
            if cb <= 0.25 { q = ((16.0 * cb - 12.0) * cb + 4.0) * cb; }
            return cb + (2.0 * cs - 1.0) * (q - cb);
        }
        case 6u: { return hard(cs, cb); }
        case 7u: { return min(cs, cb); }
        case 8u: { return max(cs, cb); }
        case 9u: { return abs(cs - cb); }
        case 10u: {
            if cb <= 0.001 { return 0.0; }
            return min(cb / max(1.0 - cs, 1e-5), 1.0);
        }
        case 11u: {
            if cb >= 0.999 { return 1.0; }
            return 1.0 - min((1.0 - cb) / max(cs, 1e-5), 1.0);
        }
        default: { return cs; }
    }
}

// Place a picture on the canvas.
// P0: canvas size, first pixel. P1: end pixel, source kind (0 bytes, 1 half,
// 2 gradient) and width. P2: source height, opaque, flips. P3: centre, sin, cos.
// P4: anchor, size. P5: edges. P6: opacity, blend, axis aligned, wipe kind
// or -1. P7: wipe progress, tint amount. P8: tint. P9, P10: gradient.
@compute @workgroup_size(8, 8)
fn draw(@builtin(global_invocation_id) g: vec3u) {
    let x = g.x + u32(P[0].z);
    let y = g.y + u32(P[0].w);
    if x >= u32(P[1].x) || y >= u32(P[1].y) { return; }
    let px = f32(x) + 0.5 - P[3].x;
    let py = f32(y) + 0.5 - P[3].y;
    let sn = P[3].z;
    let cs = P[3].w;
    let qx = px * cs + py * sn + P[4].x;
    let qy = -px * sn + py * cs + P[4].y;
    let edge = min(min(qx - P[5].x, P[5].z - qx), min(qy - P[5].y, P[5].w - qy));
    var cov = clamp(edge + 0.5, 0.0, 1.0);
    if P[6].z == 1.0 && edge > 0.499 { cov = 1.0; }
    if cov <= 0.0 { return; }
    if P[6].w >= 0.0 {
        let size = P[0].xy;
        cov *= wipe(u32(P[6].w), P[7].x, (f32(x) + 0.5) / size.x, (f32(y) + 0.5) / size.y, size.x / size.y);
    }
    var uv = vec2f(qx / P[4].z + 0.5, qy / P[4].w + 0.5);
    if P[2].z == 1.0 { uv.x = 1.0 - uv.x; }
    if P[2].w == 1.0 { uv.y = 1.0 - uv.y; }
    var s = sample(uv);
    s = vec4f(s.rgb + (P[8].rgb * s.a - s.rgb) * P[7].y, s.a) * (cov * P[6].x);
    let i = y * u32(P[0].x) + x;
    let d = dst(i);
    let mode = u32(P[6].y);
    if mode == 0u {
        put(i, s + d * (1.0 - s.a));
        return;
    }
    if s.a <= 0.0 { return; }
    let c = s.rgb / s.a;
    var b = vec3f(0.0);
    if d.a > 0.0 { b = d.rgb / d.a; }
    let m = vec3f(blend(mode, c.r, b.r), blend(mode, c.g, b.g), blend(mode, c.b, b.b));
    put(i, vec4f(s.rgb * (1.0 - d.a) + d.rgb * (1.0 - s.a) + s.a * d.a * m, s.a + d.a * (1.0 - s.a)));
}

fn cbcr(c: vec3f) -> vec2f {
    return vec2f(-0.1146 * c.r - 0.3854 * c.g + 0.5 * c.b, 0.5 * c.r - 0.4542 * c.g - 0.0458 * c.b);
}

fn lut_at(i: vec3u, n: u32) -> vec3f {
    let o = (i.x + n * (i.y + n * i.z)) * 3u;
    return vec3f(bitcast<f32>(A[o]), bitcast<f32>(A[o + 1u]), bitcast<f32>(A[o + 2u]));
}

fn lut(c: vec3f, n: u32, lo: vec3f, hi: vec3f) -> vec3f {
    let q = clamp((c - lo) / max(hi - lo, vec3f(1e-6)), vec3f(0.0), vec3f(1.0)) * f32(n - 1u);
    let i = min(vec3u(q), vec3u(n - 2u));
    let f = q - vec3f(i);
    var o = vec3f(0.0);
    for (var k = 0u; k < 8u; k++) {
        let b = vec3u(k & 1u, (k >> 1u) & 1u, k >> 2u);
        let w = mix(1.0 - f, f, vec3f(b));
        o += lut_at(i + b, n) * (w.x * w.y * w.z);
    }
    return o;
}

// Effects that need nothing but the pixel itself, in place. P0: size, kind.
@compute @workgroup_size(8, 8)
fn pixel(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    let h = u32(P[0].y);
    if g.x >= w || g.y >= h { return; }
    let i = g.y * w + g.x;
    let at = vec2f(g.xy) + 0.5;
    var p = dst(i);
    var c = p.rgb;
    switch u32(P[0].z) {
        case 0u: { // Colour. P1: gain. P2: highlights, shadows, contrast, 1/gamma. P3: saturation, vibrance, hue. P4..6: hue matrix.
            c *= P[1].rgb;
            if P[2].x != 0.0 || P[2].y != 0.0 {
                let l = clamp(luma(c), 0.0, 1.0);
                c *= 1.0 + P[2].x * smooth_(0.4, 1.0, l) + P[2].y * (1.0 - smooth_(0.0, 0.6, l));
            }
            c = (c - 0.5) * P[2].z + 0.5;
            if P[2].w != 1.0 { c = pow(max(c, vec3f(0.0)), vec3f(P[2].w)); }
            if P[3].z != 0.0 { c = vec3f(dot(P[4].xyz, c), dot(P[5].xyz, c), dot(P[6].xyz, c)); }
            let l = luma(c);
            let spread = max(max(c.r, c.g), c.b) - min(min(c.r, c.g), c.b);
            let k = P[3].x * (1.0 + P[3].y * (1.0 - clamp(spread, 0.0, 1.0)));
            c = clamp(l + (c - l) * k, vec3f(0.0), vec3f(1.0));
        }
        case 1u: { // Balance. P1: shadows. P2: midtones. P3: highlights.
            let l = clamp(luma(c), 0.0, 1.0);
            let sh = (1.0 - l) * (1.0 - l);
            let hi = l * l;
            c = clamp(c + P[1].rgb * sh + P[2].rgb * (1.0 - sh - hi) + P[3].rgb * hi, vec3f(0.0), vec3f(1.0));
        }
        case 2u: { c = mix(c, lut(c, u32(P[1].y), P[2].xyz, P[3].xyz), P[1].x); }
        case 3u: { c = mix(c, vec3f(luma(c)), P[1].x); }
        case 4u: {
            let l = luma(c);
            c = mix(c, min(vec3f(l * 1.08 + 0.04, l * 0.93, l * 0.72), vec3f(1.0)), P[1].x);
        }
        case 5u: { c = mix(c, 1.0 - c, P[1].x); }
        case 6u: { c = floor(c * P[1].x + 0.5) / P[1].x; }
        case 7u: { // Chroma key. P1: tolerance, softness, spill. P2: key, its direction.
            let q = cbcr(c);
            p.a *= smooth_(P[1].x, P[1].x + P[1].y, length(q - P[2].xy));
            let along = max(dot(q, P[2].zw), 0.0) * P[1].z;
            if along > 0.0 {
                let k = P[2].zw * along;
                c = clamp(c + vec3f(-1.5748 * k.y, 0.1873 * k.x + 0.4681 * k.y, -1.8556 * k.x), vec3f(0.0), vec3f(1.0));
            }
        }
        case 8u: {
            var l = luma(c);
            if P[1].z == 1.0 { l = 1.0 - l; }
            p.a *= smooth_(P[1].x - 0.001, P[1].x + P[1].y, l);
        }
        case 9u: { // Mask. P1: centre, radii. P2: feather, corner, ellipse, invert.
            let e = abs(at - P[1].xy);
            let r = P[1].zw;
            var d: f32;
            if P[2].z == 1.0 {
                d = (length(e / max(r, vec2f(1e-3))) - 1.0) * min(r.x, r.y);
            } else {
                let q = e - r + P[2].y;
                d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - P[2].y;
            }
            let a = 1.0 - smooth_(-P[2].x, 0.0, d);
            if P[2].w == 1.0 { p.a *= 1.0 - a; } else { p.a *= a; }
        }
        case 10u: {
            let k = smooth_(P[1].y, P[1].y + P[1].z, length(at / P[0].xy * 2.0 - 1.0)) * P[1].x;
            if k >= 0.0 { c *= 1.0 - k; } else { c = mix(c, vec3f(1.0), -k); }
        }
        case 11u: {
            let cell = vec2u(vec2f(g.xy) / P[1].y);
            var n = (cell.x * 0x9E3779B1u) ^ (cell.y * 0x85EBCA77u) ^ (bitcast<u32>(P[1].z) * 0xC2B2AE3Du);
            n = (n ^ (n >> 15u)) * 0x2C1B3C6Du;
            n = (n ^ (n >> 12u)) * 0x297A2D39u;
            n ^= n >> 15u;
            c = clamp(c + (f32(n) / 4294967296.0 - 0.5) * P[1].x, vec3f(0.0), vec3f(1.0));
        }
        case 17u: { // Mirror: only the far half is written, only the near half read.
            var x = g.x;
            var y = g.y;
            if P[1].x == 1.0 {
                if y < h - h / 2u { return; }
                y = h - 1u - y;
            } else {
                if x < w - w / 2u { return; }
                x = w - 1u - x;
            }
            p = dst(y * w + x);
            c = p.rgb;
        }
        case 20u: { c *= p.a; }
        case 21u: { c /= max(p.a, 1e-6); }
        case 22u: { c *= smooth_(P[1].x - 0.1, P[1].x + 0.1, luma(c)); }
        default: {}
    }
    put(i, vec4f(c, p.a));
}

// Combine D with a picture of the same size. P0: size, kind.
@compute @workgroup_size(8, 8)
fn merge(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    let h = u32(P[0].y);
    if g.x >= w || g.y >= h { return; }
    let i = g.y * w + g.x;
    switch u32(P[0].z) {
        case 1u: { // Sharpen
            let p = dst(i);
            put(i, vec4f(clamp(p.rgb + (p.rgb - src(i).rgb) * P[1].x, vec3f(0.0), vec3f(1.0)), p.a));
        }
        case 2u: { // Glow
            let p = dst(i);
            put(i, vec4f(1.0 - (1.0 - p.rgb) * (1.0 - min(src(i).rgb * P[1].x, vec3f(1.0))), p.a));
        }
        case 3u: { // Adjustment layer: towards the changed picture
            let s = src(i);
            put(i, mix(dst(i), vec4f(s.rgb * s.a, s.a), P[1].x));
        }
        case 4u: { // Canvas to straight alpha
            let s = src(i);
            put(i, vec4f(min(s.rgb / max(s.a, 1e-6), vec3f(1.0)), s.a));
        }
        case 5u: { // RGB split
            let last = vec2i(i32(w), i32(h)) - 1;
            let a = clamp(vec2i(g.xy) + vec2i(P[1].xy), vec2i(0), last);
            let b = clamp(vec2i(g.xy) - vec2i(P[1].xy), vec2i(0), last);
            let p = src(i);
            put(i, vec4f(src(u32(a.y) * w + u32(a.x)).r, p.g, src(u32(b.y) * w + u32(b.x)).b, p.a));
        }
        default: { put(i, src(i)); }
    }
}

// Box filter along lines, a line per invocation. P0: length, step between
// pixels, lines, step between lines. P1: whole radius, its fraction, norm.
@compute @workgroup_size(64)
fn box_blur(@builtin(global_invocation_id) g: vec3u) {
    if g.x >= u32(P[0].z) { return; }
    let n = i32(P[0].x);
    let step = u32(P[0].y);
    let line = g.x * u32(P[0].w);
    let r = i32(P[1].x);
    let last = n - 1;
    var sum = src(line) * f32(r + 1);
    for (var i = 1; i <= r; i++) { sum += src(line + u32(min(i, last)) * step); }
    for (var i = 0; i < n; i++) {
        let lo = src(line + u32(max(i - r - 1, 0)) * step);
        let hi = src(line + u32(min(i + r + 1, last)) * step);
        put(line + u32(i) * step, max((sum + (lo + hi) * P[1].y) * P[1].z, vec4f(0.0)));
        sum += hi - src(line + u32(max(i - r, 0)) * step);
    }
}

// Pixelate, first half: the average of each block's part of a row, stored at
// its first pixel. P0: size, block size.
@compute @workgroup_size(8, 8)
fn block_rows(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    let n = u32(P[0].z);
    let x0 = g.x * n;
    if x0 >= w || g.y >= u32(P[0].y) { return; }
    let x1 = min(x0 + n, w);
    var sum = vec4f(0.0);
    for (var x = x0; x < x1; x++) {
        let p = src(g.y * w + x);
        sum += vec4f(p.rgb * p.a, p.a);
    }
    put(g.y * w + x0, sum / f32(x1 - x0));
}

@compute @workgroup_size(8, 8)
fn block_fill(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    let h = u32(P[0].y);
    let n = u32(P[0].z);
    let x0 = g.x * n;
    if x0 >= w || g.y >= h { return; }
    let y0 = g.y / n * n;
    let y1 = min(y0 + n, h);
    var sum = vec4f(0.0);
    for (var y = y0; y < y1; y++) { sum += src(y * w + x0); }
    let c = vec4f(sum.rgb / max(sum.a, 1e-6), sum.a / f32(y1 - y0));
    for (var x = x0; x < min(x0 + n, w); x++) { put(g.y * w + x, c); }
}

// Canvas to bytes with straight alpha. P0: size, output row length.
@compute @workgroup_size(8, 8)
fn resolve(@builtin(global_invocation_id) g: vec3u) {
    let w = u32(P[0].x);
    if g.x >= w || g.y >= u32(P[0].y) { return; }
    var c = src(g.y * w + g.x);
    if c.a < 0.9999 { c = vec4f(c.rgb / max(c.a, 1e-6), c.a); }
    let b = vec4u(clamp(c, vec4f(0.0), vec4f(1.0)) * 255.0 + 0.5);
    D[g.y * u32(P[0].z) + g.x] = b.r | (b.g << 8u) | (b.b << 16u) | (b.a << 24u);
}

fn rgb(x: u32, y: u32) -> vec3i {
    let v = S[y * u32(P[0].x) + x];
    return vec3i(vec3u(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u));
}

fn plane(i: u32, w: u32, h: u32) -> u32 {
    if i < w * h {
        let k = vec3i(P[1].xyz);
        let c = rgb(i % w, i / w) * k;
        return u32(((c.r + c.g + c.b + 32768) >> 16u) + 16);
    }
    let cw = w / 2u;
    let count = cw * (h / 2u);
    var j = i - w * h;
    let red = j >= count;
    if red { j -= count; }
    if j >= count { return 0u; }
    let x = j % cw * 2u;
    let y = j / cw * 2u;
    let l = max(x, 1u) - 1u;
    let s = rgb(l, y) + 2 * rgb(x, y) + rgb(x + 1u, y) + rgb(l, y + 1u) + 2 * rgb(x, y + 1u) + rgb(x + 1u, y + 1u);
    let c = vec3f(s) / 8.0;
    let lum = dot(P[2].xyz, c);
    if red { return u32((c.r - lum) / (2.0 * (1.0 - P[2].x)) * P[2].w + 128.5); }
    return u32((c.b - lum) / (2.0 * (1.0 - P[2].z)) * P[2].w + 128.5);
}

// Bytes to planar YUV, four output bytes per invocation. P0: size, output
// words, invocations per row.
@compute @workgroup_size(64)
fn yuv_out(@builtin(global_invocation_id) g: vec3u) {
    let i = g.y * u32(P[0].w) + g.x;
    if i >= u32(P[0].z) { return; }
    let w = u32(P[0].x);
    let h = u32(P[0].y);
    let o = i * 4u;
    D[i] = plane(o, w, h) | (plane(o + 1u, w, h) << 8u) | (plane(o + 2u, w, h) << 16u) | (plane(o + 3u, w, h) << 24u);
}
