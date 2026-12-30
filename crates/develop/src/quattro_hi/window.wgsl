// Largest window radius any job may ask for (the chain uses 5 and 12).
const MAX_RADIUS: u32 = 1024u;

// Range filter of the Quattro high-ISO chain on the graphics card: one invocation per grid cell, the same
// arithmetic as the processor path (grid_denoise.rs).

struct Job {
    width: u32,
    height: u32,
    radius: u32,
    // first row of this job: the image is computed in bands of rows (separate submits)
    first_row: u32,
}

@group(0) @binding(0) var<storage, read> job: Job;
// the image the window runs over, three values per cell
@group(0) @binding(1) var<storage, read> image: array<f32>;
// per cell: the factors that turn squared layer differences into steps of the weight curve
@group(0) @binding(2) var<storage, read> centre_data: array<f32>;
@group(0) @binding(3) var<storage, read> curve: array<f32>;
@group(0) @binding(4) var<storage, read_write> result: array<f32>;

fn cell(x: i32, y: i32) -> vec3<f32> {
    let cx = u32(clamp(x, 0, i32(job.width) - 1));
    let cy = u32(clamp(y, 0, i32(job.height) - 1));
    let at = 3u * (cy * job.width + cx);
    return vec3<f32>(image[at], image[at + 1u], image[at + 2u]);
}

// Range filter: weighted mean of the window, the weight looked up by the squared distance to the centre in steps
// of the weight curve.
@compute @workgroup_size(16, 16)
fn range_mean(@builtin(global_invocation_id) gid: vec3<u32>) {
    let id = vec3<u32>(gid.x, gid.y + job.first_row, gid.z);
    if (id.x >= job.width || id.y >= job.height) {
        return;
    }
    let here = 3u * (id.y * job.width + id.x);
    let centre = vec3<f32>(image[here], image[here + 1u], image[here + 2u]);
    let factor = vec3<f32>(centre_data[here], centre_data[here + 1u], centre_data[here + 2u]);
    // bounded so that every window loop ends whatever the job says (shader without loop counters)
    let r = i32(min(job.radius, MAX_RADIUS));
    var total = 0.0;
    var sum = vec3<f32>(0.0);
    for (var dy = -r; dy <= r; dy++) {
        for (var dx = -r; dx <= r; dx++) {
            let n = cell(i32(id.x) + dx, i32(id.y) + dy);
            let d = n - centre;
            let step = ((d.z * d.z * factor.z + d.y * d.y * factor.y) + d.x * d.x * factor.x) + 0.5;
            if (step < f32(arrayLength(&curve))) {
                let weight = curve[u32(step)];
                total += weight;
                sum += weight * n;
            }
        }
    }
    var mean = centre;
    if (total > 0.0) {
        mean = sum / total;
    }
    result[here] = mean.x;
    result[here + 1u] = mean.y;
    result[here + 2u] = mean.z;
}

// Range filter of the first noise reduction stage below the high-ISO chain (quattro_noise.rs, region_filter):
// weighted mean of the window, the weight exp(−k·D) of the noise-normalised squared distance D to the centre,
// weights with D beyond the limit dropped. `centre_data` holds the inverse noise variances per cell, `curve` the
// two numbers −k and the limit of D. Visually the same as the processor path, not bit for bit (exponential of the
// card, other rounding of the sums).
@compute @workgroup_size(16, 16)
fn region_mean(@builtin(global_invocation_id) gid: vec3<u32>) {
    let id = vec3<u32>(gid.x, gid.y + job.first_row, gid.z);
    if (id.x >= job.width || id.y >= job.height) {
        return;
    }
    let here = 3u * (id.y * job.width + id.x);
    let centre = vec3<f32>(image[here], image[here + 1u], image[here + 2u]);
    let inv = vec3<f32>(centre_data[here], centre_data[here + 1u], centre_data[here + 2u]);
    let neg_k = curve[0];
    let d_max = curve[1];
    // bounded so that every window loop ends whatever the job says (shader without loop counters)
    let r = i32(min(job.radius, MAX_RADIUS));
    var total = 0.0;
    var sum = vec3<f32>(0.0);
    for (var dy = -r; dy <= r; dy++) {
        for (var dx = -r; dx <= r; dx++) {
            let n = cell(i32(id.x) + dx, i32(id.y) + dy);
            let d3 = n - centre;
            let d = d3.x * d3.x * inv.x + d3.y * d3.y * inv.y + d3.z * d3.z * inv.z;
            if (d <= d_max) {
                let weight = exp(neg_k * d);
                total += weight;
                sum += weight * n;
            }
        }
    }
    var mean = centre;
    if (total > 0.0) {
        mean = sum / total;
    }
    result[here] = mean.x;
    result[here + 1u] = mean.y;
    result[here + 2u] = mean.z;
}

// Edge map of the first stage (`grid_denoise::edge_map`): per cell the number of window cells beyond the centre's
// limits (`centre_data`, squared differences) in any layer, −1 on the border. Written to the first of the three
// values per cell; the processor turns the counts into the map (the same division as its own path).
@compute @workgroup_size(16, 16)
fn edge_map(@builtin(global_invocation_id) gid: vec3<u32>) {
    let id = vec3<u32>(gid.x, gid.y + job.first_row, gid.z);
    let w = job.width;
    let h = job.height;
    if (id.x >= w || id.y >= h) {
        return;
    }
    let r = min(job.radius, MAX_RADIUS);
    let here = 3u * (id.y * w + id.x);
    var m = -1.0;
    if (w >= 2u * r + 3u && h >= 2u * r + 1u && id.y >= r && id.y + r <= h && id.x >= r && id.x < w - r - 1u) {
        let centre = vec3<f32>(image[here], image[here + 1u], image[here + 2u]);
        let limit = vec3<f32>(centre_data[here], centre_data[here + 1u], centre_data[here + 2u]);
        var beyond = 0u;
        let last = min(id.y + r, h - 1u);
        for (var yy = id.y - r; yy <= last; yy++) {
            for (var kx = 0u; kx < 2u * r + 1u; kx++) {
                let xx = id.x - r + kx;
                let at = 3u * (yy * w + xx);
                let d = vec3<f32>(image[at], image[at + 1u], image[at + 2u]) - centre;
                let out = (d * d) > limit;
                beyond += select(0u, 1u, out.x || out.y || out.z);
            }
        }
        m = f32(beyond);
    }
    result[here] = m;
    result[here + 1u] = 0.0;
    result[here + 2u] = 0.0;
}
