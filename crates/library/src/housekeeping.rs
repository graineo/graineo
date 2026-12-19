//! Housekeeping at startup: nothing the app writes for itself grows without bound.
//!
//! - `reports/`: the run reports of the library jobs (`<kind>-<time>.json`, `lr-handover-<time>.txt`,
//!   `sidecar-import-<time>.txt`) – the newest [`KEEP_REPORTS_PER_KIND`] of every kind stay, so the newest result of
//!   every kind ("Show report", Lightroom state) is always there.
//! - `journal/`: the journals of "Move to …" (`<id>.json`) – finished ones are cut to the newest
//!   [`KEEP_FINISHED_MOVES`]; open ones (`planned`, `running`, `rolling_back`, `cleanup`, `undoing`) and anything
//!   unreadable are never touched.
//! - the unpacked film data of older app versions in the cache folder (`spektrafilm-<version>-<size>`).
//!
//! Every removal is checked against the canonical root of its folder (regular file or folder, never a link, the
//! expected name pattern, directly inside the root). Runs in a background thread ([`run`]); errors go to the log.

use std::path::{Path, PathBuf};

/// Reports kept per kind. The newest one is what "Show report" and the Lightroom state read; 20 leave a few weeks
/// of history for a look back at earlier runs (a sync runs several times a day) at a few hundred kilobytes.
pub const KEEP_REPORTS_PER_KIND: usize = 20;

/// Finished move journals kept. Undo (⌘Z) only reaches moves of the running session, so older journals serve no
/// purpose; 20 match the finished import journals ([`crate::import_journal`]).
pub const KEEP_FINISHED_MOVES: usize = 20;

/// States of a move journal that are over; every other state is open (resumed at startup) and stays.
const FINISHED_MOVE: &[&str] = &["done", "undone", "failed"];

/// The canonical root of a folder the housekeeping may remove from, or `None` (missing, a link, or too shallow:
/// `/`, a volume root, the home folder).
fn root_of(dir: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let c = sysdirs::simplify(&std::fs::canonicalize(dir).ok()?);
    let home = sysdirs::home().and_then(|h| std::fs::canonicalize(h).ok()).map(|h| sysdirs::simplify(&h));
    (c.components().count() >= 4 && Some(&c) != home.as_ref()).then_some(c)
}

/// May this entry go? Not a link, a file (`dir == false`) or folder (`dir == true`), directly inside `root`.
fn removable(root: &Path, path: &Path, dir: bool) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    let ft = meta.file_type();
    if ft.is_symlink() || (dir && !ft.is_dir()) || (!dir && !ft.is_file()) {
        return false;
    }
    std::fs::canonicalize(path).map(|c| sysdirs::simplify(&c)).is_ok_and(|c| c.parent() == Some(root))
}

/// `<kind>-<time>.<json|txt>` → (kind, time); anything else is not a report.
fn report_name(name: &str) -> Option<(&str, u64)> {
    let stem = name.strip_suffix(".json").or_else(|| name.strip_suffix(".txt"))?;
    let (kind, time) = stem.rsplit_once('-')?;
    let ok_kind = !kind.is_empty() && kind.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !ok_kind || time.is_empty() || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((kind, time.parse().ok()?))
}

/// Cuts the reports to the newest `keep` per kind. Returns: files removed.
pub fn trim_reports(dir: &Path, keep: usize) -> usize {
    let Some(root) = root_of(dir) else { return 0 };
    let Ok(rd) = std::fs::read_dir(&root) else { return 0 };
    let mut by_kind: std::collections::HashMap<String, Vec<(u64, PathBuf)>> = Default::default();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some((kind, time)) = report_name(&name) {
            by_kind.entry(kind.to_string()).or_default().push((time, e.path()));
        }
    }
    let mut n = 0;
    for (_, mut v) in by_kind {
        v.sort_by(|a, b| b.cmp(a));
        for (_, p) in v.into_iter().skip(keep.max(1)) {
            if removable(&root, &p, false) {
                match std::fs::remove_file(&p) {
                    Ok(()) => n += 1,
                    Err(e) => engine_log(&format!("housekeeping: {}: {e}", p.display())),
                }
            }
        }
    }
    n
}

/// Cuts the finished move journals (`<digits>.json` with a finished state) to the newest `keep`. Open and
/// unreadable journals and everything else in the folder stay. Returns: files removed.
pub fn trim_move_journals(dir: &Path, keep: usize) -> usize {
    let Some(root) = root_of(dir) else { return 0 };
    let Ok(rd) = std::fs::read_dir(&root) else { return 0 };
    let mut finished: Vec<(u128, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json").filter(|i| !i.is_empty() && i.len() <= 38 && i.bytes().all(|b| b.is_ascii_digit())) else { continue };
        let Ok(id) = id.parse::<u128>() else { continue };
        let p = e.path();
        let Some(status) = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["status"].as_str().map(str::to_string)) else { continue };
        // journals of 1.0 carry German states: the same translation as the reader (`relocate`)
        let status = legacy_names::translate(legacy_names::files::JOURNAL_STATUS, &status);
        if FINISHED_MOVE.contains(&status) {
            finished.push((id, p));
        }
    }
    finished.sort_by(|a, b| b.0.cmp(&a.0));
    let mut n = 0;
    for (_, p) in finished.into_iter().skip(keep) {
        if removable(&root, &p, false) {
            match std::fs::remove_file(&p) {
                Ok(()) => n += 1,
                Err(e) => engine_log(&format!("housekeeping: {}: {e}", p.display())),
            }
        }
    }
    n
}

/// Removes the unpacked film data of other app versions (`spektrafilm-<version>-<size>` folders in `cache`) except
/// `current` (the folder name of the running version). Unpack folders in progress, other names and links stay.
/// Returns: folders removed.
pub fn trim_film_data(cache: &Path, current: &str) -> usize {
    let Some(root) = root_of(cache) else { return 0 };
    let Ok(rd) = std::fs::read_dir(&root) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == current || !is_film_data_name(&name) {
            continue;
        }
        let p = e.path();
        if !removable(&root, &p, true) {
            continue;
        }
        // remove_dir_all removes links inside as links, never what they point to
        match std::fs::remove_dir_all(&p) {
            Ok(()) => n += 1,
            Err(e) => engine_log(&format!("housekeeping: {}: {e}", p.display())),
        }
    }
    n
}

/// `spektrafilm-<version>-<size>`: version of digits, dots, letters and `+`/`-`, size in digits; not
/// `spektrafilm-unpack-<pid>` (an unpack in progress).
fn is_film_data_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("spektrafilm-") else { return false };
    let Some((version, size)) = rest.rsplit_once('-') else { return false };
    !version.is_empty()
        && version.as_bytes()[0].is_ascii_digit()
        && version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
        && !size.is_empty()
        && size.bytes().all(|b| b.is_ascii_digit())
}

/// Failures of this pass, handed to the caller's log by [`run`].
static FAILURES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn engine_log(s: &str) {
    FAILURES.lock().unwrap_or_else(|e| e.into_inner()).push(s.to_string());
}

/// The startup pass for this installation: translates old report names once ([`legacy_names::files`]), cuts
/// reports and finished move journals. The film data belong to the engine; the caller passes their place
/// (`film`: cache folder and the current folder name). Returns: one line per action for the log.
pub fn run(film: Option<(PathBuf, String)>) -> Vec<String> {
    let mut v = Vec::new();
    let reports = crate::data_dir().join("reports");
    let pass = legacy_names::files::translate_reports(&reports, &crate::data_dir().join(legacy_names::files::REPORTS_TRANSLATED_MARK));
    if pass.parsed > 0 {
        v.push(format!("housekeeping: reports checked for old names: {} read, {} translated, {} failed", pass.parsed, pass.translated, pass.failed));
    }
    let n = trim_reports(&reports, KEEP_REPORTS_PER_KIND);
    if n > 0 {
        v.push(format!("housekeeping: {n} old reports removed"));
    }
    let n = trim_move_journals(&crate::relocate::journal_folder(), KEEP_FINISHED_MOVES);
    if n > 0 {
        v.push(format!("housekeeping: {n} finished move journals removed"));
    }
    if let Some((cache, current)) = film {
        let n = trim_film_data(&cache, &current);
        if n > 0 {
            v.push(format!("housekeeping: film data of {n} older versions removed"));
        }
    }
    v.append(&mut FAILURES.lock().unwrap_or_else(|e| e.into_inner()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-housekeeping-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn report_names() {
        let cases = [
            ("sync-1700000000.json", Some(("sync", 1700000000))),
            ("lr-handover-17.txt", Some(("lr-handover", 17))),
            ("sidecar-import-5.txt", Some(("sidecar-import", 5))),
            ("sync_full-3.json", Some(("sync_full", 3))),
            ("notes.txt", None),
            ("sync-.json", None),
            ("-5.json", None),
            ("Sync-5.json", None),
            ("sync-5.json.tmp", None),
            (".names-translated", None),
        ];
        for (n, want) in cases {
            assert_eq!(report_name(n), want, "{n}");
        }
    }

    #[test]
    fn reports_keep_the_newest_per_kind() {
        let d = tmp("reports");
        for t in 0..300u64 {
            std::fs::write(d.join(format!("sync-{}.json", 1000 + t)), "{}").unwrap();
        }
        for t in 0..30u64 {
            std::fs::write(d.join(format!("lr-handover-{}.txt", 1000 + t)), "x").unwrap();
        }
        std::fs::write(d.join("check-5.json"), "{}").unwrap(); // the only one of its kind: always stays
        std::fs::write(d.join("own-notes.md"), "x").unwrap(); // foreign name: stays
        std::fs::create_dir(d.join("sync-1.json")).unwrap(); // a folder with a report name: stays
        let n = trim_reports(&d, 20);
        assert_eq!(n, 280 + 10);
        let left = names(&d);
        assert_eq!(left.iter().filter(|n| n.starts_with("sync-") && n.as_str() != "sync-1.json").count(), 20);
        assert!(left.contains(&"sync-1299.json".to_string()) && left.contains(&"sync-1280.json".to_string()) && !left.contains(&"sync-1279.json".to_string()));
        assert_eq!(left.iter().filter(|n| n.starts_with("lr-handover-")).count(), 20);
        for keep in ["check-5.json", "own-notes.md", "sync-1.json", "lr-handover-1029.txt"] {
            assert!(left.contains(&keep.to_string()), "{keep}");
        }
        assert_eq!(trim_reports(&d, 20), 0, "a second pass finds nothing");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed_or_removed() {
        let d = tmp("links");
        let outside = tmp("links-outside");
        let victim = outside.join("sync-1.json");
        std::fs::write(&victim, "{}").unwrap();
        std::os::unix::fs::symlink(&victim, d.join("sync-1.json")).unwrap();
        std::fs::write(d.join("sync-2.json"), "{}").unwrap();
        // the report folder itself as a link: nothing at all
        let linked = outside.join("reports-link");
        std::os::unix::fs::symlink(&d, &linked).unwrap();
        assert_eq!(trim_reports(&linked, 1), 0);
        assert_eq!(trim_reports(&d, 1), 0, "the older entry is a link: stays");
        assert!(victim.exists() && d.join("sync-1.json").symlink_metadata().is_ok());
        // film data: a link with the pattern of an old version stays, and so does its target
        let film_target = outside.join("data");
        std::fs::create_dir(&film_target).unwrap();
        std::fs::write(film_target.join("f"), "x").unwrap();
        std::os::unix::fs::symlink(&film_target, d.join("spektrafilm-1.0.0-5")).unwrap();
        assert_eq!(trim_film_data(&d, "spektrafilm-9.9.9-5"), 0);
        assert!(film_target.join("f").exists());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn open_move_journals_are_never_touched() {
        let d = tmp("journal");
        let write = |id: u64, status: &str| std::fs::write(d.join(format!("{id}.json")), serde_json::json!({"id": id.to_string(), "status": status}).to_string()).unwrap();
        for id in 0..100u64 {
            write(1000 + id, if id % 3 == 0 { "undone" } else { "done" });
        }
        write(10, "failed");
        write(11, "fertig"); // 1.0: finished, goes
        write(12, "rueckgaengig"); // 1.0: finished, goes
        write(8, "laeuft"); // 1.0: open, stays
        write(9, "aufraeumen"); // 1.0: open, stays
        // old and open: all stay
        for (id, s) in [(1, "running"), (2, "planned"), (3, "rolling_back"), (4, "cleanup"), (5, "undoing"), (6, "something_new")] {
            write(id, s);
        }
        std::fs::write(d.join("7.json"), "{ torn").unwrap();
        std::fs::create_dir(d.join("move-jobs")).unwrap();
        std::fs::write(d.join("move-jobs/1.json"), r#"{"status":"done"}"#).unwrap();
        std::fs::write(d.join("notes.json"), r#"{"status":"done"}"#).unwrap();
        let n = trim_move_journals(&d, 20);
        assert_eq!(n, 83);
        let left = names(&d);
        for keep in ["8.json", "9.json", "1.json", "2.json", "3.json", "4.json", "5.json", "6.json", "7.json", "move-jobs", "notes.json", "1099.json", "1080.json"] {
            assert!(left.contains(&keep.to_string()), "{keep}");
        }
        assert!(!left.contains(&"1079.json".to_string()) && !left.contains(&"10.json".to_string()) && !left.contains(&"11.json".to_string()) && !left.contains(&"12.json".to_string()));
        assert!(d.join("move-jobs/1.json").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_film_data_of_other_versions_goes() {
        let d = tmp("film");
        for n in ["spektrafilm-1.9.4-25000000", "spektrafilm-1.10.0-25100000", "spektrafilm-1.10.1-test.3.fast-25100000", "spektrafilm-1.10.1-25200000", "spektrafilm-unpack-123", "spektrafilm-own", "previews", "spp"] {
            std::fs::create_dir(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("complete"), "").unwrap();
        }
        std::fs::write(d.join("spektrafilm-0.1.0-5"), "a file").unwrap();
        let n = trim_film_data(&d, "spektrafilm-1.10.1-25200000");
        assert_eq!(n, 3);
        assert_eq!(names(&d), ["previews", "spektrafilm-0.1.0-5", "spektrafilm-1.10.1-25200000", "spektrafilm-own", "spektrafilm-unpack-123", "spp"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The old-name translation reads the reports once per installation, not at every start.
    #[test]
    fn reports_are_parsed_once_per_installation() {
        let d = tmp("translate");
        std::fs::write(d.join("abgleich-5.json"), r#"{"kind":"abgleich"}"#).unwrap();
        for t in 100..150 {
            std::fs::write(d.join(format!("sync-{t}.json")), r#"{"kind":"sync"}"#).unwrap();
        }
        let mark = d.with_extension("mark");
        let first = legacy_names::files::translate_reports(&d, &mark);
        assert_eq!((first.parsed, first.translated), (51, 1));
        assert!(d.join("sync-5.json").exists() && !d.join("abgleich-5.json").exists());
        let second = legacy_names::files::translate_reports(&d, &mark);
        assert_eq!(second.parsed, 0, "no parsing at the next start");
        // the marker never counts as a report
        assert_eq!(trim_reports(&d, 1), 50);
        assert!(mark.exists());
        assert!(!names(&d).iter().any(|n| n.starts_with('.')), "nothing of the pass stays in reports/");
        std::fs::remove_dir_all(&d).unwrap();
        let _ = std::fs::remove_file(&mark);
    }

    /// A failed rewrite leaves the marker unwritten: the next start tries again.
    #[cfg(unix)]
    #[test]
    fn marker_only_after_every_rewrite_succeeded() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("translate-fail");
        std::fs::write(d.join("abgleich-5.json"), r#"{"kind":"abgleich"}"#).unwrap();
        let mark = d.with_extension("mark");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let first = legacy_names::files::translate_reports(&d, &mark);
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((first.translated, first.failed), (0, 1));
        assert!(!mark.exists());
        let second = legacy_names::files::translate_reports(&d, &mark);
        assert_eq!((second.parsed, second.translated, second.failed), (1, 1, 0));
        assert!(mark.exists() && d.join("sync-5.json").exists());
        std::fs::remove_dir_all(&d).unwrap();
        let _ = std::fs::remove_file(&mark);
    }
}
