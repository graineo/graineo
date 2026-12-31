//! "Beste Fotos": the photos of a scope (selection, filtered view, folder, collection) sorted by their aesthetic
//! value (`library::aesthetic`), shown in the normal grid as a special source (chip with ×, Esc leaves).
//!
//! - Entry: the button in the filter bar, the context menus of folder, collection and selection, and dropping photos,
//!   a folder or a collection of the library on the row "Beste Fotos" of the left panel. Only photos of the library
//!   (a viewed folder has no values).
//! - Values that are there show at once. A window with count and time comes only when vectors must be computed
//!   for some seconds (one gold button "Bewerten"); a short run starts directly. Progress and cancelling in the chip
//!   row; values computed so far stay.
//! - Own line under the quick filters (scorer names never shortened): scorer quick choice (personal | improved-aesthetic | TOPIQ; only for this view, the
//!   default stays), "Alle | Top 20 | Top 50 | Uneinig", switch "je Serie" (highest value per series). The threshold lives in the
//!   column filter "Ästhetik", which shows the quick choice's ranks while the view is open (the settings' scorer
//!   elsewhere). "Uneinig" sorts by the spread of the ranks of all scorers (`aesthetic::disagreement`, only photos with
//!   at least two values) and shows each scorer's rank as a small bar on the tile. A scorer whose module is missing asks to load it (`module_ask`) and goes on when it is there.
//! - Test aid `GRAINEO_AESTHETIC_TEST="start@<s>;go@<s>;scorer=personal|improved|topiq;top=20|50|disagree;series=1;learn@<s>;fix@<s>;choice=<key>;band=<name>"`
//!   (with `GRAINEO_DATA_DIR`): "Beste Fotos" on the view shown, "Bewerten" in the window, quick choice of the
//!   scorer, preset segment and switch, "Neu lernen", the fix button of the view's line, the choice of the column
//!   "Ästhetik" outside the view (`personal|improved|topiq|any|all`), a band of that column (e.g. `75–89`).
//! - Outside the view: the column "Ästhetik" filters by a choice (one scorer, "mindestens einer", "alle";
//!   `aesthetic::choice`), the sort order "Ästhetik" sorts by it, and the tile shows the value while either is on.
//!
//! - Reading the values, deciding what a run would do (`aesthetic::job::estimate`) and the ranks of all scorers happen
//!   on a thread of their own ([`Pending`]): a library of 40 000 photos and more never stalls a frame (a tester's
//!   library of 41 692 photos hung for minutes on the click). Meanwhile the empty grid says "Werte werden gelesen …".
//!
//! Submodule of `library_ui` (accesses its fields).

use super::*;
use library::aesthetic::{self as aes, choice::Choice, disagreement::AllRanks, job::Estimate, store::Ranks, ScorerKind, Unavailable};

/// Owner of the module question of "Beste Fotos" (`module_ask`).
const MODULE_OWNER: &str = "best-photos";

/// How many photos the result shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Top {
    #[default]
    All,
    N20,
    N50,
    /// where the scorers disagree most (spread of their ranks)
    Disagree,
}

impl Top {
    fn limit(self) -> Option<usize> {
        match self {
            Top::All => None,
            Top::N20 => Some(20),
            Top::N50 => Some(50),
            Top::Disagree => None,
        }
    }
}

/// Work of the view on a thread of its own; its result is taken in a later frame ([`Pending::take`]).
struct Pending<T> {
    slot: Arc<Mutex<Option<Option<T>>>>,
}

impl<T: Send + 'static> Pending<T> {
    /// Run `f` on the library at `path` (opened read-only on that thread).
    fn start(path: PathBuf, f: impl FnOnce(&Db) -> T + Send + 'static) -> Pending<T> {
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        sysdirs::thread::spawn(move || {
            pools::platform::set_priority(pools::platform::Priority::Utility);
            let t = sysdirs::clock::Instant::now();
            let r = Db::read_only(&path).ok().map(|db| f(&db));
            let ms = t.elapsed().as_millis();
            if ms >= 200 {
                engine::log(&format!("aesthetic: reading for the best photos view took {ms} ms (off the UI thread)"));
            }
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        });
        Pending { slot }
    }

    /// `None`: still running; `Some(None)`: the library could not be read.
    fn take(&self) -> Option<Option<T>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// What a check read: the estimate for the scope (`None`: only the ranks were asked for) and the ranks of the scorer.
struct Checked {
    estimate: Option<Estimate>,
    ranks: Ranks,
    /// `aesthetic::round` when the reading started
    round: u64,
}

/// A running foreground scoring.
struct BestRun {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<(usize, usize)>>,
    done: Arc<AtomicBool>,
    completed: Arc<Mutex<Option<usize>>>,
}

#[derive(Default)]
pub(super) struct BestView {
    /// files of the scope
    pub(super) scope: HashSet<i64>,
    scope_name: String,
    /// scorer of this view (the quick choice; does not change the default)
    kind: Option<ScorerKind>,
    ranks: Option<Ranks>,
    ranks_round: u64,
    /// estimate and ranks being read ([`LibraryView::best_check`], [`LibraryView::best_reload_ranks`])
    check: Option<Pending<Checked>>,
    pub(super) top: Top,
    pub(super) per_series: bool,
    ask: Option<Estimate>,
    run: Option<BestRun>,
    unavailable: Option<Unavailable>,
    /// waiting for the grid of a chosen folder/collection before taking its photos
    pending: bool,
    test: Option<TestPlan>,
    /// row "Beste Fotos" in the left panel as drawn last (Finder drops)
    row_rect: Option<egui::Rect>,
    /// choice the rows' ranks were last filled for
    rows_choice: Option<Choice>,
    /// aesthetic choice of the column filter, the sort order and the tile value outside "Beste Fotos" (`None`: the
    /// scorer in use)
    pub(super) choice: Option<Choice>,
    /// ranks of all scorers ("Uneinig", the bars of the Info panel, the rows), the round they were read at, when, and
    /// a count that changes with every new reading (the rows follow it)
    all: Option<AllRanks>,
    all_round: u64,
    all_at: Option<sysdirs::clock::Instant>,
    all_gen: u64,
    all_job: Option<Pending<(AllRanks, u64)>>,
    /// reading of `all` the rows were filled from last
    rows_gen: u64,
    /// of the photos in the view (last ordering): with a value of the view's scorer, with two or more values ("Uneinig"),
    /// in a series ("je Serie")
    shown_scored: usize,
    shown_disagree: usize,
    shown_series: bool,
}

/// What the line of the view offers when its result is empty or worthless: the reason and one fix.
#[derive(Clone, Debug, PartialEq)]
enum Fix {
    /// use this scorer for the view
    Use(ScorerKind),
    /// check again (asks to load a missing module, or to score the photos)
    Check,
}

/// Steps of `GRAINEO_AESTHETIC_TEST`.
struct TestPlan {
    start: Option<f64>,
    go: Option<f64>,
    learn: Option<f64>,
    /// press the fix of the view's line (as a click)
    fix: Option<f64>,
    /// band of the column "Ästhetik" to select once its filters are there
    band: Option<String>,
    since: sysdirs::clock::Instant,
}

impl LibraryView {
    /// Scorer of the view: the quick choice, else the one in use (settings or automatic).
    fn best_kind(&self) -> ScorerKind {
        self.best.kind.unwrap_or_else(|| self.db.as_ref().map_or(ScorerKind::Improved, aes::chosen))
    }

    /// "Beste Fotos" for the view shown (`None`) or for a folder/collection (its photos once its grid is built).
    pub(super) fn best_request(&mut self, source: Option<Source>) {
        match source {
            Some(q) => {
                self.leave_special_source();
                self.set_source(q);
                self.selection.clear();
                self.refilter = true;
                self.best.pending = true;
            }
            // photos of a viewed folder have no library entry (view_folder_guard.rs): the scope would be empty
            None if matches!(self.source, Source::Browse(_)) => {}
            None => {
                let files = self.best_scope_from_view();
                let name = self.best_scope_name();
                self.best_start(files, name);
            }
        }
    }

    /// Files of the scope: the selection if more than one photo is selected, else the filtered view. Only photos of
    /// the library.
    fn best_scope_from_view(&self) -> HashSet<i64> {
        let rows: Vec<&Row> = if self.selection.len() > 1 {
            self.selection.iter().filter_map(|b| self.index.get(b)).map(|&i| &self.rows[i]).collect()
        } else {
            self.visible.iter().map(|&i| &self.rows[i]).collect()
        };
        rows.into_iter().filter(|z| z.folder != VIEW_FOLDER && z.file > 0).map(|z| z.file).collect()
    }

    /// Name of the scope for the chip.
    pub(super) fn best_scope_label(&self) -> String {
        self.best.scope_name.clone()
    }

    fn best_scope_name(&self) -> String {
        if self.selection.len() > 1 {
            crate::trf!("Auswahl · {n} Fotos", n = thousands(self.selection.len()))
        } else {
            self.source_name()
        }
    }

    /// Open the view for these files: values that are there at once, missing ones after asking or directly.
    fn best_start(&mut self, files: HashSet<i64>, name: String) {
        self.enter_special_source();
        self.best.scope = files;
        self.best.scope_name = name;
        self.best.ranks = None;
        self.best.ask = None;
        self.best.unavailable = None;
        self.source = Source::Best;
        self.source_ids = None;
        self.loupe = false;
        self.refilter = true;
        // the best photos are at the top: start there, not at the active photo somewhere in the middle
        self.to_active = false;
        self.active_settle = 0;
        self.grid_top = true;
        self.grid_back_y = None;
        self.grid_anchor = None;
        self.best_check();
    }

    /// Estimate for the scope and the chosen scorer, read on a thread of its own; [`Self::best_checked`] then asks,
    /// runs or just shows.
    fn best_check(&mut self) {
        let Some(path) = self.db.as_ref().map(|d| d.path.clone()) else { return };
        let files: Vec<i64> = self.best.scope.iter().copied().collect();
        let kind = self.best_kind();
        let round = aes::round();
        self.best.check = Some(Pending::start(path, move |db| Checked { estimate: Some(library::aesthetic::job::estimate(db, kind, &files)), ranks: Ranks::load(db, &kind.scorer_id(db)), round }));
    }

    /// The check is read: the values that are there show; a missing module or learning is asked for, a longer run
    /// asked first, a short one started.
    fn best_checked(&mut self, c: Checked) {
        self.best.ranks = Some(c.ranks);
        self.best.ranks_round = c.round;
        self.refilter = true;
        let Some(e) = c.estimate else { return };
        self.best.unavailable = e.unavailable.clone();
        if e.unavailable == Some(Unavailable::NotLearned) {
            // enough ratings, only not learned yet: learn now (well under a second to a few seconds), then go on
            crate::prefs_aesthetic::learn_now();
        }
        if e.unavailable == Some(Unavailable::ModuleMissing) {
            // the module question; when it is loaded the view goes on by itself (`best_dialogs`)
            crate::module_ask::ask(MODULE_OWNER, "Beste Fotos", crate::module_ask::missing(self.best_kind().modules()));
        }
        if e.unavailable.is_some() {
            return;
        }
        if e.worth_asking() {
            self.best.ask = Some(e);
        } else if e.scored < e.total && !(e.model_missing && e.scored + e.vectors_missing >= e.total) {
            self.best_run();
        }
    }

    /// Read the ranks of the view's scorer anew (on a thread of its own; a running check brings them anyway).
    fn best_reload_ranks(&mut self) {
        if self.best.check.is_some() {
            return;
        }
        let Some(path) = self.db.as_ref().map(|d| d.path.clone()) else { return };
        let kind = self.best_kind();
        let round = aes::round();
        self.best.check = Some(Pending::start(path, move |db| Checked { estimate: None, ranks: Ranks::load(db, &kind.scorer_id(db)), round }));
    }

    /// Is the view reading its values right now (the empty grid says so)?
    pub(super) fn best_reading(&self) -> bool {
        self.best.check.is_some() || (self.best.top == Top::Disagree && self.best.all.is_none() && self.best.all_job.is_some())
    }

    /// Score the scope now (foreground thread, the background vector round waits meanwhile).
    fn best_run(&mut self) {
        if self.best.run.is_some() {
            return;
        }
        let run = BestRun { cancel: Arc::new(AtomicBool::new(false)), progress: Arc::new(Mutex::new((0, 0))), done: Arc::new(AtomicBool::new(false)), completed: Arc::new(Mutex::new(None)) };
        let (cancel, progress, done, completed) = (run.cancel.clone(), run.progress.clone(), run.done.clone(), run.completed.clone());
        let files: Vec<i64> = self.best.scope.iter().copied().collect();
        let kind = self.best_kind();
        sysdirs::thread::spawn(move || {
            pools::platform::set_priority(pools::platform::Priority::Utility);
            let _job = library::conn::as_job();
            if let Ok(db) = Db::standard() {
                let r = library::aesthetic::job::run(&db, kind, &files, &cancel, &|p| *progress.lock().unwrap_or_else(|e| e.into_inner()) = (p.done, p.total));
                match r {
                    Ok(n) => {
                        if !cancel.load(Ordering::Relaxed) { *completed.lock().unwrap_or_else(|e| e.into_inner()) = Some(n); }
                        engine::log(&format!("aesthetic: {n} values for the best photos view"));
                    }
                    Err(e) => engine::log(&format!("aesthetic: {e}")),
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        self.best.run = Some(run);
    }

    /// Per frame: a chosen folder's grid is there, a run ended, new values arrived, test steps.
    pub(super) fn best_poll(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        self.best_test_steps();
        if self.best.pending && !self.refilter {
            self.best.pending = false;
            let files = self.best_scope_from_view();
            let name = self.source_name();
            self.best_start(files, name);
        }
        self.refresh_row_ranks();
        if self.best.all_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(r) = &self.best.run {
            if r.done.load(Ordering::Relaxed) {
                let completed = r.completed.lock().unwrap_or_else(|e| e.into_inner()).take();
                self.best.run = None;
                if let Some(n) = completed {
                    actions.push(Action::ActivityDone { text: engine::text!("Bewertung abgeschlossen · {a}", a = crate::activity_done::count(n, "Foto", "Fotos")), target: None });
                }
                if self.source == Source::Best {
                    self.best_reload_ranks();
                    self.refilter = true;
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if self.source != Source::Best {
            return;
        }
        if let Some(p) = &self.best.check {
            match p.take() {
                None => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Some(r) => {
                    self.best.check = None;
                    match r {
                        Some(c) => self.best_checked(c),
                        None => engine::log("aesthetic: the library could not be read for the best photos view"),
                    }
                }
            }
        }
        if self.best.unavailable.is_some() && crate::prefs_aesthetic::learning() {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        if self.best.ranks_round != aes::round() && self.best.run.is_none() && self.best.check.is_none() {
            if self.best.unavailable.is_some() {
                // learned meanwhile: the values that are there, missing ones computed
                self.best_check();
            } else {
                self.best_reload_ranks();
            }
            self.refilter = true;
        }
    }

    /// Aesthetic choice of the column "Ästhetik", the sort order, the tile value and the search `aesthetic:`: in "Beste
    /// Fotos" the quick choice of the view (so the column filters by the values the view sorts by), elsewhere the
    /// choice of the column (default: the scorer in use).
    pub(super) fn aesthetic_choice(&self) -> Choice {
        if self.source == Source::Best {
            Choice::Scorer(self.best_kind())
        } else {
            self.best.choice.unwrap_or_else(|| Choice::Scorer(self.best_kind_default()))
        }
    }

    /// Choices the column "Ästhetik" offers: in "Beste Fotos" the scorers of its quick choice, elsewhere also "mindestens
    /// einer" and "alle"; TOPIQ only while its module is there or it is chosen.
    pub(super) fn aesthetic_offered(&self) -> Vec<Choice> {
        let cur = self.aesthetic_choice();
        library::aesthetic::choice::CHOICES
            .into_iter()
            .filter(|c| self.source != Source::Best || matches!(c, Choice::Scorer(_)))
            .filter(|c| *c != Choice::Scorer(ScorerKind::Topiq) || *c == cur || crate::module_ask::missing(ScorerKind::Topiq.modules()).is_empty())
            .collect()
    }

    /// Value of the photo on its tile outside "Beste Fotos": while the grid is sorted or filtered by aesthetic value.
    pub(super) fn aesthetic_tile_value(&self, ui: &egui::Ui, p: &egui::Painter, photo: egui::Rect, z: &Row) {
        let wanted = self.sort_shown() == SortOrder::Aesthetic || self.facets.as_ref().is_some_and(|f| f.aesthetic_active());
        let Some(rank) = z.aesthetic.filter(|_| wanted) else { return };
        let r = paint_badge(p, photo, &rank.to_string(), false);
        let resp = ui.interact(r, egui::Id::new(("aesthetic-value", z.file)), egui::Sense::hover());
        lr::hover_tip(ui, &resp, &crate::trf!("Ästhetik {a} von 100 · {c}", a = rank, c = crate::tr(self.aesthetic_choice().title())));
    }

    /// The scorer in use (settings or automatic).
    fn best_kind_default(&self) -> ScorerKind {
        self.db.as_ref().map_or(ScorerKind::Improved, aes::chosen)
    }

    /// Choose the aesthetic choice in the column "Ästhetik" (in "Beste Fotos" its quick choice).
    pub(super) fn set_aesthetic_choice(&mut self, c: Choice) {
        match (self.source == Source::Best, c) {
            (true, Choice::Scorer(k)) => {
                self.best.kind = Some(k);
                self.best_check();
            }
            (true, _) => {}
            (false, c) => self.best.choice = (c != Choice::Scorer(self.best_kind_default())).then_some(c),
        }
        self.refilter = true;
    }

    /// New values (background, learning, a run) or another choice for the column: the ranks into the rows (column
    /// "Ästhetik", sort order, search `aesthetic:`); new values at most every 5 s (read on a thread of their own,
    /// [`Self::all_ranks`]), another choice at once with the values there.
    fn refresh_row_ranks(&mut self) {
        if self.db.is_none() {
            return;
        }
        self.all_ranks();
        let choice = self.aesthetic_choice();
        if self.best.rows_choice == Some(choice) && self.best.rows_gen == self.best.all_gen {
            return;
        }
        let Some(all) = self.best.all.take() else { return };
        let t = sysdirs::clock::Instant::now();
        for z in std::sync::Arc::make_mut(&mut self.rows).iter_mut() {
            z.aesthetic_ranks = all.photo(z.file);
            z.aesthetic = z.aesthetic_ranks.get(choice);
        }
        self.best.all = Some(all);
        self.best.rows_choice = Some(choice);
        self.best.rows_gen = self.best.all_gen;
        let ms = t.elapsed().as_millis();
        if ms >= 20 {
            engine::log(&format!("aesthetic: ranks into {} rows took {ms} ms", self.rows.len()));
        }
        // the column filters are built from the rows: build them anew with the selection kept
        if let Some(g) = self.take_facets_state() {
            if let Some(path) = self.db.as_ref().map(|d| d.path.clone()) {
                self.start_facets(g, library_facets_job::Assignments::FromDb(path));
            }
        }
        self.refilter = true;
    }

    /// Ranks of all scorers as read last; read anew on a thread of its own when values changed (at most every 5 s).
    /// `None` until the first reading is there.
    pub(super) fn all_ranks(&mut self) -> Option<&AllRanks> {
        if let Some(r) = self.best.all_job.as_ref().and_then(|p| p.take()) {
            self.best.all_job = None;
            // a library that cannot be read counts as read (empty): no new attempt every frame
            let (all, round) = r.unwrap_or_else(|| (AllRanks::default(), aes::round()));
            self.best.all = Some(all);
            self.best.all_round = round;
            self.best.all_at = Some(sysdirs::clock::Instant::now());
            self.best.all_gen += 1;
            if self.source == Source::Best {
                self.refilter = true;
            }
        }
        let round = aes::round();
        let stale = self.best.all.is_none() || (self.best.all_round != round && self.best.all_at.is_none_or(|t| t.elapsed().as_secs() >= 5));
        if stale && self.best.all_job.is_none() {
            if let Some(path) = self.db.as_ref().map(|d| d.path.clone()) {
                self.best.all_job = Some(Pending::start(path, move |db| (AllRanks::load(db), round)));
            }
        }
        self.best.all.as_ref()
    }

    /// Info panel, section "Bewertung": one bar per scorer (rank 0–100) for the photo shown; only when the library has
    /// aesthetic values at all (the section keeps its height from photo to photo, a missing value is an empty bar).
    pub(super) fn aesthetic_bars(&mut self, ui: &mut egui::Ui, file: i64) {
        let Some(all) = self.all_ranks().filter(|a| a.any()) else { return };
        let of = all.of(file);
        // nothing to reset: the values are computed, not set
        lr::subheading(ui, crate::tr("Ästhetik"));
        for (kind, rank, raw) in &of {
            let row = ui.horizontal(|ui| {
                lr::field_label(ui, crate::tr(kind.title()));
                let w = (ui.available_width() - 34.0).max(20.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(w, 14.0), egui::Sense::hover());
                let track = egui::Rect::from_center_size(r.center(), egui::vec2(r.width(), 4.0));
                ui.painter().rect_filled(track, 0.0, lr::RULE());
                if let Some(v) = rank {
                    ui.painter().rect_filled(egui::Rect::from_min_size(track.min, egui::vec2((track.width() * *v as f32 / 100.0).max(1.0), 4.0)), 0.0, lr::TEXT());
                }
                let t = rank.map_or("–".to_string(), |v| v.to_string());
                ui.add_sized(egui::vec2(26.0, 14.0), egui::Label::new(egui::RichText::new(t).color(lr::TEXT_DIM())).selectable(false));
            });
            let tip = match (rank, raw) {
                (Some(v), Some(x)) => crate::trf!("{c}: Rang {a} von 100 (roh {b})", c = crate::tr(kind.description()), a = v, b = format!("{x:.2}")),
                _ => crate::trf!("{c}: kein Wert", c = crate::tr(kind.description())),
            };
            let resp = ui.interact(row.response.rect, egui::Id::new(("aesthetic-bar", kind.key())), egui::Sense::hover());
            lr::hover_tip(ui, &resp, &tip);
        }
    }

    /// Order of the result: highest value first (photos without a value at the end), one per series if wanted, Top N;
    /// "Uneinig": only photos with two or more values, the widest spread first. Empty while the scorer cannot score or
    /// no photo has a value yet (the line of the view says why and offers a fix, [`Self::best_state`]).
    pub(super) fn best_order(&mut self, v: &mut Vec<usize>) {
        self.all_ranks();
        self.best.shown_series = v.iter().any(|&i| self.series.by_image.contains_key(&self.rows[i].image));
        self.best.shown_disagree = self.best.all.as_ref().map_or(0, |all| v.iter().filter(|&&i| all.spread(self.rows[i].file).is_some()).count());
        let rank = |i: usize| self.best.ranks.as_ref().and_then(|r| r.raw(self.rows[i].file));
        // the value of each photo once (not twice per comparison: 60 000 photos sort in milliseconds)
        let mut keyed: Vec<(Option<f32>, usize)> = v.iter().map(|&i| (rank(i), i)).collect();
        self.best.shown_scored = keyed.iter().filter(|k| k.0.is_some()).count();
        if self.best.top == Top::Disagree {
            let Some(all) = &self.best.all else {
                v.clear();
                return;
            };
            let mut keyed: Vec<(u8, usize)> = v.iter().filter_map(|&i| all.spread(self.rows[i].file).map(|s| (s, i))).collect();
            keyed.sort_by(|a, b| b.0.cmp(&a.0).then(self.rows[a.1].file.cmp(&self.rows[b.1].file)));
            *v = keyed.into_iter().map(|x| x.1).collect();
            if self.best.per_series {
                let mut seen = HashSet::new();
                v.retain(|&i| self.series.by_image.get(&self.rows[i].image).is_none_or(|s| seen.insert(*s)));
            }
            return;
        }
        // nothing to sort by: an empty result instead of an unsorted grid
        if self.best.unavailable.is_some() || self.best.shown_scored == 0 {
            v.clear();
            return;
        }
        keyed.sort_by(|a, b| match (a.0, b.0) {
            (Some(x), Some(y)) => y.total_cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        *v = keyed.into_iter().map(|k| k.1).collect();
        if self.best.per_series {
            let mut seen = HashSet::new();
            v.retain(|&i| self.series.by_image.get(&self.rows[i].image).is_none_or(|s| seen.insert(*s)));
        }
        if let Some(n) = self.best.top.limit() {
            v.truncate(n);
        }
    }

    /// Why the result is empty or worthless, with one fix (`None`: it is fine, or a run is filling it).
    fn best_state(&self) -> Option<(String, String, Option<(String, Fix)>)> {
        if self.best_reading() {
            return Some((crate::tr("Werte werden gelesen …").to_string(), String::new(), None));
        }
        if self.best.run.is_some() {
            return None;
        }
        let kind = self.best_kind();
        let general = crate::tr(ScorerKind::Improved.title());
        if let Some(u) = &self.best.unavailable {
            return Some(match u {
                Unavailable::TooFewRatings { have, folders } => (
                    crate::trf!(
                        "Persönlich braucht {a} Fotos mit ≥ 3★ in {b} Ordnern (jetzt {c} in {d})",
                        a = library::aesthetic::personal::MIN_POSITIVE,
                        b = library::aesthetic::personal::MIN_FOLDERS,
                        c = have,
                        d = folders
                    ),
                    crate::tr("Der persönliche Bewerter lernt aus deinen Fotos mit 3 Sternen oder mehr und markierten Fotos. Einstellungen → Bibliothek → Ästhetik").to_string(),
                    Some((crate::trf!("{k} verwenden", k = general), Fix::Use(ScorerKind::Improved))),
                ),
                Unavailable::NotLearned => (crate::tr("Persönlich lernt …").to_string(), String::new(), None),
                Unavailable::ModuleMissing => (
                    crate::trf!("Modul für {k} nicht geladen", k = crate::tr(kind.title())),
                    crate::module_ask::tip(&crate::module_ask::missing(kind.modules())),
                    Some((crate::tr("Modul laden …").to_string(), Fix::Check)),
                ),
            });
        }
        if self.best.top == Top::Disagree {
            if self.best.shown_disagree > 0 {
                return None;
            }
            let fix = (kind != ScorerKind::Improved).then(|| (crate::trf!("{k} berechnen", k = general), Fix::Use(ScorerKind::Improved)));
            return Some((crate::tr("Uneinig braucht Werte von mindestens zwei Bewertern").to_string(), String::new(), fix));
        }
        if self.best.shown_scored == 0 && !self.refilter {
            return Some((crate::tr("Diese Fotos haben noch keine Werte").to_string(), String::new(), Some((crate::tr("Bewerten").to_string(), Fix::Check))));
        }
        None
    }

    /// The rank 0–100 of a photo at the bottom right of its tile; the tooltip names raw value and scorer.
    pub(super) fn best_badge(&self, ui: &egui::Ui, p: &egui::Painter, photo: egui::Rect, file: i64) {
        if self.best.top == Top::Disagree {
            if let Some(all) = &self.best.all {
                disagree_badge(ui, p, photo, file, all);
            }
            return;
        }
        let Some(ranks) = &self.best.ranks else { return };
        let Some(rank) = ranks.get(file) else { return };
        let r = paint_badge(p, photo, &rank.to_string(), false);
        let resp = ui.interact(r, egui::Id::new(("aesthetic-badge", file)), egui::Sense::hover());
        let raw = ranks.raw(file).map_or("–".into(), |x| format!("{x:.2}"));
        lr::hover_tip(ui, &resp, &crate::trf!("Ästhetik {a} von 100 (roh {b}) · {c}", a = rank, b = raw, c = crate::tr(self.best_kind().title())));
    }

    /// Line of the view (always shown while it is open, `library_filter_bar.rs`): scorer choice, Top N, "je Serie",
    /// (an empty result says why in the grid, [`Self::best_empty`]). Starts at `x`, returns the right edge.
    /// The scorer names stay whole; with too little room "je Serie" goes first, then the Top-N group.
    pub(super) fn best_controls(&mut self, ui: &mut egui::Ui, region: egui::Rect, x: f32, h: f32) -> f32 {
        // 8 pt from the source chip to the frame of the first segment group (its frame reaches 2 pt out)
        let r = egui::Rect::from_min_max(egui::pos2(x + 4.0, region.top()), egui::pos2(region.right(), region.top() + h));
        if r.width() < 40.0 {
            return x;
        }
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
        c.set_clip_rect(region.intersect(ui.clip_rect()));
        c.spacing_mut().item_spacing.x = lr::ITEM_GAP;
        let mut changed = false;
        // personal and general; TOPIQ ("Erweitert") only while its module is there or it is the view's scorer
        let mut k = self.best_kind();
        let kinds: Vec<ScorerKind> = aes::KINDS.into_iter().filter(|x| *x != ScorerKind::Topiq || k == ScorerKind::Topiq || crate::module_ask::missing(x.modules()).is_empty()).collect();
        let opts: Vec<(ScorerKind, &str)> = kinds.iter().map(|k| (*k, crate::tr(k.title()))).collect();
        let tips: Vec<String> = kinds.iter().map(|k| scorer_tip(*k)).collect();
        let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
        if lr::segmented_tips(&mut c, &mut k, &opts, &tips, 8.0) {
            self.best.kind = Some(k);
            self.best_check();
            changed = true;
        }
        let font = egui::TextStyle::Button.resolve(c.style());
        let painter = c.painter().clone();
        let tw = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), lr::TEXT()).size().x;
        let labels = [crate::tr("Alle"), crate::tr("Top 20"), crate::tr("Top 50"), crate::tr("Uneinig")];
        let top_w = labels.iter().map(|l| tw(l) + 16.0).sum::<f32>() + 4.0 + lr::ITEM_GAP;
        let series_w = tw(crate::tr("je Serie")) + 48.0 + lr::ITEM_GAP;
        let room = |c: &egui::Ui| c.available_width();
        if room(&c) >= top_w {
            let mut top = self.best.top;
            let tips = [
                crate::tr("Alle Fotos des Bereichs, nach Wert sortiert"),
                crate::tr("Die 20 Fotos mit dem höchsten Wert"),
                crate::tr("Die 50 Fotos mit dem höchsten Wert"),
                crate::tr("Wo die Bewerter am weitesten auseinanderliegen (Fotos mit mindestens zwei Werten)"),
            ];
            if lr::segmented_tips(&mut c, &mut top, &[(Top::All, labels[0]), (Top::N20, labels[1]), (Top::N50, labels[2]), (Top::Disagree, labels[3])], &tips, 8.0) {
                self.best.top = top;
                changed = true;
            }
        }
        if room(&c) >= series_w {
            // without series in the view the switch has nothing to do: greyed, the reason in its tooltip
            let has = self.best.shown_series || self.best.per_series;
            let mut per = self.best.per_series;
            let resp = c.add_enabled_ui(has, |ui| lr::switch_label(ui, &mut per, crate::tr("je Serie"))).inner;
            let tip = if has { crate::tr("Nur das Foto mit dem höchsten Wert je Serie") } else { crate::tr("Keine Serien unter diesen Fotos") };
            let probe = c.interact(resp.rect, resp.id.with("why"), egui::Sense::hover());
            lr::hover_tip(&c, &probe, tip);
            if per != self.best.per_series {
                self.best.per_series = per;
                changed = true;
            }
        }
        if let Some(run) = &self.best.run {
            let (d, t) = *run.progress.lock().unwrap_or_else(|e| e.into_inner());
            let mut text = if t > 0 { crate::trf!("bewertet {a} / {b}", a = thousands(d), b = thousands(t)) } else { crate::tr("bewertet …").to_string() };
            // paused in the activity list: said here too (the numbers stand still)
            if library::aesthetic::status::paused() {
                text = format!("{text} · {}", crate::tr("pausiert"));
            }
            c.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT_DIM())).selectable(false));
            let cancel = run.cancel.clone();
            if lr::icon_button_hint(&mut c, lr::Icon::X, false, crate::tr("Bewerten abbrechen (berechnete Werte bleiben)")) {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        if changed {
            self.refilter = true;
        }
        c.min_rect().right() + 6.0
    }

    /// The empty result (`library_ui.rs`, centred in the grid): why, and one fix.
    pub(super) fn best_empty(&mut self, ui: &mut egui::Ui) {
        let Some((text, tip, fix)) = self.best_state() else { return };
        let reading = self.best_reading();
        ui.add_space(36.0);
        ui.vertical_centered(|ui| {
            if reading {
                crate::activity::calm_spinner(ui, 14.0, lr::TEXT_DIM());
                ui.add_space(8.0);
            }
            let l = ui.add(egui::Label::new(egui::RichText::new(text).size(16.0).color(lr::TEXT())).selectable(false));
            if !tip.is_empty() {
                lr::hover_tip(ui, &l, &tip);
            }
            if let Some((label, fix)) = fix {
                ui.add_space(12.0);
                if lr::secondary_button(ui, None, &label).clicked() || self.best_test_fix() {
                    if let Fix::Use(k) = fix {
                        self.best.kind = Some(k);
                    }
                    self.best_check();
                    self.refilter = true;
                }
            }
        });
    }

    /// The window before a longer run: scope, count, time; "Bewerten" is the one gold button.
    pub(super) fn best_dialogs(&mut self, ctx: &egui::Context) {
        match crate::module_ask::show(ctx, MODULE_OWNER) {
            crate::module_ask::Event::Ready if self.source == Source::Best => {
                self.best_check();
                self.refilter = true;
            }
            _ => {}
        }
        let Some(e) = self.best.ask.clone() else { return };
        let go = self.best.test.as_ref().and_then(|t| t.go).is_some_and(|s| self.best.test.as_ref().is_some_and(|t| t.since.elapsed().as_secs_f64() >= s));
        let title = crate::tr("Beste Fotos");
        let a = crate::dialog::show(
            ctx,
            "beste-fotos",
            title,
            420.0,
            |ui| {
                crate::dialog::text(ui, &format!("{} · {}", self.best.scope_name, crate::trf!("{n} Fotos", n = thousands(e.total))));
                ui.add_space(4.0);
                let text = if self.best_kind().on_pixels() {
                    crate::trf!("{a} schon bewertet, {b} werden neu bewertet, ca. {c}", a = thousands(e.scored), b = thousands(e.total - e.scored), c = crate::scoring_activity::duration_text(e.seconds))
                } else {
                    crate::trf!("{a} schon bewertet, {b} werden neu eingelesen, ca. {c}", a = thousands(e.scored), b = thousands(e.vectors_missing), c = crate::scoring_activity::duration_text(e.seconds))
                };
                crate::dialog::text(ui, &text);
                crate::dialog::hint(ui, &crate::trf!("Bewerter: {a}", a = crate::tr(self.best_kind().description())));
            },
            crate::dialog::Buttons::confirm(crate::tr("Bewerten"), true),
        );
        if a == crate::dialog::Answer::Primary || go {
            if let Some(t) = &mut self.best.test {
                t.go = None;
            }
            self.best.ask = None;
            self.best_run();
        } else if a == crate::dialog::Answer::Cancel {
            // the values that are there stay shown
            self.best.ask = None;
        }
    }

    /// Left panel: row "Beste Fotos"; a click opens it for the view shown, photos dropped on it are its scope.
    pub(super) fn best_row(&mut self, ui: &mut egui::Ui) {
        let marked = self.source_marked(&Source::Best);
        let (click, _, resp) = Self::list_row_icon(ui, Some(lr::Icon::Sparkle), crate::tr("Beste Fotos"), None, marked, 0, None, false);
        lr::hover_tip(ui, &resp, crate::tr("Fotos des Bereichs nach Ästhetik sortiert (Auswahl, sonst die Ansicht); Fotos, Ordner oder Sammlungen hier ablegen"));
        if click {
            if !marked {
                self.best_request(None);
            }
            // from the single view the row leads to the grid (like the other rows)
            self.want_grid(!marked);
        }
        self.best_drop_target(ui, &resp);
    }

    /// The row is switched off (`library_rows.rs`): its old place takes no dropped files.
    pub(super) fn best_row_hidden(&mut self) {
        self.best.row_rect = None;
    }

    /// Dropping photos of the grid, a collection, or a folder of the library from the Finder on the row: dashed frame
    /// while held. A folder outside the library is not taken (the folder model stays untouched).
    fn best_drop_target(&mut self, ui: &mut egui::Ui, resp: &egui::Response) {
        let over = ui.rect_contains_pointer(resp.rect) || ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| resp.rect.contains(p));
        self.best.row_rect = Some(resp.rect);
        let hovering_files = ui.input(|i| !i.raw.hovered_files.is_empty());
        let payload = self.best_drag_payload(ui);
        if payload.is_none() && !hovering_files {
            return;
        }
        if over && (payload.is_some() || hovering_files) {
            let r = resp.rect.shrink(1.0);
            let stroke = egui::Stroke::new(1.0, lr::TEXT_STRONG());
            let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            ui.painter().extend(egui::Shape::dashed_line(&pts, stroke, 3.0, 3.0));
            lr::hover_tip(ui, resp, crate::tr("Hier ablegen: beste Fotos finden"));
        }
        if !over {
            return;
        }
        if payload.is_some() && ui.input(|i| i.pointer.any_released()) {
            match payload {
                Some(BestDrop::Photos(images)) => {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    let files: HashSet<i64> = images.iter().filter_map(|b| self.index.get(b)).map(|&i| &self.rows[i]).filter(|z| z.folder != VIEW_FOLDER && z.file > 0).map(|z| z.file).collect();
                    let name = crate::trf!("Auswahl · {n} Fotos", n = thousands(files.len()));
                    self.best_start(files, name);
                }
                Some(BestDrop::Source(q)) => {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    self.best_request(Some(q));
                }
                None => {}
            }
        }
    }

    /// Files dropped from the Finder (taken before the import sees them, `main.rs`): over the row "Beste Fotos" a
    /// folder of the library becomes the scope; anything else is not taken into the library. Returns: taken.
    pub fn best_take_drop(&mut self, ctx: &egui::Context, dropped: &[PathBuf]) -> bool {
        let over = self.best.row_rect.zip(ctx.input(|i| i.pointer.hover_pos())).is_some_and(|(r, p)| r.contains(p));
        if !over {
            return false;
        }
        match dropped.iter().find_map(|p| self.library_folder_of(p)) {
            Some(q) => self.best_request(Some(q)),
            None => engine::log("aesthetic: dropped files are not a folder of the library, not taken"),
        }
        true
    }

    /// A folder on disk as a source of the library (`None`: not in the library).
    fn library_folder_of(&self, p: &std::path::Path) -> Option<Source> {
        if !p.is_dir() {
            return None;
        }
        let full = format!("{}/", p.to_string_lossy().trim_end_matches('/'));
        let root = self.roots.iter().filter(|r| full.starts_with(&r.path)).max_by_key(|r| r.path.len())?;
        let rel = full[root.path.len()..].to_string();
        self.folder.iter().any(|o| o.root == root.id && o.path == rel).then(|| Source::Folder(root.id, rel))
    }

    /// What is being dragged that the row takes: photos of the grid or a collection (not a set).
    fn best_drag_payload(&self, ui: &egui::Ui) -> Option<BestDrop> {
        if let Some(p) = egui::DragAndDrop::payload::<super::library_manage::PhotoDrag>(ui.ctx()) {
            return Some(BestDrop::Photos(p.images.clone()));
        }
        if let Some(c) = egui::DragAndDrop::payload::<super::collection_drag::CollectionDrag>(ui.ctx()) {
            return match c.kind {
                0 => Some(BestDrop::Source(Source::Collection(c.id))),
                2 => Some(BestDrop::Source(Source::Smart(c.id))),
                _ => None,
            };
        }
        None
    }

    fn best_test_steps(&mut self) {
        if self.best.test.is_none() {
            let Some(v) = engine::env::var("GRAINEO_AESTHETIC_TEST").ok().filter(|_| engine::env::var_os("GRAINEO_DATA_DIR").is_some()) else { return };
            let at = |k: &str| v.split(';').find_map(|p| p.strip_prefix(k).and_then(|s| s.strip_prefix('@'))).and_then(|s| s.parse::<f64>().ok());
            for p in v.split(';') {
                match p {
                    "scorer=improved" => self.best.kind = Some(ScorerKind::Improved),
                    "scorer=personal" => self.best.kind = Some(ScorerKind::Personal),
                    "scorer=topiq" => self.best.kind = Some(ScorerKind::Topiq),
                    "top=20" => self.best.top = Top::N20,
                    "top=50" => self.best.top = Top::N50,
                    "top=disagree" => self.best.top = Top::Disagree,
                    "series=1" => self.best.per_series = true,
                    p if p.starts_with("choice=") => self.best.choice = Choice::from_key(&p[7..]),
                    _ => {}
                }
            }
            let band = v.split(';').find_map(|p| p.strip_prefix("band=")).map(str::to_string);
            self.best.test = Some(TestPlan { start: at("start"), go: at("go"), learn: at("learn"), fix: at("fix"), band, since: sysdirs::clock::Instant::now() });
        }
        let Some(t) = &mut self.best.test else { return };
        let s = t.since.elapsed().as_secs_f64();
        if t.learn.is_some_and(|x| s >= x) {
            t.learn = None;
            engine::log("aesthetic test: learn");
            crate::prefs_aesthetic::learn_now();
        }
        if t.band.is_some() {
            if let Some(f) = self.facets.as_mut().filter(|f| f.rows_len() > 0) {
                let band = t.band.take().unwrap_or_default();
                crate::log(&format!("aesthetic test: band {band}"));
                f.choose_name(4, &band);
                self.refilter = true;
            }
        }
        if t.start.is_some_and(|x| s >= x) && !self.refilter {
            t.start = None;
            engine::log("aesthetic test: start");
            self.best_request(None);
        }
    }
}

impl LibraryView {
    /// Test aid: press the fix of the view's line now (once, `fix@<s>`).
    fn best_test_fix(&mut self) -> bool {
        let Some(t) = &mut self.best.test else { return false };
        if t.fix.is_some_and(|x| t.since.elapsed().as_secs_f64() >= x) {
            t.fix = None;
            crate::log("aesthetic test: fix");
            return true;
        }
        false
    }
}

/// Tooltip of a scorer in the quick choice (with a hint when its module is missing).
fn scorer_tip(k: ScorerKind) -> String {
    let base = crate::tr(k.description()).to_string();
    let lacking = crate::module_ask::missing(k.modules());
    if lacking.is_empty() {
        base
    } else {
        format!("{base} · {}", crate::module_ask::tip(&lacking))
    }
}

/// "Uneinig": one small bar per scorer (length = rank) at the bottom right of the tile; ranks and spread in the tooltip.
fn disagree_badge(ui: &egui::Ui, p: &egui::Painter, photo: egui::Rect, file: i64, all: &AllRanks) {
    let of = all.of(file);
    const W: f32 = 30.0;
    let size = egui::vec2(W + 8.0, 16.0);
    let r = egui::Rect::from_min_size(photo.right_bottom() - size - egui::vec2(4.0, 4.0), size);
    p.rect_filled(r, 2.0, lr::PANEL_FLOAT());
    for (k, (_, rank, _)) in of.iter().enumerate() {
        let y = r.top() + 3.5 + k as f32 * 4.0;
        let track = egui::Rect::from_min_size(egui::pos2(r.left() + 4.0, y), egui::vec2(W, 2.0));
        p.rect_filled(track, 0.0, lr::RULE());
        if let Some(v) = rank {
            p.rect_filled(egui::Rect::from_min_size(track.min, egui::vec2((W * *v as f32 / 100.0).max(1.0), 2.0)), 0.0, lr::TEXT_STRONG());
        }
    }
    let resp = ui.interact(r, egui::Id::new(("aesthetic-disagree", file)), egui::Sense::hover());
    lr::hover_tip(ui, &resp, &ranks_text(&of, all.spread(file)));
}

/// "Persönlich 87 · improved 34 · TOPIQ – · Spannweite 53"
pub(super) fn ranks_text(of: &[(ScorerKind, Option<u8>, Option<f32>)], spread: Option<u8>) -> String {
    let mut parts: Vec<String> = of.iter().map(|(k, r, _)| format!("{} {}", crate::tr(k.title()), r.map_or("–".into(), |v| v.to_string()))).collect();
    if let Some(s) = spread {
        parts.push(crate::trf!("Spannweite {n}", n = s));
    }
    parts.join(" · ")
}

/// What can be dropped on the row "Beste Fotos".
enum BestDrop {
    Photos(Vec<i64>),
    Source(Source),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_scoring_is_reported_after_leaving_the_view() {
        let _lock = crate::ui_test::app_lock();
        let ctx = egui::Context::default();
        let mut view = LibraryView::new(&ctx);
        assert!(view.source != Source::Best);
        view.best.run = Some(BestRun {
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new((3, 3))),
            done: Arc::new(AtomicBool::new(true)),
            completed: Arc::new(Mutex::new(Some(3))),
        });
        let mut actions = Vec::new();
        view.best_poll(&ctx, &mut actions);
        assert!(view.best.run.is_none());
        assert!(matches!(actions.as_slice(), [Action::ActivityDone { text, target: None }] if crate::show_text(text).contains('3')));
        actions.clear();
        view.best_poll(&ctx, &mut actions);
        assert!(actions.is_empty());
    }

    #[test]
    fn top_limits() {
        assert_eq!(Top::All.limit(), None);
        assert_eq!(Top::N20.limit(), Some(20));
        assert_eq!(Top::N50.limit(), Some(50));
    }
}
