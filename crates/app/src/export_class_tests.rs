//! An export does not depend on the computer class (`perf_mode`, `detail_plan`): the planner only changes what is
//! computed ahead and for the view, never the export. The class reaches the computing core through its rules
//! (`engine::plan_rules`, e.g. a finished image kept decoded at full resolution); the export reads and computes the
//! same in both. A JPEG made here; a Sigma photo and a RAW with `GRAINEO_TEST_PLANNER_X3F` / `GRAINEO_TEST_PLANNER_RAW`
//! (copies, only read).

use develop::export::{Engine, Format};
use develop::Settings;
use engine::jobs::*;
use std::path::PathBuf;

#[test]
fn export_is_the_same_in_every_computer_class() {
    use crate::perf_mode::Tier;
    crate::detail_plan::install_engine_rules();
    let root = std::env::temp_dir().join(format!("graineo-export-class-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let jpeg = root.join("gradient.jpg");
    image::RgbImage::from_fn(1600, 1000, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x * 3 + y) % 256) as u8])).save(&jpeg).unwrap();
    let mut sources = vec![jpeg];
    for var in ["GRAINEO_TEST_PLANNER_X3F", "GRAINEO_TEST_PLANNER_RAW"] {
        if let Some(p) = std::env::var_os(var) {
            sources.push(PathBuf::from(p));
        }
    }
    for src in &sources {
        let mut files = Vec::new();
        for tier in [Tier::Exact, Tier::Saving] {
            crate::perf_mode::force_tier_for_test(tier);
            let dir = root.join(format!("{tier:?}-{}", src.file_name().unwrap().to_string_lossy()));
            run_inner(Job::Export { items: vec![(src.clone(), Settings::default(), 0, engine::meta::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() }, &|_| {});
            let out: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "jpg")).collect();
            assert_eq!(out.len(), 1, "{}: {out:?}", src.display());
            files.push(std::fs::read(&out[0]).unwrap());
        }
        crate::perf_mode::force_tier_for_test(Tier::Exact);
        assert!(files[0] == files[1], "{}: export differs between the classes", src.display());
        eprintln!("export {}: {} bytes, identical in both classes", src.display(), files[0].len());
    }
    std::fs::remove_dir_all(root).unwrap();
}
