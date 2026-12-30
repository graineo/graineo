// The counts of output pixel `i` through the fog, dehaze, tone equalizer and Fill Light (kernels on the counts of Sigma's
// base).

// the fog pack sits behind the tone equalizer packs in b (develop/src/fog_medium.wgsl), p[117] = its offset
fn fgv(i: u32) -> f32 { return b[i]; }

fn head(i: u32) -> Head {
    let s = source_index(i);
    var q = source(s);
    if ((pu(5u) & F_FOG) != 0u) {
        // fog of the scene: first, before dehaze, the equalizer and Fill Light (render_counts_impl)
        let fo = pu(117u);
        let fl = vec3<f32>(fgv(fo + 21u), fgv(fo + 22u), fgv(fo + 23u));
        q = fog_shade(fo, q, max(dot(fl, q), 0.0), f32(s % pu(2u)), f32(s / pu(2u)));
    }
    return adjusted(q, s);
}
