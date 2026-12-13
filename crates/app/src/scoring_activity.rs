//! The aesthetic scoring in the activity list (`activity.rs`): the run of "Beste Fotos" and the quiet background
//! (reading photos in for a scorer, scoring, learning) with count, time still to go, and one button "Pausieren" /
//! "Fortsetzen" for all of it (`library::aesthetic::status`: the runs wait between two photos, nothing is lost).
//!
//! - Running in the foreground: a task of the user (spinner in the title bar). Paused: a calm line in the bar
//!   ("Bewertung pausiert", no spinner). Background: quiet (list only, like the other background work).
//! - When the computer is busy while scoring runs, one calm line under it says so, from what graineo measures: the
//!   saving state (`perf_mode::saving`: battery, Low Power Mode, heat, memory) and the share of the whole processor
//!   that was busy (`system_cpu_ticks`, read every few seconds). No dialog.

use std::sync::Mutex;
use std::time::Duration;

use eframe::egui;
use library::aesthetic::status::{self, Doing, Lane, Work};
use sysdirs::clock::Instant;

use crate::activity::{Rank, Task};
use crate::lr;

/// Share of the whole processor from which the computer counts as busy.
const BUSY: f64 = 0.85;
/// How often the processor share is read.
const SAMPLE: Duration = Duration::from_secs(3);

/// "6 s", "2 min", "1 h 10 min", "2 Tage 12 h" (a run of TOPIQ over a large library on a slow computer takes days).
pub fn duration_text(s: f32) -> String {
    let s = s.max(1.0).round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s.div_ceil(60))
    } else if s < 48 * 3600 {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    } else {
        let (d, h) = (s / 86_400, (s % 86_400 + 1800) / 3600);
        let (d, h) = if h == 24 { (d + 1, 0) } else { (d, h) };
        crate::trf!("{d} Tage {h} h", d = d, h = h)
    }
}

/// The scoring work as tasks of the activity list, foreground first.
pub fn tasks() -> Vec<Task> {
    status::snapshot().iter().map(|w| Task::new(rank_of(w), text(w)).with_row(row(w))).collect()
}

/// The row of the list: "Bewertung" with "475 / 551", its bar and the time still to go; "Wartet"/"Pausiert". The
/// tooltip only says what the row does not: why it waits, or that the computer is busy ([`load_line`]).
fn row(w: &Work) -> crate::activity_row::Row {
    let r = crate::activity_row::Row::new(crate::tr("Bewertung")).of(w.done, w.total).rest(w.remaining().map(|r| duration_text(r.as_secs_f32())));
    if w.paused {
        r.paused()
    } else if w.waiting {
        r.waiting(crate::tr("wartet auf andere Hintergrundarbeit"))
    } else if let Some(l) = load_line() {
        r.tip(l)
    } else {
        r
    }
}

fn rank_of(w: &Work) -> Rank {
    match (w.paused, w.lane) {
        (true, _) => Rank::ScoringPaused,
        (false, Lane::Foreground) => Rank::Scoring,
        (false, Lane::Background) => Rank::ScoringBackground,
    }
}

/// "Beste Fotos: bewerten mit Allgemein · 1 200 von 43 000 · noch etwa 3 h 10 min".
pub fn text(w: &Work) -> String {
    let k = crate::tr(w.kind.title());
    let head = match (w.lane, w.doing) {
        (_, Doing::Learning) => return with_state(crate::trf!("Ästhetik: {k} lernt aus deinen Sternen", k = k), w),
        (Lane::Foreground, Doing::Reading) => crate::trf!("Beste Fotos: Fotos einlesen für {k}", k = k),
        (Lane::Foreground, Doing::Scoring) => crate::trf!("Beste Fotos: bewerten mit {k}", k = k),
        (Lane::Background, Doing::Reading) => crate::trf!("Ästhetik im Hintergrund: Fotos einlesen für {k}", k = k),
        (Lane::Background, Doing::Scoring) => crate::trf!("Ästhetik im Hintergrund: bewerten mit {k}", k = k),
    };
    let mut t = head;
    if w.total > 0 {
        t.push_str(" · ");
        t.push_str(&crate::trf!("{a} von {b}", a = crate::library_ui::thousands(w.done), b = crate::library_ui::thousands(w.total)));
    }
    if let Some(r) = w.remaining() {
        t.push_str(" · ");
        t.push_str(&crate::trf!("noch etwa {t}", t = duration_text(r.as_secs_f32())));
    }
    with_state(t, w)
}

fn with_state(mut t: String, w: &Work) -> String {
    if w.paused {
        t.push_str(" · ");
        t.push_str(crate::tr("pausiert"));
    } else if w.waiting {
        t.push_str(" · ");
        t.push_str(crate::tr("wartet auf andere Hintergrundarbeit"));
    }
    t
}

/// Is this a line of the scoring (drawn by [`list_row`])?
pub fn is_scoring(r: Rank) -> bool {
    matches!(r, Rank::Scoring | Rank::ScoringPaused | Rank::ScoringBackground)
}

/// A line of the scoring in the list, with "Pausieren" / "Fortsetzen" (one mark for all scoring runs).
pub fn list_row(ui: &mut egui::Ui, t: &Task) {
    let paused = status::paused();
    let button = if paused { (lr::Icon::Play, crate::tr("Fortsetzen")) } else { (lr::Icon::Pause, crate::tr("Anhalten")) };
    if crate::activity_row::show(ui, &t.list_row(), &[button]).is_some() || test_press() {
        status::set_paused(!paused);
        engine::log(if paused { "aesthetic: resumed" } else { "aesthetic: paused" });
    }
}

/// The reason under the scoring's tooltip when the computer is busy (`None`: it is not, or nothing scores).
pub fn load_line() -> Option<String> {
    let running = status::snapshot().iter().any(|w| !w.paused);
    if !running {
        return None;
    }
    let head = crate::tr("Rechner ausgelastet – Hintergrundarbeit läuft langsamer");
    if let Some(c) = crate::perf_mode::saving() {
        return Some(format!("{head} · {}", c.text()));
    }
    busy_share().filter(|b| *b >= BUSY).map(|b| format!("{head} · {}", crate::trf!("Prozessor zu {p} % belegt", p = (b * 100.0).round() as u32)))
}

/// Share of the whole processor busy over the last few seconds (`None`: not measurable here, or no second reading yet).
fn busy_share() -> Option<f64> {
    static LAST: Mutex<Option<(Instant, (u64, u64), Option<f64>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((at, _, share)) if at.elapsed() < SAMPLE => share,
        prev => {
            let now = library::platform::info::system_cpu_ticks()?;
            let share = prev.and_then(|(_, before, _)| library::platform::info::busy_share(before, now));
            *last = Some((Instant::now(), now, share));
            share
        }
    }
}

/// Test aid `GRAINEO_AESTHETIC_TEST="…;pause@<s>;resume@<s>"` (with `GRAINEO_DATA_DIR`): press the button of the list as
/// a click, once per step, so many seconds after the first scoring line was drawn.
fn test_press() -> bool {
    static PLAN: Mutex<Option<(Instant, Vec<f64>)>> = Mutex::new(None);
    let Some(v) = engine::env::var("GRAINEO_AESTHETIC_TEST").ok().filter(|_| engine::env::var_os("GRAINEO_DATA_DIR").is_some()) else { return false };
    let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
    let (since, steps) = plan.get_or_insert_with(|| {
        let at = |k: &str| v.split(';').find_map(|p| p.strip_prefix(k).and_then(|s| s.strip_prefix('@'))).and_then(|s| s.parse::<f64>().ok());
        let mut s: Vec<f64> = [at("pause"), at("resume")].into_iter().flatten().collect();
        s.sort_by(f64::total_cmp);
        (Instant::now(), s)
    });
    let t = since.elapsed().as_secs_f64();
    if steps.first().is_some_and(|s| t >= *s) {
        steps.remove(0);
        engine::log("aesthetic test: pause button");
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_text(0.2), "1 s");
        assert_eq!(duration_text(59.0), "59 s");
        assert_eq!(duration_text(61.0), "2 min");
        assert_eq!(duration_text(4000.0), "1 h 6 min");
        assert_eq!(duration_text(47.0 * 3600.0), "47 h 0 min");
        // 43 000 photos with TOPIQ at 5 s each
        assert_eq!(duration_text(43_000.0 * 5.0), "2 Tage 12 h");
        assert_eq!(duration_text(3.0 * 86_400.0 - 60.0), "3 Tage 0 h");
    }

    #[test]
    fn scoring_ranks() {
        assert!(is_scoring(Rank::Scoring) && is_scoring(Rank::ScoringPaused) && is_scoring(Rank::ScoringBackground));
        assert!(!is_scoring(Rank::Import));
        assert_eq!(Rank::Scoring.tier(), 1);
        assert!(Rank::ScoringBackground.quiet());
        // paused: a calm line in the bar, not hidden as quiet work
        assert_eq!(Rank::ScoringPaused.tier(), 3);
        assert!(!Rank::ScoringPaused.quiet());
    }
}
