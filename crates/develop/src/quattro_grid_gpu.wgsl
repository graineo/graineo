// Quattro below the high-ISO chain on the card (quattro_grid_gpu.rs): the colour cells of the denoised grid enlarged
// 2x, the detail of the top layer added to the brightness, then the local contrast on L* (Laplacian pyramid).
// Each kernel mirrors one loop of the processor reference (quattro.rs `grid_counts`, quattro_nr.rs `enlarge`,
// quattro_color.rs `local_contrast`); bindings: gpu_kernels.rs.

// Bicubic weight of quattro_nr::enlarge (a = -0.75).
fn cubic(d0: f32) -> f32 {
    let a = -0.75;
    let d = abs(d0);
    if (d <= 1.0) {
        return ((a + 2.0) * d - (a + 3.0)) * d * d + 1.0;
    } else if (d < 2.0) {
        return ((a * d - 5.0 * a) * d + 8.0 * a) * d - 4.0 * a;
    }
    return 0.0;
}

// Source position of output coordinate `x` on a grid of `n` cells: first tap (unclamped) and fraction.
fn tap_start(x: u32) -> vec2<f32> {
    let s = (f32(x) + 0.5) * 0.5 - 0.5;
    let i = floor(s);
    return vec2<f32>(i, s - i);
}

fn cell(j: i32, n: u32) -> u32 {
    return u32(clamp(j, 0, i32(n) - 1));
}

// Horizontal pass of the enlargement, four planes (`c` = plane) of gw x gh cells → w x gh.
// A: cells (4 planes of gw · gh).  P: w, gw, gh
@compute @workgroup_size(256)
fn enlarge_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let gw = u32(P[1]);
    let gh = u32(P[2]);
    if (i >= 4u * gh * w) { return; }
    let x = i % w;
    let row = i / w; // plane · gh + y
    let ts = tap_start(x);
    let j = i32(ts.x);
    let t = ts.y;
    let base = row * gw;
    let v0 = A[base + cell(j - 1, gw)];
    let v1 = A[base + cell(j, gw)];
    let v2 = A[base + cell(j + 1, gw)];
    let v3 = A[base + cell(j + 2, gw)];
    O[i] = cubic(1.0 + t) * v0 + cubic(t) * v1 + cubic(1.0 - t) * v2 + cubic(2.0 - t) * v3;
}

// Stored top-layer value `i` (16 bit, two per word) above black, in counts.
fn top_full(i: u32) -> f32 {
    let word = bitcast<u32>(B[i / 2u]);
    let v = select(word & 0xffffu, word >> 16u, (i & 1u) == 1u);
    return (f32(v) - P[5]) * P[6];
}

fn vertical(plane: u32, y: u32, x: u32, w: u32, gh: u32) -> f32 {
    let ts = tap_start(y);
    let j = i32(ts.x);
    let t = ts.y;
    let base = plane * gh * w;
    let v0 = C[base + cell(j - 1, gh) * w + x];
    let v1 = C[base + cell(j, gh) * w + x];
    let v2 = C[base + cell(j + 1, gh) * w + x];
    let v3 = C[base + cell(j + 2, gh) * w + x];
    return cubic(1.0 + t) * v0 + cubic(t) * v1 + cubic(1.0 - t) * v2 + cubic(2.0 - t) * v3;
}

// Range of the 2 x 2 cells around output pixel (x, y) (quattro_nr::enlarge_limited).
fn limit(plane: u32, v: f32, y: u32, x: u32, gw: u32, gh: u32) -> f32 {
    let sy = i32(floor((f32(y) + 0.5) * 0.5 - 0.5));
    let sx = i32(floor((f32(x) + 0.5) * 0.5 - 0.5));
    let y0 = cell(sy, gh);
    let y1 = cell(sy + 1, gh);
    let x0 = cell(sx, gw);
    let x1 = cell(sx + 1, gw);
    let base = plane * gh * gw;
    let a = A[base + y0 * gw + x0];
    let b = A[base + y0 * gw + x1];
    let c = A[base + y1 * gw + x0];
    let d = A[base + y1 * gw + x1];
    return clamp(v, min(min(min(a, b), c), d), max(max(max(a, b), c), d));
}

// Vertical pass, then the detail of the top layer on the brightness (grid_counts).
// A: cells, B: stored top layer (u16 pairs), C: horizontal pass.  P: w, h, gw, gh, limited, black, gain, floor, add
@compute @workgroup_size(256)
fn detail(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    if (i >= w * h) { return; }
    let gw = u32(P[2]);
    let gh = u32(P[3]);
    let x = i % w;
    let y = i / w;
    var o = array<f32, 4>();
    for (var c = 0u; c < 4u; c++) {
        var v = vertical(c, y, x, w, gh);
        if (P[4] > 0.5) {
            v = limit(c, v, y, x, gw, gh);
        }
        o[c] = v;
    }
    let yl = 0.299 * o[0] + 0.587 * o[1] + 0.114 * o[2];
    let dy = (top_full(i) - o[3]) * max(yl, 0.0) / max(o[3], P[7]);
    if (P[8] > 0.5) {
        for (var c = 0u; c < 3u; c++) {
            O[i * 3u + c] = o[c] + dy;
        }
    } else {
        var f = 1.0;
        if (yl > 0.0) {
            f = max((yl + dy) / yl, 0.0);
        }
        for (var c = 0u; c < 3u; c++) {
            O[i * 3u + c] = o[c] * f;
        }
    }
}

// fastmath::cbrt_pos
fn cbrt_pos(x: f32) -> f32 {
    var y = bitcast<f32>(bitcast<u32>(x) / 3u + 709921077u);
    for (var k = 0; k < 2; k++) {
        let y3 = y * y * y;
        y = y * (y3 + 2.0 * x) / (2.0 * y3 + x);
    }
    return y;
}

const LAB_D: f32 = 0.20689655172413793; // 6/29

fn lab_f(t: f32) -> f32 {
    if (t > LAB_D * LAB_D * LAB_D) {
        return cbrt_pos(t);
    }
    return t / (3.0 * LAB_D * LAB_D) + 4.0 / 29.0;
}

fn lab_finv(v: f32) -> f32 {
    if (v > LAB_D) {
        return v * v * v;
    }
    return 3.0 * LAB_D * LAB_D * (v - 4.0 / 29.0);
}

// RGB counts → L* (O) and a*, b* (O2).  A: rgb.  P: n, fwd[9]
@compute @workgroup_size(256)
fn lab(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    let p = vec3<f32>(A[i * 3u], A[i * 3u + 1u], A[i * 3u + 2u]);
    var f = array<f32, 3>();
    for (var r = 0u; r < 3u; r++) {
        f[r] = lab_f(P[1u + r * 3u] * p.x + P[2u + r * 3u] * p.y + P[3u + r * 3u] * p.z);
    }
    O[i] = 116.0 * f[1] - 16.0;
    O2[i * 2u] = 500.0 * (f[0] - f[1]);
    O2[i * 2u + 1u] = 200.0 * (f[1] - f[2]);
}

const K0: f32 = 0.0625;
const K1: f32 = 0.25;
const K2: f32 = 0.375;

fn tap5(v0: f32, v1: f32, v2: f32, v3: f32, v4: f32) -> f32 {
    return K0 * v0 + K1 * v1 + K2 * v2 + K1 * v3 + K0 * v4;
}

// One pyramid step down, rows: binomial at the even columns.  A: level (w x h).  P: w, h, w2
@compute @workgroup_size(256)
fn shrink_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = i32(P[0]);
    let h = u32(P[1]);
    let w2 = u32(P[2]);
    if (i >= w2 * h) { return; }
    let y = i / w2;
    let x = 2 * i32(i % w2);
    let r = y * u32(w);
    O[i] = tap5(A[r + u32(clamp(x - 2, 0, w - 1))], A[r + u32(clamp(x - 1, 0, w - 1))], A[r + u32(x)], A[r + u32(clamp(x + 1, 0, w - 1))], A[r + u32(clamp(x + 2, 0, w - 1))]);
}

// Columns: binomial at the even rows.  A: row pass (w2 x h).  P: w2, h, h2
@compute @workgroup_size(256)
fn shrink_cols(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w2 = u32(P[0]);
    let h = i32(P[1]);
    let h2 = u32(P[2]);
    if (i >= w2 * h2) { return; }
    let x = i % w2;
    let y = 2 * i32(i / w2);
    O[i] = column_taps(y, h, w2, x);
}

fn column_taps(y: i32, h: i32, w2: u32, x: u32) -> f32 {
    return tap5(A[u32(clamp(y - 2, 0, h - 1)) * w2 + x], A[u32(clamp(y - 1, 0, h - 1)) * w2 + x], A[u32(y) * w2 + x], A[u32(clamp(y + 1, 0, h - 1)) * w2 + x], A[u32(clamp(y + 2, 0, h - 1)) * w2 + x]);
}

// The coarser level stuffed onto the even positions of the finer one (0 elsewhere); plane 0 = ones, 1 = A, 2 = B.
fn stuffed(plane: u32, x: i32, y: i32, aw: u32) -> f32 {
    if ((x & 1) != 0 || (y & 1) != 0) {
        return 0.0;
    }
    if (plane == 0u) {
        return 1.0;
    }
    let j = u32(y / 2) * aw + u32(x / 2);
    if (plane == 1u) {
        return A[j];
    }
    return B[j];
}

// Enlarging two levels, rows (quattro_color::enlarge_pair).  A: lower, B: accumulated (aw wide).  P: aw, lw, lh
@compute @workgroup_size(256)
fn up_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let aw = u32(P[0]);
    let lw = i32(P[1]);
    let lh = u32(P[2]);
    let n = u32(lw) * lh;
    if (i >= 3u * n) { return; }
    let plane = i / n;
    let k = i % n;
    let y = i32(k / u32(lw));
    let x = i32(k % u32(lw));
    O[i] = tap5(stuffed(plane, clamp(x - 2, 0, lw - 1), y, aw), stuffed(plane, clamp(x - 1, 0, lw - 1), y, aw), stuffed(plane, x, y, aw), stuffed(plane, clamp(x + 1, 0, lw - 1), y, aw), stuffed(plane, clamp(x + 2, 0, lw - 1), y, aw));
}

fn up_col(plane: u32, y: i32, x: u32, lw: u32, lh: i32) -> f32 {
    let b = plane * lw * u32(lh);
    return tap5(A[b + u32(clamp(y - 2, 0, lh - 1)) * lw + x], A[b + u32(clamp(y - 1, 0, lh - 1)) * lw + x], A[b + u32(y) * lw + x], A[b + u32(clamp(y + 1, 0, lh - 1)) * lw + x], A[b + u32(clamp(y + 2, 0, lh - 1)) * lw + x]);
}

// Columns, normalising, and the amplified detail of this level (pyramid_amplify).  A: row pass, B: level.
// P: lw, lh, gain, soft
@compute @workgroup_size(256)
fn up_amplify(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let lw = u32(P[0]);
    let lh = i32(P[1]);
    if (i >= lw * u32(lh)) { return; }
    let x = i % lw;
    let y = i32(i / lw);
    let m = up_col(0u, y, x, lw, lh);
    let up_lo = up_col(1u, y, x, lw, lh) / m;
    let up_acc = up_col(2u, y, x, lw, lh) / m;
    let d = B[i] - up_lo;
    let g = P[2];
    let soft = P[3];
    O[i] = up_acc + d * (1.0 + (g - 1.0) / (1.0 + (d / soft) * (d / soft)));
}

// L*, a*, b* → RGB counts, in place.  A: new L*, B: a*b*.  P: n, back[9]
@compute @workgroup_size(256)
fn lab_back(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    let fy = (A[i] + 16.0) / 116.0;
    let xyz = vec3<f32>(lab_finv(fy + B[i * 2u] / 500.0), lab_finv(fy), lab_finv(fy - B[i * 2u + 1u] / 200.0));
    for (var r = 0u; r < 3u; r++) {
        O[i * 3u + r] = P[1u + r * 3u] * xyz.x + P[2u + r * 3u] * xyz.y + P[3u + r * 3u] * xyz.z;
    }
}
