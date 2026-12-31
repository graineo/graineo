//! Print job: renders every page of a print layout in full quality and writes it as PDF, JPEG or TIFF. Each photo is
//! developed once at the size its cells need ([`crate::print_source`]: in full resolution through the export's
//! rendering, small cells from the photo's preview stage), cut and scaled to its cells (Lanczos3, also upwards),
//! output-sharpened and placed into the page raster, which is written band by band ([`print::output`]). On its own
//! thread with the export's priority; the interface only polls the progress and can cancel.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use develop::{Rgb16, Settings};
use eframe::egui;
use print::layout::{layout_fixed, PhotoSpec};
use print::raster::{prepare_cell, targets, CellImage, PageRaster};
use print::template::{Output, PageSpace, Template};
use print::Image16;

use crate::print_timing::{Step, Timing};

/// A photo of the job.
#[derive(Clone)]
pub(crate) struct JobPhoto {
    pub path: PathBuf,
    pub settings: Settings,
    pub image: i64,
    /// shown name (messages)
    pub name: String,
    /// size and caption as laid out in the preview (the size is corrected after developing)
    pub spec: PhotoSpec,
    /// key in the library's preview cache (draft mode)
    pub preview_key: Option<u64>,
}

/// Where the pages go.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Destination {
    /// a file chosen by the user (PDF: all pages; JPEG/TIFF: one file per page, further pages get "-2", "-3" …)
    File(PathBuf),
    /// a PDF in the temp folder, handed to the system's print dialog afterwards
    Printer(PathBuf),
}

pub(crate) struct Request {
    pub template: Template,
    pub photos: Vec<JobPhoto>,
    pub unprintable: Option<print::template::Margins>,
    pub page_info: String,
    pub destination: Destination,
    pub previews: Option<Arc<library::preview::Cache>>,
    /// photos fixed to cells: (cell, index into `photos` or kept empty), see `print::layout::assign_cells`
    pub fixed: Vec<(usize, Option<usize>)>,
}

pub(crate) enum Update {
    /// page `page` (from 1) of `pages` is being prepared: photo `photo` of `photos` on it
    Progress { page: usize, pages: usize },
    Done(Result<Outcome, String>),
}

#[derive(Debug)]
pub(crate) struct Outcome {
    pub files: Vec<PathBuf>,
    pub pages: usize,
    pub seconds: f64,
    /// for the printer: the PDF to hand to the print dialog
    pub printer_pdf: Option<PathBuf>,
    /// the chosen file existed already: it stays untouched, the page went to a free name ("name-2.pdf")
    pub kept_existing: Option<PathBuf>,
}

/// A running job.
pub(crate) struct Running {
    rx: Receiver<Update>,
    pub cancel: Arc<AtomicBool>,
    /// last progress: (page, pages)
    pub progress: (usize, usize),
}

impl Running {
    /// New messages; `Some` once the job is over.
    pub fn poll(&mut self) -> Option<Result<Outcome, String>> {
        for u in self.rx.try_iter() {
            match u {
                Update::Progress { page, pages } => self.progress = (page, pages),
                Update::Done(r) => return Some(r),
            }
        }
        None
    }
}

/// Start the job on its own thread.
pub(crate) fn start(req: Request, ctx: egui::Context) -> Running {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let pages = layout_fixed(&req.template, &req.photos.iter().map(|p| p.spec.clone()).collect::<Vec<_>>(), req.unprintable, &req.page_info, &req.fixed).pages.len();
    sysdirs::thread::Builder::new()
        .name("print".into())
        .spawn(move || {
            let _job = library::conn::as_job();
            let _work = library::upkeep::job(library::upkeep::JobKind::Print);
            pools::platform::set_priority(pools::platform::Priority::UserInitiated);
            let send = |u: Update| {
                let _ = tx.send(u);
                ctx.request_repaint();
            };
            let r = run(req, &c, &|page, pages| send(Update::Progress { page, pages }));
            send(Update::Done(r));
        })
        .expect("print thread");
    Running { rx, cancel, progress: (0, pages) }
}

/// Colour space of the page.
pub(crate) fn space(t: &Template) -> graineo_color::Space {
    match t.job.color.space {
        PageSpace::AdobeRgb => graineo_color::Space::AdobeRgb,
        PageSpace::Srgb => graineo_color::Space::Srgb,
    }
}

/// The printer profile of the template (colour managed by graineo): its bytes for the file and the conversion of the
/// page into it. `None`: the printer manages the colour.
pub(crate) fn printer_conversion(t: &Template, space: graineo_color::Space) -> Result<Option<(Vec<u8>, print::icc::Lut)>, String> {
    let c = &t.job.color;
    let (print::template::ColorMode::Profile, Some(path)) = (c.mode, c.profile.as_deref()) else { return Ok(None) };
    let printer = print::icc::PrinterProfile::load(Path::new(path)).map_err(|e| crate::trf!("Druckerprofil nicht lesbar: {e}", e = e))?;
    let lut = print::icc::printer_lut(&space.profile(), &|x| space.decode(x), &|x| space.encode(x), &printer, c.intent, c.black_point)?;
    Ok(Some((printer.bytes, lut)))
}

fn cancelled() -> String {
    crate::tr("abgebrochen").into()
}

/// The whole job (also called directly by the tests).
pub(crate) fn run(req: Request, cancel: &AtomicBool, progress: &dyn Fn(usize, usize)) -> Result<Outcome, String> {
    let t0 = sysdirs::clock::Instant::now();
    let t = &req.template;
    let ppi = t.job.effective_ppi() as f64;
    let bits16 = t.job.effective_bits16();
    let space = space(t);
    // with a printer profile the page is converted into it and the file carries that profile
    let (icc, lut) = match printer_conversion(t, space)? {
        Some((bytes, lut)) => (bytes, Some(lut)),
        None => (space.icc().map_err(|e| format!("ICC: {e}"))?, None),
    };
    let mut specs: Vec<PhotoSpec> = req.photos.iter().map(|p| p.spec.clone()).collect();
    let first = layout_fixed(t, &specs, req.unprintable, &req.page_info, &req.fixed);
    let pages = first.pages.len();
    if pages == 0 {
        return Err(crate::tr("Keine Seite zu drucken").into());
    }
    // a page that is too large for the chosen resolution would exhaust the memory: refuse it before anything is rendered
    if let Err(e) = print::raster::check_size(&first, ppi) {
        return Err(crate::trf!(
            "Seite zu groß zum Drucken: {w} × {h} Pixel bei {ppi} ppi, höchstens {max} MP und {edge} Pixel je Seite. Bitte kleineres Papier oder weniger ppi wählen.",
            w = e.width,
            h = e.height,
            ppi = ppi.round(),
            max = print::raster::MAX_PAGE_PIXELS / 1_000_000,
            edge = print::raster::MAX_EDGE
        ));
    }
    let output = match &req.destination {
        Destination::Printer(_) => Output::Pdf,
        Destination::File(_) => match t.job.output {
            Output::Printer => Output::Pdf,
            o => o,
        },
    };
    let target = match &req.destination {
        Destination::File(p) | Destination::Printer(p) => p.clone(),
    };
    // never into an Apple Photos library or another program's package
    library::write_target::check(&target).map_err(|e| crate::menu::i18n::tr_msg(&e).into_owned())?;
    // never over an existing file (as the export): the chosen file may be an original or another photo, even when the
    // save dialog asked "Replace?". A file actually written under the chosen name gets a free one ("name-2.pdf").
    let writes_target = matches!(req.destination, Destination::File(_)) && (output == Output::Pdf || pages == 1);
    let chosen = target.clone();
    let target = if writes_target { engine::jobs::free_target_name(&target).map_err(|e| crate::show_text(&e))? } else { target };
    let kept_existing = (target != chosen).then_some(chosen);
    if let Some(dir) = target.parent() {
        sysdirs::vfs::create_dir_all(dir).map_err(|e| crate::trf!("Zielordner: {e}", e = e))?;
    }
    let mut files = Vec::new();
    let timing = Timing::default();
    let mut pdf: Option<print::output::PdfWriter<std::io::BufWriter<sysdirs::vfs::File>>> = None;
    let pdf_side = target.with_file_name(format!(".{}.part", target.file_name().unwrap_or_default().to_string_lossy()));
    if output == Output::Pdf {
        let f = sysdirs::vfs::File::create(&pdf_side).map_err(|e| crate::trf!("Zieldatei: {e}", e = e))?;
        pdf = Some(print::output::PdfWriter::new(std::io::BufWriter::new(f), &icc).map_err(|e| e.to_string())?);
    }
    let result = (|| -> Result<(), String> {
        for page in 0..pages {
            if cancel.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            progress(page + 1, pages);
            let cells = page_cells(&req, &mut specs, page, ppi, space, lut.as_ref(), cancel, None, None, &timing)?;
            let l = layout_fixed(t, &specs, req.unprintable, &req.page_info, &req.fixed);
            let raster = PageRaster::new(&l, page, ppi, cells);
            timing.measure(Step::Write, || -> Result<(), String> {
                match output {
                    Output::Pdf | Output::Printer => {
                        pdf.as_mut().expect("pdf writer").page(&raster, l.width_mm, l.height_mm, bits16).map_err(|e| e.to_string())?;
                        Ok(())
                    }
                    Output::Jpeg | Output::Tiff => {
                        let path = page_file(&target, page, pages)?;
                        let ppi_u = ppi.round() as u32;
                        print::output::atomic_file(&path, |w| match output {
                            Output::Jpeg => print::output::write_jpeg(w, &raster, &icc, ppi_u, t.job.jpeg_quality),
                            _ => print::output::write_tiff(w, &raster, &icc, ppi_u, bits16),
                        })
                        .map_err(|e| crate::trf!("Zieldatei: {e}", e = e))?;
                        files.push(path);
                        Ok(())
                    }
                }
            })?;
        }
        Ok(())
    })();
    if let Some(w) = pdf {
        let finished = result.as_ref().ok().map(|_| w.finish().map_err(|e| e.to_string()).and_then(|b| {
            let f = b.into_inner().map_err(|e| e.to_string())?;
            f.sync_all().map_err(|e| e.to_string())
        }));
        match finished {
            Some(Ok(())) => {
                sysdirs::vfs::rename(&pdf_side, &target).map_err(|e| crate::trf!("Zieldatei: {e}", e = e))?;
                files.push(target.clone());
            }
            Some(Err(e)) => {
                let _ = sysdirs::vfs::remove_file(&pdf_side);
                return Err(e);
            }
            None => {
                let _ = sysdirs::vfs::remove_file(&pdf_side);
            }
        }
    }
    result?;
    if Timing::wanted() {
        eprintln!("{}", timing.line(pages, t0.elapsed().as_secs_f64()));
    }
    let printer_pdf = matches!(req.destination, Destination::Printer(_)).then(|| target.clone());
    Ok(Outcome { files, pages, seconds: t0.elapsed().as_secs_f64(), printer_pdf, kept_existing })
}

/// Developed photos kept between soft proof renders of the same settings (key: [`source_key`]), each reduced to what
/// its cells need at the print resolution, so a zoom or another page of the same photos does not develop again.
pub(crate) type SourceCache = std::sync::Mutex<std::collections::HashMap<String, Arc<Image16>>>;

/// Key of a developed photo in a [`SourceCache`]: file, settings, darkroom border, page space, draft.
pub(crate) fn source_key(p: &JobPhoto, t: &Template) -> String {
    let settings = serde_json::to_string(&p.settings).unwrap_or_default();
    format!("{}|{}|{}|{:?}|{}|{:?}", p.path.display(), settings, t.page.darkroom_border, t.job.color.space, t.job.draft, p.preview_key)
}

/// Page `page` of the request, rendered exactly as the print renders it (the same development, cutting, Lanczos
/// scaling and output sharpening, [`page_cells`]) but at `ppi` (the screen's resolution of the page) and without the
/// printer conversion: the page in its page space, 16 bit, for the soft proof. `sources` keeps the developed photos.
pub(crate) fn render_page(req: &Request, page: usize, ppi: f64, cancel: &AtomicBool, sources: &SourceCache) -> Result<Image16, String> {
    render_region(req, page, ppi, None, cancel, sources)
}

/// Pixels a region render computes beyond its edges (sharpening and Lanczos need their neighbours; cut afterwards).
const REGION_MARGIN: i64 = 32;

/// Like [`render_page`], but only the part `region` ([x0, y0, x1, y1) in page pixels at `ppi`, clipped to the page) when
/// given: the 1:1 view renders the visible tiles of a page that would not fit in memory as a whole.
pub(crate) fn render_region(req: &Request, page: usize, ppi: f64, region: Option<[i64; 4]>, cancel: &AtomicBool, sources: &SourceCache) -> Result<Image16, String> {
    let t = &req.template;
    let space = space(t);
    let mut specs: Vec<PhotoSpec> = req.photos.iter().map(|p| p.spec.clone()).collect();
    let l = layout_fixed(t, &specs, req.unprintable, &req.page_info, &req.fixed);
    if page >= l.pages.len() {
        return Err(crate::tr("Keine Seite zu drucken").into());
    }
    print::raster::check_size(&l, ppi).map_err(|e| format!("{} × {}", e.width, e.height))?;
    let (pw, ph) = l.size_px(ppi);
    let Some(r) = region else {
        let cells = page_cells(req, &mut specs, page, ppi, space, None, cancel, Some(sources), None, &Timing::default())?;
        let l = layout_fixed(t, &specs, req.unprintable, &req.page_info, &req.fixed);
        return Ok(PageRaster::new(&l, page, ppi, cells).full());
    };
    let r = [r[0].clamp(0, pw as i64), r[1].clamp(0, ph as i64), r[2].clamp(0, pw as i64), r[3].clamp(0, ph as i64)];
    if r[2] <= r[0] || r[3] <= r[1] {
        return Ok(Image16::new(0, 0));
    }
    let e = [(r[0] - REGION_MARGIN).max(0), (r[1] - REGION_MARGIN).max(0), (r[2] + REGION_MARGIN).min(pw as i64), (r[3] + REGION_MARGIN).min(ph as i64)];
    let cells = page_cells(req, &mut specs, page, ppi, space, None, cancel, Some(sources), Some(e), &Timing::default())?;
    let l = layout_fixed(t, &specs, req.unprintable, &req.page_info, &req.fixed);
    let raster = PageRaster::new(&l, page, ppi, cells);
    let mut band = Vec::new();
    raster.band(r[1] as usize, (r[3] - r[1]) as usize, &mut band);
    let (w, h) = ((r[2] - r[0]) as usize, (r[3] - r[1]) as usize);
    let mut out = Image16::new(w, h);
    for y in 0..h {
        let s = (y * raster.width + r[0] as usize) * 3;
        out.data[y * w * 3..(y + 1) * w * 3].copy_from_slice(&band[s..s + w * 3]);
    }
    Ok(out)
}

/// A developed photo reduced so that its cells on `page` at the print resolution `print_ppi` still get at least their
/// pixels from it (only downwards; a reduction of less than 30 % keeps the full image, as the print uses it).
fn reduced_for_cells(src: Image16, l: &print::layout::Layout, page: usize, photo: usize, print_ppi: f64) -> Image16 {
    let mut need = 0f64;
    for (k, rect) in targets(l, page, print_ppi) {
        let placed = &l.pages[page].photos[k];
        if placed.photo != photo {
            continue;
        }
        let frac = (placed.crop[2] - placed.crop[0]).min(placed.crop[3] - placed.crop[1]).max(1e-3);
        need = need.max(((rect[2] - rect[0]).max(rect[3] - rect[1])) as f64 / frac);
    }
    let short = src.width.min(src.height) as f64;
    let f = need / short.max(1.0);
    if need <= 0.0 || f >= 0.7 {
        return src;
    }
    let f = f.max(1e-3);
    lanczos(&src, ((src.width as f64 * f).ceil() as usize).max(1), ((src.height as f64 * f).ceil() as usize).max(1))
}

/// File of page `page` for JPEG/TIFF: the chosen name for a single page (already made free by [`run`]), otherwise
/// "name-1", "name-2" … (never over an existing file).
fn page_file(target: &Path, page: usize, pages: usize) -> Result<PathBuf, String> {
    if pages == 1 {
        return Ok(target.to_path_buf());
    }
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    engine::jobs::free_target_name(&target.with_file_name(format!("{stem}-{}{ext}", page + 1))).map_err(|e| crate::show_text(&e))
}

/// The photos of page `page`, scaled to their cells. Each photo is developed once (also with several cells on the
/// page), at the size its cells need ([`crate::print_source`]: several small developments at a time, a full one
/// alone); its true shape replaces the estimate in `specs`, so fitting uses the developed image's shape.
#[allow(clippy::too_many_arguments)]
fn page_cells(req: &Request, specs: &mut [PhotoSpec], page: usize, ppi: f64, space: graineo_color::Space, lut: Option<&print::icc::Lut>, cancel: &AtomicBool, sources: Option<&SourceCache>, region: Option<[i64; 4]>, timing: &Timing) -> Result<Vec<CellImage>, String> {
    let t = &req.template;
    let print_ppi = t.job.effective_ppi() as f64;
    let photos_on_page: Vec<usize> = {
        let l = layout_fixed(t, specs, req.unprintable, &req.page_info, &req.fixed);
        let mut v: Vec<usize> = l.pages[page].photos.iter().map(|p| p.photo).collect();
        v.dedup();
        v
    };
    let full = crate::print_source::FullTurn::default();
    let mut cells = Vec::new();
    let mut rest = &photos_on_page[..];
    while !rest.is_empty() {
        // asked again for every group: fewer at a time as soon as memory gets short
        let (group, later) = rest.split_at(crate::print_source::workers().min(rest.len()));
        rest = later;
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        // developed side by side (kept ones are taken as they are), then placed in the page's order
        let estimated: &[PhotoSpec] = specs;
        let develop = |n: usize| -> Result<Arc<Image16>, String> {
            let i = group[n];
            let p = &req.photos[i];
            let key = sources.map(|_| source_key(p, t));
            if let Some(kept) = sources.zip(key.as_ref()).and_then(|(c, k)| c.lock().ok()?.get(k).cloned()) {
                return Ok(kept);
            }
            if cancel.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            // the layout with this photo's shape (the estimate, or a developed image's)
            let laid_out = |shape: Option<(usize, usize)>| {
                let mut s = estimated.to_vec();
                if let Some((w, h)) = shape {
                    (s[i].width, s[i].height) = (w as u32, h as u32);
                }
                layout_fixed(t, &s, req.unprintable, &req.page_info, &req.fixed)
            };
            let need = |shape: Option<(usize, usize)>| crate::print_source::needed_edge(&laid_out(shape), page, i, print_ppi);
            let img = timing.measure(Step::Develop, || if t.job.draft { crate::print_source::draft(req, p, space) } else { crate::print_source::developed(p, t, space, &need, &full, &|| !cancel.load(Ordering::SeqCst)) });
            if img.is_err() && cancel.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            let img = img?;
            // the soft proof keeps it, reduced to what its cells need at the print's resolution
            let img = Arc::new(match sources {
                Some(_) => {
                    let l = laid_out(Some((img.width, img.height)));
                    reduced_for_cells(img, &l, page, i, print_ppi)
                }
                None => img,
            });
            if let (Some(c), Some(k)) = (sources, key) {
                if let Ok(mut c) = c.lock() {
                    c.insert(k, img.clone());
                }
            }
            Ok(img)
        };
        let developed = crate::print_source::in_parallel(group.len(), &develop);
        for (&i, src) in group.iter().zip(developed) {
            let src = src?;
            // its true shape (a reduced copy keeps the full photo's aspect, the layout only uses that)
            specs[i].width = src.width as u32;
            specs[i].height = src.height as u32;
            let l = layout_fixed(t, specs, req.unprintable, &req.page_info, &req.fixed);
            for (k, rect) in targets(&l, page, ppi) {
                let placed = &l.pages[page].photos[k];
                if placed.photo != i {
                    continue;
                }
                // a region: only the part of the cell inside it, as the matching part of the photo's crop
                let (rect, part) = match region {
                    None => (rect, placed.clone()),
                    Some(e) => {
                        let i = [rect[0].max(e[0]), rect[1].max(e[1]), rect[2].min(e[2]), rect[3].min(e[3])];
                        if i[2] <= i[0] || i[3] <= i[1] {
                            continue;
                        }
                        let (cw, ch) = ((rect[2] - rect[0]).max(1) as f64, (rect[3] - rect[1]).max(1) as f64);
                        let [u0, v0, u1, v1] = placed.crop;
                        let u = |x: i64| u0 + (u1 - u0) * (x - rect[0]) as f64 / cw;
                        let v = |y: i64| v0 + (v1 - v0) * (y - rect[1]) as f64 / ch;
                        let mut p = placed.clone();
                        p.crop = [u(i[0]), v(i[1]), u(i[2]), v(i[3])];
                        (i, p)
                    }
                };
                let (w, h) = ((rect[2] - rect[0]).max(1) as usize, (rect[3] - rect[1]).max(1) as usize);
                let mut img = timing.measure(Step::Scale, || prepare_cell(&src, &part, w, h, &lanczos));
                if !t.job.draft {
                    timing.measure(Step::Sharpen, || {
                        // below the print's resolution (the page fitted on screen) only what the screen can show
                        if ppi < print_ppi - 0.5 {
                            print::sharpen::apply_screen(&mut img, ppi, t.job.sharpen);
                        } else {
                            print::sharpen::apply(&mut img, ppi, t.job.sharpen);
                        }
                    });
                }
                if let Some(lut) = lut {
                    timing.measure(Step::Colour, || lut.apply16(&mut img.data));
                }
                cells.push(CellImage { rect, img });
            }
        }
    }
    Ok(cells)
}

fn lanczos(img: &Image16, w: usize, h: usize) -> Image16 {
    let src = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
    let r = develop::resize::lanczos3_cpu(&src, w, h);
    Image16 { width: r.width, height: r.height, data: r.data }
}

#[cfg(test)]
mod tests {
    use super::*;
    use print::template::builtin;

    fn photos(dir: &Path) -> Vec<JobPhoto> {
        [(1800u32, 1200u32), (1200, 1800), (1500, 1500)]
            .into_iter()
            .enumerate()
            .map(|(n, (w, h))| {
                let path = dir.join(format!("photo{n}.png"));
                image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 60 + 60 * n as u8])).save(&path).unwrap();
                JobPhoto { path, settings: Settings::default(), image: 0, name: format!("photo{n}.png"), spec: PhotoSpec { width: w, height: h, caption: format!("photo{n}.png"), offset: [0.0; 2], chapter: None }, preview_key: None }
            })
            .collect()
    }

    fn adobe_packed(icc: &[u8]) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        std::io::Write::write_all(&mut z, icc).unwrap();
        z.finish().unwrap()
    }

    fn pdfinfo(path: &Path) -> Option<String> {
        let out = sysdirs::process::Command::new("pdfinfo").arg(path).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Full path without a printer: three PNGs developed in full, A4 contact sheet and A3+ single pages as PDF,
    /// JPEG and TIFF; page size in pt, pixel size, profile and resolution checked.
    #[test]
    fn print_to_files() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-print-job-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let ph = photos(&dir);
        let never = AtomicBool::new(false);

        // contact sheet A4, PDF 16 bit, 150 ppi (quick)
        let mut t = builtin().into_iter().find(|t| t.name == "Kontaktbogen A4 5 × 6").unwrap();
        t.job.ppi = 150;
        t.job.bits16 = true;
        t.job.output = Output::Pdf;
        let pdf = dir.join("sheet.pdf");
        let r = run(Request { template: t.clone(), photos: ph.clone(), unprintable: None, page_info: "test".into(), destination: Destination::File(pdf.clone()), previews: None, fixed: Vec::new() }, &never, &|_, _| {}).unwrap();
        assert_eq!((r.pages, r.files.len()), (1, 1));
        let bytes = sysdirs::vfs::read(&pdf).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/MediaBox [0 0 595.2756 841.8898]"));
        assert!(text.contains("/Width 1240 /Height 1754"), "A4 at 150 ppi");
        assert!(text.contains("/BitsPerComponent 16"));
        let adobe = graineo_color::Space::AdobeRgb.icc().unwrap();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        std::io::Write::write_all(&mut z, &adobe).unwrap();
        let packed = z.finish().unwrap();
        assert!(bytes.windows(64).any(|w| w == &packed[..64]), "Adobe RGB profile embedded");
        if let Some(info) = pdfinfo(&pdf) {
            assert!(info.lines().any(|l| l.starts_with("Pages:") && l.trim_end().ends_with(" 1")), "{info}");
            assert!(info.contains("595.276 x 841.89 pts"), "{info}");
        }

        // A3+ one photo per page, three pages, TIFF 8 bit at 100 ppi, sRGB
        let mut t = builtin().into_iter().find(|t| t.name == "1 Foto, A3+, 15 mm Rand").unwrap();
        t.job.ppi = 100;
        t.job.output = Output::Tiff;
        t.job.color.space = PageSpace::Srgb;
        let r = run(Request { template: t.clone(), photos: ph.clone(), unprintable: None, page_info: String::new(), destination: Destination::File(dir.join("a3.tif")), previews: None, fixed: Vec::new() }, &never, &|_, _| {}).unwrap();
        assert_eq!(r.files.len(), 3);
        assert!(r.files[0].ends_with("a3-1.tif") && r.files[2].ends_with("a3-3.tif"));
        let img = image::open(&r.files[1]).unwrap();
        assert_eq!((img.width(), img.height()), (print::layout::px(329.0, 100.0) as u32, print::layout::px(483.0, 100.0) as u32));

        // JPEG: single page keeps the chosen name
        t.job.output = Output::Jpeg;
        let r = run(Request { template: t.clone(), photos: ph[..1].to_vec(), unprintable: None, page_info: String::new(), destination: Destination::File(dir.join("one.jpg")), previews: None, fixed: Vec::new() }, &never, &|_, _| {}).unwrap();
        assert_eq!(r.files, vec![dir.join("one.jpg")]);
        assert_eq!(r.kept_existing, None);

        // an existing file (here a photo in its folder) is never replaced, neither by JPEG nor by PDF: the page gets a
        // free name and the file stays byte for byte
        let original = dir.join("IMG_0001.jpg");
        sysdirs::vfs::write(&original, b"camera original").unwrap();
        let r = run(Request { template: t.clone(), photos: ph[..1].to_vec(), unprintable: None, page_info: String::new(), destination: Destination::File(original.clone()), previews: None, fixed: Vec::new() }, &never, &|_, _| {}).unwrap();
        assert_eq!(r.files, vec![dir.join("IMG_0001-2.jpg")]);
        assert_eq!(r.kept_existing.as_deref(), Some(original.as_path()));
        assert_eq!(sysdirs::vfs::read(&original).unwrap(), b"camera original");
        let mut tp = t.clone();
        tp.job.output = Output::Pdf;
        let r = run(Request { template: tp, photos: ph[..1].to_vec(), unprintable: None, page_info: String::new(), destination: Destination::File(pdf.clone()), previews: None, fixed: Vec::new() }, &never, &|_, _| {}).unwrap();
        assert_eq!(r.files, vec![dir.join("sheet-2.pdf")]);
        assert_eq!(sysdirs::vfs::read(&pdf).unwrap(), bytes, "earlier PDF unchanged");

        // colour managed by graineo: the page goes through the printer profile, the PDF carries that profile; photos
        // fixed to cells keep their cells
        let icc_path = dir.join("test-printer.icc");
        let printer_icc = print::icc::synthetic_printer_profile();
        sysdirs::vfs::write(&icc_path, &printer_icc).unwrap();
        let mut tc = builtin().into_iter().find(|t| t.name == "4 Fotos, A4").unwrap();
        tc.job.ppi = 72;
        tc.job.output = Output::Pdf;
        tc.job.color = print::template::ColorOptions { mode: print::template::ColorMode::Profile, space: PageSpace::Srgb, profile: Some(icc_path.display().to_string()), printer: None, intent: print::template::Intent::Relative, black_point: true };
        let managed = dir.join("managed.pdf");
        let r = run(Request { template: tc, photos: ph.clone(), unprintable: None, page_info: String::new(), destination: Destination::File(managed.clone()), previews: None, fixed: vec![(3, Some(0)), (0, None)] }, &never, &|_, _| {}).unwrap();
        assert_eq!(r.pages, 1);
        let bytes = sysdirs::vfs::read(&managed).unwrap();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        std::io::Write::write_all(&mut z, &printer_icc).unwrap();
        let packed = z.finish().unwrap();
        assert!(bytes.windows(64).any(|w| w == &packed[..64]), "printer profile embedded");
        assert!(!bytes.windows(64).any(|w| w == &adobe_packed(&adobe)[..64]));

        // cancelled: no file, no side file left behind
        let stop = AtomicBool::new(true);
        let e = run(Request { template: builtin()[0].clone(), photos: ph.clone(), unprintable: None, page_info: String::new(), destination: Destination::File(dir.join("never.pdf")), previews: None, fixed: Vec::new() }, &stop, &|_, _| {}).unwrap_err();
        assert_eq!(e, cancelled());
        assert!(!dir.join("never.pdf").exists() && !dir.join(".never.pdf.part").exists());
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// The photo lands on its exact pixels: a 100 × 100 mm cell at 300 ppi is 1181 pixels wide, and the developed
    /// photo fills it edge to edge (no white seam, no overhang).
    #[test]
    fn cell_is_exact_in_millimetres() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-print-mm-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("square.png");
        image::RgbImage::from_pixel(1000, 1000, image::Rgb([20, 20, 20])).save(&path).unwrap();
        let mut t = builtin()[0].clone();
        t.paper = print::template::Paper { id: "custom".into(), width_mm: 150.0, height_mm: 150.0, orientation: print::template::Orientation::Portrait };
        t.margins_mm = print::template::Margins::all(25.0);
        t.job.output = Output::Tiff;
        t.job.sharpen.amount = print::template::SharpenAmount::Off;
        t.job.color.space = PageSpace::Srgb;
        let p = JobPhoto { path, settings: Settings::default(), image: 0, name: "square".into(), spec: PhotoSpec { width: 1000, height: 1000, caption: String::new(), offset: [0.0; 2], chapter: None }, preview_key: None };
        let out = dir.join("mm.tif");
        run(Request { template: t, photos: vec![p], unprintable: None, page_info: String::new(), destination: Destination::File(out.clone()), previews: None, fixed: Vec::new() }, &AtomicBool::new(false), &|_, _| {}).unwrap();
        let img = image::open(&out).unwrap().to_rgb8();
        let (x0, x1) = (print::layout::px(25.0, 300.0) as u32, print::layout::px(125.0, 300.0) as u32);
        assert_eq!(x1 - x0, 1181);
        let y = img.height() / 2;
        assert_eq!(img.get_pixel(x0 - 1, y).0, [255; 3]);
        assert!(img.get_pixel(x0, y).0[0] < 40);
        assert!(img.get_pixel(x1 - 1, y).0[0] < 40);
        assert_eq!(img.get_pixel(x1, y).0, [255; 3]);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// The soft proof's page is the print's page: rendered by `render_page` (twice, the second time from the kept
    /// developed photos) it equals the TIFF the job writes at the same resolution, pixel for pixel.
    #[test]
    fn proof_page_equals_the_printed_page() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-print-proof-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let ph = photos(&dir);
        let mut t = builtin().into_iter().find(|t| t.name == "4 Fotos, A4").unwrap();
        // at 300 ppi the cells need nearly the whole photo: it is kept unreduced, the page must be the same bits
        t.job.ppi = 300;
        t.job.output = Output::Tiff;
        t.job.bits16 = true;
        t.job.color.space = PageSpace::Srgb;
        let req = |dest: PathBuf| Request { template: t.clone(), photos: ph.clone(), unprintable: None, page_info: "proof".into(), destination: Destination::File(dest), previews: None, fixed: Vec::new() };
        let tif = dir.join("page.tif");
        run(req(tif.clone()), &AtomicBool::new(false), &|_, _| {}).unwrap();
        let printed = image::open(&tif).unwrap().to_rgb16();
        let cache = SourceCache::default();
        for round in 0..2 {
            let page = render_page(&req(PathBuf::new()), 0, 300.0, &AtomicBool::new(false), &cache).unwrap();
            assert_eq!((page.width as u32, page.height as u32), printed.dimensions());
            assert!(page.data == printed.as_raw().as_slice(), "round {round}: proof page differs from the print");
            assert_eq!(cache.lock().unwrap().len(), 3);
        }
        // a smaller zoom from the kept photos: the same page, scaled (Lanczos twice, so only nearly the same colours)
        let small = render_page(&req(PathBuf::new()), 0, 75.0, &AtomicBool::new(false), &cache).unwrap();
        assert_eq!((small.width, small.height), (print::layout::px(210.0, 75.0) as usize, print::layout::px(297.0, 75.0) as usize));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// Measurement (not a test): `GRAINEO_PROOF_MEASURE_DIR` with photos → the soft proof of an A4 page (one photo,
    /// 10 mm margin) at `GRAINEO_PROOF_PPI` (default 110, about a page fitted on a Retina screen): first with developing,
    /// then from the kept photos (another zoom), and the proof through the synthetic printer profile.
    #[test]
    #[ignore]
    fn measure_proof() {
        let Some(dir) = engine::env::var_os("GRAINEO_PROOF_MEASURE_DIR") else { return };
        let ppi: f64 = engine::env::var("GRAINEO_PROOF_PPI").ok().and_then(|v| v.parse().ok()).unwrap_or(110.0);
        let mut files: Vec<PathBuf> = sysdirs::vfs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| engine::image_kind::of(p).editable()).collect();
        files.sort();
        let printer = print::icc::PrinterProfile::load(&sysdirs::temp_dir().join("graineo-proof-measure.icc")).or_else(|_| {
            let p = sysdirs::temp_dir().join("graineo-proof-measure.icc");
            sysdirs::vfs::write(&p, print::icc::synthetic_printer_profile()).unwrap();
            print::icc::PrinterProfile::load(&p)
        }).unwrap();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let p = JobPhoto { path, settings: Settings::default(), image: 0, name: name.clone(), spec: PhotoSpec { width: 3000, height: 2000, caption: String::new(), offset: [0.0; 2], chapter: None }, preview_key: None };
            let t = builtin().into_iter().find(|t| t.name == "1 Foto, A4, 10 mm Rand").unwrap();
            let req = Request { template: t.clone(), photos: vec![p], unprintable: None, page_info: String::new(), destination: Destination::File(PathBuf::new()), previews: None, fixed: Vec::new() };
            let cache = SourceCache::default();
            let t0 = sysdirs::clock::Instant::now();
            let page = render_page(&req, 0, ppi, &AtomicBool::new(false), &cache).unwrap();
            let first = t0.elapsed();
            let space = space(&t);
            let t1 = sysdirs::clock::Instant::now();
            let proof = print::icc::proof_for(&space.profile(), &|x| space.decode(x), &|x| space.encode(x), &printer, t.job.color.intent, true, true).unwrap();
            let _ = proof.apply16_to8(&page.data);
            let conv = t1.elapsed();
            let t2 = sysdirs::clock::Instant::now();
            let _ = render_page(&req, 0, t.job.effective_ppi() as f64, &AtomicBool::new(false), &cache).unwrap();
            let again = t2.elapsed();
            eprintln!("MEASURE {name}: A4 {}×{} px at {ppi} ppi: page {first:.2?} (incl. developing), proof {conv:.2?}; 1:1 at {} ppi from the kept photo {again:.2?}", page.width, page.height, t.job.effective_ppi());
        }
    }

    /// Measurement (not a test): `GRAINEO_PRINT_MEASURE_DIR` with photos → A3+ at 360 ppi, one photo per page, PDF.
    /// `GRAINEO_PRINT_MEASURE_TEMPLATE=<built-in template>` takes that template as it is (its resolution, 8 bit),
    /// `GRAINEO_PRINT_MEASURE_OUT=<file>` names the file (PDF, or TIFF/JPEG pages by its extension),
    /// `GRAINEO_PRINT_MEASURE_SETTINGS=<JSON object>` sets fields of every photo's settings; with
    /// `GRAINEO_PRINT_TIMING=1` the steps are summed on stderr.
    #[test]
    #[ignore]
    fn measure_print() {
        let Some(dir) = engine::env::var_os("GRAINEO_PRINT_MEASURE_DIR") else { return };
        let dir = PathBuf::from(dir);
        // the settings of every photo: the defaults with the fields of a JSON object
        let mut settings = serde_json::to_value(Settings::default()).unwrap();
        if let Ok(patch) = engine::env::var("GRAINEO_PRINT_MEASURE_SETTINGS") {
            let patch: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&patch).expect("a JSON object");
            settings.as_object_mut().unwrap().extend(patch);
        }
        let settings: Settings = serde_json::from_value(settings).expect("settings");
        let mut photos = Vec::new();
        for e in sysdirs::vfs::read_dir(&dir).unwrap().flatten() {
            let path = e.path();
            if !engine::image_kind::of(&path).editable() {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            photos.push(JobPhoto { path, settings: settings.clone(), image: 0, name: name.clone(), spec: PhotoSpec { width: 3000, height: 2000, caption: name, offset: [0.0; 2], chapter: None }, preview_key: None });
        }
        photos.sort_by(|a, b| a.name.cmp(&b.name));
        let mut t = match engine::env::var("GRAINEO_PRINT_MEASURE_TEMPLATE") {
            Ok(name) => builtin().into_iter().find(|t| t.name == name).expect("built-in template"),
            Err(_) => {
                let mut t = builtin().into_iter().find(|t| t.name == "1 Foto, A3+, 15 mm Rand").unwrap();
                t.job.ppi = 360;
                t.page.photo_info.mode = print::template::InfoMode::Filename;
                t
            }
        };
        let out = engine::env::var_os("GRAINEO_PRINT_MEASURE_OUT").map(PathBuf::from).unwrap_or_else(|| sysdirs::temp_dir().join("graineo-print-measure.pdf"));
        t.job.output = match out.extension().and_then(|e| e.to_str()) {
            Some("tif") => Output::Tiff,
            Some("jpg") => Output::Jpeg,
            _ => Output::Pdf,
        };
        if let Ok(space) = engine::env::var("GRAINEO_PRINT_MEASURE_SPACE") {
            t.job.color.space = if space == "srgb" { PageSpace::Srgb } else { PageSpace::AdobeRgb };
        }
        let t0 = sysdirs::clock::Instant::now();
        let r = run(Request { template: t, photos, unprintable: None, page_info: String::new(), destination: Destination::File(out.clone()), previews: None, fixed: Vec::new() }, &AtomicBool::new(false), &|p, n| eprintln!("MEASURE page {p}/{n} after {:.1?}", t0.elapsed())).unwrap();
        eprintln!("MEASURE {} pages in {:.1} s → {}", r.pages, r.seconds, r.files[0].display());
    }

    /// Evidence (not a test): `GRAINEO_PRINT_EXACT_DIR` with photos, `GRAINEO_PRINT_EXACT_OUT` → per photo the printed
    /// page (sRGB TIFF, no sharpening) and the export rendering of both engines as 16-bit PNG, for comparison.
    #[test]
    #[ignore]
    fn print_matches_exact_export() {
        let (Some(dir), Some(out)) = (engine::env::var_os("GRAINEO_PRINT_EXACT_DIR"), engine::env::var_os("GRAINEO_PRINT_EXACT_OUT")) else { return };
        let (dir, out) = (PathBuf::from(dir), PathBuf::from(out));
        sysdirs::vfs::create_dir_all(&out).unwrap();
        for e in sysdirs::vfs::read_dir(&dir).unwrap().flatten() {
            let path = e.path();
            if engine::image_kind::of(&path) != engine::image_kind::ImageKind::Foveon {
                continue;
            }
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let src = engine::jobs::output_source(&path, Settings::default(), 0, false, false).unwrap();
            for (tag, quality) in [("export-exact", engine::picture::Quality::Exact), ("export-fast", engine::picture::Quality::Draft)] {
                let img = engine::picture::render_output(&src, engine::picture::Size::Full, quality, engine::picture::Output::Srgb16, &|| true).unwrap().into_rgb16().unwrap();
                let buf: image::ImageBuffer<image::Rgb<u16>, _> = image::ImageBuffer::from_raw(img.width as u32, img.height as u32, img.data).unwrap();
                buf.save(out.join(format!("{name}-{tag}.png"))).unwrap();
            }
            let p = JobPhoto { path: path.clone(), settings: Settings::default(), image: 0, name: name.clone(), spec: PhotoSpec { width: 3000, height: 2000, caption: String::new(), offset: [0.0; 2], chapter: None }, preview_key: None };
            let mut t = builtin().into_iter().find(|t| t.name == "1 Foto, A3+, 15 mm Rand").unwrap();
            t.job.ppi = 150;
            t.job.output = Output::Tiff;
            t.job.sharpen.amount = print::template::SharpenAmount::Off;
            t.job.color.space = PageSpace::Srgb;
            let t0 = sysdirs::clock::Instant::now();
            run(Request { template: t, photos: vec![p], unprintable: None, page_info: String::new(), destination: Destination::File(out.join(format!("{name}-print.tif"))), previews: None, fixed: Vec::new() }, &AtomicBool::new(false), &|_, _| {}).unwrap();
            eprintln!("EXACT {name}: print {:.1?}", t0.elapsed());
        }
    }
}
