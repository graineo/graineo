// Kernels of the local adjustments on the image that stays on the card (resident.rs). The 16-bit image goes to linear
// floats (`unpack`), the layers follow in the document's order (`layers`: every layer without a spatial filter of a
// run in one pass over the pixels; a layer with one gets the box planes first, `box_h`, `box_v_*`), and `pack` writes the
// 16-bit result, keeping the original value wherever no layer changed the sample (as `develop::local::apply_view`).
// The arithmetic of a layer is `layer_pixel` of gpu_layer.wgsl, the same as the shader that applies one layer.
//
// Control block `ctl` (uniform, u32 words; floats bit-cast): 0 width, 1 height, 2 pixels, 3 first layer, 4 layer count,
// 5 values per weight slot, 6 box radius, 7 threads per row of a 2-D dispatch of a linear kernel, 8 values (3 x pixels).
@group(0) @binding(0) var<uniform> ctl: array<vec4<u32>, 16>;
@group(0) @binding(1) var<storage, read> lp: array<f32>;
@group(0) @binding(2) var<storage, read_write> work: array<f32>;
@group(0) @binding(3) var<storage, read> weights: array<u32>;
@group(0) @binding(4) var<storage, read_write> fine: array<f32>;
@group(0) @binding(5) var<storage, read_write> medium: array<f32>;
@group(0) @binding(6) var<storage, read_write> wide: array<f32>;
@group(0) @binding(7) var<storage, read> gt: array<f32>;
@group(0) @binding(8) var<storage, read_write> temp: array<f32>;
@group(0) @binding(9) var<storage, read> img_in: array<u32>;
@group(0) @binding(10) var<storage, read_write> img_out: array<u32>;

const STRIDE: u32 = 1064u;
const P_AMOUNT: u32 = 1061u;
const P_SLOT: u32 = 1062u;

var<private> layer_base: u32 = 0u;
fn pp(k: u32) -> f32 { return lp[layer_base + k]; }
fn cu(k: u32) -> u32 { return ctl[k >> 2u][k & 3u]; }

#SHARED#

fn linear_index(g: vec3<u32>) -> u32 { return g.y * cu(7u) + g.x; }

// the 16-bit value number `k` of a packed image (two per word)
fn v16(k: u32) -> u32 {
    let word = img_in[k >> 1u];
    return select(word & 0xffffu, word >> 16u, (k & 1u) == 1u);
}

// 16-bit sRGB value → linear light, as `srgb16::to_linear`
@compute @workgroup_size(256)
fn unpack(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = linear_index(g);
    if k >= cu(8u) {
        return;
    }
    work[k] = dec(f32(v16(k)) / 65535.0);
}

// linear light → 16-bit sRGB, as `srgb16::to_srgb16`, only for samples a layer changed (the bit pattern differs from
// the unpacked original); the others keep their value exactly. One thread per word (two values).
@compute @workgroup_size(256)
fn pack(@builtin(global_invocation_id) g: vec3<u32>) {
    let word = linear_index(g);
    let values = cu(8u);
    if word * 2u >= values {
        return;
    }
    var out = 0u;
    for (var h = 0u; h < 2u; h++) {
        let k = word * 2u + h;
        if k >= values {
            break;
        }
        let original = v16(k);
        let before = dec(f32(original) / 65535.0);
        let now = work[k];
        var v = original;
        if bitcast<u32>(now) != bitcast<u32>(before) {
            v = u32(round(clamp(enc(max(now, 0.0)), 0.0, 1.0) * 65535.0));
        }
        out |= v << (16u * h);
    }
    img_out[word] = out;
}

// Weight of pixel `i` in slot `slot` of the page, 0 … 1 (16 bit, two per word).
fn weight_at(slot: u32, i: u32) -> f32 {
    let k = slot * cu(5u) + i;
    let word = weights[k >> 1u];
    return f32(select(word & 0xffffu, word >> 16u, (k & 1u) == 1u)) / 65535.0;
}

// The layers `first` … `first + count` of the parameter block, in order, on every pixel: the output of one is the input
// of the next, as the processor applies them one after the other. Spatial planes are bound only for a layer that has
// a spatial filter (and then it is the only one of its run).
@compute @workgroup_size(16, 16)
fn layers(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = cu(0u);
    let h = cu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let i = g.y * w + g.x;
    let j = i * 3u;
    var v = vec3<f32>(work[j], work[j + 1u], work[j + 2u]);
    let first = cu(3u);
    let count = cu(4u);
    for (var n = 0u; n < count; n++) {
        layer_base = (first + n) * STRIDE;
        let a = weight_at(u32(pp(P_SLOT)), i) * pp(P_AMOUNT);
        if a == 0.0 {
            continue;
        }
        let q = layer_pixel(v, j);
        v = v + a * (q - v);
    }
    work[j] = v.x;
    work[j + 1u] = v.y;
    work[j + 2u] = v.z;
}

// One box pass over the rows of `work` into `temp`, radius `ctl[6]`, edges clamped (as gpu.wgsl `box_h`).
@compute @workgroup_size(64)
fn box_h(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = cu(0u);
    let h = cu(1u);
    if id.x >= h * 3u {
        return;
    }
    let y = id.x / 3u;
    let c = id.x % 3u;
    let r = clamp(i32(cu(6u)), 0, 1048576);
    var sum = 0.0;
    for (var d = -r; d <= r; d++) {
        let x = u32(clamp(d, 0, i32(w) - 1));
        sum += work[(y * w + x) * 3u + c];
    }
    for (var x = 0u; x < w; x++) {
        temp[(y * w + x) * 3u + c] = sum / f32(2 * r + 1);
        let add = min(x + u32(r) + 1u, w - 1u);
        let sub = u32(max(i32(x) - r, 0));
        sum += work[(y * w + add) * 3u + c] - work[(y * w + sub) * 3u + c];
    }
}

// The same over the columns of `temp` into the plane `#PLANE#`.
@compute @workgroup_size(64)
fn box_v_#PLANE#(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = cu(0u);
    let h = cu(1u);
    if id.x >= w * 3u {
        return;
    }
    let x = id.x / 3u;
    let c = id.x % 3u;
    let r = clamp(i32(cu(6u)), 0, 1048576);
    var sum = 0.0;
    for (var d = -r; d <= r; d++) {
        let y = u32(clamp(d, 0, i32(h) - 1));
        sum += temp[(y * w + x) * 3u + c];
    }
    for (var y = 0u; y < h; y++) {
        #PLANE#[(y * w + x) * 3u + c] = sum / f32(2 * r + 1);
        let add = min(y + u32(r) + 1u, h - 1u);
        let sub = u32(max(i32(y) - r, 0));
        sum += temp[(add * w + x) * 3u + c] - temp[(sub * w + x) * 3u + c];
    }
}
