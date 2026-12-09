// The top layer after its single outliers, kept on the graphics card (step 1 → step 3): the 2 × 2 means of the grid
// cells, the highlight-pixel lattice (`lattice::fill_top`) and the spike clamp the reconstruction reads
// (`upscale::clamp_spikes`). The same values as on the processor, apart from the noise deviation of the clamp
// (f32 here, f64 there).

struct Job {
    // top layer `w × h`, grid `w / 2 × h / 2`
    w: u32,
    h: u32,
    // first lattice column and row, lattice spacing (grid cells), lattice columns and rows in the grid
    first_x: u32,
    first_y: u32,
    step_x: u32,
    step_y: u32,
    columns: u32,
    rows: u32,
    // noise model of the top layer (`TOP_MODEL`)
    model0: f32,
    model1: f32,
    model2: f32,
    pad: f32,
}

@group(0) @binding(0) var<storage, read> job: Job;
@group(0) @binding(1) var<storage, read> source: array<f32>;
@group(0) @binding(2) var<storage, read_write> result: array<f32>;

fn t(x: u32, y: u32) -> f32 {
    return source[y * job.w + x];
}

// mean of the four top-layer pixels of each grid cell (`result`: `w / 2 × h / 2`)
@compute @workgroup_size(16, 16)
fn means(@builtin(global_invocation_id) id: vec3<u32>) {
    let gw = job.w / 2u;
    if (id.x >= gw || id.y >= job.h / 2u) {
        return;
    }
    let x = 2u * id.x;
    let y = 2u * id.y;
    result[id.y * gw + id.x] = 0.25 * (((t(x, y) + t(x + 1u, y)) + t(x, y + 1u)) + t(x + 1u, y + 1u));
}

// mean of the values two pixels away along the row and the column that lie inside (`lattice::cross_mean`, d = 2)
fn cross_mean(x: u32, y: u32) -> f32 {
    var sum = 0.0;
    var n = 0u;
    if (x >= 2u) {
        sum += t(x - 2u, y);
        n++;
    }
    if (x + 2u < job.w) {
        sum += t(x + 2u, y);
        n++;
    }
    if (y >= 2u) {
        sum += t(x, y - 2u);
        n++;
    }
    if (y + 2u < job.h) {
        sum += t(x, y + 2u);
        n++;
    }
    return select(t(x, y), sum / f32(n), n > 0u);
}

// the four top-layer pixels of each lattice cell (one invocation per cell); `result` holds a copy of `source`
@compute @workgroup_size(16, 16)
fn lattice(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= job.columns || id.y >= job.rows) {
        return;
    }
    let x = 2u * (job.first_x + id.x * job.step_x);
    let y = 2u * (job.first_y + id.y * job.step_y);
    result[y * job.w + x] = cross_mean(x, y);
    result[y * job.w + x + 1u] = cross_mean(x + 1u, y);
    result[(y + 1u) * job.w + x] = cross_mean(x, y + 1u);
    result[(y + 1u) * job.w + x + 1u] = cross_mean(x + 1u, y + 1u);
}

fn top_sigma(v: f32) -> f32 {
    return sqrt(job.model2 * v * v + job.model1 * abs(v) + job.model0);
}

// spike clamp (`upscale::clamp_spikes`): decisions on `source`, the border stays
@compute @workgroup_size(16, 16)
fn clamp(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = job.w;
    let h = job.h;
    let x = id.x;
    let y = id.y;
    if (x >= w || y >= h) {
        return;
    }
    let v = t(x, y);
    if (x == 0u || y == 0u || x + 1u == w || y + 1u == h) {
        result[y * w + x] = v;
        return;
    }
    let above = t(x, y - 1u);
    let below = t(x, y + 1u);
    let left_high = max(max(t(x - 1u, y - 1u), t(x - 1u, y)), t(x - 1u, y + 1u));
    let right_high = max(max(t(x + 1u, y - 1u), t(x + 1u, y)), t(x + 1u, y + 1u));
    let left_low = min(min(t(x - 1u, y - 1u), t(x - 1u, y)), t(x - 1u, y + 1u));
    let right_low = min(min(t(x + 1u, y - 1u), t(x + 1u, y)), t(x + 1u, y + 1u));
    var out = v;
    if (v >= above && v >= below && v > left_high && v > right_high) {
        let nearest = max(max(max(above, below), left_high), right_high);
        if (top_sigma(v) < v - nearest) {
            out = nearest;
        }
    } else if (v <= above && v <= below && v < left_low && v < right_low) {
        let nearest = min(min(min(above, below), left_low), right_low);
        if (top_sigma(v) < nearest - v) {
            out = nearest;
        }
    }
    result[y * w + x] = out;
}
