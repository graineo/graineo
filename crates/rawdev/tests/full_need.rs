//! The memory estimate of preparing the full resolution (`RawDoc::full_need`, one source in `pools::need`) against
//! what it really takes: the peak of the process footprint (macOS: physical footprint, graphics memory included) and of
//! the card's memory book while the full resolution is prepared the way the app does it ahead (`Job::PrepareFull`:
//! `full_base_for` + `full_stage`), for a finished image with its decoded pixels held (strong computers) and given back
//! (weak computers), and for RAWs; with the default settings and with noise reduction off. The estimate must never be
//! below the measurement and at most 1.5 × above it (plus 64 MB for the noise of the footprint).
//!
//! Every case runs in a process of its own (the allocator keeps freed memory: a second case in the same process would
//! measure too little). Runs only with `GRAINEO_TEST_NEED_PHOTOS=<folder>` (copies; no photos with people): every
//! JPEG/TIFF/HEIC/RAF/DNG in it. `GRAINEO_GPU=0` measures the processor path.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

#[cfg(target_os = "macos")]
extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

/// Gives memory freed before back to the system, so that the next peak is not hidden in reused pages.
fn relieve() {
    #[cfg(target_os = "macos")]
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

/// Peak of footprint and card book while `f` runs, above their values right before it.
fn peak<T>(f: impl FnOnce() -> T) -> (T, u64, u64) {
    relieve();
    let mem = || library::platform::info::process_memory().unwrap_or(0);
    let card = || pools::gpu_device::opened().map_or(0, |d| d.ledger.used());
    let (m0, c0) = (mem(), card());
    let (pm, pc, stop) = (Arc::new(AtomicU64::new(m0)), Arc::new(AtomicU64::new(c0)), Arc::new(AtomicBool::new(false)));
    let t = {
        let (pm, pc, stop) = (pm.clone(), pc.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                pm.fetch_max(mem(), Ordering::Relaxed);
                pc.fetch_max(card(), Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        })
    };
    let r = f();
    pm.fetch_max(mem(), Ordering::Relaxed);
    pc.fetch_max(card(), Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
    (r, pm.load(Ordering::Relaxed).saturating_sub(m0), pc.load(Ordering::Relaxed).saturating_sub(c0))
}

fn photos() -> Vec<PathBuf> {
    let Ok(dir) = std::env::var("GRAINEO_TEST_NEED_PHOTOS") else { return Vec::new() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.retain(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["jpg", "jpeg", "tif", "tiff", "heic", "raf", "dng", "cr2", "cr3", "arw", "x3f"].contains(&e.to_ascii_lowercase().as_str())));
    v.sort();
    v
}

const MB: f64 = 1e6;
/// footprint noise (allocator, thread stacks)
const SLACK: u64 = 64_000_000;

fn settings(plain: bool) -> develop::Settings {
    let mut s = develop::Settings::default();
    if plain {
        (s.raw.nr_luma, s.raw.nr_color) = (0.0, 0.0);
    }
    s
}

/// One case in this process (`GRAINEO_TEST_NEED_CASE=<file>|<held 0/1>|<plain 0/1>`): prints a line `NEED …`.
#[test]
fn measure_one_case() {
    let Ok(case) = std::env::var("GRAINEO_TEST_NEED_CASE") else { return };
    let parts: Vec<&str> = case.split('|').collect();
    let (p, held, plain) = (Path::new(parts[0]), parts[1] == "1", parts[2] == "1");
    let s = settings(plain);
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f")) {
        // Sigma's exact base (`Job::Spp`), Merrill or Quattro
        let key = s.spp_key(p);
        let way = if key.prepared { pools::need::Way::Quattro } else { pools::need::Way::Merrill };
        let cancel = AtomicBool::new(false);
        let (base, ram, card) = peak(|| develop::spp::working_key(p, &key, &cancel));
        let base = base.unwrap_or_else(|e| panic!("base of {}: {e}", p.display()));
        let px = (base.width * base.height) as u64;
        let need = pools::need::full_resolution(way, pools::gpu_allowed(), px);
        println!("NEED {px} {ram} {card} {} {} {way:?}", need.ram, need.card);
        return;
    }
    let doc = rawdev::RawDoc::open(p, &|| true).unwrap().unwrap();
    if !held {
        doc.drop_decoded_full();
    }
    let need = doc.full_need(&s);
    let way = doc.full_need_way(&s);
    let px = doc.full_size[0] * doc.full_size[1];
    let (ok, ram, card) = peak(|| doc.full_base_for(&s).is_ok() && doc.full_stage(&s).is_ok());
    assert!(ok, "full resolution of {}", p.display());
    println!("NEED {px} {ram} {card} {} {} {way:?}", need.ram, need.card);
    // the whole image of the zoomed view on top of it (`Job::RenderFull`: output whole, 8-bit copy with its half level)
    let whole = doc.whole_need(&s);
    let (img, ram, card) = peak(|| {
        let img = doc.render_full(&s).unwrap();
        let rgb: Vec<u8> = img.data.iter().map(|v| (v >> 8) as u8).collect();
        let half: Vec<u8> = rgb.iter().step_by(4).copied().collect();
        (img.width, rgb.len() + half.len())
    });
    assert!(img.0 > 0);
    println!("NEED {px} {ram} {card} {} {} WholeImage", whole.ram, whole.card);
}

#[test]
fn full_resolution_need_is_measured_not_guessed() {
    let files = photos();
    if files.is_empty() || std::env::var_os("GRAINEO_TEST_NEED_CASE").is_some() {
        eprintln!("GRAINEO_TEST_NEED_PHOTOS not set, skipped");
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let mut bad = Vec::new();
    for plain in [false, true] {
        for p in &files {
            let finished = rawdev::is_image(p);
            for held in if finished { vec![true, false] } else { vec![true] } {
                let out = std::process::Command::new(&exe)
                    .args(["--exact", "measure_one_case", "--nocapture", "--test-threads=1"])
                    .env("GRAINEO_TEST_NEED_CASE", format!("{}|{}|{}", p.display(), held as u8, plain as u8))
                    .output()
                    .unwrap();
                let text = String::from_utf8_lossy(&out.stdout);
                let lines: Vec<&str> = text.lines().filter_map(|l| l.find("NEED ").map(|i| &l[i..])).collect();
                assert!(!lines.is_empty(), "{}: no result\n{text}\n{}", p.display(), String::from_utf8_lossy(&out.stderr));
                for line in lines {
                let f: Vec<&str> = line.split_whitespace().collect();
                let n = |i: usize| f[i].parse::<u64>().unwrap();
                let (px, ram, card, eram, ecard) = (n(1), n(2), n(3), n(4), n(5));
                let name = format!("{} ({}{})", p.file_name().unwrap().to_string_lossy(), if plain { "noise reduction off" } else { "default settings" }, if finished { if held { ", decoded held" } else { ", decoded given back" } } else { "" });
                let measured = ram.max(card);
                eprintln!(
                    "{name}: {:.1} MP {}; measured {:.0} MB ({:.1} B/px), card book {:.0} MB; estimate {:.0} MB ({:.2}×), card {:.0} MB",
                    px as f64 / 1e6,
                    f[6..].join(" "),
                    measured as f64 / MB,
                    measured as f64 / px as f64,
                    card as f64 / MB,
                    eram as f64 / MB,
                    eram as f64 / measured.max(1) as f64,
                    ecard as f64 / MB
                );
                if eram + SLACK < measured {
                    bad.push(format!("{name}: estimate {eram} below the measurement {measured}"));
                }
                // the whole image comes right after the preparation in the same process: its peak can hide in memory
                // the preparation freed (measured 0–4 B/px for a 50-MP JPEG with noise reduction), so only "never
                // below" holds for it
                let whole = f[6] == "WholeImage";
                if !whole && eram as f64 > 1.5 * measured as f64 + SLACK as f64 {
                    bad.push(format!("{name}: estimate {eram} more than 1.5 × the measurement {measured}"));
                }
                if ecard + SLACK < card {
                    bad.push(format!("{name}: card estimate {ecard} below the book {card}"));
                }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
