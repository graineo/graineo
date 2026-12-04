//! Small renderings (thumbnails, variants, contact sheet) and crops without a stored sharpening statistic: before,
//! each rendered the whole 2.8 MP preview with film once more to measure it; now a small whole image measures on
//! itself and a crop waits for a canonical preview that is running.
//! `GRAINEO_BENCH_RAW=<file> cargo test -p rawdev --release --test detail_small -- --ignored --nocapture`

use std::time::{Duration, Instant};

fn settings() -> develop::Settings {
    let mut s = develop::Settings::default();
    s.sharpen = 1.0;
    s.sharpen_method = develop::detail_sharpen::Method::HaloFree;
    s.film.active = true;
    s
}

fn cpu_ms() -> f64 {
    let mut u: libc_rusage = unsafe { std::mem::zeroed() };
    unsafe { getrusage(0, &mut u) };
    (u.ru_utime.0 + u.ru_stime.0) as f64 * 1000.0 + (u.ru_utime.1 + u.ru_stime.1) as f64 / 1000.0
}

#[repr(C)]
struct libc_rusage {
    ru_utime: (i64, i32),
    ru_stime: (i64, i32),
    rest: [i64; 14],
}

#[allow(improper_ctypes)]
extern "C" {
    fn getrusage(who: i32, usage: *mut libc_rusage) -> i32;
}

/// Largest difference of two 8-bit images (per channel) and the share of differing values.
fn diff(a: &[u8], b: &[u8]) -> (u8, f64) {
    let max = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
    let n = a.iter().zip(b).filter(|(x, y)| x != y).count();
    (max, n as f64 / a.len().max(1) as f64)
}

#[test]
#[ignore]
fn small_renderings_need_no_second_preview() {
    let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    let mut s = settings();
    // thumbnail stage (as the contact sheet and the variants use it)
    let st = doc.small(&s, 512);
    for round in 0..3 {
        s.exposure = 0.1 * (round + 1) as f64; // a new state each round: nothing stored for it
        let (t, c) = (Instant::now(), cpu_ms());
        let small = doc.render_stage(&st, &s);
        println!("small {}×{} without stored value: {:.0?}, CPU {:.0} ms", st.w, st.h, t.elapsed(), cpu_ms() - c);
        // the earlier behaviour: render the canonical preview first, then the thumbnail reads its value
        let (t, c) = (Instant::now(), cpu_ms());
        drop(doc.render_preview(&s));
        let canonical = doc.render_stage(&st, &s);
        println!("  before (preview + small): {:.0?}, CPU {:.0} ms", t.elapsed(), cpu_ms() - c);
        let (max, share) = diff(&small.to_rgb8(), &canonical.to_rgb8());
        println!("  difference to the canonical statistic: max {max}/255, {:.3} % of the values", share * 100.0);
        assert!(max <= 3, "a thumbnail measured on itself must look the same");
    }
    // repeated canonical preview of the same state: the statistic is not measured again
    let t = Instant::now();
    drop(doc.render_preview(&s));
    println!("preview again (same state): {:.0?}", t.elapsed());
}

/// A crop asked for while the canonical preview of the same state runs waits for its value instead of rendering a
/// second preview; the result is the same as with the value stored before.
#[test]
#[ignore]
fn crop_waits_for_the_running_preview() {
    let Ok(p) = std::env::var("GRAINEO_BENCH_RAW") else { return };
    let doc = std::sync::Arc::new(rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap());
    let mut s = settings();
    s.exposure = 0.37;
    let region = [1000, 800, 512, 512];
    let d = doc.clone();
    let s2 = s.clone();
    let (t, c) = (Instant::now(), cpu_ms());
    let preview = std::thread::spawn(move || drop(d.render_preview(&s2)));
    std::thread::sleep(Duration::from_millis(20));
    let crop = doc.render_region(&s, region).unwrap();
    preview.join().unwrap();
    println!("preview and crop together: {:.0?}, CPU {:.0} ms", t.elapsed(), cpu_ms() - c);
    let again = doc.render_region(&s, region).unwrap();
    assert_eq!(crop.to_rgb8(), again.to_rgb8(), "the crop used the canonical value");
}
