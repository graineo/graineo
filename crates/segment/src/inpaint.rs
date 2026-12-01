//! Removing objects: Big-LaMa (Apache-2.0 code advimman/lama; ONNX export Carve/LaMa-ONNX, fixed 512 × 512), run with
//! tract on every system. The model INVENTS the content of the marked area from its surroundings; the caller labels it
//! as such. Input: 8-bit sRGB region and a mask (true = remove), both resized to 512 × 512 here; output: the filled
//! region at 512 × 512 (8-bit sRGB), equal to the input outside the mask.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use image::RgbImage;
use tract_linalg::multithread::{Executor, multithread_tract_scope};
use tract_onnx::prelude::*;

/// File of the module.
pub const MODEL: &str = "lama_fp32.onnx";
/// Fixed model size.
pub const SIDE: u32 = 512;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The optimized model, kept after the first use: reading and optimizing the 200 MB file takes longer than a run
/// (about 6 s on an M1 Pro), so it is done once per session, or ahead of time by [`preload`].
type Plan = Arc<TypedRunnableModel>;
static PLAN: Mutex<Option<(PathBuf, Plan)>> = Mutex::new(None);
static LOADING: AtomicBool = AtomicBool::new(false);
static THREADS: AtomicUsize = AtomicUsize::new(1);
static POOL: Mutex<Option<(usize, Executor)>> = Mutex::new(None);

/// Number of threads a run uses (the caller passes the performance cores; at least 1).
pub fn set_threads(n: usize) {
    THREADS.store(n.max(1), Ordering::Relaxed);
}

fn executor() -> Executor {
    let n = THREADS.load(Ordering::Relaxed);
    if n <= 1 {
        return Executor::SingleThread;
    }
    let mut g = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, e)) = g.as_ref().filter(|(k, _)| *k == n) {
        let _ = k;
        return e.clone();
    }
    let e = Executor::multithread_with_name(n, "inpaint");
    *g = Some((n, e.clone()));
    e
}

fn load(dir: &Path) -> Result<Plan, String> {
    let n = SIDE as usize;
    tract_onnx::onnx()
        .model_for_path(dir.join(MODEL))
        .map_err(err)?
        .with_input_fact(0, f32::fact([1, 3, n, n]).into())
        .map_err(err)?
        .with_input_fact(1, f32::fact([1, 1, n, n]).into())
        .map_err(err)?
        .into_optimized()
        .map_err(err)?
        .into_runnable()
        .map_err(err)
}

fn cached(dir: &Path) -> Option<Plan> {
    PLAN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(d, _)| d == dir).map(|(_, p)| p.clone())
}

fn plan(dir: &Path) -> Result<Plan, String> {
    // a preload in progress: wait for it rather than loading the file twice (memory)
    while LOADING.load(Ordering::Acquire) && cached(dir).is_none() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if let Some(p) = cached(dir) {
        return Ok(p);
    }
    let p = load(dir)?;
    *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some((dir.to_path_buf(), p.clone()));
    Ok(p)
}

/// Is the model of `dir` loaded already?
pub fn loaded(dir: &Path) -> bool {
    cached(dir).is_some()
}

/// Load and optimize the model in a background thread (the tool was switched on), unless it is loaded or loading.
pub fn preload(dir: &Path) {
    if cached(dir).is_some() || LOADING.swap(true, Ordering::AcqRel) {
        return;
    }
    let dir = dir.to_path_buf();
    let spawned = std::thread::Builder::new().name("inpaint-load".into()).spawn(move || {
        if let Ok(p) = load(&dir) {
            *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = Some((dir, p));
        }
        LOADING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        LOADING.store(false, Ordering::Release);
    }
}

/// Drop the loaded model (frees several hundred MB; the next run loads it again).
pub fn release() {
    if !LOADING.load(Ordering::Acquire) {
        *PLAN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// One run of the model on a 512 × 512 image and mask (1 = fill).
fn run(plan: &Plan, img: &RgbImage, m: Vec<f32>) -> Result<RgbImage, String> {
    let n = SIDE as usize;
    let mut input = vec![0f32; 3 * n * n];
    for y in 0..n {
        for x in 0..n {
            let on = m[y * n + x] > 0.5;
            let p = img.get_pixel(x as u32, y as u32);
            for c in 0..3 {
                input[c * n * n + y * n + x] = if on { 0.0 } else { p[c] as f32 / 255.0 };
            }
        }
    }
    let a = tract_ndarray::Array4::from_shape_vec((1, 3, n, n), input).map_err(err)?;
    let b = tract_ndarray::Array4::from_shape_vec((1, 1, n, n), m).map_err(err)?;
    let res = multithread_tract_scope(executor(), || plan.run(tvec!(a.into_tensor().into(), b.into_tensor().into()))).map_err(err)?;
    let o = res[0].to_plain_array_view::<f32>().map_err(err)?;
    // output already in 0..255
    Ok(RgbImage::from_fn(SIDE, SIDE, |x, y| {
        let v = |c: usize| o[[0, c, y as usize, x as usize]].clamp(0.0, 255.0).round() as u8;
        image::Rgb([v(0), v(1), v(2)])
    }))
}

/// Fill the masked area of `region` (`mask`: one weight per pixel of `region`, > 0.5 = remove). Returns 512 × 512 RGB.
pub fn fill(dir: &Path, region: &RgbImage, mask: &[f32]) -> Result<RgbImage, String> {
    fill_steps(dir, region, mask, &mut |_| true)
}

/// [`fill`], reporting each [`crate::Step`] before it begins; `step` returning `false` stops the run there with
/// [`crate::CANCELLED`].
pub fn fill_steps(dir: &Path, region: &RgbImage, mask: &[f32], step: &mut dyn FnMut(crate::Step) -> bool) -> Result<RgbImage, String> {
    let (rw, rh) = (region.width(), region.height());
    if mask.len() != (rw * rh) as usize {
        return Err("mask size".into());
    }
    let n = SIDE as usize;
    let img = image::imageops::resize(region, SIDE, SIDE, image::imageops::FilterType::Triangle);
    let mut m = vec![0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let (sx, sy) = ((x * rw as usize / n).min(rw as usize - 1), (y * rh as usize / n).min(rh as usize - 1));
            m[y * n + x] = if mask[sy * rw as usize + sx] > 0.5 { 1.0 } else { 0.0 };
        }
    }
    if !loaded(dir) && !step(crate::Step::Load) {
        return Err(crate::CANCELLED.into());
    }
    let plan = plan(dir)?;
    if !step(crate::Step::Run) {
        return Err(crate::CANCELLED.into());
    }
    run(&plan, &img, m)
}

/// At most this many model runs for one tiled fill.
pub const MAX_TILES: usize = 8;

/// Fill a long marking in tiles: `region` (any aspect) is scaled by `scale` (512 / tile side in region pixels) and the
/// model runs on 512 × 512 tiles that follow the marking; each tile sees the fills of the tiles before as context, so
/// there are no seams. Returns the region at `scale` (a patch of that size; outside the marking the scaled region).
pub fn fill_tiled(dir: &Path, region: &RgbImage, mask: &[f32], scale: f32, step: &mut dyn FnMut(crate::Step) -> bool) -> Result<RgbImage, String> {
    let (rw, rh) = (region.width() as usize, region.height() as usize);
    if mask.len() != rw * rh || rw == 0 || rh == 0 {
        return Err("mask size".into());
    }
    let (w, h) = (((rw as f32 * scale).round() as usize).max(1), ((rh as f32 * scale).round() as usize).max(1));
    let mut work = image::imageops::resize(region, w as u32, h as u32, image::imageops::FilterType::Triangle);
    // mask at the working size: a pixel is to fill when any region pixel it covers is (no thin line gets lost)
    let mut rem = vec![false; w * h];
    for y in 0..rh {
        for x in 0..rw {
            if mask[y * rw + x] > 0.5 {
                let (wx, wy) = (((x as f32 + 0.5) * w as f32 / rw as f32) as usize, ((y as f32 + 0.5) * h as f32 / rh as f32) as usize);
                rem[wy.min(h - 1) * w + wx.min(w - 1)] = true;
            }
        }
    }
    // grow by one working pixel (the scaled edge of the marking)
    let grown: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            (-1..=1).any(|dy| (-1..=1).any(|dx| {
                let (a, b) = (x + dx, y + dy);
                a >= 0 && b >= 0 && (a as usize) < w && (b as usize) < h && rem[b as usize * w + a as usize]
            }))
        })
        .collect();
    rem = grown;
    if !loaded(dir) && !step(crate::Step::Load) {
        return Err(crate::CANCELLED.into());
    }
    let plan = plan(dir)?;
    let n = SIDE as usize;
    let edge = n / 8;
    for _ in 0..MAX_TILES * 2 {
        // bounding box of what is left
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for (i, _) in rem.iter().enumerate().filter(|(_, r)| **r) {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        if x0 == usize::MAX {
            break;
        }
        // along the longer side of what is left: start a little before its beginning (context of the earlier fill)
        let horizontal = x1 - x0 >= y1 - y0;
        let (len, other) = if horizontal { (w, h) } else { (h, w) };
        let first = if horizontal { x0 } else { y0 };
        let a0 = first.saturating_sub(edge).min(len.saturating_sub(n)) as i64;
        // across: centred on the remaining pixels inside this stretch
        let (mut c0, mut c1) = (usize::MAX, 0);
        for (i, _) in rem.iter().enumerate().filter(|(_, r)| **r) {
            let (a, c) = if horizontal { (i % w, i / w) } else { (i / w, i % w) };
            if (a as i64) >= a0 && (a as i64) < a0 + n as i64 {
                (c0, c1) = (c0.min(c), c1.max(c));
            }
        }
        let b0 = ((c0 + c1) as i64 / 2 - n as i64 / 2).clamp(0, (other as i64 - n as i64).max(0));
        let (tx, ty) = if horizontal { (a0, b0) } else { (b0, a0) };
        // the tile (clamped sampling where the working image is smaller than the model)
        let at = |x: i64, y: i64| ((x.clamp(0, w as i64 - 1)) as usize, (y.clamp(0, h as i64 - 1)) as usize);
        let tile = RgbImage::from_fn(SIDE, SIDE, |x, y| {
            let (sx, sy) = at(tx + x as i64, ty + y as i64);
            *work.get_pixel(sx as u32, sy as u32)
        });
        let inside = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h;
        let m: Vec<f32> = (0..n * n)
            .map(|i| {
                let (x, y) = (tx + (i % n) as i64, ty + (i / n) as i64);
                let (sx, sy) = at(x, y);
                if rem[sy * w + sx] { 1.0 } else { 0.0 }
            })
            .collect();
        if !step(crate::Step::Run) {
            return Err(crate::CANCELLED.into());
        }
        let t = std::time::Instant::now();
        let out = run(&plan, &tile, m)?;
        if std::env::var_os("GRAINEO_INPAINT_TRACE").is_some() {
            eprintln!("inpaint tile at {tx},{ty} of {w}×{h}: {:?}", t.elapsed());
        }
        // keep the fill except near the far end along the stroke and near the sides, unless the image ends there
        let mut took = false;
        for j in 0..n {
            for i in 0..n {
                let (x, y) = (tx + i as i64, ty + j as i64);
                if !inside(x, y) || !rem[y as usize * w + x as usize] {
                    continue;
                }
                let (pa, pc, la, lc, ta, tc) = if horizontal { (i, j, len, other, tx, ty) } else { (j, i, len, other, ty, tx) };
                let far_ok = pa < n - edge || ta as usize + n >= la;
                let side_ok = (pc >= edge / 2 || tc == 0) && (pc < n - edge / 2 || tc as usize + n >= lc);
                if far_ok && side_ok {
                    work.put_pixel(x as u32, y as u32, *out.get_pixel(i as u32, j as u32));
                    rem[y as usize * w + x as usize] = false;
                    took = true;
                }
            }
        }
        if !took {
            // nothing usable (cannot happen with the placement above; guards against an endless loop)
            for j in 0..n {
                for i in 0..n {
                    let (x, y) = (tx + i as i64, ty + j as i64);
                    if inside(x, y) && rem[y as usize * w + x as usize] {
                        work.put_pixel(x as u32, y as u32, *out.get_pixel(i as u32, j as u32));
                        rem[y as usize * w + x as usize] = false;
                    }
                }
            }
        }
    }
    Ok(work)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the module file: GRAINEO_TEST_LAMA=<folder> (skipped otherwise).
    #[test]
    fn fills_a_gradient() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_LAMA").map(std::path::PathBuf::from) else { return };
        let region = RgbImage::from_fn(300, 200, |x, y| image::Rgb([(x * 255 / 300) as u8, (y * 255 / 200) as u8, 120]));
        let mask: Vec<f32> = (0..300 * 200).map(|i| if (120..180).contains(&(i % 300)) && (70..130).contains(&(i / 300)) { 1.0 } else { 0.0 }).collect();
        let t = std::time::Instant::now();
        let out = fill(&dir, &region, &mask).unwrap();
        eprintln!("LaMa 512: {:?}", t.elapsed());
        // centre of the hole close to the true gradient
        let p = out.get_pixel(256, 256);
        let expect = [128.0, 128.0, 120.0];
        let e: f32 = (0..3).map(|c| (p[c] as f32 - expect[c]).abs()).sum::<f32>() / 3.0;
        assert!(e < 25.0, "{p:?}");
    }

    /// A long line through a gradient, filled in tiles: the whole line is filled and follows the gradient.
    #[test]
    fn fills_a_long_line_in_tiles() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_LAMA").map(std::path::PathBuf::from) else { return };
        set_threads(4);
        let (w, h) = (3000u32, 700u32);
        let truth = |x: u32, y: u32| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 120]);
        let mut region = RgbImage::from_fn(w, h, truth);
        let on = |x: u32, y: u32| x > 100 && x < 2900 && (y as i32 - 350 - (x as i32 - 1500) / 20).abs() < 12;
        for y in 0..h {
            for x in 0..w {
                if on(x, y) {
                    region.put_pixel(x, y, image::Rgb([255, 255, 255]));
                }
            }
        }
        let mask: Vec<f32> = (0..w * h).map(|i| if on(i % w, i / w) { 1.0 } else { 0.0 }).collect();
        let t = std::time::Instant::now();
        let out = fill_tiled(&dir, &region, &mask, 512.0 / 700.0, &mut |_| true).unwrap();
        eprintln!("LaMa tiles: {:?}", t.elapsed());
        let s = out.width() as f32 / w as f32;
        let mut worst = 0.0f32;
        for x in (150..2850).step_by(50) {
            let y = (350 + (x as i32 - 1500) / 20) as u32;
            let p = out.get_pixel(((x as f32 * s) as u32).min(out.width() - 1), ((y as f32 * s) as u32).min(out.height() - 1));
            let q = truth(x, y);
            worst = worst.max((0..3).map(|c| (p[c] as f32 - q[c] as f32).abs()).fold(0.0, f32::max));
        }
        assert!(worst < 40.0, "largest deviation on the line {worst}");
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    /// Timing of loading and running separately: GRAINEO_TEST_LAMA=<folder>, GRAINEO_TEST_LAMA_THREADS=<n>.
    #[test]
    fn timing_load_and_run() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_LAMA").map(std::path::PathBuf::from) else { return };
        let threads: usize = std::env::var("GRAINEO_TEST_LAMA_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let n = SIDE as usize;
        let t = std::time::Instant::now();
        let plan = tract_onnx::onnx()
            .model_for_path(dir.join(MODEL))
            .unwrap()
            .with_input_fact(0, f32::fact([1, 3, n, n]).into())
            .unwrap()
            .with_input_fact(1, f32::fact([1, 1, n, n]).into())
            .unwrap();
        let parsed = t.elapsed();
        let plan = plan.into_optimized().unwrap().into_runnable().unwrap();
        let optimized = t.elapsed();
        let exec = if threads > 1 { tract_linalg_exec(threads) } else { tract_linalg::multithread::Executor::SingleThread };
        for i in 0..2 {
            let a = tract_ndarray::Array4::<f32>::zeros((1, 3, n, n));
            let b = tract_ndarray::Array4::<f32>::zeros((1, 1, n, n));
            let t2 = std::time::Instant::now();
            tract_linalg::multithread::multithread_tract_scope(exec.clone(), || plan.run(tvec!(a.into_tensor().into(), b.into_tensor().into())).unwrap());
            eprintln!("threads {threads} run {i}: {:?}", t2.elapsed());
        }
        eprintln!("parse {parsed:?}, parse+optimize {optimized:?}");
    }

    fn tract_linalg_exec(n: usize) -> tract_linalg::multithread::Executor {
        tract_linalg::multithread::Executor::multithread_with_name(n, "t")
    }
}
