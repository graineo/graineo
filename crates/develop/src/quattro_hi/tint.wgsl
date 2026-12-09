// Step 2b of the Quattro high-ISO chain on the graphics card (the arithmetic of tint.rs): the colour stage on the
// denoised grid. `blend`: bright cells towards neutral, blend of matrix and camera colour, as luma and colour
// differences; `clamp`: the colour differences limited to the second smallest and second largest of the 48
// neighbours, back to RGB, then the fine correction of the colour mode by hue. f32 where tint.rs rounds through f64
// (matrix, YUV): visually the same, not bit for bit (test `colour_stage_on_the_card_matches`).
//
// `s` (settings and tables, f32; sizes as u32 bits):
//   [0] w  [1] h  [2..5] gains  [5] sensor  [6] ISO factor  [7] neutral from  [8] neutral to  [9..18] matrix
//   [18] reach  [19] 1 = quick level  [20] 1 = fine correction  [21..42] hue shifts  [42..63] saturation factors
//   [63..72] inverse of the YCbCr matrix  [72 ..] brightness curve (901), exponent curve (4096), coring (1024)

@group(0) @binding(0) var<storage, read> s: array<f32>;
@group(0) @binding(1) var<storage, read> grid: array<f32>;
@group(0) @binding(2) var<storage, read_write> yuv: array<f32>;
@group(0) @binding(3) var<storage, read_write> balanced: array<f32>;
@group(0) @binding(4) var<storage, read_write> colour: array<f32>;

const BRIGHTNESS: u32 = 72u;
const BRIGHTNESS_STEPS: i32 = 900;
const EXPONENT: u32 = 973u;
const EXPONENT_STEPS: i32 = 4096;
const CORING: u32 = 5069u;
const CORING_STEPS: i32 = 1024;
const CORING_SCALE: f32 = 16.0;
const RADIUS: i32 = 3;

fn size() -> vec2<u32> {
    return vec2<u32>(bitcast<u32>(s[0]), bitcast<u32>(s[1]));
}

// rounds to the nearest whole number, halves upwards
fn nearest(v: f32) -> i32 {
    return i32(floor(v + 0.5));
}

// x^y with x ≥ 0 as the processor computes it (0^0 = 1, 0^y = 0)
fn power(x: f32, y: f32) -> f32 {
    if (y == 0.0) {
        return 1.0;
    }
    if (x <= 0.0) {
        return 0.0;
    }
    return pow(x, y);
}

fn core(n: i32) -> f32 {
    let m = clamp(n, -(CORING_STEPS - 1), CORING_STEPS - 1);
    let v = s[CORING + u32(abs(m))];
    return select(v, -v, m < 0);
}

fn hue_share(k: u32) -> f32 {
    switch k {
        case 1u: { return 0.7; }
        case 2u: { return 1.0; }
        case 3u: { return 0.5; }
        case 5u: { return 1.0; }
        default: { return 0.0; }
    }
}

// share of the camera colour and its cored form
fn camera_share(p: vec3<f32>) -> vec2<f32> {
    let k = 4095.0 / 14335.0;
    let at = nearest(((p.y * k + p.x * k) + p.z * k) * 0.33);
    let exponent = s[EXPONENT + u32(clamp(at, 0, EXPONENT_STEPS - 1))];
    let peak = max(p.x, max(p.y, p.z));
    let reach = s[18];
    let level = select(peak, peak * 4.0, s[19] != 0.0);
    let step = nearest(clamp(level - reach, 1.0, f32(BRIGHTNESS_STEPS)));
    let a = abs(p);
    let high = max(a.x, max(a.y, a.z));
    let low = min(a.x, min(a.y, a.z));
    let span = high - low;
    var hue = 0.0;
    var saturation = 0.0;
    if (span != 0.0) {
        var sector: f32;
        if (a.x == high) {
            let h = (a.y - a.z) / span;
            sector = select(h, h + 6.0, h < 0.0);
        } else if (a.y == high) {
            sector = (a.z - a.x) / span + 2.0;
        } else {
            sector = (a.x - a.y) / span + 4.0;
        }
        hue = sector * (1.0 / 6.0);
        saturation = span / high;
    }
    var total = 0.0;
    var weighted = 0.0;
    for (var k6 = 0u; k6 < 7u; k6++) {
        let w = 1.0 - min(6.0 * abs(f32(k6) / 6.0 - hue), 1.0);
        total += w;
        weighted += w * hue_share(k6);
    }
    if (total <= 0.0) {
        return vec2<f32>(0.0, 0.0);
    }
    let q = min(level, reach) / reach;
    let q2 = q * q;
    let raw = power(power(weighted / total, q2), saturation) * (s[BRIGHTNESS + u32(step)] * (1.0 - saturation * q2));
    let share = power(select(min(raw, 1.0), 0.0, raw < 0.0), exponent);
    return vec2<f32>(share, power(share, 1.0 / exponent));
}

fn matrix_row(k: u32, u: vec3<f32>) -> f32 {
    return (u.x * s[9u + 3u * k] + u.y * s[10u + 3u * k]) + u.z * s[11u + 3u * k];
}

@compute @workgroup_size(16, 16)
fn blend(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = size();
    if (id.x >= n.x || id.y >= n.y) {
        return;
    }
    let i = id.y * n.x + id.x;
    let g = vec3<f32>(grid[3u * i], grid[3u * i + 1u], grid[3u * i + 2u]);
    // bright cells towards their channel mean
    let sensor = s[5];
    let v = g * vec3<f32>(s[2], s[3], s[4]) * sensor;
    let mean = v.z * (1.0 / 3.0) + v.y * (1.0 / 3.0) + v.x * (1.0 / 3.0);
    let to_neutral = clamp((mean - s[7]) / (s[8] - s[7]), 0.0, 1.0);
    let p = (mean * to_neutral + v * (1.0 - to_neutral)) / sensor;
    balanced[3u * i] = p.x;
    balanced[3u * i + 1u] = p.y;
    balanced[3u * i + 2u] = p.z;
    // matrix colour cored towards grey, blended with the camera colour
    let shares = camera_share(p);
    let u = abs(p);
    let matrixed = vec3<f32>(matrix_row(0u, u), matrix_row(1u, u), matrix_row(2u, u));
    var rest: vec3<f32>;
    for (var k = 0u; k < 3u; k++) {
        rest[k] = matrixed[k] * CORING_SCALE - core(nearest(matrixed[k] * CORING_SCALE)) * CORING_SCALE;
    }
    let grey = nearest(((rest.y + rest.y) + rest.x) + rest.z) >> 2u;
    var out: vec3<f32>;
    for (var k = 0u; k < 3u; k++) {
        let cored = rest[k] / CORING_SCALE - core(nearest(rest[k]) - grey);
        let mixed = shares.y * cored + (1.0 - shares.y) * matrixed[k];
        out[k] = ((1.0 - shares.x) * mixed + shares.x * u[k]) * s[6];
    }
    yuv[3u * i] = (0.299 * out.x + 0.587 * out.y) + 0.114 * out.z;
    yuv[3u * i + 1u] = (-0.28886 * out.y - 0.14713 * out.x) + 0.436 * out.z;
    yuv[3u * i + 2u] = -0.10001 * out.z + (-0.51499 * out.y + 0.615 * out.x);
}

fn finite(v: f32) -> bool {
    return v == v && abs(v) <= 3.4028235e38;
}

// fine correction of the colour mode by hue (quattro_color.rs `Axes::apply`)
fn fine(p: vec3<f32>) -> vec3<f32> {
    let cb = (-43.0 / 256.0) * p.x + (-85.0 / 256.0) * p.y + (128.0 / 256.0) * p.z;
    let cr = (128.0 / 256.0) * p.x + (-107.0 / 256.0) * p.y + (-21.0 / 256.0) * p.z;
    if (cb == 0.0 && cr == 0.0) {
        return p;
    }
    var deg = degrees(atan2(cr, cb));
    deg = deg - 360.0 * floor(deg / 360.0);
    let i = min(u32(deg / 18.0), 19u);
    let t = (deg - 18.0 * f32(i)) / 18.0;
    let shift = s[21u + i] + t * (s[22u + i] - s[21u + i]);
    let sat = s[42u + i] + t * (s[43u + i] - s[42u + i]);
    let sn = sin(radians(shift));
    let cs = cos(radians(shift));
    let dcb = sat * (cs * cb - sn * cr) - cb;
    let dcr = sat * (sn * cb + cs * cr) - cr;
    var q = p;
    for (var k = 0u; k < 3u; k++) {
        q[k] += s[64u + 3u * k] * dcb + s[65u + 3u * k] * dcr;
    }
    return q;
}

@compute @workgroup_size(16, 16)
fn clamp_chroma(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = size();
    if (id.x >= n.x || id.y >= n.y) {
        return;
    }
    let i = id.y * n.x + id.x;
    // two largest and two smallest of the 48 neighbours (edge cells repeated), NaN ignored
    var hi0 = vec2<f32>(-3.4028235e38);
    var hi1 = hi0;
    var lo0 = vec2<f32>(3.4028235e38);
    var lo1 = lo0;
    for (var dy = -RADIUS; dy <= RADIUS; dy++) {
        let row = i32(id.y) + dy;
        let y = u32(clamp(row, 0, i32(n.y) - 1));
        for (var dx = -RADIUS; dx <= RADIUS; dx++) {
            if (dx == 0 && dy == 0) {
                continue;
            }
            let col = i32(id.x) + dx;
            let x = u32(clamp(col, 0, i32(n.x) - 1));
            let j = y * n.x + x;
            let v = vec2<f32>(yuv[3u * j + 1u], yuv[3u * j + 2u]);
            for (var c = 0u; c < 2u; c++) {
                let a = v[c];
                if (a != a) {
                    continue;
                }
                hi1[c] = max(hi1[c], min(hi0[c], a));
                hi0[c] = max(hi0[c], a);
                lo1[c] = min(lo1[c], max(lo0[c], a));
                lo0[c] = min(lo0[c], a);
            }
        }
    }
    let centre = vec3<f32>(yuv[3u * i], yuv[3u * i + 1u], yuv[3u * i + 2u]);
    var limited: vec2<f32>;
    for (var c = 0u; c < 2u; c++) {
        let v = centre[c + 1u];
        limited[c] = select(hi1[c], max(v, lo1[c]), v <= hi1[c]);
    }
    let y = centre.x;
    var rgb = vec3<f32>(limited.y * 1.13983 + y, (limited.y * -0.5806 + limited.x * -0.39465) + y, limited.x * 2.03211 + y);
    if (!(finite(rgb.x) && finite(rgb.y) && finite(rgb.z))) {
        rgb = vec3<f32>(balanced[3u * i], balanced[3u * i + 1u], balanced[3u * i + 2u]);
    }
    if (s[20] != 0.0) {
        rgb = fine(rgb);
    }
    colour[3u * i] = rgb.x;
    colour[3u * i + 1u] = rgb.y;
    colour[3u * i + 2u] = rgb.z;
}
