//! Workaround `panasonic_zeros`: missing pixels of Panasonic and Leica files filled in.
//!
//! - **Gap in rawler:** these cameras write the value 0 where the sensor delivered nothing usable: single defective pixels, on
//!   some models a regular lattice as well (Leica Digilux 3: one blue pixel in every 32 × 32). rawler passes the zeros on;
//!   developed, they become coloured dots.
//! - **Affected files:** RAW, RW2 and RWL with a Bayer mosaic.
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler fills the zeros or reports them as bad pixels.
//! - **Expiry test:** manual: `GRAINEO_TEST_RW2_DIR=… cargo test -p raw --lib panasonic_zeros -- --nocapture` prints the
//!   missing pixels rawler leaves in every file; obsolete when all are 0.

use rawler::rawimage::{RawImage, RawImageData, RawPhotometricInterpretation};
use rayon::prelude::*;

/// Passes over the mosaic: where missing pixels lie side by side, a later pass uses the values of the one before.
const PASSES: usize = 4;

/// Fills the missing pixels of a Panasonic or Leica Bayer mosaic; returns how many were filled.
pub(crate) fn fill(format: &str, image: &mut RawImage) -> usize {
    let bayer = matches!(&image.photometric, RawPhotometricInterpretation::Cfa(c) if c.cfa.width == 2 && c.cfa.height == 2);
    if !matches!(format, "RW2" | "RWL") || image.cpp != 1 || !bayer {
        return 0;
    }
    let (w, h) = (image.width, image.height);
    match &mut image.data {
        RawImageData::Integer(v) => fill_mosaic(v, w, h),
        RawImageData::Float(_) => 0,
    }
}

fn fill_mosaic(v: &mut [u16], w: usize, h: usize) -> usize {
    if w == 0 || v.len() != w * h {
        return 0;
    }
    let mut filled = 0;
    for _ in 0..PASSES {
        let found: Vec<(usize, u16)> = {
            let v = &*v;
            (0..v.len()).into_par_iter().filter(|&i| v[i] == 0).filter_map(|i| Some((i, estimate(v, w, h, i)?))).collect()
        };
        for &(i, value) in &found {
            v[i] = value;
        }
        filled += found.len();
        if found.is_empty() {
            break;
        }
    }
    filled
}

/// Value of a missing pixel: mean of the opposite neighbours of the same colour (two pixels away) that agree best, so that
/// an edge through the gap stays one. None where no such pair has values (border of the sensor, an area without signal).
fn estimate(v: &[u16], w: usize, h: usize, i: usize) -> Option<u16> {
    let (x, y) = (i % w, i / w);
    let at = |dx: isize, dy: isize| -> Option<u32> {
        let (x, y) = (x.checked_add_signed(dx)?, y.checked_add_signed(dy)?);
        (x < w && y < h).then(|| v[y * w + x] as u32).filter(|&n| n > 0)
    };
    [(2, 0), (0, 2), (2, 2), (2, -2)]
        .into_iter()
        .filter_map(|(dx, dy)| Some((at(dx, dy)?, at(-dx, -dy)?)))
        .min_by_key(|(a, b)| a.abs_diff(*b))
        .map(|(a, b)| ((a + b) / 2) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mosaic with a different level per colour, brighter from column 32 on, and the lattice of the Digilux 3.
    fn mosaic(w: usize, h: usize) -> (Vec<u16>, Vec<u16>) {
        let whole: Vec<u16> = (0..w * h).map(|i| [400, 900, 1000, 1500][(i / w % 2) * 2 + i % w % 2] * if i % w < 32 { 1 } else { 2 }).collect();
        let holes = whole.iter().enumerate().map(|(i, &v)| if i / w % 32 == 14 && i % w % 32 == 21 { 0 } else { v }).collect();
        (whole, holes)
    }

    #[test]
    fn lattice_is_filled_with_the_same_colour() {
        let (whole, mut v) = mosaic(128, 96);
        assert_eq!(fill_mosaic(&mut v, 128, 96), 12);
        assert_eq!(v, whole);
    }

    /// The gap lies next to a vertical edge: the pair along the edge counts, not the mean across it.
    #[test]
    fn an_edge_through_the_gap_stays_sharp() {
        let (whole, _) = mosaic(64, 16);
        for x in [31, 32] {
            let mut v = whole.clone();
            v[8 * 64 + x] = 0;
            assert_eq!(fill_mosaic(&mut v, 64, 16), 1);
            assert_eq!(v, whole);
        }
    }

    #[test]
    fn border_and_empty_areas_stay() {
        assert_eq!(fill_mosaic(&mut [0; 64], 8, 8), 0);
        assert_eq!(fill_mosaic(&mut [], 0, 0), 0);
        let mut corner = vec![500; 64];
        corner[0] = 0;
        assert_eq!(fill_mosaic(&mut corner, 8, 8), 0);
    }

    /// Real files (`GRAINEO_TEST_RW2_DIR`, searched with its subfolders): after opening no missing pixel is left inside.
    #[test]
    fn real_files_have_no_missing_pixels() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_RW2_DIR") else {
            eprintln!("GRAINEO_TEST_RW2_DIR not set, skipped");
            return;
        };
        let mut dirs = vec![std::path::PathBuf::from(dir)];
        let mut files = Vec::new();
        while let Some(d) = dirs.pop() {
            for p in std::fs::read_dir(&d).expect("folder not readable").flatten().map(|e| e.path()) {
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["raw", "rw2", "rwl"].iter().any(|k| e.eq_ignore_ascii_case(k))) {
                    files.push(p);
                }
            }
        }
        files.sort();
        assert!(!files.is_empty(), "no Panasonic or Leica file");
        for f in files {
            let source = crate::open_source(&f).unwrap();
            let decoder = rawler::get_decoder(&source).unwrap();
            let name = f.file_name().unwrap().to_string_lossy();
            let format = format!("{:?}", decoder.format_hint());
            let mut image = match crate::decode_rawler(&*decoder, &source, &Default::default()) {
                Ok(i) => i,
                Err(e) => {
                    eprintln!("{name}: {format}, not decoded: {e}");
                    continue;
                }
            };
            let start = std::time::Instant::now();
            let left = fill(&format, &mut image);
            eprintln!("{name}: {format}, {left} missing pixels left by rawler, filled in {:.1} ms", start.elapsed().as_secs_f64() * 1e3);
            let Ok(mut opened) = crate::RawFile::open(&f) else { continue };
            assert_eq!(fill(&format, &mut opened.image), 0, "{name}");
        }
    }
}
