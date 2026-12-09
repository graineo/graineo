//! `graineo-dev visual-eq …`: the criterion "visually indistinguishable" ([`develop::visual_equivalence`]) for Sigma
//! photos (Merrill; Quattro, whose chain has graphics-card parts at every capture ISO), with 100 % crops for the
//! visual check.
//!
//! * `visual-eq gpu <X3F …> [--nr=l,c …] [--out=DIR]`: graphics card way against the processor reference (finished
//!   image at full resolution); one line per photo and slider position, verdict, crops when `--out` is given.
//! * `visual-eq render <X3F> <out.rgb16> [--gpu] [--nr=l,c]`: the finished image as a file (to compare two program
//!   versions: render with the old and the new `graineo-dev`, then `compare`).
//! * `visual-eq compare <reference.rgb16|tif> <test.rgb16|tif> [--out=PREFIX]`: criterion and crops of two such files
//!   (or of two 16-bit TIFFs).
//!
//! Noise sliders `l,c` as in the app (0…1, 0.5 = middle, −0.25 = "Off"); default the middle. Crops: 512 × 512 at the
//! most structured block, the flattest midtone block and the worst 16×16 block, each as `…-ref.jpg`, `…-test.jpg` and
//! `…-de.jpg` (ΔE00 × 100 as grey). Exit code 1 when a comparison breaks the criterion.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use develop::visual_equivalence::{compare, crop8, Report, Verdict, LIMITS};
use develop::Rgb16;

const CROP: usize = 512;

fn option<'a>(args: &'a [String], name: &str) -> Vec<&'a str> {
    args.iter().filter_map(|a| a.strip_prefix(name)).collect()
}

fn settings(nr: &str) -> Result<develop::Settings> {
    let (l, c) = nr.split_once(',').context("--nr=luma,colour")?;
    Ok(develop::Settings { nr_luma: l.parse()?, nr_chroma: c.parse()?, ..Default::default() })
}

pub fn run(args: &[String]) -> Result<()> {
    let files: Vec<&String> = args.iter().skip(1).filter(|a| !a.starts_with("--")).collect();
    let nr: Vec<&str> = option(args, "--nr=");
    let nr = if nr.is_empty() { vec!["0.5,0.5"] } else { nr };
    let out = option(args, "--out=").first().map(PathBuf::from);
    match args.first().map(String::as_str) {
        Some("gpu") => {
            let mut visible = false;
            for file in &files {
                let path = Path::new(file.as_str());
                for n in &nr {
                    let s = settings(n)?;
                    let (reference, _) = develop::spp::render_full(path, &s, develop::SppEngine::Reference).map_err(anyhow::Error::msg)?;
                    let (test, used) = develop::spp::render_full(path, &s, develop::SppEngine::Fast).map_err(anyhow::Error::msg)?;
                    if !used {
                        bail!("{file}: the graphics card did not compute");
                    }
                    let r = compare(&reference, &test).map_err(anyhow::Error::msg)?;
                    visible |= report(&format!("{} NR {n}", name(path)), &r);
                    if let Some(dir) = &out {
                        std::fs::create_dir_all(dir)?;
                        crops(&dir.join(format!("{}-nr{}", name(path), n.replace(',', "-"))), &reference, &test, &r)?;
                    }
                }
            }
            if visible {
                std::process::exit(1);
            }
        }
        Some("render") => {
            let (file, out) = (files.first().context("X3F missing")?, files.get(1).context("output missing")?);
            let engine = develop::spp::engine(args.iter().any(|a| a == "--gpu"));
            let (img, used) = develop::spp::render_full(Path::new(file.as_str()), &settings(nr[0])?, engine).map_err(anyhow::Error::msg)?;
            write_rgb16(Path::new(out.as_str()), &img)?;
            println!("{}×{} graphics card used: {used}", img.width, img.height);
        }
        Some("compare") => {
            let (a, b) = (files.first().context("reference missing")?, files.get(1).context("test missing")?);
            let (reference, test) = (read_rgb16(Path::new(a.as_str()))?, read_rgb16(Path::new(b.as_str()))?);
            let r = compare(&reference, &test).map_err(anyhow::Error::msg)?;
            let visible = report(&format!("{} vs {}", name(Path::new(a.as_str())), name(Path::new(b.as_str()))), &r);
            if let Some(prefix) = &out {
                crops(prefix, &reference, &test, &r)?;
            }
            if visible {
                std::process::exit(1);
            }
        }
        _ => bail!("visual-eq gpu <X3F …> [--nr=l,c] [--out=DIR] | render <X3F> <out.rgb16> [--gpu] [--nr=l,c] | compare <a.rgb16> <b.rgb16> [--out=PREFIX]"),
    }
    Ok(())
}

fn name(path: &Path) -> String {
    path.file_stem().map_or_else(|| path.display().to_string(), |s| s.to_string_lossy().into_owned())
}

/// Prints the line and the verdict; `true` when the criterion is broken.
pub(crate) fn report(label: &str, r: &Report) -> bool {
    let verdict = r.verdict(&LIMITS);
    println!("{label}: {} | {}", verdict.name(), r.line());
    for v in r.violations(&LIMITS) {
        println!("    {v}");
    }
    verdict == Verdict::Visible
}

fn jpeg(path: &Path, w: usize, h: usize, rgb: Vec<u8>) -> Result<()> {
    let img = image::RgbImage::from_raw(w as u32, h as u32, rgb).context("crop size")?;
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 95).encode_image(&img)?;
    Ok(())
}

/// 100 % crops of reference, test and the ΔE00 map at the three places of the visual check.
fn crops(prefix: &Path, reference: &Rgb16, test: &Rgb16, r: &Report) -> Result<()> {
    for (tag, centre) in r.crop_centres() {
        let (x0, y0, a) = crop8(reference, centre, CROP);
        let (_, _, b) = crop8(test, centre, CROP);
        let size = (a.len() / 3).isqrt();
        let stem = format!("{}-{tag}", prefix.display());
        jpeg(Path::new(&format!("{stem}-ref.jpg")), size, size, a)?;
        jpeg(Path::new(&format!("{stem}-test.jpg")), size, size, b)?;
        let reference_crop = develop::Rgb16 { width: size, height: size, data: crop16(reference, x0, y0, size) };
        let test_crop = develop::Rgb16 { width: size, height: size, data: crop16(test, x0, y0, size) };
        let de: Vec<u8> = reference_crop
            .data
            .chunks_exact(3)
            .zip(test_crop.data.chunks_exact(3))
            .flat_map(|(p, q)| {
                let v = (develop::visual_equivalence::de00_srgb16(p, q) * 100.0).min(255.0) as u8;
                [v, v, v]
            })
            .collect();
        jpeg(Path::new(&format!("{stem}-de.jpg")), size, size, de)?;
        println!("    crop {tag} at ({x0}, {y0}) {size}×{size}: {stem}-{{ref,test,de}}.jpg");
    }
    Ok(())
}

fn crop16(img: &Rgb16, x0: usize, y0: usize, size: usize) -> Vec<u16> {
    (y0..y0 + size).flat_map(|y| img.data[(y * img.width + x0) * 3..(y * img.width + x0 + size) * 3].iter().copied()).collect()
}

const MAGIC: &[u8; 8] = b"GRGB16\0\0";

fn write_rgb16(path: &Path, img: &Rgb16) -> Result<()> {
    let mut bytes = Vec::with_capacity(16 + img.data.len() * 2);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(img.width as u32).to_le_bytes());
    bytes.extend_from_slice(&(img.height as u32).to_le_bytes());
    for v in &img.data {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

fn read_rgb16(path: &Path) -> Result<Rgb16> {
    // 16-bit TIFF (e.g. `graineo-dev develop … --spp`) as well
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff")) {
        let (width, height, data) = crate::read_tiff16(&path.to_string_lossy())?;
        return Ok(Rgb16 { width: width as usize, height: height as usize, data });
    }
    let bytes = std::fs::read(path).with_context(|| path.display().to_string())?;
    if bytes.len() < 16 || &bytes[..8] != MAGIC {
        bail!("{}: not an rgb16 file of visual-eq render", path.display());
    }
    let width = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
    let height = u32::from_le_bytes(bytes[12..16].try_into()?) as usize;
    let data: Vec<u16> = bytes[16..].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    if data.len() != width * height * 3 {
        bail!("{}: size does not match", path.display());
    }
    Ok(Rgb16 { width, height, data })
}
