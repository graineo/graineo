//! Workaround `nikon_he`: plain "not supported" for Nikon High Efficiency NEF.
//!
//! - **Gap in rawler:** rawler cannot decode Nikon's High Efficiency (HE/HE*) NEF compression and wraps its refusal in "possibly corrupt
//!   image", which would call an intact file damaged. Its enum name has a typo ("HighEfficency").
//! - **Affected files:** NEF of the Z 8, Z 9, Z f, Z 6III and later with HE or HE* compression.
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler decodes HE NEF (then the detection and [`crate::NIKON_HE`] go), or at least reports it as unsupported.
//! - **Expiry test:** manual: `GRAINEO_TEST_NEF_HE_DIR=<folder with HE NEF> cargo test -p raw --test nikon_samples` (only with files already on
//!   disk); `rawler_version_is_the_one_checked` fails on every rawler update as a reminder.

/// Does a rawler error refuse Nikon's High Efficiency compression? rawler 0.8 says "NEF compression
/// Some(HighEfficency) is not supported" (its enum name has a typo; "HighEfficencyStar" for HE*). Matched on letters
/// and digits only, case-insensitively, and on the common prefix "higheffic", so the correct spelling, spaces or
/// another wrapping of the enum name are recognised as well. The test `rawler_version_is_the_one_checked` breaks on
/// every rawler update, so the text is checked again then.
pub(crate) fn is_nikon_he_refusal(s: &str) -> bool {
    let flat: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
    flat.contains("nefcompression") && flat.contains("higheffic")
}
