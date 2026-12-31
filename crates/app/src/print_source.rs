//! The developed photo a print job makes its cells from, at the size the cells need.
//!
//! A photo whose cells are small on paper (a contact sheet: 35 × 43 mm at 300 ppi are about 420 × 500 pixels) is
//! developed from its preview stage ([`engine::picture::Size::Fitted`]: the stages of the full development at
//! the size of the fitted view, a large JPEG decoded at a reduced size) – when that image is at least
//! [`OVERSAMPLING`] times as large as its largest cell needs. Every other photo (one or a few photos per page, Sigma
//! photos, heavy crops) is developed in full resolution, with the values of its exported file ([`Output::for_print`]). Small developments
//! take little memory and run several at a time ([`in_parallel`]); full developments one at a time ([`FullTurn`]).
//!
//! `GRAINEO_PRINT_FULL=1` (own data folder): every photo in full resolution, one at a time, as up to 1.12.0
//! (comparisons and measurements).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use print::layout::Layout;
use print::raster::targets;
use print::template::Template;
use print::Image16;

use engine::picture::{Output, Quality, Refused, Size};

use crate::print_job::{JobPhoto, Request};

/// A small development must be at least this many times as large as its largest cell needs (the cell is then scaled
/// down by Lanczos from more than twice its pixels, like from the full photo; closer to 1:1 a second resampling would
/// cost sharpness).
pub(crate) const OVERSAMPLING: f64 = 2.0;

/// Most small developments at a time (each holds a photo at the preview's size and what its file needs while opening).
const MOST_WORKERS: usize = 4;
/// Memory one more small development at a time may need (a 50 MP RAW while it is opened).
const WORKER_BYTES: u64 = 1_000_000_000;

/// One full development at a time (memory: a photo in full resolution several times over).
pub(crate) type FullTurn = Mutex<()>;

/// Longest edge in pixels the whole photo `photo` must have so that each of its cells on `page` gets its pixels at
/// `ppi` (the photo as developed: cropped and rotated by its settings; a cell that shows a part of it needs more).
/// 0 when the photo is not on the page.
pub(crate) fn needed_edge(l: &Layout, page: usize, photo: usize, ppi: f64) -> f64 {
    let mut need = 0f64;
    for (k, rect) in targets(l, page, ppi) {
        let placed = &l.pages[page].photos[k];
        if placed.photo != photo {
            continue;
        }
        let across = (rect[2] - rect[0]) as f64 / (placed.crop[2] - placed.crop[0]).max(1e-3);
        let down = (rect[3] - rect[1]) as f64 / (placed.crop[3] - placed.crop[1]).max(1e-3);
        need = need.max(across).max(down);
    }
    need
}

fn full_forced() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_PRINT_FULL").is_some()
}

/// Can a photo that needs `need` pixels along its longest edge come from a small development at all?
fn small_possible(need: f64) -> bool {
    need > 0.0 && need * OVERSAMPLING <= engine::jobs::OUTPUT_SMALL_EDGE as f64 && !full_forced()
}

/// Is the developed `img` large enough for a photo that needs `need` pixels along its longest edge?
fn large_enough(img: &Image16, need: f64) -> bool {
    img.width.max(img.height) as f64 >= need * OVERSAMPLING
}

/// The developed photo `p` for a job with the template `t`, encoded in `space`: small when that is enough for its
/// cells, otherwise in full resolution. `need`: the longest edge its cells need ([`needed_edge`] at the print's
/// resolution), for the shape the layout assumed (`None`) or for the shape of a developed image (width, height).
/// `keep_going` ends the wait for the neural denoising of its settings.
pub(crate) fn developed(p: &JobPhoto, t: &Template, space: graineo_color::Space, need: &dyn Fn(Option<(usize, usize)>) -> f64, full: &FullTurn, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Image16, String> {
    if small_possible(need(None)) {
        // its true shape decides (a crop of the settings leaves fewer pixels than the layout's estimate tells)
        if let Some(img) = small(p, t, space, keep_going)?.filter(|img| large_enough(img, need(Some((img.width, img.height))))) {
            return Ok(img);
        }
    }
    let _turn = full.lock().unwrap_or_else(|e| e.into_inner());
    full_size(p, t, space, keep_going)
}

fn output_source(p: &JobPhoto, t: &Template) -> Result<engine::jobs::OutputSource, String> {
    let mut s = p.settings.clone();
    s.output_size = None;
    engine::output::without_views(&mut s);
    engine::jobs::output_source(&p.path, s, p.image, t.page.darkroom_border, false).map_err(|e| named(p, crate::show_text(&e)))
}

fn named(p: &JobPhoto, e: String) -> String {
    crate::trf!("{name}: {e}", name = p.name, e = e)
}

fn checked(p: &JobPhoto, img: develop::Rgb16) -> Result<Image16, String> {
    if img.width == 0 || img.height == 0 || img.data.len() != img.width * img.height * 3 {
        return Err(named(p, crate::tr("leeres Bild").into()));
    }
    Ok(Image16 { width: img.width, height: img.height, data: img.data })
}

/// The picture of the photo for its cells: exact, in the page's colour space, through the acceptance point of the files.
/// On an sRGB page it is the picture of the 16-bit sRGB file; on others the one of the file in that space.
/// Sigma photos take the exact base (from the disk cache, computed if missing).
fn picture(p: &JobPhoto, t: &Template, size: Size, space: graineo_color::Space, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Result<Image16, String>, Refused> {
    let src = match output_source(p, t) {
        Ok(src) => src,
        Err(e) => return Ok(Err(e)),
    };
    let img = engine::picture::render_output(&src, size, Quality::Exact, Output::for_print(space), keep_going)?.into_rgb16()?;
    Ok(checked(p, img))
}

fn refused(p: &JobPhoto, e: Refused) -> String {
    named(p, crate::show_text(&e.message()))
}

fn full_size(p: &JobPhoto, t: &Template, space: graineo_color::Space, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Image16, String> {
    picture(p, t, Size::Full, space, keep_going).map_err(|e| refused(p, e))?
}

/// The photo developed from its preview stage. `None`: no such way for this photo.
fn small(p: &JobPhoto, t: &Template, space: graineo_color::Space, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Option<Image16>, String> {
    match picture(p, t, Size::Fitted, space, keep_going) {
        Err(Refused::NoWay(_)) => Ok(None),
        r => r.map_err(|e| refused(p, e))?.map(Some),
    }
}

/// Draft: the library preview (developed look, sRGB) instead of a development.
pub(crate) fn draft(req: &Request, p: &JobPhoto, space: graineo_color::Space) -> Result<Image16, String> {
    let cache = req.previews.as_ref();
    let img = p.preview_key.and_then(|k| cache.and_then(|c| [library::preview::large(), library::preview::small()].into_iter().find_map(|lv| c.read(k, lv))));
    let Some(img) = img else {
        return Err(crate::trf!("{name}: keine Vorschau für den Entwurf", name = p.name));
    };
    let (w, h) = (img.width() as usize, img.height() as usize);
    let data: Vec<u16> = img.into_raw().into_iter().map(|v| v as u16 * 257).collect();
    let data = graineo_color::transcode_srgb16(&data, space)?;
    Ok(Image16 { width: w, height: h, data })
}

/// Photos developed at a time: half the cores the work in front uses, at most [`MOST_WORKERS`] and what the free
/// memory holds; one while the system reports memory pressure, without threads or in a fixed address space (the
/// browser) and with `GRAINEO_PRINT_FULL`.
pub(crate) fn workers() -> usize {
    use pools::platform as pf;
    if !sysdirs::thread::AVAILABLE || full_forced() || pf::memory_is_address_space() || pf::memory_pressure() != pf::Pressure::Normal {
        return 1;
    }
    let by_memory = pf::memory_available_now().map_or(MOST_WORKERS, |free| (free / WORKER_BYTES) as usize);
    workers_for(pf::foreground_threads(), by_memory)
}

fn workers_for(cores: usize, by_memory: usize) -> usize {
    (cores / 2).min(by_memory).clamp(1, MOST_WORKERS)
}

/// `job(0)` … `job(n − 1)`, up to `n` at a time: the calling thread and `n − 1` threads of the job's priority. The
/// results in order. Where no thread can be started the calling thread does all of it.
pub(crate) fn in_parallel<T: Send>(n: usize, job: &(dyn Fn(usize) -> T + Sync)) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<T>>> = Mutex::new((0..n).map(|_| None).collect());
    let work = || loop {
        let i = next.fetch_add(1, Ordering::SeqCst);
        if i >= n {
            break;
        }
        let r = job(i);
        done.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
    };
    sysdirs::thread::scope(|scope| {
        for k in 1..n {
            let started = sysdirs::thread::Builder::new().name(format!("print-{k}")).spawn_scoped(scope, || {
                pools::platform::set_priority(pools::platform::Priority::UserInitiated);
                work()
            });
            if started.is_err() {
                break;
            }
        }
        work();
    });
    done.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().map(|r| r.expect("every job ran")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_by_cores_and_memory() {
        assert_eq!(workers_for(10, 8), 4);
        assert_eq!(workers_for(4, 8), 2);
        assert_eq!(workers_for(2, 8), 1);
        assert_eq!(workers_for(8, 2), 2);
        assert_eq!(workers_for(8, 0), 1);
    }

    #[test]
    fn parallel_results_keep_their_order() {
        assert_eq!(in_parallel(5, &|i| i * i), vec![0, 1, 4, 9, 16]);
        assert!(in_parallel(0, &|i| i).is_empty());
    }

    /// A contact sheet's cells come from a small development, a photo that fills a page does not.
    #[test]
    fn small_only_for_small_cells() {
        // 35 × 43 mm at 300 ppi
        assert!(small_possible(505.0));
        // 87 mm at 300 ppi is the largest, 600 ppi halves it
        assert!(small_possible(1024.0));
        assert!(!small_possible(1025.0));
        // A4 with 10 mm margin at 300 ppi
        assert!(!small_possible(3272.0));
        assert!(!small_possible(0.0));
        let img = Image16::new(1024, 600);
        assert!(large_enough(&img, 512.0));
        assert!(!large_enough(&img, 513.0));
    }
}
