//! Expiry test for the camera descriptions added to rawler in `third_party/rawler` (see its MODIFICATIONS.md and
//! `crates/raw/UPSTREAM-GAPS.md`, row `rawler camera list`).
//!
//! - The cameras must be in the camera list rawler was built with (the patch is active).
//! - If the unpatched crates.io source of the locked rawler version is in the local cargo registry and already
//!   describes a camera itself, the test fails: remove our file (and the whole patch once nothing is left).

use std::path::PathBuf;

/// Files added under `third_party/rawler/data/cameras/`, with the model string rawler matches.
const ADDED: &[(&str, &str)] = &[("canon/r1.toml", "Canon EOS R1")];

fn locked_rawler_version() -> String {
    let lock = include_str!("../../../Cargo.lock");
    lock.split("[[package]]")
        .find(|p| p.contains("\nname = \"rawler\"\n"))
        .and_then(|p| p.lines().find_map(|l| l.strip_prefix("version = \"")))
        .map(|v| v.trim_end_matches('"').to_string())
        .expect("rawler in Cargo.lock")
}

#[test]
fn added_cameras_are_built_in() {
    for (_, model) in ADDED {
        let needle = format!("model = \"{model}\"");
        assert!(
            rawler::decoders::CAMERAS_TOML.contains(&needle),
            "rawler was built without {model}: the [patch.crates-io] entry no longer applies (rawler updated?). \
             Re-create third_party/rawler from the new version with the files in MODIFICATIONS.md, or remove them if rawler has them"
        );
    }
}

/// A diagonal matrix is a placeholder: it leaves the camera's channels unmixed, so hues turn (orange → pink, blue →
/// teal; four Phase One and Leaf backs of rawler 0.8.0).
#[test]
fn no_camera_has_a_placeholder_matrix() {
    let mut camera = "";
    let (mut checked, mut bad) = (0, Vec::new());
    for line in rawler::decoders::CAMERAS_TOML.lines() {
        if let Some(m) = line.strip_prefix("clean_model = ") {
            camera = m;
        }
        let Some((_, list)) = line.split_once("= [") else { continue };
        let v: Vec<f32> = list.trim_end_matches(']').split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if v.len() == 9 {
            checked += 1;
            if (0..9).all(|i| i % 4 == 0 || v[i] == 0.0) {
                bad.push(format!("{camera}: {line}"));
            }
        }
    }
    assert!(checked > 1000, "only {checked} matrices found");
    assert!(bad.is_empty(), "placeholder colour matrices: {bad:#?}");
}

#[test]
fn upstream_gap_camera_list() {
    let version = locked_rawler_version();
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")));
    let Some(registry) = home.map(|h| h.join("registry/src")) else { return };
    let Ok(indexes) = sysdirs::vfs::read_dir(&registry) else {
        println!("upstream gap camera list: no cargo registry at {}, not checked", registry.display());
        return;
    };
    let mut checked = false;
    for index in indexes.flatten() {
        let upstream = index.path().join(format!("rawler-{version}/data/cameras"));
        if !upstream.is_dir() {
            continue;
        }
        checked = true;
        for (file, model) in ADDED {
            assert!(
                !upstream.join(file).exists(),
                "workaround obsolete: rawler {version} describes {model} itself; remove third_party/rawler/data/cameras/{file}"
            );
        }
    }
    println!("upstream gap still open: rawler {version} lacks {} added camera(s) (checked against registry: {checked})", ADDED.len());
}
