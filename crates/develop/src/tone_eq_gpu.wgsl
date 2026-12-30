// Tone equalizer on the card: `tone_eq::Apply::gain` as packed by `Apply::pack` (header indices `tone_eq::PACK_*`).
// Shared by the RAW output stage (`rawdev/src/gpu_out.wgsl`) and the Sigma one (`sigma_out_gpu.wgsl`): both declare the
// storage buffer `b` (f32) with the packs and a function `sm` (smoothstep), and take this text appended
// (`tone_eq::GPU_WGSL`).
// ---- tone equalizer (develop/src/tone_eq.rs Apply::gain, packed by Apply::pack) ----
// b = [offset of the second pack (0 = none), first pack, second pack]: the tone equalizer's own sliders and/or
// Shadows/Highlights of process 3 (each with its own mask, render.rs ToneMasks); both gains from the same pixel.
// Header of a pack at o, indices as tone_eq.rs PACK_*: 0 gw, 1 gh, 2 cell, 3 log2 white, 4 brightness floor, 5 x0,
// 6 y0, 7 step, 8 exposure offset, 9 compensation on, 10 mask exposure, 11 mask contrast, 12 amount, 13 offset of a,
// 14 offset of b, 15 offset of the fine-adjustment table (0 = none), 16 its length, 17 offset of the added table
// (0 = none), 18 its length, 19 its lower end in EV, 20 offset of the cell means of the detail limit, 21 detail
// limit on, 22 its width σ, 23/24 range width τ and reach (cells) of its local mean, 25 the added table counts for
// the noise brake, 26 its 1/κ², 27 mid level on, 28–31 its σ, τ, reach (blocks) and 1/κ², 32 offset of the block
// means, 33/34 their grid size, 35 block size in analysed pixels, 36 offset of the block spreads, 37 their 1/κ², 38
// κ² of the mid level's texture gate, 39 coarse level on, 40–43 its σ, τ, reach (blocks) and 1/κ², 44 its inner 1/κ²,
// 45 offset of its block means, 46/47 their grid size, 48 block size in analysed pixels, 49 offset of its block
// spreads, 50 zone EV from which up the added table decides by the coarse level, 51 weight of the pixel itself in
// the coarse level's mean, 54 sums of the local mean relative to the pixel (offsets relative to o).
// Tables: 512 entries per EV.
fn teq_table(off: u32, len: u32, t: f32) -> f32 {
    let tt = clamp(t, 0.0, f32(len - 1u));
    let i = min(u32(tt), len - 2u);
    let f = tt - f32(i);
    return b[off + i] + f * (b[off + i + 1u] - b[off + i]);
}
// local mean of one level of the detail limit (tone_eq.rs Grid::local_mean; level 0 fine: cell means, 1 mid and 2
// coarse: block means): the means within the reach, tent over the distance times the likeness to the pixel,
// 1 / (1 + ((g − l)/τ)²)²; blocks a hard edge crosses hardly count; (mean, spread)
fn teq_local_mean(o: u32, level: u32, fx0: f32, fy0: f32, l: f32) -> vec2<f32> {
    // level parameters (tone_eq.rs Grid::scale; mid: blocks of MID_CELLS, coarse: COARSE_CELLS cells)
    var off = o + u32(b[o + 20u]);
    var gw = i32(b[o]);
    var gh = i32(b[o + 1u]);
    var cell = b[o + 2u];
    var r = b[o + 24u];
    var inv_tau = 1.0 / b[o + 23u];
    var spread_off = 0u;
    var inner = 0.0;
    var self_w = 0.0;
    if (level == 1u) {
        off = o + u32(b[o + 32u]);
        gw = i32(b[o + 33u]);
        gh = i32(b[o + 34u]);
        cell = b[o + 35u];
        r = b[o + 30u];
        inv_tau = 1.0 / b[o + 29u];
        spread_off = o + u32(b[o + 36u]);
        inner = b[o + 37u];
    } else if (level == 2u) {
        off = o + u32(b[o + 45u]);
        gw = i32(b[o + 46u]);
        gh = i32(b[o + 47u]);
        cell = b[o + 48u];
        r = b[o + 42u];
        inv_tau = 1.0 / b[o + 41u];
        spread_off = o + u32(b[o + 49u]);
        inner = b[o + 44u];
        self_w = b[o + 51u];
    }
    let fx = clamp(fx0 / cell - 0.5, 0.0, f32(gw - 1));
    let fy = clamp(fy0 / cell - 0.5, 0.0, f32(gh - 1));
    let xa = i32(max(ceil(fx - r), 0.0));
    let xb = min(i32(floor(fx + r)), gw - 1);
    let ya = i32(max(ceil(fy - r), 0.0));
    let yb = min(i32(floor(fy + r)), gh - 1);
    // sums relative to the pixel (tone_eq.rs DetailLevel::centred) or absolute
    var zero = 0.0;
    if (b[o + 54u] > 0.5) { zero = l; }
    var sw = 0.0;
    var sg = 0.0;
    var sgg = 0.0;
    for (var cy = ya; cy <= yb; cy++) {
        let wy = 1.0 - abs(f32(cy) - fy) / r;
        if (wy <= 0.0) { continue; }
        for (var cx = xa; cx <= xb; cx++) {
            let wx = 1.0 - abs(f32(cx) - fx) / r;
            if (wx <= 0.0) { continue; }
            let g = b[off + u32(cy * gw + cx)];
            let t = (g - l) * inv_tau;
            let q = 1.0 / (1.0 + t * t);
            var w = wx * wy * q * q;
            if (level > 0u && inner > 0.0) {
                // blocks a hard edge crosses hardly count (tone_eq.rs DetailLevel::inner_inv_kappa2)
                let u = b[spread_off + u32(cy * gw + cx)] * inner;
                w = w / (1.0 + u * u);
            }
            let v = g - zero;
            sw += w;
            sg += w * v;
            sgg += w * v * v;
        }
    }
    // the pixel itself counts with its weight (coarse level, tone_eq.rs DetailLevel::self_weight)
    sw += self_w;
    sg += self_w * (l - zero);
    sgg += self_w * (l - zero) * (l - zero);
    if (sw > 1e-6) {
        let m = sg / sw;
        return vec2<f32>(m + zero, max(sgg / sw - m * m, 0.0));
    }
    return vec2<f32>(l, 0.0);
}
// the detail of l at one level (tone_eq.rs Grid::level_detail): deviation from the local mean, softly limited (width
// σ), divided by 1 + (spread/κ²)²; (detail, spread)
fn teq_level_detail(o: u32, level: u32, px: f32, py: f32, l: f32) -> vec2<f32> {
    let ms = teq_local_mean(o, level, px, py, l);
    let d = l - ms.x;
    var sigma = b[o + 22u];
    var inv_k2 = b[o + 26u];
    // brighter than its surroundings: the limit for glints (tone_eq.rs DetailLimit::glints)
    if (d > 0.0) { sigma = b[o + 52u]; inv_k2 = b[o + 53u]; }
    if (level == 1u) { sigma = b[o + 28u]; inv_k2 = b[o + 31u]; }
    if (level == 2u) { sigma = b[o + 40u]; inv_k2 = b[o + 43u]; }
    let t = d / sigma;
    let q = ms.y * inv_k2;
    return vec2<f32>((d / (1.0 + t * t)) / (1.0 + q * q), ms.y);
}
fn teq_coeff(off: u32, gw: i32, x0: i32, x1: i32, y0: i32, y1: i32, tx: f32, ty: f32) -> f32 {
    let top = b[off + u32(y0 * gw + x0)] * (1.0 - tx) + b[off + u32(y0 * gw + x1)] * tx;
    let bottom = b[off + u32(y1 * gw + x0)] * (1.0 - tx) + b[off + u32(y1 * gw + x1)] * tx;
    return top * (1.0 - ty) + bottom * ty;
}
// (x: whole correction, y: the added table alone) of the pack at o for pixel (x, y)
fn teq_ev(o: u32, x: i32, y: i32, cam: vec3<f32>) -> f32 {
    return teq_parts(o, x, y, cam).x;
}
fn teq_parts(o: u32, x: i32, y: i32, cam: vec3<f32>) -> vec2<f32> {
    let gw = i32(b[o]);
    let gh = i32(b[o + 1u]);
    let cell = b[o + 2u];
    // brightness: Euclidean norm, grey keeps its value (tone_eq.rs brightness)
    let lb = log2(max(sqrt((cam.x * cam.x + cam.y * cam.y + cam.z * cam.z) * (1.0 / 3.0)), b[o + 4u]));
    let fx = clamp((b[o + 5u] + (f32(x) + 0.5) * b[o + 7u]) / cell - 0.5, 0.0, f32(gw - 1));
    let fy = clamp((b[o + 6u] + (f32(y) + 0.5) * b[o + 7u]) / cell - 0.5, 0.0, f32(gh - 1));
    let x0 = i32(fx);
    let y0 = i32(fy);
    let x1 = min(x0 + 1, gw - 1);
    let y1 = min(y0 + 1, gh - 1);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let ca = teq_coeff(o + u32(b[o + 13u]), gw, x0, x1, y0, y1, tx, ty);
    let cb = teq_coeff(o + u32(b[o + 14u]), gw, x0, x1, y0, y1, tx, ty);
    let raw_zone = ca * lb + cb - b[o + 3u] + b[o + 8u];
    var zone = raw_zone;
    if (b[o + 9u] > 0.5) { zone = (raw_zone + b[o + 10u] + 4.0) * b[o + 11u] - 4.0; }
    var ev = 0.0;
    if (b[o + 15u] > 0.0) { ev += teq_table(o + u32(b[o + 15u]), u32(b[o + 16u]), (clamp(zone, -8.0, 0.0) + 8.0) * 512.0); }
    let a = b[o + 12u];
    if (a != 0.0) {
        // main slider (tone_eq.rs balance_ev)
        let pe = lb - b[o + 3u] + b[o + 8u];
        if (a > 0.0) {
            if (pe < -1.0 && zone < -1.0) { ev += a * (1.0 - sm(-4.5, -1.0, zone)) * (1.0 - sm(-4.0, -1.0, pe)); }
        } else {
            if (pe > -7.0 && zone > -6.5) { ev += a * sm(-6.5, -3.0, zone) * sm(-7.0, -4.0, pe); }
        }
    }
    var extra = 0.0;
    if (b[o + 17u] > 0.0) {
        // detail limit (tone_eq.rs Mask::ev_detail_limited): the pixel's deviation from the local mean (cell means),
        // softly limited, leaves the decision of the added table
        var decide = raw_zone;
        if (b[o + 21u] > 0.5) {
            // position in analysed pixels
            let px = b[o + 5u] + (f32(x) + 0.5) * b[o + 7u];
            let py = b[o + 6u] + (f32(y) + 0.5) * b[o + 7u];
            // tone_eq.rs Grid::limit_detail: fine level, then the mid level scaled by the texture gate
            let fd = teq_level_detail(o, 0u, px, py, lb);
            var dl = lb - fd.x;
            if (b[o + 27u] > 0.5) {
                let k2 = b[o + 38u];
                var gate = 1.0;
                if (k2 > 0.0) { gate = fd.y / (fd.y + k2); }
                dl = dl - teq_level_detail(o, 1u, px, py, dl).x * gate;
            }
            decide = ca * dl + cb - b[o + 3u] + b[o + 8u];
            if (b[o + 39u] > 0.5) {
                // coarse level above the split (tone_eq.rs ExtraCurve::ev_split): the table below the split by the
                // fine/mid decision, above it by the decision with the coarse level's detail taken out too
                let m = ca * dl + cb;
                let decide_c = m - teq_level_detail(o, 2u, px, py, m).x - b[o + 3u] + b[o + 8u];
                let s = b[o + 50u];
                let off = o + u32(b[o + 17u]);
                let n = u32(b[o + 18u]);
                let lo = b[o + 19u];
                extra = teq_table(off, n, (min(decide, s) - lo) * 512.0) + teq_table(off, n, (max(decide_c, s) - lo) * 512.0) - teq_table(off, n, (s - lo) * 512.0);
                ev += extra;
                return vec2<f32>(ev, extra);
            }
        }
        extra = teq_table(o + u32(b[o + 17u]), u32(b[o + 18u]), (decide - b[o + 19u]) * 512.0);
        ev += extra;
    }
    return vec2<f32>(ev, extra);
}
fn teq_gain(x: i32, y: i32, cam: vec3<f32>) -> f32 {
    var g = 1.0;
    let e1 = teq_ev(1u, x, y, cam);
    if (e1 != 0.0) { g = exp2(e1); }
    let o2 = u32(b[0]);
    if (o2 > 0u) {
        let e2 = teq_ev(o2, x, y, cam);
        if (e2 != 0.0) { g = g * exp2(e2); }
    }
    return g;
}
