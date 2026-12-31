//! `graineo-dev compute-paths <file> --files`: the files and the prints of one photo through the entrances the app uses
//! (`Job::Export`, `engine::picture::render_output`), one line each with a checksum and the time. The checksum of a file covers all of
//! its bytes (without metadata), so two builds with the same list write the same files.
//!
//! The files are written into the data folder and deleted again. `--only=` and `--places=` as for `compute-paths`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};
use develop::export::{Engine, Format, Metadata, Options};
use develop::Settings;
use engine::jobs::{Job, JobResult};
use engine::picture::{render_output, Output, Quality, Refused, Size};
use graineo_color::Space;

/// One file: its name in the list and what the export is asked for.
struct Kind {
    name: &'static str,
    format: Format,
    space: Space,
    engine: Engine,
    gain_map: bool,
    options: Options,
}

fn kinds() -> Vec<Kind> {
    let options = || Options { metadata: Metadata::None, ..Options::default() };
    let kind = |name, format, space| Kind { name, format, space, engine: Engine::Spp, gain_map: false, options: options() };
    let jpeg = Format::Jpeg { quality: 92 };
    let mut limited = kind("JPEG sRGB, size limit", jpeg, Space::Srgb);
    limited.options.file_size_limit = develop::size_fit::SizeLimit { on: true, amount: 1.5, ..Default::default() };
    let mut limited_p3 = kind("JPEG Display P3, size limit", jpeg, Space::DisplayP3);
    limited_p3.options.file_size_limit = limited.options.file_size_limit;
    let mut packed = kind("TIFF 16 bit sRGB, LZW", Format::Tiff16, Space::Srgb);
    packed.options.tiff_compression = develop::tiffw::Compression::Lzw;
    vec![
        kind("JPEG sRGB", jpeg, Space::Srgb),
        kind("JPEG Display P3", jpeg, Space::DisplayP3),
        kind("JPEG Adobe RGB", jpeg, Space::AdobeRgb),
        kind("TIFF 16 bit sRGB", Format::Tiff16, Space::Srgb),
        packed,
        kind("TIFF 16 bit Display P3", Format::Tiff16, Space::DisplayP3),
        kind("TIFF 16 bit Adobe RGB", Format::Tiff16, Space::AdobeRgb),
        kind("PNG 16 bit sRGB", Format::Png16, Space::Srgb),
        kind("WebP lossless sRGB", Format::Webp { quality: 90, lossless: true }, Space::Srgb),
        kind("JPEG XL 8 bit sRGB", Format::Jxl { quality: 92, lossless: false, bits16: false }, Space::Srgb),
        kind("TIFF float", Format::TiffFloat, Space::Srgb),
        kind("OpenEXR", Format::Exr { half: true }, Space::Srgb),
        kind("DNG", Format::Dng, Space::Srgb),
        Kind { gain_map: true, ..kind("JPEG sRGB, gain map", jpeg, Space::Srgb) },
        limited,
        limited_p3,
        Kind { engine: Engine::Own, ..kind("draft, JPEG sRGB", jpeg, Space::Srgb) },
        Kind { engine: Engine::Own, ..kind("draft, TIFF 16 bit sRGB", Format::Tiff16, Space::Srgb) },
        Kind { engine: Engine::Own, ..kind("draft, JPEG XL 8 bit sRGB", Format::Jxl { quality: 92, lossless: false, bits16: false }, Space::Srgb) },
        Kind { engine: Engine::Own, ..kind("draft, JPEG Display P3", jpeg, Space::DisplayP3) },
        Kind { engine: Engine::Own, ..kind("draft, OpenEXR", Format::Exr { half: true }, Space::Srgb) },
    ]
}

/// The settings of [`super::compute_paths_cmd`] that take different ways to a file, and what only files have (border,
/// output size, sharpening, HDR).
fn cases() -> Vec<(&'static str, Settings)> {
    let of = |name: &str| super::compute_paths_cmd::cases().into_iter().find(|c| c.0 == name).expect("a case of compute-paths").1;
    let look = of("look stage");
    let mut print = of("film");
    print.film.print_border = 5.0;
    print.film.paper_white = 2;
    vec![
        ("default", Settings::default()),
        ("look stage", look.clone()),
        ("black and white", of("black and white")),
        ("film", of("film")),
        ("film, border", print),
        ("crop and angle", of("crop and angle")),
        ("without noise reduction", Settings { denoise: false, ..look.clone() }),
        ("small, sharpened, HDR", {
            let mut s = Settings { output_size: Some(develop::export::OutputSize::LongEdge(2400)), ..look };
            s.output_sharpen = develop::output_sharpen::OutputSharpen { target: develop::output_sharpen::Target::Screen, amount: develop::output_sharpen::Amount::High };
            s.hdr.on = Some(true);
            s
        }),
    ]
}

fn sum_of_file(path: &Path) -> Result<(u64, u64)> {
    let bytes = std::fs::read(path)?;
    Ok((bytes.len() as u64, super::compute_paths_cmd::checksum(bytes.chunks(4).map(|c| c.iter().fold(0u32, |v, &b| v << 8 | u32::from(b))))))
}

/// One export through the app's job. The file written, or the message of the failure.
fn export(photo: &Path, s: &Settings, k: &Kind, dir: &Path) -> Result<PathBuf, String> {
    let last = Mutex::new(Err("no answer".to_string()));
    let job = Job::Export {
        items: vec![(photo.to_path_buf(), s.clone(), 0, Default::default())],
        format: k.format,
        engine: k.engine,
        dir: dir.to_path_buf(),
        gain_map: k.gain_map,
        allow_missing_profiles: false,
        as_print: s.film.print_border > 0.0,
        color_space: k.space,
        options: k.options.clone(),
        names: Default::default(),
    };
    engine::jobs::run(job, &|r| {
        if let JobResult::ExportProgress { message, written, .. } = r {
            *last.lock().unwrap() = written.ok_or_else(|| message.untranslated());
        }
    });
    last.into_inner().unwrap()
}

pub fn run(photo: &Path, only: &str, only_places: &str) -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("GRAINEO_DATA_DIR").context("GRAINEO_DATA_DIR missing")?).join(format!("compute-paths-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let name = photo.file_name().unwrap_or_default().to_string_lossy();
    for (case, s) in cases().into_iter().filter(|c| c.0.contains(only)) {
        for k in kinds().iter().filter(|k| k.name.contains(only_places)) {
            let t = Instant::now();
            match export(photo, &s, k, &dir) {
                Ok(file) => {
                    let ms = t.elapsed().as_millis();
                    let (bytes, sum) = sum_of_file(&file)?;
                    std::fs::remove_file(&file)?;
                    println!("{name} | {case} | file {}: {bytes} bytes {sum:016x} {ms} ms", k.name);
                }
                Err(e) => println!("{name} | {case} | file {}: {e}", k.name),
            }
        }
        for space in [Space::Srgb, Space::DisplayP3, Space::AdobeRgb].into_iter().filter(|s| format!("print {}", s.name()).contains(only_places)) {
            let border = s.film.print_border > 0.0;
            let src = engine::jobs::output_source(photo, s.clone(), 0, border, false).map_err(|e| anyhow::anyhow!(e.untranslated()))?;
            for small in [false, true] {
                let t = Instant::now();
                let size = if small { Size::Fitted } else { Size::Full };
                let img = render_output(&src, size, Quality::Exact, Output::for_print(space), &|| true).and_then(|p| p.into_rgb16());
                let size = if small { "small print" } else { "print" };
                match img {
                    Ok(i) => println!("{name} | {case} | {size} {}: {}×{} {:016x} {} ms", space.name(), i.width, i.height, super::compute_paths_cmd::checksum(i.data.iter().map(|&v| v.into())), t.elapsed().as_millis()),
                    Err(Refused::NoWay(_)) => {}
                    Err(e) => println!("{name} | {case} | {size} {}: {e}", space.name()),
                }
            }
        }
    }
    let _ = std::fs::remove_dir(&dir);
    Ok(())
}
