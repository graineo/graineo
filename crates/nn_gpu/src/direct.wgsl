// Convolutions and resampling of pixel-major maps (`[pixels × channels]`, the layout of token maps: row y, column x,
// channels contiguous) for any plane size: the kernels of nn_gpu for the heads of vision transformers (DPT), where the
// planes are `patches × k` wide with no divisor in common with the tiles of the planar kernels.
//
// Every loop has a bound from the parameters and a step of 1, see `pools::trusted_shader`.

// the bindings of every nn_gpu kernel (P parameters, inputs A–D, output O): A the input map, B the weights, C the bias,
// D the residual
@group(0) @binding(0) var<storage, read> P: array<u32>;
@group(0) @binding(1) var<storage, read> X: array<f32>;
@group(0) @binding(2) var<storage, read> W: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> BIAS: array<f32>;
@group(0) @binding(4) var<storage, read> RES: array<f32>;
@group(0) @binding(5) var<storage, read_write> O: array<f32>;

// Convolution, one thread per output pixel and 8 output channels (a second grid axis steps over blocks of 8):
//   mode 0: k × k, stride s, zero padding p;   mode 1: transposed k × k with stride k (every output pixel takes the
//   one input pixel above it and the weights of its own position in the k × k block, as a "depth to space" matrix
//   product).
// The weights are `[taps · cin × coutp]` (k index = tap · cin + channel, `coutp` = output channels padded to 8); the
// sum runs over taps, then channels, in ascending order.
// P: 0 ih, 1 iw, 2 cin, 3 oh, 4 ow, 5 cout, 6 coutp, 7 mode, 8 k, 9 stride, 10 pad,
//    11 flags (1 ReLU of the input, 2 ReLU of the result, 4 add the residual), 12 pixels (oh · ow)
@compute @workgroup_size(64)
fn conv_nhwc(@builtin(workgroup_id) g: vec3<u32>, @builtin(local_invocation_index) t: u32) {
    let p = g.x * 64u + t;
    if (p >= P[12]) {
        return;
    }
    let ih = P[0];
    let iw = P[1];
    let cin = P[2];
    let ow = P[4];
    let cout = P[5];
    let w4 = P[6] / 4u;
    let flags = P[11];
    let relu_in = (flags & 1u) != 0u;
    let wb = g.y * 2u;
    let oy = p / ow;
    let ox = p - oy * ow;
    var a0 = vec4<f32>(0.0);
    var a1 = vec4<f32>(0.0);
    let k = P[8];
    if (P[7] == 0u) {
        let stride = P[9];
        let pad = i32(P[10]);
        for (var ky = 0u; ky < k; ky++) {
            let iy = i32(oy * stride + ky) - pad;
            if (iy < 0 || iy >= i32(ih)) {
                continue;
            }
            for (var kx = 0u; kx < k; kx++) {
                let ix = i32(ox * stride + kx) - pad;
                if (ix < 0 || ix >= i32(iw)) {
                    continue;
                }
                let xb = (u32(iy) * iw + u32(ix)) * cin;
                let kb = (ky * k + kx) * cin;
                for (var c = 0u; c < cin; c++) {
                    var x = X[xb + c];
                    if (relu_in) {
                        x = max(x, 0.0);
                    }
                    let wi = (kb + c) * w4 + wb;
                    a0 = fma(vec4<f32>(x), W[wi], a0);
                    a1 = fma(vec4<f32>(x), W[wi + 1u], a1);
                }
            }
        }
    } else {
        let iy = oy / k;
        let ix = ox / k;
        let xb = (iy * iw + ix) * cin;
        let kb = ((oy - iy * k) * k + (ox - ix * k)) * cin;
        for (var c = 0u; c < cin; c++) {
            var x = X[xb + c];
            if (relu_in) {
                x = max(x, 0.0);
            }
            let wi = (kb + c) * w4 + wb;
            a0 = fma(vec4<f32>(x), W[wi], a0);
            a1 = fma(vec4<f32>(x), W[wi + 1u], a1);
        }
    }
    var acc = array<f32, 8>(a0.x, a0.y, a0.z, a0.w, a1.x, a1.y, a1.z, a1.w);
    for (var j = 0u; j < 8u; j++) {
        let co = g.y * 8u + j;
        if (co < cout) {
            var v = acc[j] + BIAS[co];
            if ((flags & 2u) != 0u) {
                v = max(v, 0.0);
            }
            if ((flags & 4u) != 0u) {
                v = v + RES[p * cout + co];
            }
            O[p * cout + co] = v;
        }
    }
}

// Bilinear resampling of a pixel-major map `ih × iw × c` → `oh × ow × c`: half-pixel centres (ONNX/PyTorch default,
// edge clamped) or `align_corners`. P: total (oh · ow · c), ih, iw, oh, ow, c, align
@compute @workgroup_size(256)
fn resize_nhwc(@builtin(global_invocation_id) id: vec3<u32>) {
    let e = id.x + id.y * 16776960u;
    if (e >= P[0]) {
        return;
    }
    let ih = P[1];
    let iw = P[2];
    let oh = P[3];
    let ow = P[4];
    let c = P[5];
    let ch = e % c;
    let p = e / c;
    let oy = f32(p / ow);
    let ox = f32(p % ow);
    var fy: f32;
    var fx: f32;
    if (P[6] == 1u) {
        fy = select(0.0, oy * f32(ih - 1u) / f32(max(oh, 2u) - 1u), oh > 1u);
        fx = select(0.0, ox * f32(iw - 1u) / f32(max(ow, 2u) - 1u), ow > 1u);
    } else {
        fy = max((oy + 0.5) * f32(ih) / f32(oh) - 0.5, 0.0);
        fx = max((ox + 0.5) * f32(iw) / f32(ow) - 0.5, 0.0);
    }
    let y0 = min(u32(floor(fy)), ih - 1u);
    let x0 = min(u32(floor(fx)), iw - 1u);
    let y1 = min(y0 + 1u, ih - 1u);
    let x1 = min(x0 + 1u, iw - 1u);
    let ty = fy - f32(y0);
    let tx = fx - f32(x0);
    let a = X[(y0 * iw + x0) * c + ch];
    let b = X[(y0 * iw + x1) * c + ch];
    let cc = X[(y1 * iw + x0) * c + ch];
    let d = X[(y1 * iw + x1) * c + ch];
    O[e] = (a * (1.0 - tx) + b * tx) * (1.0 - ty) + (cc * (1.0 - tx) + d * tx) * ty;
}
