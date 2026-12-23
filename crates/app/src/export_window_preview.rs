//! Output size and file size estimate of the export window (the quality row, the receipt).
//!
//! The file size of the lossy formats comes from a probe of up to three photos (first, middle, last): after a second
//! without changes, a helper thread encodes their cached developed previews as JPEG with the chosen quality at two
//! sizes. Bytes do not grow with
//! the pixel count one to one – a smaller image holds more detail per pixel – so the two sizes give the exponent of
//! this photo (`bytes ∝ pixels^k`), and the estimate extrapolates from the larger probe to the output size with it.
//! The lossless and raw formats are estimated from the pixel count. Estimates are shown rounded with "≈"; without a
//! probe answer nothing is shown (never a guess that may be far off).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use sysdirs::clock::Instant;

use develop::export::Format;

use crate::export_ui::Scope;
use crate::App;

/// Quiet time before a probe starts.
const REST: Duration = Duration::from_secs(1);
/// Longest edges of the two probe images.
const PROBE_PX: [u32; 2] = [1600, 800];
/// Bounds of the exponent (`bytes ∝ pixels^k`): measured photos lie between, noise or flat areas at the ends.
const EXPONENT: std::ops::RangeInclusive<f64> = 0.5..=1.0;

/// What a probe found: bytes and pixels of the larger image and the exponent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Probe {
    pub bytes: f64,
    pub pixels: f64,
    pub exponent: f64,
}

impl Probe {
    /// Bytes at `pixels` (extrapolated along the photo's own exponent).
    pub fn bytes_at(&self, pixels: f64) -> f64 {
        self.bytes * (pixels / self.pixels.max(1.0)).powf(self.exponent)
    }

    /// From two encodings: (bytes, pixels) of the larger and of the smaller image.
    pub fn from_pair(large: (f64, f64), small: (f64, f64)) -> Probe {
        let k = ((large.0 / small.0.max(1.0)).ln() / (large.1 / small.1.max(1.0)).ln()).clamp(*EXPONENT.start(), *EXPONENT.end());
        let k = if k.is_finite() { k } else { 0.75 };
        Probe { bytes: large.0, pixels: large.1, exponent: k }
    }
}

#[derive(Default)]
pub(crate) struct PreviewState {
    /// what the probe is about and since when it is unchanged
    key: Option<(u64, Instant)>,
    /// the probes of the key's sample photos, `None` while they run
    result: Arc<Mutex<Option<(u64, Vec<Option<Probe>>)>>>,
    started: Option<u64>,
    /// dimensions of photos outside the library (from their header)
    dims: std::collections::HashMap<std::path::PathBuf, Option<(usize, usize)>>,
}

/// Bytes per output pixel of the formats that are not estimated by a probe (16-bit RGB = 6 bytes).
fn fixed_bytes_per_pixel(f: Format, tiff: develop::tiffw::Compression) -> Option<f64> {
    use develop::tiffw::Compression as C;
    let packed = |raw: f64| match tiff {
        C::None => raw,
        C::Lzw => raw * 0.85,
        C::Deflate => raw * 0.75,
    };
    match f {
        Format::Tiff16 => Some(packed(6.0)),
        Format::TiffFloat => Some(packed(12.0)),
        Format::Png16 => Some(6.0 * 0.6),
        Format::Exr { half: true } => Some(6.0 * 0.7),
        Format::Exr { half: false } => Some(12.0 * 0.8),
        Format::Dng => Some(6.0 * 0.9),
        Format::DngProfiles | Format::RawLayers => Some(6.0),
        Format::Jxl { lossless: true, .. } => Some(3.0 * 0.5),
        Format::Webp { lossless: true, .. } => Some(3.0 * 0.45),
        Format::Jpeg { .. } | Format::Jxl { .. } | Format::Webp { .. } => None,
    }
}

/// The JPEG quality the probe uses for a lossy format and the share of the JPEG size the format takes.
fn probe_quality(f: Format) -> Option<(u8, f64)> {
    match f {
        Format::Jpeg { quality } => Some((quality, 1.0)),
        Format::Jxl { quality, lossless: false, .. } => Some((quality, 0.7)),
        Format::Webp { quality, lossless: false } => Some((quality, 0.8)),
        _ => None,
    }
}

/// A size as shown with an estimate: "≈ 80 KB", "≈ 0,4 MB", "≈ 2 MB", "≈ 120 MB", "≈ 1,2 GB" (one or two
/// significant digits – an estimate never pretends to be exact).
pub(crate) fn approx_size(bytes: u64) -> String {
    use crate::menu::i18n::DeComma;
    let b = bytes as f64;
    let text = if b < 95_000.0 {
        format!("{} KB", ((b / 1000.0 / 10.0).round() * 10.0).max(10.0))
    } else if b < 950_000.0 {
        format!("{:.1} MB", b / 1_000_000.0)
    } else if b < 9_500_000.0 {
        format!("{:.0} MB", b / 1_000_000.0)
    } else if b < 950_000_000.0 {
        let mb = b / 1_000_000.0;
        let step = if mb < 100.0 { 5.0 } else { 10.0 };
        format!("{:.0} MB", (mb / step).round() * step)
    } else {
        format!("{:.1} GB", b / 1_000_000_000.0)
    };
    format!("≈ {}", text.de_comma())
}

impl App {
    /// Output size of photo `i` (pixels), from the library's dimensions and the size setting.
    pub(crate) fn export_output_dims(&mut self, i: usize, finished: bool) -> Option<(usize, usize)> {
        let e = self.entries.get(i)?;
        let (w, h) = match self.lib.row_of_image(e.image).and_then(|r| Some((r.width? as usize, r.height? as usize))) {
            Some(d) => d,
            // a photo only viewed (not in the library): its header, read once
            None => {
                let (path, format) = (e.path.clone(), e.format.clone());
                let reachable = e.state == 0;
                let dims = self.export_window.preview.dims.entry(path.clone()).or_insert_with(|| {
                    reachable.then(|| library::exif::read(&path, &format)).flatten().and_then(|c| Some((c.width? as usize, c.height? as usize)))
                });
                (*dims)?
            }
        };
        if !finished || self.export_original {
            return Some((w, h));
        }
        if self.export_upscale {
            return Some((w * 2, h * 2));
        }
        if self.export_limit_size {
            return Some(self.export_size.target_size(w, h));
        }
        Some((w, h))
    }

    /// The photos the probe looks at: the first, the middle and the last of the scope (fewer when there are fewer).
    fn export_probe_samples(items: &[usize]) -> Vec<usize> {
        let mut v: Vec<usize> = [0, items.len() / 2, items.len().saturating_sub(1)].iter().filter_map(|&k| items.get(k).copied()).collect();
        v.dedup();
        v
    }

    /// Estimated sizes (bytes) of the files of the sample photos of `scope` (first one first); `None` while the probe
    /// runs or without dimensions.
    fn export_estimates(&mut self, scope: &Scope) -> Option<Vec<u64>> {
        let samples = Self::export_probe_samples(&scope.items);
        if samples.is_empty() {
            return None;
        }
        if self.export_original {
            return samples.iter().map(|&i| sysdirs::vfs::metadata(&self.entries.get(i)?.path).ok().map(|m| m.len())).collect();
        }
        let pixels: Vec<f64> = samples.iter().map(|&i| self.export_output_dims(i, scope.finished).map(|(w, h)| (w * h) as f64)).collect::<Option<_>>()?;
        if let Some(bpp) = fixed_bytes_per_pixel(self.export_format, self.export_options.tiff_compression) {
            return Some(pixels.iter().map(|px| (px * bpp) as u64).collect());
        }
        let (quality, share) = probe_quality(self.export_format)?;
        let files: Vec<i64> = samples.iter().map(|&i| self.entries[i].file).collect();
        let key = crate::export_stamps::fingerprint(&format!("{files:?}|{quality}"));
        let st = &mut self.export_window.preview;
        let now = Instant::now();
        match st.key {
            Some((k, _)) if k == key => {}
            _ => {
                st.key = Some((key, now));
                *st.result.lock().unwrap_or_else(|e| e.into_inner()) = None;
                st.started = None;
            }
        }
        let since = st.key.map(|(_, t)| t).unwrap_or(now);
        if let Some((k, probes)) = st.result.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if k == key {
                // a photo without a probe counts like the mean of the others
                let found: Vec<(f64, f64)> = probes.iter().zip(&pixels).filter_map(|(p, px)| p.map(|p| (p.bytes_at(*px), *px))).collect();
                if found.is_empty() {
                    return None;
                }
                let mean = found.iter().map(|(b, _)| b).sum::<f64>() / found.len() as f64;
                return Some(probes.iter().zip(&pixels).map(|(p, px)| (p.map(|p| p.bytes_at(*px)).unwrap_or(mean) * share) as u64).collect());
            }
        }
        if st.started != Some(key) {
            if now.duration_since(since) < REST {
                self.egui_ctx.request_repaint_after(REST);
                return None;
            }
            st.started = Some(key);
            let (out, ctx) = (st.result.clone(), self.egui_ctx.clone());
            let sources: Vec<(i64, std::path::PathBuf, String)> = samples.iter().map(|&i| (self.entries[i].file, self.entries[i].path.clone(), self.entries[i].format.clone())).collect();
            sysdirs::thread::background("export-size-probe", move || {
                let probes = sources.iter().map(|(file, path, format)| probe_photo(*file, path, format, quality)).collect();
                *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, probes));
                ctx.request_repaint();
            });
        }
        None
    }

    /// Estimated size of one file (the first photo), for the quality row.
    pub(crate) fn export_estimate_one(&mut self, scope: &Scope) -> Option<u64> {
        self.export_estimates(scope)?.first().copied()
    }

    /// Estimated total of the export: the mean of the sample photos times the number of photos.
    pub(crate) fn export_estimate_total(&mut self, scope: &Scope) -> Option<u64> {
        let v = self.export_estimates(scope)?;
        let mean = v.iter().sum::<u64>() as f64 / v.len().max(1) as f64;
        Some((mean * scope.items.len() as f64) as u64)
    }
}

/// Photos in the strip under the preview.
const STRIP: usize = 5;

impl App {
    /// The thumbnail of photo `i` (the grid's, else the library's small preview), if it is loaded.
    fn export_thumb(&mut self, i: usize) -> Option<egui::TextureHandle> {
        let file = self.entries.get(i)?.file;
        self.entries[i].thumb.clone().or_else(|| self.lib.thumbnail(file))
    }

    /// The left column of the window: a quiet preview of the first photo, the output size ("Ausgabe 2048 × 1365"), the
    /// estimated size of one file and a strip of the photos (design "Import- und Export-Fenster entschlackt").
    pub(crate) fn export_sample_column(&mut self, ui: &mut egui::Ui, scope: &Scope) {
        ui.spacing_mut().item_spacing.y = 10.0;
        let Some(&first) = scope.items.first() else { return };
        let w = ui.available_width();
        let (frame, _) = ui.allocate_exact_size(egui::vec2(w, (w * 0.68).round()), egui::Sense::hover());
        let p = ui.painter().clone();
        p.rect_filled(frame, 4.0, crate::lr::TILE_FILL());
        let marked = self.export_watermark_preview(ui.ctx(), first).filter(|_| scope.finished);
        if let Some(t) = marked.or_else(|| self.export_thumb(first)) {
            let size = t.size_vec2();
            let k = (frame.width() / size.x.max(1.0)).min(frame.height() / size.y.max(1.0));
            let img = egui::Rect::from_center_size(frame.center(), size * k);
            p.image(t.id(), img, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        p.rect_stroke(frame, 4.0, egui::Stroke::new(1.0, crate::lr::RULE()), egui::StrokeKind::Inside);
        let dims = if scope.finished { self.export_output_dims(first, true).map(|(w, h)| format!("{w} × {h}")) } else { None };
        let small = egui::FontId::monospace(crate::lr::SMALL_SIZE);
        let line = |ui: &mut egui::Ui, key: &str, value: &str| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(crate::tr(key)).font(small.clone()).color(crate::lr::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(value).font(small.clone()).color(crate::lr::TEXT_STRONG()));
                });
            });
        };
        if scope.finished {
            line(ui, "Ausgabe", &dims.unwrap_or_else(|| "–".to_string()));
        } else {
            line(ui, "Ausgabe", crate::tr("Original"));
        }
        if let Some(n) = self.export_window.size_note.clone() {
            line(ui, "je Datei", &n);
        }
        if scope.items.len() > 1 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (k, &i) in scope.items.iter().take(STRIP).enumerate() {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 24.0), egui::Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 2.0, crate::lr::TILE_FILL());
                    if let Some(t) = self.export_thumb(i) {
                        let size = t.size_vec2();
                        let kf = (r.width() / size.x.max(1.0)).min(r.height() / size.y.max(1.0));
                        p.image(t.id(), egui::Rect::from_center_size(r.center(), size * kf), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                    }
                    let stroke = if k == 0 { egui::Stroke::new(1.5, crate::lr::TEXT_STRONG()) } else { egui::Stroke::new(1.0, crate::lr::RULE()) };
                    p.rect_stroke(r, 2.0, stroke, egui::StrokeKind::Inside);
                }
            });
        }
    }
}

/// The probe of one photo: its cached developed preview (otherwise a small development of the file) encoded as JPEG
/// with `quality` at the two probe sizes.
fn probe_photo(file: i64, path: &std::path::Path, format: &str, quality: u8) -> Option<Probe> {
    let img = library::preview::read_stored_of_file(file, library::preview::small()).or_else(|| library::preview::read_developed_best(file, library::preview::small()).map(|(img, _)| img)).or_else(|| library::preview::load(path, format, PROBE_PX[0]).ok().map(|(img, _)| img))?;
    let encode = |edge: u32| {
        let long = img.width().max(img.height()).max(1);
        let edge = edge.min(long);
        let small = image::imageops::thumbnail(&img, (edge * img.width() / long).max(1), (edge * img.height() / long).max(1));
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality).encode_image(&small).ok()?;
        Some((bytes.len() as f64, (small.width() * small.height()) as f64))
    };
    let large = encode(PROBE_PX[0])?;
    let small = encode(PROBE_PX[1])?;
    // a preview smaller than the second probe gives no exponent: the typical one
    Some(if small.1 >= large.1 { Probe { bytes: large.0, pixels: large.1, exponent: 0.75 } } else { Probe::from_pair(large, small) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_extrapolates_along_its_exponent() {
        // 4× the pixels, 2.5× the bytes: k = ln 2.5 / ln 4 ≈ 0.66
        let p = Probe::from_pair((250_000.0, 4_000_000.0), (100_000.0, 1_000_000.0));
        assert!((p.exponent - 0.661).abs() < 0.01, "{p:?}");
        let at = p.bytes_at(16_000_000.0);
        assert!((at - 250_000.0 * 4f64.powf(p.exponent)).abs() < 1.0);
        // never steeper than linear, never flatter than the square root
        assert_eq!(Probe::from_pair((500.0, 4.0), (100.0, 1.0)).exponent, 1.0);
        assert_eq!(Probe::from_pair((101.0, 4.0), (100.0, 1.0)).exponent, 0.5);
    }

    #[test]
    fn sizes_are_rounded_as_estimates() {
        assert_eq!(approx_size(81_234), "≈ 80 KB");
        assert!(approx_size(412_000).ends_with("0,4 MB") || approx_size(412_000).ends_with("0.4 MB"));
        assert_eq!(approx_size(1_340_000), "≈ 1 MB");
        assert_eq!(approx_size(118_000_000), "≈ 120 MB");
    }
}
