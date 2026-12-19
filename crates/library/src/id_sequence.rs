//! Schema step 23: `file` and `image` never give an id twice.
//!
//! Without `AUTOINCREMENT` SQLite gives the next row `max(rowid) + 1`, so removing the newest photos hands their ids to
//! the next photos added – and whatever hangs on an id outside the database (developed previews, the last developed
//! view, ⌘Z snapshots, move journals, in-memory caches) would meet a different photo. With `AUTOINCREMENT` SQLite
//! remembers the highest id it ever gave in `sqlite_sequence` and never goes below it.
//!
//! `ALTER TABLE` cannot add `AUTOINCREMENT`, so the step rebuilds both tables from their stored definition (every
//! column as it is, ids unchanged), recreates their indexes and triggers, and sets the sequence to the highest id the
//! library is known to have given ([`highest_ever`]). The rows of all other tables are not touched: their foreign keys
//! name the table, not its storage.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

type Result<T> = rusqlite::Result<T>;

/// The tables whose ids are never given twice.
pub(crate) const TABLES: [&str; 2] = ["file", "image"];

fn error(msg: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT), Some(msg))
}

/// The stored `CREATE TABLE` statement of `table`.
fn table_sql(conn: &Connection, table: &str) -> Result<String> {
    conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |r| r.get(0))
}

/// Does `table` already give its ids with `AUTOINCREMENT`?
pub(crate) fn has_autoincrement(conn: &Connection, table: &str) -> Result<bool> {
    Ok(table_sql(conn, table)?.to_ascii_uppercase().contains("AUTOINCREMENT"))
}

/// `sql` (a stored `CREATE TABLE`) as `CREATE TABLE "<new_name>"` whose column `id INTEGER PRIMARY KEY` carries
/// `AUTOINCREMENT`. `None` when the statement does not have that shape.
fn with_autoincrement(sql: &str, new_name: &str) -> Option<String> {
    let open = sql.find('(')?;
    let body = &sql[open..];
    let upper = body.to_ascii_uppercase();
    let key = "INTEGER PRIMARY KEY";
    let at = upper.find(key)?;
    // the column in front of it must be `id` (the first column, right after the opening parenthesis or a comma)
    let before = body[..at].trim_end();
    let column = before.rsplit(['(', ',']).next()?.trim().trim_matches(['"', '`', '[', ']']);
    if !column.eq_ignore_ascii_case("id") {
        return None;
    }
    let end = at + key.len();
    let rest = &upper[end..];
    if !(rest.starts_with(',') || rest.starts_with(' ') || rest.starts_with('\n') || rest.starts_with(')')) {
        return None;
    }
    Some(format!("CREATE TABLE \"{new_name}\" {}{} AUTOINCREMENT{}", &body[..at], &body[at..end], &body[end..]))
}

/// Rebuild `table` with `AUTOINCREMENT` (same columns, same rows, same ids), with its indexes and triggers.
/// Runs inside the caller's transaction; foreign keys must be off (dropping the old table must not cascade).
pub(crate) fn rebuild(conn: &Connection, table: &str) -> Result<()> {
    let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    if fk != 0 {
        return Err(error(format!("{table}: foreign keys are on, the table is not rebuilt")));
    }
    let sql = table_sql(conn, table)?;
    let tmp = format!("{table}_rebuilt");
    let ddl = with_autoincrement(&sql, &tmp).ok_or_else(|| error(format!("{table}: unexpected definition, not rebuilt: {sql}")))?;
    let extra: Vec<String> = conn
        .prepare("SELECT sql FROM sqlite_master WHERE tbl_name = ?1 AND type IN ('index', 'trigger') AND sql IS NOT NULL ORDER BY type, name")?
        .query_map([table], |r| r.get(0))?
        .collect::<Result<_>>()?;
    let cols: Vec<String> = conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}') ORDER BY cid"))?.query_map([], |r| r.get::<_, String>(0))?.map(|c| c.map(|c| format!("\"{c}\""))).collect::<Result<_>>()?;
    let cols = cols.join(", ");
    conn.execute_batch(&format!("DROP TABLE IF EXISTS \"{tmp}\"; {ddl}; INSERT INTO \"{tmp}\"({cols}) SELECT {cols} FROM \"{table}\" ORDER BY id; DROP TABLE \"{table}\"; ALTER TABLE \"{tmp}\" RENAME TO \"{table}\";"))?;
    for s in extra {
        conn.execute_batch(&s)?;
    }
    Ok(())
}

/// Highest file and image id this library is known to have given: the rows, the ids merged photos ever had (`info`),
/// the ids a library it replaced had given (`info`, [`carry_over`]), exports that name their photo, and – for the
/// app's own library – the developed previews and move journals on disk, which outlive removed rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Highest {
    pub file: i64,
    pub image: i64,
}

impl Highest {
    /// The higher of both, per table.
    pub fn max(self, o: Highest) -> Highest {
        Highest { file: self.file.max(o.file), image: self.image.max(o.image) }
    }
}

/// `info` keys: the highest ids a library this one replaced (restore, rebuild) had given. Kept in `info` because a
/// restored backup may come from before schema 23, where `sqlite_sequence` does not exist yet; the migration reads them.
const INFO_FILE: &str = "highest_file_id";
const INFO_IMAGE: &str = "highest_image_id";

fn max_of(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get::<_, Option<i64>>(0)).optional().ok().flatten().flatten().unwrap_or(0)
}

/// Ids in the names of the files of `dir` (`<id>.jpg`, `<id>-<level>.jpg`, `developed-<id>.fp`): the highest one.
fn max_id_in_names(dir: &Path) -> i64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let name = name.strip_prefix("developed-").unwrap_or(name);
            let digits: String = name.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<i64>().ok()
        })
        .max()
        .unwrap_or(0)
}

/// The highest image ID the preview store has files for. The open store knows it from opening on (no walk over its
/// folders at every call); only a store of another folder than the standard one is read from the disk.
fn highest_in_store() -> i64 {
    let folder = crate::preview::store_folder();
    let store = crate::preview::standard_store();
    if store.folder() == folder { store.highest_image() } else { crate::preview::store::highest_image_id(&folder) }
}

/// See [`Highest`]. `path`: the library file; files on disk count only when it is the app's own library.
pub fn highest_ever(conn: &Connection, path: &Path) -> Highest {
    let mut h = Highest {
        file: max_of(conn, "SELECT max(id) FROM file")
            .max(max_of(conn, "SELECT CAST(value AS INTEGER) FROM info WHERE name = 'merge_last_file_id'"))
            .max(max_of(conn, "SELECT seq FROM sqlite_sequence WHERE name = 'file'"))
            .max(max_of(conn, &format!("SELECT CAST(value AS INTEGER) FROM info WHERE name = '{INFO_FILE}'"))),
        image: max_of(conn, "SELECT max(id) FROM image")
            .max(max_of(conn, "SELECT CAST(value AS INTEGER) FROM info WHERE name = 'merge_last_image_id'"))
            .max(max_of(conn, "SELECT max(image) FROM export_link"))
            .max(max_of(conn, "SELECT max(image) FROM exported_file"))
            .max(max_of(conn, "SELECT seq FROM sqlite_sequence WHERE name = 'image'"))
            .max(max_of(conn, &format!("SELECT CAST(value AS INTEGER) FROM info WHERE name = '{INFO_IMAGE}'"))),
    };
    let own = |p: &Path| std::fs::canonicalize(p).ok();
    if own(path).is_some() && own(path) == own(&crate::db_path()) {
        h.file = h.file.max(max_id_in_names(&crate::preview::developed_folder()));
        h.file = h.file.max(max_id_in_names(&crate::preview::merge_result_folder()));
        h.image = h.image.max(highest_in_store());
        h.image = h.image.max(max_id_in_names(&crate::data_dir().join("previews").join("developed")));
        for op in crate::relocate::journals() {
            for c in &op.changes {
                if let crate::relocate::Change::File(id, ..) = c {
                    h.file = h.file.max(*id);
                }
            }
        }
    }
    h
}

/// [`highest_ever`] of the library file at `path`, opened read only (the app's own library also counts its files on
/// disk). Zero when there is no readable library.
pub fn highest_of(path: &Path) -> Highest {
    match Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX) {
        Ok(c) => highest_ever(&c, path),
        Err(_) => Highest::default(),
    }
}

/// The one place for every way a library file takes another one's place (restore of a backup, rebuild, schema 23):
/// `conn` – the new library, which will live at `path` – never gives an id that `previous`, its own rows or the files
/// on disk (when `path` is the app's own library) name. Notes the ids in `info` (read again by [`highest_ever`], also
/// by the schema 23 step of an older backup) and raises the sequences where the tables have them. Returns them.
pub fn carry_over(conn: &Connection, path: &Path, previous: Highest) -> Result<Highest> {
    let h = highest_ever(conn, path).max(previous);
    for (key, v) in [(INFO_FILE, h.file), (INFO_IMAGE, h.image)] {
        if v > 0 {
            conn.execute("INSERT OR REPLACE INTO info(name, value) VALUES(?1, ?2)", params![key, v.to_string()])?;
        }
    }
    raise_all(conn, h)?;
    Ok(h)
}

/// Raise the sequences of both tables (only those that have `AUTOINCREMENT`).
fn raise_all(conn: &Connection, h: Highest) -> Result<()> {
    for (t, v) in [("file", h.file), ("image", h.image)] {
        if has_autoincrement(conn, t)? {
            raise_sequence(conn, t, v)?;
        }
    }
    Ok(())
}

/// Raise the sequence of `table` to at least `at_least` (one row per table in `sqlite_sequence`).
fn raise_sequence(conn: &Connection, table: &str, at_least: i64) -> Result<()> {
    if at_least <= 0 {
        return Ok(());
    }
    if conn.execute("UPDATE sqlite_sequence SET seq = max(seq, ?2) WHERE name = ?1", params![table, at_least])? == 0 {
        conn.execute("INSERT INTO sqlite_sequence(name, seq) VALUES(?1, ?2)", params![table, at_least])?;
    }
    Ok(())
}

/// The step itself, inside the caller's transaction with foreign keys off: rebuild what is not rebuilt yet and set the
/// sequences. Returns them.
pub(crate) fn migrate(conn: &Connection, path: &Path) -> Result<Highest> {
    let h = highest_ever(conn, path);
    for t in TABLES {
        if !has_autoincrement(conn, t)? {
            rebuild(conn, t)?;
        }
    }
    raise_all(conn, h)?;
    for t in TABLES {
        let rows: i64 = conn.query_row("SELECT count(*) FROM sqlite_sequence WHERE name = ?1", [t], |r| r.get(0))?;
        if rows > 1 || !has_autoincrement(conn, t)? {
            return Err(error(format!("{t}: sequence not set up ({rows} rows)")));
        }
    }
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_gets_autoincrement() {
        let sql = "CREATE TABLE file (\n    id           INTEGER PRIMARY KEY,\n    folder INTEGER NOT NULL)";
        assert_eq!(with_autoincrement(sql, "file_rebuilt").unwrap(), "CREATE TABLE \"file_rebuilt\" (\n    id           INTEGER PRIMARY KEY AUTOINCREMENT,\n    folder INTEGER NOT NULL)");
        // renamed by an older migration
        let sql = "CREATE TABLE \"image\" (id INTEGER PRIMARY KEY, file INTEGER)";
        assert_eq!(with_autoincrement(sql, "x").unwrap(), "CREATE TABLE \"x\" (id INTEGER PRIMARY KEY AUTOINCREMENT, file INTEGER)");
        // another column as key: refused
        assert!(with_autoincrement("CREATE TABLE t (file INTEGER PRIMARY KEY, a TEXT)", "x").is_none());
        assert!(with_autoincrement("CREATE TABLE t (id INTEGER PRIMARY KEYS)", "x").is_none());
    }
}
