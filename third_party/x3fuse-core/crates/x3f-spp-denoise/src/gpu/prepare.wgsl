// graineo addition: the last stages of the Merrill preparation on the card (see `prepare.rs`): speckle detection and
// replacement, the row sums of the row offset fits and the subtraction of the row offsets. Same comparisons and the
// same operation order as the processor stages (`x3f-sys` `float_front::Despeckle`, `cr_offset::moments`).

@group(0) @binding(0) var<storage, read> p: array<u32, 16>;
@group(0) @binding(1) var<storage, read_write> image: array<f32>;
@group(0) @binding(2) var<storage, read> table: array<f32>;
@group(0) @binding(3) var<storage, read> list: array<u32>;
@group(0) @binding(4) var<storage, read_write> out: array<u32>;
@group(0) @binding(5) var<storage, read_write> count: atomic<u32>;
@group(0) @binding(6) var<storage, read_write> sums: array<f32>;

fn px(x: u32, y: u32, c: u32) -> f32 {
    return image[y * p[0] + x * 3u + c];
}

// lut index as the processor's `v as usize` of a value clamped to 0 … 4095
fn lut(c: u32, v: f32) -> f32 {
    return table[c * 4096u + u32(clamp(v, 0.0, 4095.0))];
}

fn finite(v: f32) -> bool {
    return (bitcast<u32>(v) & 0x7f800000u) != 0x7f800000u;
}

// p: 0 stride, 1 first row, 2 last row, 3 first column, 4 last column, 5 capacity
@compute @workgroup_size(64, 1)
fn speckle_detect(@builtin(global_invocation_id) g: vec3<u32>) {
    let x = p[3] + g.x;
    let y = p[1] + g.y;
    if (x > p[4] || y > p[2]) { return; }
    var mask = 0u;
    for (var c = 0u; c < 3u; c++) {
        let v = px(x, y, c);
        let l = px(x - 1u, y, c);
        let r = px(x + 1u, y, c);
        let t = px(x, y - 1u, c);
        let b = px(x, y + 1u, c);
        let ul = px(x - 1u, y - 1u, c);
        let ur = px(x + 1u, y - 1u, c);
        let dl = px(x - 1u, y + 1u, c);
        let dr = px(x + 1u, y + 1u, c);
        let cu = min(v, 4095.0);
        let tu = table[c * 4096u + u32(max(cu, 0.0))];
        let td = lut(c, v);
        let cmax = max(max(max(l, r), t), b);
        let dmax = max(max(max(ul, ur), dl), dr);
        let cmin = min(min(min(l, r), t), b);
        let dmin = min(min(min(ul, ur), dl), dr);
        let up = (v > l) && (v > r) && (cu > cmax + tu) && (cu > dmax + tu);
        let dn = (v < l) && (v < r) && (v < cmin - td) && (v < dmin - td);
        if (up || dn) { mask |= 4u >> c; }
    }
    if (mask == 0u) { return; }
    let i = atomicAdd(&count, 1u);
    if (i < p[5]) {
        out[2u * i] = (y << 16u) | x;
        out[2u * i + 1u] = mask;
    }
}

fn sorted_around(x: u32, y: u32, c: u32) -> array<f32, 8> {
    var v = array<f32, 8>(
        px(x - 1u, y - 1u, c), px(x, y - 1u, c), px(x + 1u, y - 1u, c),
        px(x - 1u, y, c), px(x + 1u, y, c),
        px(x - 1u, y + 1u, c), px(x, y + 1u, c), px(x + 1u, y + 1u, c));
    for (var i = 1u; i < 8u; i++) {
        let k = v[i];
        var j = i;
        while (j > 0u && v[j - 1u] > k) {
            v[j] = v[j - 1u];
            j--;
        }
        v[j] = k;
    }
    return v;
}

// One speckle (`Despeckle::replace_own`). p: 0 stride, 1 width, 2 height, 3 groups, 6/7/8 evidence from, to, keep (f32 bits)
fn replace(record: u32, marks: u32) {
    let x = record & 0xffffu;
    let y = record >> 16u;
    if (x < 2u || y < 2u || x + 1u >= p[1] || y + 1u >= p[2]) { return; }
    let marked = marks & 7u;
    let lo = bitcast<f32>(p[6]);
    let hi = bitcast<f32>(p[7]);
    let keep = bitcast<f32>(p[8]);
    for (var c = 0u; c < 3u; c++) {
        if ((marked & (4u >> c)) == 0u) { continue; }
        let value = px(x, y, c);
        let n = sorted_around(x, y, c);
        let up = value > n[7];
        if (!up && value >= n[0]) { continue; }
        var extreme = n[0];
        if (up) { extreme = n[7]; }
        let median = 0.5 * (n[3] + n[4]);
        var evidence = 0.0;
        for (var k = 0u; k < 3u; k++) {
            if ((marked & (4u >> k)) != 0u) { continue; }
            let own = px(x, y, k);
            let m = sorted_around(x, y, k);
            let mid = 0.5 * (m[3] + m[4]);
            var peak = mid - own;
            if (up) { peak = own - mid; }
            evidence = max(evidence, peak / max(lut(k, own), 1e-3));
        }
        let weight = clamp((evidence - lo) / (hi - lo), 0.0, 1.0);
        let new_value = median + weight * (extreme - median) + weight * keep * (value - extreme);
        if (finite(new_value)) {
            image[y * p[0] + x * 3u + c] = new_value;
        }
    }
}

// One group of touching speckles per invocation, in raster order (groups do not read each other's pixels).
// list: group starts (groups + 1 entries), then the records (position, marks) of all groups.
@compute @workgroup_size(64)
fn speckle_replace(@builtin(global_invocation_id) g: vec3<u32>) {
    let groups = p[3];
    if (g.x >= groups) { return; }
    let base = groups + 1u;
    for (var i = list[g.x]; i < list[g.x + 1u]; i++) {
        replace(list[base + 2u * i], list[base + 2u * i + 1u]);
    }
}

// Row sums of the offset fits, one pi row per invocation (x: row of the pi, y: pi). list: per pi
// y0, x0, size, first output row, first coordinate in `table`; sums: per row Σd, Σu·d, Σu²·d for the three channels,
// then the channel products Σd0², Σd1², Σd2², Σd0·d1, Σd0·d2, Σd1·d2 (15 values), d relative to the pi's first
// sample; out (as f32 bits): the first sample of every pi. p: 0 stride, 1 patches, 2 patches per dispatch row
@compute @workgroup_size(64, 1)
fn offset_sums(@builtin(global_invocation_id) g: vec3<u32>) {
    let pi = g.y * p[2] + g.z;
    if (pi >= p[1] || g.z >= p[2]) { return; }
    let e = pi * 5u;
    let y0 = list[e];
    let x0 = list[e + 1u];
    let n = list[e + 2u];
    if (g.x >= n) { return; }
    let first = y0 * p[0] + 3u * x0;
    let s0 = image[first];
    let s1 = image[first + 1u];
    let s2 = image[first + 2u];
    if (g.x == 0u) {
        out[pi * 3u] = bitcast<u32>(s0);
        out[pi * 3u + 1u] = bitcast<u32>(s1);
        out[pi * 3u + 2u] = bitcast<u32>(s2);
    }
    let start = (y0 + g.x) * p[0] + 3u * x0;
    let ub = list[e + 4u];
    var s = array<f32, 9>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    var q = array<f32, 6>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for (var x = 0u; x < n; x++) {
        let u = table[ub + x];
        let u2 = u * u;
        let d0 = image[start + 3u * x] - s0;
        let d1 = image[start + 3u * x + 1u] - s1;
        let d2 = image[start + 3u * x + 2u] - s2;
        s[0] += d0;
        s[1] = fma(u, d0, s[1]);
        s[2] = fma(u2, d0, s[2]);
        s[3] += d1;
        s[4] = fma(u, d1, s[4]);
        s[5] = fma(u2, d1, s[5]);
        s[6] += d2;
        s[7] = fma(u, d2, s[7]);
        s[8] = fma(u2, d2, s[8]);
        q[0] = fma(d0, d0, q[0]);
        q[1] = fma(d1, d1, q[1]);
        q[2] = fma(d2, d2, q[2]);
        q[3] = fma(d0, d1, q[3]);
        q[4] = fma(d0, d2, q[4]);
        q[5] = fma(d1, d2, q[5]);
    }
    let o = (list[e + 3u] + g.x) * 15u;
    for (var k = 0u; k < 9u; k++) { sums[o + k] = s[k]; }
    for (var k = 0u; k < 6u; k++) { sums[o + 9u + k] = q[k]; }
}

// Subtracts the row offsets (`cr_offset::final_apply`, its literal bounds). table: 3 offsets per row.
// p: 0 stride, 1 rows, 2 first column, 3 end column (exclusive)
@compute @workgroup_size(64, 1)
fn offset_apply(@builtin(global_invocation_id) g: vec3<u32>) {
    let x = p[2] + g.x;
    let y = g.y;
    if (x >= p[3] || y >= p[1]) { return; }
    let base = y * p[0] + 3u * x;
    for (var c = 0u; c < 3u; c++) {
        image[base + c] = image[base + c] - table[y * 3u + c];
    }
}
