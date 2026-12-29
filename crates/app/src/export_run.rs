//! Running exports: an export request becomes an [`Order`] (photos, settings and names taken now), goes into the
//! queue ([`crate::export_queue`]) and runs when it is its turn: write test of the folder in the background
//! (`export_probe`), look-profile check (developed exports), the job, its progress, the result (activity, history,
//! "Danach"), then the next order.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use engine::jobs::{Job, EXPORT_CANCEL};

use crate::activity;
use crate::export_history::{Entry, Outcome};
use crate::export_queue::{now_secs, Order};
use crate::{export_probe, export_stamps, film_profiles_ui, menu, App};

impl App {
    /// Export the photos `indices` with the current settings: checked and queued; it starts at once when nothing else
    /// runs.
    pub(crate) fn export(&mut self, indices: Vec<usize>) {
        // "next to the original": the folder of the first photo is checked for writing; each photo's own folder is
        // checked again in the job (the planned names are absolute there)
        let beside = self.export_naming.beside;
        let dir = if beside { indices.first().and_then(|&i| self.entries.get(i)).and_then(|e| e.path.parent().map(PathBuf::from)) } else { self.export_dir.clone() };
        let Some(dir) = dir else { return };
        // never into an Apple Photos library or another program's package (checked again right before writing)
        if let Err(e) = library::write_target::check(&dir) {
            self.notes.fault(activity::Fault { title: crate::tr("Export fehlgeschlagen").into(), cause: menu::i18n::tr_msg(&e).into_owned(), subject: dir.display().to_string(), reveal: None, retry: None });
            if !beside {
                self.export_dir = None;
            }
            return;
        }
        self.export_watermark.flush();
        // a watermark whose text needs the capture time of a viewed folder: its file headers are read first, in the
        // background; `export_headers_poll` goes on
        if self.export_headers_first(&indices, &dir) {
            return;
        }
        self.export_go(indices, dir);
    }

    /// The rest of [`Self::export`]: pairs, the order, the queue.
    pub(crate) fn export_go(&mut self, indices: Vec<usize>, dir: PathBuf) {
        // RAW+JPEG pairs: the files chosen in the dialog (export_pairs.rs); entries added for that go again afterwards
        let keep = self.entries.len();
        let indices = self.export_pair_items(indices);
        let order = self.export_order(indices, dir);
        self.entries.truncate(keep);
        if let Some(order) = order {
            self.export_queue.push(order);
            self.export_start_next();
        }
    }

    /// The order for `indices` into `dir` with the current settings (`None`: nothing to write).
    fn export_order(&mut self, indices: Vec<usize>, dir: PathBuf) -> Option<Order> {
        self.save_current();
        let template = self.export_names_ui.chosen.clone();
        let label = template.clone().unwrap_or_else(|| self.export_settings_summary());
        let stamps: Vec<export_stamps::Stamped>;
        let (job, items, check_profiles) = if self.export_original {
            // the files unchanged: every reachable photo (also finished images and videos), with the stacked camera JPEG
            let written = self.export_written(&indices);
            let (mut names, named) = self.export_job_names(&written);
            // the originals never change: an existing copy counts as unchanged
            stamps = written
                .iter()
                .zip(named)
                .map(|(&i, (number, planned))| {
                    let (path, copy) = self.export_photo(i);
                    export_stamps::Stamped { path, copy, number, planned, ..Default::default() }
                })
                .collect();
            self.export_mark_unchanged(&mut names, &stamps, &dir);
            let items: Vec<(PathBuf, i64, Option<i64>)> = written
                .into_iter()
                .map(|i| {
                    let e = &self.entries[i];
                    (e.path.clone(), e.image, self.export_pair_companion(e.image))
                })
                .collect();
            let paths = items.iter().map(|(p, ..)| p.clone()).collect();
            (Job::ExportOriginal { items, dir: dir.clone(), sidecars: self.export_original_sidecars, names }, paths, false)
        } else {
            for &i in &indices {
                self.ensure_entry(i);
            }
            let written = self.export_written(&indices);
            let (mut names, named) = self.export_job_names(&written);
            let copies: Vec<String> = written.iter().map(|&i| self.export_photo(i).1).collect();
            // the development alone, before the output settings go into the copy (`export_changed.rs`)
            let dev: Vec<u64> = written.iter().map(|&i| crate::export_changed::development_fingerprint(&self.entries[i].settings)).collect();
            // the watermark (finished images): the font and image are read once, the text is filled per photo
            // the watermark: the font and image are read once (they were made on a helper thread: the order is only
            // given while they are there, `export_watermark_problem`), the text is filled per photo
            if let Some(problem) = self.export_watermark_problem() {
                let cause = match problem {
                    crate::export_watermark::Problem::Preparing => crate::tr("Wasserzeichen wird vorbereitet …"),
                    crate::export_watermark::Problem::NoImage => crate::tr("noch kein Bild gewählt"),
                    crate::export_watermark::Problem::ImageMissing => crate::tr("Bild nicht lesbar"),
                };
                self.export_note(cause);
                return None;
            }
            let wake = self.export_wake();
            let mark = (self.export_format.is_finished_image() && self.export_watermark.active()).then(|| (Arc::new(self.export_watermark.spec.clone()), self.export_watermark.assets(wake)));
            let items = written
                .into_iter()
                .map(|i| {
                    let mut st = self.entries[i].settings.clone();
                    // The size limit only applies to finished images (JPEG/TIFF), DNG stays at full resolution
                    st.output_size = (self.export_limit_size && self.export_format.is_finished_image()).then_some(self.export_size);
                    // "2× hochrechnen" (finished images): doubling excludes the size limit
                    st.output_upscale = self.export_upscale && self.export_format.is_finished_image();
                    if st.output_upscale {
                        st.output_size = None;
                    }
                    st.output_filter = self.export_resize;
                    st.output_sharpen = if self.export_format.is_finished_image() { self.export_sharpen } else { Default::default() };
                    st.output_watermark = mark.as_ref().map(|(spec, assets)| self.export_watermark_for(i, assets, spec));
                    engine::output::without_tone_eq_mask(&mut st);
                    (self.entries[i].path.clone(), st, self.entries[i].image, self.entries[i].meta.clone())
                })
                .collect::<Vec<_>>();
            let paths = items.iter().map(|(p, ..)| p.clone()).collect();
            // what makes the file: development and output settings ("overwrite if changed")
            let wm = if mark.is_some() { serde_json::to_string(&self.export_watermark.spec).unwrap_or_default() } else { String::new() };
            let output = format!("{:?}|{:?}|{:?}|{}|{:?}|{}|{wm}", self.export_format, self.export_engine, self.export_color_space, self.export_as_print, serde_json::to_string(&self.export_options).unwrap_or_default(), self.export_gain_map);
            let mut stamped = Vec::with_capacity(items.len());
            for (((p, st, image, _), dev), (copy, (number, planned))) in items.iter().zip(dev).zip(copies.into_iter().zip(named)) {
                // what the photo's file is made of besides the development: the output size, the filter, the output
                // sharpening and the doubling (not part of the stored settings), and the watermark text as it is
                // drawn into this photo (title and author come from the library and change without the photo changing)
                let made = export_stamps::made_of(st);
                let text = match &st.output_watermark {
                    Some(w) if watermark::text::has_authors(&w.text) => {
                        let (creator, copyright) = self.export_watermark_authors(*image, p);
                        watermark::text::fill_authors(&w.text, creator.as_deref(), copyright.as_deref())
                    }
                    Some(w) => w.text.clone(),
                    None => String::new(),
                };
                stamped.push(export_stamps::Stamped { path: p.clone(), state: export_stamps::fingerprint(&format!("{}|{output}|{made}|{text}", serde_json::to_string(st).unwrap_or_default())), dev, copy, number, planned, file: None });
            }
            stamps = stamped;
            self.export_mark_unchanged(&mut names, &stamps, &dir);
            let job = Job::Export { items, format: self.export_format, engine: self.export_engine, dir: dir.clone(), gain_map: self.export_gain_map, allow_missing_profiles: false, as_print: self.export_as_print, color_space: self.export_color_space, options: self.export_options.clone(), names };
            (job, paths, true)
        };
        let count = match &job {
            Job::Export { items, .. } => items.len(),
            Job::ExportOriginal { items, .. } => items.len(),
            _ => 0,
        };
        Some(Order { id: 0, label, template, count, dir, items, after: self.export_after.clone(), job: Some(job), check_profiles, stamps })
    }

    /// "Overwrite if changed": which of the photos are unchanged since their last export to this target.
    fn export_mark_unchanged(&mut self, names: &mut engine::export_names::JobNames, stamps: &[export_stamps::Stamped], dir: &std::path::Path) {
        if names.collision == engine::export_names::Collision::OverwriteIfChanged {
            let target = export_stamps::target(self.export_names_ui.chosen.as_deref(), dir);
            names.unchanged = self.export_history.index.unchanged(&target, stamps);
        }
    }

    /// Start the next waiting order unless one runs or the queue is paused: first the write test of its folder.
    pub(crate) fn export_start_next(&mut self) {
        if self.exporting {
            return;
        }
        let ctx = self.egui_ctx.clone();
        let Some(order) = self.export_queue.start_next() else { return };
        let dir = order.dir.clone();
        self.exporting = true;
        self.export_progress = (0, order.count);
        self.export_failures.clear();
        self.export_first_written = None;
        EXPORT_CANCEL.store(false, Ordering::SeqCst);
        self.export_status = crate::tr("Zielordner wird geprüft …").into();
        // writable? the message comes before the run, not as an error in the middle of it. The write test runs in
        // the background (a hanging network drive must not freeze the window); `poll_export_probe` goes on.
        self.export_probe = Some(export_probe::ExportProbe::start(&ctx, dir));
    }

    /// Once per frame: the write test of the running order is done -> its job goes on (or the order ends).
    pub(crate) fn poll_export_probe(&mut self) {
        self.export_headers_poll();
        let Some(p) = &self.export_probe else { return };
        if EXPORT_CANCEL.load(Ordering::SeqCst) {
            self.export_probe = None;
            self.export_order_ended(Outcome::Cancelled, 0, &[]);
            return;
        }
        match p.poll() {
            export_probe::Poll::Waiting => {}
            export_probe::Poll::Failed(e) => {
                let dir = p.dir.clone();
                self.export_probe = None;
                self.notes.fault(activity::Fault { title: crate::tr("Export fehlgeschlagen").into(), cause: menu::i18n::tr_msg(&e).into_owned(), subject: sysdirs::display_path(&dir), reveal: None, retry: None });
                if !self.export_naming.beside && self.export_dir.as_ref() == Some(&dir) {
                    self.export_dir = None;
                }
                self.export_order_ended(Outcome::Failed, 0, &[]);
            }
            export_probe::Poll::Ready => {
                self.export_probe = None;
                let Some(order) = self.export_queue.running_mut() else { return };
                let Some(job) = order.job.take() else { return };
                // photos with a pending bitmap mask get it first (raster_fill.rs), then the look-profile check
                self.export_masks_then(job);
            }
        }
    }

    /// The job of the running order after its masks: the look-profile check, or straight to the engine.
    pub(crate) fn export_dispatch(&mut self, job: Job) {
        let Some(order) = self.export_queue.running() else { return };
        if order.check_profiles {
            self.export_status = crate::tr("Look-Profile werden geprüft …").into();
            self.profile_export = Some(film_profiles_ui::ExportCheck::new(&self.egui_ctx, job));
        } else {
            self.export_status = crate::tr("Export startet …").into();
            self.worker.send(job);
        }
    }

    /// The masks of a photo of the running order could not be computed (the computation panicked): the order fails
    /// with that photo instead of exporting it without its local corrections.
    pub(crate) fn export_masks_failed(&mut self, path: PathBuf) {
        self.notes.fault(activity::Fault { title: crate::tr("Export fehlgeschlagen").into(), cause: crate::tr("Masken konnten nicht berechnet werden").into(), subject: sysdirs::display_path(&path), reveal: None, retry: None });
        let failed = [path];
        self.export_order_ended(Outcome::Failed, failed.len(), &failed);
    }

    /// The running order was cancelled before its job went to the engine.
    pub(crate) fn export_order_cancelled(&mut self) {
        self.export_order_ended(Outcome::Cancelled, 0, &[]);
    }

    /// Once per frame: the look-profile check of the running order.
    pub(crate) fn poll_export_profiles(&mut self, ctx: &egui::Context) {
        let Some(export) = &mut self.profile_export else { return };
        match export.step(ctx) {
            film_profiles_ui::ExportStep::Waiting => {}
            film_profiles_ui::ExportStep::Aborted => {
                self.profile_export = None;
                self.export_order_ended(Outcome::Cancelled, 0, &[]);
            }
            film_profiles_ui::ExportStep::Done(job) => {
                self.profile_export = None;
                self.export_status = crate::tr("Export startet …").into();
                self.worker.send(job);
            }
        }
    }

    /// A progress message of the running export (`JobResult::ExportProgress`, `message` already shown text).
    pub(crate) fn export_progress_step(&mut self, ctx: &egui::Context, done: usize, total: usize, message: String, failed: Option<PathBuf>, written: Option<PathBuf>) {
        self.export_progress = (done, total);
        self.export_status = format!("{done}/{total} {message}");
        if let Some(p) = failed {
            self.export_failures.push((Some(p).filter(|p| !p.as_os_str().is_empty()), message.clone()));
        }
        // `done` counts the photos in their order: the file belongs to that photo
        if let (Some(file), Some(stamp)) = (&written, self.export_queue.running_mut().and_then(|o| o.stamps.get_mut(done.wrapping_sub(1)))) {
            stamp.file = Some(file.clone());
        }
        self.export_note_written(written);
        if done != total || !self.exporting {
            return;
        }
        // result in the activity: a short success, or an error that stays until closed
        let failures = std::mem::take(&mut self.export_failures);
        let photos = |n: usize| if n == 1 { crate::tr("1 Foto").to_string() } else { crate::trf!("{n} Fotos", n = n) };
        let cancelled = EXPORT_CANCEL.load(Ordering::SeqCst);
        let succeeded = !cancelled && failures.is_empty();
        let dir = self.export_queue.running().map(|o| o.dir.clone());
        let outcome;
        if cancelled {
            outcome = Outcome::Cancelled;
            self.notes.complete(engine::text!("Export {a}", a = engine::text::Text::message(message)), ctx.input(|i| i.time), None);
        } else if failures.is_empty() {
            outcome = Outcome::Done;
            let target = dir.clone().map(crate::activity_done::Target::Directory);
            self.notes.complete(engine::text!("Export fertig · {a}", a = if total == 1 { engine::text::Text::of("1 Foto") } else { engine::text!("{n} Fotos", n = total) }), ctx.input(|i| i.time), target);
            // photos whose pending bitmap mask could not be computed went out without it (raster_fill.rs)
            let without = crate::raster_fill::take_without_mask();
            if without > 0 {
                let text = if without == 1 { engine::text::Text::of("1 Foto ohne Maske exportiert") } else { engine::text!("{n} Fotos ohne Maske exportiert", n = without) };
                self.notes.complete(text, ctx.input(|i| i.time), None);
            }
        } else {
            let all = failures.iter().any(|(p, _)| p.is_none()) || failures.len() >= total;
            outcome = if all { Outcome::Failed } else { Outcome::Partly };
            let title = if all { crate::tr("Export fehlgeschlagen").to_string() } else { crate::trf!("Export: {a} von {b} fehlgeschlagen", a = failures.len(), b = total) };
            let retry: Vec<PathBuf> = if all { self.export_queue.running().map(|o| o.items.clone()).unwrap_or_default() } else { failures.iter().filter_map(|(p, _)| p.clone()).collect() };
            // the usual cause in one plain sentence, otherwise the first message
            let denied = failures.iter().any(|(_, m)| m.contains("os error 13") || m.contains("os error 30") || m.contains("Permission denied"));
            let cause = if denied {
                crate::tr("Keine Schreibrechte im Zielordner.").to_string()
            } else if failures.len() > 1 {
                crate::trf!("{c} (und {n} weitere)", c = failures[0].1, n = failures.len() - 1)
            } else {
                failures[0].1.clone()
            };
            self.notes.fault(activity::Fault {
                title,
                cause,
                subject: dir.as_ref().map(|d| crate::trf!("{a} · Ziel: {d}", a = photos(failures.len()), d = d.display())).unwrap_or_default(),
                // no waiting for the drive here: a folder known to be gone is not offered
                reveal: dir.filter(|d| crate::path_check::peek(d, crate::path_check::Kind::Dir) != Some(false)),
                retry: (!retry.is_empty()).then_some(activity::Retry::Export(retry)),
            });
        }
        if let Some(order) = self.export_queue.running() {
            let (after, dir) = (order.after.clone(), order.dir.clone());
            self.export_after_finished(ctx, &after, &dir, succeeded);
        }
        let failed_paths: Vec<PathBuf> = failures.iter().filter_map(|(p, _)| p.clone()).collect();
        self.export_order_ended(outcome, failures.len(), &failed_paths);
    }

    /// The running order ended: into the history, then the next one.
    fn export_order_ended(&mut self, outcome: Outcome, failed: usize, failed_paths: &[PathBuf]) {
        self.exporting = false;
        if outcome == Outcome::Cancelled {
            self.export_status = "Abgebrochen".into();
        }
        if let Some(order) = self.export_queue.finish() {
            // one moment for the history and the index: the history finds the photos of an export by it
            let at = now_secs();
            self.export_history.index.claim(&order.stamps);
            // a failed photo gets no new stamp: an older file of it may still be there, and with the new stamp it would
            // count as up to date ("overwrite if changed") and stay as it is
            let written = export_stamps::without_failed(&order.stamps, failed_paths);
            if matches!(outcome, Outcome::Done | Outcome::Partly) {
                let target = export_stamps::target(order.template.as_deref(), &order.dir);
                self.export_history.index.record(&target, &written, at, &order.label);
            }
            let photos: Vec<std::path::PathBuf> = if matches!(outcome, Outcome::Done | Outcome::Partly) {
                written.iter().take(crate::export_history::PHOTOS_LIMIT).map(|s| s.path.clone()).collect()
            } else {
                Vec::new()
            };
            self.export_history.add(Entry { at, label: order.label, template: order.template, count: order.count, failed, outcome, dir: order.dir, photos });
        }
        self.export_start_next();
    }

    /// "Abbrechen" of a waiting or the running order (fach Export, activity). Waiting ones simply leave the queue.
    pub(crate) fn export_cancel(&mut self, id: Option<u64>) {
        match id {
            Some(id) if self.export_queue.running().map(|o| o.id) != Some(id) => {
                self.export_queue.remove(id);
            }
            // the running one stops before its next photo (also while paused: the hold ends with the cancel); a
            // paused queue stays paused, the next order waits for "Fortsetzen"
            _ => EXPORT_CANCEL.store(true, Ordering::SeqCst),
        }
    }
}

impl App {
    /// Quitting while exports run or wait (`quit::hold_for_export`): true while the close is held this frame;
    /// "Abbrechen und beenden" stops the running order and empties the queue (the history notes the cancel).
    pub(crate) fn export_quit_held(&mut self, ctx: &egui::Context) -> bool {
        let running = (!self.export_queue.is_idle()).then(|| crate::quit::ExportRunning {
            progress: self.export_queue.running().map(|_| self.export_progress),
            waiting: self.export_queue.waiting_len(),
        });
        match crate::quit::hold_for_export(ctx, running) {
            crate::quit::ExportQuit::Pass => false,
            crate::quit::ExportQuit::Held => true,
            crate::quit::ExportQuit::CancelAndQuit => {
                // the waiting ones go into the history as cancelled (the running one notes itself when it stops)
                let now = now_secs();
                let waiting: Vec<Entry> = self.export_queue.waiting().map(|o| Entry { at: now, label: o.label.clone(), template: o.template.clone(), count: o.count, failed: 0, outcome: Outcome::Cancelled, dir: o.dir.clone(), photos: Vec::new() }).collect();
                for e in waiting {
                    self.export_history.add(e);
                }
                self.export_queue.cancel_all();
                true
            }
        }
    }

    /// The export's row in the activity: the running order (or a paused queue) with its progress, how many wait.
    pub(crate) fn export_task(&self) -> Option<activity::Task> {
        use crate::activity_row::Row;
        let waiting = self.export_queue.waiting_len();
        let paused = self.export_queue.paused();
        let (mut row, text) = if self.exporting && self.export_queue.running().is_some() {
            let (done, total) = self.export_progress;
            (Row::new(crate::tr("Export")).of(done, total), crate::trf!("Export: {a}", a = menu::i18n::tr_msg(&self.export_status)))
        } else if paused && waiting > 0 {
            (Row::new(crate::tr("Export")), crate::tr("Export pausiert").to_string())
        } else {
            return None;
        };
        let mut tip = Vec::new();
        if let Some(o) = self.export_queue.running() {
            tip.push(o.label.clone());
        }
        if waiting > 0 {
            tip.push(crate::trf!("{n} in der Warteschlange", n = waiting));
        }
        if !tip.is_empty() {
            row = row.tip(tip.join(" · "));
        }
        if paused {
            row = row.paused();
        }
        let mut task = activity::Task::new(activity::Rank::Export, text);
        task.row = Some(row);
        Some(task)
    }
}
