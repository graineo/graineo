//! Solvers of the discrete Poisson equation of the healing: unknowns are the active pixels of the mask, each row
//! `4 d_i − Σ d_j = b_i` over the active 4-neighbours (inactive neighbours are the Dirichlet boundary, folded into `b`).
//! Two interchangeable solvers behind [`solve`]:
//!
//! - [`Solver::Multigrid`] (default): conjugate gradients preconditioned with one geometric multigrid V-cycle.
//!   The iterations stay nearly constant with the size of the spot (≈ 10–20), where plain CG needs O(radius).
//! - [`Solver::ConjugateGradient`]: plain CG without preconditioning, the reference of 1.9.2 and earlier.
//!
//! Both stop at the same criterion (relative residual `‖b − A d‖ / ‖b‖ ≤ tolerance`), so their results agree within
//! the solver accuracy, not bit for bit. Own implementation; no third-party code adopted.
//!
//! The multigrid hierarchy lives on the bounding box of the mask: a coarse cell covers 2 × 2 cells and is active if
//! one of them is. Prolongation is piecewise constant `P`, restriction `Pᵀ`, the coarse operator the Galerkin product
//! `Pᵀ A P` (exact for the irregular boundary of a brush mask, always 5-point). Piecewise-constant transfer makes the
//! coarse correction too weak by about a factor of two, so it is scaled by [`COARSE_WEIGHT`]; smoothing is one
//! symmetric Gauss–Seidel sweep (forward before, backward after the coarse correction), the coarsest level is solved
//! exactly (Cholesky). The V-cycle is thereby a fixed symmetric positive definite operator, as CG requires.
use rayon::prelude::*;

/// Which solver [`crate::compute`] uses for the healing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Solver {
    /// Conjugate gradients with a multigrid V-cycle as preconditioner.
    #[default]
    Multigrid,
    /// Plain conjugate gradients (reference of 1.9.2).
    ConjugateGradient,
}

const NONE: u32 = u32::MAX;
/// Scale of the coarse-grid correction (piecewise-constant transfer, see the module documentation). Measured
/// (`coarse_weight_sweep`, disc r 150 + brush stroke 900 × 50): iterations 66 at 1.0, 41 at 1.4, 36 at 1.6, 35 at 1.8/1.9.
const COARSE_WEIGHT: f64 = 1.8;
/// Unknowns of the coarsest level, solved exactly.
const COARSEST: usize = 256;

/// The system of one healing: active cells on a `width × height` grid.
#[derive(Clone)]
pub struct System {
    /// grid index (`y * width + x`) of each unknown
    pub cells: Vec<usize>,
    pub width: usize,
    pub height: usize,
}

/// One level: unknowns, their 4 neighbours (`NONE` = boundary), the coupling to them and the diagonal.
struct Level {
    width: usize,
    height: usize,
    cells: Vec<usize>,
    neighbors: Vec<[u32; 4]>,
    coupling: Vec<[f64; 4]>,
    diagonal: Vec<f64>,
    /// coarse unknown of each unknown (empty on the coarsest level)
    parent: Vec<u32>,
}

impl Level {
    fn fine(s: &System) -> Level {
        let mut map = vec![NONE; s.width * s.height];
        for (k, &c) in s.cells.iter().enumerate() {
            map[c] = k as u32;
        }
        let neighbors = s.cells.iter().map(|&c| grid_neighbors(&map, c, s.width, s.height)).collect::<Vec<_>>();
        let coupling = neighbors.iter().map(|nb| nb.map(|j| if j == NONE { 0.0 } else { -1.0 })).collect();
        Level { width: s.width, height: s.height, cells: s.cells.clone(), neighbors, coupling, diagonal: vec![4.0; s.cells.len()], parent: Vec::new() }
    }

    /// The Galerkin coarse level `Pᵀ A P` of 2 × 2 aggregates; sets `self.parent`.
    fn coarsen(&mut self) -> Level {
        let (cw, ch) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut map = vec![NONE; cw * ch];
        let mut cells = Vec::new();
        self.parent = self
            .cells
            .iter()
            .map(|&c| {
                let g = (c / self.width / 2) * cw + (c % self.width) / 2;
                if map[g] == NONE {
                    map[g] = cells.len() as u32;
                    cells.push(g);
                }
                map[g]
            })
            .collect();
        let neighbors: Vec<[u32; 4]> = cells.iter().map(|&c| grid_neighbors(&map, c, cw, ch)).collect();
        let mut coupling = vec![[0.0f64; 4]; cells.len()];
        let mut diagonal = vec![0.0f64; cells.len()];
        for i in 0..self.cells.len() {
            let pi = self.parent[i] as usize;
            diagonal[pi] += self.diagonal[i];
            for d in 0..4 {
                let j = self.neighbors[i][d];
                if j == NONE {
                    continue;
                }
                let pj = self.parent[j as usize];
                if pj as usize == pi {
                    diagonal[pi] += self.coupling[i][d];
                } else {
                    // the neighbour in direction d of a fine cell lies in the coarse neighbour in the same direction
                    debug_assert_eq!(neighbors[pi][d], pj);
                    coupling[pi][d] += self.coupling[i][d];
                }
            }
        }
        Level { width: cw, height: ch, cells, neighbors, coupling, diagonal, parent: Vec::new() }
    }

    fn len(&self) -> usize {
        self.cells.len()
    }

    fn row(&self, i: usize, x: &[f64]) -> f64 {
        let mut s = 0.0;
        for d in 0..4 {
            let j = self.neighbors[i][d];
            if j != NONE {
                s += self.coupling[i][d] * x[j as usize];
            }
        }
        s
    }

    fn multiply(&self, x: &[f64], out: &mut [f64]) {
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.diagonal[i] * x[i] + self.row(i, x);
        }
    }

    fn gauss_seidel(&self, x: &mut [f64], b: &[f64], forward: bool) {
        let mut step = |i: usize| {
            let r = b[i] - self.row(i, x);
            x[i] = r / self.diagonal[i];
        };
        if forward {
            (0..self.len()).for_each(&mut step);
        } else {
            (0..self.len()).rev().for_each(&mut step);
        }
    }
}

/// Neighbours left, right, up, down of grid cell `c` in `map` (`NONE` outside or inactive). The order matters:
/// [`Level::coarsen`] relies on direction d of a cell and of its aggregate being the same.
fn grid_neighbors(map: &[u32], c: usize, w: usize, h: usize) -> [u32; 4] {
    let (x, y) = (c % w, c / w);
    [
        if x > 0 { map[c - 1] } else { NONE },
        if x + 1 < w { map[c + 1] } else { NONE },
        if y > 0 { map[c - w] } else { NONE },
        if y + 1 < h { map[c + w] } else { NONE },
    ]
}

/// The multigrid hierarchy of one system: levels fine → coarse, and the Cholesky factor of the coarsest.
pub struct Hierarchy {
    levels: Vec<Level>,
    /// lower triangle, row-major, of the coarsest level
    cholesky: Vec<f64>,
    /// scale of the coarse correction ([`COARSE_WEIGHT`])
    weight: f64,
}

impl Hierarchy {
    pub fn new(s: &System) -> Hierarchy {
        Self::with_weight(s, COARSE_WEIGHT)
    }

    fn with_weight(s: &System, weight: f64) -> Hierarchy {
        let mut levels = vec![Level::fine(s)];
        while levels.last().is_some_and(|l| l.len() > COARSEST && (l.width > 1 || l.height > 1)) {
            let coarse = levels.last_mut().map(Level::coarsen).unwrap_or_else(|| unreachable!());
            levels.push(coarse);
        }
        let last = levels.last().unwrap_or_else(|| unreachable!());
        let cholesky = cholesky(last);
        Hierarchy { levels, cholesky, weight }
    }

    /// z = M⁻¹ r, one V-cycle from level `l` with zero start.
    fn cycle(&self, l: usize, r: &[f64], z: &mut [f64]) {
        let level = &self.levels[l];
        if l + 1 == self.levels.len() {
            cholesky_solve(&self.cholesky, level.len(), r, z);
            return;
        }
        z.fill(0.0);
        level.gauss_seidel(z, r, true);
        let mut az = vec![0.0; level.len()];
        level.multiply(z, &mut az);
        let coarse = &self.levels[l + 1];
        let mut rc = vec![0.0; coarse.len()];
        for i in 0..level.len() {
            rc[level.parent[i] as usize] += r[i] - az[i];
        }
        let mut zc = vec![0.0; coarse.len()];
        self.cycle(l + 1, &rc, &mut zc);
        for i in 0..level.len() {
            z[i] += self.weight * zc[level.parent[i] as usize];
        }
        level.gauss_seidel(z, r, false);
    }
}

fn cholesky(l: &Level) -> Vec<f64> {
    let n = l.len();
    let mut a = vec![0.0; n * n];
    for i in 0..n {
        a[i * n + i] = l.diagonal[i];
        for d in 0..4 {
            let j = l.neighbors[i][d];
            if j != NONE {
                a[i * n + j as usize] += l.coupling[i][d];
            }
        }
    }
    for j in 0..n {
        let mut d = a[j * n + j];
        for k in 0..j {
            d -= a[j * n + k] * a[j * n + k];
        }
        // the operator is positive definite (every component touches the Dirichlet boundary)
        let d = d.max(f64::MIN_POSITIVE).sqrt();
        a[j * n + j] = d;
        for i in j + 1..n {
            let mut s = a[i * n + j];
            for k in 0..j {
                s -= a[i * n + k] * a[j * n + k];
            }
            a[i * n + j] = s / d;
        }
    }
    a
}

fn cholesky_solve(f: &[f64], n: usize, b: &[f64], x: &mut [f64]) {
    for i in 0..n {
        let mut s = b[i];
        for k in 0..i {
            s -= f[i * n + k] * x[k];
        }
        x[i] = s / f[i * n + i];
    }
    for i in (0..n).rev() {
        let mut s = x[i];
        for k in i + 1..n {
            s -= f[k * n + i] * x[k];
        }
        x[i] = s / f[i * n + i];
    }
}

/// Result of one solve: solution, iterations, relative residual `‖b − A d‖ / ‖b‖` (computed anew at the end).
pub struct Solution {
    pub x: Vec<f64>,
    pub iterations: usize,
    pub residual: f64,
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Solve the system for each right-hand side (the colour channels, in parallel) with `solver`.
pub fn solve(system: &System, rhs: &[Vec<f64>], solver: Solver, max_iterations: usize, tolerance: f64) -> Vec<Solution> {
    let fine = Level::fine(system);
    match solver {
        Solver::ConjugateGradient => rhs.par_iter().map(|b| cg(&fine, b, None, max_iterations, tolerance)).collect(),
        Solver::Multigrid => {
            let h = Hierarchy::new(system);
            rhs.par_iter().map(|b| cg(&fine, b, Some(&h), max_iterations, tolerance)).collect()
        }
    }
}

/// (Preconditioned) conjugate gradients from zero.
fn cg(a: &Level, b: &[f64], m: Option<&Hierarchy>, max_iterations: usize, tolerance: f64) -> Solution {
    let n = b.len();
    let mut x = vec![0.0; n];
    let initial = dot(b, b);
    if initial == 0.0 {
        return Solution { x, iterations: 0, residual: 0.0 };
    }
    let precondition = |r: &[f64], z: &mut [f64]| match m {
        Some(h) => h.cycle(0, r, z),
        None => z.copy_from_slice(r),
    };
    let mut r = b.to_vec();
    let mut z = vec![0.0; n];
    precondition(&r, &mut z);
    let mut p = z.clone();
    let mut rz = dot(&r, &z);
    let mut ap = vec![0.0; n];
    let mut iterations = 0;
    while iterations < max_iterations {
        iterations += 1;
        a.multiply(&p, &mut ap);
        let pap = dot(&p, &ap);
        if !(pap > 0.0) {
            break;
        }
        let alpha = rz / pap;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
        }
        if (dot(&r, &r) / initial).sqrt() <= tolerance {
            break;
        }
        precondition(&r, &mut z);
        let next = dot(&r, &z);
        let beta = next / rz;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
        rz = next;
    }
    // the residual of the result itself (the recursive one drifts by rounding)
    a.multiply(&x, &mut ap);
    let actual: f64 = b.iter().zip(&ap).map(|(b, ax)| (b - ax).powi(2)).sum();
    Solution { x, iterations, residual: (actual / initial).sqrt() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disc(r: f64) -> System {
        let s = (2.0 * r).ceil() as usize + 3;
        let c = s as f64 / 2.0;
        let cells = (0..s * s).filter(|&i| ((i % s) as f64 + 0.5 - c).hypot((i / s) as f64 + 0.5 - c) < r).collect();
        System { cells, width: s, height: s }
    }

    fn rhs(s: &System) -> Vec<f64> {
        // boundary values of a smooth function: only cells next to the boundary get a value
        (0..s.cells.len()).map(|k| ((s.cells[k] % s.width) as f64 * 0.1).sin() + 0.3).collect()
    }

    #[test]
    fn known_system() {
        // two cells side by side: [4 -1; -1 4] [1, 2] = [2, 7]
        let s = System { cells: vec![0, 1], width: 2, height: 1 };
        for solver in [Solver::Multigrid, Solver::ConjugateGradient] {
            let out = solve(&s, &[vec![2.0, 7.0]], solver, 100, 1e-12);
            assert!((out[0].x[0] - 1.0).abs() < 1e-12 && (out[0].x[1] - 2.0).abs() < 1e-12);
            assert!(out[0].residual < 1e-12);
        }
    }

    #[test]
    fn multigrid_iterations_stay_flat_and_agree_with_cg() {
        let mut its = Vec::new();
        for r in [10.0, 40.0, 120.0] {
            let s = disc(r);
            let b = rhs(&s);
            let mg = &solve(&s, &[b.clone()], Solver::Multigrid, 1000, 1e-7)[0];
            let cg = &solve(&s, &[b], Solver::ConjugateGradient, 5000, 1e-7)[0];
            assert!(mg.residual <= 1e-7 && cg.residual <= 1e-7, "r {r}: {} {}", mg.residual, cg.residual);
            let scale = cg.x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let diff = mg.x.iter().zip(&cg.x).fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
            assert!(diff <= 1e-5 * scale, "r {r}: difference {diff} of {scale}");
            its.push((mg.iterations, cg.iterations));
        }
        eprintln!("iterations multigrid/cg: {its:?}");
        assert!(its[2].0 <= its[0].0 + 8, "{its:?}");
        assert!(its[2].0 * 5 < its[2].1, "{its:?}");
    }

    /// The choice of [`COARSE_WEIGHT`]: iterations for a disc and a long brush stroke per weight (printed).
    #[test]
    fn coarse_weight_sweep() {
        let stroke = {
            let (w, h) = (900, 90);
            let cells = (0..w * h).filter(|&i| ((i / w) as f64 - 45.0 - 20.0 * ((i % w) as f64 * 0.01).sin()).abs() < 25.0 && i % w > 2 && i % w < w - 3).collect();
            System { cells, width: w, height: h }
        };
        let mut best = (usize::MAX, 0.0);
        for weight in [1.0, 1.4, 1.6, 1.8, 1.9] {
            let mut total = 0;
            for s in [disc(150.0), stroke.clone()] {
                let h = Hierarchy::with_weight(&s, weight);
                let fine = Level::fine(&s);
                let out = cg(&fine, &rhs(&s), Some(&h), 1000, 1e-7);
                assert!(out.residual <= 1e-7);
                total += out.iterations;
            }
            eprintln!("coarse weight {weight}: iterations disc+stroke {total}");
            if total < best.0 {
                best = (total, weight);
            }
        }
        assert!(best.1 > 1.0, "a weight above 1 pays off: {best:?}");
    }
}
