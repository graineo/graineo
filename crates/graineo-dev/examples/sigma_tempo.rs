//! Timing of the Merrill base in the app's order (not part of the app): opening until the base, slider moves that
//! recompute the base (noise luminance/colour, Foveon detail, colour mode), switching photos, peak memory.
//!
//! Usage: `sigma_tempo <mode> <X3F…>`, environment `THREADS` (pool size, default 5 = the app's base pool), `RUNS`.
//! Modes:
//! - `open <file>`: open the session, first base (GPU unless `CPU=1`); run once per process (cold caches)
//! - `first <file>`: open, then the first preview (`preview_linear` + `Preview::developed_at`, as the app's prepare
//!   job; `PREVIEW_NR=0`: without the own noise reduction) on a second pool alongside the first base; times to the
//!   first picture and to the base
//! - `slider <file>`: base, then every slider variant `RUNS` times in turn (each call is a change), GPU and CPU
//! - `switch <a> <b>`: a, b, back to a, forward to b (`RUNS` times), sessions and bases like the app keeps them
//! - `mem <files…>`: open all files, base for each (kept), one slider change on the last; peak RSS
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use develop::{Session, Settings, SppKey};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn med(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn load() -> f64 {
    let mut l = [0f64; 3];
    unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
    l[0]
}

fn cpu() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    (t(u.ru_utime) + t(u.ru_stime)) * 1e3
}

fn peak_mb() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    // bytes on macOS, kilobytes on Linux
    if cfg!(target_os = "macos") { u.ru_maxrss as f64 / 1e6 } else { u.ru_maxrss as f64 / 1e3 }
}

#[derive(Default)]
struct Rec {
    rows: Vec<(String, Vec<f64>, Vec<f64>)>,
}

impl Rec {
    fn time<R>(&mut self, name: &str, f: impl FnOnce() -> R) -> R {
        let c = cpu();
        let t = Instant::now();
        let r = f();
        let (w, c) = (ms(t), cpu() - c);
        match self.rows.iter_mut().find(|r| r.0 == name) {
            Some(r) => {
                r.1.push(w);
                r.2.push(c);
            }
            None => self.rows.push((name.to_string(), vec![w], vec![c])),
        }
        r
    }

    fn print(&self) {
        for (n, w, c) in &self.rows {
            println!(
                "{n:<40} wall {:>8.1} ms  cpu {:>8.1} ms  n {}  runs {:?}",
                med(w),
                med(c),
                w.len(),
                w.iter().map(|v| v.round() as i64).collect::<Vec<_>>()
            );
        }
    }
}

fn base(path: &Path, key: &SppKey, gpu: bool) -> develop::Linear {
    pools::set_gpu_allowed(gpu);
    let r = develop::spp::working_key(path, &key.with_engine(develop::spp::engine(gpu)), &AtomicBool::new(false)).unwrap();
    pools::set_gpu_allowed(true);
    r
}

fn hash(lin: &develop::Linear) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for v in &lin.data {
        for b in v.to_bits().to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    if let Some(d) = &lin.detail {
        for v in &d.l {
            for b in v.to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
    }
    h
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mode = a[1].as_str();
    let files: Vec<&Path> = a[2..].iter().map(Path::new).collect();
    let threads: usize = std::env::var("THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let runs: usize = std::env::var("RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
    let s = Settings::default();
    let mut rec = Rec::default();
    println!("mode {mode} pool {threads} runs {runs} load start {:.1}", load());
    match mode {
        "open" => {
            let path = files[0];
            let gpu = std::env::var("CPU").as_deref() != Ok("1");
            let key = s.spp_key(path);
            let t = Instant::now();
            let session = rec.time("open: Session::open", || pool.install(|| Session::open(path).unwrap()));
            let lin = rec.time(if gpu { "open: first base GPU" } else { "open: first base CPU" }, || pool.install(|| base(path, &key, gpu)));
            println!("open until base {:.1} ms, hash {:016x}", ms(t), hash(&lin));
            drop(session);
        }
        "first" => {
            let path = files[0];
            let key = s.spp_key(path);
            let mut prev = s.clone();
            prev.denoise = std::env::var("PREVIEW_NR").as_deref() != Ok("0");
            let other = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            let t = Instant::now();
            let session = pool.install(|| Session::open(path).unwrap());
            let opened = ms(t);
            let c = cpu();
            let (first, lin) = std::thread::scope(|scope| {
                let preview = scope.spawn(|| {
                    other.install(|| {
                        let (small, factor) = session.preview_linear(develop::detail_stats::MEASURE_EDGE);
                        let small = session.with_highlights(small, factor);
                        let p = develop::session::Preview::developed_at(small, factor, &session.cal, &prev, path);
                        std::hint::black_box(&p);
                        ms(t)
                    })
                });
                let lin = pool.install(|| base(path, &key, true));
                let done = ms(t);
                (preview.join().unwrap(), (lin, done))
            });
            let (lin, done) = lin;
            println!(
                "first: opened {opened:.1} ms, first picture {first:.1} ms (own NR {}), base {:.1} ms, cpu {:.0} ms, hash {:016x}",
                prev.denoise,
                done,
                cpu() - c,
                hash(&lin)
            );
        }
        "slider" => {
            let path = files[0];
            let _session = pool.install(|| Session::open(path).unwrap());
            let k0 = s.spp_key(path);
            let variants: Vec<(&str, SppKey)> = vec![
                ("noise luminance +1", SppKey { nr: (k0.nr.0 + 1, k0.nr.1), ..k0.clone() }),
                ("noise colour +1", SppKey { nr: (k0.nr.0, k0.nr.1 + 1), ..k0.clone() }),
                ("Foveon detail fine 130", SppKey { texture: [130, k0.texture[1]], ..k0.clone() }),
                ("colour mode Vivid", SppKey { mode: Some("Vivid".into()), ..k0.clone() }),
            ];
            println!("key {k0:?}");
            for gpu in [true, false] {
                let tag = if gpu { "GPU" } else { "CPU" };
                let first = rec.time(&format!("{tag} first base"), || pool.install(|| base(path, &k0, gpu)));
                println!("{tag} base hash {:016x}", hash(&first));
                for run in 0..runs {
                    for (name, k) in &variants {
                        let lin = rec.time(&format!("{tag} slider: {name}"), || pool.install(|| base(path, k, gpu)));
                        if run == 0 {
                            println!("{tag} {name} hash {:016x}", hash(&lin));
                        }
                        let back = rec.time(&format!("{tag} slider: back to default"), || pool.install(|| base(path, &k0, gpu)));
                        if run == 0 {
                            println!("{tag} back hash {:016x}", hash(&back));
                        }
                    }
                }
            }
        }
        "switch" => {
            let (pa, pb) = (files[0], files[1]);
            let (ka, kb) = (s.spp_key(pa), s.spp_key(pb));
            let step = |rec: &mut Rec, name: &str, p: &Path, k: &SppKey| {
                rec.time(name, || {
                    pool.install(|| {
                        let session = Session::open(p).unwrap();
                        let lin = base(p, k, true);
                        session.install_spp(k.clone(), lin);
                        session
                    })
                })
            };
            step(&mut rec, "first: a", pa, &ka);
            step(&mut rec, "first: b", pb, &kb);
            for _ in 0..runs {
                step(&mut rec, "switch back to a", pa, &ka);
                step(&mut rec, "switch forward to b", pb, &kb);
            }
        }
        "mem" => {
            let mut keep = Vec::new();
            for p in &files {
                let k = s.spp_key(p);
                let session = rec.time("open + base GPU", || {
                    pool.install(|| {
                        let session = Session::open(p).unwrap();
                        session.install_spp(k.clone(), base(p, &k, true));
                        session
                    })
                });
                keep.push(session);
                println!("after {} photo(s): peak {:.0} MB, kept preparations {:.0} MB", keep.len(), peak_mb(), develop::merrill_source::kept_bytes() as f64 / 1e6);
            }
            let p = *files.last().unwrap();
            let k0 = s.spp_key(p);
            let k = SppKey { nr: (k0.nr.0 + 1, k0.nr.1), ..k0.clone() };
            rec.time("slider on the last (GPU)", || pool.install(|| drop(base(p, &k, true))));
            rec.time("slider on the last (CPU)", || pool.install(|| drop(base(p, &k, false))));
            rec.time("slider back (CPU)", || pool.install(|| drop(base(p, &k0, false))));
            println!("after sliders: peak {:.0} MB, kept preparations and tile stand {:.0} MB", peak_mb(), develop::merrill_source::kept_bytes() as f64 / 1e6);
        }
        _ => panic!("unknown mode {mode}"),
    }
    rec.print();
    println!("peak RSS {:.0} MB, load end {:.1}", peak_mb(), load());
}
