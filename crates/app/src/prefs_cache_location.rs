//! Settings → Storage → "Ort": where the cache lives. One row above the kinds (path, "Ändern …", "Standard"), at
//! most one notice line below it, and the window "Zwischenspeicher wechseln" after a folder was picked. Step 2 of
//! the choosable place: "Umziehen" carries the existing cache over (`library::cache_move`, a job in the activity
//! list), "Ohne Umzug wechseln" starts an empty one and offers the old place for deleting. The logic lives in `library::cache_location`; the drive is only touched in a helper thread.
use super::*;
use crate::cache_place;
use std::path::{Path, PathBuf};
use library::cache_location as place;
use sysdirs::clock::Instant;
use sysdirs::cache_root::{self, CacheState};

const PICK: &str = "cache-location-pick";

/// What the window is doing.
enum Flow {
    Idle,
    /// the picked folder is being checked (helper thread)
    Checking,
    /// the question, with what the check found
    Ask { parent: Option<PathBuf>, found: Result<place::TargetInfo, place::TargetError>, current: u64, uid: String },
    /// switching (helper thread)
    Busy,
    /// switching or deleting failed
    Failed(String),
}

static FLOW: Mutex<Flow> = Mutex::new(Flow::Idle);
/// size of the previous place, counted in the background (`None`: not counted yet / none)
static PREVIOUS: Mutex<Option<(PathBuf, Option<u64>)>> = Mutex::new(None);
/// the confirmation of "Löschen …" for the previous place is open
static DELETING: AtomicBool = AtomicBool::new(false);
static STARTED: Mutex<Option<Instant>> = Mutex::new(None);

fn set(f: Flow) {
    *FLOW.lock().unwrap() = f;
}

/// The identity of this library and its folders (helper thread: opens the library).
fn library_facts() -> (String, Vec<PathBuf>) {
    match library::db::Db::standard() {
        Ok(db) => (library::library_uid(&db), db.roots().map(|r| r.into_iter().map(|r| PathBuf::from(r.path)).collect()).unwrap_or_default()),
        Err(_) => (String::new(), Vec::new()),
    }
}

/// Starts the check of a picked folder (`None`: back to the standard place) in a helper thread.
fn start_check(ctx: &egui::Context, parent: Option<PathBuf>) {
    set(Flow::Checking);
    let ctx = ctx.clone();
    sysdirs::thread::background("cache-place-check", move || {
        let slow = cache_place::spec().slowcheck.unwrap_or(0);
        if slow > 0 {
            sysdirs::thread::sleep(std::time::Duration::from_millis(slow));
        }
        let (uid, roots) = library_facts();
        let found = match &parent {
            Some(p) => place::check_target(p, &uid, &roots),
            None => {
                // the standard place: nothing to check, only the room
                let root = cache_root::dir_in(cache_root::CacheArea::Previews, None).and_then(|d| d.parent().map(Path::to_path_buf)).unwrap_or_default();
                Ok(place::TargetInfo { free: library::free(&root), folder: root, kind: place::VolumeKind::Internal, existing: false, other_library: false })
            }
        };
        let current = library::cache_move::size_at(cache_root::chosen_place().as_deref());
        set(Flow::Ask { parent, found, current, uid });
        ctx.request_repaint();
    });
}

/// A test run (its own data folder): only there the trace `cache-location test: …` is written.
fn test_run() -> bool {
    std::env::var_os("GRAINEO_DATA_DIR").is_some()
}

/// Switches without moving (an empty cache at the new place) in a helper thread.
fn start_switch(ctx: &egui::Context, parent: Option<(PathBuf, String)>) {
    set(Flow::Busy);
    let ctx = ctx.clone();
    sysdirs::thread::background("cache-place-switch", move || {
        let r = match parent {
            Some((p, uid)) => place::switch_without_move(&p, &uid, false),
            None => place::switch_to_standard(),
        };
        if test_run() {
            eprintln!("cache-location test: switch -> {:?} {}", cache_root::state(), cache_root::root().display());
        }
        set(match r {
            Ok(()) => Flow::Idle,
            Err(e) => Flow::Failed(e),
        });
        *PREVIOUS.lock().unwrap() = None;
        ctx.request_repaint();
    });
}

/// Starts the move of the existing cache (a job of the activity list).
fn start_move(ctx: &egui::Context, parent: Option<PathBuf>, uid: String) {
    set(Flow::Busy);
    let ctx = ctx.clone();
    sysdirs::thread::background("cache-place-move", move || {
        let r = library::cache_move::start(library::cache_move::Plan { to_parent: parent, library_id: uid, library_roots: library_facts().1 });
        if test_run() {
            eprintln!("cache-location test: move -> {:?}", r);
        }
        set(match r {
            Ok(()) => Flow::Idle,
            Err(e) => Flow::Failed(e),
        });
        *PREVIOUS.lock().unwrap() = None;
        ctx.request_repaint();
    });
}

/// The kind of the drive of the place, asked once in a helper thread (a `statfs` on a hanging network drive must not
/// stop the window); until it is known no warning shows.
fn kind_of(ctx: &egui::Context, root: &Path) -> place::VolumeKind {
    static KIND: Mutex<Option<(PathBuf, place::VolumeKind)>> = Mutex::new(None);
    static BUSY: AtomicBool = AtomicBool::new(false);
    if let Some(k) = cache_place::spec().kind {
        return k;
    }
    if let Some((p, k)) = &*KIND.lock().unwrap() {
        if p == root {
            return *k;
        }
    }
    if !BUSY.swap(true, Ordering::SeqCst) {
        let (root, ctx) = (root.to_path_buf(), ctx.clone());
        sysdirs::thread::background("cache-place-kind", move || {
            let k = place::volume_kind(&root);
            *KIND.lock().unwrap() = Some((root, k));
            BUSY.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }
    place::VolumeKind::Internal
}

/// Will "Umziehen" carry the cache over? Not from a place that is not there or belongs to another library: only
/// "Wechseln" is offered then.
fn carries_over(found: &Result<place::TargetInfo, place::TargetError>, current: u64) -> bool {
    let source_ok = !cache_root::is_custom() || (!matches!(cache_root::state(), CacheState::Missing) && !cache_place::mismatch());
    matches!(found, Ok(i) if !i.other_library && !i.existing) && current > 0 && source_ok
}

/// The row "Ort" with its notice and the windows; call it first in the group "Speicherplatz".
pub(super) fn row_and_windows(ui: &mut egui::Ui) {
    if cfg!(target_family = "wasm") {
        return;
    }
    let ctx = ui.ctx().clone();
    let now = STARTED.lock().unwrap().get_or_insert_with(Instant::now).elapsed().as_secs_f64();
    test_steps(&ctx, now);
    // the folder chooser answered
    if let Some(parent) = crate::file_dialog::fetch_one(PICK) {
        if place::allowed_in_run(&parent) {
            start_check(&ctx, Some(parent));
        } else {
            eprintln!("cache-location: ignored in test run");
            set(Flow::Failed("Im Testlauf nicht erlaubt".into()));
        }
    }
    let root = cache_root::root();
    let custom = cache_root::is_custom();
    row(ui, crate::tr("Ort"), None, |ui| {
        crate::help::info(ui, "prefs-ort", "Ort", &crate::help::CACHE_LOCATION);
        // while a place is checked or the cache moves, the place cannot change again: locked, with the reason
        let reason = if library::cache_move::active() {
            Some(crate::tr("Gesperrt, solange der Zwischenspeicher umzieht"))
        } else if !matches!(*FLOW.lock().unwrap(), Flow::Idle | Flow::Failed(_)) {
            Some(crate::tr("Gesperrt, solange der Ort geprüft wird"))
        } else {
            None
        };
        let (standard, change) = lr::locked(ui, reason, |ui| (custom && lr::secondary_button(ui, None, "Standard").clicked(), lr::secondary_button(ui, None, "Ändern …").clicked()));
        if standard && reason.is_none() {
            start_check(&ctx, None);
        }
        if change && reason.is_none() {
            crate::file_dialog::target_folder(&ctx, PICK, |d| d.set_title(crate::tr("Ort des Zwischenspeichers")));
        }
        ui.add_space(lr::PATH_GAP);
        if custom {
            path_text(ui, &root.to_string_lossy(), 320.0);
        } else {
            let r = ui.label(egui::RichText::new(crate::tr("Standard")).color(lr::TEXT_DIM()));
            lr::hover_tip(ui, &r, &root.to_string_lossy());
        }
    });
    // one notice at most
    if custom {
        if matches!(cache_root::state(), CacheState::Missing) {
            warn(ui, crate::tr("Nicht erreichbar"));
        } else if kind_of(&ctx, &root) != place::VolumeKind::Internal {
            warn(ui, crate::tr("Wechsellaufwerk: fehlt es, fehlen Vorschauen und Offline-Kopien."));
        }
    }
    previous_row(ui, &ctx);
    if let Flow::Failed(e) = &*FLOW.lock().unwrap() {
        warn(ui, &crate::menu::i18n::tr_msg(e));
    }
    window(&ctx);
}

fn warn(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).small().color(lr::STATE_WARN())).wrap());
}

/// The old place, while it still holds data: size and "Löschen …".
fn previous_row(ui: &mut egui::Ui, ctx: &egui::Context) {
    let old = {
        let mut p = PREVIOUS.lock().unwrap();
        if p.is_none() {
            // looked up in a helper thread: the old place may be on a network drive that does not answer
            *p = Some((PathBuf::new(), None));
            let c = ctx.clone();
            sysdirs::thread::background("cache-place-previous", move || {
                let found = place::previous_place().map(|o| {
                    let n = place::removable_bytes(&o);
                    (o, Some(n))
                });
                *PREVIOUS.lock().unwrap() = Some(found.unwrap_or((PathBuf::new(), Some(0))));
                c.request_repaint();
            });
        }
        p.clone()
    };
    let Some((old, Some(bytes))) = old.filter(|(p, _)| !p.as_os_str().is_empty()) else { return };
    if bytes == 0 {
        return;
    }
    row(ui, crate::tr("Alter Zwischenspeicher"), None, |ui| {
        if lr::secondary_button(ui, None, "Löschen …").clicked() {
            DELETING.store(true, Ordering::SeqCst);
        }
        let r = ui.label(egui::RichText::new(crate::dialog::size(bytes)).color(lr::TEXT_DIM()));
        lr::hover_tip(ui, &r, &old.to_string_lossy());
    });
    if DELETING.load(Ordering::SeqCst) {
        let answer = crate::dialog::show(
            ctx,
            "cache-location-delete",
            crate::tr("Alten Zwischenspeicher löschen"),
            crate::dialog::WIDTH,
            |ui| {
                crate::dialog::text(ui, &old.to_string_lossy());
                crate::dialog::warning(ui, crate::tr("Vorschauen, Offline-Kopien und Zusammenfügungen bleiben"));
                crate::dialog::chip(ui, &crate::dialog::size(bytes))
            },
            crate::dialog::Buttons::destructive(crate::tr("Löschen"), true),
        );
        match answer {
            crate::dialog::Answer::Open => {}
            crate::dialog::Answer::Cancel => DELETING.store(false, Ordering::SeqCst),
            crate::dialog::Answer::Primary => {
                DELETING.store(false, Ordering::SeqCst);
                let c = ctx.clone();
                sysdirs::thread::background("cache-place-delete", move || {
                    if let Err(e) = place::delete_previous() {
                        set(Flow::Failed(e));
                    }
                    *PREVIOUS.lock().unwrap() = None;
                    c.request_repaint();
                });
            }
        }
    }
}

/// The window after a folder was picked: "Umziehen" carries the cache over, "Ohne Umzug wechseln" starts an empty one.
fn window(ctx: &egui::Context) {
    let (parent, found, current, uid) = match &*FLOW.lock().unwrap() {
        Flow::Ask { parent, found, current, uid } => (parent.clone(), found.clone(), *current, uid.clone()),
        Flow::Checking | Flow::Busy => {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
            return;
        }
        _ => return,
    };
    let usable = matches!(&found, Ok(i) if !i.other_library);
    let moving = carries_over(&found, current);
    let room = match &found {
        Ok(i) if moving => library::cache_move::room_for(i.free, current),
        _ => Ok(()),
    };
    let answer = crate::dialog::show_extra(
        ctx,
        "cache-location",
        crate::tr("Zwischenspeicher wechseln"),
        crate::dialog::WIDTH,
        |ui| {
            let name = parent.as_deref().map_or_else(|| crate::tr("Standard").to_string(), place::drive_name);
            row(ui, crate::tr("Zwischenspeicher"), None, |ui| {
                ui.label(egui::RichText::new(crate::dialog::size(current)).color(lr::TEXT_DIM()));
            });
            match &found {
                Ok(info) => {
                    row(ui, &crate::trf!("Frei auf {v}", v = name), None, |ui| {
                        let free = info.free.map_or_else(|| "?".to_string(), crate::dialog::size);
                        ui.label(egui::RichText::new(free).color(lr::TEXT_DIM()));
                    });
                    if info.other_library {
                        crate::dialog::warning(ui, crate::tr("Enthält Vorschauen einer anderen Bibliothek"));
                    } else if let Err(short) = room {
                        crate::dialog::warning(ui, &crate::trf!("Es fehlen {a} am Ziel", a = crate::dialog::size(short)));
                    } else if moving {
                        crate::dialog::warning(ui, crate::tr("Danach wird der alte Ort gelöscht"));
                    }
                }
                Err(e) => crate::dialog::warning(ui, crate::tr(match e {
                    place::TargetError::Fat32 => "FAT32 wird nicht unterstützt",
                    place::TargetError::Foreign | place::TargetError::Inside => "Ordner wird schon benutzt",
                    place::TargetError::InLibrary => "Liegt in einem Ordner der Bibliothek",
                    place::TargetError::NotWritable => "Nicht beschreibbar",
                    place::TargetError::Missing => "Nicht erreichbar",
                })),
            }
        },
        crate::dialog::Buttons::confirm(crate::tr(if moving { "Umziehen" } else { "Wechseln" }), usable && room.is_ok()),
        moving.then(|| crate::tr("Ohne Umzug wechseln")),
    );
    match answer {
        (crate::dialog::Answer::Open, false) => {}
        (_, true) => start_switch(ctx, parent.map(|p| (p, uid))),
        (crate::dialog::Answer::Cancel, false) => set(Flow::Idle),
        (crate::dialog::Answer::Primary, false) => {
            if moving {
                start_move(ctx, parent, uid)
            } else {
                start_switch(ctx, parent.map(|p| (p, uid)))
            }
        }
    }
}

/// The test hook: the window of the settings without the mouse.
fn test_steps(ctx: &egui::Context, now: f64) {
    let s = cache_place::spec();
    static DONE: [AtomicBool; 4] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
    if let Some((p, at)) = &s.pick {
        if now >= *at && !DONE[0].swap(true, Ordering::SeqCst) {
            let parent = PathBuf::from(p);
            if place::allowed_in_run(&parent) {
                eprintln!("cache-location test: pick -> {p}");
                start_check(ctx, Some(parent));
            } else {
                eprintln!("cache-location: ignored in test run");
            }
        }
    }
    // "confirm" presses the main button of the window (Umziehen, or Wechseln when nothing is carried over),
    // "switch" the button "Ohne Umzug wechseln"
    for (at, key, extra) in [(s.confirm, 1, false), (s.switch, 2, true)] {
        let Some(at) = at else { continue };
        let ask = match &*FLOW.lock().unwrap() {
            Flow::Ask { parent, found, current, uid } => Some((parent.clone(), found.clone(), *current, uid.clone())),
            _ => None,
        };
        let Some((parent, found, current, uid)) = ask else { continue };
        if now < at || DONE[key].swap(true, Ordering::SeqCst) {
            continue;
        }
        let usable = matches!(&found, Ok(i) if !i.other_library);
        let moving = carries_over(&found, current);
        let room = match &found {
            Ok(i) if moving => library::cache_move::room_for(i.free, current),
            _ => Ok(()),
        };
        if !usable || room.is_err() {
            eprintln!("cache-location test: confirm refused (the main button is locked)");
        } else if moving && !extra {
            start_move(ctx, parent, uid);
        } else {
            start_switch(ctx, parent.map(|p| (p, uid)));
        }
    }
    if let Some(at) = s.default {
        if now >= at && !DONE[3].swap(true, Ordering::SeqCst) {
            start_check(ctx, None);
        }
    }
}
