//! `graineo-dev false-color <raf> <out dir> [--at x,y]`: the X-Trans false colour suppression on the paths the app
//! shows and exports. Writes crops (1:1 and 3×) around the pixel the filter changes most (or `--at`): the wide display
//! without the filter (as before 1.9: the wide output never had it), the wide display with it, and the 16-bit export;
//! prints how far the 16-bit result is from the old order (output read back, then the filter on the finished image),
//! the wide card result against the wide processor reference, and the display against the export (ΔE00).

use std::path::Path;

use anyhow::{Context, Result};
use develop::Settings;

fn lab(p: [f32; 3]) -> [f64; 3] {
    develop::color_checker::lab_from_linear_srgb(p.map(|v| graineo_color::srgb_decode(v) as f64))
}

/// ΔE00 p99 and max of two encoded images.
fn de(a: &[f32], b: &[f32]) -> (f64, f64) {
    use rayon::prelude::*;
    let mut d: Vec<f64> = a.par_chunks(3).zip(b.par_chunks(3)).map(|(p, q)| if p == q { 0.0 } else { develop::color_checker::de00(lab([p[0], p[1], p[2]]), lab([q[0], q[1], q[2]])) }).collect();
    d.sort_by(f64::total_cmp);
    (d[((d.len() - 1) as f64 * 0.99) as usize], d[d.len() - 1])
}

fn crop_png(path: &Path, img: &[f32], w: usize, x0: usize, y0: usize, cw: usize, ch: usize, zoom: usize) -> Result<()> {
    let mut out = image::RgbImage::new((cw * zoom) as u32, (ch * zoom) as u32);
    for y in 0..ch * zoom {
        for x in 0..cw * zoom {
            let i = ((y0 + y / zoom) * w + x0 + x / zoom) * 3;
            out.put_pixel(x as u32, y as u32, image::Rgb([0, 1, 2].map(|c| (img[i + c].clamp(0.0, 1.0) * 255.0 + 0.5) as u8)));
        }
    }
    out.save(path)?;
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let path = Path::new(args.first().context("file missing")?);
    let dir = Path::new(args.get(1).context("output folder missing")?);
    std::fs::create_dir_all(dir)?;
    let at = args.iter().position(|a| a == "--at").and_then(|i| args.get(i + 1)).and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.parse::<usize>().ok()?, y.parse::<usize>().ok()?))));
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let doc = rawdev::RawDoc::open(path, &|| true).map_err(anyhow::Error::msg)?.context("not a raw file")?;
    let on = Settings::default();
    let mut off = on.clone();
    off.raw.false_color = 0.0;
    let strength = on.raw.false_color;
    let t = std::time::Instant::now();
    let wide_off = rawdev::color::render_full_encoded(&doc, &off).map_err(anyhow::Error::msg)?.context("no wide path")?;
    println!("wide full image without filter: {:.0?}", t.elapsed());
    let t = std::time::Instant::now();
    let wide_on = rawdev::color::render_full_encoded(&doc, &on).map_err(anyhow::Error::msg)?.context("no wide path")?;
    println!("wide full image with filter (card): {:.0?}", t.elapsed());
    let (w, h) = (wide_on.width, wide_on.height);
    // wide processor reference of the filter on the card's unfiltered output
    let mut wide_ref = wide_off.rgb.clone();
    let t = std::time::Instant::now();
    rawdev::false_color::suppress_wide_cpu(&mut wide_ref, w, h, strength);
    println!("wide filter on the processor: {:.0?}", t.elapsed());
    let changed = wide_off.rgb.chunks(3).zip(wide_on.rgb.chunks(3)).filter(|(a, b)| a != b).count();
    let (p, m) = de(&wide_ref, &wide_on.rgb);
    let maxabs = wide_ref.iter().zip(&wide_on.rgb).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
    println!("wide card vs processor reference: ΔE00 p99 {p:.4} max {m:.4}, max |Δ| {maxabs:.2e}; changed pixels {changed} ({:.3} %)", changed as f64 * 100.0 / (w * h) as f64);
    let above = wide_on.rgb.iter().filter(|v| **v > 1.0 || **v < 0.0).count();
    println!("wide values outside 0…1 after the filter: {above}");
    // 16 bit: new (filter in the output job) against the old order (output, then the filter on the finished image)
    let t = std::time::Instant::now();
    let new16 = doc.render_full(&on).map_err(anyhow::Error::msg)?;
    println!("16-bit full image with filter: {:.0?}", t.elapsed());
    let mut old16 = doc.render_full(&off).map_err(anyhow::Error::msg)?;
    rawdev::false_color::suppress(&mut old16, strength);
    let diff16 = new16.data.iter().zip(&old16.data).filter(|(a, b)| a != b).count();
    let max16 = new16.data.iter().zip(&old16.data).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap_or(0);
    println!("16 bit new vs old order: {diff16} values differ, largest {max16}/65535");
    let f16: Vec<f32> = new16.data.iter().map(|&v| v as f32 / 65535.0).collect();
    let in_gamut: Vec<bool> = wide_on.rgb.chunks(3).map(|p| p.iter().all(|v| (0.0..=1.0).contains(v))).collect();
    let (a, b): (Vec<f32>, Vec<f32>) = wide_on.rgb.chunks(3).zip(f16.chunks(3)).zip(&in_gamut).filter(|(_, g)| **g).flat_map(|((p, q), _)| (0..3).map(move |c| (p[c], q[c]))).unzip();
    let (p, m) = de(&a, &b);
    println!("display (wide) vs export (16 bit), pixels inside sRGB: ΔE00 p99 {p:.4} max {m:.4}");
    let (p, m) = de(&wide_off.rgb.chunks(3).zip(&in_gamut).filter(|(_, g)| **g).flat_map(|(p, _)| p.to_vec()).collect::<Vec<_>>(), &b);
    println!("display before (wide without filter) vs export: ΔE00 p99 {p:.4} max {m:.4}");
    // crop around the strongest change (or --at)
    let (cx, cy) = at.unwrap_or_else(|| {
        let i = (0..w * h).max_by(|&i, &j| {
            let d = |k: usize| (0..3).map(|c| (wide_off.rgb[k * 3 + c] - wide_on.rgb[k * 3 + c]).abs()).sum::<f32>();
            d(i).total_cmp(&d(j))
        });
        let i = i.unwrap_or(0);
        (i % w, i / w)
    });
    println!("crop centre {cx},{cy}");
    let (cw, ch) = (300.min(w), 200.min(h));
    let x0 = cx.saturating_sub(cw / 2).min(w - cw);
    let y0 = cy.saturating_sub(ch / 2).min(h - ch);
    for (tag, img) in [("1-wide-before", &wide_off.rgb), ("2-wide-after", &wide_on.rgb), ("3-export-16bit", &f16)] {
        crop_png(&dir.join(format!("{name}-{tag}-1x.png")), img, w, x0, y0, cw, ch, 1)?;
        crop_png(&dir.join(format!("{name}-{tag}-3x.png")), img, w, x0 + cw / 3, y0 + ch / 3, cw / 3, ch / 3, 3)?;
    }
    // overview (every 8th pixel) to check the motive
    let (ow, oh) = (w / 8, h / 8);
    let mut ov = image::RgbImage::new(ow as u32, oh as u32);
    for y in 0..oh {
        for x in 0..ow {
            let i = (y * 8 * w + x * 8) * 3;
            ov.put_pixel(x as u32, y as u32, image::Rgb([0, 1, 2].map(|c| (f16[i + c] * 255.0 + 0.5) as u8)));
        }
    }
    ov.save(dir.join(format!("{name}-overview.png")))?;
    Ok(())
}
