//! "Beste Fotos" with TOPIQ the whole way through the library (`aesthetic::job::run` → installed module → scheduler of
//! `aesthetic::pixels` → card or processor → stored values), once on the card and once on the processor with several
//! photos at once. Runs only with the files at hand and an own data folder:
//!
//! - `GRAINEO_DATA_DIR`: an empty folder (the module and the settings go there)
//! - `GRAINEO_TOPIQ_NET`: the converted network (`topiq-iaa.safetensors`)
//! - `GRAINEO_TOPIQ_PHOTOS`: folder with person-free photos (directly in it)
//!
//! `cargo test --release -p library --test topiq_run -- --nocapture`

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use library::aesthetic::{self, job, store, topiq, ScorerKind};
use library::db::Db;

fn library_of(dir: &std::path::Path, photos: &[PathBuf], name: &str) -> (Db, Vec<i64>) {
    let db = Db::open(&dir.join(format!("{name}.sqlite"))).unwrap();
    let root = photos[0].parent().unwrap();
    db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'x', 'own')", [format!("{}/", root.display())]).unwrap();
    db.conn.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).unwrap();
    let mut ids = Vec::new();
    for (i, p) in photos.iter().enumerate() {
        let f = library::format_from_extension(&p.to_string_lossy()).unwrap();
        let id = 1000 + i as i64;
        db.conn
            .execute("INSERT INTO file(id, folder, name, format, status) VALUES(?1, 1, ?2, ?3, 0)", rusqlite::params![id, p.file_name().unwrap().to_string_lossy(), f])
            .unwrap();
        ids.push(id);
    }
    (db, ids)
}

#[test]
fn best_photos_on_card_and_processor() {
    let (Some(data), Some(net), Some(dir)) = (std::env::var_os("GRAINEO_DATA_DIR"), std::env::var_os("GRAINEO_TOPIQ_NET"), std::env::var_os("GRAINEO_TOPIQ_PHOTOS")) else {
        eprintln!("GRAINEO_DATA_DIR/GRAINEO_TOPIQ_NET/GRAINEO_TOPIQ_PHOTOS not set: skipped");
        return;
    };
    let data = PathBuf::from(data);
    // the module as installed: the network, its description, the consent to non-commercial use
    let folder = library::module::own_folder(&library::module::TOPIQ_IAA);
    std::fs::create_dir_all(&folder).unwrap();
    let target = folder.join(topiq::FILE);
    if !target.exists() {
        std::fs::hard_link(PathBuf::from(&net), &target).or_else(|_| std::fs::copy(PathBuf::from(&net), &target).map(|_| ())).unwrap();
    }
    std::fs::write(folder.join("module.json"), r#"{"id":"topiq-iaa"}"#).unwrap();
    library::module::confirm_non_commercial(&library::module::TOPIQ_IAA, "test").unwrap();
    assert!(library::module::usable(&library::module::TOPIQ_IAA), "module not usable");
    aesthetic::set_chosen(Some(ScorerKind::Topiq));

    let mut photos: Vec<PathBuf> = std::fs::read_dir(PathBuf::from(dir)).unwrap().flatten().map(|e| e.path()).filter(|p| library::format_from_extension(&p.to_string_lossy()).is_some()).collect();
    photos.sort();
    photos.truncate(24);
    let never = AtomicBool::new(false);
    let mut runs = Vec::new();
    for (name, card) in [("card", true), ("processor", false)] {
        // SAFETY: tests of this program run one after the other (one test), nothing reads the variable meanwhile
        unsafe { std::env::set_var("GRAINEO_AESTHETIC_GPU", if card { "1" } else { "0" }) };
        let (db, ids) = library_of(&data, &photos, name);
        let e = job::estimate(&db, ScorerKind::Topiq, &ids);
        let t = Instant::now();
        let n = job::run(&db, ScorerKind::Topiq, &ids, &never, &|_| {}).unwrap();
        let secs = t.elapsed().as_secs_f64();
        eprintln!("{name}: {n} values in {secs:.1} s ({:.0} ms per photo), estimate before: {:.1} s", secs * 1e3 / n as f64, e.seconds);
        assert_eq!(n, photos.len());
        let r = store::Ranks::load(&db, topiq::ID);
        runs.push(ids.iter().map(|f| r.raw(*f).unwrap()).collect::<Vec<f32>>());
        // the second estimate knows this computer's time per photo
        let e2 = job::estimate(&db, ScorerKind::Topiq, &[999_999]);
        eprintln!("{name}: learnt time per photo {:.0} ms", e2.seconds * 1e3);
    }
    let worst = runs[0].iter().zip(&runs[1]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    eprintln!("card against processor: max |Δ| {worst:.6}");
    assert!(worst <= 0.01);
}
