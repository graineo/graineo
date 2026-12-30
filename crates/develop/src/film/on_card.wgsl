// The steps after the film chain for an image that stays on the card (film/on_card.rs). References on the processor:
// color_tune.rs, scan.rs `apply_scan_levels`, profile.rs `blend`.
struct Params {
    pixels: u32,
    has_base: u32,
    // share of the film in the blend with `base`
    amount: f32,
    // scan levels on
    levels: u32,
    // colour care: green_deg, blue_gain, blue_deg, cyan_deg
    tune: vec4<f32>,
    // cyan_gain, warm, scan black, scan white
    tune2: vec4<f32>,
}
@group(0) @binding(0) var<uniform> q: Params;
@group(0) @binding(1) var<storage, read> img: array<f32>;
@group(0) @binding(2) var<storage, read> base: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

fn dec1(v: f32) -> f32 { if (v <= 0.04045) { return v / 12.92; } return pow((v + 0.055) / 1.055, 2.4); }
fn enc1(v: f32) -> f32 { if (v <= 0.0031308) { return v * 12.92; } return 1.055 * pow(v, 1.0 / 2.4) - 0.055; }
fn dec(c: vec3<f32>) -> vec3<f32> { return vec3<f32>(dec1(c.x), dec1(c.y), dec1(c.z)); }
fn enc(c: vec3<f32>) -> vec3<f32> { return vec3<f32>(enc1(c.x), enc1(c.y), enc1(c.z)); }
fn enc01(c: vec3<f32>) -> vec3<f32> { return enc(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0))); }

const WHITE = vec3<f32>(0.95047, 1.0, 1.08883);
fn f_lab(t: f32) -> f32 { if (t > 216.0 / 24389.0) { return pow(t, 1.0 / 3.0); } return (24389.0 / 27.0 * t + 16.0) / 116.0; }
fn f_inv(f: f32) -> f32 { let c = f * f * f; if (c > 216.0 / 24389.0) { return c; } return (116.0 * f - 16.0) * 27.0 / 24389.0; }
fn lab(c: vec3<f32>) -> vec3<f32> {
    let fx = f_lab(dot(vec3<f32>(0.4124564, 0.3575761, 0.1804375), c) / WHITE.x);
    let fy = f_lab(dot(vec3<f32>(0.2126729, 0.7151522, 0.0721750), c));
    let fz = f_lab(dot(vec3<f32>(0.0193339, 0.1191920, 0.9503041), c) / WHITE.z);
    return vec3<f32>(116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz));
}
fn from_lab(l: vec3<f32>) -> vec3<f32> {
    let fy = (l.x + 16.0) / 116.0;
    let v = vec3<f32>(f_inv(fy + l.y / 500.0), f_inv(fy), f_inv(fy - l.z / 200.0)) * WHITE;
    return vec3<f32>(
        dot(vec3<f32>(3.2404542, -1.5371385, -0.4985314), v),
        dot(vec3<f32>(-0.9692660, 1.8760108, 0.0415560), v),
        dot(vec3<f32>(0.0556434, -0.2040259, 1.0572252), v));
}
fn ramp(a: f32, b: f32, x: f32) -> f32 { let t = clamp((x - a) / (b - a), 0.0, 1.0); return t * t * (3.0 - 2.0 * t); }
fn in_gamut(c: vec3<f32>) -> bool { return all(c >= vec3<f32>(-0.002)) && all(c <= vec3<f32>(1.002)); }

// color_tune.rs `pixel_with`
fn tune(c: vec3<f32>) -> vec3<f32> {
    let green = abs(q.tune.x) >= 0.05 && c.g > c.b + 0.02 && c.r <= c.g * 1.3;
    let blue = (abs(q.tune.y) >= 0.002 || abs(q.tune.z) >= 0.05) && c.b > c.r + 0.02 && c.b >= c.g * 0.95;
    let cyan = (abs(q.tune.w) >= 0.05 || abs(q.tune2.x) >= 0.002) && c.g > c.r + 0.01 && c.b > c.r + 0.01;
    let warm = abs(q.tune2.y) >= 0.01;
    if (!green && !blue && !cyan && !warm) { return c; }
    let l = lab(dec(c));
    let chroma = length(l.yz);
    var h = 0.0;
    if (chroma > 0.0) { h = degrees(atan2(l.z, l.y)); }
    if (h < 0.0) { h += 360.0; }
    let lw = ramp(8.0, 25.0, l.x) * (1.0 - ramp(92.0, 100.0, l.x));
    var dh = 0.0;
    var boost = 0.0;
    if (green) {
        let a = (h - 125.0) / 24.0;
        dh += q.tune.x * exp(-a * a) * ramp(5.0, 22.0, chroma) * lw;
    }
    if (blue) {
        let a = (h - 275.0) / 32.0;
        let w = exp(-a * a) * ramp(6.0, 28.0, chroma) * lw;
        dh += q.tune.z * w;
        boost = q.tune.y * w;
    }
    if (cyan) {
        let a = (h - 200.0) / 28.0;
        let w = exp(-a * a) * ramp(2.0, 10.0, chroma) * (1.0 - ramp(12.0, 22.0, chroma)) * lw;
        dh += q.tune.w * w;
        boost += q.tune2.x * w;
    }
    if (abs(dh) < 0.01 && abs(boost) < 0.001 && !warm) { return c; }
    let h2 = radians(h + dh);
    var ab = chroma * (1.0 + boost) * vec2<f32>(cos(h2), sin(h2));
    if (warm) { ab += vec2<f32>(0.25, 1.0) * q.tune2.y * lw; }
    // colours rotated or boosted out of the gamut: reduce chroma step by step
    var r = from_lab(vec3<f32>(l.x, ab));
    for (var i = 0u; i < 8u; i++) {
        if (in_gamut(r)) { break; }
        ab *= 0.93;
        r = from_lab(vec3<f32>(l.x, ab));
    }
    return enc01(r);
}

fn u16_of(i: u32) -> f32 { return f32((base[i / 2u] >> (16u * (i % 2u))) & 0xffffu) / 65535.0; }

fn pixel(i: u32) -> vec3<f32> {
    var c = clamp(vec3<f32>(img[3u * i], img[3u * i + 1u], img[3u * i + 2u]), vec3<f32>(0.0), vec3<f32>(1.0));
    // rounded to 16 bit as on the processor: the gamut steps of the colour care then fall the same way
    c = tune(floor(c * 65535.0 + 0.5) / 65535.0);
    if (q.levels == 1u) { c = enc01((dec(c) - vec3<f32>(q.tune2.z)) / (q.tune2.w - q.tune2.z)); }
    if (q.has_base == 1u) {
        let b = vec3<f32>(u16_of(3u * i), u16_of(3u * i + 1u), u16_of(3u * i + 2u));
        c = b + q.amount * (c - b);
    }
    return c;
}

// two pixels = three words of the packed 16-bit image
@compute @workgroup_size(256)
fn finish(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let j = g.y * n.x * 256u + g.x;
    let i = 2u * j;
    if (i >= q.pixels) { return; }
    let a = vec3<u32>(clamp(pixel(i), vec3<f32>(0.0), vec3<f32>(1.0)) * 65535.0 + 0.5);
    var b = vec3<u32>(0u);
    if (i + 1u < q.pixels) { b = vec3<u32>(clamp(pixel(i + 1u), vec3<f32>(0.0), vec3<f32>(1.0)) * 65535.0 + 0.5); }
    out[3u * j] = a.x | (a.y << 16u);
    if (i + 1u < q.pixels) {
        out[3u * j + 1u] = a.z | (b.x << 16u);
        out[3u * j + 2u] = b.y | (b.z << 16u);
    } else {
        out[3u * j + 1u] = a.z;
    }
}
