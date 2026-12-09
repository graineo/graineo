// Lens correction kernels on a grid (`raw::lens::Grid`), shared by every GPU path that corrects a lens: the Bayer/X-Trans
// detail stage (`rawdev::gpu`) and the Foveon base (`develop::geometry_gpu`). Each file that appends this one declares
// the bindings `p` (parameters, read), `a`, `b`, `c`, `d` (read_write f32 arrays) and the functions `breite()` (p[0])
// and `hoehe()` (p[1]).
// grid: p[3] step, p[4] grid width, p[5] grid height
// Grid split at the centre of the correction (raw::lens::Grid::split): p[6]/p[8] = last pixel left of/above the centre,
// p[7]/p[9] = number of grid lines up to it; on each side the lines lie every p[3] pixels counted from the centre, so
// no cell spans the centre lines (a radial model may jump there).
fn gitter_achse(v: i32, last_left: f32, nl: i32, n: i32) -> vec2<f32> {
    let s = p[3];
    if (f32(v) <= last_left) {
        let f = f32(nl - 1) - (last_left - f32(v)) / s;
        let i = clamp(i32(floor(f)), 0, max(nl - 2, 0));
        return vec2<f32>(f32(i), f - f32(i));
    }
    let f = f32(nl) + (f32(v) - last_left - 1.0) / s;
    let i = clamp(i32(floor(f)), nl, max(n - 2, nl));
    return vec2<f32>(f32(i), f - f32(i));
}

fn gitter_pos(x: i32, y: i32) -> vec4<f32> {
    let gx = gitter_achse(x, p[6], i32(p[7]), i32(p[4]));
    let gy = gitter_achse(y, p[8], i32(p[9]), i32(p[5]));
    return vec4<f32>(gx.x, gy.x, gx.y, gy.y);
}

// a = RGB *= factor (b = factor per grid point)
@compute @workgroup_size(16, 16)
fn vignette(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = breite();
    let x = i32(g.x);
    let y = i32(g.y);
    if (x >= w || y >= hoehe()) { return; }
    let gw = i32(p[4]);
    let q = gitter_pos(x, y);
    let ix = i32(q.x);
    let iy = i32(q.y);
    let k00 = b[u32(iy * gw + ix)];
    let k10 = b[u32(iy * gw + ix + 1)];
    let k01 = b[u32((iy + 1) * gw + ix)];
    let k11 = b[u32((iy + 1) * gw + ix + 1)];
    let k = mix(mix(k00, k10, q.z), mix(k01, k11, q.z), q.w);
    let i = u32(y * w + x);
    a[3u * i] = a[3u * i] * k;
    a[3u * i + 1u] = a[3u * i + 1u] * k;
    a[3u * i + 2u] = a[3u * i + 2u] * k;
}

// Lanczos-3 from channel ch of a at position q; weights in d (257 × 6), limited to the four neighbors
fn abtasten(ch: u32, q: vec2<f32>) -> f32 {
    let w = breite();
    let h = hoehe();
    let fx = floor(q.x);
    let fy = floor(q.y);
    let ix = i32(fx);
    let iy = i32(fy);
    // weights linearly between the two nearest of the 257 steps (as lensprof::resample::sample)
    let tx = (q.x - fx) * 256.0;
    let ty = (q.y - fy) * 256.0;
    let sx = min(u32(tx), 255u);
    let sy = min(u32(ty), 255u);
    let ax = tx - f32(sx);
    let ay = ty - f32(sy);
    let x0 = ix - 2;
    let y0 = iy - 2;
    var acc = 0.0;
    var lo = 3.4e38;
    var hi = -3.4e38;
    for (var j = 0; j < 6; j++) {
        let yy = clamp(y0 + j, 0, h - 1);
        var s = 0.0;
        for (var i = 0; i < 6; i++) {
            let xx = clamp(x0 + i, 0, w - 1);
            let z = a[3u * u32(yy * w + xx) + ch];
            let wx = d[sx * 6u + u32(i)] + ax * (d[(sx + 1u) * 6u + u32(i)] - d[sx * 6u + u32(i)]);
            s += wx * z;
            if ((j == 2 || j == 3) && (i == 2 || i == 3)) {
                lo = min(lo, z);
                hi = max(hi, z);
            }
        }
        acc += (d[sy * 6u + u32(j)] + ay * (d[(sy + 1u) * 6u + u32(j)] - d[sy * 6u + u32(j)])) * s;
    }
    return clamp(acc, lo, hi);
}

// c = RGB from a via the source points in grid b (6 values per point), weights in d
@compute @workgroup_size(16, 16)
fn geometrie(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = breite();
    let x = i32(g.x);
    let y = i32(g.y);
    if (x >= w || y >= hoehe()) { return; }
    let gw = i32(p[4]);
    let q = gitter_pos(x, y);
    let ix = i32(q.x);
    let iy = i32(q.y);
    let i = u32(y * w + x);
    for (var ch = 0u; ch < 3u; ch++) {
        let o = ch * 2u;
        let p00 = vec2<f32>(b[u32(iy * gw + ix) * 6u + o], b[u32(iy * gw + ix) * 6u + o + 1u]);
        let p10 = vec2<f32>(b[u32(iy * gw + ix + 1) * 6u + o], b[u32(iy * gw + ix + 1) * 6u + o + 1u]);
        let p01 = vec2<f32>(b[u32((iy + 1) * gw + ix) * 6u + o], b[u32((iy + 1) * gw + ix) * 6u + o + 1u]);
        let p11 = vec2<f32>(b[u32((iy + 1) * gw + ix + 1) * 6u + o], b[u32((iy + 1) * gw + ix + 1) * 6u + o + 1u]);
        let src = mix(mix(p00, p10, q.z), mix(p01, p11, q.z), q.w);
        c[3u * i + ch] = abtasten(ch, src);
    }
}

