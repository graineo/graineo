//! graineo: test fixtures. Reference data of the tests are kept outside this copy; the tests that need them run only
//! when `GRAINEO_PRIVATE_FIXTURES` names the folder holding them (otherwise they return early).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

fn dir() -> Option<std::path::PathBuf> {
    std::env::var_os("GRAINEO_PRIVATE_FIXTURES").map(std::path::PathBuf::from)
}

/// Is any of `names` unavailable?
pub fn missing(names: &[&str]) -> bool {
    names.iter().any(|n| dir().is_none_or(|d| !d.join(n).is_file()))
}

/// Content of fixture `name` (only after [`missing`] said it exists).
pub fn get(name: &str) -> &'static str {
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    c.entry(name.to_string())
        .or_insert_with(|| {
            let path = dir().expect("GRAINEO_PRIVATE_FIXTURES").join(name);
            Box::leak(std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).into_boxed_str())
        })
}

/// FNV-1a over the little-endian f32 bits of the raster (the recorded hashes use `to_le_bytes` order). The same
/// form as the stored reference hashes.
pub fn fnv1a_f32(values: &[f32]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for value in values {
        for byte in value.to_bits().to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}
