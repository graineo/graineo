//! A test build with `GRAINEO_SHARED_MODULES` must find the shared modules everywhere the model is loaded from,
//! not only in the module list ("Installed"): one resolver (`module::folder`) for all.
use std::path::Path;

fn sparse(dir: &Path, d: &library::module::Definition) {
    for f in d.files {
        let p = dir.join(f.target);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::File::create(&p).unwrap().set_len(f.size).unwrap();
    }
    std::fs::write(dir.join("module.json"), b"{}").unwrap();
}

#[test]
fn encoder_folders_follow_the_shared_modules_folder() {
    let root = std::env::temp_dir().join(format!("graineo-shared-enc-{}", std::process::id()));
    let (own, shared) = (root.join("data"), root.join("shared"));
    std::fs::create_dir_all(&own).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &own);
    std::env::set_var(library::module::SHARED_ENV, &shared);
    assert!(library::semantic::text_folder().is_none());
    assert!(library::semantic::image_folder().is_none());
    sparse(&shared.join("text-encoder"), &library::module::TEXT);
    sparse(&shared.join("image-encoder"), &library::module::IMAGE);
    assert_eq!(library::semantic::text_folder(), Some(shared.join("text-encoder")));
    assert_eq!(library::semantic::image_folder(), Some(shared.join("image-encoder")));
    assert_eq!(library::search_model::Stage::Fast.folder(), Some(shared.join("text-encoder")));
    // the own copy wins as soon as it is complete
    sparse(&own.join("modules").join("text-encoder"), &library::module::TEXT);
    assert_eq!(library::semantic::text_folder(), Some(own.join("modules").join("text-encoder")));
    let _ = std::fs::remove_dir_all(&root);
}
