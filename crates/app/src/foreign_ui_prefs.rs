//! Settings → Library, group "Fremdbestand": the switch "Fremde Begleitdateien anpassen", the mapping of foreign
//! labels with every remembered answer ("Fremdetiketten zuordnen …", scenario C: a new mapping without importing
//! again, applied in the background as one undo step), and the one-time question about photos whose pink became
//! purple before 1.9.4.
//!
//! The rows are read on a thread when the group opens and after every applied change
//! (`foreign_ui_jobs::generation`); changes wait in the group until "Auf … Fotos anwenden".

use std::collections::HashMap;
use std::sync::Mutex;

use eframe::egui;
use library::foreign_label_map::Program;
use library::foreign_questions::Choice;

use crate::foreign_ui_mapping::{self as mapping, Edit};
use crate::foreign_ui_model::{self as model, Row, Rule, Target};
use crate::lr;

/// Row name of the mapping (also the search target of the notice band's "Zuordnen").
pub const ROW: &str = "Fremdetiketten zuordnen";

/// Settings key: the pink question was answered.
const PINK_DONE: &str = "foreignLegacyPinkDone";

/// What the group shows, read in the background.
#[derive(Default, Clone)]
struct Loaded {
    /// per program: counted values and remembered answers
    programs: Vec<(Program, Vec<model::Count>, HashMap<String, Choice>)>,
    /// photos per open value (examples)
    examples: HashMap<(Program, String), Vec<i64>>,
    legacy_pink: usize,
}

#[derive(Default)]
struct State {
    loaded: Option<Loaded>,
    loading: bool,
    seen: u64,
    open: bool,
    /// scroll the settings to the mapping once (opened from the notice band)
    reveal: bool,
    /// per program: the table is open
    expanded: HashMap<Program, bool>,
    /// changes not applied yet
    pending: HashMap<(Program, String), Target>,
    pink_target: u8,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| State { pink_target: 2, ..State::default() }))
}

/// Open the settings at the mapping, unfolded (the notice band's "Zuordnen").
pub fn open_mapping() {
    with(|s| {
        s.open = true;
        s.reveal = true;
    });
    crate::prefs::open_section("Bibliothek");
}

fn load() {
    let start = with(|s| {
        let g = crate::foreign_ui_jobs::generation();
        if s.loading || (s.loaded.is_some() && s.seen == g) {
            return false;
        }
        s.loading = true;
        s.seen = g;
        true
    });
    if !start {
        return;
    }
    sysdirs::thread::background("foreign-prefs", || {
        let r = (|| -> Result<Loaded, String> {
            let db = library::db::Db::read_only(&library::db_path()).map_err(|e| e.to_string())?;
            let mut by: HashMap<Program, Vec<model::Count>> = HashMap::new();
            for (p, native, n) in library::foreign_questions::values(&db.conn)? {
                by.entry(p).or_default().push((native, n));
            }
            let mut programs = Vec::new();
            for p in Program::ALL {
                let Some(values) = by.remove(&p) else { continue };
                let mut saved = HashMap::new();
                for (v, _) in &values {
                    if let Some(c) = library::foreign_questions::saved(&db.conn, p, v)? {
                        saved.insert(v.clone(), c);
                    }
                }
                programs.push((p, values, saved));
            }
            let mut examples = HashMap::new();
            for q in library::foreign_questions::pending_questions(&db.conn, library::foreign_questions::Scope::All)? {
                examples.insert((q.program, library::foreign_label_map::saved_key(&q.native)), q.example_images);
            }
            let legacy_pink = if library::settings::value(PINK_DONE).as_bool() == Some(true) { 0 } else { library::foreign_questions::legacy_pink_candidates(&db.conn)?.len() };
            Ok(Loaded { programs, examples, legacy_pink })
        })();
        if let Err(e) = &r {
            crate::log(&format!("foreign labels: {e}"));
        }
        with(|s| {
            s.loading = false;
            s.loaded = Some(r.unwrap_or_default());
        });
    });
}

/// The rows of one program with the pending changes shown.
fn rows_of(p: Program, values: &[model::Count], saved: &HashMap<String, Choice>, pending: &HashMap<(Program, String), Target>) -> Vec<Row> {
    let names = crate::label_names_ui::names();
    let mut rows = model::rows(p, values, |v| saved.get(v).copied(), &names);
    for r in &mut rows {
        match pending.get(&(p, library::foreign_label_map::saved_key(&r.native))) {
            // forgotten: back to what the value gives without an answer
            Some(Target::Open) => match r.direct {
                Some(l) => (r.target, r.rule) = (Target::Label(l), Rule::Table),
                None => (r.target, r.rule) = (Target::Open, Rule::Open),
            },
            Some(t) => (r.target, r.rule) = (*t, Rule::Answered),
            None => {}
        }
    }
    rows
}

/// Settings → Library, group "Fremdbestand".
pub fn prefs_group(ui: &mut egui::Ui) {
    crate::prefs::group(ui, crate::tr("Fremdbestand"), |ui| {
        let sidecars = library::store::write_sidecars();
        // sidecars of other programs (Capture One, DxO, Lightroom …): only graineo's own fields unless allowed
        // (`library::foreign_sidecar`, default off); takes effect with the next write of each sidecar
        crate::prefs::row_wide(ui, crate::tr("Fremde Begleitdateien anpassen"), |ui| {
            let mut on = library::foreign_sidecar::write_foreign();
            let r = ui.add_enabled_ui(sidecars, |ui| crate::prefs::toggle(ui, &mut on));
            let tip = if sidecars {
                crate::tr("Aus: In Begleitdateien anderer Programme schreibt graineo nur eigene Felder; Bewertung, Etikett und Stichwörter dort bleiben unverändert.")
            } else {
                crate::tr("Erst Begleitdateien einschalten.")
            };
            let hover = ui.interact(r.response.rect, ui.id().with("foreign-sidecars-tip"), egui::Sense::hover());
            lr::hover_tip(ui, &hover, tip);
            if r.inner {
                if let Err(e) = library::foreign_sidecar::set_write_foreign(on) {
                    crate::log(&format!("{}: {e}", library::foreign_sidecar::SETTING));
                }
            }
        });
        crate::prefs::separator(ui);
        // the test switch `prefs` shows the block open, so the button says so too
        let open = with(|s| s.open) || test_open();
        let running = crate::foreign_ui_jobs::answers_progress();
        let reveal = !crate::prefs::searching(ui) && with(|s| std::mem::take(&mut s.reveal) || (test_open() && !TEST_REVEALED.swap(true, std::sync::atomic::Ordering::Relaxed)));
        if reveal {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        crate::prefs::row(ui, crate::tr(ROW), None, |ui| {
            if let Some((d, n)) = running {
                ui.spinner();
                ui.label(egui::RichText::new(crate::trf!("{d} von {n}", d = d, n = n)).small().color(lr::TEXT_DIM()));
            } else if crate::prefs::searching(ui) {
                // the search shows only the row: the button opens the mapping in its section (ends the search)
                if lr::secondary_button(ui, None, "Zuordnen …").clicked() {
                    crate::prefs::end_search();
                    open_mapping();
                }
            } else {
                let text = if open { "Zuklappen" } else { "Zuordnen …" };
                if lr::secondary_button(ui, None, text).clicked() {
                    with(|s| s.open = !open);
                }
            }
        });
        if crate::prefs::searching(ui) || !open {
            return;
        }
        load();
        let Some(loaded) = with(|s| s.loaded.clone()) else {
            crate::dialog::pending(ui, crate::tr("Liest die Etiketten …"));
            return;
        };
        test_answers();
        legacy_pink(ui, loaded.legacy_pink);
        if loaded.programs.is_empty() {
            ui.label(egui::RichText::new(crate::tr("Keine Etiketten anderer Programme in der Bibliothek.")).color(lr::TEXT_DIM()));
            return;
        }
        let pending = with(|s| s.pending.clone());
        let mut edits: Vec<(Program, Edit)> = Vec::new();
        for (p, values, saved) in &loaded.programs {
            let rows = rows_of(*p, values, saved, &pending);
            if rows.is_empty() {
                continue;
            }
            ui.add_space(6.0);
            let mut expanded = with(|s| *s.expanded.get(p).unwrap_or(&false)) || test_expanded();
            let examples = |native: &str| loaded.examples.get(&(*p, library::foreign_label_map::saved_key(native))).cloned().unwrap_or_default();
            for e in mapping::show(ui, &format!("prefs-{}", p.key()), &rows, 0, &mut expanded, false, &examples) {
                edits.push((*p, e));
            }
            with(|s| s.expanded.insert(*p, expanded));
        }
        take_edits(&loaded, edits);
        // what applying changes: the photos of every changed value
        let changed: Vec<(Program, String, Option<Choice>, usize)> = loaded
            .programs
            .iter()
            .flat_map(|(p, values, saved)| {
                let pending = &pending;
                values.iter().filter_map(move |(v, n)| {
                    let t = pending.get(&(*p, library::foreign_label_map::saved_key(v)))?;
                    (t.choice() != saved.get(v).copied()).then(|| (*p, v.clone(), t.choice(), *n))
                })
            })
            .collect();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let photos: usize = changed.iter().map(|c| c.3).sum();
            let can = !changed.is_empty() && running.is_none();
            // nothing changed yet: the disabled button keeps its place without "Auf 0 Fotos"
            let text = if changed.is_empty() { crate::tr("Anwenden").to_string() } else { crate::trf!("Auf {a} anwenden", a = crate::dialog::count(photos, "Foto", "Fotos")) };
            let r = ui.add_enabled_ui(can, |ui| lr::secondary_button(ui, None, &text)).inner;
            lr::hover_tip(ui, &r, "Ändert nur Fotos, deren Etikett noch aus der Zuordnung stammt; von Hand gesetzte bleiben.");
            if r.clicked() {
                let answers: Vec<(Program, String, Option<Choice>)> = changed.iter().map(|c| (c.0, c.1.clone(), c.2)).collect();
                if crate::foreign_ui_jobs::apply(answers, crate::tr("Etiketten zuordnen").to_string()) {
                    with(|s| s.pending.clear());
                }
            }
            if !changed.is_empty() && lr::secondary_button(ui, None, "Verwerfen").clicked() {
                with(|s| s.pending.clear());
            }
        });
    });
}

/// Changes of the block: kept until applied; renaming the labels happens at once.
fn take_edits(loaded: &Loaded, edits: Vec<(Program, Edit)>) {
    for (p, e) in edits {
        match e {
            Edit::Set { native, target } => with(|s| {
                s.pending.insert((p, library::foreign_label_map::saved_key(&native)), target);
            }),
            Edit::Reset => {
                if let Some((_, _, saved)) = loaded.programs.iter().find(|x| x.0 == p) {
                    with(|s| {
                        for v in saved.keys() {
                            s.pending.insert((p, library::foreign_label_map::saved_key(v)), Target::Open);
                        }
                    });
                }
            }
            Edit::Rename(names) => {
                let mut n = crate::label_names_ui::names();
                for (i, name) in names.iter().enumerate() {
                    if !name.is_empty() {
                        n.set_custom(i as u8 + 1, name, crate::label_names_ui::word);
                    }
                }
                crate::label_names_ui::save_names(n);
            }
        }
    }
}

/// The one-time question about pink that became purple before 1.9.4.
fn legacy_pink(ui: &mut egui::Ui, n: usize) {
    if n == 0 {
        return;
    }
    let mut target = with(|s| s.pink_target);
    ui.add_space(4.0);
    lr::split_row(ui, 28.0, 300.0, |ui| {
        ui.label(egui::RichText::new(if n == 1 { crate::tr("1 Foto mit Pink wurde früher Lila").to_string() } else { crate::trf!("{a} mit Pink wurden früher Lila", a = crate::dialog::count(n, "Foto", "Fotos")) }).color(lr::TEXT()));
    }, |ui| {
        let settle = |label: Option<u8>| {
            sysdirs::thread::background("foreign-pink", move || {
                let _user = library::conn::as_user();
                let r = library::db::Db::standard().map_err(|e| e.to_string()).and_then(|db| library::foreign_questions::settle_legacy_pink(&db, label));
                match r {
                    Ok(_) => library::settings::set(PINK_DONE, serde_json::json!(true)),
                    Err(e) => crate::log(&format!("legacy pink: {e}")),
                }
                crate::foreign_ui_jobs::poke();
            });
        };
        if lr::secondary_button(ui, None, &crate::trf!("Auf {a} setzen", a = crate::label_names_ui::name(target))).clicked() {
            settle(Some(target));
        }
        lr::combo("foreign-pink").selected_text(crate::label_names_ui::name(target)).width(90.0).show_ui(ui, |ui| {
            for l in 1..=5u8 {
                if ui.selectable_label(target == l, crate::label_names_ui::name(l)).clicked() {
                    target = l;
                }
            }
        });
        let r = lr::secondary_button(ui, None, "Lila lassen");
        lr::hover_tip(ui, &r, "Die Fotos behalten Lila; die Frage kommt nicht wieder");
        if r.clicked() {
            settle(None);
        }
    });
    with(|s| s.pink_target = target);
}

static TEST_REVEALED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test aid `GRAINEO_FOREIGN_TEST=…;prefs` (with `GRAINEO_DATA_DIR`): the mapping shows unfolded; `table` opens the
/// tables too.
fn test_open() -> bool {
    crate::foreign_ui_test::has("prefs")
}

fn test_expanded() -> bool {
    crate::foreign_ui_test::has("table")
}

static TEST_ANSWERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test aid `prefsanswer=<program key>:<value>:<target>` (target as `answer=` of the catalog window): a change of the
/// mapping as if chosen in the table, not applied yet (the button "Auf N Fotos anwenden" applies it).
fn test_answers() {
    if TEST_ANSWERED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    for a in crate::foreign_ui_test::values("prefsanswer") {
        let mut it = a.splitn(3, ':');
        let (Some(p), Some(v), Some(t)) = (it.next(), it.next(), it.next()) else { continue };
        let Some(p) = Program::from_key(p) else { continue };
        let t = match t {
            "k" => Target::Keyword,
            "m" => Target::RememberOnly,
            "i" => Target::Ignore,
            n => Target::Label(n.parse().unwrap_or(0)),
        };
        with(|s| s.pending.insert((p, library::foreign_label_map::saved_key(v)), t));
    }
}
