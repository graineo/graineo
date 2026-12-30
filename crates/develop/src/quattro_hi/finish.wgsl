// The end of step 3 and step 4 of the Quattro high-ISO chain on the graphics card, on the image the joint filter
// left there (`upscale.wgsl`): the detail signal and the brightness ratio applied (upscale.rs `detail_and_ratio`),
// the local contrast over box means (polish.rs `contrast_pass`, one pass per dispatch) and the sharpening
// (polish.rs `sharpen`). The same arithmetic as the processor, in f32.
//
// `numbers` starts with 16 settings, then the sharpening amounts by brightness (16384):
//   [0] width  [1] height  [2..6] detail: dead band, limit, luma factor, relative limit  [6] ratio exponent
//   [7] contrast radius  [8] contrast strength  [9] contrast dead band
//   [10..15] sharpening: absolute limit, relative limit, lookup factor, luma factor, gain

@group(0) @binding(0) var<storage, read> numbers: array<f32>;
// colour and ratio from the joint filter; after `detail_ratio` colour and detail signal
@group(0) @binding(1) var<storage, read_write> image: array<vec4<f32>>;
// luma of the detail signal, whole-number luma of a contrast pass
@group(0) @binding(2) var<storage, read_write> luma: array<f32>;
// row means of a contrast pass
@group(0) @binding(3) var<storage, read_write> means: array<f32>;

const SETTINGS: u32 = 16u;
const ENTRIES: u32 = 16384u;

fn size() -> vec2<u32> {
    return vec2<u32>(u32(numbers[0]), u32(numbers[1]));
}

@compute @workgroup_size(16, 16)
fn detail_luma(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    if (id.x >= s.x || id.y >= s.y) {
        return;
    }
    let i = id.y * s.x + id.x;
    let p = image[i];
    luma[i] = 0.299 * (p.x * p.w) + 0.587 * (p.y * p.w) + 0.114 * (p.z * p.w);
}

@compute @workgroup_size(16, 16)
fn detail_ratio(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    if (id.x >= s.x || id.y >= s.y) {
        return;
    }
    let i = id.y * s.x + id.x;
    var detail = 0.0;
    if (id.x > 0u && id.y > 0u && id.x + 1u < s.x && id.y + 1u < s.y) {
        var around = -luma[i];
        for (var dy = 0u; dy < 3u; dy++) {
            let j = i + dy * s.x - s.x;
            around += luma[j - 1u] + luma[j] + luma[j + 1u];
        }
        let factor = numbers[4];
        let centre = luma[i] * factor;
        let difference = centre - factor * around * 0.125;
        let cored = sign(difference) * max(abs(difference) - numbers[2], 0.0);
        let bound = numbers[5] * centre;
        let v = clamp(clamp(clamp(cored, -numbers[3], numbers[3]), -bound, bound), -32760.0, 32760.0);
        detail = f32(i32(v * 4.0 + 0.5));
    }
    let p = image[i];
    var f = p.w;
    if (numbers[6] != 1.0) {
        f = pow(p.w, numbers[6]);
    }
    image[i] = vec4<f32>(trunc(clamp(p.xyz * f, vec3<f32>(0.0), vec3<f32>(65535.0))), detail);
}

fn contrast_luma_of(p: vec4<f32>) -> f32 {
    return 0.114 * p.z + 0.587 * p.y + 0.299 * p.x;
}

fn inside(id: vec2<u32>, s: vec2<u32>, r: u32) -> bool {
    return id.x >= r && id.y >= r && id.x + r < s.x && id.y + r < s.y;
}

@compute @workgroup_size(16, 16)
fn contrast_luma(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    if (id.x >= s.x || id.y >= s.y) {
        return;
    }
    let i = id.y * s.x + id.x;
    luma[i] = trunc(contrast_luma_of(image[i]));
}

// Row means (rounded) inside the border of `r`; whole numbers, so the order of the sum does not matter.
@compute @workgroup_size(16, 16)
fn contrast_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    if (id.x >= s.x || id.y >= s.y) {
        return;
    }
    let r = u32(numbers[7]);
    let i = id.y * s.x + id.x;
    if (!inside(id.xy, s, r)) {
        means[i] = luma[i];
        return;
    }
    var sum = 0.0;
    for (var kx = 0u; kx < 2u * r + 1u; kx++) {
        let x = id.x - r + kx;
        sum += luma[id.y * s.x + x];
    }
    means[i] = trunc(sum / f32(2u * r + 1u) + 0.5);
}

@compute @workgroup_size(16, 16)
fn contrast_apply(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    let r = u32(numbers[7]);
    if (id.x >= s.x || id.y >= s.y || !inside(id.xy, s, r)) {
        return;
    }
    var sum = 0.0;
    for (var ky = 0u; ky < 2u * r + 1u; ky++) {
        let y = id.y - r + ky;
        sum += means[y * s.x + id.x];
    }
    let mean = sum / f32(2u * r + 1u);
    let i = id.y * s.x + id.x;
    let p = image[i];
    let y = contrast_luma_of(p);
    let d = y - mean;
    var pushed = 0.0;
    if (d != 0.0) {
        pushed = sign(d) * max(abs(d) - numbers[9], 0.0);
    }
    let aim = clamp(pushed * numbers[8] + y, y - 20.0, y + 20.0);
    let f = clamp((aim + 5.0) / max(y + 5.0, 1e-4), 0.9, 1.1);
    image[i] = vec4<f32>(trunc(max(min(p.xyz * f, vec3<f32>(65534.0)), vec3<f32>(0.0))), p.w);
}

fn sharpened(v: f32, f: f32) -> f32 {
    var out = v * f;
    if (out > 65534.0) {
        out = min(v, 65534.0);
    }
    return trunc(min(max(out, 0.0) + 0.5, 65535.0));
}

@compute @workgroup_size(16, 16)
fn sharpen(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = size();
    if (id.x >= s.x || id.y >= s.y) {
        return;
    }
    let i = id.y * s.x + id.x;
    let p = image[i];
    let y = (0.299 * p.x + 0.587 * p.y + 0.114 * p.z) * numbers[13];
    if (y <= 48.0) {
        return;
    }
    let lookup = numbers[12];
    let brightness = ((p.y * lookup + p.x * lookup) + p.z * lookup) * 0.33;
    // rounded half to even (WGSL `round`), limited to the table
    let at = u32(clamp(round(brightness), 0.0, f32(ENTRIES - 1u)));
    let amount = numbers[SETTINGS + at] * numbers[14];
    let d = p.w * 0.25;
    var change = min(min(abs(d) * amount, numbers[10]), numbers[11] * y);
    if (d < 0.0) {
        change = -change;
    }
    let f = change / max(y, 1.0) + 1.0;
    image[i] = vec4<f32>(sharpened(p.x, f), sharpened(p.y, f), sharpened(p.z, f), p.w);
}
