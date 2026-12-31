// The normal equations of one picture laid onto another, the same sums as `merge_core::align::gather`. A workgroup adds
// up one tile, every one of its 16 invocations SIDE × SIDE samples (a sample means over a hundred sums: a tile in one
// invocation would keep the card waiting for its slowest thread); the processor adds the tiles in double precision.
// The sums are named 4 × 4 blocks of the matrix, not an array: a computed index would put them into slow memory.

struct Ask {
    // size of the reference picture and of the frame's
    r: vec2<u32>,
    m: vec2<u32>,
    // where a pixel of the reference lies in the frame: a0, a1, a3, a4 of the motion (without the identity)
    affine: vec4<f32>,
    // shift (a2, a5), radial term, half the long edge
    rest: vec4<f32>,
    centre: vec2<f32>,
    // values between these count
    range: vec2<f32>,
    // factor on the frame's values, limit of the residual beyond which a sample counts less
    gain: f32,
    huber: f32,
    // distance of the samples; 1: the light adds to the value, 0: it is a factor
    step: u32,
    adds: u32,
    // first tile, mark of this round
    first: u32,
    mark: u32,
    pad: vec2<u32>,
}

@group(0) @binding(0) var<uniform> P: Ask;
@group(0) @binding(1) var<storage, read> R: array<f32>;
@group(0) @binding(2) var<storage, read> M: array<f32>;
// x and y of the first sample, x and y the tile ends before
@group(0) @binding(3) var<storage, read> T: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read_write> O: array<vec4<f32>>;

// true: blur is fitted as well, which takes a fourth group of columns
override BLUR: bool = true;

// what the invocations of a workgroup found: the blocks column by column (first those without blur), then the squared
// residuals and the number of samples
var<workgroup> W: array<array<vec4<f32>, SUMS>, 16>;

fn keep(me: u32, block: u32, b: mat4x4<f32>) {
    for (var i = 0u; i < 4u; i++) { W[me][4u * block + i] = b[i]; }
}

@compute @workgroup_size(16)
fn sums(@builtin(workgroup_id) id: vec3<u32>, @builtin(local_invocation_index) me: u32) {
    let whole = T[P.first + id.x];
    let own = whole.xy + SIDE * P.step * vec2<u32>(me % 4u, me / 4u);
    let tile = vec4<u32>(own, min(whole.zw, own + SIDE * P.step));
    // blocks of the upper triangle of vᵀ·v, v: the columns of the shader below
    var b00: mat4x4<f32>;
    var b01: mat4x4<f32>;
    var b02: mat4x4<f32>;
    var b11: mat4x4<f32>;
    var b12: mat4x4<f32>;
    var b22: mat4x4<f32>;
    var b03: mat4x4<f32>;
    var b13: mat4x4<f32>;
    var b23: mat4x4<f32>;
    var b33: mat4x4<f32>;
    var rest = vec2<f32>();
    let w = i32(P.m.x);
    let last = vec2<i32>(P.m) - 3;
    for (var j = 0u; j < SIDE; j++) {
        let y = tile.y + j * P.step;
        if y >= tile.w { break; }
        for (var i = 0u; i < SIDE; i++) {
            let x = tile.x + i * P.step;
            if x >= tile.z { break; }
            let rv = R[y * P.r.x + x];
            if rv <= P.range.x || rv >= P.range.y { continue; }
            let s = P.rest.w;
            let p = (vec2<f32>(f32(x), f32(y)) - P.centre) / s;
            let r2 = dot(p, p);
            let bent = P.rest.z * r2;
            let q = p * (1.0 + bent);
            // the way from the pixel to its place in the frame: small, so nothing of it is lost
            let d = s * (p * bent + vec2<f32>(P.affine.x * q.x + P.affine.y * q.y, P.affine.z * q.x + P.affine.w * q.y) + P.rest.xy);
            let down = floor(d);
            let f = d - down;
            let at = vec2<i32>(i32(x), i32(y)) + vec2<i32>(down);
            if any(at < vec2<i32>(1)) || any(at > last) || (at.x == last.x && f.x > 0.0) || (at.y == last.y && f.y > 0.0) { continue; }
            // the place and its four neighbours, bilinear: 4 × 4 values without the corners
            let k = at.y * w + at.x;
            let n0 = vec2<f32>(M[k - w], M[k - w + 1]);
            let n1 = vec4<f32>(M[k - 1], M[k], M[k + 1], M[k + 2]);
            let n2 = vec4<f32>(M[k + w - 1], M[k + w], M[k + w + 1], M[k + w + 2]);
            let n3 = vec2<f32>(M[k + 2 * w], M[k + 2 * w + 1]);
            let g = 1.0 - f;
            let h0 = n0.x * g.x + n0.y * f.x;
            let h1 = n1.xyz * g.x + n1.yzw * f.x;
            let h2 = n2.xyz * g.x + n2.yzw * f.x;
            let h3 = n3.x * g.x + n3.y * f.x;
            let row = (h1 * g.y + h2 * f.y) * P.gain;
            let up = (h0 * g.y + h1.y * f.y) * P.gain;
            let below = (h2.y * g.y + h3 * f.y) * P.gain;
            let mv = row.y;
            if mv <= P.range.x || mv >= P.range.y { continue; }
            let gx = 0.5 * (row.z - row.x) * s;
            let gy = 0.5 * (below - up) * s;
            let bend = row.x + row.z + up + below - 4.0 * mv;
            let res = mv - rv;
            let wt = min(1.0, P.huber / max(abs(res), 1e-20));
            let radial = r2 * (gx * ((1.0 + P.affine.x) * p.x + P.affine.y * p.y) + gy * (P.affine.z * p.x + (1.0 + P.affine.w) * p.y));
            let light = select(mv, 1.0, P.adds == 1u);
            let blur = bend;
            let v0 = vec4<f32>(gx, gy, gx * q.x + gy * q.y, gy * q.x - gx * q.y);
            let v1 = vec4<f32>(gx * q.x - gy * q.y, gx * q.y + gy * q.x, radial, light);
            let v2 = vec4<f32>(light * p.x, light * p.y, light * r2, -res);
            let w0 = wt * v0;
            let w1 = wt * v1;
            let w2 = wt * v2;
            b00 += mat4x4<f32>(w0.x * v0, w0.y * v0, w0.z * v0, w0.w * v0);
            b01 += mat4x4<f32>(w1.x * v0, w1.y * v0, w1.z * v0, w1.w * v0);
            b02 += mat4x4<f32>(w2.x * v0, w2.y * v0, w2.z * v0, w2.w * v0);
            b11 += mat4x4<f32>(w1.x * v1, w1.y * v1, w1.z * v1, w1.w * v1);
            b12 += mat4x4<f32>(w2.x * v1, w2.y * v1, w2.z * v1, w2.w * v1);
            b22 += mat4x4<f32>(w2.x * v2, w2.y * v2, w2.z * v2, w2.w * v2);
            if BLUR {
                let v3 = vec4<f32>(blur, blur * p.x, blur * p.y, 0.0);
                let w3 = wt * v3;
                b03 += mat4x4<f32>(w3.x * v0, w3.y * v0, w3.z * v0, w3.w * v0);
                b13 += mat4x4<f32>(w3.x * v1, w3.y * v1, w3.z * v1, w3.w * v1);
                b23 += mat4x4<f32>(w3.x * v2, w3.y * v2, w3.z * v2, w3.w * v2);
                b33 += mat4x4<f32>(w3.x * v3, w3.y * v3, w3.z * v3, w3.w * v3);
            }
            rest += vec2<f32>(res * res, 1.0);
        }
    }
    keep(me, 0u, b00);
    keep(me, 1u, b01);
    keep(me, 2u, b02);
    keep(me, 3u, b11);
    keep(me, 4u, b12);
    keep(me, 5u, b22);
    if BLUR {
        keep(me, 6u, b03);
        keep(me, 7u, b13);
        keep(me, 8u, b23);
        keep(me, 9u, b33);
    }
    W[me][SUMS - 1u] = vec4<f32>(rest, 0.0, 0.0);
    workgroupBarrier();
    let o = (P.first + id.x) * SUMS;
    let used = select(24u, SUMS - 1u, BLUR);
    for (var i = me; i < used; i += 16u) { O[o + i] = found(i); }
    if me == 0u { O[o + SUMS - 1u] = vec4<f32>(found(SUMS - 1u).xy, f32(P.mark), 0.0); }
}

fn found(i: u32) -> vec4<f32> {
    var all = vec4<f32>();
    for (var k = 0u; k < 16u; k++) { all += W[k][i]; }
    return all;
}
