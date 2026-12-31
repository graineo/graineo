//! `preview-probe <file.x3f> <out-prefix> [--hl] [--default]`: renders a Sigma photo the way the app shows it (fast first
//! picture of the own pipeline, exact base, downscaled preview, SDR and wide-gamut output) next to the full-size
//! export, writes PNGs and counts strongly magenta pixels (R, B high, G low) and light yellow ones in each; for the first
//! such pixels of the preview it prints the base counts.

use anyhow::{Context, Result};
use develop::session::{Preview, Session};

fn magenta(rgb: &[u8]) -> usize {
    rgb.chunks_exact(3).filter(|p| p[0] > 200 && p[2] > 200 && p[1] < 120).count()
}

/// A light, clearly yellow pixel (blue well below red and green): the tint of a blown sky with its top layer too low.
fn is_yellow(p: &[u8]) -> bool {
    p[0] > 200 && p[1] > 190 && (p[2] as i32) < p[0].min(p[1]) as i32 - 24
}

fn yellow(rgb: &[u8]) -> usize {
    rgb.chunks_exact(3).filter(|p| is_yellow(p)).count()
}

fn save(path: &str, w: usize, h: usize, rgb: Vec<u8>) -> Result<()> {
    image::RgbImage::from_raw(w as u32, h as u32, rgb).context("size")?.save(path)?;
    Ok(())
}

pub fn run(file: &str, out: &str, flags: &[String]) -> Result<()> {
    develop::highlight_rebuild::set_enabled_merrill(flags.iter().any(|f| f == "--hl"));
    let s = if flags.iter().any(|f| f == "--default") { develop::Settings::default() } else { develop::sppa::baseline(file).unwrap_or_default() };
    let mut session = Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
    // the fast first picture of the own pipeline (shown until the exact base is there)
    {
        let (small, factor) = session.preview_linear(2400);
        let fast = Preview::developed(small, factor, &session.cal, &s);
        let img = fast.render(&session.cal, &s);
        let rgb = img.to_rgb8();
        eprintln!("fast preview {}×{}: magenta {}, yellow {}", img.width, img.height, magenta(&rgb), yellow(&rgb));
        let mut shown = 0;
        for (i, p) in rgb.chunks_exact(3).enumerate() {
            if is_yellow(p) && shown < 4 && i % 97 == 0 {
                eprintln!("  px {} {}: out {:?} linear {:?}", i % img.width, i / img.width, p, &fast.lin.data[i * 3..i * 3 + 3]);
                shown += 1;
            }
        }
        save(&format!("{out}-fast.png"), img.width, img.height, rgb)?;
    }
    let t = std::time::Instant::now();
    session.ensure_spp(&s).map_err(anyhow::Error::msg)?;
    eprintln!("base in {:.2} s", t.elapsed().as_secs_f64());
    let (base, matrix) = (session.spp_base().context("base")?, session.spp_matrix().context("matrix")?);
    let prev = Preview::from_spp(&base, matrix, 2400);
    let cal = session.cal.clone();
    let img = prev.render(&cal, &s);
    let rgb = img.to_rgb8();
    eprintln!("preview {}×{}: magenta {}, yellow {}", img.width, img.height, magenta(&rgb), yellow(&rgb));
    // first magenta pixels: preview counts there
    let mut shown = 0;
    for (i, p) in rgb.chunks_exact(3).enumerate() {
        if p[0] > 200 && p[2] > 200 && p[1] < 120 && shown < 6 {
            let l = &prev.lin.data[i * 3..i * 3 + 3];
            eprintln!("  px {} {}: out {:?} counts {:?}", i % img.width, i / img.width, p, l);
            shown += 1;
        }
    }
    save(&format!("{out}-preview.png"), img.width, img.height, rgb)?;
    if let Ok(Some(w)) = prev.render_wide(&cal, &s) {
        let rgb: Vec<u8> = w.data.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
        eprintln!("wide preview: magenta {}, nan {}", magenta(&rgb), w.data.iter().filter(|v| v.is_nan()).count());
        save(&format!("{out}-wide.png"), w.width, w.height, rgb)?;
    }
    let full = session.render_full(&s).expect("exact base");
    let rgb = full.to_rgb8();
    eprintln!("full {}×{}: magenta {}", full.width, full.height, magenta(&rgb));
    save(&format!("{out}-full.png"), full.width, full.height, rgb)?;
    Ok(())
}
