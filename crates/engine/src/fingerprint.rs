//! Fingerprints of development settings: a stored preview counts as current while its fingerprint matches the
//! settings of the photo. One rule for the engine (rendering previews) and the interface (keeping them on screen).

use develop::{Settings, View};

/// Revision of the development: raise it when the rendering changes visibly, so that stored previews no longer
/// count as current (their fingerprints stop matching).
pub const REVISION: u64 = 1;

/// FNV-1a over `bytes`.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn normalized(s: &Settings) -> Settings {
    Settings { view: View::Developed, ..s.clone() }
}

/// Fingerprint of the standard development of an unedited photo (Lightroom initial values or the defaults).
pub fn start_fp() -> u64 {
    fnv(b"start") ^ REVISION.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Fingerprint of settings (the defaults count as the standard development; the view does not count).
pub fn settings_fp(s: &Settings) -> u64 {
    let n = normalized(s);
    if n == normalized(&Settings::default()) {
        return start_fp();
    }
    let json = serde_json::to_string(&n).unwrap_or_default();
    fnv(json.as_bytes()) ^ REVISION.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_view_do_not_count() {
        assert_eq!(settings_fp(&Settings::default()), start_fp());
        let s = Settings { view: View::RawComposite, ..Settings::default() };
        assert_eq!(settings_fp(&s), start_fp());
    }
}
