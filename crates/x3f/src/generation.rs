//! Sensor generation of a Foveon file whose RAW header alone is ambiguous.
//!
//! RAW sections of type 3 with TRUE compression (format 30) are written by the older cameras (SD14/SD15,
//! DP1/DP2 incl. s/x), but some SD1 Merrill files carry the same header as well. The generation then decides
//! black level, saturation and the flat-field tables, so it is taken from the file's content in three steps:
//! the camera model name (PROP `CAMMODEL`), the calibration tables present in the CAMF (the two generations
//! use disjoint table families), and finally the raw size of the older sensors.

use crate::camf::Camf;

/// Sensor generation as told by the file's content (independent of the RAW header).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Generation {
    /// Not determined (only the RAW header is known, or the content gave no answer).
    #[default]
    Unknown,
    /// Merrill sensor (SD1, SD1 Merrill, DP1–DP3 Merrill).
    Merrill,
    /// Older generation (SD9, SD10, SD14, SD15, DP1/DP2 incl. s/x).
    Classic,
}

/// Camera model names of the older generation (as stored in `CAMMODEL`; seen in sample files of every model
/// except DP1X and DP2S, which share the DP1/DP2 sensor).
const CLASSIC_MODELS: &[&str] = &[
    "SIGMA SD9", "SIGMA SD10", "SIGMA SD14", "SIGMA SD15", "SIGMA DP1", "SIGMA DP1S", "SIGMA DP1X", "SIGMA DP2", "SIGMA DP2S",
    "SIGMA DP2X",
];

/// Step 1: the camera model name. `None` for names that do not settle the question (Quattro, unknown).
pub fn from_model(model: &str) -> Option<Generation> {
    let m = model.trim();
    if m.ends_with(" Merrill") || m == "SIGMA SD1" {
        Some(Generation::Merrill)
    } else if CLASSIC_MODELS.iter().any(|c| c.eq_ignore_ascii_case(m)) {
        Some(Generation::Classic)
    } else {
        None
    }
}

/// Step 2: the calibration tables present in the CAMF. Merrill files carry lens-dependent flat-field tables and
/// an image depth; the older files a single flat-field table and fixed saturation levels. `None` if neither or
/// both families are present.
pub fn from_tables<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Generation> {
    let (mut merrill, mut classic) = (false, false);
    for n in names {
        merrill |= matches!(n, "ImageDepth" | "SpatialGain_Fstop" | "ChiefRayAngle") || n.starts_with("SpatialGainsProps_");
        classic |= matches!(n, "SpatialGain" | "SaturationLevel" | "RawSaturationLevel");
    }
    match (merrill, classic) {
        (true, false) => Some(Generation::Merrill),
        (false, true) => Some(Generation::Classic),
        _ => None,
    }
}

/// Steps 1 and 2 together; the CAMF is only parsed when the model name does not answer.
pub fn detect(model: Option<&str>, camf: impl FnOnce() -> Option<Camf>) -> Generation {
    model
        .and_then(from_model)
        .or_else(|| camf().and_then(|c| from_tables(c.entries.keys().map(String::as_str))))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names() {
        for m in ["SIGMA SD1", "SIGMA SD1 Merrill", "SIGMA DP1 Merrill", "SIGMA DP2 Merrill", "SIGMA DP3 Merrill"] {
            assert_eq!(from_model(m), Some(Generation::Merrill), "{m}");
        }
        for m in ["SIGMA SD9", "SIGMA SD10", "SIGMA SD14", "SIGMA SD15", "SIGMA DP1", "SIGMA DP1S", "SIGMA DP2", "SIGMA DP2X"] {
            assert_eq!(from_model(m), Some(Generation::Classic), "{m}");
        }
        for m in ["SIGMA dp2 Quattro", "SIGMA sd Quattro H", "", "SIGMA fp"] {
            assert_eq!(from_model(m), None, "{m}");
        }
    }

    #[test]
    fn table_families() {
        assert_eq!(from_tables(["WhiteBalanceGains", "SpatialGainsProps_8.0_30", "ChiefRayAngle"]), Some(Generation::Merrill));
        assert_eq!(from_tables(["ImageDepth"]), Some(Generation::Merrill));
        assert_eq!(from_tables(["SpatialGain", "SaturationLevel"]), Some(Generation::Classic));
        assert_eq!(from_tables(["WhiteBalanceGains"]), None);
        assert_eq!(from_tables(["SpatialGain", "ImageDepth"]), None);
    }

    #[test]
    fn name_wins_over_tables() {
        assert_eq!(detect(Some("SIGMA SD1 Merrill"), || panic!("CAMF must not be read")), Generation::Merrill);
        assert_eq!(detect(None, || None), Generation::Unknown);
    }
}
