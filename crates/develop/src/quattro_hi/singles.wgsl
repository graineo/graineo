// Single outliers of the top layer on the graphics card: the same decisions and values as
// `outliers::top_singles` (see there), one invocation per pixel. Decisions are taken on `source`; every pixel of
// `result` is written (pixels outside the decided area keep their value). `count[0]` counts the changed pixels.

struct Job {
    w: u32,
    h: u32,
    dim: f32,
    dark: f32,
    range: f32,
    top0: f32,
    top1: f32,
    top2: f32,
}

@group(0) @binding(0) var<storage, read> job: Job;
@group(0) @binding(1) var<storage, read> source: array<f32>;
@group(0) @binding(2) var<storage, read_write> result: array<f32>;
@group(0) @binding(3) var<storage, read_write> count: array<atomic<u32>>;

fn p(x: u32, y: u32) -> f32 {
    return source[y * job.w + x];
}

// third rank from the top (sign 1) or from the bottom (sign −1) of the 24 neighbours, seeded as `third_rank`
fn third_rank(v: ptr<function, array<f32, 24>>, sign: f32) -> f32 {
    let s0 = sign * (*v)[0];
    let s1 = sign * (*v)[1];
    let s2 = sign * (*v)[2];
    let most = max(max(s0, s1), s2);
    let least = min(min(s0, s1), s2);
    var between = 0.0;
    if (least < s2 && s2 <= most) {
        between = s2;
    } else if (least < s1 && s1 <= most) {
        between = s1;
    } else if (least < s0 && s0 <= most) {
        between = s0;
    }
    var r0 = most;
    var r1 = between;
    var r2 = least;
    for (var i = 3u; i < 24u; i++) {
        let x = sign * (*v)[i];
        if (x >= r0) {
            r2 = r1;
            r1 = r0;
            r0 = x;
        } else if (x > r1) {
            r2 = r1;
            r1 = x;
        } else {
            r2 = max(r2, x);
        }
    }
    return sign * r2;
}

// second smallest, repeated values counted singly (`smallest(…, 1)`)
fn second_smallest(v: ptr<function, array<f32, 24>>, sign: f32) -> f32 {
    var low0 = 3.4e38;
    var low1 = 3.4e38;
    var inf0 = true;
    var inf1 = true;
    for (var i = 0u; i < 24u; i++) {
        let x = sign * (*v)[i];
        if (inf1 || x < low1) {
            if (inf0 || x < low0) {
                low1 = low0;
                inf1 = inf0;
                low0 = x;
                inf0 = false;
            } else {
                low1 = x;
                inf1 = false;
            }
        }
    }
    return low1;
}

@compute @workgroup_size(16, 16)
fn singles(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = job.w;
    let h = job.h;
    let x = id.x;
    let y = id.y;
    if (x >= w || y >= h) {
        return;
    }
    let centre = p(x, y);
    let first = 3u;
    let last = w - 3u;
    if (y < 3u || y > h - 3u || x < first || x > last) {
        result[y * w + x] = centre;
        return;
    }
    let left = max(x - 1u, first);
    let right = min(x + 1u, last);
    var high = max(max(max(p(left, y - 1u), p(x, y - 1u)), max(p(right, y - 1u), p(x - 1u, y))), max(max(p(x + 1u, y), p(left, y + 1u)), max(p(x, y + 1u), p(right, y + 1u))));
    var low = min(min(min(p(left, y - 1u), p(x, y - 1u)), min(p(right, y - 1u), p(x - 1u, y))), min(min(p(x + 1u, y), p(left, y + 1u)), min(p(x, y + 1u), p(right, y + 1u))));
    let darkest = min(low, centre);
    var out = centre;
    var decided = false;
    if (darkest < job.dim) {
        var ranks = 3u;
        if (darkest >= job.dark) {
            ranks = 2u;
        }
        var skip = false;
        if (centre <= high && centre >= low && !(ranks == 3u && p(x - 2u, y - 2u) == p(x - 2u, y - 1u) && p(x - 2u, y - 1u) == p(x - 2u, y))) {
            var larger = 0u;
            var smaller = 0u;
            for (var ky = 0u; ky < 5u; ky++) {
                let yy = y - 2u + ky;
                for (var kx = 0u; kx < 5u; kx++) {
                    let xx = x - 2u + kx;
                    let v = p(xx, yy);
                    larger += select(0u, 1u, v > centre);
                    smaller += select(0u, 1u, v < centre);
                }
            }
            skip = larger >= ranks && smaller >= ranks;
        }
        if (skip) {
            decided = true;
        } else {
            var around: array<f32, 24>;
            var n = 0u;
            for (var kx = 0u; kx < 5u; kx++) {
                let xx = x - 2u + kx;
                for (var ky = 0u; ky < 5u; ky++) {
                    let yy = y - 2u + ky;
                    if (xx != x || yy != y) {
                        around[n] = p(xx, yy);
                        n++;
                    }
                }
            }
            var upper: f32;
            var lower: f32;
            if (darkest >= job.dark) {
                upper = -second_smallest(&around, -1.0);
                lower = second_smallest(&around, 1.0);
            } else {
                upper = third_rank(&around, 1.0);
                lower = third_rank(&around, -1.0);
            }
            high = min(high, upper);
            low = max(low, lower);
        }
    } else {
        high = min(high, job.range);
        low = max(low, -job.range);
    }
    if (!decided && (centre > high || centre < low)) {
        let bound = select(low, high, centre > high);
        let allowed = sqrt(max((job.top2 * bound) * centre + job.top1 * bound, 0.0) + job.top0);
        let lifted = select(centre, low, allowed < low - centre);
        out = select(lifted, high, allowed < lifted - high);
        if (out != centre) {
            atomicAdd(&count[0], 1u);
        }
    }
    result[y * w + x] = out;
}
