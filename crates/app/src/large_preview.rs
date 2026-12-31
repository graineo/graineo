//! Large preview level with the development: after an edit, the photo is developed once more in the
//! background at full resolution and stored as a developed preview of the large level
//! ([`library::preview::large`], e.g. 2560 px). The interactive render is smaller than that (≈ 2.8 MP),
//! so it cannot serve as the large level itself.
//!
//! - Latest wins: a new edit of the same photo (image: a virtual copy is a photo of its own, with its own offline copy)
//!   replaces the waiting job; a render that has been overtaken in the meantime is discarded.
//! - Debounced ([`DELAY`]): while sliders are still being moved, nothing is computed.
//! - One photo at a time, on a low-priority thread; the UI never waits for it.
//! - Finished photos are collected for the library ([`take_finished`]), which then replaces the
//!   textures and removes outdated entries of the preview store.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

use develop::{Settings, View};
use engine::live::Cancel;

/// Wait this long after the last change before developing.
const DELAY: Duration = Duration::from_millis(1500);

struct Pending {
    /// image ID of the photo (original or virtual copy): the offline copy is kept in the store by image ID
    image: i64,
    /// the file ID the photo belongs to (reported when finished)
    file: i64,
    /// a virtual copy: not the original's fingerprint record by path ([`crate::browse::set_large`])
    copy: bool,
    path: PathBuf,
    settings: Settings,
    fingerprint: u64,
    due: Instant,
    generation: u64,
}

#[derive(Default)]
struct Queue {
    pending: HashMap<i64, Pending>,
    /// put off until the neural denoising of the photo is there ([`denoised`])
    put_off: HashMap<i64, Pending>,
    /// newest generation per image (a finished render with an older one is discarded)
    newest: HashMap<i64, u64>,
    counter: u64,
    finished: Vec<i64>,
    started: bool,
}

fn queue() -> &'static (Mutex<Queue>, Condvar) {
    static Q: OnceLock<(Mutex<Queue>, Condvar)> = OnceLock::new();
    Q.get_or_init(|| (Mutex::new(Queue::default()), Condvar::new()))
}

/// Develop the offline copy (large preview) of the photo `image` – only for photos on other drives – with these settings, once the photo has been left alone for a moment.
/// `fingerprint`: of the settings ([`crate::browse::expected`]); if the stored offline copy already shows them, nothing is done.
/// `offline_developed`: does the offline copy in the preview store (made in the background) show the development? It
/// counts like a developed large preview (asked only when the fingerprint matches).
/// `image`: the image ID of the photo (the original's or a virtual copy's), under which the result is stored; `file`:
/// the library file it belongs to; `copy`: it is a virtual copy.
pub fn schedule(image: i64, file: i64, copy: bool, path: &Path, settings: &Settings, fingerprint: u64, offline_developed: impl FnOnce() -> bool) {
    // only photos on other drives have an offline copy (large level); on this Mac the original is loaded
    if !library::preview::offline_enabled() || file <= 0 || image <= 0 || library::platform::on_cache_volume(path) {
        return;
    }
    // already developed with exactly these settings: no second development at full resolution (each visit of a photo
    // otherwise cost a full render in the background while paging on)
    let level = library::preview::large();
    // (the fingerprint the offline copy of the store says; for an original also the record by path of the older stores)
    let (developed, stored_fp) = ((!copy && library::preview::has_developed(file, level)) || stored_developed(image), stored_fingerprint(image).or_else(|| if copy { None } else { crate::browse::large(path, level) }));
    // the offline copy made in the background has the same development (its fingerprint says so): developing it again
    // at full resolution cost 3–10 s of processor at every first look at a photo
    if stored_fp == Some(fingerprint) && (developed || offline_developed()) {
        return;
    }
    // why it is developed again (measurements: the same photo should not be developed twice with the same settings)
    if engine::env::var_os("GRAINEO_LOG").is_some() {
        engine::log(&format!("large preview scheduled {}: developed {developed}, fingerprint {} → {fingerprint:016x}", path.display(), stored_fp.map_or("none".into(), |v| format!("{v:016x}"))));
    }
    let (m, cv) = queue();
    let mut q = m.lock().unwrap();
    q.counter += 1;
    let generation = q.counter;
    q.newest.insert(image, generation);
    q.put_off.remove(&image);
    q.pending.insert(image, Pending { image, file, copy, path: path.to_path_buf(), settings: settings.clone(), fingerprint, due: Instant::now() + DELAY, generation });
    if !q.started {
        q.started = true;
        sysdirs::thread::Builder::new().name("large-preview".into()).spawn(worker).ok();
    }
    cv.notify_all();
}

/// The neural denoising of the photo at `path` is there: the offline copies put off for it are made now.
pub fn denoised(path: &Path) {
    let (m, cv) = queue();
    let mut q = m.lock().unwrap();
    let images: Vec<i64> = q.put_off.iter().filter(|(_, p)| p.path == path).map(|(i, _)| *i).collect();
    for i in images {
        if let Some(p) = q.put_off.remove(&i) {
            q.newest.insert(i, p.generation);
            q.pending.insert(i, Pending { due: Instant::now() + DELAY, ..p });
        }
    }
    cv.notify_all();
}

/// Files whose large preview was just written (for the library: refresh textures).
pub fn take_finished() -> Vec<i64> {
    std::mem::take(&mut queue().0.lock().unwrap().finished)
}


fn worker() {
    lower_priority();
    let (m, cv) = queue();
    loop {
        let job = {
            let mut q = m.lock().unwrap();
            loop {
                let now = Instant::now();
                let next = q.pending.iter().min_by_key(|(_, p)| p.due).map(|(i, p)| (*i, p.due));
                match next {
                    Some((image, due)) if due <= now => {
                        let p = q.pending.remove(&image).unwrap();
                        break (image, p);
                    }
                    Some((_, due)) => {
                        q = cv.wait_timeout(q, due - now).unwrap().0;
                    }
                    None => {
                        q = cv.wait(q).unwrap();
                    }
                }
            }
        };
        let (image, p) = job;
        if !library::preview::offline_enabled() {
            let mut q = m.lock().unwrap();
            if q.newest.get(&image) == Some(&p.generation) { q.newest.remove(&image); }
            continue;
        }
        // while the user is paging through images, opening them has priority (processor and NAS)
        pools::foreground::wait(Duration::from_secs(10));
        let level = library::preview::large();
        let t = Instant::now();
        // on the background threads (their priority follows the user's activity, see `offline_priority`)
        offline_priority();
        let denoised_before = rawdev::ai_denoise::arrivals();
        let result = pools::platform::background_run(|| render(&p.path, &p.settings, level));
        let mut q = m.lock().unwrap();
        // overtaken by a newer edit: discard (the newer job is already waiting)
        if q.newest.get(&image) != Some(&p.generation) {
            continue;
        }
        q.newest.remove(&image);
        match result {
            Ok(img) => {
                drop(q);
                if !library::preview::offline_enabled() { continue; }
                // the level may have changed during the render
                let level_now = library::preview::large();
                let img = library::preview::downscale(img, level_now);
                if write_pair(p.image, &img, p.fingerprint) {
                    if !p.copy {
                        crate::browse::set_large(&p.path, level_now, p.fingerprint);
                    }
                    engine::log(&format!("large preview {}: {}×{} in {:.1} s", p.path.display(), img.width(), img.height(), t.elapsed().as_secs_f32()));
                    m.lock().unwrap().finished.push(p.file);
                }
            }
            Err(e) => {
                engine::log(&format!("large preview {}: {e}", p.path.display()));
                if e == DENOISE_NOT_READY {
                    if rawdev::ai_denoise::arrivals() == denoised_before {
                        q.put_off.insert(image, p);
                    } else {
                        // (an image arrived meanwhile, perhaps this one: `denoised` did not find the photo here)
                        q.newest.insert(image, p.generation);
                        q.pending.insert(image, Pending { due: Instant::now() + DELAY, ..p });
                    }
                }
                drop(q);
            }
        }
    }
}

/// The fingerprint of the settings the offline copy in the store shows (`None`: none, or not a development of known
/// settings).
fn stored_fingerprint(image: i64) -> Option<u64> {
    use library::preview::store::{Kind, Look};
    library::preview::standard_store().mark(image, Kind::Offline).filter(|m| m.look == Look::Developed).and_then(|m| m.fp)
}

/// Does the offline copy in the store by image ID show a development?
fn stored_developed(image: i64) -> bool {
    use library::preview::store::{Kind, Look};
    library::preview::standard_store().mark(image, Kind::Offline).is_some_and(|m| m.look == Look::Developed)
}

/// Writes the offline copy (the development at full resolution, reduced to the large level) and, from the same
/// rendering, the small preview, which is sharper than the interactive one – unless a newer edit has stored its own
/// small preview meanwhile (another fingerprint). Returns: the offline copy was written.
fn write_pair(image: i64, large: &image::RgbImage, fingerprint: u64) -> bool {
    use library::preview::store::{Kind, Look, Mark, Space, Written};
    let store = library::preview::standard_store();
    let mark = Mark { look: Look::Developed, fp: Some(fingerprint), src: None, rev: 0 };
    if store.write(image, Kind::Offline, large, &mark, Space::Keep) != Written::Yes {
        return false;
    }
    let small_current = store.mark(image, Kind::Small).is_none_or(|m| m.look == Look::Developed && m.fp == Some(fingerprint));
    if small_current {
        let small = library::preview::downscale(large.clone(), library::preview::small());
        store.write(image, Kind::Small, &small, &mark, Space::Keep);
    }
    true
}

/// The file to develop for a photo in the background: of a photo from Apple Photos the version graineo shows
/// ([`library::apple_versions`]), only when it is on this Mac in full size (nothing is fetched for a preview, and none
/// is made from Photos' small one).
pub(crate) fn local_file(path: &Path) -> Result<std::path::PathBuf, String> {
    if !library::apple_photos::in_photos_library(path) {
        return Ok(path.to_path_buf());
    }
    library::apple_versions::local(path).ok_or_else(|| crate::tr("Original nur in iCloud").into())
}

/// Why a picture for the store cannot be made yet: the settings ask for the neural denoising, whose image is not there.
/// A stored preview never computes it (it comes when the photo is opened or exported); the existing picture stays, and
/// the photo's turn comes back with [`denoised`].
pub const DENOISE_NOT_READY: &str = "neural denoising not computed yet";

/// Develop at full resolution (with crop and rotation, without darkroom border) and reduce to `level`, for a picture
/// that is stored ([`DENOISE_NOT_READY`]).
pub fn render(path: &Path, settings: &Settings, level: u32) -> Result<image::RgbImage, String> {
    render_with(path, settings, level, None, &Cancel::new())
}

/// [`render`] for an output (copy, the browser's view): computes the neural denoising if it is missing; `keep_going`
/// ends the wait.
pub fn render_output(path: &Path, settings: &Settings, level: u32, keep_going: Going) -> Result<image::RgbImage, String> {
    render_with(path, settings, level, Some(keep_going), &Cancel::new())
}

/// Asked again and again during a long wait: go on?
pub type Going<'a> = &'a (dyn Fn() -> bool + Sync);

/// The way of both: `wait` as in [`render_output`] (`None`: never computes the neural denoising); stops at its next step
/// once `cancel` asks for it (then an error).
pub(crate) fn render_with(path: &Path, settings: &Settings, level: u32, wait: Option<Going>, cancel: &Cancel) -> Result<image::RgbImage, String> {
    use engine::image_kind::ImageKind;
    let path = &local_file(path)?;
    match engine::image_kind::of(path) {
        ImageKind::Other => Err(crate::tr("lässt sich nicht entwickeln").into()),
        ImageKind::Foveon => render_foveon(path, settings, level, wait, cancel),
        ImageKind::Raw | ImageKind::Done => {
            let mut doc = rawdev::RawDoc::open_for(path, settings, &|| !cancel.is_cancelled())?.ok_or("abgebrochen")?;
            go_on(cancel)?;
            // oriented as on opening (also rotated by hand in Lightroom): the settings (crop, rotation) refer to it;
            // without it a photo rotated in Lightroom got a large preview lying on its side
            rawdev::lightroom::apply_orientation(&mut doc);
            render_doc_with(&doc, settings, level, wait)
        }
    }
}

/// Develop at full resolution in the mask space (sensor orientation, after lens correction, before crop, rotation and
/// perspective; for bitmap masks), with the photo's camera orientation in quarter turns.
pub fn render_mask_space(path: &Path, settings: &Settings) -> Result<(develop::Rgb16, u8), String> {
    use engine::image_kind::ImageKind;
    let path = &local_file(path)?;
    let s = for_render(settings)?;
    match engine::image_kind::of(path) {
        ImageKind::Other => Err(crate::tr("lässt sich nicht entwickeln").into()),
        ImageKind::Foveon => {
            // (a mask needs no neural denoising: never computed for it)
            let s = if rawdev::ai_denoise::sigma_pending(path, &s) { engine::jobs::without_denoising(&s) } else { s };
            let mut session = develop::Session::open_for(path, settings).map_err(|e| e.to_string())?;
            let img = session.render_full(&s)?;
            Ok((img, session.cal.orientation))
        }
        ImageKind::Raw | ImageKind::Done => {
            let mut doc = rawdev::RawDoc::open_for(path, &s, &|| true)?.ok_or("abgebrochen")?;
            rawdev::lightroom::apply_orientation(&mut doc);
            Ok((doc.render_full(&s)?, doc.orientation))
        }
    }
}

fn for_render(settings: &Settings) -> Result<Settings, String> {
    let s = engine::output::without_border(Settings { view: View::Developed, ..settings.clone() });
    rawdev::film_profiles::for_export(&s, true)
}

fn to_rgb(img: develop::Rgb16, level: u32) -> Result<image::RgbImage, String> {
    let rgb = image::RgbImage::from_raw(img.width as u32, img.height as u32, img.to_rgb8()).ok_or("Bildgröße passt nicht")?;
    Ok(library::preview::downscale(rgb, level))
}

/// An error once `cancel` asks to stop.
pub(crate) fn go_on(cancel: &Cancel) -> Result<(), String> {
    if cancel.is_cancelled() { Err("abgebrochen".into()) } else { Ok(()) }
}

fn render_foveon(path: &Path, settings: &Settings, level: u32, wait: Option<Going>, cancel: &Cancel) -> Result<image::RgbImage, String> {
    let s = for_render(settings)?;
    if wait.is_none() && rawdev::ai_denoise::sigma_pending(path, &s) {
        return Err(DENOISE_NOT_READY.into());
    }
    let mut session = develop::Session::open_for(path, settings).map_err(|e| e.to_string())?;
    go_on(cancel)?;
    if let Some(keep_going) = wait {
        rawdev::ai_denoise::ensure_sigma(&session, &s, keep_going)?;
    }
    // Sigma's base takes most of the time: computed here, where it can stop, and used by the rendering below (which
    // tries once more if this fails and then ends with its error: nothing else is stored as the photo)
    let effective = s.effective();
    if develop::Session::uses_spp(&effective) {
        let key = effective.spp_key(path);
        if let Ok(counts) = develop::diskcache::working_key(path, &key, cancel.flag()) {
            session.install_spp(key, counts);
        }
        go_on(cancel)?;
    }
    to_rgb(session.render_full_cropped(&s)?, level)
}

/// Develop `doc` at full resolution and reduce to `level` – for previews that are stored ([`DENOISE_NOT_READY`]).
/// Never from the reference frame standing in for a merged photo that is not computed yet
/// ([`rawdev::RawDoc::stands_in`]): that is an error (the picture is made when the merge is there).
pub fn render_doc(doc: &rawdev::RawDoc, settings: &Settings, level: u32) -> Result<image::RgbImage, String> {
    render_doc_with(doc, settings, level, None)
}

/// [`render_doc`] for an output, see [`render_output`].
pub fn render_doc_output(doc: &rawdev::RawDoc, settings: &Settings, level: u32, keep_going: Going) -> Result<image::RgbImage, String> {
    render_doc_with(doc, settings, level, Some(keep_going))
}

pub(crate) fn render_doc_with(doc: &rawdev::RawDoc, settings: &Settings, level: u32, wait: Option<Going>) -> Result<image::RgbImage, String> {
    if doc.stands_in() {
        return Err(rawdev::doc::MERGE_NOT_READY.into());
    }
    let s = for_render(settings)?;
    match wait {
        Some(keep_going) => rawdev::ai_denoise::ensure(doc, &s, keep_going)?,
        None if !rawdev::ai_denoise::recall(doc, &s) => return Err(DENOISE_NOT_READY.into()),
        None => {}
    }
    to_rgb(doc.render_full_cropped(&s)?, level)
}

/// Offline copy of a RAW or X3F in `level` ([`library::preview::set_developer`]): the development with the photo's own
/// settings; an unedited photo gets the standard development as on opening (Lightroom initial values, otherwise the
/// defaults), not the camera JPEG. Runs in a pool of low-priority threads, so the UI and the visible tiles stay fast.
pub fn render_offline(path: &Path, level: u32) -> Result<image::RgbImage, String> {
    render_offline_timed(path, level).0
}

/// Where the time of an offline copy went (s): waiting for the foreground (paging, opening), reading and
/// decoding the RAW, developing.
#[derive(Clone, Copy, Debug, Default)]
pub struct OfflineTimes {
    pub waited: f32,
    pub open: f32,
    pub develop: f32,
}

/// [`render_offline`] with the times of its steps. Waits before it starts and between the steps while the user is
/// paging or an image is being opened (an offline copy otherwise ran on during paging and took processor and NAS).
pub fn render_offline_timed(path: &Path, level: u32) -> (Result<image::RgbImage, String>, OfflineTimes) {
    use engine::image_kind::ImageKind;
    let times = Mutex::new(OfflineTimes::default());
    let wait = || {
        let w = pools::foreground::wait(Duration::from_secs(10)).as_secs_f32();
        times.lock().unwrap().waited += w;
        // the user may have started or stopped working meanwhile
        offline_priority();
    };
    if !path.is_file() {
        return (Err("Original nicht erreichbar".into()), OfflineTimes::default());
    }
    // opening images in the Develop module has priority (processor and NAS); at the gates of the development an
    // offline copy is background work (idle)
    pools::set_intent(pools::Intent::Idle);
    wait();
    offline_priority();
    let result = match engine::image_kind::of(path) {
        ImageKind::Foveon => pools::platform::background_run(|| {
            let own = crate::sidecar::own_settings(path);
            render_foveon(path, &own.unwrap_or_default(), level, None, &Cancel::new())
        }),
        ImageKind::Raw => (|| {
            let t = Instant::now();
            // pauses between reading and decoding while the user pages (the time waited is counted separately)
            let keep_going = || {
                wait();
                true
            };
            // own settings first: they name the engine of the raw stage (graineo, Apple)
            let (own, _, stored) = crate::raw_app::load_settings(path, None);
            let doc = pools::platform::background_run(|| rawdev::RawDoc::open_for(path, &own, &keep_going));
            let mut doc = doc?.ok_or("abgebrochen")?;
            // orientation as on opening (also rotated by hand in Lightroom), before initial values and crop
            rawdev::lightroom::apply_orientation(&mut doc);
            let s = if stored { own } else { rawdev::lightroom::initial_settings(&doc).unwrap_or_default() };
            {
                let mut tm = times.lock().unwrap();
                tm.open = t.elapsed().as_secs_f32() - tm.waited;
            }
            wait();
            let t = Instant::now();
            let img = pools::platform::background_run(|| render_doc(&doc, &s, level))?;
            times.lock().unwrap().develop = t.elapsed().as_secs_f32();
            // fingerprint of what it shows; not with Upright from Lightroom (the app straightens with its own
            // detection on opening, the copy here does not – they would differ)
            if stored || s.raw.upright_from_lr.is_none() {
                crate::browse::set_large(path, level, if stored { engine::fingerprint::settings_fp(&s) } else { crate::browse::standard() });
            }
            Ok(img)
        })(),
        ImageKind::Done | ImageKind::Other => Err(crate::tr("kein RAW").into()),
    };
    let t = *times.lock().unwrap();
    (result, t)
}

/// Priority of the calling thread (reading and decoding before the parallel part, one thread): while the user works
/// the lowest one; when nothing happens ([`pools::foreground::idle`]) "utility" – macOS throttles the disk and network
/// access of background threads so much that reading one RAW took minutes. That is at most one core outside the
/// efficiency cores; the parallel development stays in the background pool.
fn offline_priority() {
    use pools::platform::{set_priority, Priority};
    set_priority(if pools::foreground::idle() { Priority::Utility } else { Priority::Background });
}

fn lower_priority() {
    pools::platform::background_priority();
    pools::set_intent(pools::Intent::Idle);
}

#[cfg(test)]
mod tests {
    /// Develops a free test RAW at full resolution and reduces it to the large level (skipped without the file).
    #[test]
    fn renders_the_large_level_from_the_raw() {
        // GRAINEO_TEST_RAW points to a RAW elsewhere (the test pictures are not part of the repository)
        let p = engine::env::var_os("GRAINEO_TEST_RAW").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testbilder/signature-edits/01-P1060804.dng"));
        if !p.exists() {
            eprintln!("skipped: {} missing", p.display());
            return;
        }
        let t = sysdirs::clock::Instant::now();
        let img = super::render(&p, &develop::Settings::default(), 2560).expect("render");
        eprintln!("large preview {}×{} in {:.2} s", img.width(), img.height(), t.elapsed().as_secs_f32());
        assert_eq!(img.width().max(img.height()), 2560);
        // the image is not black
        let mean = img.pixels().map(|p| p.0[1] as u64).sum::<u64>() / img.pixels().len() as u64;
        assert!(mean > 10, "{mean}");
    }

    /// Time per offline copy (2560 px, or `GRAINEO_TEST_OFFLINE_LEVEL`) for a Bayer RAW, an X3F and a JPEG; paths from
    /// `GRAINEO_TEST_OFFLINE` (separated by `;`, only read). Skipped without it. Prints the size of the camera JPEG.
    #[test]
    fn offline_copy_times() {
        let Ok(list) = engine::env::var("GRAINEO_TEST_OFFLINE") else {
            eprintln!("skipped: GRAINEO_TEST_OFFLINE not set");
            return;
        };
        let level: u32 = engine::env::var("GRAINEO_TEST_OFFLINE_LEVEL").ok().and_then(|v| v.parse().ok()).unwrap_or(2560);
        for p in list.split(';').map(std::path::PathBuf::from) {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let format = library::format_from_extension(&name).unwrap_or("").to_string();
            let camera = library::preview::load(&p, &format, level).map(|(i, _)| i.width().max(i.height())).unwrap_or(0);
            for round in 0..2 {
                let t = sysdirs::clock::Instant::now();
                let img = if library::preview::develops(&format) || library::is_raw(&format) {
                    super::render_offline(&p, level).expect("render")
                } else {
                    library::preview::load(&p, &format, level).expect("load").0
                };
                eprintln!("offline copy {name} (round {round}): {}×{} in {:.2} s (embedded/original at {level}: {camera} px)", img.width(), img.height(), t.elapsed().as_secs_f32());
                assert!(img.width().max(img.height()) <= level);
            }
        }
    }
}
