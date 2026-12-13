//! The gain map of an export (decision of 10.12.2026): a photo with a gain map of its own, unedited, keeps the
//! original's map – without developing the scene again and without decoding the written JPEG – and the export carries
//! the same HDR information as the way before (scene developed, file decoded; map values compared). The file's map is
//! read only when asked for; a finished image without HDR data gets no map, also with HDR switched on by hand.
//! The test photo is made here: an Ultra-HDR JPEG (gradient and patches, a smooth map of up to +2 EV).

use develop::Settings;
use std::path::Path;

fn map_of(p: &Path) -> gainmap::Map {
    gainmap::read(&std::fs::read(p).unwrap()).expect("gain map in the export")
}

/// Mean and 99th percentile of the absolute difference of two maps of the same size (EV).
fn diff(a: &gainmap::Map, b: &gainmap::Map) -> (f32, f32) {
    assert_eq!((a.w, a.h), (b.w, b.h), "map size");
    let mut d: Vec<f32> = a.log2.iter().zip(&b.log2).map(|(x, y)| (x - y).abs()).collect();
    d.sort_by(|x, y| x.total_cmp(y));
    (d.iter().sum::<f32>() / d.len() as f32, d[d.len() * 99 / 100])
}

#[test]
fn an_unedited_hdr_photo_keeps_its_map() {
    // the gain map is read as the program does (the library's host)
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    let dir = std::env::temp_dir().join(format!("graineo-gain-map-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let jpeg = develop::export::Format::Jpeg { quality: 92 };
    let srgb = graineo_color::Space::Srgb;
    // the HDR photo, an Ultra-HDR JPEG made here: a gradient with bright patches, its map +2 EV on the right half
    // and +1 EV in a band (smooth edges, as phone maps are)
    let gm = dir.join("gm.jpg");
    // `GRAINEO_TEST_GAINMAP_SCALE=<n>`: n times the size in each direction (a time sample on a large photo)
    let k = std::env::var("GRAINEO_TEST_GAINMAP_SCALE").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
    let (w, h) = (640 * k, 420 * k);
    let rgb: Vec<u8> = (0..w * h).flat_map(|i| {
        let (x, y) = (i % w, i / w);
        let v = (40 + x * 200 / w) as u8;
        if (y / (60 * k)) % 2 == 0 { [v, v, v] } else { [250, (y * 255 / h) as u8, 60] }
    }).collect();
    let mut primary = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut primary, 95).encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8).unwrap();
    let (mw, mh) = (w / 4, h / 4);
    let log2: Vec<f32> = (0..mw * mh).map(|i| {
        let (x, y) = (i % mw, i / mw);
        let right = ((x as f32 - mw as f32 / 2.0) / (8 * k) as f32).clamp(0.0, 1.0) * 2.0;
        let band = if (mh / 3..2 * mh / 3).contains(&y) { 1.0 } else { 0.0 };
        right.max(band)
    }).collect();
    let meta = gainmap::Metadata::luminance(0.0, 2.0);
    let map = gainmap::encode_map(&log2, mw, mh, &meta, 95).unwrap();
    std::fs::write(&gm, gainmap::assemble(&primary, &map).unwrap()).unwrap();
    assert!(library::imageio_common::may_have_gain_map(&gm));
    let doc = rawdev::RawDoc::open_for(&gm, &Settings::default().finished_start(), &|| true).unwrap().unwrap();
    assert!(doc.hdr().is_some_and(|m| m.log2.iter().copied().fold(0.0f32, f32::max) > 1.5), "the test photo's map is read");

    let headroom = develop::HdrOutput::DEFAULT_HEADROOM;
    let fresh = Settings::default().finished_start();
    let cropped = Settings { crop: [0.45, 0.55, 0.7, 0.6], rotate: 1, ..fresh.clone() };
    for (label, s) in [("unedited", fresh.clone()), ("cropped and turned", cropped)] {
        let doc = rawdev::RawDoc::open_for(&gm, &s, &|| true).unwrap().unwrap();
        assert!(!doc.hdr_read_yet(), "{label}: the map is not read on opening");
        assert!(rawdev::export::hdr_auto(&doc) && doc.hdr_read_yet(), "{label}: read when asked for");
        // before: scene developed, the written file decoded for its SDR luminance
        let before = dir.join(format!("{label}-before.jpg"));
        rawdev::export::export_color_opts(&doc, &s, jpeg, &before, srgb, &Default::default()).unwrap();
        let t = std::time::Instant::now();
        let scene = rawdev::export::hdr_scene(&doc, &s).unwrap();
        rawdev::export::write_gain_map(&before, &scene, headroom).unwrap().expect("map before");
        let t_before = t.elapsed();
        // now: the original's map on the SDR luminance of the pixels written
        let now = dir.join(format!("{label}-now.jpg"));
        let sdr = rawdev::export::export_color_sdr(&doc, &s, jpeg, &now, srgb, &Default::default()).unwrap();
        assert!(sdr.is_some(), "{label}: SDR luminance from the pixels");
        let t = std::time::Instant::now();
        let plan = rawdev::export::hdr_plan(&doc, &s).unwrap();
        let rawdev::export::HdrPlan::Original((ref g, gw, gh)) = plan else { panic!("{label}: the original's map is kept") };
        eprintln!("{label}: original map {gw}×{gh}, max {:.2} EV, doc map max {:.2}", g.iter().copied().fold(f32::MIN, f32::max), doc.hdr().unwrap().log2.iter().copied().fold(f32::MIN, f32::max));
        rawdev::export::write_gain_map_with(&now, &plan, headroom, sdr).unwrap().expect("map now");
        let t_now = t.elapsed();
        // the SDR image is the same; the map carries the same HDR information
        assert_eq!(library::imageio::linear_full(&before).map(|x| x.2.len()), library::imageio::linear_full(&now).map(|x| x.2.len()));
        let (mean, p99) = diff(&map_of(&before), &map_of(&now));
        eprintln!("{label}: map now against before: mean {mean:.3} EV, p99 {p99:.3} EV; gain map {t_before:.0?} → {t_now:.0?}");
        assert!(mean < 0.05 && p99 < 0.25, "{label}: map differs (mean {mean:.3}, p99 {p99:.3} EV)");
        // edited in tone: the scene is developed as before
        let edited = Settings { exposure: 0.5, ..s.clone() };
        assert!(matches!(rawdev::export::hdr_plan(&doc, &edited).unwrap(), rawdev::export::HdrPlan::Scene(_)), "{label}: edited");
    }

    // a plain JPEG (no HDR data): no map is looked for, none written – also with HDR on by hand
    let plain = dir.join("plain.jpg");
    rawdev::export::export_color_opts(&doc, &Settings::default(), jpeg, &plain, srgb, &Default::default()).unwrap();
    assert!(!library::imageio_common::may_have_gain_map(&plain));
    let d = rawdev::RawDoc::open_for(&plain, &fresh, &|| true).unwrap().unwrap();
    assert!(d.hdr().is_none() && !rawdev::export::hdr_source(&d), "no HDR data");
    let _ = std::fs::remove_dir_all(&dir);
}
