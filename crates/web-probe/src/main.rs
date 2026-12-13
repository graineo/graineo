//! Headless measurement program of the browser probe (docs: plan of the web version, phase 0).
//!
//! Develops one photo with the engine crates only (no library, no GPU) and prints, per stage, the time and the
//! memory in use so far, plus checksums of the results. The same source runs natively (comparison), under a WASI
//! runtime (`wasm32-wasip1`, e.g. wasmtime) and in a browser worker (same wasm with a small WASI layer in JS).
//!
//! ```text
//! web-probe x3f <file.X3F> [<out dir>]   Sigma: open, first preview, exact base (checksum as `spphash`), full image
//! web-probe raw <file>     [<out dir>]   other RAWs (rawdev): open, preview stage, slider renders, full image
//! web-probe compare <a.ppm> <b.ppm>      ΔE00 between two outputs (sRGB, 16 bit)
//! ```
//!
//! Builds (stable toolchain): natively as usual; `--target wasm32-wasip1` for wasmtime or V8 (`web/run-v8.mjs`,
//! Node's WASI); the two browser packages (`wasm32-wasip1-threads`, with and without Relaxed SIMD, cargo profile
//! `web`, wasm-opt) with `scripts/build-web.sh` (`web/`: page that picks the package, worker with a small WASI +
//! wasi-threads layer, local server with COOP/COEP, headless Chrome run).
//! On wasm: `--cfg graineo_wasm_fast_fma` (unfused multiply-add in the Merrill path, see `x3f_sys::wasm_fma`; with
//! `-C target-feature=+relaxed-simd` the relaxed multiply-add for Chrome), `--cfg 'graineo_wasm_unfused="<group>"'`
//! or `--cfg graineo_wasm_fma_select` (env `GRAINEO_WASM_UNFUSED`) for measuring single groups. Scripts for the
//! measurements: `scripts/` (series.sh, summarize.py, fma-groups.sh, profile-top.py).
//!
//! Output lines (tab separated): `STAGE name ms memory-MB`, `HASH name hex`, `SIZE name w h`, `SLIDER ms…`.
//! Memory: on wasm the size of the linear memory (it only grows, so it is the peak so far), natively the peak
//! resident size of the process.

use std::path::{Path, PathBuf};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    pools::set_gpu_allowed(false);
    let r = match args.get(1).map(String::as_str) {
        Some("x3f") => x3f(Path::new(args.get(2).expect("file missing")), args.get(3).map(PathBuf::from)),
        Some("raw") => raw(Path::new(args.get(2).expect("file missing")), args.get(3).map(PathBuf::from)),
        Some("compare") => compare(Path::new(args.get(2).expect("first image missing")), Path::new(args.get(3).expect("second image missing"))),
        _ => Err("usage: web-probe x3f|raw <file> [<out dir>] | compare <a.ppm> <b.ppm>".into()),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// Memory in MB: wasm linear memory size (= peak, it never shrinks) or the native peak resident size.
fn memory_mb() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        (core::arch::wasm32::memory_size::<0>() * 65536) as f64 / 1e6
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    {
        // SAFETY: getrusage fills the zeroed struct
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        // macOS reports bytes, Linux kilobytes
        let bytes = if cfg!(target_os = "macos") { u.ru_maxrss as f64 } else { u.ru_maxrss as f64 * 1024.0 };
        bytes / 1e6
    }
    #[cfg(not(any(unix, target_arch = "wasm32")))]
    {
        0.0
    }
}

struct Clock(Instant);

impl Clock {
    fn start() -> Self {
        Clock(Instant::now())
    }

    /// Print the stage and restart the clock.
    fn stage(&mut self, name: &str) -> f64 {
        let ms = self.0.elapsed().as_secs_f64() * 1000.0;
        println!("STAGE\t{name}\t{ms:.0}\t{:.0}", memory_mb());
        self.0 = Instant::now();
        ms
    }
}

/// FNV-1a over the bit patterns (same as `graineo-dev spphash` for f32 data).
fn fnv_f32(data: &[f32]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for v in data {
        for b in v.to_bits().to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    h
}

fn fnv_u16(data: &[u16]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for v in data {
        for b in v.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// 16-bit binary PPM.
fn write_ppm(img: &develop::Rgb16, path: &Path) -> Result<(), String> {
    let mut b = format!("P6\n{} {}\n65535\n", img.width, img.height).into_bytes();
    b.extend(img.data.iter().flat_map(|v| v.to_be_bytes()));
    std::fs::write(path, b).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_ppm(path: &Path) -> Result<(usize, usize, Vec<u16>), String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // header: P6, width, height, maxval, each followed by one whitespace
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while b.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        let s = i;
        while b.get(i).is_some_and(|c| !c.is_ascii_whitespace()) {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&b[s..i]).to_string());
    }
    i += 1;
    let (w, h): (usize, usize) = (fields[1].parse().map_err(|_| "width")?, fields[2].parse().map_err(|_| "height")?);
    let px = b[i..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>();
    if px.len() != w * h * 3 {
        return Err(format!("{}: wrong size", path.display()));
    }
    Ok((w, h, px))
}

fn out_path(dir: &Option<PathBuf>, file: &Path, what: &str) -> Option<PathBuf> {
    let stem = file.file_stem()?.to_string_lossy().to_string();
    let target = if cfg!(target_arch = "wasm32") { "wasm" } else { "native" };
    dir.as_ref().map(|d| d.join(format!("{stem}-{what}-{target}.ppm")))
}

/// Sigma X3F: the stages of opening a photo in the app (the exact base is what `graineo-dev spphash` checks).
fn x3f(file: &Path, out: Option<PathBuf>) -> Result<(), String> {
    let total = Instant::now();
    let mut c = Clock::start();
    let mut session = develop::Session::open(file).map_err(|e| e.to_string())?;
    c.stage("open");
    let s = develop::Settings::default();
    let (small, factor) = session.preview_linear(2000);
    let preview = develop::session::Preview::developed(small, factor, &session.cal, &s);
    let img = preview.render(&session.cal, &s);
    c.stage("first-preview");
    println!("SIZE\tpreview\t{}\t{}", img.width, img.height);
    println!("HASH\tpreview\t{:016x}", fnv_u16(&img.data));
    if let Some(p) = out_path(&out, file, "preview") {
        write_ppm(&img, &p)?;
    }
    drop(img);
    let base = develop::spp::working(file, None)?;
    c.stage("exact-base");
    println!("SIZE\tbase\t{}\t{}", base.width, base.height);
    println!("HASH\tspphash\t{:016x}", fnv_f32(&base.data));
    drop(base);
    let full = session.render_full(&s);
    c.stage("full-image");
    println!("SIZE\tfull\t{}\t{}", full.width, full.height);
    println!("HASH\tfull\t{:016x}", fnv_u16(&full.data));
    if let Some(p) = out_path(&out, file, "full") {
        write_ppm(&full, &p)?;
    }
    println!("TOTAL\t{:.0}\t{:.0}", total.elapsed().as_secs_f64() * 1000.0, memory_mb());
    Ok(())
}

/// Other RAWs through rawdev, as the app opens them: document, preview stage (noise, lens), slider renders on the
/// preview (exposure changed each time, as when dragging), full resolution.
fn raw(file: &Path, out: Option<PathBuf>) -> Result<(), String> {
    let total = Instant::now();
    let mut c = Clock::start();
    let s = develop::Settings::default();
    let doc = rawdev::RawDoc::open_for(file, &s, &|| true)?.ok_or("cancelled")?;
    c.stage("open");
    let st = doc.preview_stage(&s);
    c.stage("preview-stage");
    let mut times = Vec::new();
    let mut first = None;
    for k in 0..9 {
        let mut s2 = s.clone();
        s2.exposure += 0.01 * k as f64;
        let t = Instant::now();
        let img = doc.render_stage(&st, &s2);
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        if k == 0 {
            first = Some(img);
        }
    }
    let img = first.ok_or("no preview")?;
    c.stage("slider-renders");
    // first render = what the user sees first (open + stage + one render)
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    println!("SLIDER\tfirst {:.0}\tmedian {:.0}\tp95 {:.0}\tmax {:.0}", times[0], sorted[sorted.len() / 2], sorted[(sorted.len() * 95).div_ceil(100) - 1], sorted[sorted.len() - 1]);
    println!("SIZE\tpreview\t{}\t{}", img.width, img.height);
    println!("HASH\tpreview\t{:016x}", fnv_u16(&img.data));
    if let Some(p) = out_path(&out, file, "preview") {
        write_ppm(&img, &p)?;
    }
    drop(img);
    drop(st);
    let full = doc.render_full(&s)?;
    c.stage("full-image");
    println!("SIZE\tfull\t{}\t{}", full.width, full.height);
    println!("HASH\tfull\t{:016x}", fnv_u16(&full.data));
    if let Some(p) = out_path(&out, file, "full") {
        write_ppm(&full, &p)?;
    }
    println!("TOTAL\t{:.0}\t{:.0}", total.elapsed().as_secs_f64() * 1000.0, memory_mb());
    Ok(())
}

/// sRGB (16 bit) → CIELAB (D65).
fn lab(p: [u16; 3]) -> [f64; 3] {
    let lin = |v: u16| {
        let c = v as f64 / 65535.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000.
fn de00(a: [f64; 3], b: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let (l1, a1, b1) = (a[0], a[1], a[2]);
    let (l2, a2, b2) = (b[0], b[1], b[2]);
    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let cm = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = ((a1p * a1p + b1 * b1).sqrt(), (a2p * a2p + b2 * b2).sqrt());
    let hue = |b: f64, a: f64| {
        let h = b.atan2(a);
        if h < 0.0 { h + 2.0 * PI } else { h }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let mut dh = h2p - h1p;
    if c1p * c2p == 0.0 {
        dh = 0.0;
    } else if dh > PI {
        dh -= 2.0 * PI;
    } else if dh < -PI {
        dh += 2.0 * PI;
    }
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0).sin();
    let lm = (l1 + l2) / 2.0;
    let cmp = (c1p + c2p) / 2.0;
    let hm = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= PI {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 2.0 * PI {
        (h1p + h2p + 2.0 * PI) / 2.0
    } else {
        (h1p + h2p - 2.0 * PI) / 2.0
    };
    let t = 1.0 - 0.17 * (hm - PI / 6.0).cos() + 0.24 * (2.0 * hm).cos() + 0.32 * (3.0 * hm + PI / 30.0).cos() - 0.20 * (4.0 * hm - 63.0 * PI / 180.0).cos();
    let dtheta = 30.0 * PI / 180.0 * (-((hm * 180.0 / PI - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cmp.powi(7) / (cmp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cmp;
    let sh = 1.0 + 0.015 * cmp * t;
    let rt = -(2.0 * dtheta).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).sqrt()
}

fn compare(a: &Path, b: &Path) -> Result<(), String> {
    let (wa, ha, pa) = read_ppm(a)?;
    let (wb, hb, pb) = read_ppm(b)?;
    if (wa, ha) != (wb, hb) {
        return Err(format!("sizes differ: {wa}×{ha} vs {wb}×{hb}"));
    }
    let n = wa * ha;
    let mut de: Vec<f64> = Vec::with_capacity(n);
    let mut equal_px = 0usize;
    let mut max_code = 0u16;
    for (x, y) in pa.chunks_exact(3).zip(pb.chunks_exact(3)) {
        if x == y {
            equal_px += 1;
            de.push(0.0);
            continue;
        }
        for c in 0..3 {
            max_code = max_code.max(x[c].abs_diff(y[c]));
        }
        de.push(de00(lab([x[0], x[1], x[2]]), lab([y[0], y[1], y[2]])));
    }
    let mean = de.iter().sum::<f64>() / n as f64;
    de.sort_by(|a, b| a.total_cmp(b));
    let q = |f: f64| de[((n as f64 * f) as usize).min(n - 1)];
    println!(
        "COMPARE\t{wa}×{ha}\tidentical pixels {:.4} %\tmax code diff {max_code}/65535\tΔE00 mean {mean:.5}\tp99 {:.4}\tp99.9 {:.4}\tmax {:.4}",
        equal_px as f64 * 100.0 / n as f64,
        q(0.99),
        q(0.999),
        de[n - 1]
    );
    Ok(())
}
