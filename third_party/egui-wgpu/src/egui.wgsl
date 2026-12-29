// Vertex shader bindings

struct VertexOutput {
    @location(0) tex_coord: vec2<f32>,
    @location(1) color: vec4<f32>, // gamma 0-1
    @builtin(position) position: vec4<f32>,
};

struct Locals {
    screen_size: vec2<f32>,

    /// 1 if dithering is enabled, 0 otherwise
    dithering: u32,

    /// 1 to do manual filtering for more predictable kittest snapshot images.
    /// See also https://github.com/emilk/egui/issues/5295
    predictable_texture_filtering: u32,

    /// graineo: colour proof of photo textures. [0..3) rows linear sRGB → proof space,
    /// [3..6) rows back, [6] flags (x: limit, y: warning), [7] warning colour (sRGB-encoded).
    photo_proof: array<vec4<f32>, 8>,

    /// graineo: display profile. [0..3) rows linear sRGB → linear display RGB, [3] flags (x: on),
    /// [4..52) per channel 64 display encodings over sRGB-encoded linear values (16 vec4 per channel).
    display_profile: array<vec4<f32>, 52>,
};
@group(0) @binding(0) var<uniform> r_locals: Locals;


// -----------------------------------------------
// Adapted from
// https://www.shadertoy.com/view/llVGzG
// Originally presented in:
// Jimenez 2014, "Next Generation Post-Processing in Call of Duty"
//
// A good overview can be found in
// https://blog.demofox.org/2022/01/01/interleaved-gradient-noise-a-different-kind-of-low-discrepancy-sequence/
// via https://github.com/rerun-io/rerun/
fn interleaved_gradient_noise(n: vec2<f32>) -> f32 {
    let f = 0.06711056 * n.x + 0.00583715 * n.y;
    return fract(52.9829189 * fract(f));
}

fn dither_interleaved(rgb: vec3<f32>, levels: f32, frag_coord: vec4<f32>) -> vec3<f32> {
    var noise = interleaved_gradient_noise(frag_coord.xy);
    // scale down the noise slightly to ensure flat colors aren't getting dithered
    noise = (noise - 0.5) * 0.95;
    return rgb + noise / (levels - 1.0);
}

// 0-1 linear  from  0-1 sRGB gamma
fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

// 0-1 sRGB gamma  from  0-1 linear
fn gamma_from_linear_rgb(rgb: vec3<f32>) -> vec3<f32> {
    let cutoff = rgb < vec3<f32>(0.0031308);
    let lower = rgb * vec3<f32>(12.92);
    let higher = vec3<f32>(1.055) * pow(rgb, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(higher, lower, cutoff);
}

// 0-1 sRGBA gamma  from  0-1 linear
fn gamma_from_linear_rgba(linear_rgba: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(gamma_from_linear_rgb(linear_rgba.rgb), linear_rgba.a);
}

// [u8; 4] SRGB as u32 -> [r, g, b, a] in 0.-1
fn unpack_color(color: u32) -> vec4<f32> {
    return vec4<f32>(
        f32(color & 255u),
        f32((color >> 8u) & 255u),
        f32((color >> 16u) & 255u),
        f32((color >> 24u) & 255u),
    ) / 255.0;
}

fn position_from_screen(screen_pos: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        2.0 * screen_pos.x / r_locals.screen_size.x - 1.0,
        1.0 - 2.0 * screen_pos.y / r_locals.screen_size.y,
        0.0,
        1.0,
    );
}

@vertex
fn vs_main(
    @location(0) a_pos: vec2<f32>,
    @location(1) a_tex_coord: vec2<f32>,
    @location(2) a_color: u32,
) -> VertexOutput {
    var out: VertexOutput;
    out.tex_coord = a_tex_coord;
    out.color = unpack_color(a_color);
    out.position = position_from_screen(a_pos);
    return out;
}

// Fragment shader bindings

@group(1) @binding(0) var r_tex_color: texture_2d<f32>;
@group(1) @binding(1) var r_tex_sampler: sampler;


/// Set in bit 0 of `r_tex_flags` if the sampler uses nearest filtering.
///
/// Must match `TEX_FLAG_NEAREST` in `renderer.rs`.
const TEX_FLAG_NEAREST: u32 = 1u;

/// Wrap modes, stored in bits 1+ of `r_tex_flags`.
///
/// Must match the `WRAP_MODE_*` constants in `renderer.rs`.
const WRAP_MODE_CLAMP_TO_EDGE: u32 = 0u;

/// graineo: photo texture (colour proof applies) and HDR photo (values above 1 are brightness).
/// Must match `TEX_FLAG_PHOTO` / `TEX_FLAG_HDR` in `renderer.rs`.
const TEX_FLAG_PHOTO: u32 = 8u;
const TEX_FLAG_HDR: u32 = 16u;
/// graineo: how the texture is reduced, in `r_tex_flags[1]` (0: bilinear lookup). Must match `Averaging` in `renderer.rs`.
const AVERAGED_SHARP: u32 = 1u;
const AVERAGED_QUICK: u32 = 2u;
const WRAP_MODE_REPEAT: u32 = 1u;
const WRAP_MODE_MIRRORED_REPEAT: u32 = 2u;

/// Texture flags, only read when `predictable_texture_filtering` is on.
///
/// Bit 0: `TEX_FLAG_NEAREST`.
/// Bits 1+: one of the `WRAP_MODE_*` constants.
@group(1) @binding(2) var<uniform> r_tex_flags: vec4<u32>;

/// Map a texel coordinate to a valid texel according to the texture's wrap mode.
fn wrap_texel_coord(coord: vec2<i32>, texture_size: vec2<i32>) -> vec2<i32> {
    let wrap_mode = r_tex_flags[0] >> 1u;
    if wrap_mode == WRAP_MODE_REPEAT {
        return ((coord % texture_size) + texture_size) % texture_size;
    } else if wrap_mode == WRAP_MODE_MIRRORED_REPEAT {
        let period = 2 * texture_size;
        let phase = ((coord % period) + period) % period;
        return min(phase, period - vec2<i32>(1, 1) - phase);
    } else {
        // WRAP_MODE_CLAMP_TO_EDGE
        return clamp(coord, vec2<i32>(0, 0), texture_size - vec2<i32>(1, 1));
    }
}

// graineo: minification by averaging ---------------------------------------------------------------------------

/// One axis of the kernel. Up to a reduction of 1:8 every texel under it counts, beyond that the lookups are spread
/// evenly over it.
struct AveragedAxis {
    /// sample position in texels (texel centers at whole numbers)
    center: f32,
    /// texels per screen pixel, at least 1
    ratio: f32,
    /// half width of the kernel in texels
    reach: f32,
    sharp: f32,
    spacing: f32,
    first: f32,
}

fn averaged_axis(center: f32, ratio: f32) -> AveragedAxis {
    let reach = select(2.0 * ratio, 0.5 * (ratio + 1.0), r_tex_flags[1] == AVERAGED_QUICK);
    let start = center - reach;
    return AveragedAxis(center, ratio, reach, smoothstep(1.0, 1.25, ratio), max(1.0, ratio / 8.0), select(start, floor(start) + 1.0, ratio <= 8.0));
}

/// Kernel for a texel `d` texels from the center. Sharp: Catmull-Rom (one of the resampling filters of the export,
/// two screen pixels to each side); just below 1:1 it fades in from the tent of the bilinear lookup, so zooming shows
/// no step there. Quick: the part of the texel under the pixel (the bilinear picture averaged over one pixel).
fn averaged_kernel(axis: AveragedAxis, d: f32) -> f32 {
    if r_tex_flags[1] == AVERAGED_QUICK {
        return clamp(axis.reach - abs(d), 0.0, 1.0);
    }
    let x = abs(d) / axis.ratio;
    let near = (1.5 * x - 2.5) * x * x + 1.0;
    let far = ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0;
    let cubic = select(select(0.0, far, x < 2.0), near, x < 1.0);
    return mix(max(1.0 - x, 0.0), cubic, axis.sharp);
}

/// The bilinear lookup at texel `p` of an axis: its position in texels (x), its weight (y) and the next `p` (z).
/// (Computed where it is needed: arrays of weights made the shader several times slower.)
fn averaged_lookup(axis: AveragedAxis, p: f32) -> vec3<f32> {
    let q = p + axis.spacing;
    let dp = p - axis.center;
    let dq = q - axis.center;
    let a = averaged_kernel(axis, dp);
    let b = averaged_kernel(axis, dq);
    // one lookup between two texels weighs both, if their weights have the same sign: the sharp kernel changes it one
    // screen pixel from the center
    if r_tex_flags[1] == AVERAGED_SHARP && (abs(dp) < axis.ratio) != (abs(dq) < axis.ratio) {
        return vec3<f32>(p, a, q);
    }
    let w = a + b;
    return vec3<f32>(p + axis.spacing * clamp(b / select(w, 1.0, w == 0.0), 0.0, 1.0), w, q + axis.spacing);
}

/// The texture reduced to the screen's pixels: every texel under a pixel counts, as in a scaled export (the encoded
/// values are averaged, as there). `footprint`: texels per screen pixel along both axes of the texture.
fn sample_averaged(uv: vec2<f32>, footprint: vec2<f32>) -> vec4<f32> {
    if footprint.x <= 1.0 && footprint.y <= 1.0 {
        return textureSampleLevel(r_tex_color, r_tex_sampler, uv, 0.0);
    }
    let size = vec2<f32>(textureDimensions(r_tex_color, 0));
    let across = averaged_axis(uv.x * size.x - 0.5, max(footprint.x, 1.0));
    let down = averaged_axis(uv.y * size.y - 0.5, max(footprint.y, 1.0));
    let end = vec2<f32>(across.center + across.reach, down.center + down.reach);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    // the negative lobes must not make anything brighter than white or darker than black that was not so before
    var lo = vec4<f32>(0.0);
    var hi = vec4<f32>(1.0);
    for (var y = down.first; y < end.y; ) {
        let row = averaged_lookup(down, y);
        for (var x = across.first; x < end.x; ) {
            let column = averaged_lookup(across, x);
            let c = textureSampleLevel(r_tex_color, r_tex_sampler, (vec2<f32>(column.x, row.x) + 0.5) / size, 0.0);
            let w = column.y * row.y;
            sum += c * w;
            weight += w;
            lo = min(lo, c);
            hi = max(hi, c);
            x = column.z;
        }
        y = row.z;
    }
    return clamp(sum / weight, lo, hi);
}

fn sample_texture(in: VertexOutput) -> vec4<f32> {
    if r_tex_flags[1] != 0u {
        let size = vec2<f32>(textureDimensions(r_tex_color, 0));
        let dx = dpdx(in.tex_coord);
        let dy = dpdy(in.tex_coord);
        return sample_averaged(in.tex_coord, vec2<f32>(length(vec2<f32>(dx.x, dy.x)), length(vec2<f32>(dx.y, dy.y))) * size);
    }
    if r_locals.predictable_texture_filtering == 0 {
        // Hardware filtering: fast, but varies across GPUs and drivers.
        return textureSample(r_tex_color, r_tex_sampler, in.tex_coord);
    } else {
        let texture_size = vec2<i32>(textureDimensions(r_tex_color, 0));
        let texture_size_f = vec2<f32>(texture_size);

        if (r_tex_flags[0] & TEX_FLAG_NEAREST) != 0u {
            // Nearest filtering: load the texel under the sample position.
            let texel = wrap_texel_coord(vec2<i32>(floor(in.tex_coord * texture_size_f)), texture_size);
            return textureLoad(r_tex_color, texel, 0);
        }

        // Manual bilinear filtering with four taps at pixel centers using textureLoad
        let pixel_coord = in.tex_coord * texture_size_f - 0.5;
        let pixel_fract = fract(pixel_coord);
        let pixel_floor = vec2<i32>(floor(pixel_coord));

        let p00 = wrap_texel_coord(pixel_floor + vec2<i32>(0, 0), texture_size);
        let p10 = wrap_texel_coord(pixel_floor + vec2<i32>(1, 0), texture_size);
        let p01 = wrap_texel_coord(pixel_floor + vec2<i32>(0, 1), texture_size);
        let p11 = wrap_texel_coord(pixel_floor + vec2<i32>(1, 1), texture_size);

        // Load at pixel centers
        let tl = textureLoad(r_tex_color, p00, 0);
        let tr = textureLoad(r_tex_color, p10, 0);
        let bl = textureLoad(r_tex_color, p01, 0);
        let br = textureLoad(r_tex_color, p11, 0);

        // Manual bilinear interpolation
        let top = mix(tl, tr, pixel_fract.x);
        let bottom = mix(bl, br, pixel_fract.x);
        return mix(top, bottom, pixel_fract.y);
    }
}

// graineo: extended sRGB transfer (mirrored for negative values) and back
fn linear_from_extended(e: vec3<f32>) -> vec3<f32> {
    let a = abs(e);
    let l = select(pow((a + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4)), a / vec3<f32>(12.92), a < vec3<f32>(0.04045));
    return sign(e) * l;
}

fn extended_from_linear(l: vec3<f32>) -> vec3<f32> {
    let a = abs(l);
    let e = select(vec3<f32>(1.055) * pow(a, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055), a * vec3<f32>(12.92), a < vec3<f32>(0.0031308));
    return sign(l) * e;
}

// graineo: colour proof of photo textures (soft proof / gamut warning), only a uniform: switching
// computes nothing. Other textures (UI, 8-bit thumbnails) pass unchanged.
fn photo_proof(tex: vec4<f32>) -> vec4<f32> {
    let flags = r_tex_flags[0];
    let pf = r_locals.photo_proof[6];
    if (flags & TEX_FLAG_PHOTO) == 0u || (pf.x < 0.5 && pf.y < 0.5) {
        return tex;
    }
    let c = linear_from_extended(tex.rgb);
    let p = r_locals.photo_proof;
    let t = vec3<f32>(dot(p[0].xyz, c), dot(p[1].xyz, c), dot(p[2].xyz, c));
    let hi = select(1.0, 1.0e30, (flags & TEX_FLAG_HDR) != 0u);
    let outside = any(t < vec3<f32>(-0.002)) || any(t > vec3<f32>(hi + 0.002));
    if pf.y > 0.5 && outside {
        return vec4<f32>(p[7].rgb, tex.a);
    }
    if pf.x > 0.5 {
        let k = clamp(t, vec3<f32>(0.0), vec3<f32>(hi));
        let b = vec3<f32>(dot(p[3].xyz, k), dot(p[4].xyz, k), dot(p[5].xyz, k));
        return vec4<f32>(extended_from_linear(b), tex.a);
    }
    return tex;
}

// graineo: one node of a channel's display table (64 floats packed into 16 vec4)
fn display_node(c: u32, i: u32) -> f32 {
    let k = c * 64u + i;
    return r_locals.display_profile[4u + k / 4u][k % 4u];
}

// graineo: last step for every pixel – sRGB (gamma-space, premultiplied) → monitor profile. Off (flag 0) on sRGB
// monitors, on macOS (the window server converts) and when no profile is known.
fn display_transform(c: vec4<f32>) -> vec4<f32> {
    if r_locals.display_profile[3].x < 0.5 || c.a <= 0.0 {
        return c;
    }
    let p = r_locals.display_profile;
    let lin = linear_from_extended(clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0)));
    let d = clamp(vec3<f32>(dot(p[0].xyz, lin), dot(p[1].xyz, lin), dot(p[2].xyz, lin)), vec3<f32>(0.0), vec3<f32>(1.0));
    let u = extended_from_linear(d) * 63.0;
    var out = vec3<f32>(0.0);
    for (var ch = 0u; ch < 3u; ch++) {
        let i = min(u32(u[ch]), 62u);
        let f = u[ch] - f32(i);
        out[ch] = mix(display_node(ch, i), display_node(ch, i + 1u), f);
    }
    return vec4<f32>(out * c.a, c.a);
}

@fragment
fn fs_main_linear_framebuffer(in: VertexOutput) -> @location(0) vec4<f32> {
    // We expect "normal" textures that are NOT sRGB-aware.
    let tex_gamma = photo_proof(sample_texture(in));
    var out_color_gamma = display_transform(in.color * tex_gamma);
    // Dither the float color down to eight bits to reduce banding.
    // This step is optional for egui backends.
    // Note that dithering is performed on the gamma encoded values,
    // because this function is used together with a srgb converting target.
    if r_locals.dithering == 1 {
        let out_color_gamma_rgb = dither_interleaved(out_color_gamma.rgb, 256.0, in.position);
        out_color_gamma = vec4<f32>(out_color_gamma_rgb, out_color_gamma.a);
    }
    let out_color_linear = linear_from_gamma_rgb(out_color_gamma.rgb);
    return vec4<f32>(out_color_linear, out_color_gamma.a);
}

@fragment
fn fs_main_gamma_framebuffer(in: VertexOutput) -> @location(0) vec4<f32> {
    // We expect "normal" textures that are NOT sRGB-aware.
    let tex_gamma = photo_proof(sample_texture(in));
    var out_color_gamma = display_transform(in.color * tex_gamma);
    // Dither the float color down to eight bits to reduce banding.
    // This step is optional for egui backends.
    if r_locals.dithering == 1 {
        let out_color_gamma_rgb = dither_interleaved(out_color_gamma.rgb, 256.0, in.position);
        out_color_gamma = vec4<f32>(out_color_gamma_rgb, out_color_gamma.a);
    }
    return out_color_gamma;
}
