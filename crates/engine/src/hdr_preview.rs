//! The engine's part of the HDR preview (`Job::HdrPreview`): the gain map of an 8-bit preview, the overlay
//! "Leuchtende Bereiche" and the histogram of the HDR rendition. Shown by `hdr_output_ui` of the app.

use develop::Settings;
use rawdev::doc::HdrMap;

/// Histogram of a photo with HDR on: the SDR part (pixels of the HDR rendition up to SDR white, 256 bins as usual)
/// and the part above white, in stops up to the headroom.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HdrHistogram {
    pub sdr: [Vec<u32>; 3],
    /// [`HDR_BINS_PER_EV`] bins per stop above SDR white; the last one also holds everything at the headroom limit
    pub above: [Vec<u32>; 3],
    /// headroom in stops (the slider "HDR-Leuchtkraft")
    pub headroom: f32,
}

/// Bins per stop above SDR white: with [`HDR_WIDTH_PER_EV`] a bin is as wide as one of the 256 SDR bins.
pub const HDR_BINS_PER_EV: usize = 32;
/// Overlay image "Leuchtende Bereiche" at the size of the preview (`w × h`, same frame as the map): the steps of the
/// HDR gain in the colours `levels` (chosen by the interface), transparent below +0.5 EV.
pub fn glow_image(map: &HdrMap, w: usize, h: usize, levels: [[u8; 4]; 3]) -> crate::pixels::Pixels {
    let [t0, t1, t2] = levels;
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let my = (y * map.h / h.max(1)).min(map.h.saturating_sub(1));
        for x in 0..w {
            let mx = (x * map.w / w.max(1)).min(map.w.saturating_sub(1));
            let g = map.log2[my * map.w + mx];
            let c = if g >= 2.0 {
                t2
            } else if g >= 1.0 {
                t1
            } else if g >= 0.5 {
                t0
            } else {
                [0; 4]
            };
            rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&c);
        }
    }
    crate::pixels::Pixels { size: [w, h], rgba }
}

/// Histogram of the HDR rendition of the preview (`rgb` 8-bit sRGB, `w × h`) with its map: per channel the linear
/// SDR value with the gain applied the way a reader does ((c + o) · 2^G − o). Up to SDR white in the 256 sRGB bins,
/// above in stops up to `headroom` (everything beyond lands in the last bin).
pub fn hdr_histogram(rgb: &[u8], w: usize, h: usize, map: &HdrMap, headroom: f32) -> HdrHistogram {
    let lin: [f32; 256] = std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let k = ((headroom * HDR_BINS_PER_EV as f32).ceil() as usize).max(1);
    let mut sdr: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; 256]);
    let mut above: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; k]);
    let o = gainmap::OFFSET;
    for y in 0..h {
        let my = (y * map.h / h.max(1)).min(map.h.saturating_sub(1));
        for x in 0..w {
            let mx = (x * map.w / w.max(1)).min(map.w.saturating_sub(1));
            let g = map.log2[my * map.w + mx];
            let p = &rgb[(y * w + x) * 3..(y * w + x) * 3 + 3];
            for c in 0..3 {
                let code = p[c] as usize;
                if g <= 0.0 {
                    sdr[c][code] += 1;
                    continue;
                }
                let v = (lin[code] + o) * g.exp2() - o;
                if v <= 1.0 {
                    // back to the sRGB scale of the SDR part
                    let e = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055 };
                    sdr[c][((e * 255.0).round() as usize).min(255)] += 1;
                } else {
                    let ev = v.log2() / headroom.max(1e-3);
                    above[c][((ev * k as f32) as usize).min(k - 1)] += 1;
                }
            }
        }
    }
    HdrHistogram { sdr, above, headroom }
}

/// The engine's part of `Job::HdrPreview`: map, overlay and HDR histogram of a preview of `doc`.
pub fn compute(doc: &rawdev::RawDoc, index: usize, settings: Settings, w: usize, h: usize, rgb: Vec<u8>, levels: [[u8; 4]; 3]) -> Done {
    let map = rawdev::export::hdr_preview_map(doc, &settings, &rgb, w, h);
    let glow = map.as_ref().map(|m| glow_image(m, w, h, levels));
    // nothing above white (no map): the HDR histogram still shows the empty stops up to the headroom
    let headroom = settings.hdr.effective(rawdev::export::hdr_auto(doc), settings.film.is_active());
    let hist = headroom.map(|hr| {
        let flat = HdrMap { w: 1, h: 1, log2: vec![0.0], headroom: 1.0, iso: true, base_headroom: 0.0, alt_headroom: 0.0 };
        hdr_histogram(&rgb, w, h, map.as_ref().unwrap_or(&flat), hr)
    });
    Done { index, settings, w, h, rgb, map, glow, hist }
}

/// A computed preview map (`Job::HdrPreview` → `JobResult::HdrPreview`), plain data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Done {
    pub index: usize,
    pub settings: Settings,
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
    pub map: Option<HdrMap>,
    pub glow: Option<crate::pixels::Pixels>,
    pub hist: Option<HdrHistogram>,
}

