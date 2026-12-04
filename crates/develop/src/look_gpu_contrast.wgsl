// Clarity and texture of process 2 (`local_contrast.rs`) on the GPU: log luminance, the moments of one pyramid level,
// the guided-filter step that adds the level's detail to the band sum, and the application to the pixels.
// The blurs of the moments are in look_gpu_blur.wgsl.

const FEATHERING: f32 = 0.2;

// Sum of squares of three decoded values → the luminance norm of `local_contrast::apply`.
fn norm3(c: vec3<f32>) -> f32 {
    return sqrt((c.x * c.x + c.y * c.y + c.z * c.z) / 3.0);
}

// 16-bit value number `k` of the packed image (two per word).
fn value16(k: u32) -> u32 {
    let word = u0[k / 2u];
    return select(word & 0xffffu, word >> 16u, (k & 1u) == 1u);
}

// `ucs::decode` with its table (f0 here: 65 537 values over 0 … 1), exact outside.
fn decode_t(v: f32) -> f32 {
    if !(v >= 0.0 && v < 1.0) {
        return srgb_decode(v);
    }
    let t = v * 65536.0;
    let i = min(u32(t), 65535u);
    let f = t - f32(i);
    return f0[i] + f * (f0[i + 1u] - f0[i]);
}

// Log luminance of the 16-bit image (u0) with the decoding table of every 16-bit value (f0) → f1.
// Parameters: 0 pixels, 1 noise bias of the finest level.
@compute @workgroup_size(256)
fn lc_lum_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = vec3<f32>(f0[value16(3u * i)], f0[value16(3u * i + 1u)], f0[value16(3u * i + 2u)]);
    f1[i] = flog2(max(norm3(c) + pf(1u), 1e-9));
}

// Log luminance of the encoded float image (f2) with the decoding table (f0) → f1. Parameters as `lc_lum_u16`.
@compute @workgroup_size(256)
fn lc_lum_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = vec3<f32>(max(decode_t(f2[3u * i]), 0.0), max(decode_t(f2[3u * i + 1u]), 0.0), max(decode_t(f2[3u * i + 2u]), 0.0));
    f1[i] = flog2(max(norm3(c) + pf(1u), 1e-9));
}

// Moments (x − centre, (x − centre)²) of the level input f1 at full resolution → f3 (interleaved).
// Parameters: 0 pixels, 1 centre.
@compute @workgroup_size(256)
fn lc_moments(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = f1[i] - pf(1u);
    f3[2u * i] = c;
    f3[2u * i + 1u] = c * c;
}

// Moments averaged over blocks of d × d pixels (the first and last row and column of blocks may be smaller) → f3.
// Parameters: 0 width, 1 height, 2 d, 3 coarse width, 4 coarse height, 5 centre, 6/7 shift of the grid in x/y (the
// blocks lie on the grid of the whole image, `local_contrast::phase`).
@compute @workgroup_size(256)
fn lc_moments_down(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    let w = pu(0u);
    let h = pu(1u);
    let d = pu(2u);
    let sw = pu(3u);
    if i >= sw * pu(4u) {
        return;
    }
    let sx = i % sw;
    let sy = i / sw;
    let center = pf(5u);
    let px = pu(6u);
    let py = pu(7u);
    let x0 = max(sx * d, px) - px;
    let x1 = min((sx + 1u) * d - px, w);
    let y0 = max(sy * d, py) - py;
    let y1 = min((sy + 1u) * d - py, h);
    var a = 0.0;
    var b = 0.0;
    for (var y = y0; y < y1; y = y + 1u) {
        var s1 = 0.0;
        var s2 = 0.0;
        for (var x = x0; x < x1; x = x + 1u) {
            let v = f1[y * w + x] - center;
            s1 = s1 + v;
            s2 = s2 + v * v;
        }
        a = a + s1;
        b = b + s2;
    }
    let n = f32((y1 - y0) * (x1 - x0));
    f3[2u * i] = a / n;
    f3[2u * i + 1u] = b / n;
}

// Guided-filter step of one level from the blurred moments (f3): detail added to the band sum (f6), next level input
// (f7). Parameters: 0 width, 1 height, 2 d (1 = moments at full resolution), 3 coarse width, 4 coarse height,
// 5 centre, 6 gain of this level (clarity · coarse weight + texture · fine weight), 7 noise, 8 bias step to the next
// level, 9 = 1 when there is a next level, 10 = 1: also write the next level's full-resolution moments (f4); 11 = 1:
// two band sums (word 6 = weight of the coarse sum in f6, word 12 = weight of the fine sum in f5); 13/14 shift of the
// grid of the moments in x/y (see `lc_moments_down`).
@compute @workgroup_size(256)
fn lc_level(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    let w = pu(0u);
    let h = pu(1u);
    if i >= w * h {
        return;
    }
    let d = pu(2u);
    var mean: f32;
    var sq: f32;
    if d == 1u {
        mean = f3[2u * i];
        sq = f3[2u * i + 1u];
    } else {
        let sw = pu(3u);
        let sh = pu(4u);
        let x = i % w;
        let y = i / w;
        let df = f32(d);
        let fx = clamp((f32(x + pu(13u)) + 0.5) / df - 0.5, 0.0, f32(sw - 1u));
        let fy = clamp((f32(y + pu(14u)) + 0.5) / df - 0.5, 0.0, f32(sh - 1u));
        let x0 = u32(fx);
        let x1 = min(x0 + 1u, sw - 1u);
        let tx = fx - f32(x0);
        let y0 = u32(fy);
        let y1 = min(y0 + 1u, sh - 1u);
        let ty = fy - f32(y0);
        // vertical first, then horizontal (as the processor path)
        let a0 = f3[2u * (y0 * sw + x0)];
        let a1 = f3[2u * (y0 * sw + x1)];
        let b0 = f3[2u * (y1 * sw + x0)];
        let b1 = f3[2u * (y1 * sw + x1)];
        let r0 = a0 + ty * (b0 - a0);
        let r1 = a1 + ty * (b1 - a1);
        mean = r0 + tx * (r1 - r0);
        let c0 = f3[2u * (y0 * sw + x0) + 1u];
        let c1 = f3[2u * (y0 * sw + x1) + 1u];
        let e0 = f3[2u * (y1 * sw + x0) + 1u];
        let e1 = f3[2u * (y1 * sw + x1) + 1u];
        let q0 = c0 + ty * (e0 - c0);
        let q1 = c1 + ty * (e1 - c1);
        sq = q0 + tx * (q1 - q0);
    }
    let hi = f1[i];
    let center = pf(5u);
    let v = max(sq - mean * mean, 0.0);
    let a = v / (v + FEATHERING);
    let blurred = a * hi + (1.0 - a) * (mean + center);
    let sm = fexp2(blurred);
    let p = sm * sm;
    let wiener = max(p - pf(7u), 0.0) / max(p, 1e-12);
    let dd = wiener * clamp(hi - blurred, -5.0, 5.0);
    f6[i] = f6[i] + pf(6u) * dd;
    if pu(11u) == 1u {
        f5[i] = f5[i] + pf(12u) * dd;
    }
    if pu(9u) == 1u {
        let next = flog2(max(sm - pf(8u), 1e-9));
        f7[i] = next;
        // the next level's moments at full resolution right away (saves a pass over the image)
        if pu(10u) == 1u {
            let c = next - center;
            f4[2u * i] = c;
            f4[2u * i + 1u] = c * c;
        }
    }
}

// Applies the band sum (f6) to the 16-bit image (u0) in place, one word (two values) per thread, with the decoding
// table of every 16-bit value (f0) and the encoding table (f2, 65 537 values over 0 … 1). Parameters: 0 values
// (3 per pixel).
@compute @workgroup_size(256)
fn lc_apply_u16(@builtin(global_invocation_id) g: vec3<u32>) {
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
        let ev = f6[vi / 3u];
        if ev == 0.0 {
            continue;
        }
        let m = fexp2(ev);
        let shift = 16u * j;
        let v = (word >> shift) & 0xffffu;
        let lin = f0[v] * m;
        var o = 65535u;
        if lin < 1.0 {
            let t = max(lin, 0.0) * 65536.0;
            let ti = min(u32(t), 65535u);
            let e = f2[ti] + (t - f32(ti)) * (f2[ti + 1u] - f2[ti]);
            o = u32(clamp(e, 0.0, 1.0) * 65535.0 + 0.5);
        }
        word = (word & ~(0xffffu << shift)) | (o << shift);
    }
    u0[k] = word;
}

// `ucs::encode` with its table (f5), exact at or above 1.
fn encode_t(v: f32) -> f32 {
    if v >= 1.0 {
        return srgb_encode(v);
    }
    let t = max(v, 0.0) * 65536.0;
    let i = min(u32(t), 65535u);
    let f = t - f32(i);
    return f5[i] + f * (f5[i + 1u] - f5[i]);
}

// Applies the band sum (f6) to the encoded float image (f2) in place, with the decoding (f0) and encoding (f5) tables.
// Parameters: 0 pixels.
@compute @workgroup_size(256)
fn lc_apply_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let ev = f6[i];
    if ev == 0.0 {
        return;
    }
    let m = fexp2(ev);
    for (var c = 0u; c < 3u; c = c + 1u) {
        f2[3u * i + c] = encode_t(max(decode_t(f2[3u * i + c]), 0.0) * m);
    }
}
