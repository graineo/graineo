// graineo: weighted sum of one or two Gaussians with their own sigma per channel, vertical pass.
//
// The halation and the DIR couplers add several Gaussians of the same picture, most of them for one channel only; each
// used to be a blur of all three channels followed by an addition. Here one pair of passes computes the sum:
// H writes one picture per Gaussian, V blurs each and adds them (the weights are part of the V kernels).
// Same taps, same reflection at the borders as gaussian_blur_{h,v}.wgsl.

struct Params {
    width: u32,
    height: u32,
    n: u32,
    add: u32,                      // V: 1 = add to the output, 0 = overwrite it
    parts: array<vec4<u32>, 2>,    // per Gaussian: radius, first tap in `taps`
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> taps: array<vec4<f32>>;   // .xyz = weight per channel
@group(0) @binding(2) var<storage, read> in0: array<f32>;
@group(0) @binding(3) var<storage, read> in1: array<f32>;
@group(0) @binding(4) var<storage, read_write> output: array<f32>;

fn reflect_index(i: i32, n: i32) -> u32 {
    let period = 2i * n;
    var j = i % period;
    if j < 0i { j += period; }
    if j >= n { j = period - 1i - j; }
    return u32(j);
}

fn part0(x: u32, y: u32) -> vec3<f32> {
    let r = params.parts[0].x;
    let first = params.parts[0].y;
    var sum = vec3<f32>(0.0);
    if y >= r && y + r < params.height {
        var i = ((y - r) * params.width + x) * 3u;
        for (var t = 0u; t <= 2u * r; t++) {
            sum += taps[first + t].xyz * vec3<f32>(in0[i], in0[i + 1u], in0[i + 2u]);
            i += params.width * 3u;
        }
        return sum;
    }
    for (var t = 0u; t <= 2u * r; t++) {
        let i = (reflect_index(i32(y + t) - i32(r), i32(params.height)) * params.width + x) * 3u;
        sum += taps[first + t].xyz * vec3<f32>(in0[i], in0[i + 1u], in0[i + 2u]);
    }
    return sum;
}

fn part1(x: u32, y: u32) -> vec3<f32> {
    let r = params.parts[1].x;
    let first = params.parts[1].y;
    var sum = vec3<f32>(0.0);
    if y >= r && y + r < params.height {
        var i = ((y - r) * params.width + x) * 3u;
        for (var t = 0u; t <= 2u * r; t++) {
            sum += taps[first + t].xyz * vec3<f32>(in1[i], in1[i + 1u], in1[i + 2u]);
            i += params.width * 3u;
        }
        return sum;
    }
    for (var t = 0u; t <= 2u * r; t++) {
        let i = (reflect_index(i32(y + t) - i32(r), i32(params.height)) * params.width + x) * 3u;
        sum += taps[first + t].xyz * vec3<f32>(in1[i], in1[i + 1u], in1[i + 2u]);
    }
    return sum;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= params.width || gid.y >= params.height { return; }
    let o = (gid.y * params.width + gid.x) * 3u;
    var v = part0(gid.x, gid.y);
    if params.n > 1u { v += part1(gid.x, gid.y); }
    if params.add != 0u { v += vec3<f32>(output[o], output[o + 1u], output[o + 2u]); }
    output[o] = v.x;
    output[o + 1u] = v.y;
    output[o + 2u] = v.z;
}
