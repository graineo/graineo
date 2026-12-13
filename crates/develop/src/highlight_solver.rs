//! Fast solver of the highlight rebuild ([`crate::highlight_rebuild`]): the Poisson equation of one connected area
//! by conjugate gradients, preconditioned by one V-cycle of an aggregation multigrid.
//!
//! Compared with the first solver (kept as the reference, `GRAINEO_HL_SOLVER=reference`):
//! - single precision for the vectors and the matrices (sums of dot products in double precision): half the memory
//!   traffic, which bounds every step on areas of millions of pixels;
//! - the unknowns in red-black order (by the parity of `x + y`, on every level), so a Gauss–Seidel sweep runs in
//!   parallel: a far better smoother of a Laplacian than damped Jacobi. After a sweep over the black nodes their
//!   equations hold exactly, so the residual handed to the coarse level is computed on the red nodes alone;
//! - the coarse levels scaled down ([`COARSE_SCALE`]): the Galerkin product with piecewise constant aggregates of
//!   2 × 2 is about twice as stiff as the Laplacian of the coarse grid; the scaled operator is the over-correction of
//!   Braess (1995) and keeps the V-cycle from degrading with the number of levels. Measured on blown skies of DP2
//!   Merrill photos (5.3 and 3.8 million pixels): with one sweep 8 and 5 steps at 0.6, 9 to 16 at 0.5 or 1; with two
//!   sweeps ([`SWEEPS`]) 5 and 3 steps at 0.6, 6 and 5 at 0.5, 7 and 5 at 0.7, and the least time;
//! - a fixed five-point layout (four neighbour slots per node, which plain 2 × 2 aggregation of a five-point stencil
//!   keeps on every level), every level numbered through a map of its bounding box, the set-up in parallel and all
//!   work vectors allocated once.
//!
//! Sources: D. Braess, "Towards algebraic multigrid for elliptic problems of second order", Computing 55, 1995
//! (over-correction of the coarse step of aggregation); Y. Notay, "An aggregation-based algebraic multigrid
//! method", ETNA 37, 2010; U. Trottenberg, C. Oosterlee, A. Schüller, "Multigrid", Academic Press 2001 (red-black
//! Gauss–Seidel smoothing).

use rayon::prelude::*;

/// Smallest number of entries per parallel job.
const CHUNK: usize = 16_384;
/// Areas from this many pixels get the multigrid; smaller ones plain conjugate gradients.
const MULTIGRID_FROM: usize = 4096;
/// Coarsest level (nodes): solved by conjugate gradients alone.
const COARSE_MIN: usize = 1024;
/// Tolerance of the coarsest solve (relative residual): only a start for the level above.
const COARSE_TOL: f64 = 1e-3;
/// Missing neighbour or member.
const NONE: u32 = u32::MAX;

/// Scale of each coarse level against the Galerkin product (over-correction, see the module comment).
const COARSE_SCALE: f64 = 0.6;
/// Red-black sweeps before and after the coarse correction of each level.
const SWEEPS: usize = 2;

/// The nodes of a level on a grid: the bounding box `x0, y0, bw, bh` and the node at each of its points.
struct Map {
    x0: usize,
    y0: usize,
    bw: usize,
    bh: usize,
    slot: Vec<u32>,
}

impl Map {
    #[inline]
    fn at(&self, x: usize, y: usize) -> u32 {
        if x < self.x0 || y < self.y0 || x >= self.x0 + self.bw || y >= self.y0 + self.bh {
            NONE
        } else {
            self.slot[(y - self.y0) * self.bw + x - self.x0]
        }
    }

    /// Numbers the occupied points (`slot` ≠ [`NONE`]) in red-black order, each colour row by row (locality of the
    /// stencil): returns the old slot values in the new order and the number of red nodes; the slots hold the new
    /// numbers afterwards.
    fn number(&mut self) -> (Vec<u32>, usize) {
        let (x0, y0, bw) = (self.x0, self.y0, self.bw);
        let red = move |bx: usize, by: usize| (x0 + bx + y0 + by) % 2 == 0;
        let counts: Vec<(u32, u32)> = self
            .slot
            .par_chunks(bw)
            .enumerate()
            .map(|(by, row)| row.iter().enumerate().filter(|(_, k)| **k != NONE).fold((0, 0), |c, (bx, _)| if red(bx, by) { (c.0 + 1, c.1) } else { (c.0, c.1 + 1) }))
            .collect();
        let nred = counts.iter().map(|c| c.0 as usize).sum::<usize>();
        let n = nred + counts.iter().map(|c| c.1 as usize).sum::<usize>();
        let mut offsets = Vec::with_capacity(counts.len());
        let (mut ro, mut bo) = (0u32, nred as u32);
        for c in &counts {
            offsets.push((ro, bo));
            ro += c.0;
            bo += c.1;
        }
        let lists: Vec<(Vec<u32>, Vec<u32>)> = self
            .slot
            .par_chunks_mut(bw)
            .enumerate()
            .map(|(by, row)| {
                let (mut ri, mut bi) = offsets[by];
                let (mut reds, mut blacks) = (Vec::with_capacity(counts[by].0 as usize), Vec::with_capacity(counts[by].1 as usize));
                for (bx, k) in row.iter_mut().enumerate() {
                    if *k == NONE {
                        continue;
                    }
                    if red(bx, by) {
                        reds.push(*k);
                        *k = ri;
                        ri += 1;
                    } else {
                        blacks.push(*k);
                        *k = bi;
                        bi += 1;
                    }
                }
                (reds, blacks)
            })
            .collect();
        let mut old = Vec::with_capacity(n);
        for (reds, _) in &lists {
            old.extend_from_slice(reds);
        }
        for (_, blacks) in &lists {
            old.extend_from_slice(blacks);
        }
        (old, nred)
    }
}

/// One level: a symmetric five-point operator `diag[k]·x[k] − Σ w[k][s]·x[nb[k][s]]` on nodes in red-black order
/// (the first `nred` nodes are red; a red node has only black neighbours and the other way round).
struct Level {
    nred: usize,
    diag: Vec<f32>,
    nb: Vec<[u32; 4]>,
    /// Weights of the neighbours; empty on the finest level (all 1).
    w: Vec<[f32; 4]>,
    coords: Vec<(u32, u32)>,
    map: Map,
    /// Node of the next coarser level that holds each node (empty on the coarsest level).
    parent: Vec<u32>,
    /// Nodes of the next finer level held by each node (empty on the finest level).
    members: Vec<[u32; 4]>,
}

impl Level {
    fn len(&self) -> usize {
        self.diag.len()
    }

    #[inline]
    fn weights(&self, k: usize) -> [f32; 4] {
        if self.w.is_empty() { [1.0; 4] } else { self.w[k] }
    }

    #[inline]
    fn row(&self, k: usize, x: &[f32]) -> f32 {
        let mut s = self.diag[k] * x[k];
        for (&j, wt) in self.nb[k].iter().zip(self.weights(k)) {
            if j != NONE {
                s -= wt * x[j as usize];
            }
        }
        s
    }

    /// `out = A·x`; returns `xᵀ·A·x`.
    fn apply_dot(&self, x: &[f32], out: &mut [f32]) -> f64 {
        out.par_iter_mut()
            .with_min_len(CHUNK)
            .enumerate()
            .map(|(k, o)| {
                *o = self.row(k, x);
                *o as f64 * x[k] as f64
            })
            .sum()
    }

    /// One Gauss–Seidel sweep over the nodes of one colour (`red`), in parallel: a node of one colour depends only on
    /// nodes of the other. `zero`: the other colour is still zero (first sweep of a V-cycle).
    fn sweep(&self, r: &[f32], z: &mut [f32], red: bool, zero: bool) {
        let nred = self.nred;
        let (zr, zb) = z.split_at_mut(nred);
        let update = |k: usize, other: &[f32], base: usize| -> f32 {
            let mut s = r[k];
            if !zero {
                for (&j, wt) in self.nb[k].iter().zip(self.weights(k)) {
                    if j != NONE {
                        s += wt * other[j as usize - base];
                    }
                }
            }
            s / self.diag[k]
        };
        if red {
            zr.par_iter_mut().with_min_len(CHUNK).enumerate().for_each(|(k, zk)| *zk = update(k, zb, nred));
        } else {
            zb.par_iter_mut().with_min_len(CHUNK).enumerate().for_each(|(i, zk)| *zk = update(nred + i, zr, 0));
        }
    }

    /// The coarser level: the nodes of each 2 × 2 block of the grid form one node (Galerkin product `Pᵀ A P` with
    /// the piecewise constant `P`, scaled by [`COARSE_SCALE`]). Fills `self.parent`.
    fn coarsen(&mut self) -> Level {
        let fine = &self.map;
        let (cx0, cy0) = (fine.x0 / 2, fine.y0 / 2);
        let (cx1, cy1) = ((fine.x0 + fine.bw - 1) / 2, (fine.y0 + fine.bh - 1) / 2);
        let (bw, bh) = (cx1 - cx0 + 1, cy1 - cy0 + 1);
        let block = |cx: usize, cy: usize| -> [u32; 4] { [fine.at(2 * cx, 2 * cy), fine.at(2 * cx + 1, 2 * cy), fine.at(2 * cx, 2 * cy + 1), fine.at(2 * cx + 1, 2 * cy + 1)] };
        let mut slot = vec![NONE; bw * bh];
        slot.par_chunks_mut(bw).enumerate().for_each(|(by, row)| {
            for (bx, s) in row.iter_mut().enumerate() {
                if block(cx0 + bx, cy0 + by).iter().any(|&k| k != NONE) {
                    *s = 0;
                }
            }
        });
        let mut map = Map { x0: cx0, y0: cy0, bw, bh, slot };
        let (old, nred) = map.number();
        let m = old.len();
        drop(old);
        // coordinates and members of the coarse nodes from the numbered map
        let mut coords = vec![(0u32, 0u32); m];
        let mut members = vec![[NONE; 4]; m];
        {
            let map = &map;
            let place: Vec<(u32, (u32, u32), [u32; 4])> = map
                .slot
                .par_chunks(bw)
                .enumerate()
                .flat_map_iter(|(by, row)| {
                    row.iter().enumerate().filter(|(_, c)| **c != NONE).map(move |(bx, &c)| {
                        let (cx, cy) = (cx0 + bx, cy0 + by);
                        (c, (cx as u32, cy as u32), block(cx, cy))
                    })
                })
                .collect();
            for (c, xy, mem) in place {
                coords[c as usize] = xy;
                members[c as usize] = mem;
            }
        }
        self.parent = self.coords.par_iter().with_min_len(CHUNK).map(|&(x, y)| map.at(x as usize / 2, y as usize / 2)).collect();
        let scale = COARSE_SCALE;
        let parent = &self.parent;
        let rows: Vec<(f32, [u32; 4], [f32; 4])> = (0..m)
            .into_par_iter()
            .with_min_len(CHUNK / 4)
            .map(|c| {
                let (cx, cy) = coords[c];
                let mut d = 0f64;
                let mut nb = [NONE; 4];
                let mut w = [0f64; 4];
                for &k in members[c].iter().filter(|&&k| k != NONE) {
                    let k = k as usize;
                    d += self.diag[k] as f64;
                    for (&j, wt) in self.nb[k].iter().zip(self.weights(k)) {
                        if j == NONE {
                            continue;
                        }
                        let pj = parent[j as usize];
                        if pj as usize == c {
                            d -= wt as f64;
                            continue;
                        }
                        let (px, py) = coords[pj as usize];
                        let s = if px < cx {
                            0
                        } else if px > cx {
                            1
                        } else if py < cy {
                            2
                        } else {
                            3
                        };
                        nb[s] = pj;
                        w[s] += wt as f64;
                    }
                }
                ((d * scale).max(1e-12) as f32, nb, w.map(|v| (v * scale) as f32))
            })
            .collect();
        let mut level = Level { nred, diag: Vec::with_capacity(m), nb: Vec::with_capacity(m), w: Vec::with_capacity(m), coords, map, parent: Vec::new(), members };
        for (d, nb, w) in rows {
            level.diag.push(d);
            level.nb.push(nb);
            level.w.push(w);
        }
        level
    }
}

/// Work vectors of a level: its right-hand side and solution as a coarse level, and its residual.
#[derive(Default)]
struct Work {
    r: Vec<f32>,
    z: Vec<f32>,
    res: Vec<f32>,
}

struct Multigrid {
    levels: Vec<Level>,
    coarsest_span: usize,
}

impl Multigrid {
    fn build(fine: Level) -> Self {
        let mut levels = vec![fine];
        while levels.last().map_or(0, Level::len) >= COARSE_MIN {
            let g = levels.last_mut().unwrap().coarsen();
            if g.len() * 2 > levels.last().unwrap().len() {
                levels.last_mut().unwrap().parent.clear();
                break;
            }
            levels.push(g);
        }
        let map = &levels.last().unwrap().map;
        Multigrid { coarsest_span: map.bw.max(map.bh), levels }
    }

    fn work(&self) -> Vec<Work> {
        self.levels
            .iter()
            .enumerate()
            .map(|(l, g)| {
                let coarse = if l > 0 { g.len() } else { 0 };
                Work { r: vec![0.0; coarse], z: vec![0.0; coarse], res: vec![0.0; g.len()] }
            })
            .collect()
    }

    /// `z ≈ A⁻¹ r` by one V-cycle from level `l` (`work[0]` belongs to level `l`).
    fn vcycle(&self, l: usize, work: &mut [Work], r: &[f32], z: &mut [f32]) {
        let g = &self.levels[l];
        if l + 1 == self.levels.len() {
            z.iter_mut().for_each(|v| *v = 0.0);
            cg(g, r, z, 4 * self.coarsest_span + 100, COARSE_TOL, &mut work[0].res);
            return;
        }
        // symmetric smoothing from zero: red, black before; black, red after ([`SWEEPS`] times each)
        g.sweep(r, z, true, true);
        g.sweep(r, z, false, false);
        for _ in 1..SWEEPS {
            g.sweep(r, z, true, false);
            g.sweep(r, z, false, false);
        }
        let (this, rest) = work.split_first_mut().expect("work per level");
        // the black equations hold after their sweep: the residual lives on the red nodes
        let nred = g.nred;
        let res = &mut this.res[..nred];
        res.par_iter_mut().with_min_len(CHUNK).enumerate().for_each(|(k, v)| *v = r[k] - g.row(k, z));
        let res = &*res;
        let coarse = &self.levels[l + 1];
        let mut rc = std::mem::take(&mut rest[0].r);
        let mut ec = std::mem::take(&mut rest[0].z);
        rc.par_iter_mut().with_min_len(CHUNK / 4).zip(coarse.members.par_iter()).for_each(|(v, mem)| {
            *v = mem.iter().filter(|&&k| (k as usize) < nred).map(|&k| res[k as usize]).sum::<f32>();
        });
        self.vcycle(l + 1, rest, &rc, &mut ec);
        z.par_iter_mut().with_min_len(CHUNK).zip(g.parent.par_iter()).for_each(|(zk, &p)| *zk += ec[p as usize]);
        rest[0].r = rc;
        rest[0].z = ec;
        for _ in 0..SWEEPS {
            g.sweep(r, z, false, false);
            g.sweep(r, z, true, false);
        }
    }
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.par_iter().with_min_len(CHUNK).zip(b.par_iter()).map(|(x, y)| *x as f64 * *y as f64).sum()
}

/// Plain conjugate gradients on `g` from `u`; `r` is scratch of the same length.
fn cg(g: &Level, b: &[f32], u: &mut [f32], max_iter: usize, tol: f64, r: &mut [f32]) -> (usize, bool) {
    let n = b.len();
    for k in 0..n {
        r[k] = b[k] - g.row(k, u);
    }
    let mut p = r.to_vec();
    let mut ap = vec![0f32; n];
    let mut rr = dot(r, r);
    let bb = dot(b, b).max(1e-30);
    for it in 0..max_iter {
        if rr / bb < tol * tol {
            return (it, true);
        }
        let pap = g.apply_dot(&p, &mut ap);
        if !(pap > 0.0) {
            return (it, false);
        }
        let alpha = (rr / pap) as f32;
        let mut rr_new = 0f64;
        for k in 0..n {
            u[k] += alpha * p[k];
            r[k] -= alpha * ap[k];
            rr_new += r[k] as f64 * r[k] as f64;
        }
        let beta = (rr_new / rr) as f32;
        rr = rr_new;
        for k in 0..n {
            p[k] = r[k] + beta * p[k];
        }
    }
    (max_iter, rr / bb < tol * tol)
}

/// Conjugate gradients preconditioned by one V-cycle per step (flexible form: Gauss–Seidel and the coarsest solve
/// are not exactly symmetric and linear). Stops at the relative residual `tol`.
fn pcg(mg: &Multigrid, b: &[f32], u: &mut [f32], max_iter: usize, tol: f64) -> (usize, bool) {
    let g = &mg.levels[0];
    let n = b.len();
    let mut work = mg.work();
    let mut r = vec![0f32; n];
    r.par_iter_mut().with_min_len(CHUNK).enumerate().for_each(|(k, rk)| *rk = b[k] - g.row(k, u));
    let bb = dot(b, b).max(1e-30);
    let mut z = vec![0f32; n];
    mg.vcycle(0, &mut work, &r, &mut z);
    let mut p = z.clone();
    let mut ap = vec![0f32; n];
    let mut rz = dot(&r, &z);
    let mut rr = dot(&r, &r);
    let mut z_old = vec![0f32; n];
    for it in 0..max_iter {
        if rr / bb < tol * tol {
            return (it, true);
        }
        let pap = g.apply_dot(&p, &mut ap);
        if !(pap > 0.0) {
            return (it, false);
        }
        let alpha = (rz / pap) as f32;
        rr = u
            .par_iter_mut()
            .with_min_len(CHUNK)
            .zip(r.par_iter_mut())
            .zip(p.par_iter().zip(ap.par_iter()))
            .map(|((uk, rk), (pk, apk))| {
                *uk += alpha * pk;
                *rk -= alpha * apk;
                *rk as f64 * *rk as f64
            })
            .sum();
        if rr / bb < tol * tol {
            return (it + 1, true);
        }
        std::mem::swap(&mut z, &mut z_old);
        mg.vcycle(0, &mut work, &r, &mut z);
        // flexible β = rᵀ(z − z_old) / (r_oldᵀ z_old)
        let (rz_new, r_zold) = r
            .par_iter()
            .with_min_len(CHUNK)
            .zip(z.par_iter().zip(z_old.par_iter()))
            .map(|(rk, (zk, zo))| (*rk as f64 * *zk as f64, *rk as f64 * *zo as f64))
            .reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        let beta = ((rz_new - r_zold) / rz).max(0.0) as f32;
        rz = rz_new;
        p.par_iter_mut().with_min_len(CHUNK).zip(z.par_iter()).for_each(|(pk, zk)| *pk = zk + beta * *pk);
    }
    (max_iter, rr / bb < tol * tol)
}

/// The unknowns of one area in solver order (red-black, row by row) with their five-point neighbourhood: the caller
/// sets up the right-hand side per node ([`Grid::cell`], [`Grid::neighbours`]) and calls [`Grid::solve`].
pub(crate) struct Grid {
    /// Image index of each node.
    cells: Vec<u32>,
    fine: Level,
}

impl Grid {
    /// The area `cells` (image indices of a `w × h` image; in image order the set-up is fastest). A neighbour inside
    /// the image adds 1 to the diagonal of the Laplacian; inside the area it is an unknown.
    pub(crate) fn new(cells: &[usize], w: usize, h: usize) -> Self {
        let n = cells.len();
        if n < MULTIGRID_FROM {
            return Self::small(cells, w, h);
        }
        let (x0, y0, x1, y1) = cells
            .par_iter()
            .with_min_len(CHUNK)
            .fold(|| (usize::MAX, usize::MAX, 0, 0), |b, &i| (b.0.min(i % w), b.1.min(i / w), b.2.max(i % w), b.3.max(i / w)))
            .reduce(|| (usize::MAX, usize::MAX, 0, 0), |a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
        let mut map = Map { x0, y0, bw: x1 - x0 + 1, bh: y1 - y0 + 1, slot: vec![NONE; (x1 - x0 + 1) * (y1 - y0 + 1)] };
        for &i in cells {
            map.slot[(i / w - y0) * map.bw + i % w - x0] = i as u32;
        }
        // numbered in place; the old slot values in node order are the image indices of the nodes
        let (grid_cells, nred) = map.number();
        let (diag, rest): (Vec<f32>, Vec<([u32; 4], (u32, u32))>) = {
            let map = &map;
            grid_cells
                .par_iter()
                .with_min_len(CHUNK)
                .map(|&i| {
                    let (x, y) = (i as usize % w, i as usize / w);
                    let mut d = 0.0;
                    let mut nb = [NONE; 4];
                    for (s, (nx, ny)) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)].into_iter().enumerate() {
                        if nx < w && ny < h {
                            d += 1.0;
                            nb[s] = map.at(nx, ny);
                        }
                    }
                    (d, (nb, (x as u32, y as u32)))
                })
                .unzip()
        };
        let (nb, coords): (Vec<[u32; 4]>, Vec<(u32, u32)>) = rest.into_par_iter().with_min_len(CHUNK).unzip();
        debug_assert_eq!(diag.len(), n);
        let fine = Level { nred, diag, nb, w: Vec::new(), coords, map, parent: Vec::new(), members: Vec::new() };
        Grid { cells: grid_cells, fine }
    }

    /// A small area (plain conjugate gradients, no colour order needed): the nodes in image order, the neighbours
    /// found by binary search instead of a map of the bounding box (a thin area across the frame has a box of
    /// millions of points; thousands of such areas cost more than their solves).
    fn small(cells: &[usize], w: usize, h: usize) -> Self {
        let n = cells.len();
        let mut sorted: Vec<u32> = cells.iter().map(|&i| i as u32).collect();
        if !sorted.windows(2).all(|p| p[0] < p[1]) {
            sorted.sort_unstable();
        }
        let find = |i: usize| sorted.binary_search(&(i as u32)).map_or(NONE, |k| k as u32);
        let mut fine = Level {
            nred: n,
            diag: Vec::with_capacity(n),
            nb: Vec::with_capacity(n),
            w: Vec::new(),
            coords: Vec::new(),
            map: Map { x0: 0, y0: 0, bw: 0, bh: 0, slot: Vec::new() },
            parent: Vec::new(),
            members: Vec::new(),
        };
        for (k, &i) in sorted.iter().enumerate() {
            let i = i as usize;
            let (x, y) = (i % w, i / w);
            let mut d = 0.0;
            let mut nb = [NONE; 4];
            if x > 0 {
                d += 1.0;
                nb[0] = if k > 0 && sorted[k - 1] as usize == i - 1 { k as u32 - 1 } else { NONE };
            }
            if x + 1 < w {
                d += 1.0;
                nb[1] = if k + 1 < n && sorted[k + 1] as usize == i + 1 { k as u32 + 1 } else { NONE };
            }
            if y > 0 {
                d += 1.0;
                nb[2] = find(i - w);
            }
            if y + 1 < h {
                d += 1.0;
                nb[3] = find(i + w);
            }
            fine.diag.push(d);
            fine.nb.push(nb);
        }
        Grid { cells: sorted, fine }
    }

    pub(crate) fn len(&self) -> usize {
        self.cells.len()
    }

    /// Image index of node `k`.
    pub(crate) fn cell(&self, k: usize) -> usize {
        self.cells[k] as usize
    }

    /// Nodes of the left, right, upper and lower neighbour of node `k` ([`u32::MAX`]: outside the area or the image).
    pub(crate) fn neighbours(&self, k: usize) -> [u32; 4] {
        self.fine.nb[k]
    }

    /// Solves for the right-hand side `b` per node from `u` (start values per node, replaced by the solution) to the
    /// relative residual `tol`. Returns the image index of each node, the steps and whether it converged.
    pub(crate) fn solve(self, b: &[f32], u: &mut [f32], max_iter: usize, tol: f64) -> (Vec<u32>, usize, bool) {
        let n = self.len();
        let cells = self.cells;
        let t0 = sysdirs::clock::Instant::now();
        if n >= MULTIGRID_FROM {
            let mg = Multigrid::build(self.fine);
            let t_mg = t0.elapsed();
            let r = pcg(&mg, b, u, max_iter, tol);
            if crate::highlight_rebuild::debug() && n >= 65_536 {
                eprintln!("    solver: levels {} in {t_mg:.2?}, {} steps in {:.2?}", mg.levels.len(), r.0, t0.elapsed() - t_mg);
            }
            (cells, r.0, r.1)
        } else {
            let mut r = vec![0f32; n];
            let (it, conv) = cg(&self.fine, b, u, max_iter, tol, &mut r);
            (cells, it, conv)
        }
    }
}
