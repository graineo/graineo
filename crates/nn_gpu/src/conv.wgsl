// Convolutions of planar maps (channel × height × width, f32) as an implicit matrix product on plain vector units:
// the portable kernel of nn_gpu (every card); `conv_matrix.wgsl` is the same on matrix units.
//
// Structure after vkdt's jddcnn/oidn (Sassie, Hanika, Alber, Dolp, Dachsbacher: "Optimizing Vulkan dispatch schedules
// for real-time U-net denoising", Proc. ACM CGIT 2026; vkdt, BSD-2-Clause): the activation is fused into the
// convolution, a concatenation costs nothing (its inputs are written into channel ranges of one buffer), the
// transposed convolution writes its four sub-positions directly.

// the bindings of every nn_gpu kernel (P parameters, inputs A–D, output O): A the input map, B the weights, C the bias
@group(0) @binding(0) var<storage, read> P: array<u32>;
@group(0) @binding(1) var<storage, read> X: array<f32>;
@group(0) @binding(2) var<storage, read> W: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> BIAS: array<f32>;
@group(0) @binding(4) var<storage, read> UNUSED: array<f32>;
@group(0) @binding(5) var<storage, read_write> O: array<f32>;

// A group of 256 threads as TY rows × (256 / TY) columns of threads; every thread computes RM output rows (4 or 8) ×
// 8 pixels, so a group computes TY · RM rows × BN = (256 / TY) · 8 pixels: 128 × 128 (RM 8, TY 16), 64 × 128 (RM 4,
// TY 16) or 32 × 256 (RM 4, TY 8) for layers of few output channels.
override RM: u32 = 8u;
override TY: u32 = 16u;
const BK: u32 = 8u;

// two stages of one K step each (double buffering: the next step is stored while this one computes): weights
// [BK k][TY · RM rows] and pixels [BK k][BN pixels], as vec4 along rows / pixels
var<workgroup> TA: array<vec4<f32>, 2u * BK * TY * RM / 4u>;
var<workgroup> TB: array<vec4<f32>, 2u * BK * 512u / TY>;

// Convolution as an implicit matrix product: out[m × n] = W[m × k] · im2col(X)[k × n]; the 3×3 taps are gathered
// while loading, nothing is written in between. The weights come transposed ([kp × mp], k = channel · taps + tap as
// in the processor's im2col, zero rows and columns up to multiples of BK and 128). Every output sums its k terms in
// ascending order with one fused multiply-add each and adds the bias last, as the processor's matrix product does:
// the results are the processor's to the bit where its matrix library sums in that order (Accelerate on macOS).
// P: 0 m (output channels; up: channels × 4 sub-positions), 1 n (pixels of the input plane), 2 k (input channels ×
//    taps), 3 h, 4 w (input plane, w a multiple of 4), 5 taps (9: 3×3 with zero padding, 1: 1×1 or up), 6 offset of
//    X, 7 offset of O, 8 mode (0 store with bias, 1 transposed 2×2 stride 2 with bias), 9 LeakyRelu slope (f32 bits),
//    10 LeakyRelu on, 11 cin, 12 mp (padded rows of W)
@compute @workgroup_size(256, 1, 1)
fn conv(@builtin(local_invocation_index) t: u32, @builtin(workgroup_id) g: vec3<u32>) {
    let k = P[2];
    let mp4 = P[12] / 4u;
    let tx = 256u / TY;
    let bn = tx * 8u;
    // vec4 per K row of the weight and pixel stages
    let as4 = TY * RM / 4u;
    let bs4 = bn / 4u;
    let lx = t % tx;
    let ly = t / tx;
    // 8 × 8 values per thread in named registers (rows ly·4 … +3 and, for RM 8, + TY·4; pixels lx·4 … +3 and + bn/2)
    var a0 = vec4<f32>(0.0); var a1 = vec4<f32>(0.0); var a2 = vec4<f32>(0.0); var a3 = vec4<f32>(0.0);
    var b0 = vec4<f32>(0.0); var b1 = vec4<f32>(0.0); var b2 = vec4<f32>(0.0); var b3 = vec4<f32>(0.0);
    var c0 = vec4<f32>(0.0); var c1 = vec4<f32>(0.0); var c2 = vec4<f32>(0.0); var c3 = vec4<f32>(0.0);
    var d0 = vec4<f32>(0.0); var d1 = vec4<f32>(0.0); var d2 = vec4<f32>(0.0); var d3 = vec4<f32>(0.0);
    // loads: a thread takes one vec4 of weights (while they last) and one or two vec4 of 4 neighbouring pixels
    let wa = t < BK * as4;
    let ka = t / as4;
    let ja = t - ka * as4;
    let wcol = g.y * as4 + ja;
    let two = BK * bs4 > 256u;
    let t1 = t + 256u;
    let kb0 = t / bs4;
    let gn0 = g.x * bn + 4u * (t % bs4);
    let kb1 = t1 / bs4;
    let gn1 = g.x * bn + 4u * (t1 % bs4);
    let w = P[4];
    let py0 = i32(gn0 / w);
    let px0 = i32(gn0 % w);
    let py1 = i32(gn1 / w);
    let px1 = i32(gn1 % w);
    let steps = (k + BK - 1u) / BK;
    let sa = BK * as4;
    let sb = BK * bs4;
    if (wa) {
        TA[t] = W[ka * mp4 + wcol];
    }
    TB[t] = gather(kb0, gn0, py0, px0);
    if (two) {
        TB[t1] = gather(kb1, gn1, py1, px1);
    }
    workgroupBarrier();
    for (var s = 0u; s < steps; s++) {
        let ca = (s & 1u) * sa;
        let cb = (s & 1u) * sb;
        // the next step's values from memory first (their latency hides behind the products below)
        var na = vec4<f32>(0.0);
        var nb0 = vec4<f32>(0.0);
        var nb1 = vec4<f32>(0.0);
        let more = s + 1u < steps;
        if (more) {
            let k1 = (s + 1u) * BK;
            if (wa) {
                na = W[(k1 + ka) * mp4 + wcol];
            }
            nb0 = gather(k1 + kb0, gn0, py0, px0);
            if (two) {
                nb1 = gather(k1 + kb1, gn1, py1, px1);
            }
        }
        for (var kk = 0u; kk < BK; kk++) {
            let p = TB[cb + kk * bs4 + lx];
            let q = TB[cb + kk * bs4 + tx + lx];
            let a = TA[ca + kk * as4 + ly];
            a0 = fma(vec4<f32>(a.x), p, a0);
            a1 = fma(vec4<f32>(a.y), p, a1);
            a2 = fma(vec4<f32>(a.z), p, a2);
            a3 = fma(vec4<f32>(a.w), p, a3);
            b0 = fma(vec4<f32>(a.x), q, b0);
            b1 = fma(vec4<f32>(a.y), q, b1);
            b2 = fma(vec4<f32>(a.z), q, b2);
            b3 = fma(vec4<f32>(a.w), q, b3);
            if (RM == 8u) {
                let e = TA[ca + kk * as4 + TY + ly];
                c0 = fma(vec4<f32>(e.x), p, c0);
                c1 = fma(vec4<f32>(e.y), p, c1);
                c2 = fma(vec4<f32>(e.z), p, c2);
                c3 = fma(vec4<f32>(e.w), p, c3);
                d0 = fma(vec4<f32>(e.x), q, d0);
                d1 = fma(vec4<f32>(e.y), q, d1);
                d2 = fma(vec4<f32>(e.z), q, d2);
                d3 = fma(vec4<f32>(e.w), q, d3);
            }
        }
        if (more) {
            let na_ = sa - ca;
            let nb_ = sb - cb;
            if (wa) {
                TA[na_ + t] = na;
            }
            TB[nb_ + t] = nb0;
            if (two) {
                TB[nb_ + t1] = nb1;
            }
        }
        workgroupBarrier();
    }
    let row0 = g.y * TY * RM + ly * 4u;
    let col = g.x * bn + lx * 4u;
    store4(row0, col, a0, a1, a2, a3);
    store4(row0, col + tx * 4u, b0, b1, b2, b3);
    if (RM == 8u) {
        store4(row0 + TY * 4u, col, c0, c1, c2, c3);
        store4(row0 + TY * 4u, col + tx * 4u, d0, d1, d2, d3);
    }
}

fn store4(row: u32, col: u32, v0: vec4<f32>, v1: vec4<f32>, v2: vec4<f32>, v3: vec4<f32>) {
    store(row, col, v0);
    store(row + 1u, col, v1);
    store(row + 2u, col, v2);
    store(row + 3u, col, v3);
}

// Four neighbouring pixels from `gn` (at row py, column px of the plane; w a multiple of 4) of row gk of im2col(X);
// zero outside. Divisions by constants as multiply and shift (exact for gk < 2^16 and taps < 9).
fn gather(gk: u32, gn: u32, py: i32, px: i32) -> vec4<f32> {
    let n = P[1];
    let k = P[2];
    let h = P[3];
    let w = P[4];
    let xoff = P[6];
    var v = vec4<f32>(0.0);
    if (gn >= n || gk >= k) {
        return v;
    }
    if (P[5] == 1u) {
        let b = xoff + gk * n + gn;
        return vec4<f32>(X[b], X[b + 1u], X[b + 2u], X[b + 3u]);
    }
    // k = channel · 9 + tap
    let ci = (gk * 58255u) >> 19u;
    let tap = gk - ci * 9u;
    let dy = (tap * 11u) >> 5u;
    let y = py + i32(dy) - 1;
    let x0 = px + i32(tap - dy * 3u) - 1;
    if (y < 0 || y >= i32(h)) {
        return v;
    }
    let row = i32(xoff + ci * n) + y * i32(w);
    if (x0 >= 0 && x0 + 3 < i32(w)) {
        let b = u32(row + x0);
        return vec4<f32>(X[b], X[b + 1u], X[b + 2u], X[b + 3u]);
    }
    for (var j = 0; j < 4; j++) {
        let x = x0 + j;
        if (x >= 0 && x < i32(w)) {
            v[j] = X[u32(row + x)];
        }
    }
    return v;
}

// Writes 4 pixels of one row from `col`, with bias (and activation, or as the four sub-positions of the transposed
// convolution).
fn store(row: u32, col: u32, v: vec4<f32>) {
    let m = P[0];
    let n = P[1];
    let w = P[4];
    let ooff = P[7];
    if (row >= m || col >= n) {
        return;
    }
    if (P[8] == 0u) {
        var o = v + vec4<f32>(BIAS[row]);
        if (P[10] != 0u) {
            o = select(o, o * bitcast<f32>(P[9]), o < vec4<f32>(0.0));
        }
        let b = ooff + row * n + col;
        O[b] = o.x;
        O[b + 1u] = o.y;
        O[b + 2u] = o.z;
        O[b + 3u] = o.w;
    } else {
        let co = row / 4u;
        let sub = row - co * 4u;
        let o = v + vec4<f32>(BIAS[co]);
        for (var j = 0u; j < 4u; j++) {
            let c = col + j;
            let y = c / w;
            let x = c - y * w;
            O[ooff + co * 4u * n + (2u * y + sub / 2u) * 2u * w + 2u * x + (sub & 1u)] = o[j];
        }
    }
}

