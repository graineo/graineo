//! `graineo-dev highlight-return <X3F> <folder> [--exposure EV] [--mono] [--film ID] [--values 0,auto,0.5,1]`: the too bright highlights of a Sigma photo
//! brought back ([`develop::highlight_return`]), as the app opens it.
//!
//! Writes the whole photo as PNG once per value (default `0,auto,1`; `auto`: the strength measured on the photo). On standard
//! output: the measurement with its time, then per picture the share of white pixels and of pixels with a burnt channel
//! and the time of the output stage.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use develop::highlight_return as hr;
use rayon::prelude::*;

pub fn run(args: &[String]) -> Result<()> {
    let path = Path::new(args.first().context("file missing")?);
    let dir = Path::new(args.get(1).context("output folder missing")?);
    std::fs::create_dir_all(dir)?;
    // as in the app
    develop::highlight_rebuild::set_enabled_merrill(true);
    develop::highlight_rebuild::set_enabled_quattro(true);
    let mut s = develop::sppa::baseline(path).unwrap_or_default();
    s.monochrome = args.iter().any(|a| a == "--mono");
    if let Some(id) = args.iter().position(|a| a == "--film").and_then(|i| args.get(i + 1)) {
        s.film = develop::film::FilmSettings { active: true, stock: id.clone(), ..Default::default() };
        println!("film ends {:?} EV above middle grey", develop::film::white_level(&s.film).map(|v| (v / 0.184).log2()));
    }
    if let Some(i) = args.iter().position(|a| a == "--exposure") {
        s.exposure = args.get(i + 1).and_then(|v| v.parse().ok()).context("exposure")?;
    }
    let mut session = develop::Session::open_for(path, &s).map_err(|e| anyhow::anyhow!("{e}"))?;
    session.ensure_spp(&s).map_err(anyhow::Error::msg)?;
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    println!("# {name}\t{}\t{:?}", session.cal.camera, session.size());
    let mut picture = |tag: &str, s: &develop::Settings| -> Result<()> {
        // the first rendering also measures the photo and its surroundings
        let t = Instant::now();
        session.render_full(s).expect("exact base");
        let first = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let img = session.render_full(s).expect("exact base");
        let again = t.elapsed().as_secs_f64() * 1e3;
        let share = |f: &(dyn Fn(&[u16]) -> bool + Sync)| 100.0 * img.data.par_chunks(3).filter(|p| f(p)).count() as f64 / (img.width * img.height) as f64;
        let (white, any) = (share(&|p| p.iter().all(|v| *v >= 250 * 257)), share(&|p| p.iter().any(|v| *v >= 254 * 257)));
        println!("{tag}\twhite {white:.3} %\tany channel {any:.3} %\tfirst {first:.0} ms\tagain {again:.0} ms");
        let img = develop::geometry::apply(img, s, session.cal.orientation);
        let data: Vec<u8> = img.data.par_iter().map(|v| ((u32::from(*v) * 255 + 32767) / 65535) as u8).collect();
        image::RgbImage::from_raw(img.width as u32, img.height as u32, data).context("image size")?.save(dir.join(format!("{name}-{tag}.png")))?;
        Ok(())
    };
    let with = |f: &dyn Fn(&mut develop::Settings)| {
        let mut s = s.clone();
        f(&mut s);
        s
    };
    let values = args.iter().position(|a| a == "--values").and_then(|i| args.get(i + 1)).map_or("0,auto,1", |v| v);
    for v in values.split(',') {
        match v.parse::<f32>() {
            Ok(n) => picture(&format!("{:03.0}", n * 100.0), &with(&|s| hr::set_own(s, n)))?,
            Err(_) => picture("auto", &with(&hr::set_auto))?,
        }
    }
    match hr::known(path) {
        Some(f) => println!("{:?}, all but stray pixels below 2^{:.2}", hr::shown(path, &session.cal, &s), f.bright),
        None => {}
    }
    match hr::known(path) {
        Some(f) => println!("shown {:.3} = strength {:.3} · {:.3}, top 2^{:.2}, peak 2^{:.2}; grey {:.3} = {:.3} · {:.3}, 2^{:.2}, 2^{:.2}; guessed places: {}", f.suggested(false), f.strength, f.share, f.top, f.peak, f.suggested(true), f.grey_strength, f.grey_share, f.grey_top, f.grey_peak, f.trust.is_some()),
        None => println!("not measured"),
    }
    Ok(())
}
