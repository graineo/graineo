//! All frames of a stack at once: every frame was compared with several others, near and further away; the motions that
//! fit all of these comparisons best, and change evenly with the focus, are the result. Errors of single steps do not
//! add up along the stack that way, and a comparison that went astray is outvoted.
//!
//! Least squares over all frames (iteratively reweighted). The unknowns are the seven parameters of every frame
//! ([`Breathing::parameters`]); a comparison only ties frames at most [`FAR`] apart, so the equations stay a narrow band.

use crate::geometry::{Breathing, FREE};
use crate::tie::Tie;

/// Frames compared lie at most this many apart.
pub const FAR: usize = 8;
/// How far apart the frames compared lie.
pub const APART: [usize; 4] = [1, 2, 4, FAR];

/// What a comparison counts of what it claims: neighbours share their errors, so the pictures promise too much.
const TRUST: f64 = 0.01;
/// Beyond this deviation (standard deviations) a comparison loses its say.
const LIMIT: f64 = 2.0;
/// Scale and radial term follow the focus: the bend of their course over the whole stack, for a stack of any length.
/// Stretch, shear and radial term themselves are small.
const SCALE_BEND: f64 = 0.2;
const RADIAL_BEND: f64 = 0.02;
const SKEW: f64 = 1e-3;
const RADIAL: f64 = 3e-3;
/// Shift and rotation: a tripod hardly moves, a hand does. The step expected is this many times the median one of the
/// stack, and no less than [`STILL`]; a knock costs in proportion to its size and stays when the pictures show it.
const HABIT: f64 = 1.5;
const STILL: f64 = 1e-4;
const ROUNDS: usize = 15;

/// The motion of every frame. `start`: the chain the comparisons began from.
pub fn settle(start: &[Breathing], reference: usize, ties: &[Tie]) -> Vec<Breathing> {
    let n = start.len();
    let p0: Vec<[f64; FREE]> = start.iter().map(|m| m.parameters()).collect();
    let mut p = p0.clone();
    let whole = (n * n) as f64;
    // (parameter, what is expected of it, from where it costs in proportion)
    let bends = [(2, SCALE_BEND / whole), (6, RADIAL_BEND / whole)];
    let zeros = [(4, SKEW), (5, SKEW), (6, RADIAL)];
    let habits = [habit(&p0, ties, &[0, 1]).map(|b| (0, b)), habit(&p0, ties, &[0, 1]).map(|b| (1, b)), habit(&p0, ties, &[3]).map(|b| (3, b))];
    for _ in 0..ROUNDS {
        let mut eq = Banded::new(n * FREE, (FAR + 1) * FREE);
        for t in ties {
            let m = t.bond.m.parameters();
            let e: [f64; FREE] = std::array::from_fn(|q| p[t.j][q] - p[t.i][q] - (m[q] - p0[t.i][q]));
            let f = &t.bond.firm;
            let pull: [f64; FREE] = std::array::from_fn(|u| (0..FREE).map(|v| f[u][v] * e[v]).sum());
            let chi: f64 = TRUST * (0..FREE).map(|u| e[u] * pull[u]).sum::<f64>();
            let w = TRUST / (1.0 + chi / (LIMIT * LIMIT));
            for u in 0..FREE {
                for (k, sign) in [(t.i, -1.0), (t.j, 1.0)] {
                    eq.pull(k * FREE + u, sign * w * pull[u]);
                    for (l, other) in [(t.i, -1.0), (t.j, 1.0)] {
                        for v in 0..FREE {
                            eq.add(k * FREE + u, l * FREE + v, sign * other * w * f[u][v]);
                        }
                    }
                }
            }
        }
        for i in 1..n.saturating_sub(1) {
            for (q, b) in bends {
                eq.expect(&p, q, &[(i - 1, 1.0), (i, -2.0), (i + 1, 1.0)], b, 2.0);
            }
        }
        for i in 1..n {
            for (q, b) in habits.iter().flatten() {
                eq.expect(&p, *q, &[(i - 1, -1.0), (i, 1.0)], *b, 1.0);
            }
        }
        for i in 0..n {
            for (q, b) in zeros {
                eq.expect(&p, q, &[(i, 1.0)], b, f64::INFINITY);
            }
            for q in 0..FREE {
                // the reference stays where it is
                eq.add(i * FREE + q, i * FREE + q, if i == reference { 1e18 } else { 1e-6 });
            }
        }
        let d = eq.solve();
        let mut most = 0f64;
        for i in (0..n).filter(|i| *i != reference) {
            for q in 0..FREE {
                p[i][q] -= d[i * FREE + q];
                most = most.max(d[i * FREE + q].abs());
            }
        }
        if most < 1e-7 {
            break;
        }
    }
    p.iter().map(Breathing::of_parameters).collect()
}

/// How much the parameters `qs` usually change from one frame to the next; `None`: no neighbours were compared.
fn habit(p0: &[[f64; FREE]], ties: &[Tie], qs: &[usize]) -> Option<f64> {
    let next = ties.iter().filter(|t| t.i.abs_diff(t.j) == 1);
    let mut steps: Vec<f64> = next.flat_map(|t| qs.iter().map(|&q| (t.bond.m.parameters()[q] - p0[t.i][q]).abs())).collect();
    steps.sort_by(f64::total_cmp);
    steps.get(steps.len() / 2).map(|s| (HABIT * s).max(STILL))
}

/// Symmetric positive definite equations whose matrix is empty away from the diagonal.
struct Banded {
    n: usize,
    /// entries per row, up to the diagonal
    band: usize,
    a: Vec<f64>,
    b: Vec<f64>,
}

impl Banded {
    fn new(n: usize, band: usize) -> Banded {
        Banded { n, band, a: vec![0.0; n * band], b: vec![0.0; n] }
    }

    /// Entry (r, c), where c ≤ r; the other half is the same and left out.
    fn add(&mut self, r: usize, c: usize, v: f64) {
        if c <= r {
            self.a[r * self.band + self.band - 1 - (r - c)] += v;
        }
    }

    fn pull(&mut self, r: usize, v: f64) {
        self.b[r] += v;
    }

    /// The sum of `terms` (frame, factor) of parameter `q` should be 0, give or take `b`; from `far` times that on it
    /// costs in proportion only.
    fn expect(&mut self, p: &[[f64; FREE]], q: usize, terms: &[(usize, f64)], b: f64, far: f64) {
        let e: f64 = terms.iter().map(|(i, x)| x * p[*i][q]).sum();
        let w = 1.0 / (b * b * (e.abs() / b / far).max(1.0));
        for (i, x) in terms {
            self.pull(i * FREE + q, w * x * e);
            terms.iter().for_each(|(j, y)| self.add(i * FREE + q, j * FREE + q, w * x * y));
        }
    }

    fn solve(mut self) -> Vec<f64> {
        let (n, m) = (self.n, self.band);
        let at = |r: usize, c: usize| r * m + m - 1 - (r - c);
        // Cholesky
        for r in 0..n {
            let first = (r + 1).saturating_sub(m);
            for c in first..=r {
                let from = first.max((c + 1).saturating_sub(m));
                let s: f64 = (from..c).map(|k| self.a[at(r, k)] * self.a[at(c, k)]).sum();
                let v = self.a[at(r, c)] - s;
                self.a[at(r, c)] = if c == r { v.max(1e-30).sqrt() } else { v / self.a[at(c, c)] };
            }
        }
        for r in 0..n {
            let s: f64 = ((r + 1).saturating_sub(m)..r).map(|k| self.a[at(r, k)] * self.b[k]).sum();
            self.b[r] = (self.b[r] - s) / self.a[at(r, r)];
        }
        for r in (0..n).rev() {
            let s: f64 = (r + 1..(r + m).min(n)).map(|k| self.a[at(k, r)] * self.b[k]).sum();
            self.b[r] = (self.b[r] - s) / self.a[at(r, r)];
        }
        self.b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tie::Bond;

    /// Every step claims a little too much and one is wildly wrong; the far comparisons know better. The knock stays.
    #[test]
    fn far_comparisons_stop_the_drift() {
        let n = 60;
        let truth: Vec<[f64; FREE]> = (0..n)
            .map(|i| [if i >= 45 { 0.004 } else { 0.0 }, 0.0, -0.001 * (i as f64 - 30.0), 0.0, 0.0, 0.0, 0.0])
            .collect();
        let step = |i: usize, a: usize| -> [f64; FREE] {
            let mut d: [f64; FREE] = std::array::from_fn(|q| truth[i + a][q] - truth[i][q]);
            d[2] += 2e-4;
            d[1] += if (i, a) == (20, 1) { 0.02 } else { 0.0 };
            d
        };
        // the chain goes outwards from the reference and adds up every step
        let mut chain = vec![[0f64; FREE]; n];
        for i in 31..n {
            chain[i] = std::array::from_fn(|q| chain[i - 1][q] + step(i - 1, 1)[q]);
        }
        for i in (0..30).rev() {
            chain[i] = std::array::from_fn(|q| chain[i + 1][q] - step(i, 1)[q]);
        }
        let start: Vec<Breathing> = chain.iter().map(Breathing::of_parameters).collect();
        let mut ties = Vec::new();
        for i in 0..n {
            for a in APART.into_iter().filter(|a| i + a < n) {
                let d = step(i, a);
                let firm = std::array::from_fn(|p| std::array::from_fn(|q| if p == q { 1e10 } else { 0.0 }));
                ties.push(Tie { i, j: i + a, bond: Bond { m: Breathing::of_parameters(&std::array::from_fn(|q| chain[i][q] + d[q])), firm } });
            }
        }
        let m = settle(&start, 30, &ties);
        assert_eq!(m[30], Breathing::default());
        for (i, (m, t)) in m.iter().zip(&truth).enumerate() {
            let p = m.parameters();
            // the chain alone is 30 × 2e-4 off
            assert!((p[2] - t[2]).abs() < 3e-3, "{i}: scale {} {}", p[2], t[2]);
            assert!((p[0] - t[0]).abs() < 3e-4 && p[1].abs() < 3e-4, "{i}: shift {p:?}");
        }
    }
}
