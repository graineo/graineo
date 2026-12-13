// Kernels of `nn_gpu` besides the matrix products: normalisations, softmax, attention, pooling, resampling and
// elementwise steps. Every kernel sees the same bindings: P parameters (u32, floats as bits; some kernels read tables
// after the parameters), A–D inputs, O output. Every loop has a bound from the parameters and a step of 1 (or a
// fixed step or halving), see `pools::trusted_shader`.

@group(0) @binding(0) var<storage, read> P: array<u32>;
@group(0) @binding(1) var<storage, read> A: array<f32>;
@group(0) @binding(2) var<storage, read> B: array<f32>;
@group(0) @binding(3) var<storage, read> C: array<f32>;
@group(0) @binding(4) var<storage, read> D: array<f32>;
@group(0) @binding(5) var<storage, read_write> O: array<f32>;

// linear invocation index of a 1-D dispatch split over x and y (more than 65535 groups of 256)
fn lin(id: vec3<u32>) -> u32 {
    return id.x + id.y * 16776960u;
}

// error function, Abramowitz & Stegun 7.1.26 (absolute error below 1.5e-7)
fn erf_(x: f32) -> f32 {
    let a = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
    return select(-y, y, x >= 0.0);
}

// GELU, exact form (as nn.GELU())
fn gelu(x: f32) -> f32 {
    return 0.5 * x * (1.0 + erf_(x * 0.70710678118654752));
}

fn sigmoid(x: f32) -> f32 {
    return 1.0 / (1.0 + exp(-x));
}

// activation `act` (0 none, 1 GELU, 2 ReLU, 3 LeakyReLU with `slope`, 4 sigmoid)
fn activate(x: f32, act: u32, slope: f32) -> f32 {
    switch act {
        case 1u: { return gelu(x); }
        case 2u: { return max(x, 0.0); }
        case 3u: { return select(x, x * slope, x < 0.0); }
        case 4u: { return sigmoid(x); }
        default: { return x; }
    }
}

// ───────────────────────────────────────── reductions over one group of 256
var<workgroup> RED: array<f32, 256>;

fn reduce_sum(l: u32, v: f32) -> f32 {
    RED[l] = v;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (l < s) {
            RED[l] += RED[l + s];
        }
        workgroupBarrier();
    }
    let r = RED[0];
    workgroupBarrier();
    return r;
}

fn reduce_max(l: u32, v: f32) -> f32 {
    RED[l] = v;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (l < s) {
            RED[l] = max(RED[l], RED[l + s]);
        }
        workgroupBarrier();
    }
    let r = RED[0];
    workgroupBarrier();
    return r;
}

// ───────────────────────────────────────── layer normalisation
// One group per row: O[row] = (A[row] − mean) / sqrt(var + eps) · B + C; rows of width d. P: rows, d, eps (bits).
@compute @workgroup_size(256)
fn layer_norm(@builtin(local_invocation_id) li: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    let d = P[1];
    let eps = bitcast<f32>(P[2]);
    let l = li.x;
    let base = g.x * d;
    let cnt = (d + 255u) / 256u;
    var s = 0.0;
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            s += A[base + i];
        }
    }
    let mean = reduce_sum(l, s) / f32(d);
    var v = 0.0;
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            let x = A[base + i] - mean;
            v += x * x;
        }
    }
    let inv = inverseSqrt(reduce_sum(l, v) / f32(d) + eps);
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            O[base + i] = (A[base + i] - mean) * inv * B[i] + C[i];
        }
    }
}

// ───────────────────────────────────────── group normalisation (planar maps)
// One group of threads per (image, group): channels c0 … c0 + cg − 1 of `plane` values each, normalised together,
// then per channel · B[c] + C[c] and the activation. P: groups, cg (channels per group), plane, eps (bits), act,
// slope (bits), channels (per image).
@compute @workgroup_size(256)
fn group_norm(@builtin(local_invocation_id) li: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    let groups = P[0];
    let cg = P[1];
    let plane = P[2];
    let eps = bitcast<f32>(P[3]);
    let act = P[4];
    let slope = bitcast<f32>(P[5]);
    let channels = P[6];
    let l = li.x;
    let image = g.x / groups;
    let c0 = (g.x % groups) * cg;
    let base = image * channels * plane + c0 * plane;
    let d = cg * plane;
    let cnt = (d + 255u) / 256u;
    var s = 0.0;
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            s += A[base + i];
        }
    }
    let mean = reduce_sum(l, s) / f32(d);
    var v = 0.0;
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            let x = A[base + i] - mean;
            v += x * x;
        }
    }
    let inv = inverseSqrt(reduce_sum(l, v) / f32(d) + eps);
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            let c = c0 + i / plane;
            O[base + i] = activate((A[base + i] - mean) * inv * B[c] + C[c], act, slope);
        }
    }
}

// ───────────────────────────────────────── softmax over rows
// One group per row of width d (in place allowed: O may be A's buffer bound twice is not allowed, so A → O).
// P: rows, d.
@compute @workgroup_size(256)
fn softmax(@builtin(local_invocation_id) li: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    let d = P[1];
    let l = li.x;
    let base = (g.x + g.y * 65535u) * d;
    if (g.x + g.y * 65535u >= P[0]) {
        return;
    }
    let cnt = (d + 255u) / 256u;
    var m = -3.0e38;
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            m = max(m, A[base + i]);
        }
    }
    let mx = reduce_max(l, m);
    var s = 0.0;
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            s += exp(A[base + i] - mx);
        }
    }
    let inv = 1.0 / reduce_sum(l, s);
    for (var q = 0u; q < cnt; q++) {
        let i = l + q * 256u;
        if (i < d) {
            O[base + i] = exp(A[base + i] - mx) * inv;
        }
    }
}

// ───────────────────────────────────────── attention
// One group per (block of 64 queries, window · head), one thread per query; any number of queries and keys. Queries
// from A, keys from B, values from C (rows with leading dimension and first column), optional additive bias D
// [heads × n × nk] (relative position), optional gather of the tokens of each window (shifted windows: index table
// after the parameters) and a mask between regions (region ids after the index table). Keys and values pass through
// group memory in chunks of 16; softmax online (running maximum), the same order of sums for every query.
// Output O[token × o_ld], head h in the columns h·hd …
// P: windows, n, nk, hd, heads, q_ld, q_off, k_ld, k_off, v_ld, v_off, o_ld, scale (bits), flags (1 bias, 2 gather,
// 4 mask), tokens (length of the tables), groups (windows · heads); tables from P[16].
const AG: u32 = 64u;
const KC: u32 = 16u;
// head dimension, fixed per pipeline (16, 32, 64): the loops over it have a constant length, so the query and the
// sums stay in registers
override HD: u32 = 32u;
var<workgroup> KS: array<vec4<f32>, 256>;
var<workgroup> VS: array<vec4<f32>, 256>;

fn token_of(w: u32, j: u32, n: u32, flags: u32) -> u32 {
    if ((flags & 2u) != 0u) {
        return P[16u + w * n + j];
    }
    return w * n + j;
}

@compute @workgroup_size(64)
fn attention(@builtin(local_invocation_id) li: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    let wh = g.y;
    let n = P[1];
    let nk = P[2];
    let heads = P[4];
    let q_ld = P[5];
    let q_off = P[6];
    let k_ld = P[7];
    let k_off = P[8];
    let v_ld = P[9];
    let v_off = P[10];
    let o_ld = P[11];
    let scale = bitcast<f32>(P[12]);
    let flags = P[13];
    let tokens = P[14];
    let h = wh % heads;
    let w = wh / heads;
    let i = g.x * AG + li.x;
    let live = i < n;
    let h4 = HD / 4u;
    let tq = token_of(w, min(i, n - 1u), n, flags);
    var rq = 0u;
    if ((flags & 4u) != 0u) {
        rq = P[16u + tokens + w * n + min(i, n - 1u)];
    }
    var q: array<vec4<f32>, 16>;
    var acc: array<vec4<f32>, 16>;
    let qb = tq * q_ld + q_off + h * HD;
    for (var d = 0u; d < h4; d++) {
        q[d] = vec4<f32>(A[qb + 4u * d], A[qb + 4u * d + 1u], A[qb + 4u * d + 2u], A[qb + 4u * d + 3u]);
        acc[d] = vec4<f32>(0.0);
    }
    var m = -3.0e38;
    var den = 0.0;
    let chunks = (nk + KC - 1u) / KC;
    let per = KC * h4;
    for (var c = 0u; c < chunks; c++) {
        let c0 = c * KC;
        for (var t = li.x; t < per; t += AG) {
            let j = c0 + t / h4;
            var kv = vec4<f32>(0.0);
            var vv = vec4<f32>(0.0);
            if (j < nk) {
                let tk = token_of(w, j, nk, flags);
                let d = 4u * (t % h4);
                let kb = tk * k_ld + k_off + h * HD + d;
                let vb = tk * v_ld + v_off + h * HD + d;
                kv = vec4<f32>(B[kb], B[kb + 1u], B[kb + 2u], B[kb + 3u]);
                vv = vec4<f32>(C[vb], C[vb + 1u], C[vb + 2u], C[vb + 3u]);
            }
            KS[t] = kv;
            VS[t] = vv;
        }
        workgroupBarrier();
        var s: array<f32, 16>;
        var cm = m;
        let len = min(KC, nk - c0);
        for (var j = 0u; j < len; j++) {
            var dot4 = vec4<f32>(0.0);
            for (var d = 0u; d < h4; d++) {
                dot4 += q[d] * KS[j * h4 + d];
            }
            var x = (dot4.x + dot4.y + dot4.z + dot4.w) * scale;
            if (live && (flags & 1u) != 0u) {
                x += D[(h * n + i) * nk + c0 + j];
            }
            if ((flags & 4u) != 0u) {
                if (P[16u + tokens + w * nk + c0 + j] != rq) {
                    x += -100.0;
                }
            }
            s[j] = x;
            cm = max(cm, x);
        }
        let corr = exp(m - cm);
        den *= corr;
        for (var d = 0u; d < h4; d++) {
            acc[d] *= corr;
        }
        for (var j = 0u; j < len; j++) {
            let p = exp(s[j] - cm);
            den += p;
            for (var d = 0u; d < h4; d++) {
                acc[d] += p * VS[j * h4 + d];
            }
        }
        m = cm;
        workgroupBarrier();
    }
    if (!live) {
        return;
    }
    let inv = 1.0 / den;
    let ob = tq * o_ld + h * HD;
    for (var d = 0u; d < h4; d++) {
        let v = acc[d] * inv;
        O[ob + 4u * d] = v.x;
        O[ob + 4u * d + 1u] = v.y;
        O[ob + 4u * d + 2u] = v.z;
        O[ob + 4u * d + 3u] = v.w;
    }
}

// ───────────────────────────────────────── patch merging (token maps): 2×2 neighbours side by side
// A [h·w × c] → O [(h/2)·(w/2) × 4c], order (0,0), (1,0), (0,1), (1,1) as (row, column). P: h, w, c, total.
@compute @workgroup_size(256)
fn merge(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[3]) {
        return;
    }
    let w = P[1];
    let c = P[2];
    let w2 = w / 2u;
    let t = e / (4u * c);
    let ch = e % (4u * c);
    let q = ch / c;
    let cc = ch % c;
    let dy = q & 1u;
    let dx = q >> 1u;
    let o = (2u * (t / w2) + dy) * w + 2u * (t % w2) + dx;
    O[e] = A[o * c + cc];
}

// ───────────────────────────────────────── im2col of a 3×3 convolution with padding 1 (token maps)
// A [h·w × cin] → O [h·w × cin·9], columns in the weight's order (channel, ky, kx). P: h, w, cin, total.
@compute @workgroup_size(256)
fn im2col(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[3]) {
        return;
    }
    let h = P[0];
    let w = P[1];
    let cin = P[2];
    let k = cin * 9u;
    let p = e / k;
    let col = e % k;
    let c = col / 9u;
    let kk = col % 9u;
    let sy = i32(p / w) + i32(kk / 3u) - 1;
    let sx = i32(p % w) + i32(kk % 3u) - 1;
    var v = 0.0;
    if (sy >= 0 && sy < i32(h) && sx >= 0 && sx < i32(w)) {
        v = A[(u32(sy) * w + u32(sx)) * cin + c];
    }
    O[e] = v;
}

// ───────────────────────────────────────── gated pooling (token maps)
// value = GELU(A[:, :d]) of the split [l × 2d], gate = sigmoid(B[t]), mean over blocks of f × f tokens:
// O [(r/f)² × d]. P: r, d, f, total.
@compute @workgroup_size(256)
fn gate_pool(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[3]) {
        return;
    }
    let r = P[0];
    let d = P[1];
    let f = P[2];
    let ow = r / f;
    let to = e / d;
    let dd = e % d;
    let oy = to / ow;
    let ox = to % ow;
    var s = 0.0;
    for (var dy = 0u; dy < f; dy++) {
        for (var dx = 0u; dx < f; dx++) {
            let t = (oy * f + dy) * r + ox * f + dx;
            let gate = 1.0 / (1.0 + exp(-B[t]));
            s += gelu(A[t * 2u * d + dd]) * gate;
        }
    }
    O[e] = s * (1.0 / f32(f * f));
}

// ───────────────────────────────────────── elementwise
// O = act(O · keep + A · B?) – P: total, op (0 O += A, 1 O = A · B, 2 O = act(A), 3 O = A + B), act, slope (bits),
// offsets of A, B, O
@compute @workgroup_size(256)
fn eltwise(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[0]) {
        return;
    }
    let a = A[P[4] + e];
    let o = P[6] + e;
    switch P[1] {
        case 0u: { O[o] = O[o] + a; }
        case 1u: { O[o] = activate(a * B[P[5] + e], P[2], bitcast<f32>(P[3])); }
        case 3u: { O[o] = activate(a + B[P[5] + e], P[2], bitcast<f32>(P[3])); }
        default: { O[o] = activate(a, P[2], bitcast<f32>(P[3])); }
    }
}

// ───────────────────────────────────────── pooling (planar maps)
// k × k windows, stride k (2×2 max pooling of the U-nets, average pooling). P: values out (channels × h × w of the
// output), h, w (output), offset of A, offset of O, k, mode (0 max, 1 mean)
@compute @workgroup_size(256)
fn pool(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= P[0]) {
        return;
    }
    let h = P[1];
    let w = P[2];
    let k = P[5];
    let plane = h * w;
    let c = i / plane;
    let p = i - c * plane;
    let y = p / w;
    let x = p - y * w;
    let iw = w * k;
    let s = P[3] + c * k * k * plane + k * y * iw + k * x;
    var m = A[s];
    var sum = 0.0;
    for (var dy = 0u; dy < k; dy++) {
        for (var dx = 0u; dx < k; dx++) {
            let v = A[s + dy * iw + dx];
            m = max(m, v);
            sum += v;
        }
    }
    O[P[4] + i] = select(m, sum / f32(k * k), P[6] == 1u);
}

// ───────────────────────────────────────── bilinear resampling (planar maps)
// O [channels × oh × ow] from A [channels × ih × iw]. align_corners 0: half-pixel centres (ONNX/PyTorch default,
// edge clamped); 1: corners on corners. P: channels · oh · ow, ih, iw, oh, ow, align, offset of A, offset of O
@compute @workgroup_size(256)
fn resize_bilinear(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[0]) {
        return;
    }
    let ih = P[1];
    let iw = P[2];
    let oh = P[3];
    let ow = P[4];
    let oplane = oh * ow;
    let c = e / oplane;
    let p = e - c * oplane;
    let oy = f32(p / ow);
    let ox = f32(p % ow);
    var fy: f32;
    var fx: f32;
    if (P[5] == 1u) {
        fy = select(0.0, oy * f32(ih - 1u) / f32(max(oh, 2u) - 1u), oh > 1u);
        fx = select(0.0, ox * f32(iw - 1u) / f32(max(ow, 2u) - 1u), ow > 1u);
    } else {
        fy = max((oy + 0.5) * f32(ih) / f32(oh) - 0.5, 0.0);
        fx = max((ox + 0.5) * f32(iw) / f32(ow) - 0.5, 0.0);
    }
    O[P[7] + e] = bilinear(P[6] + c * ih * iw, ih, iw, fy, fx);
}

// A at (fy, fx) in the plane from `base`, edges clamped
fn bilinear(base: u32, h: u32, w: u32, fy: f32, fx: f32) -> f32 {
    let y0 = min(u32(floor(fy)), h - 1u);
    let x0 = min(u32(floor(fx)), w - 1u);
    let y1 = min(y0 + 1u, h - 1u);
    let x1 = min(x0 + 1u, w - 1u);
    let ty = fy - f32(y0);
    let tx = fx - f32(x0);
    let a = A[base + y0 * w + x0];
    let b = A[base + y0 * w + x1];
    let c = A[base + y1 * w + x0];
    let d = A[base + y1 * w + x1];
    return (a * (1.0 - tx) + b * tx) * (1.0 - ty) + (c * (1.0 - tx) + d * tx) * ty;
}

// ───────────────────────────────────────── bilinear sampling at given points (planar maps)
// O [channels × points]: A [channels × h × w] at the points B [points × 2] (x, y in pixels, centres at +0.5,
// zero outside, as grid_sample with align_corners false and zero padding, in pixel units).
// P: channels · points, h, w, points, offset of A, offset of O
@compute @workgroup_size(256)
fn sample_bilinear(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[0]) {
        return;
    }
    let h = i32(P[1]);
    let w = i32(P[2]);
    let pts = P[3];
    let c = e / pts;
    let p = e - c * pts;
    let fx = B[2u * p] - 0.5;
    let fy = B[2u * p + 1u] - 0.5;
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let base = P[4] + c * u32(h * w);
    var v = 0.0;
    for (var dy = 0; dy < 2; dy++) {
        for (var dx = 0; dx < 2; dx++) {
            let y = y0 + dy;
            let x = x0 + dx;
            if (y >= 0 && y < h && x >= 0 && x < w) {
                let wy = select(1.0 - ty, ty, dy == 1);
                let wx = select(1.0 - tx, tx, dx == 1);
                v += wy * wx * A[base + u32(y * w + x)];
            }
        }
    }
    O[P[5] + e] = v;
}

// ───────────────────────────────────────── transpose
// O [cols × rows] (from its offset) = A [rows × cols] (from its offset) transposed. P: rows, cols, offset of A,
// offset of O, total.
@compute @workgroup_size(256)
fn transpose(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    if (e >= P[4]) {
        return;
    }
    let rows = P[0];
    let cols = P[1];
    let c = e / rows;
    let r = e % rows;
    O[P[3] + e] = A[P[2] + r * cols + c];
}

// ───────────────────────────────────────── multi-scale deformable attention (Deformable DETR), sampling part
// One thread per (query, channel). Values A [tokens × d] (the levels one after the other, token-major), sampling
// offsets B [queries × heads × levels × points × 2] (in cells of each level), weights C [queries × heads × levels ×
// points] (after the softmax). The reference point of a query is the centre of its own cell (the queries are the
// tokens of the levels); a sample is read bilinearly, zero outside (grid_sample, align_corners false).
// O [queries × d]. P: queries, d, heads, levels, points, then per level h, w, first token (levels · 3 values).
@compute @workgroup_size(256)
fn deform_attention(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = lin(id);
    let nq = P[0];
    let d = P[1];
    if (e >= nq * d) {
        return;
    }
    let heads = P[2];
    let levels = P[3];
    let points = P[4];
    let q = e / d;
    let c = e % d;
    let h = c / (d / heads);
    // the cell of the query in its own level
    var rx = 0.0;
    var ry = 0.0;
    for (var l = 0u; l < levels; l++) {
        let lh = P[5u + 3u * l];
        let lw = P[6u + 3u * l];
        let s0 = P[7u + 3u * l];
        if (q >= s0 && q < s0 + lh * lw) {
            let t = q - s0;
            rx = (f32(t % lw) + 0.5) / f32(lw);
            ry = (f32(t / lw) + 0.5) / f32(lh);
        }
    }
    var acc = 0.0;
    for (var l = 0u; l < levels; l++) {
        let lh = P[5u + 3u * l];
        let lw = P[6u + 3u * l];
        let s0 = P[7u + 3u * l];
        for (var p = 0u; p < points; p++) {
            let i = ((q * heads + h) * levels + l) * points + p;
            let a = C[i];
            let px = (rx + B[2u * i] / f32(lw)) * f32(lw) - 0.5;
            let py = (ry + B[2u * i + 1u] / f32(lh)) * f32(lh) - 0.5;
            let x0 = floor(px);
            let y0 = floor(py);
            let tx = px - x0;
            let ty = py - y0;
            for (var k = 0u; k < 4u; k++) {
                let dx = k & 1u;
                let dy = k >> 1u;
                let xx = i32(x0) + i32(dx);
                let yy = i32(y0) + i32(dy);
                let f = select(1.0 - tx, tx, dx == 1u) * select(1.0 - ty, ty, dy == 1u);
                if (xx >= 0 && yy >= 0 && xx < i32(lw) && yy < i32(lh)) {
                    acc += a * f * A[(s0 + u32(yy) * lw + u32(xx)) * d + c];
                }
            }
        }
    }
    O[e] = acc;
}

// ───────────────────────────────────────── attention mask from mask logits (masked attention, Mask2Former)
// One group per query row: A [rows × n] mask logits (resized to the keys); a key is blocked where the logit is below
// 0 (sigmoid < 0.5), unless the whole row would be blocked. O [heads × rows × n] additive bias (0 or −1e30), the same
// for every head. P: rows, n, heads.
@compute @workgroup_size(256)
fn mask_bias(@builtin(local_invocation_id) li: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    let row = g.x + g.y * 65535u;
    let rows = P[0];
    if (row >= rows) {
        return;
    }
    let n = P[1];
    let heads = P[2];
    var open = 0.0;
    for (var j = li.x; j < n; j += 256u) {
        open += select(0.0, 1.0, A[row * n + j] >= 0.0);
    }
    let any = reduce_sum(li.x, open) > 0.0;
    for (var j = li.x; j < n; j += 256u) {
        let v = select(0.0, -1.0e30, any && A[row * n + j] < 0.0);
        for (var h = 0u; h < heads; h++) {
            O[(h * rows + row) * n + j] = v;
        }
    }
}
