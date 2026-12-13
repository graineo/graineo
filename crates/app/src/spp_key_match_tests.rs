//! The key of Sigma's base the interface builds equals the one the engine installs the base under, for every camera
//! class (Merrill, Quattro, sd Quattro (H), Classic): after the base for the photo arrived, the zoomed view counts it as
//! installed (`PreviewFacts::base`) and asks for nothing more. In the browser the interface cannot read the file, so
//! the class comes from opening the photo (`develop::quattro::remember_class`); this test takes the same way and also
//! checks that the engine names the file's family in its measurement.
//!
//! Needs `GRAINEO_DATA_DIR` and X3F files of the classes (`GRAINEO_TEST_X3F`, separated by `;`, only read); skipped
//! without them.

use develop::{Binning, Settings};
use engine::jobs::*;
use std::path::PathBuf;
use std::sync::Mutex;

#[test]
fn interface_and_engine_agree_on_the_base_key_for_every_class() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let files: Vec<PathBuf> = engine::env::var("GRAINEO_TEST_X3F").map(|v| v.split(';').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default();
    if files.is_empty() {
        eprintln!("skipped: no GRAINEO_TEST_X3F");
        return;
    }
    // as the app at start (`binning_ui::init`)
    develop::quattro::enable_binning(true);
    for path in files {
        let prepared_file = develop::quattro::is_prepared(&path);
        // the app's default for Quattro files is binning off, every other class keeps the neutral value
        let settings = Settings { binning: if prepared_file { Binning::Off } else { Settings::default().binning }, ..Settings::default() };
        let current = engine::live::Counter::new(0);
        let opened = Mutex::new(None);
        run_inner(Job::Open { index: 0, path: path.clone(), settings: settings.clone(), copy: None, generation: engine::live::Generation::at(0, current) }, &|r| {
            if let JobResult::Opened { loaded, .. } = r {
                *opened.lock().unwrap() = Some(loaded);
            }
        });
        let loaded = opened.into_inner().unwrap().unwrap_or_else(|| panic!("{} did not open", path.display()));
        assert!(loaded.previews.sigma, "{}", path.display());
        // the interface's side, as on arrival of `Opened`
        develop::quattro::remember_class(&path, loaded.cal.model);
        let key = settings.spp_key(&path);
        assert_eq!(key.prepared, loaded.cal.model.is_prepared(), "class of the key {}", path.display());
        assert_eq!(key.prepared, prepared_file, "class of the file {}", path.display());
        let (ready, family) = (Mutex::new(None), Mutex::new(None));
        run_inner(Job::Spp { index: 0, path: path.clone(), id: Some(loaded.doc()), mode: key.clone(), cancel: engine::live::Cancel::new(), prefetch: false, only: None }, &|r| match r {
            JobResult::SppReady { mode, .. } => *ready.lock().unwrap() = Some(mode),
            JobResult::Measured(m) => *family.lock().unwrap() = Some(m.work),
            _ => {}
        });
        assert_eq!(ready.into_inner().unwrap().as_ref(), Some(&key), "base delivered for the key asked {}", path.display());
        if let Some(engine::perf_probe::Work::SigmaBase { quattro }) = family.into_inner().unwrap() {
            assert_eq!(quattro, prepared_file, "family of the measurement {}", path.display());
        }
        let want = develop::session::spp_key_hash(&settings.spp_key(&path));
        assert!(loaded.previews.base.fits(want), "{}: installed {:#x}, the interface wants {want:#x}", path.display(), loaded.previews.base.installed());
        eprintln!("{}: class {} – key equal, base installed", path.display(), if prepared_file { "Quattro/Classic" } else { "Merrill" });
    }
}
