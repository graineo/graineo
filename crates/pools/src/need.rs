//! What preparing the full resolution of a photo needs in memory, per way of computing it: the one estimate that the
//! planner, the room checks of work ahead (`mem_budget` in the app) and the room check of the card's memory book
//! (`gpu_device::room`) use. Measured (`rawdev/tests/full_need.rs`, `develop/tests/base_need.rs`), with a margin; the
//! tests hold every estimate at or above the measurement and at most 1.5 × above it.

/// The way the full resolution is computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// a finished image (JPEG, HEIC, TIFF, PNG): `decoded_held` – its pixels decoded on opening are still there (else
    /// read from the file again); `detail` – noise reduction or lens correction make a detail stage of its own
    Finished { decoded_held: bool, detail: bool },
    /// Bayer RAW: demosaic, then the detail stage (`detail`: with noise reduction)
    Bayer { detail: bool },
    /// X-Trans RAW
    XTrans { detail: bool },
    /// Sigma's exact base: Merrill (and Classic), Quattro
    Merrill,
    Quattro,
}

/// Bytes of working memory and of the graphics card's memory book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Need {
    pub ram: u64,
    pub card: u64,
}

/// Bytes per pixel (working memory, card) of each way, with the graphics card computing (`gpu`) or the processor
/// alone: the measured peak of the footprint (M1 Pro, 10.12.2026, `rawdev/tests/full_need.rs`, each case in a process
/// of its own, two runs; 50-MP JPEG/HEIC/TIFF made from DSCF7106, X100 RAF, DP3M0454, DP1MhSLI0100, SDQ_0812) rounded
/// up so that it covers every run and stays within 1.5 × of the smallest. On unified memory the footprint holds what
/// the card computes with; jobs that are not booked (finished images) show only there. X-Trans has no released photo:
/// Bayer × 1.1 (detail stage 312 against 288 MB at 26 / 24 MP) – an estimate. The
/// card: what a job of the way may book at most ([`crate::GPU_BYTES_PER_PIXEL`]; finished images book nothing).
fn per_pixel(way: Way, gpu: bool) -> (f64, f64) {
    let card = if gpu && !matches!(way, Way::Finished { .. }) { crate::GPU_BYTES_PER_PIXEL as f64 } else { 0.0 };
    let ram = match (way, gpu) {
        // measured 0: the decoded pixels are the detail stage
        (Way::Finished { decoded_held: true, detail: false }, _) => 1.0,
        // measured 9.2–9.5: decoding again
        (Way::Finished { decoded_held: false, detail: false }, _) => 12.0,
        // measured 47.6–62.1 (card) and 42.7–43.0 (processor), held or decoded again: the noise reduction of 50 MP
        (Way::Finished { detail: true, .. }, true) => 66.0,
        (Way::Finished { detail: true, .. }, false) => 48.0,
        // measured 70.8–78.5 / 57.2–57.4 with noise reduction, 63.6–71.7 / 45.1–45.2 without
        (Way::Bayer { detail: true }, true) => 82.0,
        (Way::Bayer { detail: true }, false) => 62.0,
        (Way::Bayer { detail: false }, true) => 76.0,
        (Way::Bayer { detail: false }, false) => 50.0,
        (Way::XTrans { detail: true }, true) => 90.0,
        (Way::XTrans { detail: true }, false) => 68.0,
        (Way::XTrans { detail: false }, true) => 84.0,
        (Way::XTrans { detail: false }, false) => 55.0,
        // measured 102.4–105.2 (Merrill), 122.3–141.0 (Quattro)
        (Way::Merrill, _) => 110.0,
        (Way::Quattro, _) => 145.0,
    };
    (ram, card)
}

/// Preparing the full resolution of `pixels` pixels the way `way` does it (`gpu`: the card computes).
pub fn full_resolution(way: Way, gpu: bool, pixels: u64) -> Need {
    let (r, c) = per_pixel(way, gpu);
    Need { ram: (pixels as f64 * r) as u64, card: (pixels as f64 * c) as u64 }
}

/// The whole image of the zoomed view at full resolution on top of the prepared full resolution (the output rendered
/// whole, its 8-bit copy with the half level): measured 4.0 B/px for a finished image with noise reduction (its
/// output reads the detail stage in strips), 10.0 without, X100 12.8 (card) / 6.8 (processor).
pub fn whole_image(way: Way, gpu: bool, pixels: u64) -> Need {
    let ram = match way {
        Way::Finished { detail: true, .. } => 6.0,
        _ if gpu => 15.0,
        _ => 10.0,
    };
    let card = if gpu && !matches!(way, Way::Finished { .. }) { crate::GPU_BYTES_PER_PIXEL as f64 } else { 0.0 };
    Need { ram: (pixels as f64 * ram) as u64, card: (pixels as f64 * card) as u64 }
}

/// The neural denoising of a photo nobody shows: the file decoded again, its full resolution and the denoised image
/// (12 bytes per pixel each, the decoder's buffers), the network's own buffers on top.
pub fn denoise(pixels: u64) -> Need {
    Need { ram: pixels * 45 + 500_000_000, card: 200_000_000 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_image_needs_less_than_a_raw() {
        let px = 50_000_000;
        let held = full_resolution(Way::Finished { decoded_held: true, detail: false }, true, px);
        let again = full_resolution(Way::Finished { decoded_held: false, detail: false }, true, px);
        let raw = full_resolution(Way::Bayer { detail: true }, true, px);
        assert!(held.ram < again.ram && again.ram < raw.ram);
        assert_eq!(held.card, 0);
    }
}
