//! The option "Metadaten in JPEG-Dateien schreiben" in the interface (`library::embed_writer`): the row in Einstellungen →
//! Bibliothek with its question beforehand and the list of the files that were not written, the command of the photo menu,
//! and the rows of the activity list. The counts the interface draws come from the writer's own thread (no database
//! access while drawing).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eframe::egui;

use crate::lr;

/// The question before switching on: the number of files written once (`None`: no question open).
static QUESTION: Mutex<Option<usize>> = Mutex::new(None);
/// The list of the files that were not written is open.
static LIST_OPEN: AtomicBool = AtomicBool::new(false);
/// What the list shows: file, reason (German key), read in the background when the list is opened.
static LIST: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

/// Asks (in the background: the count reads the library) whether to write; the answer comes in [`question`].
fn ask() {
    sysdirs::thread::background("prefs", || {
        let n = library::db::Db::standard().map(|db| library::embed_writer::count_embed(&db.conn)).unwrap_or(0);
        *QUESTION.lock().unwrap_or_else(|e| e.into_inner()) = Some(n);
    });
}

fn open_list() {
    LIST_OPEN.store(true, Ordering::Relaxed);
    sysdirs::thread::background("prefs", || {
        let rows = library::db::Db::standard().map(|db| library::embed_writer::failed(&db)).unwrap_or_default();
        *LIST.lock().unwrap_or_else(|e| e.into_inner()) = rows.into_iter().map(|(_, p, why)| (p, why)).collect();
    });
}

/// The rows of the option in the group "Bearbeitungen" of Einstellungen → Bibliothek, and the windows that belong to them.
pub fn settings_rows(ui: &mut egui::Ui) {
    // test aid (`GRAINEO_EMBED_QUESTION=1` with `GRAINEO_DATA_DIR`): the question opens by itself, once; `=list` opens the
    // list of the files that were not written instead
    static TEST_OPENED: AtomicBool = AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && !TEST_OPENED.load(Ordering::Relaxed) {
        if let Ok(v) = engine::env::var("GRAINEO_EMBED_QUESTION") {
            // the list needs the writer's counts (the row is the way to it), so it opens as soon as there is one
            if v == "list" {
                if library::embed_writer::failed_count() > 0 && !TEST_OPENED.swap(true, Ordering::Relaxed) {
                    open_list();
                }
            } else if !TEST_OPENED.swap(true, Ordering::Relaxed) {
                ask();
            }
        }
    }
    // the counts come from the writer's own thread: a page that is not redrawn would keep showing the old ones
    if library::store::write_embedded() {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
    }
    crate::prefs::separator(ui);
    crate::prefs::row_wide(ui, crate::tr("Metadaten in JPEG-Dateien schreiben"), |ui| {
        crate::help::info(ui, "prefs-embed", crate::tr("Metadaten in Dateien"), &crate::help::EMBED_META);
        let mut on = library::store::write_embedded();
        if !library::safe_replace::supported() {
            // not proven on this system yet: the switch stays off and says why
            lr::locked(ui, Some(&locked_reason()), |ui| crate::prefs::toggle(ui, &mut on));
        } else if crate::prefs::toggle(ui, &mut on) {
            if on {
                ask();
            } else if let Err(e) = library::store::set_write_embedded(false) {
                engine::log(&format!("writeEmbeddedMetadata: {e}"));
            }
        }
    });
    let failed = library::embed_writer::failed_count();
    if failed > 0 && library::store::write_embedded() {
        crate::prefs::row_wide(ui, &crate::trf!("Metadaten nicht geschrieben · {n}", n = crate::library_ui::thousands(failed)), |ui| {
            if lr::secondary_button(ui, None, crate::tr("Liste")).clicked() {
                open_list();
            }
        });
    }
    question(ui.ctx());
    list(ui.ctx());
}

/// Why the switch is locked (tooltip). Short, one reason.
fn locked_reason() -> String {
    crate::tr("Auf diesem System noch nicht geprüft").to_string()
}

fn question(ctx: &egui::Context) {
    let Some(n) = *QUESTION.lock().unwrap_or_else(|e| e.into_inner()) else { return };
    let answer = crate::dialog::show(
        ctx,
        "embed-einschalten",
        crate::tr("Metadaten in JPEG-Dateien schreiben"),
        crate::dialog::WIDTH,
        |ui| {
            ui.add_space(6.0);
            let line = if n == 1 { crate::tr("1 Datei wird geändert. Die Bilddaten bleiben unverändert.").to_string() } else if n > 1 { crate::trf!("{n} Dateien werden geändert. Die Bilddaten bleiben unverändert.", n = crate::library_ui::thousands(n)) } else { crate::tr("Künftige Änderungen werden in die Dateien geschrieben.").to_string() };
            ui.label(egui::RichText::new(line).color(lr::TEXT_DIM()));
        },
        crate::dialog::Buttons::confirm(crate::tr("Schreiben"), true),
    );
    match answer {
        crate::dialog::Answer::Open => {}
        crate::dialog::Answer::Cancel => *QUESTION.lock().unwrap_or_else(|e| e.into_inner()) = None,
        crate::dialog::Answer::Primary => {
            *QUESTION.lock().unwrap_or_else(|e| e.into_inner()) = None;
            sysdirs::thread::background("prefs", || {
                let _user = library::conn::as_user();
                let r = library::store::set_write_embedded(true).and_then(|_| library::db::Db::standard().map_err(|e| e.to_string()).and_then(|db| library::embed_writer::queue_all_embed(&db)));
                if let Err(e) = r {
                    engine::log(&format!("writeEmbeddedMetadata: {e}"));
                }
            });
        }
    }
}

/// The files that were not written, each with its reason and the way to the file.
fn list(ctx: &egui::Context) {
    if !LIST_OPEN.load(Ordering::Relaxed) {
        return;
    }
    let rows = LIST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let answer = crate::dialog::show(
        ctx,
        "embed-liste",
        crate::tr("Metadaten nicht geschrieben"),
        crate::dialog::WIDTH,
        |ui| {
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for (path, why) in &rows {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    lr::split_row(
                        ui,
                        28.0,
                        0.0,
                        |ui| {
                            // one label: the name, the reason in one word behind it (two labels of one row overlapped)
                            ui.label(egui::RichText::new(format!("{name} · {}", crate::tr(why))).color(lr::TEXT()));
                        },
                        |ui| {
                            if lr::secondary_button(ui, None, crate::tr(crate::system::show_label())).clicked() {
                                crate::system::show(path);
                            }
                        },
                    );
                }
            });
        },
        crate::dialog::Buttons::close(),
    );
    if answer != crate::dialog::Answer::Open {
        LIST_OPEN.store(false, Ordering::Relaxed);
    }
}

/// "Metadaten in Dateien schreiben" of the photo menu: the files of these images are queued (the writer takes them after a
/// few seconds, like every other change).
pub fn queue_images(images: Vec<i64>) {
    sysdirs::thread::background("embed", move || {
        let _user = library::conn::as_user();
        let Ok(db) = library::db::Db::standard() else { return };
        for image in images {
            if let Ok(file) = db.conn.query_row("SELECT file FROM image WHERE id = ?1", [image], |r| r.get::<_, i64>(0)) {
                if let Err(e) = library::embed_writer::queue_now(&db.conn, file) {
                    engine::log(&format!("embed queue: {e}"));
                }
            }
        }
    });
}

/// Test hook `GRAINEO_EMBED_TEST="rate=<stars>@<s>;rate=<stars>@<s>"` (with `GRAINEO_DATA_DIR`; the crash and touch parts of the
/// same variable belong to `library::safe_replace`): at these seconds every photo of the library gets these stars through
/// the library's own rating and queueing path, in the background (like a click on the stars would, without the keyboard).
fn test_tick() {
    static STATE: Mutex<Option<(sysdirs::clock::Instant, Vec<(u8, f64)>)>> = Mutex::new(None);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(spec) = engine::env::var("GRAINEO_EMBED_TEST") else { return };
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let (start, list) = g.get_or_insert_with(|| {
        let list = spec.split(';').filter_map(|p| p.strip_prefix("rate=")).filter_map(|p| p.split_once('@').and_then(|(n, s)| Some((n.trim().parse().ok()?, s.trim().parse().ok()?)))).collect();
        (sysdirs::clock::Instant::now(), list)
    });
    let t = start.elapsed().as_secs_f64();
    if let Some(i) = list.iter().position(|(_, s)| t >= *s) {
        let (stars, _) = list.remove(i);
        sysdirs::thread::background("embed-test", move || {
            match rate_all(stars) {
                Ok(n) => eprintln!("embed test: {n} photos rated {stars}"),
                Err(e) => eprintln!("embed test: rating {stars} failed: {e}"),
            }
        });
    }
}

/// Every photo of the library gets `stars` and its outputs are queued, as the click on the stars does it (the user's
/// connection class: a background one may not write outside `write_block`). Returns the number of photos.
fn rate_all(stars: u8) -> Result<usize, String> {
    let _user = library::conn::as_user();
    let db = library::db::Db::standard().map_err(|e| e.to_string())?;
    let rows: Vec<(i64, i64)> = db.conn.prepare("SELECT id, file FROM image WHERE copy IS NULL").and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()).map_err(|e| e.to_string())?;
    let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    db.set_rating(&ids, Some(stars), None, None).map_err(|e| e.to_string())?;
    for (_, file) in &rows {
        library::sync::write_sidecar(&db, *file)?;
    }
    Ok(rows.len())
}

#[cfg(test)]
mod tests {
    /// The hook runs in a background thread: its rating arrives there as well (it was refused, and success reported).
    #[test]
    fn the_test_rating_is_written_from_a_background_thread() {
        let rated = std::thread::spawn(|| {
            let _class = library::conn::run_as(library::conn::Class::Background);
            super::rate_all(4)
        });
        rated.join().unwrap().unwrap();
    }
}

/// The rows of the activity list: what waits to be written, and what could not be.
pub fn activity_tasks(v: &mut Vec<crate::activity::Task>) {
    use crate::activity::{Rank, Task};
    test_tick();
    let waiting = library::embed_writer::waiting();
    if waiting > 0 {
        let row = crate::activity_row::Row::new(crate::tr("Metadaten in Dateien")).left(waiting);
        v.push(Task::new(Rank::Previews, crate::trf!("Metadaten in Dateien · {n}", n = crate::library_ui::thousands(waiting))).with_row(row));
    }
    let failed = library::embed_writer::failed_count();
    if failed > 0 {
        let row = crate::activity_row::Row::new(crate::tr("Metadaten nicht geschrieben")).left(failed);
        v.push(Task::new(Rank::Library, crate::trf!("Metadaten nicht geschrieben · {n}", n = crate::library_ui::thousands(failed))).with_row(row));
    }
}
