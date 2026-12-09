// The last pass of the Quattro high-ISO chain on the graphics card: the finished colour (`finish.wgsl` leaves it as
// rgb + detail per pixel) packed to three values per pixel and multiplied by the factor that turns the chain's values
// into counts (quattro.rs `full_counts`). The packed buffer is read back once and stays on the card for the Sigma
// output stage (`sigma_out_gpu::adopt`), which then needs no upload. The same single f32 product as the processor.
//
// `numbers`: [0] width  [1] height  [2] factor

@group(0) @binding(0) var<storage, read> numbers: array<f32>;
@group(0) @binding(1) var<storage, read> image: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> packed: array<f32>;

@compute @workgroup_size(16, 16)
fn pack(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = u32(numbers[0]);
    let h = u32(numbers[1]);
    if (id.x >= w || id.y >= h) {
        return;
    }
    let i = id.y * w + id.x;
    let p = image[i];
    let k = numbers[2];
    packed[3u * i] = p.x * k;
    packed[3u * i + 1u] = p.y * k;
    packed[3u * i + 2u] = p.z * k;
}
