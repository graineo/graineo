// Fine correction of a Quattro colour mode by hue (quattro_color.rs `Axes::apply`), shared by the kernels that need it.
// Each declares `axis(i)`: 0 … 20 hue shifts, 21 … 41 saturation factors, 42 … 50 the way back to RGB (`Axes::numbers`).
fn hue_axes(p: vec3<f32>) -> vec3<f32> {
    let cb = (-43.0 / 256.0) * p.x + (-85.0 / 256.0) * p.y + (128.0 / 256.0) * p.z;
    let cr = (128.0 / 256.0) * p.x + (-107.0 / 256.0) * p.y + (-21.0 / 256.0) * p.z;
    if (cb == 0.0 && cr == 0.0) {
        return p;
    }
    var deg = degrees(atan2(cr, cb));
    deg = deg - 360.0 * floor(deg / 360.0);
    let i = min(u32(deg / 18.0), 19u);
    let t = (deg - 18.0 * f32(i)) / 18.0;
    let shift = axis(i) + t * (axis(1u + i) - axis(i));
    let sat = axis(21u + i) + t * (axis(22u + i) - axis(21u + i));
    let sn = sin(radians(shift));
    let cs = cos(radians(shift));
    let dcb = sat * (cs * cb - sn * cr) - cb;
    let dcr = sat * (sn * cb + cs * cr) - cr;
    // no loop with `q[k] = …`: the Direct3D shader compiler (FXC) cannot write to a changing component and unrolls every loop
    // around it (Direct3D 12 card, 1.12.3-test.12: the wide kernel of the fast preview was refused)
    return p + vec3<f32>(axis(43u) * dcb + axis(44u) * dcr, axis(46u) * dcb + axis(47u) * dcr, axis(49u) * dcb + axis(50u) * dcr);
}
