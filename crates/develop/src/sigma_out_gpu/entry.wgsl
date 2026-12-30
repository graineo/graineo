// one thread per pair of pixels: six values, three words
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let pair = id.x + id.y * groups.x * 256u;
    let n = pu(0u) * pu(1u);
    let i = pair * 2u;
    if (i >= n) { return; }
    let a = pixel(i);
    var b = vec3<u32>(0u);
    if (i + 1u < n) { b = pixel(i + 1u); }
    dst[pair * 3u] = a.x | (a.y << 16u);
    dst[pair * 3u + 1u] = a.z | (b.x << 16u);
    if (i + 1u < n) { dst[pair * 3u + 2u] = b.y | (b.z << 16u); }
}
