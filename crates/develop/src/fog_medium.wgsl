// The fog of `develop::fog` on the card (`fog::shade` is the reference on the processor; same formulas, same order).
// A library without entry points: it is put in front of the output kernels (`develop::fog::GPU_WGSL`), which supply
//   fn fgv(i: u32) -> f32     one word of the fog pack
// The pack (`develop::fog::pack`), `o` = offset of its first word:
//   header: 0 dw, 1 dh (distance raster; 0 without depth), 2 lw, 3 lh (grid of the lamps), 4 k, 5 start, 6 ramp,
//   7 bank amplitude, 8 bank frequency, 9 ground fog, 10/11 seed (low, high 16 bits), 12 depth on, 13 glow gain,
//   14/15 size of the whole photo, 16/17 position of the first pixel in it, 18..20 fog light, 21..23 luminance weights;
//   from word 32: distance (dw·dh), guide = log2 luminance (dw·dh), sky share (dw·dh), glow (lw·lh·3)

const FG_HEADER: u32 = 32u;
const FG_CELLS: i32 = 12;
const FG_VEIL: f32 = 0.5;
const FG_SIGMA_RANGE_EV: f32 = 0.5;
const FG_SKY_DAMPING: f32 = 0.85;

fn fg_sm(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn fg_hash3(ix: i32, iy: i32, iz: i32, seed: u32) -> f32 {
    var h = (bitcast<u32>(ix) * 0x27d4eb2du) ^ (bitcast<u32>(iy) * 0x165667b1u) ^ (bitcast<u32>(iz) * 0x9e3779b1u) ^ seed;
    h = h ^ (h >> 15u);
    h = h * 0x85ebca6bu;
    h = h ^ (h >> 13u);
    h = h * 0xc2b2ae35u;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777216.0;
}

fn fg_fade(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn fg_noise3(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let x0 = floor(x);
    let y0 = floor(y);
    let z0 = floor(z);
    let fx = fg_fade(x - x0);
    let fy = fg_fade(y - y0);
    let fz = fg_fade(z - z0);
    let ix = i32(x0);
    let iy = i32(y0);
    let iz = i32(z0);
    let x00 = mix(fg_hash3(ix, iy, iz, seed), fg_hash3(ix + 1, iy, iz, seed), fx);
    let x10 = mix(fg_hash3(ix, iy + 1, iz, seed), fg_hash3(ix + 1, iy + 1, iz, seed), fx);
    let x01 = mix(fg_hash3(ix, iy, iz + 1, seed), fg_hash3(ix + 1, iy, iz + 1, seed), fx);
    let x11 = mix(fg_hash3(ix, iy + 1, iz + 1, seed), fg_hash3(ix + 1, iy + 1, iz + 1, seed), fx);
    return mix(mix(x00, x10, fy), mix(x01, x11, fy), fz);
}

fn fg_fbm3(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    return (fg_noise3(x, y, z, seed) + 0.5 * fg_noise3(x * 2.0, y * 2.0, z * 2.0, seed + 0x9e3779b9u)) / 1.5;
}

fn fg_onset(d: f32, start: f32, ramp: f32) -> f32 {
    if (d <= start) { return 0.0; }
    if (d < start + ramp) {
        let u = (d - start) / ramp;
        return ramp * (u * u * u - 0.5 * u * u * u * u);
    }
    return 0.5 * ramp + (d - start - ramp);
}

// relative distance at (u, v) of a pixel of brightness lum_in: joint bilateral upsampling of the small raster
fn fg_distance(o: u32, lum_in: f32, u: f32, v: f32) -> f32 {
    let dw = i32(fgv(o));
    let dh = i32(fgv(o + 1u));
    let n = u32(dw * dh);
    let od = o + FG_HEADER;
    let og = od + n;
    let fx = u * f32(dw) - 0.5;
    let fy = v * f32(dh) - 0.5;
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let lg = log2(max(lum_in, 1e-9));
    var cost: array<f32, 16>;
    var val: array<f32, 16>;
    var k = 0u;
    for (var oy = -1; oy <= 2; oy++) {
        for (var ox = -1; ox <= 2; ox++) {
            let qx = u32(clamp(x0 + ox, 0, dw - 1));
            let qy = u32(clamp(y0 + oy, 0, dh - 1));
            let dxs = f32(x0 + ox) - fx;
            let dys = f32(y0 + oy) - fy;
            let ds = dxs * dxs + dys * dys;
            let dr = lg - fgv(og + qy * u32(dw) + qx);
            cost[k] = ds / 2.0 + dr * dr / (2.0 * FG_SIGMA_RANGE_EV * FG_SIGMA_RANGE_EV);
            val[k] = fgv(od + qy * u32(dw) + qx);
            k++;
        }
    }
    var best = cost[0];
    for (var i = 1u; i < 16u; i++) { best = min(best, cost[i]); }
    var num = 0.0;
    var den = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let w = exp(-(cost[i] - best));
        num += w * val[i];
        den += w;
    }
    return clamp(num / den, 0.0, 1.0);
}

fn fg_sky(o: u32, u: f32, v: f32) -> f32 {
    let dw = i32(fgv(o));
    let dh = i32(fgv(o + 1u));
    if (dw == 0) { return 0.0; }
    let n = u32(dw * dh);
    let x = u32(min(i32(u * f32(dw)), dw - 1));
    let y = u32(min(i32(v * f32(dh)), dh - 1));
    return fgv(o + FG_HEADER + 2u * n + y * u32(dw) + x);
}

fn fg_glow(o: u32, u: f32, v: f32) -> vec3<f32> {
    let dn = u32(fgv(o) * fgv(o + 1u));
    let lw = i32(fgv(o + 2u));
    let lh = i32(fgv(o + 3u));
    let ol = o + FG_HEADER + 3u * dn;
    let fx = u * f32(lw) - 0.5;
    let fy = v * f32(lh) - 0.5;
    let x0f = floor(fx);
    let y0f = floor(fy);
    let tx = fx - x0f;
    let ty = fy - y0f;
    let x0 = i32(x0f);
    let y0 = i32(y0f);
    var c: array<vec3<f32>, 4>;
    for (var k = 0u; k < 4u; k++) {
        let qx = u32(clamp(x0 + i32(k & 1u), 0, lw - 1));
        let qy = u32(clamp(y0 + i32(k >> 1u), 0, lh - 1));
        let i = ol + 3u * (qy * u32(lw) + qx);
        c[k] = vec3<f32>(fgv(i), fgv(i + 1u), fgv(i + 2u));
    }
    return mix(mix(c[0], c[1], tx), mix(c[2], c[3], tx), ty);
}

fn fg_optical(o: u32, dist: f32, ul: f32, vl: f32, bank_gain: f32) -> f32 {
    let start = fgv(o + 5u);
    let ramp = fgv(o + 6u);
    let amp = fgv(o + 7u);
    let freq = fgv(o + 8u);
    let ground = fgv(o + 9u);
    if (amp == 0.0 && ground == 0.0) { return fg_onset(dist, start, ramp); }
    let seed = u32(fgv(o + 10u)) | (u32(fgv(o + 11u)) << 16u);
    var total = 0.0;
    for (var j = 0; j < FG_CELLS; j++) {
        let a = dist * f32(j) / 12.0;
        let b = dist * f32(j + 1) / 12.0;
        let seg = fg_onset(b, start, ramp) - fg_onset(a, start, ramp);
        if (seg <= 0.0) { continue; }
        let mid = 0.5 * (a + b);
        let px = ul * 1.25 * mid;
        let py = vl * 1.25 * mid;
        let pz = mid;
        var rho = 1.0;
        if (amp > 0.0) {
            let n = fg_fbm3(px * freq, py * freq, pz * freq, seed);
            rho = exp2((n - 0.5) * amp * bank_gain);
        }
        if (ground > 0.0) {
            rho = rho * (1.0 + ground * 3.0 * fg_sm(0.0, 0.4, py));
        }
        total += seg * rho;
    }
    return total;
}

// One pixel: `rgb` of luminance `lum_in` at (x, y) of the stream (the pack says where the stream lies in the photo).
fn fog_shade(o: u32, rgb: vec3<f32>, lum_in: f32, x: f32, y: f32) -> vec3<f32> {
    let k = fgv(o + 4u);
    if (k == 0.0) { return rgb; }
    let fullx = fgv(o + 14u);
    let fully = fgv(o + 15u);
    let fx = x + fgv(o + 16u) + 0.5;
    let fy = y + fgv(o + 17u) + 0.5;
    let u = fx / fullx;
    let v = fy / fully;
    let long = 0.5 * max(fullx, fully);
    let ul = (fx - 0.5 * fullx) / long;
    let vl = (fy - 0.5 * fully) / long;
    let sky = fg_sky(o, u, v);
    var dist = FG_VEIL;
    if (fgv(o + 12u) > 0.5) { dist = fg_distance(o, lum_in, u, v); }
    let ray = sqrt((ul * 1.25) * (ul * 1.25) + (vl * 1.25) * (vl * 1.25) + 1.0);
    let bank_gain = 1.0 - FG_SKY_DAMPING * sky;
    let t = exp(-k * fg_optical(o, dist, ul, vl, bank_gain) * ray);
    let fog = 1.0 - t;
    let light0 = vec3<f32>(fgv(o + 18u), fgv(o + 19u), fgv(o + 20u));
    var glow = vec3<f32>(0.0);
    let gg = fgv(o + 13u);
    if (gg > 0.0) { glow = fg_glow(o, u, v); }
    var light = light0;
    if (sky > 0.0) {
        let y_light = max(light0.x * fgv(o + 21u) + light0.y * fgv(o + 22u) + light0.z * fgv(o + 23u), 1e-9);
        let at_sky = light0 / y_light * lum_in;
        light = light0 + sky * (max(at_sky, light0) - light0);
    }
    return rgb * t + (light + glow * gg) * fog;
}
