// Stacking of a focus stack on the graphics card, the same steps as `fuse::Fuser` and the warp in `stack.rs`.
//
// Every pass writes a rectangle of its output image (`at`, `size`). Images are bound in windows of whole rows, because a
// binding may be as small as 128 MiB: `base[n]` is the index of the first element of binding n in its image.

struct Pass {
    at: vec2<u32>,
    size: vec2<u32>,
    // the output (or finer) level, and the level read beside it
    whole: vec2<u32>,
    other: vec2<u32>,
    base: array<vec4<u32>, 2>,
    // the finer level (its evidence); first row of the output in the sums, whether anything is added to them
    finer: vec4<u32>,
    // warp: 1 + a0, a1, a3, 1 + a4
    affine: vec4<f32>,
    gain: vec4<f32>,
    // foot of the root curve, its root, radial term per pixel², power of the weight
    curve: vec4<f32>,
    // noise of the band, noise of the detail
    noise: vec4<f32>,
    // look at the coefficients, last level, finer evidence there, small areas there
    flags: vec4<u32>,
    // maps on the cell grid: offset, width, height, -; numerator at pixel 0 (x, y), step per pixel, denominator
    prior: vec4<u32>,
    prior_at: vec4<i32>,
    tight: vec4<u32>,
    tight_at: vec4<i32>,
}

@group(0) @binding(0) var<uniform> P: Pass;
@group(0) @binding(1) var<storage, read> A: array<f32>;
@group(0) @binding(2) var<storage, read> B: array<f32>;
@group(0) @binding(3) var<storage, read> C: array<f32>;
@group(0) @binding(4) var<storage, read> D: array<f32>;
@group(0) @binding(5) var<storage, read> E: array<f32>;
@group(0) @binding(6) var<storage, read_write> O: array<f32>;
@group(0) @binding(7) var<storage, read_write> O2: array<f32>;

// NOISE_ENERGY, SOFT, HARDER, FAINT and TILE: `card::shader` puts them in front, with the values of the reference

fn a3(i: u32) -> vec3<f32> { let k = i * 3u - P.base[0].x; return vec3<f32>(A[k], A[k + 1u], A[k + 2u]); }
fn b3(i: u32) -> vec3<f32> { let k = i * 3u - P.base[0].y; return vec3<f32>(B[k], B[k + 1u], B[k + 2u]); }
fn write3(i: u32, v: vec3<f32>) {
    let k = i * 3u - P.base[1].x;
    O[k] = v.x;
    O[k + 1u] = v.y;
    O[k + 2u] = v.z;
}
fn brightness(p: vec3<f32>) -> f32 { return 0.25 * p.x + 0.5 * p.y + 0.25 * p.z; }

// ---- a frame in the geometry of the reference, in the root domain

fn to_curve(v: vec3<f32>) -> vec3<f32> {
    return select(vec3<f32>(P.curve.y) + v * 0.5 / P.curve.y, sqrt(max(v, vec3<f32>(0.0)) + P.curve.x), v >= vec3<f32>(0.0));
}

struct Spot { whole: i32, part: f32 }

// `start` + `d`, kept inside 0 … n - 1
fn spot(start: i32, d: f32, n: i32) -> Spot {
    let f = floor(d);
    let i = start + i32(f);
    if i < 0 { return Spot(0, 0.0); }
    if i >= n - 1 { return Spot(n - 1, 0.0); }
    return Spot(i, d - f);
}

@compute @workgroup_size(8, 8)
fn warp(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= P.size) { return; }
    let p = P.at + id.xy;
    // the place of the tile's middle was computed in double precision; only the way from there is computed here
    let tile = p / TILE;
    let t = 8u * (tile.y * ((P.whole.x + TILE - 1u) / TILE) + tile.x);
    let d = vec2<f32>(vec2<i32>(p - tile * TILE) - vec2<i32>(i32(TILE / 2u)));
    let r = vec2<f32>(C[t + 4u], C[t + 5u]);
    let bend = P.curve.z * (2.0 * dot(r, d) + dot(d, d));
    let u = d * C[t + 6u] + (r + d) * bend;
    let moved = vec2<f32>(C[t + 2u] + (P.affine.x * u.x + P.affine.y * u.y), C[t + 3u] + (P.affine.z * u.x + P.affine.w * u.y));
    let n = vec2<i32>(P.other);
    let sx = spot(i32(C[t]), moved.x, n.x);
    let sy = spot(i32(C[t + 1u]), moved.y, n.y);
    let x0 = sx.whole;
    let y0 = sy.whole;
    let x1 = min(x0 + 1, n.x - 1);
    let y1 = min(y0 + 1, n.y - 1);
    let p00 = a3(u32(y0 * n.x + x0));
    let p10 = a3(u32(y0 * n.x + x1));
    let p01 = a3(u32(y1 * n.x + x0));
    let p11 = a3(u32(y1 * n.x + x1));
    var v = p00;
    if sx.part >= 1e-6 || sy.part >= 1e-6 {
        if x0 >= 2 && y0 >= 2 && x0 + 3 < n.x && y0 + 3 < n.y {
            let wx = 6u * u32(floor(sx.part * 256.0 + 0.5));
            let wy = 6u * u32(floor(sy.part * 256.0 + 0.5));
            v = vec3<f32>(0.0);
            for (var j = 0; j < 6; j++) {
                var s = vec3<f32>(0.0);
                for (var i = 0; i < 6; i++) {
                    s += B[wx + u32(i)] * a3(u32((y0 + j - 2) * n.x + x0 + i - 2));
                }
                v += B[wy + u32(j)] * s;
            }
            v = clamp(v, min(min(p00, p10), min(p01, p11)), max(max(p00, p10), max(p01, p11)));
        } else {
            v = (p00 * (1.0 - sx.part) + p10 * sx.part) * (1.0 - sy.part) + (p01 * (1.0 - sx.part) + p11 * sx.part) * sy.part;
        }
    }
    write3(p.y * P.whole.x + p.x, to_curve(v * P.gain.xyz));
}

// ---- pyramid

fn mirror(i: i32, n: u32) -> u32 {
    var k = abs(i);
    if k >= i32(n) { k = 2 * i32(n) - 2 - k; }
    return u32(clamp(k, 0, i32(n) - 1));
}

fn binomial(k: i32) -> f32 {
    if k == 0 { return 0.375; }
    return select(0.0625, 0.25, abs(k) == 1);
}

// A: the finer level (`other`)
@compute @workgroup_size(8, 8)
fn reduce(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= P.size) { return; }
    let p = P.at + id.xy;
    var v = vec3<f32>(0.0);
    for (var j = -2; j <= 2; j++) {
        let row = mirror(2 * i32(p.y) + j, P.other.y) * P.other.x;
        var s = vec3<f32>(0.0);
        for (var i = -2; i <= 2; i++) {
            s += binomial(i) * a3(row + mirror(2 * i32(p.x) + i, P.other.x));
        }
        v += binomial(j) * s;
    }
    write3(p.y * P.whole.x + p.x, v);
}

// the coarser level B (`other`) at the pixel p of the finer one
fn expanded(p: vec2<u32>) -> vec3<f32> {
    let a = min(p / 2u, P.other - 1u);
    let b = min(p / 2u + 1u, P.other - 1u);
    let f = 0.5 * vec2<f32>(p % 2u);
    let top = b3(a.y * P.other.x + a.x) * (1.0 - f.x) + b3(a.y * P.other.x + b.x) * f.x;
    let low = b3(b.y * P.other.x + a.x) * (1.0 - f.x) + b3(b.y * P.other.x + b.x) * f.x;
    return top * (1.0 - f.y) + low * f.y;
}

// Squares of the brightness of the band, and of what the level has over its 3 × 3 surroundings.
@compute @workgroup_size(8, 8)
fn detail(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= P.size) { return; }
    let p = P.at + id.xy;
    let i = p.y * P.whole.x + p.x;
    let own = a3(i);
    let band = brightness(own - expanded(p));
    var over = 0.0;
    if P.flags.w != 0u {
        let x = vec3<u32>(max(p.x, 1u) - 1u, p.x, min(p.x + 1u, P.whole.x - 1u));
        let y = vec3<u32>(max(p.y, 1u) - 1u, p.y, min(p.y + 1u, P.whole.y - 1u)) * P.whole.x;
        var around = vec3<f32>(0.0);
        for (var j = 0; j < 3; j++) {
            let s = a3(y[j] + x.x) * 0.25 + a3(y[j] + x.y) * 0.5 + a3(y[j] + x.z) * 0.25;
            around += s * select(0.25, 0.5, j == 1);
        }
        over = brightness(own - around);
    }
    let k = 2u * i - P.base[1].x;
    O[k] = band * band;
    O[k + 1u] = over * over;
}

// Edges repeated as two 3-tap smoothings in a row repeat them.
fn repeated(i: i32, n: u32) -> u32 {
    var k = i;
    if k < 0 { k = -1 - k; }
    if k >= i32(n) { k = 2 * i32(n) - 1 - k; }
    return u32(clamp(k, 0, i32(n) - 1));
}

// A map on the cell grid at the pixel p, bilinear.
fn cells(m: vec4<u32>, at: vec4<i32>, p: vec2<u32>) -> f32 {
    let n = at.xy + vec2<i32>(p) * at.z;
    let q = max(n, vec2<i32>(0));
    var i = vec2<u32>(q / at.w);
    var f = vec2<f32>(q % at.w) / f32(at.w);
    if i.x >= m.y - 1u { i.x = m.y - 1u; f.x = 0.0; }
    if i.y >= m.z - 1u { i.y = m.z - 1u; f.y = 0.0; }
    let j = min(i + 1u, m.yz - 1u);
    let r0 = m.x + i.y * m.y;
    let r1 = m.x + j.y * m.y;
    let a = E[r0 + i.x] + f.x * (E[r0 + j.x] - E[r0 + i.x]);
    let b = E[r1 + i.x] + f.x * (E[r1 + j.x] - E[r1 + i.x]);
    return a + f.y * (b - a);
}

fn over_noise(e: f32, noise: f32) -> f32 { return clamp(e / max(noise, 1e-20) - NOISE_ENERGY, 0.0, 1e6) / SOFT; }

// A: level, B: next level, C: squares, D: evidence of the finer level, E: maps → O: evidence, O2: sums
@compute @workgroup_size(8, 8)
fn blend(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= P.size) { return; }
    let p = P.at + id.xy;
    let i = p.y * P.whole.x + p.x;
    var band = a3(i);
    if P.flags.y == 0u { band -= expanded(p); }
    var w = cells(P.prior, P.prior_at, p);
    if P.flags.x != 0u {
        var tight = 0.0;
        if P.flags.w != 0u { tight = cells(P.tight, P.tight_at, p); }
        var near = 0.0;
        var far = 0.0;
        for (var j = -2; j <= 2; j++) {
            let row = repeated(i32(p.y) + j, P.whole.y) * P.whole.x;
            var s = 0.0;
            var c = 0.0;
            for (var k = -2; k <= 2; k++) {
                let at = 2u * (row + repeated(i32(p.x) + k, P.whole.x)) - P.base[0].z;
                s += binomial(k) * C[at];
                if abs(k) < 2 { c += select(0.25, 0.5, k == 0) * C[at + 1u]; }
            }
            far += binomial(j) * s;
            if abs(j) < 2 { near += select(0.25, 0.5, j == 0) * c; }
        }
        var e = over_noise(far, P.noise.x);
        if tight > 0.0 {
            e = max(pow(over_noise(near, P.noise.y) + FAINT, tight) * pow(e + FAINT, 1.0 - tight) - FAINT, 0.0);
        }
        if P.flags.z != 0u {
            let finer = P.finer.xy;
            var below = 0.0;
            for (var j = -2; j <= 2; j++) {
                let row = mirror(2 * i32(p.y) + j, finer.y) * finer.x;
                var s = 0.0;
                for (var k = -2; k <= 2; k++) {
                    s += binomial(k) * D[row + mirror(2 * i32(p.x) + k, finer.x) - P.base[0].w];
                }
                below += binomial(j) * s;
            }
            e += below;
        }
        O[i - P.base[1].x] = e;
        w *= pow(1.0 + e, P.curve.w * (1.0 + (HARDER - 1.0) * tight));
    }
    if P.finer.w == 0u { return; }
    let s = 4u * (P.finer.z * P.whole.x + i) - P.base[1].y;
    O2[s] += w * band.x;
    O2[s + 1u] += w * band.y;
    O2[s + 2u] += w * band.z;
    O2[s + 3u] += w;
}

// ---- the result: A sums, B the finished coarser level → O the finished level, on the finest one in linear light
@compute @workgroup_size(8, 8)
fn collapse(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= P.size) { return; }
    let p = P.at + id.xy;
    let i = p.y * P.whole.x + p.x;
    let k = 4u * (P.finer.z * P.whole.x + i) - P.base[0].x;
    var v = vec3<f32>(0.0);
    if A[k + 3u] > 0.0 { v = vec3<f32>(A[k], A[k + 1u], A[k + 2u]) / A[k + 3u]; }
    if P.flags.y == 0u { v += expanded(p); }
    if P.flags.x != 0u {
        let s = P.curve.y;
        v = select((v - s) * 2.0 * s, v * v - P.curve.x, v >= vec3<f32>(s));
    }
    write3(i, v);
}
