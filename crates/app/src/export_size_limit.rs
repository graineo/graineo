//! Export with a maximum file size ("Dateigröße begrenzen"): the developed photo is rendered once without output
//! sharpening, [`develop::size_fit`] finds the quality (and, if needed, the smaller size) in memory, the chosen bytes are
//! written once and the metadata added. The metadata count: their size is reserved before the search (measured on the
//! previous photo of the batch) and, should the finished file still be too large, the search runs once more with the
//! measured size taken off.

use std::path::Path;

use develop::export::{Engine, Format};
use develop::size_fit::{self, Fit};
use develop::{Rgb16, Session, Settings};

/// Reserve for the metadata of the first photo of a batch (EXIF + XMP of "Aufnahmedaten" measured at about 3 KB; a
/// larger block, e.g. many keywords, is caught by the second round).
const FIRST_METADATA_RESERVE: u64 = 6_000;
/// Margin on top of the measured metadata size of the previous photo.
const METADATA_MARGIN: u64 = 512;

/// What a limited export wrote.
pub(crate) struct Outcome {
    pub fit: Fit,
    /// size of the finished file (with metadata)
    pub file_bytes: u64,
    pub limit: u64,
    /// report and note of the metadata writer (as `jobs::write_export_metadata` returns them)
    pub meta: (String, String),
}

impl Outcome {
    /// The finished file is within the limit.
    pub fn fits(&self) -> bool {
        self.file_bytes <= self.limit
    }

    /// For the export message: "1,96 MB · Qualität 78 · auf 2400 px verkleinert", or what was not reached.
    pub fn summary(&self) -> String {
        if !self.fits() {
            return crate::trf!(
                "Grenze {a} nicht erreicht: {b} bei {c} px, Qualität {d}",
                a = size_text(self.limit),
                b = size_text(self.file_bytes),
                c = self.fit.width.max(self.fit.height),
                d = self.fit.quality
            );
        }
        let mut t = crate::trf!("{a} · Qualität {b}", a = size_text(self.file_bytes), b = self.fit.quality);
        if self.fit.shrunk {
            t.push_str(&crate::trf!(" · auf {a} px verkleinert", a = self.fit.width.max(self.fit.height)));
        }
        t
    }
}

/// "1,96 MB", "480 KB" (decimal units, as the limit).
pub(crate) fn size_text(bytes: u64) -> String {
    let lang = crate::menu::i18n::language();
    if bytes >= 1_000_000 {
        format!("{} MB", crate::menu::i18n::format::decimal(lang, bytes as f64 / 1e6, 2))
    } else {
        format!("{} KB", (bytes as f64 / 1e3).round() as u64)
    }
}

/// Settings for the base image: everything of the export except the output sharpening, which [`size_fit::fit_image`]
/// applies for the size actually written.
fn base_settings(s: &Settings) -> Settings {
    Settings { output_sharpen: Default::default(), ..s.clone() }
}

/// Base image of a photo of another camera (rawdev), encoded in `space`.
pub(crate) fn render_raw(doc: &rawdev::RawDoc, s: &Settings, space: graineo_color::Space) -> Result<Rgb16, String> {
    rawdev::export::render_color(doc, &base_settings(s), space)
}

/// Base image of a Sigma photo, encoded in `space`; also whether Sigma's exact base was used.
pub(crate) fn render_sigma(sess: &mut Session, s: &Settings, engine: Engine, space: graineo_color::Space) -> Result<(Rgb16, bool), String> {
    develop::export::color::render(sess, &base_settings(s), engine, space).map_err(|e| e.to_string())
}

/// Search, write `out`, add the metadata with `metadata` (which returns its report and note), check the size.
/// `metadata_on`: the metadata writer adds something; `overhead`: measured metadata size of the previous photo of the
/// batch (updated here).
#[allow(clippy::too_many_arguments)]
pub(crate) fn write(
    base: &Rgb16,
    s: &Settings,
    format: Format,
    space: graineo_color::Space,
    limit: u64,
    out: &Path,
    metadata_on: bool,
    overhead: &mut Option<u64>,
    metadata: &mut dyn FnMut(&Path) -> (String, String),
) -> Result<Outcome, String> {
    let t = std::time::Instant::now();
    let mut reserve = if metadata_on { overhead.map(|o| o + METADATA_MARGIN).unwrap_or(FIRST_METADATA_RESERVE) } else { 0 };
    let mut round = 0;
    loop {
        // never below a tenth of the limit for the image itself (a very small limit is then reported as not reached)
        let budget = limit.saturating_sub(reserve).max(limit / 10);
        let fit = size_fit::fit_image(base, format, space, s.output_sharpen, s.output_filter, budget).map_err(|e| e.to_string())?;
        write_file(out, &fit.bytes).map_err(|e| crate::trf!("Zieldatei: {e}", e = e))?;
        let meta = metadata(out);
        let file_bytes = std::fs::metadata(out).map_err(|e| crate::trf!("Zieldatei: {e}", e = e))?.len();
        let added = file_bytes.saturating_sub(fit.bytes.len() as u64);
        if metadata_on {
            *overhead = Some(added);
        }
        round += 1;
        // a second round only when it can help: the file is too large and the measured metadata differ from the reserve
        // (more than reserved, or – with a very small limit – the reserve took room the image could have had)
        let next = added + METADATA_MARGIN;
        let done = file_bytes <= limit || round == 2 || next == reserve || (!fit.reached && next > reserve);
        if done {
            eprintln!(
                "export {}: size limit {} B → {} B (image {} B, metadata {} B), quality {}, {}×{}{}, {} encodes, round {round}, {:.0?}",
                out.display(),
                limit,
                file_bytes,
                fit.bytes.len(),
                added,
                fit.quality,
                fit.width,
                fit.height,
                if fit.reached { "" } else { ", limit not reached" },
                fit.encodes,
                t.elapsed()
            );
            return Ok(Outcome { fit, file_bytes, limit, meta });
        }
        // once more with the measured metadata size taken off
        reserve = next;
    }
}

/// Write the whole file and check it reached the disk (as the other export writers do). The second round rewrites the
/// file of the first, which an image viewer may still hold (Windows): waits briefly for it.
fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(library::files::retry_while_busy(path, || std::fs::File::create(path))?);
    f.write_all(bytes)?;
    f.flush()?;
    f.into_inner().map_err(|e| e.into_error())?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detailed(w: usize, h: usize) -> Rgb16 {
        let data = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let n = ((x * 7919 + y * 104_729) % 9001) as u16;
            [20000 + n * 3, 30000 + ((x * 31) % 9000) as u16, 10000 + ((y * 17 + n as usize) % 20000) as u16]
        });
        Rgb16 { width: w, height: h, data: data.collect() }
    }

    /// The metadata count: a writer that adds 6 KB (within the first reserve) or 40 KB (caught by the second round)
    /// still ends within the limit; the measured size is kept for the next photo.
    #[test]
    fn metadata_count_towards_the_limit() {
        let dir = std::env::temp_dir().join(format!("graineo-size-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = detailed(900, 600);
        let s = Settings::default();
        let out = dir.join("a.jpg");
        let full = size_fit::encode(&img, Format::Jpeg { quality: 92 }, 92, graineo_color::Space::Srgb).unwrap().len() as u64;
        for (extra, metadata_on) in [(0usize, false), (6_000, true), (40_000, true)] {
            let limit = full / 3;
            let mut overhead = None;
            let mut add = |p: &Path| {
                let mut b = std::fs::read(p).unwrap();
                b.extend(std::iter::repeat_n(0u8, extra));
                std::fs::write(p, b).unwrap();
                (String::new(), String::new())
            };
            let o = write(&img, &s, Format::Jpeg { quality: 92 }, graineo_color::Space::Srgb, limit, &out, metadata_on, &mut overhead, &mut add).unwrap();
            let on_disk = std::fs::metadata(&out).unwrap().len();
            assert_eq!(on_disk, o.file_bytes);
            assert!(o.fits() && on_disk <= limit, "extra {extra}: {on_disk} > {limit}");
            assert_eq!(overhead, metadata_on.then_some(extra as u64));
            assert!(o.summary().contains(&o.fit.quality.to_string()));
        }
        // unreachable: the smallest step is written and the message says so
        let mut none = |_: &Path| (String::new(), String::new());
        let o = write(&img, &s, Format::WEBP_DEFAULT, graineo_color::Space::Srgb, size_fit::SizeLimit::MIN_BYTES / 10, &out, false, &mut None, &mut none).unwrap();
        assert!(!o.fits() && !o.fit.reached);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
