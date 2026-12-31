//! The batch export (`Job::Export`) as a pipeline of three stages, so that the slow parts of one photo no longer wait
//! for each other (Issue #20: 50 and 200 MP JPEGs on a four-core notebook):
//!
//! 1. **Open ahead** ([`Ahead`]): while photo n develops, photo n+1 is decoded on a helper thread – only when its
//!    decoded size fits comfortably into memory and the computer is not saving ([`may_open_ahead`]).
//! 2. **Develop** (the job's own thread, which keeps the job's card purpose and gates): naming, opening, development,
//!    HDR plan. What is left of the photo is a [`Developed`]: the finished 8-bit (or 16-bit) image and the encoding
//!    still to do ([`rawdev::export::Pending`]), never the document.
//! 3. **Finish** ([`Finisher`], a helper thread): encoding, metadata, gain map, the one write of the file, publishing
//!    under its name, the library, the diagnosis line and the progress message – beside the next photo's development.
//!    A JPEG stays in memory until all its parts are there (Windows/Linux: metadata into the stream); on macOS
//!    ImageIO writes the metadata into the file.
//!
//! At most one photo is finished while the next one develops (a hand-over without a queue): one extra finished image
//! in memory, 3 bytes per pixel for a JPEG; while memory is short the next photo waits until the previous one is
//! finished ([`may_overlap`]). In the browser's computing core (a fixed address space, [`finish_beside`]) nothing is
//! opened ahead and each photo is finished right after its development on the job's own thread. Every photo's messages arrive in order (the finisher owns the counters and
//! sends all of them), "Abbrechen" stops before the next photo and lets the one being finished end, and the result
//! of every file is what the export wrote before (same encoder, same pixels). The pictures come from [`crate::picture`], the exact
//! one or, when the user exports a draft, the quick development of a Sigma photo.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{sync_channel, Receiver};
use sysdirs::clock::Instant;

use develop::export::{Engine, Format};
use develop::Settings;
use photo_meta::export_meta::{ExportFields, Shot};

use crate::export_diagnosis::Photo;
use crate::jobs::{JobResult, OutputSource, EXPORT_CANCEL};
use crate::meta::Meta;
use crate::picture::{render, Opened, Origin, Output, Part, Photo as Subject, Quality, Refused, Request, Size, Source};
use crate::text::Text;

/// What a batch export is asked for (the fields of `Job::Export`).
pub(crate) struct Batch {
    pub items: Vec<(PathBuf, Settings, i64, Meta)>,
    pub format: Format,
    pub engine: Engine,
    pub dir: PathBuf,
    pub gain_map: bool,
    pub allow_missing_profiles: bool,
    pub as_print: bool,
    pub color_space: graineo_color::Space,
    pub options: develop::export::Options,
    pub names: crate::export_names::JobNames,
}

/// A photo after its development, handed to the finisher.
struct Developed {
    /// the photo as the batch names it (for the message of a failure) and the original that was opened
    source: PathBuf,
    path: PathBuf,
    /// the file its shooting data come from ([`OutputSource`])
    shot: PathBuf,
    stem: String,
    image: i64,
    meta: Meta,
    /// side file being written, the name it gets, and whether an existing file there is replaced
    out: PathBuf,
    target_name: PathBuf,
    replace: bool,
    /// developed (whether from Sigma's exact base), or the error
    result: Result<bool, Text>,
    /// encoding still to do (RAW and finished images; a Sigma file is written already)
    pending: Option<rawdev::export::Pending>,
    /// the size-limited export wrote file and metadata already
    limited: Option<crate::size_limit::Outcome>,
    hdr_on: bool,
    hdr_possible: bool,
    no_hdr_data: bool,
    /// a watermark is drawn: the gain map (computed from the photo without it) is left out
    watermarked: bool,
    hdr_scene: Option<(rawdev::export::HdrPlan, f32)>,
    export_sdr: Option<rawdev::export::SdrLuminance>,
    decoder_shot: Option<Shot>,
    photo: Photo,
}

/// One step for the finisher, in the order of the batch.
enum Step {
    /// photo `done` (1-based) ended before its development: failed (`failed` = the photo) or skipped (`failed` None)
    Ended { done: usize, message: Text, failed: Option<PathBuf>, skipped: bool },
    Developed(usize, Box<Developed>),
    /// "Abbrechen" before photo `at` (0-based)
    Cancelled { at: usize },
}

/// Run a batch export: progress and result through `send` (one `ExportProgress` per photo, in order).
pub(crate) fn run(b: Batch, send: &(dyn Fn(JobResult) + Sync)) {
    let total = b.items.len();
    // never into an Apple Photos library or another program's package
    if let Err(e) = rawdev::host::get().check_write_target(&b.dir) {
        send(JobResult::ExportProgress { done: total, total, message: Text::message(e), failed: Some(PathBuf::new()), written: None });
        return;
    }
    if let Err(e) = sysdirs::vfs::create_dir_all(&b.dir) {
        send(JobResult::ExportProgress { done: total, total, message: crate::text!("Zielordner: {e}", e = e), failed: Some(PathBuf::new()), written: None });
        return;
    }
    if total == 0 {
        return;
    }
    if !finish_beside() {
        // one photo at a time: each is finished right after its development, on this thread
        let finisher = std::cell::RefCell::new(Finisher::new(&b, send));
        let ended = std::cell::Cell::new(false);
        sysdirs::thread::scope(|scope| {
            develop_all(&b, scope, &|step| {
                if !ended.get() && !finisher.borrow_mut().step(step) {
                    ended.set(true);
                }
            }, &|| {});
        });
        return;
    }
    let finished = Finished::default();
    sysdirs::thread::scope(|scope| {
        // a hand-over without a queue: photo n+1 waits, developed, until photo n is finished
        let (tx, rx) = sync_channel::<Step>(0);
        let finisher = Finisher::new(&b, send);
        let finished = &finished;
        let finishing = sysdirs::thread::Builder::new().name("export-finish".into()).spawn_scoped(scope, move || {
            // (also when the finisher ends early or panics: nothing waits for it any more)
            let _end = finished.ending();
            pools::platform::set_priority(pools::platform::Priority::UserInitiated);
            finisher.run(rx, finished)
        });
        let Ok(finishing) = finishing else {
            send(JobResult::ExportProgress { done: total, total, message: Text::of("Export konnte nicht starten"), failed: Some(PathBuf::new()), written: None });
            return;
        };
        // steps handed to the finisher, and the pixels of the last photo it got (what finishing it holds)
        let handed = std::cell::Cell::new(0usize);
        let last_pixels = std::cell::Cell::new(0u64);
        develop_all(&b, scope, &|step| {
            handed.set(handed.get() + 1);
            if let Step::Developed(_, d) = &step {
                last_pixels.set(d.photo.megapixels.map_or(0, |m| (m * 1e6) as u64));
            }
            let _ = tx.send(step);
        }, &|| {
            // memory short: the previous photo is finished before the next one develops (a 200 MP JPEG beside the next
            // one: about 1.4 GB more at the peak)
            let (physical, available) = (pools::physical_memory().unwrap_or(0), pools::platform::memory_available_now());
            let short = crate::plan_rules::memory_short() && ahead_hook().as_deref() != Some("always");
            if !may_overlap(last_pixels.get(), physical, available, short) {
                if crate::env::var_os("GRAINEO_LOG").is_some() {
                    eprintln!("export: next photo waits for the previous one ({} MB available, memory short {short})", available.map_or(-1, |a| (a >> 20) as i64));
                }
                finished.wait_for(handed.get());
            }
        });
        drop(tx);
        let _ = finishing.join();
    });
}

/// Is a photo finished on a thread of its own beside the next one's development? Not in the browser's computing core:
/// its memory is a fixed address space (4 GB) that holds one photo at a time comfortably, and a thread there is a
/// worker of its own.
fn finish_beside() -> bool {
    !pools::platform::memory_is_address_space()
}

/// Stage 2 for every photo (see the module text); each photo's step goes to `hand`.
fn develop_all<'s>(b: &'s Batch, scope: &'s sysdirs::thread::Scope<'s, '_>, hand: &dyn Fn(Step), before_develop: &dyn Fn()) {
    let total = b.items.len();
    // "Dateigröße begrenzen" (lossy formats only): the limit in bytes and the metadata size measured on the previous
    // photo (`size_limit`)
    let size_limit = b.options.file_size_limit.for_format(b.format);
    let mut meta_overhead: Option<u64> = None;
    let mut ahead: Option<Ahead<'s>> = None;
    // half-written side files of an earlier export that ended with the program (quit while a photo was written, a crash)
    let mut folders: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    folders.insert(b.dir.clone());
    folders.extend((0..total).filter_map(|i| b.names.get(i)).filter_map(|rel| b.dir.join(rel).parent().map(Path::to_path_buf)));
    for folder in &folders {
        sweep_side_leftovers(folder, LEFTOVER_AGE);
    }
    for (i, (path, settings, image, meta)) in b.items.iter().enumerate() {
        crate::jobs::export_hold_while_paused();
        if EXPORT_CANCEL.load(Ordering::SeqCst) {
            hand(Step::Cancelled { at: i });
            return;
        }
        let source = path.clone();
        let fail = |message: Text| Step::Ended { done: i + 1, message, failed: Some(source.clone()), skipped: false };
        // opened ahead: its source and the decoded document
        let (opened, prepared) = match ahead.take().filter(|a| a.index == i) {
            Some(a) => (Some(a.handle), Some(a.source)),
            None => (None, None),
        };
        let OutputSource { path, shot, stem, settings: mut s } = match prepared.map(Ok).unwrap_or_else(|| crate::jobs::output_source(path, settings.clone(), *image, b.as_print, b.allow_missing_profiles)) {
            Ok(o) => o,
            Err(message) => {
                hand(fail(message));
                continue;
            }
        };
        resolve_watermark_authors(&mut s, *image, &shot);
        let (out, target_name, replace) = match target(b, i, &path, &source, &stem, &s, *image) {
            Ok(Target::Write { out, name, replace }) => (out, name, replace),
            Ok(Target::Skip(name)) => {
                let message = crate::text!("{a} übersprungen: gibt es schon", a = name.file_name().unwrap_or_default().to_string_lossy());
                hand(Step::Ended { done: i + 1, message, failed: None, skipped: true });
                continue;
            }
            Err(message) => {
                hand(fail(message));
                continue;
            }
        };
        before_develop();
        let photo = Photo::start(i + 1, total, &source, b.format, s.output_size.as_ref());
        // the next photo opens while this one develops (where memory allows)
        if let Some(next) = i.checked_add(1).filter(|&n| n < total) {
            ahead = Ahead::start(b, next, scope);
        }
        let mut d = Developed {
            source: source.clone(),
            path,
            shot,
            stem,
            image: *image,
            meta: meta.clone(),
            out,
            target_name,
            replace,
            result: Ok(false),
            pending: None,
            limited: None,
            hdr_on: false,
            hdr_possible: false,
            no_hdr_data: false,
            watermarked: s.output_watermark.is_some(),
            hdr_scene: None,
            export_sdr: None,
            decoder_shot: None,
            photo,
        };
        develop_one(b, &mut d, &s, opened, size_limit, &mut meta_overhead);
        if d.result.is_err() && EXPORT_CANCEL.load(Ordering::SeqCst) {
            // "Abbrechen" while the photo developed: it is not a failed one
            hand(Step::Cancelled { at: i });
            return;
        }
        d.photo.developed();
        hand(Step::Developed(i + 1, Box::new(d)));
    }
}

/// The quality the user chose for the file ("Beste Qualität" or "Entwurf").
fn quality(engine: Engine) -> Quality {
    match engine {
        Engine::Spp => Quality::Exact,
        Engine::Own => Quality::Draft,
    }
}

/// The development of one photo (stage 2): fills `d` (result, the encoding still to do, HDR, shooting data).
fn develop_one(b: &Batch, d: &mut Developed, s: &Settings, ahead: Option<sysdirs::thread::ScopedJoinHandle<'_, Decoded>>, size_limit: Option<u64>, meta_overhead: &mut Option<u64>) {
    let space = if b.format.is_finished_image() { b.color_space } else { graineo_color::Space::Srgb };
    d.result = develop_photo(b, d, s, space, ahead, size_limit, meta_overhead).map_err(|e| e.message());
}

/// Whether the picture came from Sigma's exact base.
fn develop_photo(b: &Batch, d: &mut Developed, s: &Settings, space: graineo_color::Space, ahead: Option<sysdirs::thread::ScopedJoinHandle<'_, Decoded>>, size_limit: Option<u64>, meta_overhead: &mut Option<u64>) -> Result<bool, Refused> {
    let (format, quality) = (b.format, quality(b.engine));
    // "Abbrechen" ends the wait for the neural denoising in the middle of a photo
    let keep_going = || !EXPORT_CANCEL.load(Ordering::SeqCst);
    let opened = match ahead {
        Some(h) => {
            d.photo.ahead = true;
            let doc = h.join().unwrap_or_else(|_| Err("abgebrochen".to_string()));
            Opened::of(doc.map_err(Refused::Failed)?.ok_or(Refused::Superseded)?, s, &keep_going)?
        }
        None => Opened::open(&OutputSource { path: d.path.clone(), shot: d.shot.clone(), stem: d.stem.clone(), settings: s.clone() }, Size::Full, &keep_going)?,
    };
    d.photo.open = Some(d.photo.elapsed());
    match &opened {
        Opened::Other(doc) => {
            d.photo.family = rawdev::facts::family(doc);
            d.photo.megapixels = Some((doc.info.width * doc.info.height) as f64 / 1e6);
            d.decoder_shot = Some(rawdev::export::shot(&doc.info)).filter(|s| !s.is_empty());
        }
        Opened::Sigma(_) => {
            let sess = opened.session().expect("a Sigma photo");
            d.photo.family = if sess.cal.is_quattro() { "Quattro" } else if sess.cal.is_classic() { "Classic" } else { "Merrill" }.into();
            let [w, h] = sess.cal.full_size();
            d.photo.megapixels = Some((w * h) as f64 / 1e6);
        }
    }
    // every picture of this photo
    let base = std::cell::Cell::new(false);
    let picture = |settings: &Settings, part, output| {
        let r = Request { photo: Subject::Output(&opened), settings, part, size: Size::Full, quality, output, purpose: pools::card::purpose() };
        let p = render(&r, &keep_going)?;
        base.set(matches!(p.source, Source::Base { .. }));
        if p.origin != Origin::Exact {
            crate::log(&format!("export {}: {:?}", d.out.display(), p.origin));
        }
        Ok::<_, Refused>(p)
    };
    let text = |e: String| Refused::Failed(e);
    // 2×: checked with the size actually written, crop and border included (`develop::export::finish_output`, message
    // `upscale::TOO_LARGE`)
    if let Some(limit) = size_limit {
        let img = picture(&crate::size_limit::base_settings(s), Part::Whole, Output::Space(space))?.into_rgb16()?;
        let (shot_file, image, meta, shot) = (d.shot.as_path(), d.image, &d.meta, d.decoder_shot.clone());
        let mut add = |p: &Path| write_export_metadata(p, shot_file, image, meta, &b.options, shot.clone());
        let metadata_on = b.options.metadata != develop::export::Metadata::None;
        d.limited = Some(crate::size_limit::write(&img, s, format, space, limit, &d.out, metadata_on, meta_overhead, &mut add).map_err(text)?);
    } else if format.is_finished_image() {
        let output = opened.output_for(s, quality, format, space, &b.options);
        d.pending = Some(match &opened {
            Opened::Other(doc) => {
                let develop = |part| {
                    let part = match part {
                        rawdev::export::Part::Whole => Part::Whole,
                        rawdev::export::Part::Rows(r) => Part::Rows([r.start, r.end]),
                    };
                    picture(s, part, output).and_then(|p| p.into_rgb16()).map_err(|e| e.message().untranslated())
                };
                rawdev::export::file_from(doc, s, format, &d.out, space, &b.options, &develop).map_err(text)?
            }
            Opened::Sigma(_) => {
                let img = picture(s, Part::Whole, output)?.into_rgb16()?;
                develop::export::write_finished(&img, &d.out, format, space, &b.options).map_err(|e| text(e.to_string()))?;
                Box::new(|| Ok(rawdev::export::Encoded::Written(None)))
            }
        });
    } else if format.is_scene_linear() {
        match &opened {
            Opened::Other(doc) => rawdev::export::write_scene(doc, picture(s, Part::Whole, Output::Scene)?.into_scene()?, format, &d.out, &b.options).map_err(text)?,
            Opened::Sigma(_) => {
                let scene = picture(&develop::export::scene_settings(s, &b.options), Part::Whole, Output::Scene)?.into_scene()?;
                let shot = opened.session().expect("a Sigma photo").shot_info();
                develop::export::write_scene(scene, format, &d.out, &b.options, &shot.model, shot.date).map_err(|e| text(e.to_string()))?;
            }
        }
    } else {
        // no developed picture: a DNG or the sensor layers
        match &opened {
            Opened::Other(doc) if format == Format::Dng => rawdev::export::export_dng(doc, s, &d.out, &b.options).map_err(text)?,
            Opened::Other(_) => return Err(text("Dieses Exportformat gibt es nur für Sigma-X3F (hier JPEG, TIFF oder PNG)".into())),
            Opened::Sigma(_) => {
                let mut sess = opened.session().expect("a Sigma photo");
                crate::jobs::ensure_sigma_for(&sess, s, b.engine, &keep_going).map_err(text)?;
                base.set(develop::export::write_data(&mut sess, s, format, b.engine, &d.out, &b.options).map_err(|e| text(e.to_string()))?);
            }
        }
    }
    let from_base = base.get();
    d.photo.develop_encode = d.photo.open.map(|o| d.photo.elapsed().saturating_sub(o));
    let t_hdr = Instant::now();
    // HDR gain map: JPEG in sRGB/Display P3 without border, the export option on, no size limit (the map would not fit
    // into the limit's search)
    d.hdr_possible = b.gain_map && size_limit.is_none() && s.output_watermark.is_none() && matches!(format, Format::Jpeg { .. }) && matches!(space, graineo_color::Space::Srgb | graineo_color::Space::DisplayP3) && develop::film::border_fractions(&s.film).is_none();
    let headroom = match &opened {
        Opened::Other(doc) => {
            let headroom = s.hdr.effective(rawdev::export::hdr_auto(doc), s.film.is_active());
            // a finished image without HDR data (no gain map, nothing above white) gets no map, also with HDR switched
            // on by hand: it would only stretch highlights the file already clipped
            d.no_hdr_data = headroom.is_some() && !rawdev::export::hdr_source(doc);
            headroom
        }
        Opened::Sigma(_) => s.hdr.effective(develop::HdrOutput::default_on(), s.film.is_active()),
    };
    d.hdr_on = headroom.is_some();
    if let (Some(h), true) = (headroom, d.hdr_possible && !d.no_hdr_data) {
        // the light of the scene, from the same development; the picture itself is untouched
        match picture(s, Part::Whole, Output::Light).and_then(|p| p.into_light()) {
            Ok(plan) => d.hdr_scene = Some((plan, h)),
            Err(e) => eprintln!("export {}: HDR scene: {e}", d.out.display()),
        }
    }
    d.photo.gain_map += t_hdr.elapsed();
    Ok(from_base)
}

/// The `{creator}` and `{copyright}` of the watermark text, read from the library per photo (only when the text has
/// them; the other placeholders were filled when the export was ordered).
fn resolve_watermark_authors(s: &mut Settings, image: i64, original: &Path) {
    let Some(w) = &s.output_watermark else { return };
    if !watermark::text::has_authors(&w.text) {
        return;
    }
    let mut fields = ExportFields::default();
    if let Err(e) = rawdev::host::get().export_library_fields(image, original, &mut fields) {
        eprintln!("export {}: watermark authors not read: {e}", original.display());
    }
    let text = watermark::text::fill_authors(&w.text, fields.creator.as_deref(), fields.copyright.as_deref());
    s.output_watermark = Some(w.with_text(text));
}

/// How old a side file of another process has to be before the next export removes it (a long write of a large file
/// by a second running program must not lose its file).
const LEFTOVER_AGE: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

/// Is `name` a side file of an export (`library::files::side_path`: `.<process>-<counter>-<time in hex>-NAME.EXT`)?
/// Returns the process that made it.
fn side_file_owner(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('.')?;
    let mut parts = rest.splitn(4, '-');
    let (pid, counter, time, tail) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let all = |s: &str, f: fn(&char) -> bool| !s.is_empty() && s.chars().all(|c| f(&c));
    (all(pid, char::is_ascii_digit) && all(counter, char::is_ascii_digit) && all(time, char::is_ascii_hexdigit) && !tail.is_empty()).then(|| pid.parse().ok()).flatten()
}

/// Remove the half-written side files in `dir` that an earlier export left (own naming pattern, another process, older
/// than `older_than`). Returns how many went. Never touches anything else.
fn sweep_side_leftovers(dir: &Path, older_than: std::time::Duration) -> usize {
    let Ok(names) = sysdirs::vfs::list_dir(dir) else { return 0 };
    let me = sysdirs::process::id();
    let mut removed = 0;
    for (name, is_dir) in names {
        if is_dir || side_file_owner(&name).is_none_or(|pid| pid == me) {
            continue;
        }
        let path = dir.join(&name);
        let old = sysdirs::vfs::symlink_metadata(&path).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= older_than);
        if old && sysdirs::vfs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Where photo `i` is written.
enum Target {
    /// the side file `out` that gets the name `name` when finished; `replace`: an existing file there is replaced
    Write { out: PathBuf, name: PathBuf, replace: bool },
    /// the name is taken and the batch skips existing files
    Skip(PathBuf),
}

/// The target of photo `i` (original `path`, as the batch names it `source`): its planned name, folder checked and
/// made, the collision rule applied. Err: message for the user.
#[allow(clippy::too_many_arguments)]
fn target(b: &Batch, i: usize, path: &Path, source: &Path, stem: &str, s: &Settings, image: i64) -> Result<Target, Text> {
    let host = rawdev::host::get();
    let ending = format!("{}.{}", b.format.name_suffix(), b.format.extension());
    let out = match b.names.get(i) {
        // the planned name (pattern, subfolder)
        Some(rel) => {
            let mut p = b.dir.join(rel).into_os_string();
            p.push(&ending);
            PathBuf::from(p)
        }
        None => b.dir.join(format!("{stem}{}{ending}", if s.monochrome { "_mono" } else { "" })),
    };
    // "next to the original" plans absolute names: each folder is checked like the export folder
    if let Some(Err(e)) = b.names.get(i).filter(|r| r.is_absolute()).and_then(|_| out.parent()).map(|d| host.check_write_target(d)) {
        return Err(Text::message(e));
    }
    if let Some(parent) = out.parent().filter(|p| *p != b.dir.as_path()) {
        sysdirs::vfs::create_dir_all(parent).map_err(|e| crate::text!("Zielordner: {e}", e = e))?;
    }
    // the path of a merged photo without a file (HDR, shown as "<name>-HDR") is never an export target: a file there
    // would be taken for the photo itself. It counts as taken and is never replaced.
    let virtual_photo = |p: &Path| host.is_reserved_path(p);
    let reserved = virtual_photo(&out);
    let taken = reserved || sysdirs::vfs::symlink_metadata(&out).is_ok();
    if b.names.skips(i, taken) {
        return Ok(Target::Skip(out));
    }
    // "Overwrite" (asked before the export): the existing file is replaced once the new one is finished – never the
    // original of this photo itself (JPEG/TIFF exported into its own folder).
    let replace = taken && !reserved && b.names.replaces(i) && !crate::jobs::same_file(&out, path) && !crate::jobs::same_file(&out, source) && host.export_may_replace(&out, image, b.names.get(i).is_some_and(|r| r.is_absolute()));
    // Existing files do not belong to the export job: in particular, for JPEG/TIFF in the original folder the
    // destination can be the original itself. Instead of overwriting, the new file gets a free name ("Name-2.jpg").
    let name = if replace { out } else { crate::jobs::free_target_name_where(&out, &virtual_photo).map_err(|reason| crate::text!("Fehler bei {stem}: {reason}", stem = stem, reason = reason))? };
    // Writing goes to a side file next to the destination; only the finished file (with metadata and gain map) gets
    // the destination name, without overwriting anything. An abort leaves no half-written file.
    let out = host.side_path(&name).map_err(|e| crate::text!("Fehler bei {stem}: {e}", stem = stem, e = e))?;
    Ok(Target::Write { out, name, replace })
}

/// The decoded original of the next photo (or why it did not open).
type Decoded = Result<Option<rawdev::RawDoc>, String>;

/// The next photo, opened on a helper thread while the current one develops (stage 1).
struct Ahead<'s> {
    index: usize,
    source: OutputSource,
    handle: sysdirs::thread::ScopedJoinHandle<'s, Decoded>,
}

impl<'s> Ahead<'s> {
    /// Start opening photo `index` of the batch, when it may be opened ahead: a RAW or finished image with a file of its
    /// own (no merged photo, no Apple Photos original that may have to come from iCloud, no Foveon session) whose
    /// decoded size fits ([`may_open_ahead`]).
    fn start(b: &'s Batch, index: usize, scope: &'s sysdirs::thread::Scope<'s, '_>) -> Option<Ahead<'s>> {
        let (path, settings, image, _) = &b.items[index];
        if !path.is_file() || photo_meta::merge::has_merge_name(path) || rawdev::host::get().in_photos_library(path) || crate::image_kind::of(path) == crate::image_kind::ImageKind::Foveon {
            return None;
        }
        let bytes = decoded_bytes(path)?;
        let hook = ahead_hook();
        if hook.as_deref() == Some("never") {
            return None;
        }
        let saving = hook.as_deref() != Some("always") && (crate::plan_rules::export_saving() || pools::platform::memory_pressure() != pools::platform::Pressure::Normal);
        let (physical, available) = (pools::physical_memory()?, pools::platform::memory_available_now());
        if !may_open_ahead(bytes, physical, available, saving) {
            if crate::env::var_os("GRAINEO_LOG").is_some() {
                eprintln!("export: photo {} not opened ahead ({} MB decoded, {} MB available, saving {saving})", index + 1, bytes >> 20, available.map_or(-1, |a| (a >> 20) as i64));
            }
            return None;
        }
        let source = crate::jobs::output_source(path, settings.clone(), *image, b.as_print, b.allow_missing_profiles).ok()?;
        let (open_path, open_settings) = (source.path.clone(), source.settings.clone());
        let handle = sysdirs::thread::Builder::new()
            .name("export-ahead".into())
            .spawn_scoped(scope, move || {
                pools::platform::set_priority(pools::platform::Priority::Utility);
                rawdev::RawDoc::open_ahead_for_output(&open_path, &open_settings, &|| !EXPORT_CANCEL.load(Ordering::SeqCst))
            })
            .ok()?;
        Some(Ahead { index, source, handle })
    }
}

/// Test hook `GRAINEO_EXPORT_AHEAD=always|never` (own data folder only): `always` ignores the saving state when opening
/// ahead and memory pressure when overlapping (measurements on a busy computer; the memory rules still decide), `never`
/// never opens ahead.
fn ahead_hook() -> Option<String> {
    crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_EXPORT_AHEAD").ok())
}

/// Bytes the decoded original of `path` holds (from its size in the header): a finished image as linear floating-point
/// RGB (12 bytes per pixel) plus its file, which stays for the whole image; a RAW its mosaic and first stages (about
/// 8 bytes per pixel). `None` when the size is not known (not opened ahead).
fn decoded_bytes(path: &Path) -> Option<u64> {
    let p = rawdev::host::get().image_properties(path)?;
    let pixels = p.width? as u64 * p.height? as u64;
    let file = sysdirs::vfs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Some(if rawdev::is_image(path) { pixels * 12 + file } else { pixels * 8 + file })
}

/// May the next photo be decoded ahead (`bytes`, see [`decoded_bytes`])? Never while the computer saves (weak class,
/// battery, heat, memory pressure); only for a photo of at most a tenth of the memory (a 50 MP JPEG on 16 GB, not a
/// 200 MP one), and only while the memory available now holds it plus a sixteenth of the memory (16 GB: 1.6 GB for a
/// 50 MP JPEG; on macOS "available" counts free and inactive pages only, compressible memory comes on top, and the
/// memory pressure is part of `saving`). Pure (tests).
fn may_open_ahead(bytes: u64, physical: u64, available: Option<u64>, saving: bool) -> bool {
    !saving && bytes <= physical / 10 && available.is_none_or(|a| a >= bytes + physical / 16)
}

/// How many steps the finisher has done (the development waits on it when memory is short, [`may_overlap`]).
#[derive(Default)]
struct Finished {
    count: std::sync::Mutex<usize>,
    changed: std::sync::Condvar,
}

impl Finished {
    /// Counts one step when dropped (also when the step ended the run).
    fn counting(&self) -> impl Drop + '_ {
        struct Count<'a>(&'a Finished);
        impl Drop for Count<'_> {
            fn drop(&mut self) {
                let mut c = self.0.count.lock().unwrap_or_else(|e| e.into_inner());
                *c = c.saturating_add(1);
                self.0.changed.notify_all();
            }
        }
        Count(self)
    }

    /// Counts as having done every step when dropped (the finisher's end).
    fn ending(&self) -> impl Drop + '_ {
        struct End<'a>(&'a Finished);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                *self.0.count.lock().unwrap_or_else(|e| e.into_inner()) = usize::MAX;
                self.0.changed.notify_all();
            }
        }
        End(self)
    }

    /// Wait until `n` steps are done.
    fn wait_for(&self, n: usize) {
        let mut c = self.count.lock().unwrap_or_else(|e| e.into_inner());
        while *c < n {
            c = self.changed.wait(c).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// May the next photo develop while the previous one (`pixels`) is finished? Finishing holds its 8-bit image, the SDR
/// luminance of the gain map and the encoded file (about 8 bytes per pixel at most). Not while memory is short
/// (pressure seen within the last minute), and only while the memory available now holds that plus a sixteenth of the
/// memory (16 GB: 1.4 GB for 50 MP, 2.6 GB for 200 MP). Pure (tests).
fn may_overlap(pixels: u64, physical: u64, available: Option<u64>, memory_short: bool) -> bool {
    !memory_short && available.is_none_or(|a| a >= pixels * 8 + physical / 16)
}

/// Stage 3 (see the module text): owns the counters of the batch and sends every progress message.
struct Finisher<'a> {
    total: usize,
    format: Format,
    engine: Engine,
    dir: PathBuf,
    gain_map: bool,
    size_limited: bool,
    options: develop::export::Options,
    send: &'a (dyn Fn(JobResult) + Sync),
    errors: usize,
    skipped: usize,
    over_limit: usize,
    diagnosis: crate::export_diagnosis::Batch,
}

impl<'a> Finisher<'a> {
    fn new(b: &Batch, send: &'a (dyn Fn(JobResult) + Sync)) -> Finisher<'a> {
        let mut diagnosis = crate::export_diagnosis::Batch::default();
        diagnosis.start();
        Finisher {
            total: b.items.len(),
            format: b.format,
            engine: b.engine,
            dir: b.dir.clone(),
            gain_map: b.gain_map,
            size_limited: b.options.file_size_limit.for_format(b.format).is_some(),
            options: b.options.clone(),
            send,
            errors: 0,
            skipped: 0,
            over_limit: 0,
            diagnosis,
        }
    }

    /// The finisher's own thread: every step handed over, in order.
    fn run(mut self, rx: Receiver<Step>, finished: &Finished) {
        for step in rx {
            let _count = finished.counting();
            if !self.step(step) {
                return;
            }
        }
    }

    /// One step of the batch; `false` when it ended the batch ("Abbrechen").
    fn step(&mut self, step: Step) -> bool {
        match step {
            Step::Ended { done, message, failed, skipped } => {
                self.errors += usize::from(failed.is_some());
                self.skipped += usize::from(skipped);
                self.progress(done, message, failed, None, Text::default());
            }
            Step::Developed(done, d) => self.finish(done, *d),
            Step::Cancelled { at } => {
                self.diagnosis.log_summary(&|line| (self.send)(JobResult::ExportTiming { line }));
                (self.send)(JobResult::ExportProgress { done: self.total, total: self.total, message: crate::text!("abgebrochen nach {i} von {total}", i = at, total = self.total), failed: None, written: None });
                return false;
            }
        }
        true
    }

    /// Encoding, metadata, gain map, the one write, publishing, library, diagnosis and message of one photo.
    fn finish(&mut self, done: usize, d: Developed) {
        let Developed { source, path: _, shot, stem, image, meta, out, target_name, replace, result, pending, mut limited, hdr_on, hdr_possible, no_hdr_data, watermarked, hdr_scene, mut export_sdr, decoder_shot, mut photo } = d;
        let mut result = result;
        // encoding (a JPEG stays in memory until metadata and gain map are added)
        let t_write = Instant::now();
        let mut file = File { out: &out, memory: None };
        if let (Ok(_), Some(pending)) = (&result, pending) {
            match pending() {
                Ok(rawdev::export::Encoded::Written(sdr)) => export_sdr = sdr,
                Ok(rawdev::export::Encoded::Jpeg { bytes, sdr }) => {
                    file.memory = Some(bytes);
                    export_sdr = Some(sdr);
                }
                Err(e) => result = Err(Text::message(e)),
            }
        }
        photo.write = t_write.elapsed();
        // Metadata (shooting data of the original, copyright; personal fields as chosen) without recompressing
        let t_meta = Instant::now();
        let (meta_report, meta_note) = match (&result, self.format) {
            // the limited export wrote them already (they count towards the size)
            (Ok(_), _) if limited.is_some() => limited.as_mut().map(|l| std::mem::take(&mut l.meta)).unwrap_or_default(),
            (Ok(_), Format::Jpeg { .. } | Format::Jxl { .. } | Format::Webp { .. } | Format::Tiff16 | Format::Png16) => match file.metadata(&shot, image, &meta, &self.options, decoder_shot) {
                Ok(r) => r,
                Err(e) => {
                    result = Err(Text::message(e));
                    Default::default()
                }
            },
            _ => (String::new(), Text::default()),
        };
        photo.metadata = t_meta.elapsed();
        if crate::env::var_os("GRAINEO_LOG").is_some() && !meta_report.is_empty() {
            eprintln!("export {}: metadata {meta_report}", out.display());
        }
        // HDR gain map last: it only appends to the finished file, the SDR image stays byte for byte
        let t_map = Instant::now();
        let hdr_note = match (&result, self.format, hdr_scene) {
            (Ok(_), _, Some((plan, headroom))) => match file.gain_map(&plan, headroom, export_sdr.take()) {
                Ok(Some(w)) => {
                    if crate::env::var_os("GRAINEO_LOG").is_some() {
                        eprintln!("export {}: gain map {}×{}, max {:.2} EV, {} bytes", out.display(), w.w, w.h, w.max, w.bytes);
                    }
                    Text::of(" · mit HDR-Gain-Map")
                }
                Ok(None) => Text::of(" · HDR: nichts heller als Weiß"),
                Err(e) => {
                    eprintln!("export {}: gain map: {e}", out.display());
                    Text::of(" · HDR-Gain-Map nicht geschrieben")
                }
            },
            (Ok(_), Format::Jpeg { .. }, None) if hdr_on && !self.gain_map => Text::of(" · ohne HDR-Gain-Map (Option aus)"),
            (Ok(_), Format::Jpeg { .. }, None) if hdr_on && watermarked => Text::of(" · ohne HDR-Gain-Map (Wasserzeichen)"),
            (Ok(_), Format::Jpeg { .. }, None) if no_hdr_data && hdr_possible => Text::of(" · HDR: nichts heller als Weiß"),
            (Ok(_), Format::Jpeg { .. }, None) if hdr_on && self.size_limited => Text::of(" · ohne HDR-Gain-Map (Dateigröße begrenzt)"),
            (Ok(_), Format::Jpeg { .. }, None) if hdr_on && !hdr_possible => Text::of(" · HDR nur bei sRGB oder Display P3 ohne Rand"),
            (Ok(_), Format::Tiff16, None) if hdr_on => Text::of(" · TIFF ohne HDR-Gain-Map"),
            (Ok(_), Format::Jxl { .. }, None) if hdr_on => Text::of(" · JPEG XL ohne HDR-Gain-Map"),
            (Ok(_), Format::Webp { .. }, None) if hdr_on => Text::of(" · WebP ohne HDR-Gain-Map"),
            _ => Text::default(),
        };
        photo.gain_map += t_map.elapsed();
        // the one write of a JPEG kept in memory
        let t_flush = Instant::now();
        if let (Ok(_), Err(e)) = (&result, file.flush()) {
            result = Err(Text::message(e));
        }
        photo.write += t_flush.elapsed();
        // Move the finished side file to the destination name. If the name has been taken in the meantime, the next
        // free one is used.
        let host = rawdev::host::get();
        let t_publish = Instant::now();
        let result = result.and_then(|spp| if replace { crate::jobs::replace_with_side_file(&out, &target_name, &crate::jobs::trash_one) } else { crate::jobs::publish_side_file(&out, &target_name) }.map(|p| (spp, p)));
        // Quattro sensor layers: the full-resolution top layer is a second file next to the first
        let companion = |p: &Path| p.with_file_name(format!("{}_top.tif", p.file_stem().unwrap_or_default().to_string_lossy()));
        let side_top = companion(&out);
        if side_top.exists() {
            match &result {
                Ok((_, published)) => {
                    let _ = crate::jobs::publish_side_file(&side_top, &companion(published));
                }
                Err(_) => {
                    let _ = host.remove_file(&side_top);
                }
            }
        }
        if result.is_err() {
            let _ = host.remove_file(&out);
        }
        photo.publish = t_publish.elapsed();
        let written = result.as_ref().ok().and_then(|(_, t)| sysdirs::vfs::metadata(t).ok()).map(|m| m.len());
        let send = self.send;
        photo.finish(result.is_ok(), written, &mut self.diagnosis, &|line| send(JobResult::ExportTiming { line }));
        if let Ok((_, target)) = &result {
            host.export_note_output(target);
            crate::jobs::take_in_library(Some(target), image);
        }
        // the size reached (or not) by the limit
        let limit_note = limited.as_ref().map(|l| Text::Verbatim(" · ".into()).then(l.summary())).unwrap_or_default();
        if result.is_ok() && limited.as_ref().is_some_and(|l| !l.fits()) {
            self.over_limit += 1;
        }
        let (message, failed, written) = match result {
            Ok((spp, target)) => (
                crate::text!("{a} gespeichert", a = target.file_name().unwrap_or_default().to_string_lossy())
                    .then(if self.engine == Engine::Spp && !spp { Text::of(" (eigene Pipeline: Regler/Monochrom aktiv)") } else { Text::default() })
                    .then(limit_note.clone())
                    .then(hdr_note)
                    .then(meta_note),
                None,
                Some(target),
            ),
            Err(e) => {
                self.errors += 1;
                (crate::text!("Fehler bei {stem}: {e}", stem = stem, e = e), Some(source), None)
            }
        };
        self.progress(done, message, failed, written, limit_note);
    }

    /// The message of photo `done` (1-based); the last one closes the batch (summary line, closing text). `written`:
    /// the file this photo became.
    fn progress(&mut self, done: usize, message: Text, failed: Option<PathBuf>, written: Option<PathBuf>, limit_note: Text) {
        let total = self.total;
        if done == total {
            let send = self.send;
            self.diagnosis.log_summary(&|line| send(JobResult::ExportTiming { line }));
        }
        let message = if done == total && self.errors == 0 {
            // one photo: its size and quality stay in the closing message; a batch names those above the limit
            let tail = if total == 1 {
                limit_note
            } else if self.over_limit > 0 {
                crate::text!(" · {a} über der Größengrenze", a = self.over_limit)
            } else {
                Text::default()
            };
            crate::jobs::finished_message(total, self.skipped, &self.dir).then(tail).then(self.diagnosis.note())
        } else if done == total {
            message.then(self.diagnosis.note())
        } else {
            message
        };
        (self.send)(JobResult::ExportProgress { done, total, message, failed, written });
    }
}

/// The exported file while it is finished: a JPEG in memory until all its parts are there, else on disk at `out`.
struct File<'p> {
    out: &'p Path,
    memory: Option<Vec<u8>>,
}

impl File<'_> {
    /// Write what is still in memory (once).
    fn flush(&mut self) -> Result<(), String> {
        match self.memory.take() {
            Some(bytes) => develop::export::write_file(self.out, &bytes).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// The metadata: into the JPEG in memory where graineo writes them itself (Windows, Linux, the browser), else into
    /// the written file (macOS: ImageIO). Report and note as [`write_export_metadata`]; Err only when the file could not
    /// be written.
    fn metadata(&mut self, original: &Path, image: i64, meta: &Meta, options: &develop::export::Options, shot: Option<Shot>) -> Result<(String, Text), String> {
        let Some((fields, mut note)) = export_metadata_fields(original, image, meta, options, shot) else { return Ok(Default::default()) };
        if let Some(bytes) = &self.memory {
            if let Some(r) = rawdev::host::get().export_metadata_in_memory(bytes, original, &fields) {
                return Ok(match r {
                    Ok((with, report)) => {
                        self.memory = Some(with);
                        (report, note)
                    }
                    Err(e) => {
                        note = note.then(Text::of(" · Metadaten nicht geschrieben"));
                        (format!("not written: {e}"), note)
                    }
                });
            }
        }
        self.flush()?;
        Ok(write_metadata_fields(self.out, original, &fields, note))
    }

    /// The gain map, appended in memory or to the written file.
    fn gain_map(&mut self, plan: &rawdev::export::HdrPlan, headroom: f32, sdr: Option<rawdev::export::SdrLuminance>) -> Result<Option<gainmap::Written>, String> {
        match &self.memory {
            Some(bytes) => {
                let Some((with, info)) = rawdev::export::gain_map_bytes(bytes, plan, headroom, sdr)? else { return Ok(None) };
                self.memory = Some(with);
                Ok(Some(info))
            }
            None => rawdev::export::write_gain_map_with(self.out, plan, headroom, sdr),
        }
    }
}

/// Write the export metadata into the file `out` (original `original`, library photo `image`). Returns the writer's
/// report and the note for the export message.
pub(crate) fn write_export_metadata(out: &Path, original: &Path, image: i64, meta: &Meta, options: &develop::export::Options, shot: Option<Shot>) -> (String, Text) {
    match export_metadata_fields(original, image, meta, options, shot) {
        Some((fields, note)) => write_metadata_fields(out, original, &fields, note),
        None => Default::default(),
    }
}

fn write_metadata_fields(out: &Path, original: &Path, fields: &ExportFields, mut note: Text) -> (String, Text) {
    let report = rawdev::host::get().write_export_metadata(out, original, fields).unwrap_or_else(|e| {
        note = std::mem::take(&mut note).then(Text::of(" · Metadaten nicht geschrieben"));
        format!("not written: {e}")
    });
    (report, note)
}

/// The metadata fields of an export at the chosen level and the note so far (`None`: level "Keine").
fn export_metadata_fields(original: &Path, image: i64, meta: &Meta, options: &develop::export::Options, shot: Option<Shot>) -> Option<(ExportFields, Text)> {
    if options.metadata == develop::export::Metadata::None {
        return None;
    }
    let mut note = Text::default();
    let mut f = export_fields(meta, options, shot);
    // creator, copyright, further texts (also for photos of a viewed folder, GitHub #5), keywords of a library photo
    if let Err(e) = rawdev::host::get().export_library_fields(image, original, &mut f) {
        // the file is still exported, but the message says that its keywords are missing
        eprintln!("export {}: keywords not read: {e}", original.display());
        note = note.then(Text::of(" · ohne Stichwörter (Bibliothek nicht lesbar)"));
    }
    Some((f, note))
}

/// The export fields of the chosen metadata level without the library (stars and label from `meta`).
fn export_fields(meta: &Meta, options: &develop::export::Options, shot: Option<Shot>) -> ExportFields {
    let personal = options.metadata == develop::export::Metadata::All;
    let mut f = ExportFields { personal, gps: options.gps, shot, ..Default::default() };
    if personal {
        f.stars = meta.rating;
        if meta.label > 0 {
            f.label = rawdev::host::get().label_xmp_text(meta.label);
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half-written side files of an export that ended with the program are removed by the next export into the
    /// folder: only the own naming pattern, only another process's, only old ones.
    #[test]
    fn the_next_export_removes_old_side_files_of_another_process_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("graineo-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
        let make = |name: &str, aged: bool| {
            let f = std::fs::File::create(dir.join(name)).unwrap();
            if aged {
                f.set_modified(old).unwrap();
            }
        };
        let own = format!(".{}-3-1a2b-Mine.jpg", std::process::id());
        make(".99999-1-18f0a2b3c4d5e6f7-Gone.jpg", true);
        make(".99999-2-18f0a2b3c4d5e6f7-Gone_top.tif", true);
        make(".99998-1-18f0a2b3c4d5e6f7-Recent.jpg", false);
        make(&own, true);
        make(".hidden-photo.jpg", true);
        make(".12-x-ff-Nope.jpg", true);
        make("Photo.jpg", true);
        make(".99999-1-18f0-", true);
        assert_eq!(sweep_side_leftovers(&dir, std::time::Duration::from_secs(12 * 3600)), 2);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut want = vec![".12-x-ff-Nope.jpg".to_string(), ".99998-1-18f0a2b3c4d5e6f7-Recent.jpg".into(), ".99999-1-18f0-".into(), ".hidden-photo.jpg".into(), own, "Photo.jpg".into()];
        want.sort();
        assert_eq!(left, want);
        assert_eq!(side_file_owner(".42-7-abc-X.jpg"), Some(42));
        assert_eq!(side_file_owner("X.jpg"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opens_ahead_only_what_fits() {
        const GB: u64 = 1 << 30;
        let mp = |m: u64| m * 1_000_000 * 12;
        // 50 MP JPEG on 16 GB with memory free: yes; while saving: never
        assert!(may_open_ahead(mp(50), 16 * GB, Some(8 * GB), false));
        assert!(!may_open_ahead(mp(50), 16 * GB, Some(8 * GB), true));
        // 200 MP: more than a tenth of 16 GB
        assert!(!may_open_ahead(mp(200), 16 * GB, Some(12 * GB), false));
        // little free memory: the photo and a sixteenth of the memory must be available
        assert!(!may_open_ahead(mp(50), 16 * GB, Some(3 * GB / 2), false));
        assert!(may_open_ahead(mp(50), 16 * GB, Some(2 * GB), false));
        // free memory unknown (Linux): the share of the memory decides
        assert!(may_open_ahead(mp(50), 16 * GB, None, false));
    }

    #[test]
    fn overlaps_only_with_memory_to_spare() {
        const GB: u64 = 1 << 30;
        const MP: u64 = 1_000_000;
        assert!(may_overlap(50 * MP, 16 * GB, Some(2 * GB), false));
        assert!(!may_overlap(50 * MP, 16 * GB, Some(GB), false));
        assert!(!may_overlap(200 * MP, 16 * GB, Some(2 * GB), false));
        assert!(!may_overlap(50 * MP, 16 * GB, Some(8 * GB), true));
        assert!(may_overlap(50 * MP, 16 * GB, None, false));
    }

    #[test]
    fn decoded_size_of_a_jpeg() {
        let dir = std::env::temp_dir().join(format!("graineo-export-ahead-{}", sysdirs::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        image::RgbImage::new(64, 32).save(&p).unwrap();
        let file = std::fs::metadata(&p).unwrap().len();
        assert_eq!(decoded_bytes(&p), Some(64 * 32 * 12 + file));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
