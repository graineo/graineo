//! Self-test of the meaning search in the app (logic: `library::search_selftest`): starts it when a search found
//! nothing or the user presses "Selbsttest jetzt", names the result in one sentence, and builds the diagnosis the
//! user can copy. Nothing here runs on a timer.

use library::search_selftest::{self as st, Finding, Trigger, Verdict};
use std::sync::{Arc, Mutex, Weak};

use crate::library_ui::SemState;

/// The loaded search state (the encoder of the self-test is the one the search uses; no second copy in memory).
static LOADED: Mutex<Option<Weak<SemState>>> = Mutex::new(None);

pub(crate) fn register(s: &Arc<SemState>) {
    *LOADED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(s));
}

/// Run the test in a thread of its own (one run at a time; the thread lowers its own priority).
pub(crate) fn start(trigger: Trigger, ctx: egui::Context) {
    if !library::db::CATALOG || st::running() {
        return;
    }
    let state = LOADED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
    sysdirs::thread::spawn(move || {
        let Ok(db) = library::db::Db::standard() else { return };
        let r = st::run(&db, state.as_ref().map(|s| &s.enc), trigger);
        engine::log(&format!("bedeutungssuche: selbsttest {:?} -> {:?}", trigger, r.verdict));
        ctx.request_repaint();
    });
}

/// A search found nothing or looked wrong: test the chain once per model state (and again after 10 minutes).
pub(crate) fn on_suspicious(ctx: &egui::Context) {
    if st::auto_allowed() {
        start(Trigger::Search, ctx.clone());
    }
}

/// One short sentence for a finding.
pub(crate) fn sentence(f: Finding) -> &'static str {
    match f {
        Finding::QueryInvalid => crate::tr("Anfrage ergibt keinen gültigen Vektor"),
        Finding::QueriesAlike => crate::tr("Verschiedene Anfragen ergeben dasselbe"),
        Finding::WrongWidth => crate::tr("Vektoren passen nicht zum Modell"),
        Finding::PictureInvalid => crate::tr("Bildvektoren sind ungültig"),
        Finding::EndToEnd => crate::tr("Farbwörter finden ihre Farben nicht"),
        Finding::StoredAlike => crate::tr("Gespeicherte Vektoren sind fast gleich"),
        Finding::StoredMismatch => crate::tr("Gespeicherte Vektoren weichen ab"),
        Finding::StoredWidth => crate::tr("Gespeicherte Vektoren haben die falsche Breite"),
        Finding::CoverageLow => crate::tr("Zu wenige Fotos eingelesen"),
        Finding::ModuleDamaged => crate::tr("Moduldatei beschädigt"),
    }
}

/// Text and dot of the state row.
pub(crate) fn state_row() -> (String, crate::prefs::Signal) {
    use crate::prefs::Signal;
    if st::running() {
        return (crate::tr("wird geprüft …").to_string(), Signal::Gray);
    }
    let Some(r) = st::last() else { return (crate::tr("noch nicht geprüft").to_string(), Signal::Gray) };
    let when = when(r.at);
    let fallback = r.fallback.and_then(library::search_model::Stage::from_key).map(|s| crate::tr(s.info().title));
    let (head, signal) = match r.verdict {
        Verdict::Good => (crate::tr("Gut").to_string(), Signal::Green),
        Verdict::Degraded(f) => (crate::trf!("Eingeschränkt: {a}", a = sentence(f)), Signal::Yellow),
        Verdict::Broken(f) => (crate::trf!("Defekt: {a}", a = sentence(f)), Signal::Red),
    };
    let text = match fallback {
        Some(m) => crate::trf!("{a} · Ausweichmodell {b} · {c}", a = head, b = m, c = when),
        None => crate::trf!("{a} · {b}", a = head, b = when),
    };
    (text, signal)
}

fn when(at: u64) -> String {
    let ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(at);
    match ago {
        0..=59 => crate::tr("gerade eben").to_string(),
        60..=3599 => crate::trf!("vor {a} min", a = ago / 60),
        3600..=86399 => crate::trf!("vor {a} h", a = ago / 3600),
        _ => crate::trf!("vor {a} Tagen", a = ago / 86400),
    }
}

/// The sentence for an empty search result when the test found something (appended to the reason).
pub(crate) fn problem_hint() -> Option<String> {
    match st::last()?.verdict {
        Verdict::Good => None,
        Verdict::Degraded(f) | Verdict::Broken(f) => Some(sentence(f).to_string()),
    }
}

/// The diagnosis to copy: version, system, model, modules, vectors, self-test, healing, and the search lines of
/// the log without paths, names or search texts.
pub(crate) fn diagnosis() -> String {
    let Ok(db) = library::db::Db::standard() else { return String::from("library not readable") };
    let mut t = st::diagnosis(&db, &library::update::current_version());
    let redact = crate::bug_report::Redact::collect();
    if let Some((dir, name)) = engine::log::folder() {
        let mut lines: Vec<String> = Vec::new();
        for n in [engine::log::previous_name(name), name.to_string()] {
            if let Ok(x) = sysdirs::vfs::read_to_string(dir.join(n)) {
                lines.extend(x.lines().filter(|l| l.contains("bedeutungssuche:") || l.contains("vectors ") || l.contains("search model")).map(str::to_string));
            }
        }
        t.push_str("log:\n");
        for l in &lines[lines.len().saturating_sub(40)..] {
            t.push_str("  ");
            t.push_str(&redact.line(l));
            t.push('\n');
        }
    }
    t
}

/// Test aid (with a stub from `GRAINEO_SEARCH_SELFTEST_FAKE`): press "Selbsttest jetzt" once, when the row is first drawn.
pub(crate) fn test_hook(ctx: &egui::Context) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if engine::env::var_os("GRAINEO_SEARCH_SELFTEST_FAKE").is_some() && engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
        ONCE.call_once(|| start(Trigger::Button, ctx.clone()));
    }
}
