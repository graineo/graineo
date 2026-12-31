//! Import by camera (folder pattern `{Sensor}/{Camera}/…`, camera names, journal): a mixed card goes into one folder
//! per camera. Synthetic files always; real photos of several cameras only with `GRAINEO_TEST_IMPORT_CARD=<folder>`
//! (a copy of a card with X3F, RAF, NEF … and a file without EXIF; never the user's photos themselves).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use library::camera_names::{Body, Table};
use library::card_import::{self as ci, Candidate, Mode, Options};
use library::db::Db;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-import-camera-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn file(dir: &Path, name: &str, seed: u8, len: usize) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect::<Vec<u8>>()).unwrap();
    p
}

fn cand(path: PathBuf, day: &str, body: Option<Body>) -> Candidate {
    let size = std::fs::metadata(&path).unwrap().len();
    let format = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_uppercase).unwrap_or_default();
    Candidate { path, size, format, tag: day.into(), capture: Some(format!("{day}T12:00:00")), body, ..Default::default() }
}

fn options(target: &Path, pattern: &str, cameras: Table) -> Options {
    Options { mode: Mode::CopyFiles, target: Some(target.to_path_buf()), by_date: true, folder_pattern: pattern.into(), cameras, ..Default::default() }
}

fn table() -> Table {
    let mut t = Table::default();
    t.learn(&Body::new(Some("SIGMA"), Some("SIGMA DP2 Quattro"), None), "X3F");
    t.learn(&Body::new(Some("RICOH IMAGING COMPANY, LTD."), Some("RICOH GR IIIx"), None), "DNG");
    t.cameras[0].folder = "DP2Q".into();
    t.cameras[1].folder = "RICOH/GR3X".into();
    t.sensor_names = ["FOVEON".into(), "BAYER".into(), String::new()];
    t
}

/// A mixed card: every photo goes to the folder of its camera; two photos of the same name from two card folders
/// land in one folder, the second as `NAME-1`; a photo without a model goes to `Unknown`; the default pattern
/// ignores the camera.
#[test]
fn mixed_card_goes_into_camera_folders() {
    let dir = tmp("mixed");
    let card = dir.join("card/DCIM");
    let dp2q = Some(Body::new(Some("SIGMA"), Some("SIGMA DP2 Quattro"), Some("9300123")));
    let gr = Some(Body::new(Some("RICOH IMAGING COMPANY, LTD."), Some("RICOH GR IIIx"), None));
    let fuji = Some(Body::new(Some("FUJIFILM"), Some("X-T5"), None));
    let cands = vec![
        cand(file(&card.join("100SIGMA"), "DP2Q_0412.X3F", 1, 3000), "2026-12-13", dp2q.clone()),
        cand(file(&card.join("100SIGMA"), "IMG_0001.JPG", 2, 1000), "2026-12-13", dp2q.clone()),
        cand(file(&card.join("101SIGMA"), "IMG_0001.JPG", 3, 1100), "2026-12-13", dp2q),
        cand(file(&card.join("100RICOH"), "GR3X_0098.DNG", 4, 2000), "2026-12-13", gr),
        cand(file(&card.join("100_FUJI"), "DSCF0001.RAF", 5, 2500), "2026-12-12", fuji),
        cand(file(&card.join("SCANS"), "SCAN.PNG", 6, 500), "2026-12-01", None),
    ];
    let target = dir.join("Bibliothek");
    std::fs::create_dir_all(&target).unwrap();
    let dbp = dir.join("library.sqlite");
    let open = || Db::open(&dbp).map_err(|e| e.to_string());
    let opt = options(&target, "{Sensor}/{Camera}/{YYYY}{MM}{DD}", table());
    let e = ci::run_import_in(&open, &cands, &opt, &|_: &[PathBuf]| Ok(()), &AtomicBool::new(false), &|_| {});
    assert!(e.catalog_error.is_none() && e.copy_file.error.is_empty(), "{e:?}");
    assert_eq!(e.copy_file.copied, 6, "{e:?}");
    for rel in [
        "FOVEON/DP2Q/20261213/DP2Q_0412.X3F",
        "FOVEON/DP2Q/20261213/IMG_0001.JPG",
        "FOVEON/DP2Q/20261213/IMG_0001-1.JPG",
        "BAYER/RICOH/GR3X/20261213/GR3X_0098.DNG",
        "X-Trans/X-T5/20261212/DSCF0001.RAF",
        "Unknown/Unknown/20261201/SCAN.PNG",
    ] {
        assert!(target.join(rel).is_file(), "{rel} missing; copies: {:?}", e.copy_file.target_files);
    }
    // the details of the result: folders and the renamed file
    let m = library::import_overview::made(&target, &e.copy_file.source_files, &e.copy_file.target_files);
    assert_eq!(m.renamed, 1);
    assert!(m.folders.contains(&("FOVEON/DP2Q/20261213".to_string(), 3)), "{:?}", m.folders);
    // with the serial number
    let target2 = dir.join("Seriennummer");
    let opt = options(&target2, "{Make}/{Serial}", table());
    let e = ci::run_import_in(&open, &cands[..2], &opt, &|_: &[PathBuf]| Ok(()), &AtomicBool::new(false), &|_| {});
    assert!(e.copy_file.error.is_empty(), "{e:?}");
    assert!(target2.join("SIGMA/9300123/DP2Q_0412.X3F").is_file(), "{:?}", e.copy_file.target_files);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The camera names travel with the order (journal): resuming puts the rest where the first part went, even when
/// the table was changed meanwhile. An order of an older version (no camera names) gets the defaults.
#[test]
fn camera_names_survive_the_journal() {
    let opt = options(Path::new("/x"), "{Camera}", table());
    let back = Options::from_json(&opt.to_json());
    assert_eq!(back.cameras, opt.cameras);
    assert_eq!(back.folder_pattern, "{Camera}");
    let mut old = opt.to_json();
    old.as_object_mut().unwrap().remove("cameras");
    assert_eq!(Options::from_json(&old).cameras, Table::default());
}

/// Real photos of several cameras (copies in the folder of `GRAINEO_TEST_IMPORT_CARD`): read like the import window
/// does, then imported with the camera pattern. Prints where every photo went.
#[test]
fn real_card_of_several_cameras() {
    let Some(card) = std::env::var_os("GRAINEO_TEST_IMPORT_CARD").map(PathBuf::from) else {
        eprintln!("skipped: GRAINEO_TEST_IMPORT_CARD not set");
        return;
    };
    let dir = tmp("real");
    let dbp = dir.join("library.sqlite");
    let open = || Db::open(&dbp).map_err(|e| e.to_string());
    let db = open().unwrap();
    let cands = ci::scan_with(&db, &card, &|_| {}, &|_, _| {});
    assert!(!cands.is_empty());
    let mut t = Table::default();
    for k in &cands {
        if let Some(b) = &k.body {
            t.learn(b, &k.format);
        }
    }
    eprintln!("camera table: {}", t.to_json());
    let target = dir.join("Bibliothek");
    std::fs::create_dir_all(&target).unwrap();
    let at = library::import_steps::Placement { target: &target, by_date: true, pattern: "{Sensor}/{Camera}/{YYYY}{MM}{DD}", backup: None, camera: None, cameras: &t, naming: None };
    let o = library::import_overview::overview(&cands, &at, &|p| p.is_dir(), &AtomicBool::new(false)).unwrap();
    eprintln!("overview: {o:?}");
    let opt = options(&target, "{Sensor}/{Camera}/{YYYY}{MM}{DD}", t);
    let e = ci::run_import_in(&open, &cands, &opt, &|_: &[PathBuf]| Ok(()), &AtomicBool::new(false), &|_| {});
    assert!(e.catalog_error.is_none() && e.copy_file.error.is_empty(), "{e:?}");
    for (s, d) in e.copy_file.source_files.iter().zip(&e.copy_file.target_files) {
        eprintln!("{} → {}", s.file_name().unwrap().to_string_lossy(), d.strip_prefix(&target).unwrap().display());
    }
    let rel: Vec<String> = e.copy_file.target_files.iter().map(|d| d.strip_prefix(&target).unwrap().to_string_lossy().into_owned()).collect();
    let went = |name: &str, prefix: &str| assert!(rel.iter().any(|r| r.starts_with(prefix) && r.ends_with(name)), "{name} not below {prefix}: {rel:?}");
    for (name, prefix) in [("DP3M0454.X3F", "Foveon/DP3 Merrill/"), ("DSCF7106.RAF", "Bayer/FinePix X100/"), ("DSCF7106.JPG", "Bayer/FinePix X100/"), ("DSCF1892.RAF", "Bayer/FinePix X100/"), ("D500_12bit_compressed.NEF", "Bayer/D500/"), ("D850_RAW-S.NEF", "Bayer/D850/"), ("Df_12bit_compressed.NEF", "Bayer/Df/"), ("SCAN0001.PNG", "Unknown/Unknown/")] {
        if card.join("DCIM").exists() && rel.iter().any(|r| r.ends_with(name)) {
            went(name, prefix);
        }
    }
    assert!(o.photos > 0 && o.cameras.len() >= 2, "{o:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
