//! Dense kernels of the search encoders (CLIP, M-CLIP, XLM-R, SigLIP 2): matrix product, tanh, exp.
//!
//! - **macOS:** Apple Accelerate (`cblas_sgemm`, vForce).
//! - **Elsewhere:** `matrixmultiply` (pure Rust, SIMD kernels selected at run time: AVX2/FMA, AVX, SSE2,
//!   NEON) on a small pool of low-priority threads. The pool has about half of the cores, at most 8
//!   (see [`threads`]); together with the duty cycle of the background job (`search_model::run`, computes
//!   at most about half of the time) reading in uses roughly a quarter of a large machine, as on the Mac.
//! - **Naive:** the plain triple loop, always compiled: reference for the tests and for measurements.
//!
//! The backend can be chosen per calling thread ([`with_backend`]) for tests and measurements; the
//! default is the fast backend of the platform.

use std::cell::Cell;

use pools::platform::Priority;

#[cfg(target_os = "macos")]
#[link(name = "Accelerate", kind = "framework")]
extern "C" {
    fn cblas_sgemm(order: i32, ta: i32, tb: i32, m: i32, n: i32, k: i32, alpha: f32, a: *const f32, lda: i32, b: *const f32, ldb: i32, beta: f32, c: *mut f32, ldc: i32);
    fn vvtanhf(y: *mut f32, x: *const f32, n: *const i32);
    fn vvexpf(y: *mut f32, x: *const f32, n: *const i32);
}

/// Which kernels compute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// Fastest of the platform: Accelerate on macOS, else [`Backend::Portable`].
    Native,
    /// `matrixmultiply` on the low-priority pool (the path of Windows and Linux).
    Portable,
    /// Plain single-threaded loops (reference).
    Naive,
}

thread_local! {
    static BACKEND: Cell<Backend> = const { Cell::new(Backend::Native) };
    static QUIET: Cell<bool> = const { Cell::new(false) };
    static THREADS: Cell<usize> = const { Cell::new(0) };
}

/// Run `f` with the portable backend's products on a pool of exactly `n` threads (1 = on the calling thread), for work
/// the user started and waits for: the pool's threads run with utility priority (performance cores, not the
/// background mode of Windows and macOS). Used by the foreground run of the pixel scorer, which computes several
/// photos at once, each with a share of the cores ([`crate::aesthetic::pixels`]), and for measurements; overrides
/// [`with_quiet`]. No effect on Accelerate.
pub fn with_threads<R>(n: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            THREADS.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(THREADS.with(|c| c.replace(n.clamp(1, 64))));
    f()
}

/// Measurement: time spent in [`sgemm`] (all threads together, see [`gemm_time`]).
static GEMM_TIMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GEMM_NANOS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Measurement: count the time spent in matrix products from now on (`true`) or stop counting.
pub fn measure_gemm(on: bool) {
    GEMM_TIMING.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Measurement: time spent in matrix products while [`measure_gemm`] was on, and reset to zero.
pub fn take_gemm_time() -> std::time::Duration {
    std::time::Duration::from_nanos(GEMM_NANOS.swap(0, std::sync::atomic::Ordering::Relaxed))
}

/// Threads of the quiet pool ([`with_quiet`]).
pub const QUIET_THREADS: usize = 2;

/// Run `f` quietly on this thread: the portable backend splits its products over a pool of only
/// [`QUIET_THREADS`] low-priority threads instead of [`threads`] (long background work such as the CLIP L/14
/// vectors of the aesthetic scorer). On macOS Accelerate keeps computing (its matrix unit is shared and runs at the
/// priority of the calling background thread); the duty cycle of the job keeps it quiet there.
pub fn with_quiet<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            QUIET.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(QUIET.with(|c| c.replace(true)));
    f()
}

fn quiet() -> bool {
    QUIET.with(|c| c.get())
}

/// Run `f` with `b` as backend on this thread (tests, measurements); restores the previous one.
pub fn with_backend<R>(b: Backend, f: impl FnOnce() -> R) -> R {
    struct Restore(Backend);
    impl Drop for Restore {
        fn drop(&mut self) {
            BACKEND.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(BACKEND.with(|c| c.replace(b)));
    f()
}

fn backend() -> Backend {
    let b = BACKEND.with(|c| c.get());
    if b == Backend::Native && !cfg!(target_os = "macos") {
        Backend::Portable
    } else {
        b
    }
}

/// Threads of the portable pool: half of the logical cores, at least 1, at most 8.
/// Half, because the app stays usable and quiet while it reads in (the Mac path is throttled the same
/// way: background priority plus a duty cycle of one half); at most 8, because beyond that the matrix
/// products of one photo (256 rows) are split into slices too thin to scale and only add heat.
pub fn threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).div_ceil(2).clamp(1, 8)
}

fn pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| build_pool(threads(), "graineo-linalg", Priority::Background))
}

fn quiet_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| build_pool(QUIET_THREADS, "graineo-linalg-quiet", Priority::Background))
}

fn build_pool(n: usize, name: &'static str, priority: Priority) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .thread_name(move |i| format!("{name}-{i}"))
        .start_handler(move |_| pools::platform::set_priority(priority))
        .build()
        .expect("linalg thread pool")
}

/// Pool of exactly `n` threads ([`with_threads`]), made on first use and kept for the process.
fn sized_pool(n: usize) -> &'static rayon::ThreadPool {
    static POOLS: std::sync::Mutex<Vec<(usize, &'static rayon::ThreadPool)>> = std::sync::Mutex::new(Vec::new());
    let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, p)) = pools.iter().find(|(k, _)| *k == n) {
        return p;
    }
    let p: &'static rayon::ThreadPool = Box::leak(Box::new(build_pool(n, "graineo-linalg-n", Priority::Utility)));
    pools.push((n, p));
    p
}

/// Threads and pool of the calling thread ([`with_threads`], quiet or normal).
fn active_pool() -> (usize, &'static rayon::ThreadPool) {
    let n = THREADS.with(|c| c.get());
    if n > 0 {
        (n, sized_pool(n))
    } else if quiet() {
        (QUIET_THREADS.min(threads()), quiet_pool())
    } else {
        (threads(), pool())
    }
}

/// Below this many multiply-adds a product runs on the calling thread (splitting costs more than it saves).
const PARALLEL_FROM: usize = 1 << 21;

/// C[m×n] = op(A)·op(B), row-major with leading dimensions, like BLAS `sgemm` (alpha 1, beta 0).
/// The slices are checked against the shapes first: the kernels do not know their lengths.
#[allow(clippy::too_many_arguments)]
pub fn sgemm(ta: bool, tb: bool, m: usize, n: usize, k: usize, a: &[f32], lda: usize, b: &[f32], ldb: usize, c: &mut [f32], ldc: usize) {
    assert!(m > 0 && n > 0 && k > 0);
    assert!([m, n, k, lda, ldb, ldc].iter().all(|&x| x <= i32::MAX as usize));
    // last element that will be touched + 1
    let need = |rows: usize, cols: usize, ld: usize| (rows - 1) * ld + cols;
    let (ar, ac) = if ta { (k, m) } else { (m, k) };
    let (br, bc) = if tb { (n, k) } else { (k, n) };
    assert!(ac <= lda && bc <= ldb && n <= ldc);
    assert!(a.len() >= need(ar, ac, lda) && b.len() >= need(br, bc, ldb) && c.len() >= need(m, n, ldc), "matrix does not match its shape");
    let timed = GEMM_TIMING.load(std::sync::atomic::Ordering::Relaxed).then(sysdirs::clock::Instant::now);
    match backend() {
        #[cfg(target_os = "macos")]
        Backend::Native => unsafe {
            // SAFETY: shapes and lengths checked above
            cblas_sgemm(101, if ta { 112 } else { 111 }, if tb { 112 } else { 111 }, m as i32, n as i32, k as i32, 1.0, a.as_ptr(), lda as i32, b.as_ptr(), ldb as i32, 0.0, c.as_mut_ptr(), ldc as i32);
        },
        Backend::Naive => naive(ta, tb, m, n, k, a, lda, b, ldb, c, ldc),
        _ => portable(ta, tb, m, n, k, a, lda, b, ldb, c, ldc),
    }
    if let Some(t) = timed {
        GEMM_NANOS.fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The plain triple loop (reference).
#[allow(clippy::too_many_arguments)]
fn naive(ta: bool, tb: bool, m: usize, n: usize, k: usize, a: &[f32], lda: usize, b: &[f32], ldb: usize, c: &mut [f32], ldc: usize) {
    for i in 0..m {
        for j in 0..n {
            let mut s = 0.0;
            for t in 0..k {
                let x = if ta { a[t * lda + i] } else { a[i * lda + t] };
                let y = if tb { b[j * ldb + t] } else { b[t * ldb + j] };
                s += x * y;
            }
            c[i * ldc + j] = s;
        }
    }
}

#[derive(Clone, Copy)]
struct Ptr(*mut f32);
// SAFETY: every task writes a disjoint block of C (see `portable`)
unsafe impl Send for Ptr {}
unsafe impl Sync for Ptr {}

/// `matrixmultiply` with transposes expressed as strides; large products are split into blocks of rows
/// (or of columns when there are few rows) over the pool.
#[allow(clippy::too_many_arguments)]
fn portable(ta: bool, tb: bool, m: usize, n: usize, k: usize, a: &[f32], lda: usize, b: &[f32], ldb: usize, c: &mut [f32], ldc: usize) {
    let (rsa, csa) = if ta { (1, lda) } else { (lda, 1) };
    let (rsb, csb) = if tb { (1, ldb) } else { (ldb, 1) };
    let (ap, bp, cp) = (a.as_ptr() as usize, b.as_ptr() as usize, Ptr(c.as_mut_ptr()));
    // one block: rows i0..i0+mi, columns j0..j0+nj of C
    let block = move |i0: usize, mi: usize, j0: usize, nj: usize| {
        let cp = cp;
        // SAFETY: the shapes were checked against the slice lengths in `sgemm`; the offsets stay inside them,
        // and blocks of C do not overlap
        unsafe {
            matrixmultiply::sgemm(
                mi,
                k,
                nj,
                1.0,
                (ap as *const f32).add(i0 * rsa),
                rsa as isize,
                csa as isize,
                (bp as *const f32).add(j0 * csb),
                rsb as isize,
                csb as isize,
                0.0,
                cp.0.add(i0 * ldc + j0),
                ldc as isize,
                1,
            )
        };
    };
    let work = m.saturating_mul(n).saturating_mul(k);
    let (t, pool) = active_pool();
    if t <= 1 || work < PARALLEL_FROM {
        return block(0, m, 0, n);
    }
    // blocks of rows when there are enough of them, else of columns; multiples of the kernel tile
    let (along, len, align) = if m >= 4 * t { (true, m, 8) } else { (false, n, 16) };
    let parts = t.min(len.div_ceil(align)).max(1);
    let step = len.div_ceil(parts).div_ceil(align) * align;
    pool.scope(|s| {
        let mut o = 0;
        while o < len {
            let l = step.min(len - o);
            s.spawn(move |_| if along { block(o, l, 0, n) } else { block(0, m, o, l) });
            o += l;
        }
    });
}

/// Elementwise over a slice; large slices are split over the pool on the portable backend.
fn elementwise(v: &mut [f32], f: fn(f32) -> f32) {
    let (t, pool) = active_pool();
    if backend() == Backend::Portable && v.len() >= 1 << 16 && t > 1 {
        use rayon::prelude::*;
        let chunk = v.len().div_ceil(t).max(1 << 14);
        pool.install(|| v.par_chunks_mut(chunk).for_each(|c| c.iter_mut().for_each(|x| *x = f(*x))));
    } else {
        v.iter_mut().for_each(|x| *x = f(*x));
    }
}

/// In place: v = tanh(v).
pub fn tanh_all(v: &mut [f32]) {
    #[cfg(target_os = "macos")]
    if backend() == Backend::Native {
        for c in v.chunks_mut(i32::MAX as usize) {
            let n = c.len() as i32;
            unsafe { vvtanhf(c.as_mut_ptr(), c.as_ptr(), &n) };
        }
        return;
    }
    elementwise(v, f32::tanh);
}

/// In place: v = exp(v).
pub fn exp_all(v: &mut [f32]) {
    #[cfg(target_os = "macos")]
    if backend() == Backend::Native {
        for c in v.chunks_mut(i32::MAX as usize) {
            let n = c.len() as i32;
            unsafe { vvexpf(c.as_mut_ptr(), c.as_ptr(), &n) };
        }
        return;
    }
    elementwise(v, f32::exp);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(len: usize, seed: u32) -> Vec<f32> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            })
            .collect()
    }

    #[test]
    fn all_backends_agree_with_strides_and_transposes() {
        // shapes of the encoders: wide products (split over the pool), a single row, sub-matrices via ld
        for &(m, n, k) in &[(256, 1024, 768), (1, 1024, 768), (3, 700, 300), (300, 64, 256), (5, 7, 3)] {
            for (ta, tb) in [(false, false), (false, true), (true, false), (true, true)] {
                let (lda, ldb, ldc) = (if ta { m } else { k } + 3, if tb { k } else { n } + 2, n + 5);
                let a = data((if ta { k } else { m }) * lda, 1);
                let b = data((if tb { n } else { k }) * ldb, 2);
                let run = |be| {
                    let mut c = vec![f32::NAN; m * ldc];
                    with_backend(be, || sgemm(ta, tb, m, n, k, &a, lda, &b, ldb, &mut c, ldc));
                    c
                };
                let want = run(Backend::Naive);
                for be in [Backend::Portable, Backend::Native] {
                    let got = run(be);
                    for i in 0..m {
                        for j in 0..n {
                            let (g, w) = (got[i * ldc + j], want[i * ldc + j]);
                            assert!((g - w).abs() <= 1e-4 * (1.0 + w.abs()), "{be:?} {m}×{n}×{k} ta={ta} tb={tb} ({i},{j}): {g} vs {w}");
                        }
                        // the padding between rows stays untouched
                        assert!(got[i * ldc + n..(i + 1) * ldc].iter().all(|x| x.is_nan()));
                    }
                }
            }
        }
    }

    #[test]
    fn elementwise_backends_agree() {
        let x: Vec<f32> = data(200_000, 3).iter().map(|v| v * 8.0).collect();
        for f in [tanh_all as fn(&mut [f32]), exp_all] {
            let mut want = x.clone();
            with_backend(Backend::Naive, || f(&mut want));
            for be in [Backend::Portable, Backend::Native] {
                let mut got = x.clone();
                with_backend(be, || f(&mut got));
                assert!(got.iter().zip(&want).all(|(g, w)| (g - w).abs() <= 1e-5 * (1.0 + w.abs())), "{be:?}");
            }
        }
    }

    #[test]
    fn thread_count_is_bounded() {
        assert!((1..=8).contains(&threads()));
    }
}
