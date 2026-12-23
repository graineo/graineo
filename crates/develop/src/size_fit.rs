//! Export with a maximum file size (forums, e-mail): the highest quality whose encoded file fits the limit; when even
//! [`MIN_QUALITY`] is too large, the image is made smaller in steps of [`SHRINK_STEP`] (long edge) and the quality is
//! searched again. Everything is encoded in memory, the caller writes the chosen bytes once.
//!
//! The search is generic over the encoder ([`search`]) so it can be checked with a size model; [`fit_image`] runs it on a
//! finished image (output sharpening applied for the size actually written).

use serde::{Deserialize, Serialize};

use crate::export::{Format, OutputSize};
use crate::Rgb16;
use graineo_color::Space;

/// Lowest quality the search goes down to before the image is made smaller.
pub const MIN_QUALITY: u8 = 40;
/// Factor of the long edge per shrinking step.
pub const SHRINK_STEP: f64 = 0.85;
/// The image is never made smaller than this long edge.
pub const MIN_LONG_EDGE: usize = 256;
/// Encodes of the quality search per photo (the shrinking steps come on top, usually one or two).
pub const MAX_ENCODES: usize = 8;
/// Quality steps still searched after shrinking, even when [`MAX_ENCODES`] is used up.
const MIN_SEARCH_AFTER_SHRINK: usize = 3;

/// Unit of [`SizeLimit::amount`] (decimal: 1 KB = 1000 bytes, 1 MB = 1,000,000 bytes, so a file also fits a limit
/// that is meant in binary units).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SizeUnit {
    Kb,
    #[default]
    Mb,
}

/// "Limit file size" of the export dialog (stored in `exportOptions.fileSizeLimit`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SizeLimit {
    pub on: bool,
    /// in [`SizeLimit::unit`]
    pub amount: f32,
    pub unit: SizeUnit,
}

impl Default for SizeLimit {
    fn default() -> Self {
        SizeLimit { on: false, amount: 2.0, unit: SizeUnit::Mb }
    }
}

impl SizeLimit {
    /// Smallest limit that can be set (10 KB).
    pub const MIN_BYTES: u64 = 10_000;

    /// The limit in bytes (at least [`Self::MIN_BYTES`]).
    pub fn bytes(&self) -> u64 {
        let unit = match self.unit {
            SizeUnit::Kb => 1e3,
            SizeUnit::Mb => 1e6,
        };
        let b = (self.amount as f64 * unit).round();
        if b.is_finite() && b > Self::MIN_BYTES as f64 { b as u64 } else { Self::MIN_BYTES }
    }

    /// Limit in bytes when it applies to `format` (on and a lossy format).
    pub fn for_format(&self, format: Format) -> Option<u64> {
        (self.on && supports(format)).then(|| self.bytes())
    }
}

/// Formats whose size can be limited: the lossy ones (JPEG, JPEG XL lossy, WebP lossy). Lossless formats have no
/// quality to lower.
pub fn supports(format: Format) -> bool {
    matches!(format, Format::Jpeg { .. } | Format::Jxl { lossless: false, .. } | Format::Webp { lossless: false, .. })
}

/// Quality set in the dialog for a lossy format (the upper end of the search).
pub fn quality_of(format: Format) -> Option<u8> {
    match format {
        Format::Jpeg { quality } | Format::Jxl { quality, lossless: false, .. } | Format::Webp { quality, lossless: false } => Some(quality),
        _ => None,
    }
}

/// Result of the search.
#[derive(Clone, Debug)]
pub struct Fit {
    /// the encoded file (without metadata added later)
    pub bytes: Vec<u8>,
    pub quality: u8,
    pub width: usize,
    pub height: usize,
    /// made smaller than the image passed in
    pub shrunk: bool,
    /// `bytes` fits the budget; false: even the smallest step at [`MIN_QUALITY`] is too large (`bytes` is that step)
    pub reached: bool,
    /// how many times the image was encoded
    pub encodes: usize,
}

/// One encoded attempt: the bytes and the image size they have.
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// Long edge of shrinking step `k` for an image with long edge `long` (step 0 = `long`).
pub fn step_edge(long: usize, k: u32) -> usize {
    ((long as f64) * SHRINK_STEP.powi(k as i32)).round().max(1.0) as usize
}

/// The last shrinking step that keeps a long edge of at least [`MIN_LONG_EDGE`] (0 for small images).
pub fn last_step(long: usize) -> u32 {
    let mut k = 0;
    while k < 64 && step_edge(long, k + 1) >= MIN_LONG_EDGE {
        k += 1;
    }
    k
}

/// Search: `encode(step, quality)` encodes the image at shrinking step `step` (0 = as given) with `quality`.
/// 1. `top` quality fits → done (one encode).
/// 2. otherwise [`MIN_QUALITY`]: fits → binary search of the quality in between.
/// 3. otherwise shrink: as many steps of [`SHRINK_STEP`] as the size ratio asks for (area ∝ bytes), until
///    [`MIN_QUALITY`] fits or the smallest step is reached (after a jump of several steps up to two steps back while
///    they still fit), then the binary search at that step.
pub fn search(budget: u64, top: u8, long_edge: usize, mut encode: impl FnMut(u32, u8) -> std::io::Result<Encoded>) -> std::io::Result<Fit> {
    let top = top.clamp(MIN_QUALITY, 100);
    let encodes = std::cell::Cell::new(0usize);
    let mut enc = |k: u32, q: u8| {
        encodes.set(encodes.get() + 1);
        encode(k, q).map(|e| (e, q, k))
    };
    let fits = |e: &Encoded| e.bytes.len() as u64 <= budget;
    let first = enc(0, top)?;
    let fit = |(e, q, k): (Encoded, u8, u32), reached: bool, n: usize| Fit { width: e.width, height: e.height, bytes: e.bytes, quality: q, shrunk: k > 0, reached, encodes: n };
    if fits(&first.0) {
        return Ok(fit(first, true, encodes.get()));
    }
    let max_k = last_step(long_edge);
    let mut k = 0;
    let first_size = first.0.bytes.len();
    let mut low = if top == MIN_QUALITY { first } else { enc(0, MIN_QUALITY)? };
    // last step known to be too large at MIN_QUALITY
    let mut too_big = 0;
    while !fits(&low.0) && k < max_k {
        too_big = k;
        // area shrinks by SHRINK_STEP² per step; take the steps the size ratio needs at once
        let ratio = budget as f64 / low.0.bytes.len().max(1) as f64;
        let need = (ratio.ln() / (2.0 * SHRINK_STEP.ln())).ceil();
        let steps = if need.is_finite() && need >= 1.0 { need as u32 } else { 1 };
        k = (k + steps).min(max_k);
        low = enc(k, MIN_QUALITY)?;
    }
    if !fits(&low.0) {
        return Ok(fit(low, false, encodes.get()));
    }
    // a jump of several steps may overshoot (scaling down averages noise away, the file shrinks faster than the area):
    // up to two steps back, as long as they still fit
    for _ in 0..2 {
        if k == 0 || k - 1 <= too_big {
            break;
        }
        let r = enc(k - 1, MIN_QUALITY)?;
        if !fits(&r.0) {
            break;
        }
        k -= 1;
        low = r;
    }
    // binary search: `lo` fits, `hi` does not (at step 0 `top` was tried; after shrinking `top` is untested)
    // The size grows smoothly with the quality: every other step interpolates on the logarithm of the size between the
    // two ends (converges fast), the others halve (keeps the worst case at a binary search).
    let (mut lo, mut hi) = (MIN_QUALITY, if k == 0 { top } else { top + 1 });
    let mut hi_size = if k == 0 { Some(first_size) } else { None };
    let mut best = low;
    let limit = MAX_ENCODES.max(encodes.get() + MIN_SEARCH_AFTER_SHRINK);
    let mut round = 0;
    while hi - lo > 1 && encodes.get() < limit {
        let lo_size = best.0.bytes.len();
        let mid = match hi_size {
            Some(hs) if round % 2 == 0 && hs > lo_size && lo_size > 0 => {
                let t = ((budget as f64).ln() - (lo_size as f64).ln()) / ((hs as f64).ln() - (lo_size as f64).ln());
                let q = lo as f64 + t * (hi - lo) as f64;
                (q.floor() as i32).clamp(lo as i32 + 1, hi as i32 - 1) as u8
            }
            _ => lo + (hi - lo) / 2,
        };
        round += 1;
        let r = enc(k, mid)?;
        if fits(&r.0) {
            lo = mid;
            best = r;
        } else {
            hi = mid;
            hi_size = Some(r.0.bytes.len());
        }
    }
    Ok(fit(best, true, encodes.get()))
}

/// Encode a finished image (samples in `space`) as `format` with `quality` in memory, with the ICC profile of `space`
/// – the same bytes the export would write.
pub fn encode(img: &Rgb16, format: Format, quality: u8, space: Space) -> std::io::Result<Vec<u8>> {
    match format {
        Format::Jpeg { .. } => {
            let dimension = |n| u16::try_from(n).ok().filter(|&n| n > 0);
            let (Some(width), Some(height)) = (dimension(img.width), dimension(img.height)) else {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "JPEG unterstützt Bildmaße von 1 bis 65.535 Pixeln; für größere Bilder TIFF wählen"));
            };
            let icc = if space == Space::Srgb { crate::srgb_icc() } else { Some(space.icc().map_err(std::io::Error::other)?) };
            crate::jpeg_par::encode_rgb(&img.to_rgb8(), width, height, quality, icc.as_deref()).map_err(|e| std::io::Error::other(e.to_string()))
        }
        Format::Jxl { bits16, .. } => crate::jxl::encode(img, space, crate::jxl::Params { quality, lossless: false, bits16 }),
        Format::Webp { .. } => crate::webp::encode(img, space, crate::webp::Params { quality, lossless: false }),
        _ => Err(std::io::Error::other("no lossy format")),
    }
}

/// [`search`] on a developed image: `base` has the output size of the export but no output sharpening yet; each step
/// is scaled from `base` (step 0 = `base`) and sharpened with `sharpen` for the size actually written.
pub fn fit_image(base: &Rgb16, format: Format, space: Space, sharpen: crate::output_sharpen::OutputSharpen, filter: crate::resize::ResizeFilter, watermark: Option<&watermark::Prepared>, budget: u64) -> std::io::Result<Fit> {
    let top = quality_of(format).ok_or_else(|| std::io::Error::other("no lossy format"))?;
    let long = base.width.max(base.height);
    // the image of the step last asked for (the quality search encodes the same step several times)
    let mut current: Option<(u32, Rgb16)> = None;
    search(budget, top, long, |k, q| {
        if current.as_ref().map(|(c, _)| *c) != Some(k) {
            let mut img = if k == 0 {
                Rgb16 { width: base.width, height: base.height, data: base.data.clone() }
            } else {
                let (w, h) = OutputSize::LongEdge(step_edge(long, k) as u32).target_size(base.width, base.height);
                crate::resize::resize(base, w, h, filter)
            };
            crate::output_sharpen::apply(&mut img, sharpen, space);
            if let Some(w) = watermark {
                watermark::apply(&mut img.data, img.width, img.height, 3, w);
            }
            current = Some((k, img));
        }
        let img = &current.as_ref().expect("set above").1;
        Ok(Encoded { bytes: encode(img, format, q, space)?, width: img.width, height: img.height })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Size model: bytes = pixels × bits per pixel of the quality (rising with the quality), plus a fixed header.
    fn model(long: usize, header: usize) -> impl FnMut(u32, u8) -> std::io::Result<Encoded> {
        move |k, q| {
            let edge = step_edge(long, k);
            let (w, h) = (edge, edge * 2 / 3);
            let bpp = 0.4 + (q as f64 - 40.0) * 0.05; // q40: 0.4 bit, q92: 3 bit per pixel
            let n = header + ((w * h) as f64 * bpp / 8.0) as usize;
            Ok(Encoded { bytes: vec![0; n], width: w, height: h })
        }
    }

    fn size(long: usize, header: usize, k: u32, q: u8) -> u64 {
        model(long, header)(k, q).unwrap().bytes.len() as u64
    }

    /// Table: the limit is reached by the quality alone, only by shrinking, or not at all; the result always fits
    /// (or says it does not), is the highest fitting quality at its step and costs at most ~8 encodes.
    #[test]
    fn table_of_limits() {
        let long = 6000; // 6000 × 4000 = 24 MP
        let header = 4000;
        struct Case {
            name: &'static str,
            budget: u64,
            top: u8,
            shrunk: bool,
            reached: bool,
        }
        let cases = [
            Case { name: "top quality fits", budget: 20_000_000, top: 92, shrunk: false, reached: true },
            Case { name: "quality only", budget: 4_000_000, top: 92, shrunk: false, reached: true },
            Case { name: "quality only, top = min", budget: 1_300_000, top: 40, shrunk: false, reached: true },
            Case { name: "shrink", budget: 500_000, top: 92, shrunk: true, reached: true },
            Case { name: "shrink a lot", budget: 60_000, top: 92, shrunk: true, reached: true },
            Case { name: "unreachable", budget: 4_500, top: 92, shrunk: true, reached: false },
        ];
        for c in cases {
            let f = search(c.budget, c.top, long, model(long, header)).unwrap();
            assert_eq!((f.shrunk, f.reached), (c.shrunk, c.reached), "{}: {f:?}", c.name);
            assert!(f.encodes <= MAX_ENCODES + 3, "{}: {} encodes", c.name, f.encodes);
            let k = (0..=last_step(long)).find(|&k| step_edge(long, k) == f.width).expect("a step");
            if c.reached {
                assert!(f.bytes.len() as u64 <= c.budget, "{}", c.name);
                // highest quality at its step (one below the found one is within the search tolerance of 1)
                if f.quality < c.top {
                    assert!(size(long, header, k, f.quality + 1) > c.budget || f.quality + 1 >= c.top, "{}: q {}", c.name, f.quality);
                }
                // never shrunk more than needed: the step before does not fit even at the lowest quality
                if k > 0 {
                    assert!(size(long, header, k - 1, MIN_QUALITY) > c.budget, "{}: step {k}", c.name);
                }
            } else {
                assert_eq!((k, f.quality), (last_step(long), MIN_QUALITY), "{}", c.name);
                assert!(step_edge(long, k) >= MIN_LONG_EDGE);
            }
        }
    }

    #[test]
    fn steps_and_formats() {
        assert_eq!(step_edge(6000, 0), 6000);
        assert_eq!(step_edge(6000, 1), 5100);
        assert!(step_edge(6000, last_step(6000)) >= MIN_LONG_EDGE && step_edge(6000, last_step(6000) + 1) < MIN_LONG_EDGE);
        assert_eq!(last_step(200), 0, "small images are not shrunk");
        // only the lossy formats have the option
        for (f, ok) in [
            (Format::Jpeg { quality: 92 }, true),
            (Format::JXL_DEFAULT, true),
            (Format::Jxl { quality: 92, lossless: true, bits16: true }, false),
            (Format::WEBP_DEFAULT, true),
            (Format::Webp { quality: 90, lossless: true }, false),
            (Format::Tiff16, false),
            (Format::Png16, false),
            (Format::TiffFloat, false),
            (Format::Exr { half: true }, false),
            (Format::Dng, false),
            (Format::DngProfiles, false),
            (Format::RawLayers, false),
        ] {
            assert_eq!(supports(f), ok, "{f:?}");
            let limit = SizeLimit { on: true, ..Default::default() };
            assert_eq!(limit.for_format(f), ok.then_some(2_000_000), "{f:?}");
            assert_eq!(SizeLimit::default().for_format(f), None, "off");
        }
        assert_eq!(SizeLimit { on: true, amount: 500.0, unit: SizeUnit::Kb }.bytes(), 500_000);
        assert_eq!(SizeLimit { on: true, amount: 0.0, unit: SizeUnit::Kb }.bytes(), SizeLimit::MIN_BYTES);
        // stored with English keys
        let v = serde_json::to_value(SizeLimit { on: true, amount: 1.5, unit: SizeUnit::Mb }).unwrap();
        assert_eq!(v, serde_json::json!({"on": true, "amount": 1.5, "unit": "mb"}));
    }

    /// Detailed test image (noise and edges), 16 bit.
    fn detailed(w: usize, h: usize) -> Rgb16 {
        let mut seed = 0x9e37_79b9u32;
        let data = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = (seed % 9000) as i32;
                let base = if (x / 16 + y / 16) % 2 == 0 { 42000 } else { 18000 };
                let v = |o: i32| (base + o + n).clamp(0, 65535) as u16;
                [v(0), v(((x * 37) % 5000) as i32), v(((y * 53) % 7000) as i32)]
            })
            .collect();
        Rgb16 { width: w, height: h, data }
    }

    /// Real encoders: the file fits, carries its ICC profile, and is the size reported; shrinking keeps the aspect.
    #[test]
    fn real_encoders_fit() {
        let img = detailed(1200, 800);
        let sharpen = crate::output_sharpen::OutputSharpen { target: crate::output_sharpen::Target::Screen, ..Default::default() };
        for format in [Format::Jpeg { quality: 92 }, Format::WEBP_DEFAULT, Format::JXL_DEFAULT] {
            let full = encode(&img, format, quality_of(format).unwrap(), Space::Srgb).unwrap().len() as u64;
            for budget in [full / 2, full / 12] {
                let f = fit_image(&img, format, Space::Srgb, sharpen, Default::default(), None, budget).unwrap();
                assert!(f.reached, "{format:?} {budget}");
                assert!(f.bytes.len() as u64 <= budget, "{format:?}: {} > {budget}", f.bytes.len());
                assert!(f.encodes <= MAX_ENCODES + 3);
                if f.shrunk {
                    assert!(f.width < 1200 && (f.width as f64 / f.height as f64 - 1.5).abs() < 0.01, "{}×{}", f.width, f.height);
                }
            }
            // far too small: the smallest step, reported as not reached
            let f = fit_image(&img, format, Space::Srgb, sharpen, Default::default(), None, 300).unwrap();
            assert!(!f.reached && f.shrunk && f.quality == MIN_QUALITY && f.width.max(f.height) >= MIN_LONG_EDGE, "{format:?}");
        }
        // JPEG: the ICC profile of the colour space is inside (it counts towards the size)
        let f = fit_image(&img, Format::Jpeg { quality: 92 }, Space::DisplayP3, Default::default(), Default::default(), None, 200_000).unwrap();
        assert!(f.bytes.windows(11).any(|w| w == b"ICC_PROFILE"));
    }
}
