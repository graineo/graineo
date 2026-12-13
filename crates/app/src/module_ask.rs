//! One question for every tool that needs a downloadable module (model files, `library::module`) that is not loaded
//! yet. Before anything computes, a dialog names the tool, says in one sentence per module what it does and how large
//! the download is, and offers "Laden" (main button) or "Abbrechen". While loading, the dialog shows the progress; the
//! download itself is the one of Settings → Modules (`prefs::install_module`), so the settings show it as well. When
//! every module is there the tool that asked gets [`Event::Ready`] and starts what was chosen, without a second click.
//! A failed download stays in the dialog with its cause and "Erneut versuchen" (a new try resumes it).
//!
//! The tool keeps what it wanted to start; this module only knows who asked (`owner`) and which modules are needed.
use std::sync::Mutex;

use library::module::Definition;

/// What the dialog reports to the tool that asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// nothing asked for this owner, or the dialog is still open
    None,
    /// every module is loaded: start what was chosen
    Ready,
    /// closed without loading (or the download was cancelled)
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Asking,
    Loading,
    /// the cause of the failed download (German message, translated when shown)
    Failed(String),
}

struct Ask {
    owner: &'static str,
    /// German name of the tool (translated when shown), e.g. "Tiefe"
    tool: &'static str,
    modules: Vec<&'static Definition>,
    phase: Phase,
    /// downloads started by this question (an older failed download of the same module does not count)
    started: Vec<&'static str>,
    /// non-commercial modules: the user ticked "ausschließlich nicht-kommerziell" (stored on "Laden")
    ticked: bool,
}

static ASK: Mutex<Option<Ask>> = Mutex::new(None);

/// The modules of `needs` that cannot be used yet (not installed, or a non-commercial one not confirmed).
pub fn missing(needs: &[&'static Definition]) -> Vec<&'static Definition> {
    needs.iter().copied().filter(|d| !library::module::usable(d)).collect()
}

/// Ask to load `modules` for the tool `tool` (German name). Replaces an earlier question that was not answered.
pub fn ask(owner: &'static str, tool: &'static str, modules: Vec<&'static Definition>) {
    *ASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ask { owner, tool, modules, phase: Phase::Asking, started: Vec::new(), ticked: false });
}

/// Short name of a module ("Tiefe (Depth Anything V2 Small)" → "Tiefe"), translated.
pub fn name(d: &Definition) -> String {
    let n = crate::tr(d.name);
    n.split(" (").next().unwrap_or(n).trim().to_string()
}

/// One sentence: what the module does (translated).
fn purpose(d: &Definition) -> String {
    match d.id {
        "depth" => crate::tr("Schätzt, was im Foto nah und was fern ist.").to_string(),
        "depth-base" => crate::tr("Schätzt die Tiefe feiner, etwa viermal langsamer.").to_string(),
        "mobilesam" => crate::tr("Findet das Objekt unter einem Klick im Bild.").to_string(),
        "lama" => crate::tr("Füllt markierte Bereiche mit passendem Inhalt.").to_string(),
        "clip-l14" => crate::tr("Bewertet Fotos nach allgemeinem Geschmack (improved-aesthetic), ohne eigene Sterne.").to_string(),
        "scene-classes" => crate::tr("Erkennt Vegetation, Wasser, Berge, Boden, Gebäude, Fahrzeuge und Kleidung im Foto.").to_string(),
        "topiq-iaa" => crate::tr("Bewertet Fotos nach den Pixeln der Vorschau (TOPIQ-IAA, gelernt an AVA-Bewertungen).").to_string(),
        _ => crate::tr(d.purpose).to_string(),
    }
}

/// Download size of the modules (bytes).
fn bytes(modules: &[&'static Definition]) -> u64 {
    modules.iter().flat_map(|d| d.files.iter()).map(|f| f.size).sum()
}

/// The modules named for a sentence: „Tiefe“ / „Klick-Auswahl“ und „Tiefe“.
pub fn names(modules: &[&'static Definition]) -> String {
    let n: Vec<String> = modules.iter().map(|d| crate::trf!("„{n}“", n = name(d))).collect();
    match n.split_last() {
        Some((last, rest)) if !rest.is_empty() => crate::trf!("{a} und {b}", a = rest.join(", "), b = last),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// Tooltip of a tool that needs `modules` that are not loaded: what is missing, why, and that a click offers to load
/// it (translated).
pub fn tip(modules: &[&'static Definition]) -> String {
    let size = crate::dialog::size(bytes(modules));
    if modules.len() == 1 {
        crate::trf!("Braucht das Modul {m} ({s}, einmal laden) – ein Klick bietet das Laden an", m = names(modules), s = size)
    } else {
        crate::trf!("Braucht die Module {m} ({s}, einmal laden) – ein Klick bietet das Laden an", m = names(modules), s = size)
    }
}

/// State of one module download as the dialog needs it: done, failed, text.
type WorkState = (bool, bool, String);

/// One step of an open question that is loading: `missing` are the ids not loaded yet (in order), `work` the state of
/// a module's download, `start` starts one. Returns the event (ready) or leaves the phase failed or loading.
fn tick(a: &mut Ask, missing: &[&'static str], work: &dyn Fn(&str) -> Option<WorkState>, start: &mut dyn FnMut(&'static str)) -> Event {
    if a.phase != Phase::Loading {
        return Event::None;
    }
    let Some(&next) = missing.first() else { return Event::Ready };
    match work(next) {
        Some((false, _, _)) => {}
        Some((true, failed, text)) if a.started.contains(&next) => {
            // ended without the module being usable: the cause (or a general one if it reported success)
            a.phase = Phase::Failed(if failed { text } else { crate::tr("Modul nach dem Laden nicht verwendbar").to_string() });
        }
        _ => {
            a.started.push(next);
            start(next);
        }
    }
    Event::None
}

/// Draw the open question of `owner` (once a frame, where the tool is drawn) and report what happened.
pub fn show(ctx: &egui::Context, owner: &str) -> Event {
    use crate::dialog;
    let mut g = ASK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(a) = g.as_mut().filter(|a| a.owner == owner) else { return Event::None };
    if a.phase == Phase::Loading {
        let ids: Vec<&'static str> = missing(&a.modules).iter().map(|d| d.id).collect();
        let work = |id: &str| crate::prefs::module_work(id).map(|w| (w.done, w.failed, w.text));
        let mut start = |id: &'static str| crate::prefs::install_module(ctx, id);
        if tick(a, &ids, &work, &mut start) == Event::Ready {
            *g = None;
            return Event::Ready;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let tool = crate::tr(a.tool).to_string();
    let title = if a.modules.len() == 1 {
        crate::trf!("Modul {m} laden?", m = names(&a.modules))
    } else {
        crate::trf!("Module für „{t}“ laden?", t = tool)
    };
    let loading = a.phase == Phase::Loading;
    // the download running now (first module not loaded yet)
    let current = missing(&a.modules).first().copied();
    // non-commercial modules need the user's confirmation before anything loads (as in Settings → Modules)
    let unconfirmed: Vec<&'static Definition> = a.modules.iter().copied().filter(|d| library::module::non_commercial(d).is_some() && library::module::confirmation(d).is_none()).collect();
    let mut ticked = a.ticked;
    let answer = dialog::show(
        ctx,
        "modul-laden",
        &title,
        dialog::WIDTH,
        |ui| {
            let size = dialog::size(bytes(&a.modules));
            dialog::text(
                ui,
                &if a.modules.len() == 1 {
                    crate::trf!("graineo lädt einmalig {s} für „{t}“. Danach arbeitet es ohne Internet.", s = size, t = tool)
                } else {
                    crate::trf!("graineo lädt einmalig die Module {m} ({s}) für „{t}“. Danach arbeiten sie ohne Internet.", m = names(&a.modules), s = size, t = tool)
                },
            );
            for d in &a.modules {
                dialog::hint(ui, &format!("{}: {}", name(d), purpose(d)));
            }
            match &a.phase {
                Phase::Loading => {
                    ui.add_space(6.0);
                    let w = current.and_then(|d| crate::prefs::module_work(d.id).map(|w| (d, w)));
                    let (fraction, text) = match w {
                        Some((d, w)) => (Some(w.progress), crate::trf!("Lädt {m} · {p} %", m = names(&[d]), p = (w.progress * 100.0).floor() as u32)),
                        None => (None, crate::tr("Lädt …").to_string()),
                    };
                    dialog::progress(ui, fraction, &text);
                }
                Phase::Failed(cause) => {
                    ui.add_space(4.0);
                    dialog::warning(ui, crate::tr("Laden fehlgeschlagen. „Erneut versuchen“ setzt den Download fort."));
                    dialog::hint(ui, &crate::menu::i18n::tr_msg(cause));
                }
                Phase::Asking => {
                    for d in &unconfirmed {
                        let Some(t) = library::module::non_commercial(d) else { continue };
                        ui.add_space(4.0);
                        dialog::warning(ui, crate::tr("Nur für nicht-kommerzielle Nutzung"));
                        dialog::text(ui, &crate::trf!("Lizenz: {l}. {s}", l = t.name, s = crate::tr(t.summary)));
                        ui.hyperlink_to(crate::tr("Lizenztext lesen"), t.url);
                        // an optional module without a free alternative says so (scene classes); the others name it
                        let note = if d.id == library::module::SCENE_CLASSES.id {
                            crate::trf!("Das Modell wird nicht von graineo bereitgestellt, sondern auf deinen Wunsch von der Originalquelle geladen ({s}). Ohne das Modell gibt es die Szenen-Masken nicht; alle anderen Masken bleiben.", s = library::module::source_label(d))
                        } else {
                            crate::trf!("Das Modell wird nicht von graineo bereitgestellt, sondern auf deinen Wunsch von der Originalquelle geladen ({s}). Alle Funktionen gibt es auch mit dem freien Modell.", s = library::module::source_label(d))
                        };
                        dialog::hint(ui, &note);
                    }
                    if !unconfirmed.is_empty() {
                        ui.add_space(4.0);
                        crate::lr::checkbox(ui, &mut ticked, crate::tr("Ich nutze graineo mit diesem Modell ausschließlich nicht-kommerziell"));
                    }
                }
            }
        },
        dialog::Buttons {
            cancel: crate::tr("Abbrechen"),
            primary: Some((
                if matches!(a.phase, Phase::Failed(_)) {
                    crate::tr("Erneut versuchen")
                } else if loading {
                    crate::tr("Lädt …")
                } else if !unconfirmed.is_empty() {
                    // the user's own confirmation of the licence notice
                    crate::tr("Verstanden, laden")
                } else {
                    crate::tr("Laden")
                },
                dialog::Style::Normal,
                !loading && (unconfirmed.is_empty() || a.ticked),
            )),
            enter: dialog::Enter::Auto,
        },
    );
    a.ticked = ticked;
    let answer = test_press(answer, a.owner);
    if answer == dialog::Answer::Primary && test_pressed() {
        // the test aid takes the whole way of the user: box ticked, then "Laden"
        a.ticked = true;
    }
    match answer {
        dialog::Answer::Primary if !loading && !unconfirmed.is_empty() && !a.ticked => Event::None,
        dialog::Answer::Primary if !loading => {
            for d in &unconfirmed {
                if let Err(e) = library::module::confirm_non_commercial(d, env!("CARGO_PKG_VERSION")) {
                    engine::log(&format!("non-commercial confirmation not stored: {e}"));
                    a.phase = Phase::Failed(e);
                    return Event::None;
                }
            }
            a.phase = Phase::Loading;
            a.started.clear();
            ctx.request_repaint();
            Event::None
        }
        dialog::Answer::Cancel => {
            // a running download stops (its partial file stays for the next try)
            if let Some(w) = current.and_then(|d| crate::prefs::module_work(d.id)).filter(|w| !w.done && loading) {
                w.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            *g = None;
            Event::Cancelled
        }
        _ => Event::None,
    }
}

static FIRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PRESSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Did the test aid just press a button (read once)?
fn test_pressed() -> bool {
    PRESSED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Test aid `GRAINEO_MODULE_ASK=load@<s>` (own data folder only): s seconds after the question appeared, take the
/// "Laden" path (the same code as the button). `cancel@<s>` takes "Abbrechen".
fn test_press(a: crate::dialog::Answer, owner: &'static str) -> crate::dialog::Answer {
    use crate::dialog::Answer;
    static SHOWN: Mutex<Option<(&'static str, sysdirs::clock::Instant)>> = Mutex::new(None);
    if a != Answer::Open || engine::env::var_os("GRAINEO_DATA_DIR").is_none() || FIRED.load(std::sync::atomic::Ordering::SeqCst) {
        return a;
    }
    let Ok(v) = engine::env::var("GRAINEO_MODULE_ASK") else { return a };
    let Some((what, at)) = v.split_once('@') else { return a };
    let Ok(at) = at.parse::<f32>() else { return a };
    let t = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert((owner, sysdirs::clock::Instant::now())).1;
    if t.elapsed().as_secs_f32() < at {
        return a;
    }
    // once: afterwards the dialog shows the download or its failure for the screenshot
    FIRED.store(true, std::sync::atomic::Ordering::SeqCst);
    PRESSED.store(true, std::sync::atomic::Ordering::SeqCst);
    match what {
        "load" => Answer::Primary,
        "cancel" => Answer::Cancel,
        _ => a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::module::{DEPTH, MOBILESAM};

    fn asking() -> Ask {
        Ask { owner: "test", tool: "Himmel", modules: vec![&MOBILESAM, &DEPTH], phase: Phase::Asking, started: Vec::new(), ticked: false }
    }

    /// Nothing loads before "Laden"; then the modules load one after the other and the tool is told when all are
    /// there.
    #[test]
    fn loads_the_missing_modules_in_turn_and_reports_ready() {
        let mut a = asking();
        let mut started = Vec::new();
        let none = |_: &str| None;
        assert_eq!(tick(&mut a, &["mobilesam", "depth"], &none, &mut |id| started.push(id)), Event::None);
        assert!(started.is_empty(), "nothing starts while the question is open");
        a.phase = Phase::Loading;
        tick(&mut a, &["mobilesam", "depth"], &none, &mut |id| started.push(id));
        assert_eq!(started, vec!["mobilesam"]);
        // running: nothing new starts
        let running = |_: &str| Some((false, false, String::new()));
        tick(&mut a, &["mobilesam", "depth"], &running, &mut |id| started.push(id));
        assert_eq!(started, vec!["mobilesam"]);
        // the first is there: the second starts
        tick(&mut a, &["depth"], &none, &mut |id| started.push(id));
        assert_eq!(started, vec!["mobilesam", "depth"]);
        assert_eq!(tick(&mut a, &[], &none, &mut |id| started.push(id)), Event::Ready);
    }

    /// A failed download of this question shows its cause; an older failure of the same module starts a new try.
    #[test]
    fn a_failed_download_stays_in_the_dialog() {
        let mut a = asking();
        a.phase = Phase::Loading;
        let mut started = Vec::new();
        let old_failure = |_: &str| Some((true, true, "Fehler: alt".to_string()));
        tick(&mut a, &["mobilesam"], &old_failure, &mut |id| started.push(id));
        assert_eq!(started, vec!["mobilesam"], "an earlier failure is tried again");
        assert_eq!(a.phase, Phase::Loading);
        let failed = |_: &str| Some((true, true, "Fehler: keine Verbindung".to_string()));
        assert_eq!(tick(&mut a, &["mobilesam"], &failed, &mut |id| started.push(id)), Event::None);
        assert_eq!(a.phase, Phase::Failed("Fehler: keine Verbindung".into()));
        assert_eq!(started.len(), 1, "no endless retry");
    }

    #[test]
    fn names_and_tip_name_every_module() {
        assert_eq!(names(&[&DEPTH]), "„Tiefe“");
        assert!(names(&[&MOBILESAM, &DEPTH]).contains("„Tiefe“"));
        assert!(tip(&[&DEPTH]).contains("„Tiefe“"));
    }
}
