// The kernel for the counts of Sigma's base (Merrill, Quattro): `render_counts_impl` in lib.rs.

// The colour steps between the Fill Light factor and the highlights brought back (counts in, counts out).
fn colour_steps(hd: Head) -> vec3<f32> {
    let flags = pu(5u);
    var rgb = hd.rgb;
    if ((flags & F_REMAP) != 0u) { rgb = mat(14u, rgb); }
    rgb = looks(rgb);
    if ((flags & F_NEUTRALIZE) != 0u) {
        // the sensor level comes from the counts back in camera space
        let cam = mat(23u, hd.q * hd.f);
        rgb = neutralised(rgb, cam * vec3<f32>(p[71], p[72], p[73]), cam * vec3<f32>(p[32], p[33], p[34]));
    }
    return rgb;
}

fn pixel(i: u32) -> vec3<u32> {
    let flags = pu(5u);
    let hd = head(i);
    if ((flags & F_MONO) != 0u) { return mono(mat(23u, hd.rgb) * vec3<f32>(p[32], p[33], p[34]), hd); }
    let rgb = colour_steps(hd);
    if ((flags & F_VIEW) != 0u) { return shown(rgb, hd); }
    return encoded(fitted(rgb, hd));
}

fn pixel_wide(i: u32) -> vec3<f32> {
    let hd = head(i);
    let rgb = colour_steps(hd);
    if ((pu(5u) & F_VIEW) != 0u) { return shown_wide(rgb, hd); }
    return encoded_wide(fitted(rgb, hd));
}
