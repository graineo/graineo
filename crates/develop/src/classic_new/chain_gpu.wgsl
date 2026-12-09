// Classic chain on the card (`chain_gpu.rs`): the highlight step (`dcraw::highlights_gray`) and the speckle removal
// (`despeckle::run`) on the interleaved codes (i32, three per pixel). Each kernel follows its processor reference.

// job: w, h, then per kernel (see `chain_gpu.rs`)
@group(0) @binding(0) var<storage, read> job: array<u32>;
@group(0) @binding(1) var<storage, read_write> img: array<i32>;
@group(0) @binding(2) var<storage, read_write> aux: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> out: array<i32>;
@group(0) @binding(4) var<storage, read_write> wt: array<f32>;
fn wt_i(i: u32) -> i32 { return bitcast<i32>(wt[i]); }

fn short(v: i32) -> i32 { return (v << 16u) >> 16u; }
fn index(id: vec3<u32>, groups: vec3<u32>) -> u32 { return id.x + id.y * groups.x * 256u; }

// ---- highlights ----

// histogram of each layer over its 16-bit values (bin = value + 32768), for the clipping levels (`clip_limits`)
@compute @workgroup_size(256)
fn histogram(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let i = index(id, groups);
    if (i >= job[0] * job[1] * 3u) { return; }
    let v = short(img[i]);
    atomicAdd(&aux[(i % 3u) * 65536u + u32(v + 32768)], 1u);
}

// weight per pixel: smoothstep of the largest ratio layer / clipping level (job[2..5]: 1 / level or 0 = not clipped,
// job[5]: start as f32 bits)
@compute @workgroup_size(256)
fn weight(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let i = index(id, groups);
    if (i >= job[0] * job[1]) { return; }
    var r = 0.0;
    for (var c = 0u; c < 3u; c++) {
        let inv = bitcast<f32>(job[2u + c]);
        if (inv != 0.0) { r = max(r, f32(short(img[i * 3u + c])) * inv); }
    }
    let start = bitcast<f32>(job[5]);
    var t = 0.0;
    if (r > start) {
        let x = min((r - start) / (1.0 - start), 1.0);
        t = x * x * (3.0 - 2.0 * x);
    }
    wt[i] = t;
}

// the weight spreads to the neighbours: largest weight within job[6] pixels, rows (wt → out as f32 bits) …
@compute @workgroup_size(256)
fn spread_rows(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let i = index(id, groups);
    let w = job[0];
    if (i >= w * job[1]) { return; }
    let x = i % w;
    let r = job[6];
    let row = i - x;
    var m = 0.0;
    for (var xx = select(0u, x - r, x >= r); xx <= min(x + r, w - 1u); xx++) { m = max(m, wt[row + xx]); }
    out[i] = bitcast<i32>(m);
}

// … then columns (out → wt)
@compute @workgroup_size(256)
fn spread_columns(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let i = index(id, groups);
    let w = job[0];
    let h = job[1];
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    let r = job[6];
    var m = 0.0;
    for (var yy = select(0u, y - r, y >= r); yy <= min(y + r, h - 1u); yy++) { m = max(m, bitcast<f32>(out[yy * w + x])); }
    wt[i] = m;
}

// fade into grey: mean of the layers plus job[7] (f32 bits) of the distance to the largest layer
@compute @workgroup_size(256)
fn fade(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let i = index(id, groups);
    if (i >= job[0] * job[1]) { return; }
    let t = wt[i];
    if (t <= 0.0) { return; }
    let v = vec3<f32>(f32(short(img[i * 3u])), f32(short(img[i * 3u + 1u])), f32(short(img[i * 3u + 2u])));
    let mx = max(v.x, max(v.y, v.z));
    let mean = (v.x + v.y + v.z) / 3.0;
    let gray = mean + bitcast<f32>(job[7]) * (mx - mean);
    for (var c = 0u; c < 3u; c++) {
        let x = v[c] + t * (gray - v[c]);
        // Rust's `round` (half away from zero), then at most 32000, as i16
        let q = i32(sign(x) * floor(abs(x) + 0.5));
        img[i * 3u + c] = short(min(q, 32000));
    }
}

// ---- speckle removal: `img` is the image before the step (centre, left/right and the row below), `wt` (as i32)
// the previous pass, `out` takes this pass ----

fn at(b: u32, x: u32) -> vec3<i32> { return vec3<i32>(img[b + x * 3u], img[b + x * 3u + 1u], img[b + x * 3u + 2u]); }
// the processed row above, from the previous pass
fn done(b: u32, x: u32) -> vec3<i32> { return vec3<i32>(wt_i(b + x * 3u), wt_i(b + x * 3u + 1u), wt_i(b + x * 3u + 2u)); }
fn bright(p: vec3<i32>) -> i32 { return p.x + p.z + 2 * p.y; }

// `take_over`
fn take_over(c: vec3<i32>, d: vec3<i32>, down: bool) -> vec3<i32> {
    let r0 = c.x;
    let g0 = c.y;
    let b0 = c.z;
    let a = d.x;
    var g = d.y;
    var b = d.z;
    var r: i32;
    if (select((a < r0), (a > r0), down)) {
        let q = (r0 - a) >> 2u;
        r = r0 - q;
        g -= q;
        b -= q;
    } else {
        r = a;
    }
    var gg: i32;
    if (select((g < g0), (g > g0), down)) {
        let q = (2 * g0 - 2 * g) >> 2u;
        r -= q;
        b -= q;
        gg = g0 - q;
    } else {
        gg = g;
    }
    var bb: i32;
    if (select((b < b0), (b > b0), down)) {
        let q = (b0 - b) >> 2u;
        r -= q;
        gg -= q;
        bb = b0 - q;
    } else {
        bb = b;
    }
    return vec3<i32>(short(r), short(gg), short(bb));
}

// `row_new` for one pixel
fn speckle_new(top: u32, row: u32, bottom: u32, x: u32) {
    let c = at(row, x);
    let lc = bright(c);
    let l = at(row, x - 1u);
    let r = at(row, x + 1u);
    let ll = bright(l);
    let lr = bright(r);
    let u = done(top, x);
    let d = at(bottom, x);
    let lu = bright(u);
    let ld = bright(d);
    let diag = array<vec3<i32>, 4>(done(top, x - 1u), done(top, x + 1u), at(bottom, x - 1u), at(bottom, x + 1u));
    let ld4 = array<i32, 4>(bright(diag[0]), bright(diag[1]), bright(diag[2]), bright(diag[3]));
    let cv = array<i32, 4>(ll, lr, lu, ld);
    let cp = array<vec3<i32>, 4>(l, r, u, d);
    var o: vec3<i32>;
    if (ll < lc && lr < lc) {
        let m4 = max(max(max(ll, lr), max(lu, ld)), 5);
        let half = (lc >> 1u) + 10;
        let overbright = m4 < lc && (c.x > half || c.y > half || c.z > half);
        if (!(m4 * 2 < lc || overbright)) { return; }
        let md = max(max(max(ld4[0], ld4[1]), max(ld4[2], ld4[3])), 5);
        if (!((overbright && md < lc) || md * 2 < lc)) { return; }
        var donor = d;
        if (m4 < md) {
            donor = diag[3];
            for (var k = 0u; k < 4u; k++) { if (ld4[k] == md) { donor = diag[k]; break; } }
        } else {
            for (var k = 0u; k < 4u; k++) { if (cv[k] == m4) { donor = cp[k]; break; } }
        }
        o = take_over(c, donor, true);
    } else if (lc < ll && lc < lr) {
        let min_ud = min(lu, ld);
        if (!(lc < min_ud)) { return; }
        let min_cross = min(min(min_ud, ll), lr);
        let min_diag = min(min(ld4[0], ld4[1]), min(ld4[2], ld4[3]));
        if (!(lc < min_diag)) { return; }
        var donor = d;
        if (min_diag < min_cross) {
            donor = diag[3];
            for (var k = 0u; k < 4u; k++) { if (ld4[k] == min_diag) { donor = diag[k]; break; } }
        } else {
            for (var k = 0u; k < 4u; k++) { if (cv[k] == min_cross) { donor = cp[k]; break; } }
        }
        o = take_over(c, donor, false);
    } else {
        return;
    }
    out[row + x * 3u] = o.x;
    out[row + x * 3u + 1u] = o.y;
    out[row + x * 3u + 2u] = o.z;
}

// `row_old` for one pixel (per layer)
fn speckle_old(top: u32, row: u32, bottom: u32, x: u32) {
    for (var ch = 0u; ch < 3u; ch++) {
        let v = img[row + x * 3u + ch];
        let l = img[row + (x - 1u) * 3u + ch];
        let r = img[row + (x + 1u) * 3u + ch];
        let n0 = wt_i(top + x * 3u + ch);
        let n1 = img[bottom + x * 3u + ch];
        let n2 = wt_i(top + (x - 1u) * 3u + ch);
        let n3 = wt_i(top + (x + 1u) * 3u + ch);
        let n4 = img[bottom + (x - 1u) * 3u + ch];
        let n5 = img[bottom + (x + 1u) * 3u + ch];
        if (v > l && v > r) {
            let m = max(max(max(n0, n1), max(n2, n3)), max(n4, n5));
            if (v > m) { out[row + x * 3u + ch] = max(max(m, l), r); }
        } else if (v < l && v < r) {
            let m = min(min(min(n0, n1), min(n2, n3)), min(n4, n5));
            if (v < m) { out[row + x * 3u + ch] = min(min(m, l), r); }
        }
    }
}

// One pass over all rows at once, each row with the row above from the previous pass (`prev`, in `out` at the start
// of the pass, copied by the host): the sequential result is the only fixed point, reached once a pass changes nothing
// (speckles above each other chain through few rows). job[2]: 0 = new way, 1 = old way. aux[0] counts the changed
// values of this pass against `prev`.
@compute @workgroup_size(256)
fn despeckle(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let w = job[0];
    let h = job[1];
    let i = index(id, groups);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    let stride = w * 3u;
    let row = y * stride;
    // start from the image before the step; the pass writes only replaced pixels
    var before = vec3<i32>(wt_i(row + x * 3u), wt_i(row + x * 3u + 1u), wt_i(row + x * 3u + 2u));
    for (var c = 0u; c < 3u; c++) { out[row + x * 3u + c] = img[row + x * 3u + c]; }
    if (y >= 1u && y + 1u < h && x >= 1u && x + 1u < w) {
        if (job[2] == 0u) { speckle_new((y - 1u) * stride, row, (y + 1u) * stride, x); } else { speckle_old((y - 1u) * stride, row, (y + 1u) * stride, x); }
    }
    let now = vec3<i32>(out[row + x * 3u], out[row + x * 3u + 1u], out[row + x * 3u + 2u]);
    if (any(now != before)) { atomicAdd(&aux[0], 1u); }
}
