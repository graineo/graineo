// The joint wavelet denoising (foveon_wavelet.rs) on the graphics card, every step: clipping, stripes, noise measurement
// (histogram quantiles), colour ratios, single pixels, levels, back to RGB, mean restoration. Images are interleaved
// f32 triples, w × h. One bind layout for all entry points (foveon_wavelet_gpu.rs).

struct Cfg {
    w: u32,
    h: u32,
    step: u32,
    count: u32,        // threads of this dispatch
    white: f32,
    k_edge: f32,
    chroma_edges: f32,
    lambda_c: f32,
    lambda_y: f32,
    protect: f32,
    row_threads: u32,
    mode: u32,         // entry-specific switch
    dest: u32,         // table offset (quantile) / pass (stripes)
    level: u32,        // model level (quantile)
    margin: f32,       // model margin (quantile), limit (stripes), k (speckle), radius (box)
    aux: f32,          // second scalar
    cap: u32,          // second table offset: capped table (fill, level), noise table (stripes)
    oy: u32,           // band: global row of the band's first row (bands of whole rows, see the .rs)
    i0: u32,           // band: first interior row (local)
    i1: u32,           // band: end of the interior rows (local)
    s0: u32,           // sample: global index of the first sample
    total: u32,        // pixels of the whole image
    pad0: u32,
    pad1: u32,
}

@group(0) @binding(0) var<storage, read> cfg: Cfg;
// tables (vec4 per bin): [48,72) first level, [96,117) model (a, b), from 117 one slot per measurement (measured,
// capped: 2 × 24); every measurement keeps its own tables, so a band can run the steps again with them
@group(0) @binding(1) var<storage, read_write> tab: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> a: array<f32>;
@group(0) @binding(3) var<storage, read_write> b: array<f32>;
@group(0) @binding(4) var<storage, read_write> c: array<f32>;
// histogram: [0, HIST) buckets per bin and channel, [HIST, HIST + 24) samples per bin, [HIST + 24] clipped values
@group(0) @binding(5) var<storage, read_write> hist: array<atomic<u32>>;
// scalars and stripe offsets: m[0] floor, m[1] clipped share switch, m[64..] offsets
@group(0) @binding(6) var<storage, read_write> m: array<f32>;

const BINS: u32 = 24u;
const BIN_LO: f32 = -12.0;
const SAMPLE: u32 = 7u;
const HB: u32 = 384u;          // histogram buckets per bin and channel: 8 per octave from 2^-30
const H_LO: f32 = -30.0;
const H_PER: f32 = 8.0;
const HIST: u32 = 27648u;      // BINS * 3 * HB
const T_FIRST: u32 = 48u;
const T_MODEL: u32 = 96u;
const STAR: f32 = 12.0;
const WINDOW: u32 = 256u;
const OFF: u32 = 64u;

fn idx(gid: vec3<u32>) -> u32 {
    return gid.y * cfg.row_threads + gid.x;
}

fn bin_pos(y: f32) -> f32 {
    let l = log2(max(y, 1e-6 * cfg.white) / cfg.white);
    return clamp((l - BIN_LO) / -BIN_LO * f32(BINS), 0.0, f32(BINS) - 1e-3);
}

fn table_at(y: f32, base: u32) -> vec3<f32> {
    let t = bin_pos(y) - 0.5;
    if (t <= 0.0) {
        return tab[base].xyz;
    }
    let bb = u32(t);
    if (bb + 1u >= BINS) {
        return tab[base + BINS - 1u].xyz;
    }
    return mix(tab[base + bb].xyz, tab[base + bb + 1u].xyz, t - f32(bb));
}

fn mirror(i: i32, n: u32) -> u32 {
    let nn = i32(n);
    if (nn == 1) {
        return 0u;
    }
    let p = 2 * (nn - 1);
    var mm = i % p;
    if (mm < 0) {
        mm = mm + p;
    }
    if (mm < nn) {
        return u32(mm);
    }
    return u32(p - mm);
}

fn get_a(i: u32) -> vec3<f32> { return vec3<f32>(a[3u * i], a[3u * i + 1u], a[3u * i + 2u]); }
fn get_b(i: u32) -> vec3<f32> { return vec3<f32>(b[3u * i], b[3u * i + 1u], b[3u * i + 2u]); }
fn get_c(i: u32) -> vec3<f32> { return vec3<f32>(c[3u * i], c[3u * i + 1u], c[3u * i + 2u]); }
fn put_a(i: u32, v: vec3<f32>) { a[3u * i] = v.x; a[3u * i + 1u] = v.y; a[3u * i + 2u] = v.z; }
fn put_b(i: u32, v: vec3<f32>) { b[3u * i] = v.x; b[3u * i + 1u] = v.y; b[3u * i + 2u] = v.z; }
fn put_c(i: u32, v: vec3<f32>) { c[3u * i] = v.x; c[3u * i + 1u] = v.y; c[3u * i + 2u] = v.z; }

fn hcoef(j: u32) -> f32 {
    switch j {
        case 0u, 4u: { return 1.0 / 16.0; }
        case 1u, 3u: { return 4.0 / 16.0; }
        default: { return 6.0 / 16.0; }
    }
}

// ---------------------------------------------------------------- noise measurement

// clears the histogram and the counters (count = HIST + 25)
@compute @workgroup_size(256)
fn clear_hist(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i < cfg.count) {
        atomicStore(&hist[i], 0u);
    }
}

// one sample of `a` at dilation `step` (shifted per row like the processor): bin of the smoothed Y, |detail| per
// channel into the histogram
@compute @workgroup_size(256)
fn sample(@builtin(global_invocation_id) gid: vec3<u32>) {
    let k = idx(gid);
    if (k >= cfg.count) {
        return;
    }
    // the processor's sample positions in the whole image; a band takes those of its interior rows
    let j = (cfg.s0 + k) * SAMPLE;
    let gy = j / cfg.w;
    let x = (j % cfg.w + gy) % cfg.w;
    let y = gy - cfg.oy;
    var s = vec3<f32>(0.0);
    for (var jj = 0u; jj < 5u; jj = jj + 1u) {
        let yy = mirror(i32(y) + (i32(jj) - 2) * i32(cfg.step), cfg.h);
        for (var ii = 0u; ii < 5u; ii = ii + 1u) {
            let xx = mirror(i32(x) + (i32(ii) - 2) * i32(cfg.step), cfg.w);
            s = s + hcoef(jj) * hcoef(ii) * get_a(yy * cfg.w + xx);
        }
    }
    let d = abs(get_a(y * cfg.w + x) - s);
    let bin = u32(bin_pos(s.x));
    atomicAdd(&hist[HIST + bin], 1u);
    for (var ch = 0u; ch < 3u; ch = ch + 1u) {
        let v = max(d[ch], 1e-30);
        let bucket = u32(clamp((log2(v) - H_LO) * H_PER, 0.0, f32(HB - 1u)));
        atomicAdd(&hist[(bin * 3u + ch) * HB + bucket], 1u);
    }
}

// 25 % quantile per bin and channel from the histogram (thread = bin); sigma = q / 0.318639. Bins with fewer than 400
// samples get the nearest known bin (second pass `fill`). mode 1: also the capped table with the model of `level`.
@compute @workgroup_size(32)
fn quantile(@builtin(global_invocation_id) gid: vec3<u32>) {
    let bin = gid.x;
    if (bin >= BINS) {
        return;
    }
    let n = atomicLoad(&hist[HIST + bin]);
    var out = vec4<f32>(0.0, 0.0, 0.0, f32(n));
    if (n >= 400u) {
        let k = u32(f32(n) * 0.25);
        for (var ch = 0u; ch < 3u; ch = ch + 1u) {
            var cum = 0u;
            var q = 0.0;
            for (var bk = 0u; bk < HB; bk = bk + 1u) {
                let h = atomicLoad(&hist[(bin * 3u + ch) * HB + bk]);
                if (cum + h > k) {
                    // linear in the log inside the bucket
                    let f = (f32(k - cum) + 0.5) / f32(h);
                    q = exp2(H_LO + (f32(bk) + f) / H_PER);
                    break;
                }
                cum = cum + h;
            }
            out[ch] = q / 0.318639;
        }
    }
    tab[cfg.dest + bin] = out;
}

// fills unknown bins from the nearest known one, then (mode 1) writes the capped table
@compute @workgroup_size(32)
fn fill(@builtin(global_invocation_id) gid: vec3<u32>) {
    let bin = gid.x;
    if (bin >= BINS) {
        return;
    }
    var v = tab[cfg.dest + bin];
    if (v.w < 400.0) {
        var best = 1000u;
        for (var k = 0u; k < BINS; k = k + 1u) {
            let t = tab[cfg.dest + k];
            let dist = u32(abs(i32(k) - i32(bin)));
            if (t.w >= 400.0 && dist < best) {
                best = dist;
                v = vec4<f32>(t.xyz, v.w);
            }
        }
        if (best == 1000u) {
            v = vec4<f32>(0.0, 0.0, 0.0, v.w);
        }
    }
    if (cfg.mode == 1u) {
        // capped by the calibration ([`capped`] of the processor), never below a quarter of the measurement
        let yc = cfg.white * exp2(BIN_LO * (1.0 - (f32(bin) + 0.5) / f32(BINS)));
        let yr = yc / cfg.white;
        var cap = v.xyz;
        for (var ch = 0u; ch < 3u; ch = ch + 1u) {
            let md = tab[T_MODEL + cfg.level * 3u + ch];
            var s = cfg.white * sqrt(max(md.x * yr + md.y, 0.0));
            if (ch > 0u) {
                s = s / max(yc, m[0]);
            }
            cap[ch] = min(v[ch], max(cfg.margin * s, 0.25 * v[ch]));
        }
        tab[cfg.cap + bin] = vec4<f32>(cap, 0.0);
    }
    if (cfg.mode == 2u) {
        tab[cfg.cap + bin] = vec4<f32>(v.xyz, 0.0);
    }
    tab[cfg.dest + bin] = v;
}

// brightness floor: twice the Y noise of the darkest bin with ≥ 1 % of the samples (table at `dest`, counts in w)
@compute @workgroup_size(1)
fn floor_of(@builtin(global_invocation_id) gid: vec3<u32>) {
    var total = 0.0;
    for (var k = 0u; k < BINS; k = k + 1u) {
        total = total + tab[cfg.dest + k].w;
    }
    var bsel = 0u;
    for (var k = 0u; k < BINS; k = k + 1u) {
        if (tab[cfg.dest + k].w * 100.0 >= total) {
            bsel = k;
            break;
        }
    }
    m[0] = max(2.0 * tab[cfg.dest + bsel].x, 1e-4 * cfg.white);
}

// ---------------------------------------------------------------- elementwise

// b = (mean of a, 0, 0)
@compute @workgroup_size(256)
fn grey(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let p = get_a(i);
    put_b(i, vec3<f32>((p.x + p.y + p.z) / 3.0, 0.0, 0.0));
}

// b = ratio(a) with the floor m[0]
@compute @workgroup_size(256)
fn to_ratio(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    put_b(i, ratio_limited(get_a(i)));
}

// largest colour ratio (`foveon_wavelet::RATIO_GAMUT`)
const RATIO_GAMUT: f32 = 6.0;

// `foveon_wavelet::to_ratio_limited`: brightness and colour ratios, the ratios limited to ±RATIO_GAMUT
fn ratio_limited(p: vec3<f32>) -> vec3<f32> {
    let y = (p.x + p.y + p.z) / 3.0;
    let d = max(y, m[0]);
    return vec3<f32>(y, clamp((p.x - p.z) / d, -RATIO_GAMUT, RATIO_GAMUT), clamp((p.x + p.z - 2.0 * p.y) / d, -RATIO_GAMUT, RATIO_GAMUT));
}

fn rgb_of(o: vec3<f32>) -> vec3<f32> {
    let d = max(o.x, m[0]);
    return vec3<f32>(o.x + d * (o.z / 6.0 + o.y / 2.0), o.x - d * o.z / 3.0, o.x + d * (o.z / 6.0 - o.y / 2.0));
}

// b = b + c (coarsest level plus the summed detail)
@compute @workgroup_size(256)
fn add_detail(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    put_b(i, get_b(i) + get_c(i));
}

// b = rgb(b) with the floor m[0], plus the part of the input a beyond the ratio limit
@compute @workgroup_size(256)
fn from_ratio(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    // plus what `ratio_limited` cut off the input a (`foveon_wavelet::ratio_rest`)
    let p = get_a(i);
    put_b(i, rgb_of(get_b(i)) + p - rgb_of(ratio_limited(p)));
}

// ---------------------------------------------------------------- clipping at 0

// counts the clipped values of a's interior rows into hist[HIST + 24]
@compute @workgroup_size(256)
fn count_clipped(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = idx(gid);
    if (t >= cfg.count) {
        return;
    }
    let i = cfg.i0 * cfg.w + t;
    let p = get_a(i);
    let z = u32(p.x <= 0.0) + u32(p.y <= 0.0) + u32(p.z <= 0.0);
    if (z > 0u) {
        atomicAdd(&hist[HIST + 24u], z);
    }
}

// m[1] = 1 when at least 1 ‰ of the values of the whole image are clipped (switch of `clip_parts`, its boxes, `unclip`)
@compute @workgroup_size(1)
fn clip_switch(@builtin(global_invocation_id) gid: vec3<u32>) {
    m[1] = select(0.0, 1.0, f32(atomicLoad(&hist[HIST + 24u])) * 1000.0 >= f32(cfg.total));
}

// b = zero indicator of a, c = a clamped at 0 (inputs of the two box means)
@compute @workgroup_size(256)
fn clip_parts(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count || m[1] == 0.0) {
        return;
    }
    let p = get_a(i);
    put_b(i, vec3<f32>(f32(p.x <= 0.0), f32(p.y <= 0.0), f32(p.z <= 0.0)));
    put_c(i, max(p, vec3<f32>(0.0)));
}

fn inv_phi(p0: f32) -> f32 {
    // Acklam's rational approximation (as the processor's `inv_phi`)
    let p = clamp(p0, 1e-6, 1.0 - 1e-6);
    let a1 = -3.969683028665376e1; let a2 = 2.209460984245205e2; let a3 = -2.759285104469687e2; let a4 = 1.383577518672690e2; let a5 = -3.066479806614716e1; let a6 = 2.506628277459239;
    let b1 = -5.447609879822406e1; let b2 = 1.615858368580409e2; let b3 = -1.556989798598866e2; let b4 = 6.680131188771972e1; let b5 = -1.328068155288572e1;
    let c1 = -7.784894002430293e-3; let c2 = -3.223964580411365e-1; let c3 = -2.400758277161838; let c4 = -2.549732539343734; let c5 = 4.374664141464968; let c6 = 2.938163982698783;
    let d1 = 7.784695709041462e-3; let d2 = 3.224671290700398e-1; let d3 = 2.445134137142996; let d4 = 3.754408661907416;
    if (p < 0.02425) {
        let q = sqrt(-2.0 * log(p));
        return (((((c1 * q + c2) * q + c3) * q + c4) * q + c5) * q + c6) / ((((d1 * q + d2) * q + d3) * q + d4) * q + 1.0);
    }
    if (p <= 1.0 - 0.02425) {
        let q = p - 0.5;
        let r = q * q;
        return (((((a1 * r + a2) * r + a3) * r + a4) * r + a5) * r + a6) * q / (((((b1 * r + b2) * r + b3) * r + b4) * r + b5) * r + 1.0);
    }
    let q = sqrt(-2.0 * log(1.0 - p));
    return -(((((c1 * q + c2) * q + c3) * q + c4) * q + c5) * q + c6) / ((((d1 * q + d2) * q + d3) * q + d4) * q + 1.0);
}

// a shifted by the unclipped mean (b = local share of zeros, c = local mean of the clipped values); skipped as a whole
// when fewer than 1 ‰ of the values are clipped
@compute @workgroup_size(256)
fn unclip(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    if (m[1] == 0.0) {
        return;
    }
    let pz = get_b(i);
    let mv = get_c(i);
    var p = get_a(i);
    for (var ch = 0u; ch < 3u; ch = ch + 1u) {
        let pc0 = pz[ch];
        if (pc0 < 0.01) {
            continue;
        }
        let pc = min(pc0, 0.8);
        let aa = inv_phi(1.0 - pc);
        let pdf = exp(-0.5 * aa * aa) * 0.3989423;
        let denom = aa * (1.0 - pc) + pdf;
        if (denom <= 1e-6) {
            continue;
        }
        let sigma = mv[ch] / denom;
        if (p[ch] > (aa + 3.0) * sigma) {
            continue;
        }
        p[ch] = p[ch] + aa * sigma - mv[ch];
    }
    put_a(i, p);
}

// ---------------------------------------------------------------- box means (radius = margin), mode 0 horizontal, 1 vertical; b → c

@compute @workgroup_size(256)
fn box_bc(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    // aux 1: a box of the clipping step, skipped with it
    if (i >= cfg.count || (cfg.aux == 1.0 && m[1] == 0.0)) {
        return;
    }
    let x = i % cfg.w;
    let y = i / cfg.w;
    let r = i32(cfg.margin);
    var s = vec3<f32>(0.0);
    for (var k = -r; k <= r; k = k + 1) {
        if (cfg.mode == 0u) {
            s = s + get_b(y * cfg.w + mirror(i32(x) + k, cfg.w));
        } else {
            s = s + get_b(mirror(i32(y) + k, cfg.h) * cfg.w + x);
        }
    }
    put_c(i, s / f32(2 * r + 1));
}

// c → b (the same, other direction of the buffers)
@compute @workgroup_size(256)
fn box_cb(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    // aux 1: a box of the clipping step, skipped with it
    if (i >= cfg.count || (cfg.aux == 1.0 && m[1] == 0.0)) {
        return;
    }
    let x = i % cfg.w;
    let y = i / cfg.w;
    let r = i32(cfg.margin);
    var s = vec3<f32>(0.0);
    for (var k = -r; k <= r; k = k + 1) {
        if (cfg.mode == 0u) {
            s = s + get_c(y * cfg.w + mirror(i32(x) + k, cfg.w));
        } else {
            s = s + get_c(mirror(i32(y) + k, cfg.h) * cfg.w + x);
        }
    }
    put_b(i, s / f32(2 * r + 1));
}

// ---------------------------------------------------------------- stripes (destripe of the processor)

// raw offset of one line and window: median of the high-pass across the lines (dest 0: columns, 1: rows); m[OFF + …]
// = (o0, o1, o2, limit) per (window, line). One workgroup per (window, line): the ≤ 511 values of a channel are sorted
// together in workgroup memory (bitonic network over 512, padded with +∞), the median is the value at n / 2 – the same
// value the processor's selection finds. `count` = 256 × number of (window, line) pairs.
var<workgroup> sv: array<f32, 1536>;
var<workgroup> sbright: array<f32, 256>;

@compute @workgroup_size(256)
fn stripe_raw(@builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let t = wid.y * nw.x + wid.x;
    let valid = t < cfg.count / 256u;
    let cols = cfg.dest == 0u;
    var len = cfg.h;
    var across = cfg.w;
    if (!cols) {
        len = cfg.w;
        across = cfg.h;
    }
    let windows = max(len / WINDOW, 1u);
    let line = t % across;
    let k = t / across;
    let a0 = k * WINDOW;
    var a1 = (k + 1u) * WINDOW;
    if (k + 1u == windows) {
        a1 = len;
    }
    var n = 0u;
    if (valid) {
        n = a1 - a0;
    }
    var bright = 0.0;
    // the three channels side by side in `sv` (512 each), sorted together: one barrier per stage for all three
    for (var r = 0u; r < 2u; r = r + 1u) {
        let jj = li + 256u * r;
        var v = vec3<f32>(3.0e38);
        if (jj < n) {
            let j = a0 + jj;
            var q = 0u;
            if (cols) { q = j * cfg.w + line; } else { q = line * cfg.w + j; }
            var mm = vec3<f32>(0.0);
            for (var d = 1; d <= 4; d = d + 1) {
                var q1 = 0u;
                var q2 = 0u;
                if (cols) {
                    q1 = j * cfg.w + mirror(i32(line) - d, across);
                    q2 = j * cfg.w + mirror(i32(line) + d, across);
                } else {
                    q1 = mirror(i32(line) - d, across) * cfg.w + j;
                    q2 = mirror(i32(line) + d, across) * cfg.w + j;
                }
                mm = mm + get_a(q1) + get_a(q2);
            }
            let x = get_a(q);
            v = x - mm / 8.0;
            bright = bright + x.x + x.y + x.z;
        }
        sv[jj] = v.x;
        sv[512u + jj] = v.y;
        sv[1024u + jj] = v.z;
    }
    workgroupBarrier();
    // bitonic network over the next power of two ≥ n (256 or 512; padded with +∞)
    var size = 256u;
    if (n > 256u) {
        size = 512u;
    }
    let pairs = size / 2u;
    for (var kk = 2u; kk <= size; kk = kk * 2u) {
        for (var j = kk / 2u; j > 0u; j = j / 2u) {
            for (var r = 0u; r < 3u; r = r + 1u) {
                let t2 = li + 256u * r;
                if (t2 < 3u * pairs) {
                    let ch = t2 / pairs;
                    let tt = t2 % pairs;
                    let i = 2u * j * (tt / j) + tt % j;
                    let p = 512u * ch + i;
                    let x = sv[p];
                    let y = sv[p + j];
                    if (((i & kk) == 0u) == (x > y)) {
                        sv[p] = y;
                        sv[p + j] = x;
                    }
                }
            }
            workgroupBarrier();
        }
    }
    var o = vec3<f32>(0.0);
    if (n > 0u) {
        o = vec3<f32>(sv[n / 2u], sv[512u + n / 2u], sv[1024u + n / 2u]);
    }
    sbright[li] = bright;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s = s / 2u) {
        if (li < s) {
            sbright[li] = sbright[li] + sbright[li + s];
        }
        workgroupBarrier();
    }
    if (li == 0u && valid) {
        // limit: `margin` × noise of a pixel of one channel at the line's brightness (helper table: Y detail noise)
        let mean = sbright[0] / f32(3u * n);
        let s = table_at(max(mean, 0.0), cfg.cap).x * 1.12 * 1.732;
        let base = OFF + 4u * (k * across + line);
        m[base] = o.x;
        m[base + 1u] = o.y;
        m[base + 2u] = o.z;
        m[base + 3u] = cfg.margin * s;
    }
}

// offsets minus the mean of the neighbouring lines (±1, ±2), limited: written to the second half of the offsets
@compute @workgroup_size(256)
fn stripe_fix(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = idx(gid);
    if (t >= cfg.count) {
        return;
    }
    var across = cfg.w;
    if (cfg.dest == 1u) {
        across = cfg.h;
    }
    let line = t % across;
    let k = t / across;
    let base = OFF + 4u * (k * across + line);
    let lim = m[base + 3u];
    let second = OFF + 4u * cfg.count;
    for (var ch = 0u; ch < 3u; ch = ch + 1u) {
        var nb = 0.0;
        for (var d = -2; d <= 2; d = d + 1) {
            if (d == 0) { continue; }
            nb = nb + m[OFF + 4u * (k * across + mirror(i32(line) + d, across)) + ch];
        }
        m[second + 4u * t + ch] = clamp(m[base + ch] - nb / 4.0, -lim, lim);
    }
}

// the common part of the corrected offsets of windows k−1, k, k+1 (`foveon_wavelet::agree`): third part of the offsets
@compute @workgroup_size(256)
fn stripe_agree(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = idx(gid);
    if (t >= cfg.count) {
        return;
    }
    var across = cfg.w;
    if (cfg.dest == 1u) {
        across = cfg.h;
    }
    let windows = cfg.count / across;
    let line = t % across;
    let k = t / across;
    let k0 = select(k - 1u, 0u, k == 0u);
    let k1 = min(k + 1u, windows - 1u);
    let second = OFF + 4u * cfg.count;
    let third = OFF + 8u * cfg.count;
    for (var ch = 0u; ch < 3u; ch = ch + 1u) {
        let a = m[second + 4u * (k0 * across + line) + ch];
        let b = m[second + 4u * t + ch];
        let c = m[second + 4u * (k1 * across + line) + ch];
        var o = 0.0;
        if (a > 0.0 && b > 0.0 && c > 0.0) {
            o = min(a, min(b, c));
        } else if (a < 0.0 && b < 0.0 && c < 0.0) {
            o = max(a, max(b, c));
        }
        m[third + 4u * t + ch] = o;
    }
}

// a minus the offsets, interpolated between window centres (`count` = pixels, `aux` = number of (window, line) pairs)
@compute @workgroup_size(256)
fn stripe_apply(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let x = i % cfg.w;
    let y = i / cfg.w;
    let cols = cfg.dest == 0u;
    var len = cfg.h;
    var across = cfg.w;
    var line = x;
    var j = y;
    if (!cols) {
        len = cfg.w;
        across = cfg.h;
        line = y;
        j = x;
    }
    let windows = max(len / WINDOW, 1u);
    let t = clamp((f32(j) + 0.5) / f32(WINDOW) - 0.5, 0.0, f32(windows - 1u));
    let k0 = u32(t);
    let k1 = min(k0 + 1u, windows - 1u);
    let f = t - f32(k0);
    let second = OFF + 8u * u32(cfg.aux);
    let o0 = second + 4u * (k0 * across + line);
    let o1 = second + 4u * (k1 * across + line);
    // limited again at the pixel's own brightness (`foveon_wavelet::apply_offsets`)
    let p = get_a(i);
    let lim = cfg.margin * table_at(max((p.x + p.y + p.z) / 3.0, 0.0), cfg.cap).x * 1.12 * 1.732;
    for (var ch = 0u; ch < 3u; ch = ch + 1u) {
        a[3u * i + ch] = a[3u * i + ch] - clamp(m[o0 + ch] + f * (m[o1 + ch] - m[o0 + ch]), -lim, lim);
    }
}

// ---------------------------------------------------------------- single pixels: b → c, k = margin, table at dest

@compute @workgroup_size(256)
fn speckle(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let x = i % cfg.w;
    let y = i / cfg.w;
    let ctr = get_b(i);
    var o = ctr;
    if (x > 0u && y > 0u && x + 1u < cfg.w && y + 1u < cfg.h) {
        let s = table_at(ctr.x, cfg.dest);
        for (var ch = 0u; ch < 3u; ch = ch + 1u) {
            var nb: array<f32, 8>;
            var k = 0u;
            for (var dy = -1; dy <= 1; dy = dy + 1) {
                for (var dx = -1; dx <= 1; dx = dx + 1) {
                    if (dx == 0 && dy == 0) { continue; }
                    nb[k] = b[3u * (u32(i32(y) + dy) * cfg.w + u32(i32(x) + dx)) + ch];
                    k = k + 1u;
                }
            }
            var lo = nb[0];
            var hi = nb[0];
            for (var q = 1u; q < 8u; q = q + 1u) {
                lo = min(lo, nb[q]);
                hi = max(hi, nb[q]);
            }
            var kk = cfg.margin;
            if (ch > 0u) { kk = 1.5 * cfg.margin; }
            let t = kk * s[ch];
            let star = ch == 0u && ctr[ch] > hi + STAR * s[ch];
            if (!star && (ctr[ch] > hi + t || ctr[ch] < lo - t)) {
                // median of the eight: mean of the 4th and 5th smallest (insertion sort)
                for (var p = 1u; p < 8u; p = p + 1u) {
                    let v = nb[p];
                    var q = p;
                    while (q > 0u && nb[q - 1u] > v) {
                        nb[q] = nb[q - 1u];
                        q = q - 1u;
                    }
                    nb[q] = v;
                }
                o[ch] = 0.5 * (nb[3] + nb[4]);
            }
        }
    }
    put_c(i, o);
}

// ---------------------------------------------------------------- levels: b → c (next), detail summed into a

@compute @workgroup_size(256)
fn level(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let x = i % cfg.w;
    let y = i / cfg.w;
    let ctr = get_b(i);
    let s = table_at(ctr.x, cfg.dest);
    let is = vec3<f32>(1.0 / max(s.x, 1e-9 * cfg.white), cfg.chroma_edges / max(s.y, 1e-9), cfg.chroma_edges / max(s.z, 1e-9));
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var jj = 0u; jj < 5u; jj = jj + 1u) {
        let yy = mirror(i32(y) + (i32(jj) - 2) * i32(cfg.step), cfg.h);
        for (var ii = 0u; ii < 5u; ii = ii + 1u) {
            let xx = mirror(i32(x) + (i32(ii) - 2) * i32(cfg.step), cfg.w);
            let p = get_b(yy * cfg.w + xx);
            let d = (p - ctr) * is;
            let wgt = hcoef(jj) * hcoef(ii) / (1.0 + cfg.k_edge * dot(d, d));
            acc = acc + wgt * p;
            wsum = wsum + wgt;
        }
    }
    let nx = acc / wsum;
    put_c(i, nx);
    let det = ctr - nx;
    let sc = table_at(nx.x, cfg.cap);
    var yv = det.x;
    if (cfg.lambda_y > 0.0) {
        yv = garrote(det.x, sc.x, cfg.lambda_y);
    }
    var z = 0.0;
    if (cfg.protect > 0.0) {
        z = clamp((abs(det.x) / max(sc.x, 1e-12) - 0.5 * cfg.protect) / (0.5 * cfg.protect), 0.0, 1.0);
    }
    a[3u * i] = a[3u * i] + yv;
    a[3u * i + 1u] = a[3u * i + 1u] + garrote(det.y, sc.y, cfg.lambda_c * (1.0 - z));
    a[3u * i + 2u] = a[3u * i + 2u] + garrote(det.z, sc.z, cfg.lambda_c * (1.0 - z));
}

fn garrote(d: f32, s: f32, l: f32) -> f32 {
    let d2 = d * d;
    if (d2 <= 1e-30) {
        return 0.0;
    }
    return d * max(0.0, 1.0 - l * s * s / d2);
}

// colour of the post test never below 0.3 of the first level's input noise (table at dest)
@compute @workgroup_size(32)
fn floor_colour(@builtin(global_invocation_id) gid: vec3<u32>) {
    let bin = gid.x;
    if (bin >= BINS) {
        return;
    }
    let v = tab[cfg.dest + bin];
    let f = tab[T_FIRST + bin];
    tab[cfg.dest + bin] = vec4<f32>(v.x, max(v.y, 0.3 * f.y), max(v.z, 0.3 * f.z), v.w);
}

// copies the table at dest to T_FIRST
@compute @workgroup_size(32)
fn keep_first(@builtin(global_invocation_id) gid: vec3<u32>) {
    let bin = gid.x;
    if (bin < BINS) {
        tab[T_FIRST + bin] = tab[cfg.dest + bin];
    }
}

// ---------------------------------------------------------------- mean restoration

// c = (input a − result b) without its grey part (colour change only), divided by max(Y of b, floor)
@compute @workgroup_size(256)
fn restore_diff(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let o = get_b(i);
    let d = get_a(i) - o;
    let g = (d.x + d.y + d.z) / 3.0;
    // as a ratio to the result's brightness (see `restore_means`)
    put_c(i, (d - vec3<f32>(g)) / max((o.x + o.y + o.z) / 3.0, m[0]));
}

// block means of c (F × F, F = step) into a (the small image, sw × sh = cfg.w × cfg.h; full size in aux bits)
@compute @workgroup_size(256)
fn block_mean(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let f = cfg.step;
    let fw = cfg.level;     // full width
    let fh = cfg.dest;      // full height
    let bx = i % cfg.w;
    let by = i / cfg.w;
    var s = vec3<f32>(0.0);
    var n = 0.0;
    for (var y = by * f; y < min((by + 1u) * f, fh); y = y + 1u) {
        for (var x = bx * f; x < min((bx + 1u) * f, fw); x = x + 1u) {
            s = s + get_c(y * fw + x);
            n = n + 1.0;
        }
    }
    put_a(i, s / n);
}

// largest correction per channel as a share of the brightness (`foveon_wavelet::RESTORE_LIMIT`)
const RESTORE_LIMIT: f32 = 0.05;

// b += bilinear read of the small image (in the first sw·sh triples of c)
@compute @workgroup_size(256)
fn restore_apply(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    let f = f32(cfg.step);
    let sw = cfg.level;
    let sh = cfg.dest;
    let x = i % cfg.w;
    let y = i / cfg.w;
    let fy = clamp((f32(y) + 0.5) / f - 0.5, 0.0, f32(sh - 1u));
    let fx = clamp((f32(x) + 0.5) / f - 0.5, 0.0, f32(sw - 1u));
    let y0 = u32(fy);
    let x0 = u32(fx);
    let y1 = min(y0 + 1u, sh - 1u);
    let x1 = min(x0 + 1u, sw - 1u);
    let ty = fy - f32(y0);
    let tx = fx - f32(x0);
    let top = mix(get_c(y0 * sw + x0), get_c(y0 * sw + x1), tx);
    let bot = mix(get_c(y1 * sw + x0), get_c(y1 * sw + x1), tx);
    let o = get_b(i);
    put_b(i, max(o + max((o.x + o.y + o.z) / 3.0, m[0]) * clamp(mix(top, bot, ty), vec3<f32>(-RESTORE_LIMIT), vec3<f32>(RESTORE_LIMIT)), vec3<f32>(-1e30)));
}

// b clipped at 0 (the end of the stage)
@compute @workgroup_size(256)
fn clip_end(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = idx(gid);
    if (i >= cfg.count) {
        return;
    }
    put_b(i, max(get_b(i), vec3<f32>(0.0)));
}
