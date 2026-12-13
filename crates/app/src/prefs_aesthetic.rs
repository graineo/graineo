//! Settings → Bibliothek → group "Ästhetik": the scorer (automatic, personal or general; TOPIQ under "Erweitert"; the
//! default for the column, the filter, the sort order and "Beste Fotos"),
//! scoring the library in the background, the learning state of the personal scorer and "Neu lernen". Choosing
//! improved-aesthetic or TOPIQ without its module asks to load it (`module_ask`, TOPIQ with the confirmation of
//! non-commercial use); cancelling keeps the personal scorer.
//! The values and the learning belong to `library::aesthetic`; this module only shows and starts them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui;
use library::aesthetic::{self as aes, personal};

use crate::lr;
use crate::prefs::{group, row, separator};

/// State shown in the group, read at most once a second (`None` before the first read).
#[derive(Clone)]
struct Shown {
    /// scorer in use (the explicit choice, else the automatic one)
    kind: aes::ScorerKind,
    model: Option<library::aesthetic::store::Model>,
    /// good photos now and the folders they are in
    rated: (usize, usize),
    /// CLIP L/14 vectors: done and total photos (only while improved-aesthetic is chosen)
    l14: Option<(i64, i64)>,
    /// TOPIQ values: done and total photos (only while TOPIQ is chosen)
    topiq: Option<(i64, i64)>,
}

/// Owner of the module question of this group (`module_ask`).
const MODULE_OWNER: &str = "prefs-aesthetic";

static SHOWN: Mutex<Option<(Instant, Shown)>> = Mutex::new(None);
static LEARNING: AtomicBool = AtomicBool::new(false);
/// Result of the last "Neu lernen" (`Err`: why it could not learn).
static LAST: Mutex<Option<Result<(), String>>> = Mutex::new(None);

fn shown() -> Option<Shown> {
    let mut g = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1)) {
        let db = library::db::Db::standard().ok()?;
        let kind = aes::chosen(&db);
        let l14 = (kind == aes::ScorerKind::Improved).then(|| library::image_vectors::progress_of(&db, library::image_vectors::VectorModel::ClipL14)).flatten();
        let topiq = (kind == aes::ScorerKind::Topiq).then(|| aes::pixels::progress(&db)).flatten();
        let s = Shown { kind, model: personal::state(&db, personal::base_model(&db)), rated: personal::rated(&db), l14, topiq };
        *g = Some((Instant::now(), s));
    }
    g.as_ref().map(|x| x.1.clone())
}

/// Is the personal scorer being learned right now?
pub fn learning() -> bool {
    LEARNING.load(Ordering::Relaxed)
}

/// Learn the personal scorer now (button "Neu lernen", test aid); runs in the background.
pub fn learn_now() {
    if LEARNING.swap(true, Ordering::SeqCst) {
        return;
    }
    sysdirs::thread::background("prefs", || {
        pools::platform::set_priority(pools::platform::Priority::Utility);
        let r = library::db::Db::standard().map_err(|e| e.to_string()).and_then(|db| personal::train(&db, personal::base_model(&db)).map(|l| engine::log(&format!("aesthetic: learned from {} good and {} other photos, AUC {:?}", l.n_pos, l.n_neg, l.auc))));
        if let Err(e) = &r {
            engine::log(&format!("aesthetic: learning failed: {e}"));
        }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        LEARNING.store(false, Ordering::SeqCst);
    });
}

/// Choose the scorer (`None`: automatic); a scorer whose module is missing asks to load it.
fn choose(k: Option<aes::ScorerKind>) {
    aes::set_chosen(k);
    *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if let Some(k) = k {
        let lacking = crate::module_ask::missing(k.modules());
        if !lacking.is_empty() {
            crate::module_ask::ask(MODULE_OWNER, "Ästhetik", lacking);
        }
    }
}

/// "gut", "mittel", "lernt noch" for the cross-validated AUC.
fn step_text(auc: Option<f32>) -> &'static str {
    match personal::quality_step(auc) {
        2 => "gut",
        1 => "mittel",
        _ => "lernt noch",
    }
}

pub fn group_ui(ui: &mut egui::Ui) {
    group(ui, crate::tr("Ästhetik"), |ui| {
        match crate::module_ask::show(ui.ctx(), MODULE_OWNER) {
            crate::module_ask::Event::Ready => *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = None,
            // without the module there are no values: back to the automatic choice
            crate::module_ask::Event::Cancelled => {
                aes::set_chosen(None);
                *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            crate::module_ask::Event::None => {}
        }
        row(ui, crate::tr("Bewerter"), None, |ui| {
            // automatic (personal once learned, else general) or one of the two; TOPIQ only under "Erweitert"
            let explicit = aes::explicit();
            let mut k = explicit.filter(|k| *k != aes::ScorerKind::Topiq);
            let now = shown().map(|s| s.kind);
            let auto_tip = match now.filter(|_| explicit.is_none()) {
                Some(n) => crate::trf!("Persönlich, sobald gelernt, sonst Allgemein · jetzt: {k}", k = crate::tr(n.title())),
                None => crate::tr("Persönlich, sobald gelernt, sonst Allgemein").to_string(),
            };
            let opts = [(None, crate::tr("Automatisch")), (Some(aes::ScorerKind::Personal), crate::tr("Persönlich")), (Some(aes::ScorerKind::Improved), crate::tr("Allgemein"))];
            let tips = [auto_tip, crate::tr(aes::ScorerKind::Personal.description()).to_string(), crate::tr(aes::ScorerKind::Improved.description()).to_string()];
            let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
            if lr::segmented_tips(ui, &mut k, &opts, &tips, 8.0) {
                choose(k);
            }
            // improved-aesthetic: how far the quiet background is with the L/14 vectors
            if let Some((done, total)) = shown().and_then(|s| s.l14).filter(|(d, t)| d < t) {
                let text = if aes::background() {
                    crate::trf!("{a} von {b} Fotos eingelesen", a = crate::library_ui::thousands(done as usize), b = crate::library_ui::thousands(total as usize))
                } else {
                    crate::trf!("{a} von {b} Fotos eingelesen · Rest in „Beste Fotos“", a = crate::library_ui::thousands(done as usize), b = crate::library_ui::thousands(total as usize))
                };
                let l = ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT_DIM())).selectable(false));
                lr::hover_tip(ui, &l, crate::tr("improved-aesthetic braucht für jedes Foto einen eigenen Bildvektor (CLIP ViT-L/14, etwa 0,4 s je Foto). Er wird leise im Hintergrund berechnet, solange dieser Bewerter gewählt ist."));
            }
            // TOPIQ: how far the quiet background is (about 0.7 s per photo on the network)
            if let Some((done, total)) = shown().and_then(|s| s.topiq).filter(|(d, t)| d < t) {
                let text = if aes::background() {
                    crate::trf!("{a} von {b} Fotos bewertet", a = crate::library_ui::thousands(done as usize), b = crate::library_ui::thousands(total as usize))
                } else {
                    crate::trf!("{a} von {b} Fotos bewertet · Rest in „Beste Fotos“", a = crate::library_ui::thousands(done as usize), b = crate::library_ui::thousands(total as usize))
                };
                let l = ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT_DIM())).selectable(false));
                lr::hover_tip(ui, &l, crate::tr("TOPIQ-IAA rechnet für jedes Foto ein eigenes Netz auf den Pixeln der Vorschau (etwa 0,7 s je Foto). Das geschieht leise im Hintergrund, solange dieser Bewerter gewählt ist. Nur für nicht-kommerzielle Nutzung."));
            }
        });
        separator(ui);
        // "Erweitert": TOPIQ-IAA (slower, non-commercial licence; the module question asks for consent)
        row(ui, crate::tr("Erweitert"), None, |ui| {
            let mut on = aes::explicit() == Some(aes::ScorerKind::Topiq);
            let resp = lr::switch_label(ui, &mut on, crate::tr("TOPIQ verwenden"));
            lr::hover_tip(ui, &resp, crate::tr(aes::ScorerKind::Topiq.description()));
            if on != (aes::explicit() == Some(aes::ScorerKind::Topiq)) {
                choose(on.then_some(aes::ScorerKind::Topiq));
            }
        });
        if aes::explicit() == Some(aes::ScorerKind::Topiq) {
            separator(ui);
            parallel_row(ui);
        }
        separator(ui);
        row(ui, crate::tr("Bibliothek im Hintergrund bewerten"), None, |ui| {
            let mut on = aes::background();
            if lr::switch(ui, &mut on) {
                aes::set_background(on);
            }
        });
        separator(ui);
        row(ui, crate::tr("Persönlicher Bewerter"), None, |ui| {
            let learning = LEARNING.load(Ordering::Relaxed);
            let s = shown();
            let enough = s.as_ref().is_some_and(|s| s.rated.0 >= personal::MIN_POSITIVE && s.rated.1 >= personal::MIN_FOLDERS);
            let resp = ui.add_enabled_ui(!learning && enough, |ui| lr::secondary_button(ui, None, crate::tr("Neu lernen"))).inner;
            if resp.clicked() {
                learn_now();
            }
            if !enough {
                let probe = ui.interact(resp.rect, resp.id.with("warum"), egui::Sense::hover());
                lr::hover_tip(ui, &probe, &crate::trf!("Braucht mindestens {a} gute Fotos (3 Sterne oder mehr, oder markiert) in {b} Ordnern", a = personal::MIN_POSITIVE, b = personal::MIN_FOLDERS));
            }
            let (text, tip) = match (&s, learning) {
                (_, true) => (crate::tr("lernt …").to_string(), String::new()),
                (Some(Shown { model: Some(m), .. }), _) => {
                    let date = chrono_date(m.trained);
                    (
                        crate::trf!("gelernt aus {a} Fotos · {b} · {c}", a = m.n_pos, b = date, c = crate::tr(step_text(m.auc))),
                        crate::trf!("Treffsicherheit (AUC, nach Ordnern geprüft): {a}. Sortierhilfe: bringt Kandidaten nach oben, innerhalb einer Serie oft unsicher.", a = m.auc.map_or("–".into(), |a| format!("{a:.2}"))),
                    )
                }
                (Some(s), _) => (crate::trf!("noch nicht gelernt · {a} von {b} guten Fotos", a = s.rated.0, b = personal::MIN_POSITIVE), String::new()),
                (None, _) => (String::new(), String::new()),
            };
            let l = ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT_DIM())).selectable(false));
            if !tip.is_empty() {
                lr::hover_tip(ui, &l, &tip);
            }
            if let Some(Err(e)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                lr::hover_tip(ui, &resp, e);
            }
            if learning {
                ui.ctx().request_repaint_after(Duration::from_millis(300));
            }
        });
    });
}

/// TOPIQ: how many photos "Beste Fotos" computes at once on the processor (the quiet background: always one).
fn parallel_row(ui: &mut egui::Ui) {
    use library::aesthetic::parallel;
    row(ui, crate::tr("Fotos gleichzeitig"), None, |ui| {
        let mut n = parallel::chosen();
        let auto = parallel::plan(false).photos;
        let mut opts = vec![(None, crate::tr("Automatisch").to_string())];
        opts.extend(parallel::CHOICES.iter().map(|c| (Some(*c), c.to_string())));
        let opts: Vec<(Option<usize>, &str)> = opts.iter().map(|(k, t)| (*k, t.as_str())).collect();
        let auto_tip = crate::trf!("Nach Rechner: ein Foto je Leistungskern, mit Akku, Stromsparmodus oder im Modus „Sparsam“ die Hälfte · jetzt: {n}", n = auto);
        let one = crate::tr("Ein Foto nach dem anderen (am leisesten)").to_string();
        let more = crate::tr("So viele Fotos zugleich; jedes braucht etwa 80 MB Speicher").to_string();
        let mut tips = vec![auto_tip, one];
        tips.extend(std::iter::repeat_n(more, parallel::CHOICES.len() - 1));
        let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
        if lr::segmented_tips(ui, &mut n, &opts, &tips, 8.0) {
            parallel::set_chosen(n);
        }
        let l = ui.add(egui::Label::new(egui::RichText::new(crate::tr("gilt für „Bewerten“ in „Beste Fotos“")).color(lr::TEXT_DIM())).selectable(false));
        lr::hover_tip(ui, &l, crate::tr("Mit Grafikkarte rechnet TOPIQ dort (Einstellung „Grafikkarte verwenden“); diese Zahl gilt dann nicht. Im Hintergrund bewertet graineo immer nur ein Foto zugleich."));
    });
}

/// "05.12.2026" from Unix seconds (local date as the system shows it is not needed; UTC date is enough here).
fn chrono_date(t: i64) -> String {
    let days = t.div_euclid(86_400);
    // civil from days (H. Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{d:02}.{m:02}.{}", if m <= 2 { y + 1 } else { y })
}

#[cfg(test)]
mod tests {
    #[test]
    fn date_text() {
        assert_eq!(super::chrono_date(0), "01.01.1970");
        assert_eq!(super::chrono_date(1_796_428_800), "05.12.2026");
    }
}
