// the wide-gamut output: one thread per pair of pixels, three floats (as bits) per pixel
@compute @workgroup_size(256)
fn main_wide(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let pair = id.x + id.y * groups.x * 256u;
    let n = pu(0u) * pu(1u);
    for (var k = 0u; k < 2u; k++) {
        let i = pair * 2u + k;
        if (i >= n) { return; }
        let c = pixel_wide(i);
        dst[3u * i] = bitcast<u32>(c.x);
        dst[3u * i + 1u] = bitcast<u32>(c.y);
        dst[3u * i + 2u] = bitcast<u32>(c.z);
    }
}
