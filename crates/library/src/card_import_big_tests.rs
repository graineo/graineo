//! Imports far beyond SQLite's limit of host parameters (32 766): a library that already holds many photos takes in
//! tens of thousands more in one run, in place and copied, with a collection and keywords. Size via
//! `GRAINEO_BIG_IMPORT=<existing>,<new>` (default: a smaller run that still crosses the limit).

use super::*;

/// One tiny valid JPEG; every file gets a unique tail after the end marker so none is an identical copy.
fn template() -> Vec<u8> {
    let mut v = Vec::new();
    image::RgbImage::from_pixel(64, 64, image::Rgb([120, 90, 40])).write_to(&mut std::io::Cursor::new(&mut v), image::ImageFormat::Jpeg).unwrap();
    v
}

fn make(dir: &Path, folders: usize, per: usize, tag: &str, jpeg: &[u8]) {
    for f in 0..folders {
        let d = dir.join(format!("{tag}{f:03}"));
        std::fs::create_dir_all(&d).unwrap();
        for i in 0..per {
            let mut b = jpeg.to_vec();
            b.extend_from_slice(format!("{tag}-{f}-{i}").as_bytes());
            std::fs::write(d.join(format!("IMG_{i:05}.JPG")), b).unwrap();
        }
    }
}

fn sizes() -> (usize, usize) {
    std::env::var("GRAINEO_BIG_IMPORT")
        .ok()
        .and_then(|v| v.split_once(',').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
        .unwrap_or((2_000, 34_000))
}

fn run(mode: Mode) {
    run_with(mode, false)
}

fn run_with(mode: Mode, ui: bool) {
    let (old, new) = sizes();
    let dir = std::env::temp_dir().join(format!("graineo-big-import-{}-{}", std::process::id(), crate::now()));
    let lib = dir.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    let dbp = lib.join("library.sqlite");
    let open = || Db::open(&dbp).map_err(|e| e.to_string());
    let jpeg = template();
    let per = 2_000;
    // the library before: `old` photos added in place
    make(&dir.join("old"), old.div_ceil(per), per, "o", &jpeg);
    let k = scan(&open().unwrap(), &dir.join("old"));
    let opt = Options { mode: Mode::InPlace, source: Some(dir.join("old")), ..Default::default() };
    let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
    assert!(e.catalog_error.is_none(), "{e:?}");
    // the big run: several folders on one drive
    let src = dir.join("ext");
    make(&src, new.div_ceil(per), per, "n", &jpeg);
    let t = sysdirs::clock::Instant::now();
    let k = scan(&open().unwrap(), &src);
    eprintln!("big import: scanned {} in {:?}", k.len(), t.elapsed());
    let t = sysdirs::clock::Instant::now();
    let opt = Options {
        mode,
        source: Some(src.clone()),
        target: (mode != Mode::InPlace).then(|| dir.join("target")),
        collection: CollectionTarget::New("Groß".into()),
        keywords: vec!["gross".into()],
        stars: 2,
        copyright: "Test".into(),
        // like the import window: the chosen folders, all but one photo checked, fenced
        folders: ui.then(|| k.iter().filter_map(|c| c.path.parent().map(Path::to_path_buf)).collect::<BTreeSet<_>>().into_iter().collect()),
        files: ui.then(|| k.iter().skip(1).map(|c| c.path.clone()).collect()),
        fence: ui,
        ..Default::default()
    };
    let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
    eprintln!("big import {mode:?}: {:?}, added {}, error {:?}, notes {:?}, collection {:?}, keywords {}", t.elapsed(), e.added, e.catalog_error, e.notes, e.collection, e.keyword_images);
    let n: i64 = open().unwrap().conn.query_row("SELECT count(*) FROM image", [], |r| r.get(0)).unwrap();
    let rated: i64 = open().unwrap().conn.query_row("SELECT count(*) FROM image WHERE stars = 2", [], |r| r.get(0)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(e.catalog_error.is_none(), "{:?}", e.catalog_error);
    assert!(e.notes.is_empty(), "{:?}", e.notes);
    let k = if ui { &k[1..] } else { &k[..] };
    assert_eq!(e.added, k.len());
    assert_eq!(n as usize, old.div_ceil(per) * per + k.len());
    assert_eq!(e.collection.map(|c| c.1), Some(k.len()));
    assert_eq!(e.keyword_images, k.len());
    // in the library of the import, not in the app's own one
    assert_eq!(rated as usize, k.len());
}

#[test]
fn big_import_in_place() {
    run(Mode::InPlace);
}

#[test]
#[ignore = "several minutes: GRAINEO_BIG_IMPORT=25000,60000 cargo test -- --ignored big_import"]
fn big_import_copied() {
    run(Mode::CopyFiles);
}

#[test]
#[ignore = "several minutes"]
fn big_import_in_place_window() {
    run_with(Mode::InPlace, true);
}
