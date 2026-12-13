//! Reviewing series with their default choice – one rule for "Alle ungesichteten übernehmen …" (every series not
//! reviewed yet among the shown tiles, in one step) and ⌘↩ in the comparison (the series compared):
//!
//! - the suggested best photo (`library::series_quality::suggest`, the comparison's "Vorschlag") becomes the cover; a
//!   series without a suggestion (not measured yet, two photos almost equal, an exposure bracket) keeps its cover, and
//!   so does a series whose cover the user chose (↩, tournament, menu) – `library::series::review_all`;
//! - the series is marked reviewed (`library::series::review_all`): it becomes the user's and collapses with the
//!   default setting.
//!
//! Nothing is rejected, rated, taken out or deleted. A question with the number first; one ⌘Z takes all back.
//! The scope is what the view shows (the source and its filters): the stacks with a tile there.
//!
//! Submodule of `library_ui` (accesses its fields).

use super::*;
use library::series as ser;
use library::series_quality as sq;

/// One series to take over: its id, an exposure bracket (no suggestion there, as in the comparison), its photos as
/// the comparison has them (image, file, stars, flag) and the measurements the caller already has (the comparison's,
/// by file; they win over the stored ones, so ⌘↩ sets the suggestion that was shown).
#[derive(Clone, Debug)]
pub(super) struct Take {
    pub id: i64,
    pub bracket: bool,
    pub photos: Vec<(i64, i64, u8, i8)>,
    pub known: HashMap<i64, sq::Quality>,
}

/// The cover a series gets: the suggestion of the comparison from the stored measurements, `None` (keep the cover)
/// without one. Pure (tests).
pub(super) fn default_cover(t: &Take, quality: &HashMap<i64, sq::Quality>) -> Option<i64> {
    if t.bracket {
        return None;
    }
    let cands: Vec<sq::Candidate> = t.photos.iter().map(|&(_, file, stars, flag)| sq::Candidate { quality: quality.get(&file).copied(), stars, flag }).collect();
    sq::suggest(&cands).best.map(|i| t.photos[i].0)
}

/// Background part: measurements from the library, the covers, then all series in one transaction.
fn run(db: &Db, takes: &[Take]) -> Result<(ser::Change, usize), String> {
    let files: Vec<i64> = takes.iter().flat_map(|t| t.photos.iter().map(|p| p.1)).collect();
    let mut quality = sq::load(&db.conn, &files);
    for t in takes {
        quality.extend(t.known.iter().map(|(&f, &q)| (f, q)));
    }
    let plan: Vec<(i64, Option<i64>)> = takes.iter().map(|t| (t.id, default_cover(t, &quality))).collect();
    ser::review_all(db, &plan)
}

impl LibraryView {
    /// Stacks (indices) of the open series among the shown tiles: the scope of the command.
    pub(super) fn open_series_shown(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.series.marks.values().map(|m| m.stack).filter(|&k| self.series.stacks[k].is_series() && self.series.stacks[k].reviewed.is_none()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The command (button in the view "Serien", menu Foto): asks first; with no open series shown it says why.
    pub(super) fn series_accept_request(&mut self, actions: &mut Vec<Action>) {
        let open: Vec<i64> = self.open_series_shown().into_iter().map(|k| self.series.stacks[k].id).collect();
        if open.is_empty() {
            actions.push(Action::Status(crate::tr("Keine ungesichteten Serien in dieser Ansicht").into()));
            return;
        }
        self.series.accept_ask = Some(open);
    }

    /// The question (number, what happens) and, on yes, the run in the background as one ⌘Z step.
    pub(super) fn series_accept_dialog(&mut self, ctx: &egui::Context) {
        let Some(ids) = &self.series.accept_ask else { return };
        let n = ids.len();
        let title = if n == 1 { crate::tr("1 ungesichtete Serie übernehmen?").to_string() } else { crate::trf!("{n} ungesichtete Serien übernehmen?", n = thousands(n)) };
        let a = crate::dialog::show(
            ctx,
            "serien-uebernehmen",
            &title,
            440.0,
            |ui| {
                crate::dialog::text(ui, crate::tr("Je Serie wird das vorgeschlagene beste Foto Titelfoto (ohne Vorschlag bleibt das bisherige), dann gilt sie als gesichtet und klappt zu."));
                ui.add_space(4.0);
                crate::dialog::text(ui, crate::tr("Nichts wird abgelehnt, gelöscht oder aus einer Serie genommen; Sterne und Markierungen bleiben. ⌘Z nimmt alles zurück."));
            },
            crate::dialog::Buttons::confirm(crate::tr("Übernehmen"), true),
        );
        match a {
            crate::dialog::Answer::Primary => {
                let ids = self.series.accept_ask.take().unwrap_or_default();
                self.series_accept(ids);
            }
            crate::dialog::Answer::Cancel => self.series.accept_ask = None,
            crate::dialog::Answer::Open => {}
        }
    }

    /// Take over the series `ids` (still open): marked reviewed at once in the grid, written in the background.
    pub(super) fn series_accept(&mut self, ids: Vec<i64>) {
        let n = ids.len();
        let label = if n == 1 { crate::tr("1 Serie übernommen").to_string() } else { crate::trf!("{n} Serien übernommen", n = thousands(n)) };
        self.series_review(ids, &HashMap::new(), label);
    }

    /// Review the series `ids` not reviewed yet with their default cover ([`default_cover`]; a cover the user chose
    /// stays): marked reviewed at once in the grid, written in the background as one ⌘Z step. `known`: measurements
    /// the caller already has (by file). Returns the number of series taken.
    pub(super) fn series_review(&mut self, ids: Vec<i64>, known: &HashMap<i64, sq::Quality>, label: String) -> usize {
        let collapse = library::settings::value("stackCollapse").as_str() != Some("never");
        let mut takes = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(k) = self.series.stacks.iter().position(|s| s.id == id && s.reviewed.is_none()) else { continue };
            let Some((images, _)) = self.compare_series_images(id) else { continue };
            let photos: Vec<(i64, i64, u8, i8)> = images.iter().filter_map(|b| self.index.get(b).map(|&i| &self.rows[i])).map(|z| (z.image, z.file, z.stars, z.flag)).collect();
            let known = photos.iter().filter_map(|p| known.get(&p.1).map(|q| (p.1, *q))).collect();
            takes.push(Take { id, bracket: self.series.stacks[k].kind == ser::Kind::Bracket, photos, known });
            let s = &mut self.series.stacks[k];
            s.reviewed = Some(library::now());
            if collapse {
                s.collapsed = true;
            }
        }
        if takes.is_empty() {
            return 0;
        }
        self.refilter = true;
        let n = takes.len();
        self.series_change(move |db| run(db, &takes).map(|(c, _)| c), label);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(sharpness: f32) -> sq::Quality {
        sq::Quality { sharpness, ..Default::default() }
    }

    #[test]
    fn default_cover_is_the_suggestion_or_nothing() {
        let t = Take { id: 1, bracket: false, photos: vec![(10, 100, 0, 0), (11, 101, 0, 0), (12, 102, 0, 0)], known: HashMap::new() };
        let mut quality: HashMap<i64, sq::Quality> = [(100, q(10.0)), (101, q(80.0)), (102, q(20.0))].into_iter().collect();
        assert_eq!(default_cover(&t, &quality), Some(11), "the sharpest is suggested");
        // a bracket gets no suggestion (as in the comparison)
        assert_eq!(default_cover(&Take { bracket: true, ..t.clone() }, &quality), None);
        // a photo not measured yet: no suggestion, the cover stays
        quality.remove(&102);
        assert_eq!(default_cover(&t, &quality), None);
    }

    /// ⌘↩ and "Alle ungesichteten übernehmen" share one rule: with or without the user's own choice, with or without
    /// a suggestion, an exposure bracket → the expected cover; one ⌘Z takes covers and "reviewed" back together.
    #[test]
    fn review_sets_the_suggestion_unless_the_user_chose() {
        let p = sysdirs::temp_dir().join(format!("graineo-series-accept-{}.sqlite", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_file(&p);
        let db = Db::open(&p).unwrap();
        db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1,'/x/','x','own'); INSERT INTO folder(id, root, path) VALUES(1,1,'');").unwrap();
        // four series of three photos (ids 10·k + 1..3), hours apart
        for k in 1..=4i64 {
            for i in 1..=3i64 {
                let id = 10 * k + i;
                db.conn
                    .execute_batch(&format!("INSERT INTO file(id, folder, name, format, camera, capture_time) VALUES({id}, 1, 'IMG_{id}.JPG', 'JPG', 'Cam', '2024-05-11T1{k}:00:0{i}')"))
                    .unwrap();
                db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [id]).unwrap();
            }
        }
        ser::regroup(&db, false, &|| false).unwrap();
        let stack = |first: i64| ser::stack_of(&db.conn, first).unwrap().unwrap();
        let get = |id: i64| ser::get(&db.conn, id).unwrap().unwrap();
        let photos = |k: i64| (1..=3).map(|i| (10 * k + i, 10 * k + i, 0u8, 0i8)).collect::<Vec<_>>();
        // photo 2 of each series is the sharpest; series 4 is a bracket; series 3 is not measured (no suggestion)
        let mut known = HashMap::new();
        for k in [1, 2, 4] {
            for i in 1..=3 {
                known.insert(10 * k + i, q(if i == 2 { 90.0 } else { 10.0 }));
            }
        }
        // series 2: the user chose photo 3 (↩ in the comparison) before ⌘↩
        ser::set_cover(&db, stack(21), 23).unwrap();
        db.conn.execute("UPDATE stack SET kind = 'bracket' WHERE id = ?1", [stack(41)]).unwrap();
        let takes: Vec<Take> = [(1, false), (2, false), (3, false), (4, true)]
            .into_iter()
            .map(|(k, bracket)| Take { id: stack(10 * k + 1), bracket, photos: photos(k), known: known.iter().filter(|(f, _)| **f / 10 == k).map(|(f, q)| (*f, *q)).collect() })
            .collect();
        let (change, n) = run(&db, &takes).unwrap();
        assert_eq!(n, 4);
        let table = [
            (11, 12, "own choice: none, suggestion: photo 2 → photo 2"),
            (21, 23, "own choice photo 3, suggestion photo 2 → stays photo 3"),
            (31, 31, "no suggestion (not measured) → the cover stays"),
            (41, 41, "exposure bracket → no suggestion, the cover stays"),
        ];
        for (first, want, why) in table {
            let s = get(stack(first));
            assert_eq!(s.top(), want, "{why}");
            assert!(s.reviewed.is_some(), "{why}: reviewed");
        }
        // one ⌘Z: covers and "reviewed" back together
        ser::restore(&db, &change).unwrap();
        for (first, want) in [(11, 11), (21, 23), (31, 31), (41, 41)] {
            let s = get(stack(first));
            assert_eq!((s.top(), s.reviewed), (want, None), "after ⌘Z: series {first}");
        }
        drop(db);
        let _ = sysdirs::vfs::remove_file(&p);
    }
}
