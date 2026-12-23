//! The move of the cache in the interface: the row in the activity list (progress, time left, pause, cancel), the
//! question before a move is cancelled, and the question when the program is quit while it copies. The job itself is
//! `library::cache_move`; the window that starts it is in `prefs_cache_location.rs`.
//!
//! Test hooks (`GRAINEO_CACHE_LOCATION_TEST`, see `cache_place.rs`): `pause@<s>`, `resume@<s>`, `cancel@<s>` press the
//! row's buttons (cancel answers the question with "Abbrechen und Kopie löschen"). `GRAINEO_QUIT_CACHE_MOVE=quit|keep`
//! answers the quit question.

use std::sync::atomic::{AtomicBool, Ordering};

use library::cache_move::{self, Phase, Wait};

use crate::activity::{Rank, Task};
use crate::activity_row::Row;

/// The question "Abbrechen und Kopie löschen" is open.
static ASK_CANCEL: AtomicBool = AtomicBool::new(false);
/// The user chose to quit while the cache is copied: not asked again.
static QUIT_LET_GO: AtomicBool = AtomicBool::new(false);
static QUIT_ASK: AtomicBool = AtomicBool::new(false);

fn gb(b: u64) -> String {
    crate::dialog::size(b)
}

/// The row of the activity list while a move runs or waits.
pub fn tasks() -> Vec<Task> {
    let Some(s) = cache_move::status() else { return Vec::new() };
    let total = s.total.max(1);
    let fraction = (s.done.min(total) as f32 / total as f32).clamp(0.0, 1.0);
    let mut row = Row::new(crate::tr("Zwischenspeicher verschieben"));
    row.count = Some(crate::trf!("{a} / {b}", a = gb(s.done.min(total)), b = gb(s.total)));
    row.fraction = Some(fraction);
    if let Some(why) = s.waiting {
        row = row.waiting(match why {
            Wait::User => crate::tr("Pausiert"),
            Wait::Interrupted => crate::tr("Unterbrochen"),
            Wait::TargetFull => crate::tr("Ziel voll"),
            Wait::TargetGone => crate::tr("Ziel nicht erreichbar"),
        });
        if why == Wait::User {
            row = row.paused();
        }
    } else if s.phase == Phase::Copy && s.done > 0 {
        let secs = s.started.elapsed().as_secs_f64();
        if secs > 5.0 && fraction > 0.02 {
            let left = secs * (1.0 - fraction as f64) / fraction as f64;
            row = row.rest(Some(crate::dialog::duration(std::time::Duration::from_secs_f64(left))));
        }
    }
    if let Some(e) = &s.error {
        row = row.tip(e.clone());
    }
    let text = crate::trf!("Zwischenspeicher wird verschoben · {a} / {b}", a = gb(s.done.min(total)), b = gb(s.total));
    vec![Task::new(Rank::CacheMove, text).with_row(row)]
}

/// The buttons of the row: pause or go on, cancel (before the switch only).
pub fn buttons() -> Vec<(crate::lr::Icon, &'static str)> {
    let Some(s) = cache_move::status() else { return Vec::new() };
    if !matches!(s.phase, Phase::Copy | Phase::Final) {
        return Vec::new();
    }
    let go_on = s.waiting == Some(Wait::User) || s.waiting == Some(Wait::Interrupted);
    let first = if go_on { (crate::lr::Icon::Play, crate::tr("Fortsetzen")) } else { (crate::lr::Icon::Pause, crate::tr("Pausieren")) };
    vec![first, (crate::lr::Icon::X, crate::tr("Abbrechen"))]
}

/// A click on the pause/continue button.
pub fn toggle() {
    match cache_move::status() {
        Some(s) if s.waiting == Some(Wait::Interrupted) => cache_move::resume(),
        Some(s) if s.waiting == Some(Wait::User) => cache_move::pause(false),
        Some(_) => cache_move::pause(true),
        None => {}
    }
}

/// A click on cancel: the question opens.
pub fn ask_cancel() {
    ASK_CANCEL.store(true, Ordering::SeqCst);
}

/// Every frame: the question before cancelling, the test hooks.
pub fn tick(ctx: &eframe::egui::Context, now: f64) {
    test_tick(now);
    if !ASK_CANCEL.load(Ordering::SeqCst) {
        return;
    }
    if cache_move::status().is_none_or(|s| !matches!(s.phase, Phase::Copy | Phase::Final)) {
        ASK_CANCEL.store(false, Ordering::SeqCst);
        return;
    }
    let answer = crate::dialog::show(
        ctx,
        "cache-move-cancel",
        crate::tr("Umzug abbrechen"),
        crate::dialog::WIDTH,
        |ui| crate::dialog::text(ui, crate::tr("Die Kopie am Ziel wird gelöscht, der alte Ort bleibt.")),
        crate::dialog::Buttons { cancel: crate::tr("Weiter verschieben"), primary: Some((crate::tr("Abbrechen und Kopie löschen"), crate::dialog::Style::Normal, true)), enter: crate::dialog::Enter::Off },
    );
    match answer {
        crate::dialog::Answer::Primary => {
            ASK_CANCEL.store(false, Ordering::SeqCst);
            cache_move::cancel();
        }
        crate::dialog::Answer::Cancel => ASK_CANCEL.store(false, Ordering::SeqCst),
        crate::dialog::Answer::Open => {}
    }
}

fn test_tick(now: f64) {
    let s = crate::cache_place::spec();
    static DONE: [AtomicBool; 3] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
    for (i, (at, name)) in [(s.pause, "pause"), (s.resume, "resume"), (s.cancel, "cancel")].into_iter().enumerate() {
        if at.is_some_and(|t| now >= t) && cache_move::active() && !DONE[i].swap(true, Ordering::SeqCst) {
            match name {
                "pause" => cache_move::pause(true),
                "resume" => {
                    if cache_move::status().is_some_and(|s| s.waiting == Some(Wait::Interrupted)) {
                        cache_move::resume()
                    } else {
                        cache_move::pause(false)
                    }
                }
                _ => cache_move::cancel(),
            }
            eprintln!("cache-move test: {name} -> {:?}", cache_move::status().map(|s| (s.phase, s.waiting)));
        }
    }
}

/// Quitting while the cache is copied (`quit::hold_close`): held back and asked; "Beenden" goes on at the next
/// start (the journal keeps the state). Waiting, interrupted or finishing moves ask nothing.
pub fn hold_for_quit(ctx: &eframe::egui::Context) -> bool {
    let requested = ctx.input(|i| i.viewport().close_requested()) && !QUIT_LET_GO.load(Ordering::SeqCst);
    if !cache_move::working() {
        QUIT_ASK.store(false, Ordering::SeqCst);
        return false;
    }
    if requested {
        ctx.send_viewport_cmd(eframe::egui::ViewportCommand::CancelClose);
        QUIT_ASK.store(true, Ordering::SeqCst);
    }
    if !QUIT_ASK.load(Ordering::SeqCst) {
        return false;
    }
    let s = cache_move::status();
    let answer = crate::dialog::show(
        ctx,
        "cache-move-quit",
        crate::tr("Zwischenspeicher wird verschoben"),
        400.0,
        |ui| {
            if let Some(s) = &s {
                crate::dialog::progress(ui, Some(s.done as f32 / s.total.max(1) as f32), &format!("{} / {}", gb(s.done), gb(s.total)));
            }
        },
        crate::dialog::Buttons { cancel: crate::tr("Weiter verschieben"), primary: Some((crate::tr("Beenden"), crate::dialog::Style::Normal, true)), enter: crate::dialog::Enter::Auto },
    );
    let test = engine::env::var("GRAINEO_DATA_DIR").ok().and(engine::env::var("GRAINEO_QUIT_CACHE_MOVE").ok());
    let answer = match test.as_deref() {
        Some("quit") => crate::dialog::Answer::Primary,
        Some("keep") => crate::dialog::Answer::Cancel,
        _ => answer,
    };
    match answer {
        crate::dialog::Answer::Primary => {
            engine::log("quit: user quits while the cache is moved (it goes on at the next start)");
            QUIT_ASK.store(false, Ordering::SeqCst);
            QUIT_LET_GO.store(true, Ordering::SeqCst);
            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        }
        crate::dialog::Answer::Cancel => QUIT_ASK.store(false, Ordering::SeqCst),
        crate::dialog::Answer::Open => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
    }
    true
}
