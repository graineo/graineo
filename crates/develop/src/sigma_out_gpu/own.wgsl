// The kernel for the own pipeline (the fast preview): `render_impl` in lib.rs. The source holds the sensor layers relative to
// saturation. p[119] steps (OWN_*), p[120 … 122] gains of the layers, p[123 … 125] layers to the common white point,
// p[126 … 176] fine correction of the colour mode (`quattro_axes.wgsl`),
// p[177]/p[178] offset (in `b`) and mask of the colour noise tables.
const OWN_GLIDE: u32 = 1u;
const OWN_FADE: u32 = 2u;
const OWN_AXES: u32 = 4u;
const OWN_AXES_ENCODED: u32 = 8u;
const OWN_QUIET: u32 = 16u;

fn layers(o: u32) -> vec3<f32> { return vec3<f32>(p[o], p[o + 1u], p[o + 2u]); }

// `glide_clipped`: a clipped layer glides to the bottom one (CLIP_GLIDE_START 0.85)
fn glide_clipped(raw: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    return v + sm(0.85, 1.0, max(raw.x, max(raw.y, raw.z))) * (vec3<f32>(v.x) - v);
}

// `fade_to_neutral` (FADE_START 0.85, FADE_END 0.98)
fn fade_to_neutral(level: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    return v + sm(0.85, 0.98, max(level.x, max(level.y, level.z))) * (vec3<f32>(max(v.x, max(v.y, v.z))) - v);
}

// the numbers of the fine correction (`quattro_axes.wgsl`)
fn axis(i: u32) -> f32 { return p[126u + i]; }

// `sigma_out::ColorDq::apply` (whole numbers up to the 16-bit counts are exact in f32)
fn quiet(q: vec3<f32>) -> vec3<f32> {
    let o = pu(177u);
    let mask = pu(178u);
    let i = vec3<i32>(round(q));
    let r = i - vec3<i32>(vec3<f32>(b[o + (u32(i.x) & mask)], b[o + mask + 1u + (u32(i.y) & mask)], b[o + 2u * (mask + 1u) + (u32(i.z) & mask)]));
    let mean = (r.x + 2 * r.y + r.z) >> 2u;
    let k = r - vec3<i32>(mean);
    return q - vec3<f32>(b[o + (u32(k.x) & mask)], b[o + mask + 1u + (u32(k.y) & mask)], b[o + 2u * (mask + 1u) + (u32(k.z) & mask)]);
}

// the steps between the Fill Light factor and the highlights brought back
fn colour_steps(hd: Head) -> vec3<f32> {
    let flags = pu(5u);
    let steps = pu(119u);
    var v = hd.rgb * layers(120u);
    if ((steps & OWN_GLIDE) != 0u) { v = glide_clipped(source(hd.s), v); }
    if ((steps & OWN_FADE) != 0u) { v = fade_to_neutral(source(hd.s) * layers(123u), v); }
    var rgb = mat(14u, v);
    if ((steps & OWN_AXES) != 0u) { rgb = hue_axes(rgb); }
    if ((steps & OWN_QUIET) != 0u) { rgb = quiet(rgb); }
    rgb = looks(rgb);
    if ((flags & F_NEUTRALIZE) != 0u) { rgb = neutralised(rgb, hd.q, v); }
    return rgb;
}

fn pixel(i: u32) -> vec3<u32> {
    let flags = pu(5u);
    let s = source_index(i);
    let hd = adjusted(source(s), s);
    if ((flags & F_MONO) != 0u) { return mono(hd.rgb * layers(120u), hd); }
    let rgb = colour_steps(hd);
    if ((flags & F_VIEW) != 0u) { return shown(rgb, hd); }
    let o = encoded(fitted(rgb, hd));
    if ((pu(119u) & OWN_AXES_ENCODED) == 0u) { return o; }
    return vec3<u32>(clamp(floor(hue_axes(vec3<f32>(o)) + 0.5), vec3<f32>(0.0), vec3<f32>(65535.0)));
}

fn pixel_wide(i: u32) -> vec3<f32> {
    let s = source_index(i);
    let hd = adjusted(source(s), s);
    let rgb = colour_steps(hd);
    if ((pu(5u) & F_VIEW) != 0u) { return shown_wide(rgb, hd); }
    let o = encoded_wide(fitted(rgb, hd));
    if ((pu(119u) & OWN_AXES_ENCODED) == 0u) { return o; }
    // on the clipped 16-bit values, as on the processor
    let q = floor(clamp(o, vec3<f32>(0.0), vec3<f32>(1.0)) * 65535.0 + 0.5);
    return o + (clamp(floor(hue_axes(q) + 0.5), vec3<f32>(0.0), vec3<f32>(65535.0)) - q) / 65535.0;
}
