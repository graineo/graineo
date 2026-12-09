// RCD demosaicing (Bayer) on the GPU – step by step like crates/raw/src/rcd.rs (CPU, reference; origin
// RawTherapee `rcd_demosaic.cc`, GPL-3.0-or-later, and darktable's `_cardinal_eps`, see there). Instead of tiles
// each kernel computes its step for every pixel of the image; the intermediate arrays that the CPU version keeps at
// half resolution (low pass, diagonal high pass, diagonal direction) are addressed the same way (`slot`), so the
// same neighbours enter every estimate. Only difference: at the seams of the CPU tiles the CPU reads a few
// not-computed direction values as 0, the GPU has the real ones (no seams).
//
// Buffers: a = mosaic (w·h, normalized, may be < 0), b = vertical/horizontal direction (w·h),
// c = low pass at R/B sites, later the diagonal direction at R/B sites (w·h), d = RGB out (w·h·3, interleaved).
// Parameters p: 0 w, 1 h, 2..5 pattern pat[0][0], pat[0][1], pat[1][0], pat[1][1] (0 R, 1 G, 2 B),
// 6 upper clip of the mosaic (1 or a huge value), 7 first row of this strip, 8 border filled by the mean demosaic,
// 9 end row of this strip (exclusive: a workgroup may reach past it, `rcd_finish` must touch each pixel once).

@group(0) @binding(0) var<storage, read> p: array<f32>;
@group(0) @binding(1) var<storage, read_write> a: array<f32>;
@group(0) @binding(2) var<storage, read_write> b: array<f32>;
@group(0) @binding(3) var<storage, read_write> c: array<f32>;
@group(0) @binding(4) var<storage, read_write> d: array<f32>;
@group(0) @binding(5) var<storage, read_write> e: array<f32>;
@group(0) @binding(6) var<storage, read_write> f: array<f32>;

const EPS: f32 = 1e-5;
const EPSSQ: f32 = 1e-10;

fn ww() -> i32 { return i32(p[0]); }
fn hh() -> i32 { return i32(p[1]); }
fn fc(y: i32, x: i32) -> i32 { return i32(p[2u + u32((y & 1) * 2 + (x & 1))]); }
fn idx(y: i32, x: i32) -> u32 { return u32(clamp(y, 0, hh() - 1) * ww() + clamp(x, 0, ww() - 1)); }
// mosaic as RCD sees it: clipped to 0…ceiling (coordinates clamped: values outside are never used for a result)
fn cfa(y: i32, x: i32) -> f32 { return clamp(a[idx(y, x)], 0.0, p[6]); }
fn sqr(x: f32) -> f32 { return x * x; }
fn intp(t: f32, b0: f32, c0: f32) -> f32 { return t * (b0 - c0) + c0; }
fn rgb(y: i32, x: i32, ch: i32) -> f32 { return d[3u * idx(y, x) + u32(ch)]; }

// position of thread g, None (-1) outside the strip/image
fn pos(g: vec3<u32>) -> vec2<i32> {
    let x = i32(g.x);
    let y = i32(g.y) + i32(p[7]);
    if (x >= ww() || y >= hh() || y >= i32(p[9])) { return vec2<i32>(-1, -1); }
    return vec2<i32>(x, y);
}
fn inside(y: i32, x: i32, m: i32) -> bool { return y >= m && x >= m && y < hh() - m && x < ww() - m; }

fn vterm(y: i32, x: i32) -> f32 {
    return sqr((cfa(y - 3, x) - cfa(y - 1, x) - cfa(y + 1, x) + cfa(y + 3, x)) - 3.0 * (cfa(y - 2, x) + cfa(y + 2, x)) + 6.0 * cfa(y, x));
}
fn hterm(y: i32, x: i32) -> f32 {
    return sqr((cfa(y, x - 3) - cfa(y, x - 1) - cfa(y, x + 1) + cfa(y, x + 3)) - 3.0 * (cfa(y, x - 2) + cfa(y, x + 2)) + 6.0 * cfa(y, x));
}

// ---- Step 1: vertical/horizontal direction ----
@compute @workgroup_size(16, 16)
fn rcd_vh(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    var v = 0.0;
    if (inside(y, x, 4)) {
        let v_stat = max(EPSSQ, vterm(y - 1, x) + vterm(y, x) + vterm(y + 1, x));
        let h_stat = max(EPSSQ, hterm(y, x - 1) + hterm(y, x) + hterm(y, x + 1));
        v = v_stat / (v_stat + h_stat);
    }
    b[idx(y, x)] = v;
}

// ---- Step 2: low pass at R/B sites ----
@compute @workgroup_size(16, 16)
fn rcd_lpf(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    var v = 0.0;
    if (inside(y, x, 2) && fc(y, x) != 1) {
        v = cfa(y, x) + 0.5 * (cfa(y - 1, x) + cfa(y + 1, x) + cfa(y, x - 1) + cfa(y, x + 1))
            + 0.25 * (cfa(y - 1, x - 1) + cfa(y - 1, x + 1) + cfa(y + 1, x - 1) + cfa(y + 1, x + 1));
    }
    c[idx(y, x)] = v;
}

fn cardinal_eps(grad: f32) -> f32 {
    let flat_end = EPS + 1e-4;
    let edge_start = EPS + 1e-3;
    let u = clamp((grad - flat_end) / (edge_start - flat_end), 0.0, 1.0);
    return EPS * (1.0 - u * u * (3.0 - 2.0 * u));
}

fn vh_disc(y: i32, x: i32) -> f32 {
    let cv = b[idx(y, x)];
    let nb = 0.25 * ((b[idx(y - 1, x - 1)] + b[idx(y - 1, x + 1)]) + (b[idx(y + 1, x - 1)] + b[idx(y + 1, x + 1)]));
    if (abs(0.5 - cv) < abs(0.5 - nb)) { return nb; }
    return cv;
}

// ---- Step 3: green at R/B sites; all sites get their own value (RGB buffer initialized) ----
@compute @workgroup_size(16, 16)
fn rcd_green(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    let own = fc(y, x);
    let v = cfa(y, x);
    let o = 3u * idx(y, x);
    d[o] = 0.0;
    d[o + 1u] = 0.0;
    d[o + 2u] = 0.0;
    d[o + u32(own)] = v;
    if (own == 1 || !inside(y, x, 4)) { return; }
    let n_deg = EPS + ((abs(cfa(y - 1, x) - cfa(y + 1, x)) + abs(v - cfa(y - 2, x))) + (abs(cfa(y - 1, x) - cfa(y - 3, x)) + abs(cfa(y - 2, x) - cfa(y - 4, x))));
    let s_deg = EPS + ((abs(cfa(y - 1, x) - cfa(y + 1, x)) + abs(v - cfa(y + 2, x))) + (abs(cfa(y + 1, x) - cfa(y + 3, x)) + abs(cfa(y + 2, x) - cfa(y + 4, x))));
    let w_deg = EPS + ((abs(cfa(y, x - 1) - cfa(y, x + 1)) + abs(v - cfa(y, x - 2))) + (abs(cfa(y, x - 1) - cfa(y, x - 3)) + abs(cfa(y, x - 2) - cfa(y, x - 4))));
    let e_deg = EPS + ((abs(cfa(y, x - 1) - cfa(y, x + 1)) + abs(v - cfa(y, x + 2))) + (abs(cfa(y, x + 1) - cfa(y, x + 3)) + abs(cfa(y, x + 2) - cfa(y, x + 4))));
    let lpfi = c[idx(y, x)];
    let num = lpfi + lpfi + cardinal_eps(max(max(n_deg, s_deg), max(w_deg, e_deg)));
    let n_est = cfa(y - 1, x) * num / (EPS + lpfi + c[idx(y - 2, x)]);
    let s_est = cfa(y + 1, x) * num / (EPS + lpfi + c[idx(y + 2, x)]);
    let w_est = cfa(y, x - 1) * num / (EPS + lpfi + c[idx(y, x - 2)]);
    let e_est = cfa(y, x + 1) * num / (EPS + lpfi + c[idx(y, x + 2)]);
    let v_est = (s_deg * n_est + n_deg * s_est) / (n_deg + s_deg);
    let h_est = (w_deg * e_est + e_deg * w_est) / (e_deg + w_deg);
    d[o + 1u] = intp(vh_disc(y, x), h_est, v_est);
}

// Diagonal high pass as the CPU version stores it: only at odd columns, read through the half-resolution index
// (`indx / 2` with an even tile width): the value used for column x is the one of column (x & !1) + 1.
fn p_hpf(y: i32, xs: i32) -> f32 {
    let x = (xs & ~1) + 1;
    return sqr((cfa(y - 3, x - 3) - cfa(y - 1, x - 1) - cfa(y + 1, x + 1) + cfa(y + 3, x + 3)) - 3.0 * (cfa(y - 2, x - 2) + cfa(y + 2, x + 2)) + 6.0 * cfa(y, x));
}
fn q_hpf(y: i32, xs: i32) -> f32 {
    let x = (xs & ~1) + 1;
    return sqr((cfa(y - 3, x + 3) - cfa(y - 1, x + 1) - cfa(y + 1, x - 1) + cfa(y + 3, x - 3)) - 3.0 * (cfa(y - 2, x + 2) + cfa(y + 2, x - 2)) + 6.0 * cfa(y, x));
}

// ---- Step 4.1: diagonal direction at R/B sites (overwrites the low pass in c) ----
@compute @workgroup_size(16, 16)
fn rcd_pq(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    var v = 0.0;
    if (inside(y, x, 4) && fc(y, x) != 1) {
        // CPU indices: i3 = (indx − TS − 1)/2, i2 = indx/2, i4 = (indx + TS − 1)/2 (half-column slots)
        let s3 = (x - 1) >> 1u;
        let s2 = x >> 1u;
        let pp = max(EPSSQ, p_hpf(y - 1, 2 * s3) + p_hpf(y, 2 * s2) + p_hpf(y + 1, 2 * (s3 + 1)));
        let qq = max(EPSSQ, q_hpf(y - 1, 2 * (s3 + 1)) + q_hpf(y, 2 * s2) + q_hpf(y + 1, 2 * s3));
        v = pp / (pp + qq);
    }
    // (the low pass is no longer read: step 3 is complete before this kernel)
    c[idx(y, x)] = v;
}

// ---- Step 4.2: R at B and B at R ----
@compute @workgroup_size(16, 16)
fn rcd_rb_diag(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    let own = fc(y, x);
    if (own == 1 || !inside(y, x, 4)) { return; }
    let ch = 2 - own;
    let cv = c[idx(y, x)];
    let nb = 0.25 * (c[idx(y - 1, x - 1)] + c[idx(y - 1, x + 1)] + c[idx(y + 1, x - 1)] + c[idx(y + 1, x + 1)]);
    var disc = cv;
    if (abs(0.5 - cv) < abs(0.5 - nb)) { disc = nb; }
    let gi = rgb(y, x, 1);
    let nw_deg = EPS + abs(rgb(y - 1, x - 1, ch) - rgb(y + 1, x + 1, ch)) + abs(rgb(y - 1, x - 1, ch) - rgb(y - 3, x - 3, ch)) + abs(gi - rgb(y - 2, x - 2, 1));
    let ne_deg = EPS + abs(rgb(y - 1, x + 1, ch) - rgb(y + 1, x - 1, ch)) + abs(rgb(y - 1, x + 1, ch) - rgb(y - 3, x + 3, ch)) + abs(gi - rgb(y - 2, x + 2, 1));
    let sw_deg = EPS + abs(rgb(y - 1, x + 1, ch) - rgb(y + 1, x - 1, ch)) + abs(rgb(y + 1, x - 1, ch) - rgb(y + 3, x - 3, ch)) + abs(gi - rgb(y + 2, x - 2, 1));
    let se_deg = EPS + abs(rgb(y - 1, x - 1, ch) - rgb(y + 1, x + 1, ch)) + abs(rgb(y + 1, x + 1, ch) - rgb(y + 3, x + 3, ch)) + abs(gi - rgb(y + 2, x + 2, 1));
    let nw_est = rgb(y - 1, x - 1, ch) - rgb(y - 1, x - 1, 1);
    let ne_est = rgb(y - 1, x + 1, ch) - rgb(y - 1, x + 1, 1);
    let sw_est = rgb(y + 1, x - 1, ch) - rgb(y + 1, x - 1, 1);
    let se_est = rgb(y + 1, x + 1, ch) - rgb(y + 1, x + 1, 1);
    let p_est = (nw_deg * se_est + se_deg * nw_est) / (nw_deg + se_deg);
    let q_est = (ne_deg * sw_est + sw_deg * ne_est) / (ne_deg + sw_deg);
    d[3u * idx(y, x) + u32(ch)] = gi + intp(disc, q_est, p_est);
}

// ---- Step 4.3: R and B at G sites ----
@compute @workgroup_size(16, 16)
fn rcd_rb_green(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    if (fc(y, x) != 1 || !inside(y, x, 4)) { return; }
    let disc = vh_disc(y, x);
    let rgb1 = rgb(y, x, 1);
    let n1 = EPS + abs(rgb1 - rgb(y - 2, x, 1));
    let s1 = EPS + abs(rgb1 - rgb(y + 2, x, 1));
    let w1 = EPS + abs(rgb1 - rgb(y, x - 2, 1));
    let e1 = EPS + abs(rgb1 - rgb(y, x + 2, 1));
    let gmw1 = rgb(y - 1, x, 1);
    let gpw1 = rgb(y + 1, x, 1);
    let gm1 = rgb(y, x - 1, 1);
    let gp1 = rgb(y, x + 1, 1);
    let o = 3u * idx(y, x);
    for (var k = 0; k < 2; k++) {
        let ch = 2 * k;
        let sn = abs(rgb(y - 1, x, ch) - rgb(y + 1, x, ch));
        let ew = abs(rgb(y, x - 1, ch) - rgb(y, x + 1, ch));
        let n_deg = n1 + sn + abs(rgb(y - 1, x, ch) - rgb(y - 3, x, ch));
        let s_deg = s1 + sn + abs(rgb(y + 1, x, ch) - rgb(y + 3, x, ch));
        let w_deg = w1 + ew + abs(rgb(y, x - 1, ch) - rgb(y, x - 3, ch));
        let e_deg = e1 + ew + abs(rgb(y, x + 1, ch) - rgb(y, x + 3, ch));
        let n_est = rgb(y - 1, x, ch) - gmw1;
        let s_est = rgb(y + 1, x, ch) - gpw1;
        let w_est = rgb(y, x - 1, ch) - gm1;
        let e_est = rgb(y, x + 1, ch) - gp1;
        let v_est = (n_deg * s_est + s_deg * n_est) / (n_deg + s_deg);
        let h_est = (e_deg * w_est + w_deg * e_est) / (e_deg + w_deg);
        d[o + u32(ch)] = rgb1 + intp(disc, h_est, v_est);
    }
}

// ---- Finish: border by the mean demosaic (`demosaic_mean_in`), inside the negative part of the mosaic added back
// (`add_negative_part`): the same colour in the 3×3 neighbourhood, only positions inside the image ----
fn raw_neg(y: i32, x: i32, neg: bool) -> f32 {
    let v = a[u32(y * ww() + x)];
    if (neg) { return min(v, 0.0); }
    return v;
}

@compute @workgroup_size(16, 16)
fn rcd_finish(@builtin(global_invocation_id) g: vec3<u32>) {
    let q = pos(g);
    if (q.x < 0) { return; }
    let y = q.y;
    let x = q.x;
    let border = !inside(y, x, i32(p[8]));
    let own = fc(y, x);
    let o = 3u * u32(y * ww() + x);
    for (var ch = 0; ch < 3; ch++) {
        if (ch == own) {
            if (border) {
                d[o + u32(ch)] = raw_neg(y, x, false);
            } else {
                d[o + u32(ch)] += raw_neg(y, x, true);
            }
            continue;
        }
        var s = 0.0;
        var n = 0.0;
        for (var dy = -1; dy <= 1; dy++) {
            for (var dx = -1; dx <= 1; dx++) {
                let yy = y + dy;
                let xx = x + dx;
                if (yy < 0 || xx < 0 || yy >= hh() || xx >= ww() || fc(yy, xx) != ch) { continue; }
                s += raw_neg(yy, xx, !border);
                n += 1.0;
            }
        }
        if (border) {
            var m = 0.0;
            if (n > 0.0) { m = s / n; }
            d[o + u32(ch)] = m;
        } else if (s < 0.0) {
            d[o + u32(ch)] += s / n;
        }
    }
}
