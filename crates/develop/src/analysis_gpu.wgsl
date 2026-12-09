// Analyses of a whole image on the card (analysis_gpu.rs): Fill Light map, dehaze grid, tone equalizer cell means.
// Each kernel mirrors one loop of the processor reference (filllight.rs, dehaze.rs, tone_eq.rs); bindings: gpu_kernels.rs.

var<workgroup> partial: array<f32, 256>;

fn plane_at(x: i32, y: i32, w: i32, h: i32) -> f32 {
    return A[u32(clamp(y, 0, h - 1) * w + clamp(x, 0, w - 1))];
}

// Fill Light log luminance: 1024 · ln(clamp(Y) + 30), Y = P[2..5] · rgb.  P: n, -, wr, wg, wb
@compute @workgroup_size(256)
fn fill_luma(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    let y = P[2] * A[i * 3u] + P[3] * A[i * 3u + 1u] + P[4] * A[i * 3u + 2u];
    O[i] = 1024.0 * log(clamp(y, 0.0, 32767.0) + 30.0);
}

// 2 × 2 mean (edges clamped).  P: w, h (source), ow, oh
@compute @workgroup_size(256)
fn fill_down(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let ow = u32(P[2]);
    if (i >= ow * u32(P[3])) { return; }
    let w = i32(P[0]);
    let h = i32(P[1]);
    let x = i32(i % ow) * 2;
    let y = i32(i / ow) * 2;
    O[i] = 0.25 * (plane_at(x, y, w, h) + plane_at(x + 1, y, w, h) + plane_at(x, y + 1, w, h) + plane_at(x + 1, y + 1, w, h));
}

fn binomial_at(x: i32, y: i32, w: i32, h: i32, src: u32) -> f32 {
    var r = array<f32, 3>();
    for (var k = 0; k < 3; k++) {
        let yy = y - 1 + k;
        if (src == 0u) {
            r[k] = plane_at(x - 1, yy, w, h) + 2.0 * plane_at(x, yy, w, h) + plane_at(x + 1, yy, w, h);
        } else {
            r[k] = b_at(x - 1, yy, w, h) + 2.0 * b_at(x, yy, w, h) + b_at(x + 1, yy, w, h);
        }
    }
    return (r[0] + 2.0 * r[1] + r[2]) / 16.0;
}

fn b_at(x: i32, y: i32, w: i32, h: i32) -> f32 {
    return B[u32(clamp(y, 0, h - 1) * w + clamp(x, 0, w - 1))];
}

// Binomial 3 × 3 of the coarsest level.  P: w, h
@compute @workgroup_size(256)
fn fill_binomial(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    if (i >= w * u32(P[1])) { return; }
    O[i] = binomial_at(i32(i % w), i32(i / w), i32(w), i32(P[1]), 0u);
}

// One level of the recombination: (1 − wi) · upsampled accumulator (A, aw × ah) + wi · binomial of the level (B).
// P: aw, ah, lw, lh, wi
@compute @workgroup_size(256)
fn fill_blend(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let lw = u32(P[2]);
    let lh = u32(P[3]);
    if (i >= lw * lh) { return; }
    let aw = i32(P[0]);
    let ah = i32(P[1]);
    let sx = P[0] / P[2];
    let sy = P[1] / P[3];
    let fx = (f32(i % lw) + 0.5) * sx - 0.5;
    let fy = (f32(i / lw) + 0.5) * sy - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let xi = i32(x0);
    let yi = i32(y0);
    let top = plane_at(xi, yi, aw, ah) * (1.0 - tx) + plane_at(xi + 1, yi, aw, ah) * tx;
    let bot = plane_at(xi, yi + 1, aw, ah) * (1.0 - tx) + plane_at(xi + 1, yi + 1, aw, ah) * tx;
    let up = top * (1.0 - ty) + bot * ty;
    let wi = P[4];
    O[i] = (1.0 - wi) * up + wi * binomial_at(i32(i % lw), i32(i / lw), i32(lw), i32(lh), 1u);
}

// Local variance input: min((l − b)² / 1024, 32767).  A = l, B = b.  P: n
@compute @workgroup_size(256)
fn fill_dev2(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    let d = A[i] - B[i];
    O[i] = min(d * d / 1024.0, 32767.0);
}

// Local spread: 32 · sqrt(max(v, 0) + 64).  P: n
@compute @workgroup_size(256)
fn fill_spread(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    O[i] = 32.0 * sqrt(max(A[i], 0.0) + 64.0);
}

// Sum of A in groups of 256: O[P[1] + group] = sum.  P: n, offset
@compute @workgroup_size(256)
fn reduce_sum(@builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let group = wid.x + wid.y * nw.x;
    let i = group * 256u + lid.x;
    var v = 0.0;
    if (i < u32(P[0])) { v = A[i]; }
    partial[lid.x] = v;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s >> 1u) {
        if (lid.x < s) { partial[lid.x] += partial[lid.x + s]; }
        workgroupBarrier();
    }
    if (lid.x == 0u) { O[u32(P[1]) + group] = partial[0]; }
}

// The map: (l − b) · k / s − (l − shift), clamped.  A = l, B = b, C = s, D = [sum l, sum s].  P: n
@compute @workgroup_size(256)
fn fill_final(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let n = P[0];
    if (i >= u32(n)) { return; }
    let mean = D[0] / n;
    let shift = mean + trunc((6761.44 - mean) / 2.0 + 512.0);
    let k = 32.0 * sqrt(D[1] / n);
    let l = A[i];
    O[i] = clamp((l - B[i]) * k / C[i] - (l - shift), -32767.0, 32767.0);
}

// Dehaze grid: mean RGB per cell.  P: w, h, gw, gh
@compute @workgroup_size(256)
fn haze_cells(@builtin(global_invocation_id) id: vec3<u32>) {
    let k = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    let gw = u32(P[2]);
    let gh = u32(P[3]);
    if (k >= gw * gh) { return; }
    let gx = k % gw;
    let gy = k / gw;
    let x0 = gx * w / gw;
    let y0 = gy * h / gh;
    let x1 = min(max((gx + 1u) * w / gw, x0 + 1u), w);
    let y1 = min(max((gy + 1u) * h / gh, y0 + 1u), h);
    var acc = vec3<f32>(0.0);
    for (var y = y0; y < y1; y++) {
        for (var x = x0; x < x1; x++) {
            let i = (y * w + x) * 3u;
            acc += vec3<f32>(A[i], A[i + 1u], A[i + 2u]);
        }
    }
    let n = f32(max((x1 - x0) * (y1 - y0), 1u));
    O[k * 3u] = acc.x / n;
    O[k * 3u + 1u] = acc.y / n;
    O[k * 3u + 2u] = acc.z / n;
}

// Tone equalizer: mean log2 brightness per cell.  P: w, h, gw, gh, cell, floor
@compute @workgroup_size(256)
fn tone_cells(@builtin(global_invocation_id) id: vec3<u32>) {
    let k = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    let gw = u32(P[2]);
    let gh = u32(P[3]);
    let cell = u32(P[4]);
    let floor_v = P[5];
    if (k >= gw * gh) { return; }
    let cx = k % gw;
    let cy = k / gw;
    var s = 0.0;
    var n = 0.0;
    for (var y = cy * cell; y < min((cy + 1u) * cell, h); y++) {
        for (var x = cx * cell; x < min((cx + 1u) * cell, w); x++) {
            let i = (y * w + x) * 3u;
            let r = A[i];
            let g = A[i + 1u];
            let b = A[i + 2u];
            s += log2(max(sqrt((r * r + g * g + b * b) * (1.0 / 3.0)), floor_v));
            n += 1.0;
        }
    }
    if (n > 0.0) { O[k] = s / n; } else { O[k] = log2(floor_v); }
}
