// First stage of the Quattro high-ISO chain on the graphics card (grid_denoise.rs): every pass of both scales except
// the range filter itself (`window.wgsl`, `range_mean`). The grid stays on the card from the upload to the mixed
// result. Grids hold three values per cell, row by row. The same order of operations as the processor path; where
// that path computes in f64 (colour differences, noise model, mixing) the card computes in f32, so the result is
// visually the same, not bit for bit (test `grid_stage_on_the_card_matches`).
//
// Every entry point gets the same bindings; `s` holds the pass's numbers (sizes as u32 bits), `a` … `e` the
// buffers the pass names. Sizes come from `s`, never from `arrayLength`.

@group(0) @binding(0) var<storage, read> s: array<f32>;
@group(0) @binding(1) var<storage, read_write> a: array<f32>;
@group(0) @binding(2) var<storage, read_write> b: array<f32>;
@group(0) @binding(3) var<storage, read_write> c: array<f32>;
@group(0) @binding(4) var<storage, read_write> d: array<f32>;
@group(0) @binding(5) var<storage, read_write> e: array<f32>;

fn su(i: u32) -> u32 {
    return bitcast<u32>(s[i]);
}

fn load_a(i: u32) -> vec3<f32> {
    return vec3<f32>(a[3u * i], a[3u * i + 1u], a[3u * i + 2u]);
}

fn load_b(i: u32) -> vec3<f32> {
    return vec3<f32>(b[3u * i], b[3u * i + 1u], b[3u * i + 2u]);
}

// ---- pre-filter and range factors -------------------------------------------------------------------------------
// s: [0] w [1] h [2..5] gains [5..14] balanced model (layer-major: constant, linear, quadratic) [14] black
//    [15] full_until [16] none_from [17] dark_until [18] steps [19..28] dark mix (row-major) [28] dark entries
// a: grid (before the white balance)  b: dark curve  c: pre-filtered balanced grid (out)  d: range factors (out)

fn raised(layer: u32, v: f32) -> f32 {
    let m = 5u + 3u * layer;
    let u = max(v, 0.0);
    let at = 14382u - u32(floor(clamp(v, 1.0, 14382.0)));
    return ((s[m + 2u] * u + s[m + 1u]) * u + s[m]) * b[at];
}

fn yuv(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.299 * p.x + 0.587 * p.y + 0.114 * p.z, (-0.28886 * p.y - 0.14713 * p.x) + 0.436 * p.z, (-0.10001 * p.z - 0.51499 * p.y) + 0.615 * p.x);
}

fn from_yuv(t: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(t.z * 1.13983 + t.x, (t.z * -0.5806 + t.y * -0.39465) + t.x, t.y * 2.03211 + t.x);
}

fn gains() -> vec3<f32> {
    return vec3<f32>(s[2], s[3], s[4]);
}

@compute @workgroup_size(16, 16)
fn prefilter(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = su(0u);
    let h = su(1u);
    if (id.x >= w || id.y >= h) {
        return;
    }
    let i = id.y * w + id.x;
    let g = gains();
    let centre = load_a(i) * g;
    var out = centre;
    var dark = false;
    if (w >= 3u && h >= 3u && id.x >= 1u && id.y >= 1u && id.x + 1u < w && id.y + 1u < h) {
        let variance = vec3<f32>(raised(0u, centre.x), raised(1u, centre.y), raised(2u, centre.z));
        var beyond = vec3<u32>(0u);
        var mean = vec3<f32>(0.0);
        var mean_yuv = vec3<f32>(0.0);
        for (var ky = 0u; ky < 3u; ky++) {
            let yy = id.y - 1u + ky;
            for (var kx = 0u; kx < 3u; kx++) {
                let xx = id.x - 1u + kx;
                let n = load_a(yy * w + xx) * g;
                let t = yuv(n);
                let dd = n - centre;
                beyond += select(vec3<u32>(0u), vec3<u32>(1u), variance < dd * dd);
                mean += n * (1.0 / 9.0);
                mean_yuv += t * (1.0 / 9.0);
            }
        }
        let is_dark = mean_yuv.x <= s[14];
        let edge = (beyond.y > 2u && beyond.x > 2u) || (beyond.z > 2u && (beyond.y > 2u || beyond.x > 2u)) || beyond.x > 6u || beyond.y > 6u || beyond.z > 6u;
        var grey = false;
        if (!is_dark && mean.x >= 1.0 && mean.y >= 1.0 && mean.z >= 1.0) {
            let rb = mean.x / mean.z;
            let gb = mean.y / mean.z;
            grey = rb >= 0.95 && rb <= 1.05 && gb >= 0.95 && gb <= 1.05;
        }
        if (is_dark || !edge || grey) {
            let level = trunc(mean_yuv.x);
            var share = 0.0;
            if (grey) {
                share = 1.0;
            } else if (mean_yuv.x > s[17] || level >= s[16]) {
                share = 0.0;
            } else if (level <= s[15]) {
                share = 1.0;
            } else {
                share = (s[16] - level) / (s[16] - s[15]);
            }
            if (share > 0.0) {
                dark = !grey;
                let smoothed = from_yuv(vec3<f32>(yuv(centre).x, mean_yuv.y, mean_yuv.z));
                out = smoothed * share + centre * (1.0 - share);
            }
        }
    }
    c[3u * i] = out.x;
    c[3u * i + 1u] = out.y;
    c[3u * i + 2u] = out.z;
    // range factors of the pre-filtered value
    var v = vec3<f32>(raised(0u, out.x), raised(1u, out.y), raised(2u, out.z));
    if (dark) {
        let p = v;
        v = vec3<f32>(
            (p.z * s[21] + p.y * s[20]) + p.x * s[19],
            (p.z * s[24] + p.y * s[23]) + p.x * s[22],
            (p.z * s[27] + p.y * s[26]) + p.x * s[25],
        );
    }
    let f = s[18] / v;
    d[3u * i] = f.x;
    d[3u * i + 1u] = f.y;
    d[3u * i + 2u] = f.z;
}

// ---- edge map ---------------------------------------------------------------------------------------------------
// s: [0] w [1] h [2] radius [5..14] plain model   a: grid   b: map (out, one value per cell)

fn plain(layer: u32, v: f32) -> f32 {
    let m = 5u + 3u * layer;
    return abs(s[m + 2u] * v * v + s[m + 1u] * v + s[m]);
}

@compute @workgroup_size(16, 16)
fn edges(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = su(0u);
    let h = su(1u);
    if (id.x >= w || id.y >= h) {
        return;
    }
    let r = min(su(2u), 64u);
    var m = 0.0;
    if (w >= 2u * r + 3u && h >= 2u * r + 1u && id.y >= r && id.y + r <= h && id.x >= r && id.x < w - r - 1u) {
        let centre = load_a(id.y * w + id.x);
        let limit = vec3<f32>(plain(0u, centre.x), plain(1u, centre.y), plain(2u, centre.z)) * 3.0;
        var beyond = 0u;
        let last = min(id.y + r, h - 1u);
        for (var yy = id.y - r; yy <= last; yy++) {
            for (var kx = 0u; kx < 2u * r + 1u; kx++) {
                let xx = id.x - r + kx;
                let dd = load_a(yy * w + xx) - centre;
                let out = (dd * dd) > limit;
                beyond += select(0u, 1u, out.x || out.y || out.z);
            }
        }
        m = clamp(1.0 - f32(beyond) / 120.0, 0.0, 1.0);
    }
    b[id.y * w + id.x] = m;
}

// ---- back from the white balance --------------------------------------------------------------------------------
// s: [0] w [1] h [2..5] gains   a: grid (in place)

@compute @workgroup_size(16, 16)
fn unbalance(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = su(0u);
    let h = su(1u);
    if (id.x >= w || id.y >= h) {
        return;
    }
    let i = id.y * w + id.x;
    let v = load_a(i) / gains();
    a[3u * i] = v.x;
    a[3u * i + 1u] = v.y;
    a[3u * i + 2u] = v.z;
}

// ---- edge-aware recursive mean ----------------------------------------------------------------------------------
// s: [0] w [1] h [2] reach [3] along columns (1) or rows (0)
// a: grid (in place)  b: map  c: forward sums (four values per cell)
// One invocation per line; the forward and the backward running mean of `running_mean` (grid_denoise.rs).

@compute @workgroup_size(64)
fn running_mean(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = su(0u);
    let h = su(1u);
    let columns = su(3u) == 1u;
    var lines = h;
    var n = w;
    var stride = 1u;
    var start = id.x * w;
    if (columns) {
        lines = w;
        n = h;
        stride = w;
        start = id.x;
    }
    if (id.x >= lines || n < 2u) {
        return;
    }
    let reach = s[2];
    var sum = load_a(start);
    var count = 1.0;
    c[4u * start] = sum.x;
    c[4u * start + 1u] = sum.y;
    c[4u * start + 2u] = sum.z;
    c[4u * start + 3u] = count;
    for (var j = 1u; j < n; j++) {
        let at = start + j * stride;
        let k = b[at] * reach;
        sum = sum * k + load_a(at);
        count = count * k + 1.0;
        c[4u * at] = sum.x;
        c[4u * at + 1u] = sum.y;
        c[4u * at + 2u] = sum.z;
        c[4u * at + 3u] = count;
    }
    let last = start + (n - 1u) * stride;
    sum = load_a(last);
    count = 1.0;
    let lf = vec3<f32>(c[4u * last], c[4u * last + 1u], c[4u * last + 2u]) / c[4u * last + 3u];
    a[3u * last] = lf.x;
    a[3u * last + 1u] = lf.y;
    a[3u * last + 2u] = lf.z;
    for (var jj = n - 1u; jj > 0u; jj--) {
        let j = jj - 1u;
        let at = start + j * stride;
        let k = b[at] * reach;
        let x = load_a(at);
        sum = sum * k + x;
        count = count * k + 1.0;
        var v: vec3<f32>;
        if (j == 0u) {
            v = sum / count;
        } else {
            let forward = vec3<f32>(c[4u * at], c[4u * at + 1u], c[4u * at + 2u]);
            v = ((forward + sum) - x) / ((c[4u * at + 3u] + count) - 1.0);
        }
        a[3u * at] = v.x;
        a[3u * at + 1u] = v.y;
        a[3u * at + 2u] = v.z;
    }
}

// ---- resampling between the scales ------------------------------------------------------------------------------
// s: [0] w [1] h of the source  [2] nw [3] nh of the result  [4] halve (1) or double (0)  [5] along columns (1)
// a: source  b: result. Rows first (w × h → nw × h), then columns (nw × h → nw × nh), as `resample`.

fn tap_at(i: i32, n: u32) -> u32 {
    return u32(clamp(i, 0, i32(n) - 1));
}

@compute @workgroup_size(16, 16)
fn resample(@builtin(global_invocation_id) id: vec3<u32>) {
    let columns = su(5u) == 1u;
    // the size of this pass's result and the length of the source along the pass
    var ow = su(2u);
    var oh = su(1u);
    var n = su(0u);
    if (columns) {
        oh = su(3u);
        n = su(1u);
    }
    if (id.x >= ow || id.y >= oh) {
        return;
    }
    var i = id.x;
    if (columns) {
        i = id.y;
    }
    var at: array<u32, 4>;
    var wt: array<f32, 4>;
    var taps = 4u;
    if (su(4u) == 1u) {
        let base = 2 * i32(i);
        at = array<u32, 4>(tap_at(base - 1, n), tap_at(base, n), tap_at(base + 1, n), tap_at(base + 2, n));
        wt = array<f32, 4>(0.125, 0.375, 0.375, 0.125);
    } else {
        let cell = i32(i / 2u);
        var other = cell + 1;
        if (i % 2u == 0u) {
            other = cell - 1;
        }
        at = array<u32, 4>(tap_at(cell, n), tap_at(other, n), 0u, 0u);
        wt = array<f32, 4>(0.75, 0.25, 0.0, 0.0);
        taps = 2u;
    }
    var o = vec3<f32>(0.0);
    for (var t = 0u; t < taps; t++) {
        var src: u32;
        if (columns) {
            src = at[t] * ow + id.x;
        } else {
            src = id.y * su(0u) + at[t];
        }
        o = o + wt[t] * load_a(src);
    }
    let out = id.y * ow + id.x;
    b[3u * out] = o.x;
    b[3u * out + 1u] = o.y;
    b[3u * out + 2u] = o.z;
}

// ---- mixing the scales ------------------------------------------------------------------------------------------
// s: [0] w [1] h [2] least share of the half scale [3] brightness offset [4] brightness steps
// a: fine scale (in place)  b: half scale, enlarged  c: share by brightness  d: factor by disagreement

@compute @workgroup_size(16, 16)
fn mix(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = su(0u);
    let h = su(1u);
    if (id.x >= w || id.y >= h) {
        return;
    }
    let i = id.y * w + id.x;
    let f = load_a(i);
    let co = load_b(i);
    let steps = s[4];
    let peak = max(f.x, max(f.y, f.z));
    var share = c[u32(round(clamp(peak - s[3], 1.0, steps))) - 1u];
    if (co.x > 0.0 && co.y > 0.0 && co.z > 0.0) {
        let apart = pow(abs(co - f), vec3<f32>(1.5)) / co;
        let bright = (min(max(max(co.x, max(co.y, co.z)), 200.0) - 200.0, 2800.0)) / 2800.0;
        let t = clamp(min(bright * ((apart.y + apart.x) + apart.z), 3.0) / 3.0 * 1023.0, 0.0, 1023.0);
        share *= d[u32(round(t))];
    }
    if (s[2] > 0.0) {
        share = max(share, s[2]);
    }
    let out = co * share + f * (1.0 - share);
    a[3u * i] = out.x;
    a[3u * i + 1u] = out.y;
    a[3u * i + 2u] = out.z;
}
