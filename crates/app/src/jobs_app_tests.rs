//! Tests of the engine's jobs that need the interface (language, sidecars, colour proof).

mod camera_time_tests {
    /// The core hands the capture time over as a date text; the language formats it only where it is shown.
    #[test]
    fn capture_time_is_data_formatted_by_the_interface() {
        use crate::menu::i18n::{locale::TestLanguage, Language};
        let t = engine::jobs::camera_time(1_793_109_780); // 2026-10-27 14:03
        assert_eq!(t, engine::text::Text::DateTime("2026-10-27T14:03".into()));
        let de = {
            let _de = TestLanguage::set(Language::De);
            crate::show_text(&t)
        };
        let en = {
            let _en = TestLanguage::set(Language::En);
            crate::show_text(&t)
        };
        assert!(de.contains("27.10.2026"), "{de}");
        assert_ne!(de, en);
    }
}

mod start_values_tests {
    use engine::jobs::*;
    use develop::Settings;
    use std::path::PathBuf;

    /// `Loaded::start_values_from_spp`: true for a Sigma file with SIGMA Photo Pro settings and no own edit, false after
    /// an own edit; the shooting-data summary never carries the note. Skipped without the test photo
    /// (`GRAINEO_TEST_SPP_X3F`, else `testbilder/dp2q/SDIM4388.X3F`).
    #[test]
    #[cfg(unix)]
    fn start_values_note_follows_own_edit() {
        let src = engine::env::var_os("GRAINEO_TEST_SPP_X3F").map(PathBuf::from).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testbilder/dp2q/SDIM4388.X3F"));
        if !src.exists() {
            return;
        }
        let dir = sysdirs::temp_dir().join(format!("graineo-start-values-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let x3f = dir.join("SDIM4388.X3F");
        let _ = sysdirs::vfs::remove_file(&x3f);
        std::os::unix::fs::symlink(&src, &x3f).unwrap();

        let (spp, meta) = crate::sidecar::load(&x3f);
        let loaded = load(&x3f, &spp, || true).expect("open").expect("loaded");
        assert!(loaded.start_values_from_spp);
        assert!(loaded.info.iter().any(|(k, _)| k == "Startwerte"));
        assert!(loaded.summary.contains(" mm") && !loaded.summary.contains("SIGMA") && !loaded.summary.contains("Sigma"), "{}", loaded.summary);

        let edited = Settings { exposure: 0.3, ..spp };
        crate::sidecar::save(&x3f, &edited, &meta).unwrap();
        let loaded = load(&x3f, &edited, || true).expect("open").expect("loaded");
        assert!(!loaded.start_values_from_spp);
        assert!(!loaded.info.iter().any(|(k, _)| k == "Startwerte"));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}

mod export_proof_tests {
    use engine::jobs::*;
    use develop::export::{Engine, Format};
    use develop::Settings;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let root = sysdirs::temp_dir().join(format!("graineo-{name}-{}-{}", sysdirs::process::id(), sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_nanos()));
        sysdirs::vfs::create_dir_all(&root).unwrap();
        root
    }

    /// The colour proof (and its gamut warning) is display only: switching it sends no job, and an export made with an
    /// active proof is byte-identical to one without.
    #[test]
    fn colour_proof_changes_no_export_and_starts_no_job() {
        use crate::proof::{self, Proof};
        let _lock = proof::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tmp("export-proof");
        let source = root.join("bild.jpg");
        let data: Vec<u16> = (0..64 * 48).flat_map(|i| [(i * 13 % 65536) as u16, 65535, (i * 7 % 65536) as u16]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 64, height: 48, data }, &source, 95).unwrap();
        let export = |dir: &str| {
            let target = root.join(dir);
            for space in [graineo_color::Space::Srgb, graineo_color::Space::DisplayP3] {
                run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, engine::meta::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: target.join(format!("{space:?}")), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: space, options: Default::default(), names: Default::default() }, &|_| {});
            }
            ["Srgb", "DisplayP3"].map(|d| sysdirs::vfs::read(target.join(d).join("bild.jpg")).unwrap())
        };
        let before = export("ohne");
        let sent = SENT.with(|c| c.get());
        proof::set(Proof::Srgb);
        proof::toggle_warning();
        proof::toggle();
        proof::toggle();
        proof::set(Proof::ProPhoto);
        assert_eq!(SENT.with(|c| c.get()), sent, "switching the proof sent a job");
        let with = export("mit");
        proof::toggle_warning();
        proof::set(Proof::Full);
        assert_eq!(before, with);
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }
}
