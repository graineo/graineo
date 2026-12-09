// Classic range-based reconstruction on the card (`region_gpu.rs`): the full-size brightness smoothing, i.e. the
// diffusion passes (`region_filter::diffusion_*`) and the removal of single bright peaks (`region_filter::peaks`).
// Each kernel writes exactly the pixels its processor reference writes; the others keep the destination's content.

// job: w, h, mode (0 noise model, 1 fixed), model a, model b, fixed k² (f32 bits), lambda (f32 bits), zero,
// number of band ends, then the band ends (rows whose last column the reference sets to 0)
@group(0) @binding(0) var<storage, read> job: array<u32>;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<f32>;

fn index(id: vec3<u32>, groups: vec3<u32>) -> u32 { return id.x + id.y * groups.x * 256u; }

fn is_band_end(y: u32) -> bool {
    for (var k = 0u; k < job[8]; k++) {
        if (job[9u + k] == y) { return true; }
    }
    return false;
}

// Products rounded on their own and corrected divisions: the card then computes exactly what the processor computes
// (the compiler would fuse `a * b + c`; ORing the zero job[7] keeps a product a separate value).
fn kept(v: f32) -> f32 { return bitcast<f32>(bitcast<u32>(v) | job[7]); }
fn rounded_mul(a: f32, b: f32) -> f32 { return kept(a * b); }
fn div_exact(a: f32, b: f32) -> f32 {
    let q = bitcast<f32>(bitcast<u32>(a / b) | job[7]);
    let r = fma(-q, b, a);
    return q + r / b;
}

fn conducted(d: f32, kk: f32) -> f32 { return div_exact(1.0, rounded_mul(rounded_mul(d, d), kk) + 1.0); }

// one diffusion pass (`diffusion_band` over all bands): src = this pass's input, dst = the output buffer
@compute @workgroup_size(256)
fn diffuse(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let w = job[0];
    let h = job[1];
    let i = index(id, groups);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    if (y >= h - 1u) { return; }
    if (x == 0u) {
        // the first column takes the first value of the next input row (the last band's last row its own)
        if (y == h - 2u) { dst[i] = src[i]; } else { dst[i] = src[i + w]; }
        return;
    }
    if (x == w - 1u) {
        if (is_band_end(y)) { dst[i] = 0.0; }
        return;
    }
    if (y == 0u) { return; }
    let c = src[i];
    var kk: f32;
    if (job[2] == 0u) {
        let k = div_exact(1.0, rounded_mul(bitcast<f32>(job[4]), c) + bitcast<f32>(job[3]));
        kk = rounded_mul(k, k);
    } else {
        kk = bitcast<f32>(job[5]);
    }
    let du = src[i - w] - c;
    let dd = src[i + w] - c;
    let dr = src[i + 1u] - c;
    let dl = src[i - 1u] - c;
    // the partial sums kept as well: the compiler may otherwise regroup the four terms
    let sum = kept(kept(kept(rounded_mul(conducted(dl, kk), dl) + rounded_mul(conducted(dr, kk), dr)) + rounded_mul(conducted(dd, kk), dd)) + rounded_mul(conducted(du, kk), du));
    dst[i] = rounded_mul(sum, bitcast<f32>(job[6])) + c;
}

fn mx(a: f32, b: f32) -> f32 { if (a > b) { return a; } return b; }
fn column_max(i: u32, w: u32) -> f32 { return mx(src[i + w], mx(src[i], src[i - w])); }

// `peaks`: written one row late, rows 0 … h−3, columns 0 … w−3
@compute @workgroup_size(256)
fn peaks(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let w = job[0];
    let h = job[1];
    let i = index(id, groups);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    if (y + 3u > h || x + 3u > w) { return; }
    if (x == 0u) { dst[i] = src[i + w]; return; }
    if (y == 0u) { dst[i] = src[i]; return; }
    let c = src[i];
    let center = column_max(i, w);
    let links = column_max(i - 1u, w);
    let right = column_max(i + 1u, w);
    var v = c;
    if (c == center && c > links && c > right) {
        v = mx(src[i + w], mx(src[i - w], mx(right, links)));
    }
    dst[i] = v;
}
