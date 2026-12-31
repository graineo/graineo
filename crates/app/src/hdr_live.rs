//! The open merged photo takes new pixels in place: a merge job delivers its preview, then its full resolution
//! (`hdr_ui::Event::Pixels`, the pixels themselves wait in the engine, [`rawdev::merged::deliver`]); the engine builds
//! the new document from the shown one (`Job::MergePixels`: camera data, looks and orientation stay) and the app swaps
//! it in (`JobResult::MergeBuilt`). The photo is never opened again: zoom, pan and the picture on screen stay
//! until the new picture is rendered, the sharp crop at 100 % stays until the new one is there (no jump to "fit", no
//! blurry moment).

use std::sync::Mutex;

use crate::merge_kind::Kind;
use crate::Settings;

/// A new document of a merged photo, ready to be swapped in (`JobResult::MergeBuilt`).
struct Ready {
    file: i64,
    key: String,
    loaded: engine::docs::Loaded,
    with_full: bool,
}

static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());
/// Documents being built now (`Job::MergePixels` sent, its answer not taken yet).
static BUILDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The last computation started by itself for the photo shown: (file, key of the document shown, key computed).
static LAST_AUTO: Mutex<Option<((i64, String, String), sysdirs::clock::Instant)>> = Mutex::new(None);

/// The user asked for a result of `file` (a change, "Neu berechnen"): the next automatic step counts anew.
pub(crate) fn asked(file: i64) {
    LAST_AUTO.lock().unwrap_or_else(|e| e.into_inner()).take_if(|l| l.0 .0 == file);
}
/// A full resolution that arrived before the preview of its result was swapped in (its pixels wait in the engine).
static WAITING_FULL: Mutex<Option<(i64, String, rawdev::merged::Meta)>> = Mutex::new(None);

/// Times of the swaps for the log (from the change to the picture in place).
static STARTED: Mutex<Option<(String, sysdirs::clock::Instant)>> = Mutex::new(None);

/// A change of the recipe was sent (log of the time until its pixels are in place).
pub(crate) fn note_change(key: &str) {
    *STARTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((key.to_string(), sysdirs::clock::Instant::now()));
}

fn since_change(key: &str) -> Option<f64> {
    STARTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(k, _)| k == key).map(|(_, t)| t.elapsed().as_secs_f64() * 1000.0)
}

/// A message of the tool for the status (taken by the app in the next frame).
static SAID: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn say(text: &str) {
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.to_string());
}

pub(crate) fn take_said() -> Option<String> {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// "Aufnahmen zeigen" from the filmstrip or the single image: the grid shows the opened stack.
static SHOW_GRID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn show_grid() {
    SHOW_GRID.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The result whose previews are on their way into the photo shown (being built or built, not swapped in yet), and how
/// many: the full resolution follows the last one. A focus stack delivers a second preview, directly before its full
/// resolution.
static PREVIEW_DUE: Mutex<Option<(i64, String, usize)>> = Mutex::new(None);

fn preview_due(file: i64, key: &str) -> bool {
    PREVIEW_DUE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|d| d.0 == file && d.1 == key)
}

fn preview_sent(file: i64, key: &str) {
    let mut due = PREVIEW_DUE.lock().unwrap_or_else(|e| e.into_inner());
    match due.as_mut().filter(|d| d.0 == file && d.1 == key) {
        Some(d) => d.2 += 1,
        None => *due = Some((file, key.to_string(), 1)),
    }
}

/// One preview of this result is in place, or it does not come.
fn preview_settled(file: i64, key: &str) {
    let mut due = PREVIEW_DUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = due.as_mut().filter(|d| d.0 == file && d.1 == key) {
        d.2 -= 1;
        if d.2 == 0 {
            *due = None;
        }
    }
}

/// The full resolution of this result that waits for its preview.
fn take_waiting_full(file: i64, key: &str) -> Option<rawdev::merged::Meta> {
    if preview_due(file, key) {
        return None;
    }
    let mut w = WAITING_FULL.lock().unwrap_or_else(|e| e.into_inner());
    // (one of another result is out of date)
    w.take().filter(|w| w.0 == file && w.1 == key).map(|w| w.2)
}

/// The hint after a merge was created: file and when it came.
static CREATED: Mutex<Option<(i64, f64)>> = Mutex::new(None);

/// How long the hint stays (seconds).
const HINT_SECS: f64 = 10.0;

/// A newly created merge is done: the hint "HDR erstellt · Rückgängig · Aufnahmen zeigen".
pub(crate) fn created_done(file: i64, now: f64) {
    *CREATED.lock().unwrap_or_else(|e| e.into_inner()) = Some((file, now));
}

/// The mark "HDR" or "FOKUS" on a picture of a merged photo (grid and filmstrip), at the bottom left of `r`.
pub(crate) fn paint_mark(p: &egui::Painter, r: egui::Rect, kind: Kind) {
    let g = p.layout_no_wrap(kind.mark().into(), egui::FontId::proportional(9.5), crate::lr::gray(0x16));
    let box_ = egui::Rect::from_min_size(r.left_bottom() + egui::vec2(4.0, -g.size().y - 6.0), g.size() + egui::vec2(8.0, 2.0));
    p.rect_filled(box_, 1.0, crate::lr::gray(0xd8));
    p.galley(box_.min + egui::vec2(4.0, 1.0), g, crate::lr::gray(0x16));
}

/// Test: a new session (nothing waiting to be swapped in, no hint, no message).
#[cfg(test)]
pub(crate) fn test_new_session() {
    READY.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *LAST_AUTO.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *WAITING_FULL.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *PREVIEW_DUE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *STARTED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *CREATED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    SHOW_GRID.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Test: documents being built or built and not swapped in yet.
#[cfg(test)]
pub(crate) fn test_waiting() -> usize {
    READY.lock().unwrap_or_else(|e| e.into_inner()).len() + BUILDING.load(std::sync::atomic::Ordering::SeqCst)
}

impl crate::App {
    /// The merged photo shown now: its index and merge facts.
    pub(crate) fn shown_merged(&self) -> Option<(usize, &rawdev::facts::Merged)> {
        let c = self.current.as_ref()?;
        let m = c.loaded.facts.as_ref()?.merged.as_ref()?;
        Some((c.index, m))
    }

    /// Test: the merged photo shown and its document (pixels compared with a fresh merge).
    #[cfg(test)]
    pub(crate) fn test_shown_merged_doc(&self) -> Option<(usize, std::sync::Arc<rawdev::RawDoc>)> {
        let c = self.current.as_ref()?;
        let doc = engine::docs::get(c.loaded.doc())?.foreign?;
        doc.merged.as_ref()?;
        Some((c.index, doc))
    }

    /// New pixels of a merged photo from its job (waiting in the engine): the engine builds the new document.
    pub(crate) fn merge_pixels(&mut self, file: i64, key: String, preview: bool, full: bool, meta: rawdev::merged::Meta) {
        // only the newest change counts
        let wanted = crate::hdr_ui::wanted(file).filter(|s| s.key == key);
        let shown = self.shown_merged().filter(|(_, m)| m.source.file == file).map(|(i, m)| (i, m.source.key != key || m.pending));
        let (Some(source), Some((index, other))) = (wanted, shown) else {
            rawdev::merged::discard_delivered(file, &key);
            return;
        };
        if !preview && (other || preview_due(file, &key)) {
            // the full resolution came before the preview of its result is in place: it follows that one. Also when
            // the photo shown is this result still standing in with its reference frame (a cached result hands over
            // preview and full resolution in one go): a document built from it would keep the reference's preview and
            // count as the merge
            if full {
                *WAITING_FULL.lock().unwrap_or_else(|e| e.into_inner()) = Some((file, key, meta));
            }
            return;
        }
        let Some(c) = self.current.as_ref() else { return };
        let (id, path) = (c.loaded.doc(), c.loaded.path.clone());
        let settings: Settings = self.entries[index].settings.clone();
        BUILDING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if preview && !full {
            preview_sent(file, &key);
        }
        self.worker.send(engine::jobs::Job::MergePixels { id, source, preview, full, meta, path, settings });
    }

    /// Answer of `Job::MergePixels` (`loaded: None`: nothing built – photo closed, pixels replaced, a crash).
    pub(crate) fn merge_built(&mut self, file: i64, key: String, loaded: Option<engine::docs::Loaded>, with_full: bool) {
        BUILDING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(loaded) = loaded {
            READY.lock().unwrap_or_else(|e| e.into_inner()).push(Ready { file, key, loaded, with_full });
        } else if !with_full {
            // (its pixels already went into the preview before this one)
            preview_settled(file, &key);
            if let Some(meta) = take_waiting_full(file, &key) {
                self.merge_pixels(file, key, false, true, meta);
            }
        }
    }

    /// Each frame: swap in a document built for the open merged photo; keep the merge of the open photo in memory;
    /// a merged photo that is not computed yet (it shows its reference) is computed now.
    pub(crate) fn merge_doc_step(&mut self, ctx: &egui::Context) {
        self.created_hint(ctx);
        if SHOW_GRID.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.to_grid();
        }
        // frames and base stay in memory only while the tool is open (released on leaving it or another photo); how
        // much, by the operating mode
        let tool_open = self.merge_tool_open();
        let live = self.shown_merged().filter(|_| tool_open).map(|(_, m)| m.source.file);
        rawdev::merged::set_memory_limit(if crate::perf_mode::tier_key() == "saving" { 512 << 20 } else { 2 << 30 });
        {
            static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);
            let l = live.unwrap_or(-1);
            if LAST.swap(l, std::sync::atomic::Ordering::Relaxed) != l {
                engine::log(&format!("hdr: frames and base kept for {l} (released before: {:.0} MB)", rawdev::merged::live_bytes() as f64 / 1e6));
            }
        }
        rawdev::merged::set_live(live);
        let ready: Vec<Ready> = std::mem::take(&mut *READY.lock().unwrap_or_else(|e| e.into_inner()));
        for r in ready {
            if !r.with_full {
                preview_settled(r.file, &r.key);
            }
            let still = crate::hdr_ui::wanted(r.file).is_some_and(|s| s.key == r.key) && self.shown_merged().is_some_and(|(_, m)| m.source.file == r.file);
            if !still {
                continue;
            }
            self.swap_loaded(r.loaded);
            if let Some(ms) = since_change(&r.key) {
                engine::log(&format!("hdr: {} in place {ms:.0} ms after the change", if r.with_full { "full resolution" } else { "preview" }));
            }
            if !r.with_full {
                if let Some(meta) = take_waiting_full(r.file, &r.key) {
                    self.merge_pixels(r.file, r.key, false, true, meta);
                }
            }
        }
        // the tool is open: the frames are read ahead, so the first change merges without reading the RAWs
        if let Some((_, m)) = self.shown_merged() {
            if tool_open && !m.pending {
                rawdev::merged::warm(&m.source);
            }
        }
        // The photo shown is not the result it should show and nothing is on its way: it is computed now. Either its
        // merge is not there yet (the reference stands in: cache gone, a new merge), or the document is an older one
        // (kept from before a change that was computed while another photo was shown) – then the result wanted is
        // put in its place (from the cache when it is there). Never a loop: a result that failed is not started again
        // by itself (the tool says why and offers "Neu berechnen"), and the same step is taken again after two seconds
        // at the earliest.
        if let Some((_, m)) = self.shown_merged() {
            let m = m.clone();
            let file = m.source.file;
            let idle = !crate::merge_jobs::running(file) && !crate::hdr_ui::job_alive(file) && !crate::hdr_ui::change_underway(file) && BUILDING.load(std::sync::atomic::Ordering::SeqCst) == 0 && READY.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
            let info = self.merge_info();
            // a result that failed for a missing source is tried again once every source is back
            if info.as_ref().is_some_and(|i| i.missing.is_empty()) && crate::hdr_ui::sources_back(file) {
                asked(file);
            }
            let stored = info.and_then(|i| i.stored_key);
            // the result wanted is there, but one of its source files is another one by now: it counts no longer, the
            // stored recipe does (computed again below; when that fails the tool says "Nicht aktuell")
            if idle && !m.pending && crate::hdr_ui::wanted(file).is_some_and(|w| w.key == m.source.key) && crate::hdr_paint::source_changed(&m.source) {
                crate::hdr_ui::unwant(file);
            }
            let target = match crate::hdr_ui::wanted(file) {
                Some(w) if w.key != m.source.key || m.pending => Some(w),
                Some(_) => None,
                // nothing is wanted (this session did not change the photo, or its last change ended without a result):
                // the stored recipe counts. A document of an older recipe follows it – unless the user cancelled that
                // result or it failed: then the tool says "Nicht aktuell" and offers "Neu berechnen".
                None if stored.as_ref().is_some_and(|k| *k == m.source.key) => m.pending.then(|| m.source.clone()),
                None if idle && stored.as_ref().is_some_and(|k| !crate::hdr_ui::stopped(file, k)) => self.current.as_ref().and_then(|c| rawdev::merged::lookup(&c.loaded.path)).filter(|s| s.unreadable.is_none()),
                None => None,
            };
            if let Some(src) = target.filter(|_| idle) {
                let step = (file, m.source.key.clone(), src.key.clone());
                // (the same step again only after a while: its pixels may have arrived while the photo was not shown –
                // a result that cannot be computed is remembered as failed and not tried at all)
                let again = LAST_AUTO.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|l| l.0 == step && crate::hdr_ui::clock::since(l.1) < std::time::Duration::from_secs(2));
                let possible = rawdev::merged::cached(&src.key) || src.missing().is_empty();
                if !again && possible && !crate::hdr_ui::stopped(file, &src.key) {
                    *LAST_AUTO.lock().unwrap_or_else(|e| e.into_inner()) = Some((step, crate::hdr_ui::clock::now()));
                    let name = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| e.name.clone()).unwrap_or_default();
                    crate::hdr_ui::run_update(src, name);
                }
            }
        }
    }

    /// The hint after a merge was created (bottom right, like the update card): "HDR erstellt", "Rückgängig",
    /// "Aufnahmen zeigen"; it goes after a few seconds.
    pub(crate) fn created_hint(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let Some((file, at)) = *CREATED.lock().unwrap_or_else(|e| e.into_inner()) else { return };
        if now - at > HINT_SECS || ctx.memory(|m| m.top_modal_layer()).is_some() {
            if now - at > HINT_SECS {
                *CREATED.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        let kind = self.lib.merge_kind_of(file);
        let mut undo = false;
        let mut sources = false;
        let mut close = false;
        egui::Area::new(egui::Id::new("hdr-created-hint")).order(egui::Order::Foreground).anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -self.message_bottom())).show(ctx, |ui| {
            egui::Frame::new().fill(crate::lr::ui_rgb(0x26, 0x26, 0x26)).stroke(egui::Stroke::new(1.0, crate::lr::gray(0x44))).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.label(egui::RichText::new(kind.created()).font(crate::lr::semibold(12.5)).color(crate::lr::gray(0xee)));
                    undo = ui.add(egui::Button::new(crate::tr("Rückgängig")).corner_radius(0.0)).clicked();
                    sources = ui.add(egui::Button::new(crate::tr("Aufnahmen zeigen")).corner_radius(0.0)).clicked();
                    let (xr, x) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                    crate::lr::paint_icon(ui.painter(), xr.shrink(3.0), crate::lr::Icon::X, if x.hovered() { crate::lr::TEXT_STRONG() } else { crate::lr::TEXT_DIM() });
                    crate::lr::hover_tip(ui, &x, crate::tr("Hinweis schließen"));
                    close = x.clicked();
                });
            });
        });
        if undo || sources || close {
            *CREATED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        if undo {
            let a = self.lib.undo_merge(file);
            self.library_actions(a);
        }
        if sources {
            let image = self.entries.iter().find(|e| e.file == file).map(|e| e.image);
            if let Some(image) = image {
                let mut a = Vec::new();
                self.lib.show_sources(image, &mut a);
                self.library_actions(a);
            }
        }
    }

    /// Put a new document of the open photo in place without opening it again: the picture, zoom and pan stay; the
    /// preview is rendered again, the sharp crop is kept on screen until its successor is there.
    fn swap_loaded(&mut self, loaded: engine::docs::Loaded) {
        let Some(c) = self.current.as_mut() else { return };
        if c.loaded.path != loaded.path {
            return;
        }
        c.loaded = loaded;
        // the sharp image of the old pixels stays below until the new one is rendered (same settings, see main.rs)
        if let Some(d) = c.detail.take() {
            c.detail_prev = Some(d);
        }
        c.detail_kept.clear();
        c.detail_grain = None;
        c.detail_hover = None;
        c.detail_left = None;
        c.clip_tex = None;
        // whatever was computed from the old document is not wanted any more (its results are discarded by origin)
        self.full_job = None;
        self.detail_pending = false;
        self.edit_generation.bump();
        self.panes.invalidate();
        self.display.clear();
        self.rendered_for = None;
        // the picture kept as "the development seen last" is of the old pixels (the same settings give another
        // picture now): the next render stores it anew
        self.developed_stored = None;
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;

    /// A focus stack sends two previews and then its full resolution: that one waits for both, whatever is swapped in
    /// first (otherwise the document with the full resolution kept the early preview).
    #[test]
    fn the_full_resolution_follows_the_last_preview() {
        let _app_lock = crate::ui_test::app_lock();
        test_new_session();
        let meta = rawdev::merged::Meta { summary: hdr::Summary { reference: 0, ev: vec![0.0], shift: vec![0.0], warnings: Vec::new() }, headroom: 1.0, algo: 1, pattern: [[0; 6]; 6], base: None, focus: None };
        preview_sent(5, "k");
        preview_sent(5, "k");
        *WAITING_FULL.lock().unwrap() = Some((5, "k".into(), meta));
        assert!(!preview_due(5, "other") && !preview_due(6, "k"));
        preview_settled(5, "k");
        assert!(preview_due(5, "k") && take_waiting_full(5, "k").is_none());
        preview_settled(5, "k");
        assert!(!preview_due(5, "k") && take_waiting_full(5, "k").is_some() && take_waiting_full(5, "k").is_none());
        // (one that comes twice does no harm)
        preview_settled(5, "k");
        test_new_session();
    }
    use std::sync::Arc;

    /// `Job::MergePixels` (the document of the open merged photo from the register, the pixels delivered to the
    /// engine) builds the same document as the former build in the interface's own thread
    /// (`with_merged` + `loaded_from_doc`): same preview pixels, size, merge facts; preview first, then the full
    /// resolution; pixels taken once (a second job finds nothing).
    #[test]
    fn merge_pixels_job_equals_former_build() {
        // Delivered merge pixels are process-wide and may share file IDs with a full-app test.
        let _app_lock = crate::ui_test::app_lock();
        let dir = sysdirs::temp_dir().join(format!("graineo-hdr-live-job-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let reference = dir.join("R0001.dng");
        crate::library_ui::library_hdr::stress::tiny_dng(&reference, 1.0, 0.01, 10, 1);
        let plain = rawdev::RawDoc::open(&reference, &|| true).unwrap().unwrap();
        let [w, h] = plain.full_size;
        let noise = raw::noise::NoiseModel { a: [1e-4; 3], b: [1e-6; 3] };
        let pv = |k: f32, w: usize, h: usize| hdr::Merged { px: (0..w * h).map(|i| [k * (i % 97) as f32 / 40.0, k * (i % 53) as f32 / 30.0, k * 0.4]).collect(), w, h, noise };
        let meta = rawdev::merged::Meta { summary: hdr::Summary { reference: 0, ev: vec![0.0, 2.0], shift: vec![0.0, 0.0], warnings: Vec::new() }, headroom: 4.0, algo: hdr::ALGO_VERSION, pattern: [[0; 6]; 6], base: None, focus: None };
        let src0 = rawdev::merged::MergedSource::new(77, vec![reference.clone(), reference.clone()], hdr::Settings::default(), "k0".into(), "b0".into());
        let (pw, ph) = (w / 4, h / 4);
        // the photo on screen: a merged document of an older result
        let doc = Arc::new(plain.with_merged(Some(&pv(1.0, pw, ph)), None, src0, meta.clone()));
        let id = engine::DocId::new();
        let _h = engine::docs::add(id, engine::docs::Entry { session: None, foreign: Some(doc.clone()), ..Default::default() });
        let s = Settings::default();
        let src1 = rawdev::merged::MergedSource::new(77, vec![reference.clone(), reference.clone()], hdr::Settings::default(), "k1".into(), "b1".into());
        let run = |preview: bool, full: bool| {
            let got = std::sync::Mutex::new(None);
            engine::jobs::run_inner(engine::jobs::Job::MergePixels { id, source: src1.clone(), preview, full, meta: meta.clone(), path: reference.clone(), settings: s.clone() }, &|r| {
                if let engine::jobs::JobResult::MergeBuilt { file: 77, key, loaded, with_full } = r {
                    assert_eq!((key.as_str(), with_full), ("k1", full));
                    *got.lock().unwrap() = Some(loaded.map(|l| *l));
                }
            });
            got.into_inner().unwrap().expect("an answer")
        };
        let same = |got: &engine::docs::Loaded, want: &engine::docs::Doc| {
            assert_eq!(got.full_size, want.full_size);
            let (registered, _) = engine::docs::previews(got.doc()).expect("registered");
            assert!(registered.developed.lin.data == want.previews.developed.lin.data, "preview pixels");
            assert_eq!(got.histograms, want.histograms);
            assert_eq!(got.facts, want.facts, "merge facts and the rest of the plain data");
            assert_eq!(got.facts.as_ref().and_then(|f| f.merged.as_ref()).map(|m| m.source.key.clone()), Some("k1".into()));
        };
        // preview
        let p1 = Arc::new(pv(2.0, pw, ph));
        rawdev::merged::deliver(77, "k1", Some(p1.clone()), None);
        let got = run(true, false).expect("built");
        let t = sysdirs::clock::Instant::now();
        let want = engine::raw_open::loaded_from_doc(doc.with_merged(Some(&p1), None, src1.clone(), meta.clone()), &reference, &s, &|| true, t, std::time::Duration::ZERO);
        same(&got, &want);
        assert!(run(true, false).is_none(), "the pixels are taken once");
        // full resolution, built from the document with the new preview
        let doc2 = engine::docs::get(got.doc()).and_then(|e| e.foreign).expect("document");
        let id2 = engine::DocId::new();
        let _h2 = engine::docs::add(id2, engine::docs::Entry { session: None, foreign: Some(doc2.clone()), ..Default::default() });
        let f1 = Arc::new(pv(2.0, w, h));
        rawdev::merged::deliver(77, "k1", None, Some(f1.clone()));
        let got = std::sync::Mutex::new(None);
        engine::jobs::run_inner(engine::jobs::Job::MergePixels { id: id2, source: src1.clone(), preview: false, full: true, meta: meta.clone(), path: reference.clone(), settings: s.clone() }, &|r| {
            if let engine::jobs::JobResult::MergeBuilt { loaded, .. } = r {
                *got.lock().unwrap() = loaded.map(|l| *l);
            }
        });
        let got = got.into_inner().unwrap().expect("built");
        let want = engine::raw_open::loaded_from_doc(doc2.with_merged(None, Some(&f1), src1.clone(), meta.clone()), &reference, &s, &|| true, t, std::time::Duration::ZERO);
        same(&got, &want);
        // the job and its answer are plain data apart from the opened photo (MergedSource, Meta serialisable)
        let back: rawdev::merged::MergedSource = serde_json::from_str(&serde_json::to_string(&src1).unwrap()).unwrap();
        assert_eq!(back, src1);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// A newer result of the same photo replaces what was left of an older one; discarding leaves nothing.
    #[test]
    fn delivered_pixels_follow_the_newest_result() {
        let _app_lock = crate::ui_test::app_lock();
        let noise = raw::noise::NoiseModel { a: [0.0; 3], b: [0.0; 3] };
        let m = || Arc::new(hdr::Merged { px: vec![[0.5; 3]; 4], w: 2, h: 2, noise });
        rawdev::merged::deliver(9001, "a", Some(m()), Some(m()));
        rawdev::merged::deliver(9001, "b", Some(m()), None);
        assert!(rawdev::merged::take_delivered(9001, "a", true, false).is_none(), "older result replaced");
        assert!(rawdev::merged::take_delivered(9001, "b", true, true).is_none(), "full resolution not there yet");
        assert!(rawdev::merged::take_delivered(9001, "b", true, false).is_some_and(|(p, f)| p.is_some() && f.is_none()));
        rawdev::merged::deliver(9001, "b", None, Some(m()));
        rawdev::merged::discard_delivered(9001, "b");
        assert!(rawdev::merged::take_delivered(9001, "b", false, true).is_none());
    }
}
