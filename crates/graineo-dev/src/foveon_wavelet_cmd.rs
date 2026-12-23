//! `graineo-dev fw-base IN OUT.npy [--baseline] [--nr=l,c] [--fw=0…1] [--reference]`: Sigma's working base of a
//! Foveon photo (linear counts, interleaved RGB, f32) as a NumPy file, for measuring the joint wavelet denoising
//! ([`develop::foveon_wavelet`]) against Sigma's noise reduction. Prints the computing time of the base.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};

pub fn run(file: &str, out: &str, flags: &[String]) -> Result<()> {
    let path = Path::new(file);
    let mut s = develop::Settings::default();
    let mut engine = develop::SppEngine::Fast;
    for a in flags {
        match a.split_once('=') {
            None if a == "--baseline" => s = develop::sppa::baseline(file).unwrap_or_default(),
            None if a == "--reference" => engine = develop::SppEngine::Reference,
            Some(("--nr", v)) => {
                let (l, c) = v.split_once(',').context("--nr=l,c")?;
                s.nr_luma = l.parse()?;
                s.nr_chroma = c.parse()?;
            }
            Some(("--banding", v)) => s.nr_banding = v.parse()?,
            Some(("--fw", v)) => {
                let v: f32 = v.parse()?;
                s.raw.foveon_noise = Some(develop::settings::FoveonNoise { color: v, luma: v });
            }
            _ => anyhow::bail!("unknown option {a}"),
        }
    }
    s.monochrome = false;
    let key = s.spp_key(path).with_engine(engine);
    eprintln!("key: nr={:?} wavelet={:?} prepared={}", key.nr, key.wavelet, key.prepared);
    let t = Instant::now();
    let lin = develop::diskcache::working_key(path, &key, &std::sync::atomic::AtomicBool::new(false)).map_err(anyhow::Error::msg)?;
    println!("BASE\t{:.2} s\t{}x{}", t.elapsed().as_secs_f64(), lin.width, lin.height);
    write_npy(Path::new(out), &lin.data, &[lin.height, lin.width, 3])
}

/// Minimal NumPy `.npy` (version 1.0, little-endian f32, C order).
fn write_npy(out: &Path, data: &[f32], shape: &[usize]) -> Result<()> {
    let dims: Vec<String> = shape.iter().map(|d| d.to_string()).collect();
    let mut header = format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({},), }}", dims.join(", "));
    while (10 + header.len() + 1) % 64 != 0 {
        header.push(' ');
    }
    header.push('\n');
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    f.write_all(b"\x93NUMPY\x01\x00")?;
    f.write_all(&(header.len() as u16).to_le_bytes())?;
    f.write_all(header.as_bytes())?;
    for v in data {
        f.write_all(&v.to_le_bytes())?;
    }
    Ok(())
}
