//! Comparison of the platform-independent header reader (`photo_meta::exif_header`) with ImageIO (macOS only).

use photo_meta::exif_header::tests::{jpeg_with, png_with, sample, scratch};
use photo_meta::exif_header::read;
use crate::imageio_common::Properties;

/// Fields of the two readers that differ (numbers with a relative tolerance), as "field: ImageIO | own".
fn differences(a: &Properties, b: &Properties, ga: Option<(f64, f64)>, gb: Option<(f64, f64)>, with_size: bool) -> Vec<String> {
    let mut out = Vec::new();
    let num = |x: Option<f64>, y: Option<f64>| match (x, y) {
        (Some(x), Some(y)) => (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1e-9),
        (None, None) => true,
        _ => false,
    };
    let mut t = |name: &str, x: &Option<String>, y: &Option<String>| {
        if x != y {
            out.push(format!("{name}: {x:?} | {y:?}"));
        }
    };
    t("maker", &a.maker, &b.maker);
    t("camera", &a.camera, &b.camera);
    t("lens", &a.lens, &b.lens);
    t("capture", &a.capture, &b.capture);
    for (name, x, y) in [("aperture", a.aperture, b.aperture), ("focal", a.focal, b.focal), ("time", a.time, b.time), ("iso", a.iso.map(|v| v as f64), b.iso.map(|v| v as f64))] {
        if !num(x, y) {
            out.push(format!("{name}: {x:?} | {y:?}"));
        }
    }
    if a.orientation.unwrap_or(1) != b.orientation.unwrap_or(1) {
        out.push(format!("orientation: {:?} | {:?}", a.orientation, b.orientation));
    }
    if with_size && (a.width, a.height) != (b.width, b.height) {
        out.push(format!("size: {:?}x{:?} | {:?}x{:?}", a.width, a.height, b.width, b.height));
    }
    if !(num(ga.map(|g| g.0), gb.map(|g| g.0)) && num(ga.map(|g| g.1), gb.map(|g| g.1))) {
        out.push(format!("gps: {ga:?} | {gb:?}"));
    }
    out
}

/// Without any outside file: TIFF, JPEG and PNG made here give the same fields with ImageIO and the own reader
/// (including GPS and orientation; ImageIO is the reference the library uses on the Mac).
#[test]
fn synthetic_files_agree_with_imageio() {
    let d = scratch("imageio");
    for le in [true, false] {
        let exif = sample(le);
        for (name, bytes) in [("t.tif", exif.clone()), ("t.jpg", jpeg_with(Some(&exif))), ("t.png", png_with(&exif))] {
            let p = d.join(name);
            std::fs::write(&p, &bytes).unwrap();
            let Some(mac) = crate::imageio::properties(&p) else {
                // ImageIO does not take a TIFF without image data
                assert_eq!(name, "t.tif");
                continue;
            };
            let own = read(&p).unwrap();
            let diff = differences(&mac, &own.props, crate::imageio::gps_position(&p), own.gps, name != "t.tif");
            assert!(diff.is_empty(), "{name} le={le}: {diff:#?}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Comparison with ImageIO on real files (`GRAINEO_TEST_EXIF_DIR`, a folder of free sample files; skipped
/// without it). Prints one line per file (differences, time and bytes read of the own reader); fails only when
/// the own reader finds nothing where ImageIO does.
#[test]
fn compare_with_imageio_on_sample_folder() {
    let Some(dir) = std::env::var_os("GRAINEO_TEST_EXIF_DIR").map(std::path::PathBuf::from) else {
        eprintln!("GRAINEO_TEST_EXIF_DIR not set, skipped");
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect();
    files.sort();
    let mut missing = Vec::new();
    for p in files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let format = crate::format_from_extension(&name).unwrap_or("?");
        if format == "X3F" || format == "X3I" || format == "VIDEO" {
            continue;
        }
        let mac = crate::imageio::properties(&p);
        let t = sysdirs::clock::Instant::now();
        let own = read(&p);
        let us = t.elapsed().as_secs_f64() * 1e6;
        // what the library stores (exif::read): ImageIO vs. the platform-independent path (with rawler fallback)
        let t = sysdirs::clock::Instant::now();
        let portable = crate::exif::read_portable(&p, format);
        let us_portable = t.elapsed().as_secs_f64() * 1e6;
        let stored = crate::exif::read(&p, format);
        let mut diff = match (&mac, &own) {
            (Some(m), Some(o)) => differences(m, &o.props, crate::imageio::gps_position(&p), o.gps, !crate::is_raw(format)),
            (Some(_), None) => vec!["own reader: nothing".into()],
            (None, Some(_)) => vec!["ImageIO: nothing".into()],
            (None, None) => vec!["both: nothing".into()],
        };
        if mac.is_some() && own.is_none() {
            missing.push(name.clone());
        }
        let c = |x: &Option<crate::exif::Capture>| x.as_ref().map(|c| (c.camera.clone(), c.lens.clone(), c.capture.clone(), c.aperture, c.focal, c.iso, c.time));
        if c(&stored) != c(&portable) {
            diff.push(format!("exif::read {:?} | portable {:?}", c(&stored), c(&portable)));
        }
        println!("{name}\t{format}\t{us:.0} µs\tportable {us_portable:.0} µs\t{}", if diff.is_empty() { "same".into() } else { diff.join("; ") });
    }
    assert!(missing.is_empty(), "own reader found nothing: {missing:?}");
}
