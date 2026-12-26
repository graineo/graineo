//! Bundles every camera look found in `looks/<camera>/<style>.x3look` (sorted by name). The list of
//! bundled looks is therefore exactly the set of files in that folder; nothing has to be registered twice.
//! Personal looks never live here: they are files in the user's data folder (`rawdev::looks`).
// build scripts run on the build machine: std::fs is right here (platform facades are for the engine code)
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    // The folder of the package being built, asked at run time: work trees sharing one target folder share this
    // compiled script, and `env!` would keep the path of the tree it was compiled in (maybe deleted since). For the
    // same reason the watched paths are relative (cargo resolves them against the package).
    let dir = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo")).join("looks");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=looks");
    let mut names = Vec::new();
    let cams = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("camera looks {}: {e}", dir.display()));
    for cam in cams.flatten() {
        println!("cargo:rerun-if-changed=looks/{}", cam.file_name().to_string_lossy());
        let Ok(styles) = std::fs::read_dir(cam.path()) else { continue };
        for f in styles.flatten() {
            let p = f.path();
            if p.extension().and_then(|e| e.to_str()) == Some("x3look") {
                let style = p.file_stem().unwrap().to_string_lossy().into_owned();
                names.push(format!("{}/{}", cam.file_name().to_string_lossy(), style));
            }
        }
    }
    // never a program without its looks
    assert!(!names.is_empty(), "no camera looks in {}", dir.display());
    names.sort();
    let mut out = String::from("&[\n");
    for n in &names {
        let _ = writeln!(out, "    ({n:?}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/looks/{n}.x3look\"))),");
    }
    out.push(']');
    let target = Path::new(&std::env::var("OUT_DIR").unwrap()).join("looks.rs");
    std::fs::write(target, out).unwrap();
}
