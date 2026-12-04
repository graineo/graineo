//! File size of WebP against JPEG at the same quality: develops an X3F (default settings, own pipeline, as the JPEG
//! export), encodes it as JPEG (the export's encoder) and as WebP (`develop::webp`) over a range of qualities, decodes
//! both again and measures SSIM (luma, 8 × 8 windows) and PSNR against the 8-bit original. For every JPEG quality the
//! smallest WebP of at least the same SSIM is reported.
//!
//! `cargo run --release -p develop --example webp_size_study -- IMAGE.X3F [max-edge]`

use develop::{Rgb16, Session, Settings};
use image::ImageEncoder;

fn luma(rgb: &[u8]) -> Vec<f64> {
    rgb.chunks_exact(3).map(|p| 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64).collect()
}

fn ssim(a: &[u8], b: &[u8], w: usize, h: usize) -> f64 {
    let (a, b) = (luma(a), luma(b));
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut sum = 0.0;
    let mut n = 0;
    for by in (0..h.saturating_sub(8)).step_by(4) {
        for bx in (0..w.saturating_sub(8)).step_by(4) {
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in by..by + 8 {
                for x in bx..bx + 8 {
                    ma += a[y * w + x];
                    mb += b[y * w + x];
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            for y in by..by + 8 {
                for x in bx..bx + 8 {
                    let (da, db) = (a[y * w + x] - ma, b[y * w + x] - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            va /= 63.0;
            vb /= 63.0;
            cov /= 63.0;
            sum += ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1;
        }
    }
    sum / n as f64
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let mse = a.iter().zip(b).map(|(&x, &y)| (x as f64 - y as f64).powi(2)).sum::<f64>() / a.len() as f64;
    10.0 * (255.0f64 * 255.0 / mse.max(1e-12)).log10()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(path) = args.get(1) else {
        eprintln!("Usage: webp_size_study IMAGE.X3F [max-edge]");
        std::process::exit(2);
    };
    let mut session = Session::open(path).expect("open file");
    let s = Settings::default();
    let img = develop::geometry::apply(session.render_full_own(&s), &s, session.cal.orientation);
    let img = match args.get(2).and_then(|v| v.parse::<usize>().ok()) {
        Some(edge) if edge < img.width.max(img.height) => develop::export::apply_output_size(img, Some(develop::export::OutputSize::LongEdge(edge as u32)), develop::resize::ResizeFilter::default()),
        _ => img,
    };
    let Rgb16 { width: w, height: h, .. } = img;
    let original = img.to_rgb8();
    println!("{} — {w} × {h} px", std::path::Path::new(path).file_name().unwrap().to_string_lossy());
    let jpeg = |q: u8| {
        let t = std::time::Instant::now();
        let bytes = develop::jpeg_par::encode_rgb(&original, w as u16, h as u16, q, None).unwrap();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(&bytes));
        let px = d.decode().unwrap();
        (bytes.len(), ssim(&original, &px, w, h), psnr(&original, &px), ms)
    };
    let webp = |q: u8, lossless: bool| {
        let t = std::time::Instant::now();
        let bytes = develop::webp::encode(&img, graineo_color::Space::Srgb, develop::webp::Params { quality: q, lossless }).unwrap();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut px = vec![0u8; d.output_buffer_size().unwrap()];
        d.read_image(&mut px).unwrap();
        (bytes.len(), ssim(&original, &px, w, h), psnr(&original, &px), ms)
    };
    let webps: Vec<(u8, (usize, f64, f64, f64))> = (50..=100).step_by(2).map(|q| (q, webp(q, false))).collect();
    println!("{:>6} {:>10} {:>8} {:>7} | {:>6} {:>10} {:>8} {:>7} | {:>7}", "JPEG q", "bytes", "SSIM", "PSNR", "WebP q", "bytes", "SSIM", "PSNR", "WebP/JPEG");
    for q in [80u8, 85, 90, 92, 95] {
        let (jb, js, jp, _) = jpeg(q);
        let Some((wq, (wb, ws, wp, _))) = webps.iter().find(|(_, r)| r.1 >= js).copied() else {
            println!("{q:>6} {jb:>10} {js:>8.5} {jp:>7.2} | no WebP quality reaches this SSIM");
            continue;
        };
        println!("{q:>6} {jb:>10} {js:>8.5} {jp:>7.2} | {wq:>6} {wb:>10} {ws:>8.5} {wp:>7.2} | {:>6.0} %", wb as f64 / jb as f64 * 100.0);
    }
    let (lb, _, _, lms) = webp(90, true);
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(&mut png, image::codecs::png::CompressionType::Best, image::codecs::png::FilterType::Adaptive)
        .write_image(&original, w as u32, h as u32, image::ExtendedColorType::Rgb8)
        .unwrap();
    let png = png.len();
    println!("lossless WebP: {lb} bytes ({lms:.0} ms); PNG 8 bit: {png} bytes");
    let (_, _, _, jms) = jpeg(92);
    let (_, _, _, wms) = webp(90, false);
    println!("time: JPEG q92 {jms:.0} ms, WebP q90 {wms:.0} ms");
}
