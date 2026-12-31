//! Numbers of the smart collection window: the photos the whole rule finds, each of its rows alone, and the names a row
//! can choose from. Computed on a background thread with a connection of its own; the window keeps the old numbers
//! until the new ones are there. The rows of the library are read once and again only when the library changed.
//! Submodule of `library_ui`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;
use library::aesthetic::choice::Choice;
use library::db::{Db, Shown};
use library::rule_rows;
use library::rule_values::{names, Named};
use library::search;
use library::smart_counts::{change_number, Basis};

/// Photos shown as thumbnails below the rows.
pub(super) const PICTURES: usize = 12;

/// What the window wants to know.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Wish {
    /// the whole rule (`None`: empty or not understood)
    pub rule: Option<String>,
    /// the rows alone
    pub rows: Vec<String>,
    /// fields whose names are needed
    pub fields: Vec<&'static str>,
}

/// The library the numbers belong to.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Place {
    pub path: PathBuf,
    pub shown: Shown,
    pub aesthetic: Option<Choice>,
    /// RAW+JPEG together: a pair counts once
    pub together: bool,
}

/// Photos of a whole rule.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Hits {
    pub photos: usize,
    /// the newest of them (image ids)
    pub newest: Vec<i64>,
}

struct Done {
    id: u64,
    wish: Wish,
    hits: Option<Hits>,
    rows: HashMap<String, usize>,
    names: HashMap<&'static str, Arc<Vec<Named>>>,
}

/// What the thread keeps between two questions.
struct Kept {
    place: Place,
    db: Db,
    number: i64,
    basis: Basis,
    rows: HashMap<String, usize>,
    names: HashMap<&'static str, Arc<Vec<Named>>>,
}

#[derive(Default)]
pub(super) struct Counter {
    latest: Arc<AtomicU64>,
    done: Arc<Mutex<Option<Done>>>,
    kept: Arc<Mutex<Option<Kept>>>,
    asked: Option<(Place, Wish)>,
    /// photos of the rule asked last, the old ones until then (`None`: nothing counted yet, or there is no rule)
    pub hits: Option<Hits>,
    rows: HashMap<String, usize>,
    names: HashMap<&'static str, Arc<Vec<Named>>>,
    /// the last answer belongs to what was asked last
    current: bool,
}

impl Counter {
    /// Every frame of the window: take a finished answer over, ask anew when the wish changed. Never waits.
    pub fn frame(&mut self, ctx: &egui::Context, place: Place, wish: Wish) {
        if let Some(d) = self.done.try_lock().ok().and_then(|mut d| d.take()) {
            self.names.extend(d.names);
            self.rows.extend(d.rows);
            if d.id == self.latest.load(Ordering::Relaxed) {
                self.hits = d.hits;
                self.current = true;
            }
        }
        if self.asked.as_ref().is_some_and(|(p, w)| *p == place && *w == wish) {
            return;
        }
        self.current = false;
        self.asked = Some((place.clone(), wish.clone()));
        let id = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, done, kept, ctx) = (self.latest.clone(), self.done.clone(), self.kept.clone(), ctx.clone());
        crate::ui_threads::spawn(engine::threads::Lane::Front, move || {
            let outdated = || latest.load(Ordering::Relaxed) != id;
            let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
            if outdated() {
                return;
            }
            match answer(&mut kept, place, wish, id, &outdated) {
                Ok(Some(d)) => {
                    *done.lock().unwrap_or_else(|e| e.into_inner()) = Some(d);
                    ctx.request_repaint();
                }
                Ok(None) => {}
                Err(e) => {
                    *kept = None;
                    engine::log(&format!("smart collection window: not counted: {e}"));
                }
            }
        });
    }

    /// Photos of a row alone, once counted.
    pub fn row(&self, text: &str) -> Option<usize> {
        self.rows.get(text).copied()
    }

    /// Names of a field, once read.
    pub fn names(&self, field: &str) -> Option<Arc<Vec<Named>>> {
        self.names.get(field).cloned()
    }

    /// Does everything shown belong to the rule as it stands?
    pub fn settled(&self) -> bool {
        self.current
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        // whatever still runs stops at its next step
        self.latest.fetch_add(1, Ordering::Relaxed);
    }
}

fn answer(kept: &mut Option<Kept>, place: Place, wish: Wish, id: u64, outdated: &dyn Fn() -> bool) -> Result<Option<Done>, String> {
    if kept.as_ref().is_none_or(|k| k.place != place) {
        *kept = None;
        let db = Db::read_only(&place.path).map_err(|e| e.to_string())?;
        let number = change_number(&db)?;
        let basis = Basis::load(&db, place.shown, place.aesthetic)?;
        *kept = Some(Kept { place, db, number, basis, rows: HashMap::new(), names: HashMap::new() });
    }
    let Some(k) = kept else { return Ok(None) };
    let number = change_number(&k.db)?;
    if number != k.number {
        k.basis = Basis::load(&k.db, k.place.shown, k.place.aesthetic)?;
        k.number = number;
        k.rows.clear();
        k.names.clear();
    }
    let together = k.place.together;
    let context = k.basis.context(&k.db);
    let find = |text: &str| search::evaluate_with(&context, &search::parse(text), outdated);
    let mut done = Done { id, hits: None, rows: HashMap::new(), names: HashMap::new(), wish };
    if let Some(rule) = &done.wish.rule {
        let Some(found) = find(rule) else { return Ok(None) };
        let mut hits: Vec<&library::db::Row> = k.basis.photos(&found, together);
        let photos = hits.len();
        if photos > PICTURES {
            hits.select_nth_unstable_by(PICTURES - 1, |a, b| a.cmp_newest_first(b));
            hits.truncate(PICTURES);
        }
        hits.sort_by(|a, b| a.cmp_newest_first(b));
        done.hits = Some(Hits { photos, newest: hits.iter().map(|z| z.image).collect() });
    }
    for text in &done.wish.rows {
        let n = match k.rows.get(text) {
            Some(n) => *n,
            None => {
                let Some(found) = find(text) else { return Ok(None) };
                let n = k.basis.photos(&found, together).len();
                // (an age counts from now: never kept)
                if !search::holds_age(&search::parse(text)) {
                    k.rows.insert(text.clone(), n);
                }
                n
            }
        };
        done.rows.insert(text.clone(), n);
    }
    for field in done.wish.fields.iter().copied() {
        let list = match k.names.get(field) {
            Some(n) => n.clone(),
            None if outdated() => return Ok(None),
            None => {
                let words = rule_rows::words(field);
                let list = if words.is_empty() {
                    names(&context, field)
                } else {
                    let mut list = Vec::new();
                    for w in words {
                        let Some(found) = find(&format!("{field}:{w}")) else { return Ok(None) };
                        list.push(Named { name: w.to_string(), photos: k.basis.photos(&found, together).len() });
                    }
                    list
                };
                let list = Arc::new(list);
                k.names.insert(field, list.clone());
                list
            }
        };
        done.names.insert(field, list);
    }
    Ok(Some(done))
}
