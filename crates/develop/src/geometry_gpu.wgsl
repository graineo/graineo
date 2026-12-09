// Geometry of a finished Foveon image on the GPU (`geometry_gpu.rs`). Three shaders are put together there from the
// parts of this file (between the `//!part` lines), each with its own bindings, because a word is a float in one and
// an integer in another (integers must never travel as floats: a denormal or NaN pattern may be flushed or changed):
// - crop, f32: crop, fine angle, quarter turns, perspective, guided perspective, wide angle (`crop_resample`)
// - crop, 16 bit: the same on packed 16-bit images (`crop_resample_u16`)
// - lens: `vignette`, `geometrie` of raw/src/lens_grid.wgsl
// The CPU versions (`geometry::apply`, `geometry::apply_f32`, `raw::lens::Correction::apply`) are the reference.
// Bindings: p = parameters, a = source image (RGB interleaved), b = map or grid, c = output image, d = Lanczos weights.

//!part bindings-lens
@group(0) @binding(0) var<storage, read> p: array<f32>;
@group(0) @binding(1) var<storage, read_write> a: array<f32>;
@group(0) @binding(2) var<storage, read_write> b: array<f32>;
@group(0) @binding(3) var<storage, read_write> c: array<f32>;
@group(0) @binding(4) var<storage, read_write> d: array<f32>;
fn breite() -> i32 { return i32(p[0]); }
fn hoehe() -> i32 { return i32(p[1]); }

//!part bindings-crop-f32
@group(0) @binding(0) var<storage, read> p: array<f32>;
@group(0) @binding(1) var<storage, read_write> a: array<f32>;
@group(0) @binding(2) var<storage, read_write> b: array<u32>;
@group(0) @binding(3) var<storage, read_write> c: array<f32>;
@group(0) @binding(4) var<storage, read_write> d: array<f32>;
fn source(v: u32) -> f32 { return a[v]; }

//!part bindings-crop-u16
@group(0) @binding(0) var<storage, read> p: array<f32>;
@group(0) @binding(1) var<storage, read_write> a: array<u32>;
@group(0) @binding(2) var<storage, read_write> b: array<u32>;
@group(0) @binding(3) var<storage, read_write> c: array<u32>;
@group(0) @binding(4) var<storage, read_write> d: array<f32>;
fn source(v: u32) -> f32 { return f32((a[v >> 1u] >> ((v & 1u) * 16u)) & 0xffffu); }

//!part crop
// Crop resampling, as `geometry::apply_f32` / `geometry::apply` (Lanczos-3, 64 phases, weights in d (64 × 6)).
// p[0], p[1] output size; p[2], p[3] source size; p[7] value outside the image; p[8] first output row (f32) or first
// output pixel pair (16 bit) of this band; the 16-bit variant reads a as 16-bit values, two per word (`GpuFormat::U16`).
// b = map of the taps per output pixel (`Crop::map`, u32 bits): x0 · 64 + phase x, y0 · 64 + phase y; 0x40000000 outside.

// RGB of output pixel i (row-major); `outside` when the map marks it
fn resample(i: u32) -> vec4<f32> {
    let w = i32(p[2]);
    let h = i32(p[3]);
    let mx = b[2u * i];
    let my = b[2u * i + 1u];
    if (mx == 0x40000000u) {
        return vec4<f32>(p[7], p[7], p[7], 1.0);
    }
    let x0 = i32(mx >> 6u);
    let y0 = i32(my >> 6u);
    let kx = mx & 63u;
    let ky = my & 63u;
    if (kx == 0u && ky == 0u) {
        // on a source pixel: the filter gives that pixel (geometry.rs, `phase_zero_returns_the_pixel`)
        let j = 3u * u32(y0 * w + x0);
        return vec4<f32>(source(j), source(j + 1u), source(j + 2u), 1.0);
    }
    var acc = vec3<f32>(0.0);
    for (var k = 0; k < 6; k++) {
        let yy = clamp(y0 + k - 2, 0, h - 1);
        var r = vec3<f32>(0.0);
        for (var t = 0; t < 6; t++) {
            let xx = clamp(x0 + t - 2, 0, w - 1);
            let j = 3u * u32(yy * w + xx);
            r += d[kx * 6u + u32(t)] * vec3<f32>(source(j), source(j + 1u), source(j + 2u));
        }
        acc += d[ky * 6u + u32(k)] * r;
    }
    return vec4<f32>(acc, 0.0);
}

//!part crop-f32
// f32 output, one pixel per invocation
@compute @workgroup_size(16, 16)
fn crop_resample(@builtin(global_invocation_id) g: vec3<u32>) {
    let ow = i32(p[0]);
    let x = i32(g.x);
    let y = i32(g.y) + i32(p[8]);
    if (x >= ow || y >= i32(p[1])) { return; }
    let i = u32(y * ow + x);
    let v = resample(i);
    c[3u * i] = v.x;
    c[3u * i + 1u] = v.y;
    c[3u * i + 2u] = v.z;
}

//!part crop-u16
// 16-bit value as `geometry::resample_rect` rounds it (copies and the outside fill stay as they are)
fn to16(v: f32, exact: bool) -> u32 {
    if (exact) { return u32(v); }
    return u32(clamp(v + 0.5, 0.0, 65535.0));
}

// 16-bit output: two pixels (six values, three whole words) per invocation, so no two invocations share a word
@compute @workgroup_size(256)
fn crop_resample_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let n = u32(p[0]) * u32(p[1]);
    let pair = g.x + g.y * 65535u * 256u + u32(p[8]);
    let i = 2u * pair;
    if (i >= n) { return; }
    let v0 = resample(i);
    var v1 = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if (i + 1u < n) { v1 = resample(i + 1u); }
    let e0 = v0.w > 0.5;
    let e1 = v1.w > 0.5;
    c[3u * pair] = to16(v0.x, e0) | (to16(v0.y, e0) << 16u);
    c[3u * pair + 1u] = to16(v0.z, e0) | (to16(v1.x, e1) << 16u);
    // an odd last pixel ends in the middle word: no third word (an out-of-range index is clamped, not dropped)
    if (i + 1u < n) { c[3u * pair + 2u] = to16(v1.y, e1) | (to16(v1.z, e1) << 16u); }
}
