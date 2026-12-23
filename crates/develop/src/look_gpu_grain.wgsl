// Kernels of the film grain without a film on the card (free_grain_gpu.rs). Each follows `free_grain.rs` and the
// grain kernel of the film model (`spektrafilm_model::grain`: `apply_grain_hashed`, `apply_grain_classes`) step by
// step; the grain of a pixel comes from its position in the full picture (same hash as the processor), so the card
// puts the same grains in the same places.
//
// Parameters: 0 pixels, 1 width, 2/3/4 origin x, y and full width of the hash, f5 particles per pixel, f6 density
// range, f7 uniformity, 8 size class, f9 variance factor of the class, 10 table steps, 11 table stride.
// u0 / f7 = the image (16 bit packed / encoded floats), f1 = result of the kernel, f2 = class table, f3 = grain.

// 16-bit value number `k` of the packed image (as in look_gpu_chain.wgsl; every module is a shader of its own).
fn v16(k: u32) -> u32 {
    let word = u0[k / 2u];
    return select(word & 0xffffu, word >> 16u, (k & 1u) == 1u);
}

fn fg_pcg(state: u32) -> u32 {
    let s = state * 747796405u + 2891336453u;
    let word = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (word >> 22u) ^ word;
}

fn fg_splitmix(x: u32) -> u32 {
    var z = x;
    z = (z ^ (z >> 16u)) * 0x85ebca6bu;
    z = (z ^ (z >> 13u)) * 0xc2b2ae35u;
    return z ^ (z >> 16u);
}

fn fg_normal(state: ptr<function, u32>) -> f32 {
    *state = fg_pcg(*state);
    let u1 = f32(*state) * (1.0 / 4294967296.0);
    *state = fg_pcg(*state);
    let u2 = f32(*state) * (1.0 / 4294967296.0);
    // the software log and cos of look_gpu_common.wgsl: the card's own are fast ones with errors of about 1e-4, enough
    // to move a pixel across a rounding of the particle count that the processor's functions do not cross
    let r = sqrt(-2.0 * LN_2 * flog2(max(u1, 1e-7)));
    return r * fsincos(TAU * u2).y;
}

// Density of the negative for a linear luminance (`free_grain::density`).
fn fg_density(y: f32, dmax: f32) -> f32 {
    return dmax - clamp(-log(max(y, 1e-6)) * 0.4342944819, 0.0, dmax);
}

fn fg_lum(r: f32, g: f32, b: f32) -> f32 {
    return 0.2126 * srgb_decode(r) + 0.7152 * srgb_decode(g) + 0.0722 * srgb_decode(b);
}

fn fg_lum_u16(i: u32) -> f32 {
    return fg_lum(f32(v16(3u * i)) / 65535.0, f32(v16(3u * i + 1u)) / 65535.0, f32(v16(3u * i + 2u)) / 65535.0);
}

fn fg_lum_f32(i: u32) -> f32 {
    return fg_lum(f7[3u * i], f7[3u * i + 1u], f7[3u * i + 2u]);
}

fn fg_position(i: u32) -> u32 {
    let w = pu(1u);
    return (pu(3u) + i / w) * pu(4u) + pu(2u) + i % w;
}

// One size: the grain of `apply_grain_hashed` minus the density it started from (the processor subtracts the
// blurred density from the blurred grain; the blur is linear, so one blur of the difference is the same).
fn fg_hashed(i: u32, y: f32) {
    let npp = pf(5u);
    let dmax = pf(6u);
    let gu = pf(7u);
    let d = fg_density(y, dmax);
    let od = dmax / npp;
    let p = clamp(d / dmax, 1e-6, 1.0 - 1e-6);
    let sat = 1.0 - p * gu * (1.0 - 1e-6);
    let lambda = npp / sat;
    var rng = fg_splitmix(0u) ^ fg_splitmix(fg_position(i));
    let z1 = fg_normal(&rng);
    let n_seeds = max(0.0, rround(lambda + sqrt(lambda) * z1));
    let mean = n_seeds * p;
    let variance = n_seeds * p * (1.0 - p);
    let z2 = fg_normal(&rng);
    var developed = mean;
    if variance > 0.0 {
        developed = clamp(rround(mean + sqrt(variance) * z2), 0.0, n_seeds);
    }
    f1[i] = developed * od * sat - d;
}

@compute @workgroup_size(256)
fn fg_hashed_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    fg_hashed(i, fg_lum_u16(i));
}

@compute @workgroup_size(256)
fn fg_hashed_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    fg_hashed(i, fg_lum_f32(i));
}

// Developed fraction of class `cls` over the developed share p (table f2, linear interpolation).
fn fg_fraction(p: f32, cls: u32) -> f32 {
    let steps = pu(10u);
    let stride = pu(11u);
    let t = clamp(p, 0.0, 1.0) * f32(steps);
    let j = min(u32(t), steps - 1u);
    let fr = t - f32(j);
    let base = j * stride + cls;
    let lo = f2[base];
    let hi = f2[base + stride];
    return lo + (hi - lo) * fr;
}

// Several size classes: zero-mean noise of class `cls` (`apply_grain_classes`, `class_noise`).
fn fg_class(i: u32, y: f32) {
    let npp = pf(5u);
    let dmax = pf(6u);
    let gu = pf(7u);
    let cls = pu(8u);
    let d = fg_density(y, dmax);
    let p = clamp(d / dmax, 1e-6, 1.0 - 1e-6);
    let pi = fg_fraction(p, cls);
    let sat = 1.0 - pi * gu * (1.0 - 1e-6);
    let od = dmax / npp;
    let variance = od * od * npp * pf(9u) * sat * pi;
    var rng = fg_splitmix(1000u + cls * 10u) ^ fg_splitmix(fg_position(i));
    f1[i] = sqrt(max(variance, 0.0)) * fg_normal(&rng);
}

@compute @workgroup_size(256)
fn fg_class_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    fg_class(i, fg_lum_u16(i));
}

@compute @workgroup_size(256)
fn fg_class_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    fg_class(i, fg_lum_f32(i));
}

// The blurred noise of a class added to the sum: f3 += f1. Parameters: 0 pixels.
@compute @workgroup_size(256)
fn fg_add(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    f3[i] = f3[i] + f1[i];
}

fn fg_gain(v: f32, gain: f32) -> f32 {
    return srgb_encode(srgb_decode(v) * gain);
}

// The change of density f3 as a gain 10^ΔD on the linear colours of the image, as `free_grain::Rows16::gain`.
// One thread per word. Parameters: 0 values.
@compute @workgroup_size(256)
fn fg_apply_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    let n = pu(0u);
    if 2u * k >= n {
        return;
    }
    var word = u0[k];
    for (var j = 0u; j < 2u; j = j + 1u) {
        let vi = 2u * k + j;
        if vi >= n {
            break;
        }
        let gain = pow(10.0, f3[vi / 3u]);
        let shift = 16u * j;
        let v = f32((word >> shift) & 0xffffu) / 65535.0;
        let o = u32(clamp(fg_gain(v, gain) * 65535.0 + 0.5, 0.0, 65535.0));
        word = (word & ~(0xffffu << shift)) | (o << shift);
    }
    u0[k] = word;
}

// The same on the float image f7 (`free_grain::RowsF32::gain`). Parameters: 0 values.
@compute @workgroup_size(256)
fn fg_apply_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let vi = index(g);
    if vi >= pu(0u) {
        return;
    }
    f7[vi] = fg_gain(f7[vi], pow(10.0, f3[vi / 3u]));
}

// Gaussian blur of the noise f0 → f1, one channel, edges mirrored as the processor's filter does it (scipy's
// `reflect`: d c b a | a b c d | d c b a). Parameters: 0 width, 1 height, 3 radius, taps from word 16 (2r + 1).
fn fg_reflect(i: i32, n: i32) -> u32 {
    let period = 2 * n;
    var j = i % period;
    if j < 0 {
        j = j + period;
    }
    if j >= n {
        j = period - 1 - j;
    }
    return u32(j);
}

@compute @workgroup_size(64, 4)
fn fg_blur_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    if g.x >= w || g.y >= pu(1u) {
        return;
    }
    let r = i32(min(pu(3u), 23u));
    var acc = 0.0;
    for (var j = 0; j <= 2 * r; j = j + 1) {
        acc = acc + pf(16u + u32(j)) * f0[g.y * w + fg_reflect(i32(g.x) + j - r, i32(w))];
    }
    f1[g.y * w + g.x] = acc;
}

@compute @workgroup_size(64, 4)
fn fg_blur_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let r = i32(min(pu(3u), 23u));
    var acc = 0.0;
    for (var j = 0; j <= 2 * r; j = j + 1) {
        acc = acc + pf(16u + u32(j)) * f0[fg_reflect(i32(g.y) + j - r, i32(h)) * w + g.x];
    }
    f1[g.y * w + g.x] = acc;
}
