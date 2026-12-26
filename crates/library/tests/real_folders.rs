//! A test program never touches the user's folders, wherever it lies and whatever it is called: this program copies
//! itself under another name into another folder and runs there, with an empty home folder in the temp directory.

use std::path::{Path, PathBuf};
use std::process::Command;

fn files(d: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        v.push(p.clone());
        if p.is_dir() {
            v.extend(files(&p));
        }
    }
    v
}

/// Started by the test below in the copy: writes a setting, the library, a log and a cache file at the default places.
#[test]
#[ignore = "started by the test below"]
fn writes_at_the_default_places() {
    let home = PathBuf::from(std::env::var_os("REAL_FOLDERS_HOME").expect("only from the test below"));
    assert!(sysdirs::home().unwrap().starts_with(&home));
    library::settings::set_checked("language", serde_json::json!("de")).unwrap();
    drop(library::db::Db::standard().unwrap());
    let places = [
        library::data_dir(),
        library::db_path(),
        library::cache_folder(),
        sysdirs::app_data_dir().unwrap(),
        sysdirs::cache_dir().unwrap(),
        sysdirs::app_cache_dir(sysdirs::APP).unwrap(),
        sysdirs::app_logs_dir(sysdirs::APP).unwrap(),
        sysdirs::cache_root::dir(sysdirs::cache_root::CacheArea::Faces),
        sysdirs::cache_root::dir(sysdirs::cache_root::CacheArea::Bases),
    ];
    let own = sysdirs::test_program_dir().unwrap();
    for p in &places {
        assert!(p.starts_with(&own), "{}", p.display());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    }
    assert!(library::db_path().is_file() && library::data_dir().join("settings.json").is_file());
    let _ = std::fs::remove_dir_all(own);
    println!("wrote at the default places");
}

#[test]
fn a_renamed_copy_elsewhere_stays_out_of_the_home_folder() {
    let base = std::env::temp_dir().join(format!("graineo-real-folders-{}", std::process::id()));
    let (home, temp, bin) = (base.join("home"), base.join("temp"), base.join("bin"));
    for d in [&home, &temp, &bin] {
        std::fs::create_dir_all(d).unwrap();
    }
    let copy = bin.join(format!("anything{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    let mut c = Command::new(&copy);
    c.args(["--ignored", "--exact", "writes_at_the_default_places", "--nocapture"]).current_dir(&base);
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy().to_string();
        if k.starts_with("GRAINEO_") || k.starts_with("CARGO") || k.starts_with("XDG_") {
            c.env_remove(k);
        }
    }
    for k in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "REAL_FOLDERS_HOME"] {
        c.env(k, &home);
    }
    for k in ["TMPDIR", "TEMP", "TMP"] {
        c.env(k, &temp);
    }
    let out = c.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("wrote at the default places"), "{text}");
    assert_eq!(files(&home), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&base);
}
