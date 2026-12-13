// Matrix product of row-major activations [rows × channels] with a weight matrix (linear layers, 1×1 convolutions of
// token maps, im2col convolutions): the kernel of nn_gpu for transformer-style networks. Every loop has a bound from
// the parameters and a step of 1 (or a fixed step), see `pools::trusted_shader`.

@group(0) @binding(0) var<storage, read> P: array<u32>;
@group(0) @binding(1) var<storage, read> A: array<f32>;
@group(0) @binding(2) var<storage, read> B: array<f32>;
@group(0) @binding(3) var<storage, read> C: array<f32>;
@group(0) @binding(4) var<storage, read> D: array<f32>;
@group(0) @binding(5) var<storage, read_write> O: array<f32>;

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

// activation `act` (0 none, 1 GELU, 2 ReLU, 3 LeakyReLU with `slope`, 4 sigmoid)
fn activate(x: f32, act: u32, slope: f32) -> f32 {
    switch act {
        case 1u: { return gelu(x); }
        case 2u: { return max(x, 0.0); }
        case 3u: { return select(x, x * slope, x < 0.0); }
        case 4u: { return 1.0 / (1.0 + exp(-x)); }
        default: { return x; }
    }
}

// ───────────────────────────────────────── matrix product
// O[m×n] (row stride ldo) = A[m×k] (row stride lda, first column aoff) · Bᵀ, B = weight [n×k] from woff, + bias C
// (from boff, if has_bias). mode 0: store, 1: store the activation of it (P[10]: 1 GELU, 2 ReLU, 3 LeakyReLU with
// slope P[11], 4 sigmoid), 2: add to O (residual).
// Tiles of 64×64 per group of 16×16 threads, 4×4 values per thread, 16 steps of k per tile load.
var<workgroup> TA: array<f32, 1024>;
var<workgroup> TB: array<f32, 1024>;

@compute @workgroup_size(16, 16)
fn gemm(@builtin(local_invocation_id) l: vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {
    let m = P[0];
    let n = P[1];
    let k = P[2];
    let lda = P[3];
    let aoff = P[4];
    let woff = P[5];
    let boff = P[6];
    let ldo = P[7];
    let mode = P[8];
    let has_bias = P[9];
    let row0 = g.y * 64u;
    let col0 = g.x * 64u;
    let t = l.y * 16u + l.x;
    var acc0 = vec4<f32>(0.0);
    var acc1 = vec4<f32>(0.0);
    var acc2 = vec4<f32>(0.0);
    var acc3 = vec4<f32>(0.0);
    let steps = (k + 15u) / 16u;
    for (var s = 0u; s < steps; s++) {
        let k0 = s * 16u;
        for (var q = 0u; q < 4u; q++) {
            let e = t + q * 256u;
            let r = e >> 4u;
            let kk = e & 15u;
            let gk = k0 + kk;
            var a = 0.0;
            let gr = row0 + r;
            if (gr < m && gk < k) {
                a = A[gr * lda + aoff + gk];
            }
            TA[kk * 64u + r] = a;
            var b = 0.0;
            let gc = col0 + r;
            if (gc < n && gk < k) {
                b = B[woff + gc * k + gk];
            }
            TB[kk * 64u + r] = b;
        }
        workgroupBarrier();
        for (var kk = 0u; kk < 16u; kk++) {
            let ia = kk * 64u + l.y * 4u;
            let ib = kk * 64u + l.x * 4u;
            let a = vec4<f32>(TA[ia], TA[ia + 1u], TA[ia + 2u], TA[ia + 3u]);
            let b = vec4<f32>(TB[ib], TB[ib + 1u], TB[ib + 2u], TB[ib + 3u]);
            acc0 += a.x * b;
            acc1 += a.y * b;
            acc2 += a.z * b;
            acc3 += a.w * b;
        }
        workgroupBarrier();
    }
    for (var i = 0u; i < 4u; i++) {
        let row = row0 + l.y * 4u + i;
        if (row >= m) {
            break;
        }
        var v = acc0;
        if (i == 1u) {
            v = acc1;
        } else if (i == 2u) {
            v = acc2;
        } else if (i == 3u) {
            v = acc3;
        }
        for (var j = 0u; j < 4u; j++) {
            let col = col0 + l.x * 4u + j;
            if (col < n) {
                var x = v[j];
                if (has_bias != 0u) {
                    x += C[boff + col];
                }
                let o = row * ldo + col;
                if (mode == 1u) {
                    O[o] = activate(x, P[10], bitcast<f32>(P[11]));
                } else if (mode == 2u) {
                    O[o] = O[o] + x;
                } else {
                    O[o] = x;
                }
            }
        }
    }
}

