//! Measures the export doubling ("2× hochrechnen", `develop::upscale`) on an X3F and writes 100 % crops for a visual
//! comparison: nearest neighbour (pixel doubling), bicubic (Catmull-Rom on the encoded values, the usual way) and the
//! export's Lanczos-3 in linear light with the overshoot limit.
//!
//! `cargo run --release -p develop --example upscale_check -- <file.X3F> <output folder> [crop x,y,w,h as fractions]`
//! Prints the time of the doubling and the peak memory of the process before and after it.

use develop::{resize, upscale, Rgb16, Session, Settings};

fn peak_mb() -> f64 {
    // SAFETY: getrusage fills the plain struct it is given
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    // bytes on macOS, kilobytes on Linux
    if cfg!(target_os = "macos") {
        u.ru_maxrss as f64 / 1e6
    } else {
        u.ru_maxrss as f64 / 1e3
    }
}

fn crop(img: &Rgb16, x: usize, y: usize, w: usize, h: usize) -> Rgb16 {
    let mut data = Vec::with_capacity(w * h * 3);
    for row in y..y + h {
        data.extend_from_slice(&img.data[(row * img.width + x) * 3..(row * img.width + x + w) * 3]);
    }
    Rgb16 { width: w, height: h, data }
}

fn nearest2(img: &Rgb16) -> Rgb16 {
    let (w, h) = (img.width * 2, img.height * 2);
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let i = ((y / 2) * img.width + x / 2) * 3;
            data.extend_from_slice(&img.data[i..i + 3]);
        }
    }
    Rgb16 { width: w, height: h, data }
}

/// Share of the output values (green) beyond the min/max of the 2×2 source pixels around them by more than 1 % of
/// full scale, and the mean absolute difference of horizontal neighbours (green, in 16-bit steps) as a sharpness figure.
fn metrics(src: &Rgb16, big: &Rgb16) -> (f64, f64) {
    let (w, h) = (src.width, src.height);
    let g = |i: &Rgb16, x: usize, y: usize| i.data[(y * i.width + x) * 3 + 1] as i32;
    let (mut over, mut n, mut sharp) = (0u64, 0u64, 0f64);
    for oy in (2..2 * h - 2).step_by(3) {
        for ox in (2..2 * w - 2).step_by(3) {
            let (sx, sy) = (if ox % 2 == 0 { ox / 2 - 1 } else { ox / 2 }, if oy % 2 == 0 { oy / 2 - 1 } else { oy / 2 });
            let around = [g(src, sx, sy), g(src, sx + 1, sy), g(src, sx, sy + 1), g(src, sx + 1, sy + 1)];
            let v = g(big, ox, oy);
            let (lo, hi) = (*around.iter().min().unwrap(), *around.iter().max().unwrap());
            if v < lo - 655 || v > hi + 655 {
                over += 1;
            }
            sharp += (g(big, ox + 1, oy) - v).abs() as f64;
            n += 1;
        }
    }
    (over as f64 / n as f64, sharp / n as f64)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(file), Some(out)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: upscale_check <file.X3F> <output folder> [x,y,w,h fractions]");
        std::process::exit(2);
    };
    let frac: Vec<f64> = args.get(3).map(|a| a.split(',').filter_map(|v| v.parse().ok()).collect()).unwrap_or_else(|| vec![0.45, 0.45, 0.1, 0.1]);
    let out = std::path::Path::new(out);
    std::fs::create_dir_all(out).expect("output folder");
    let mut session = Session::open(file).expect("open");
    let s = Settings::default();
    let t = std::time::Instant::now();
    let img = session.render_full(&s).expect("exact base");
    println!("source {}×{} ({:.1} MP), rendered in {:.1?}", img.width, img.height, (img.width * img.height) as f64 / 1e6, t.elapsed());
    session.release_heavy();
    let before = peak_mb();
    let t = std::time::Instant::now();
    let big = upscale::double(&img, graineo_color::Space::Srgb);
    let dt = t.elapsed();
    let after = peak_mb();
    println!(
        "2×: {}×{} ({:.1} MP) in {:.2?}; peak memory {:.0} MB before, {:.0} MB after (result {:.0} MB)",
        big.width,
        big.height,
        (big.width * big.height) as f64 / 1e6,
        dt,
        before,
        after,
        (big.data.len() * 2) as f64 / 1e6
    );
    let t = std::time::Instant::now();
    let bicubic = resize::resize_cpu(&img, img.width * 2, img.height * 2, resize::ResizeFilter::Balanced);
    println!("bicubic 2× (comparison) in {:.2?}", t.elapsed());
    for (name, i) in [("bicubic", &bicubic), ("lanczos-linear", &big)] {
        let (over, sharp) = metrics(&img, i);
        println!("{name}: {:.2} % of the values outside the 2×2 source range (overshoot), mean edge strength {sharp:.1}", over * 100.0);
    }
    let (x, y) = ((frac[0] * img.width as f64) as usize, (frac[1] * img.height as f64) as usize);
    let (w, h) = ((frac[2] * img.width as f64) as usize, (frac[3] * img.height as f64) as usize);
    let stem = std::path::Path::new(file).file_stem().unwrap().to_string_lossy().to_string();
    let write = |name: &str, i: &Rgb16| develop::png16::write(i, &out.join(format!("{stem}-{name}.png")), None).expect("write");
    write("source-100", &crop(&img, x, y, w, h));
    write("2x-nearest", &nearest2(&crop(&img, x, y, w, h)));
    write("2x-bicubic", &crop(&bicubic, 2 * x, 2 * y, 2 * w, 2 * h));
    write("2x-lanczos-linear", &crop(&big, 2 * x, 2 * y, 2 * w, 2 * h));
    println!("crops written to {}", out.display());
}
