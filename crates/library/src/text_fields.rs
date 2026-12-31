//! The descriptive texts of the catalogue ([`crate::meta_fields`]) in the library: what graineo set and what the
//! files say. One read path ([`values`], [`sort_keys`]) over two owners:
//! - set in graineo (Info panel, Lightroom import, sidecar import): title in `image_meta.title`, description in
//!   `image.caption`, copyright in `image.copyright`, every other editable field in `image_field` (key = field key;
//!   added without a version step). Per image (a virtual copy has its own texts). Every write returns the values
//!   before, for ⌘Z.
//! - read from the file (XMP, IPTC-IIM, EXIF; [`crate::meta_read`]) in the header pass ([`store_read`]), in
//!   `file_text` (since 1.9.1, added without a version step). Per file: the reader owns these rows and rewrites them
//!   whenever it reads the file, so it can never overwrite what the user set (that lives in the other tables).
//!
//! A value set in graineo always goes before the file's. A field the user emptied is set as well: its stored value is
//! the empty text (`''`), so the file's value stays hidden until something is entered ([`Own`], the one place that says
//! what a stored value means). Versions before 1.12.3 read `''` as "nothing set". Two tables rather than one with an origin flag: the two
//! owners write at different times and keys (image vs file), and keeping them apart makes "the reader never
//! overwrites an edit" a property of the schema instead of a condition in every statement.

use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{params, Connection, OptionalExtension};

use crate::meta_fields::{self, FieldId, FIELDS};

type R<T> = Result<T, String>;

/// Changes whenever a stored text changes (edits, reading files): caches of sort keys compare it.
static GENERATION: AtomicU64 = AtomicU64::new(1);

/// The current generation of the stored texts.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Every field that can be set in graineo, each owner once (not the caption, which is the description).
pub fn editable_fields() -> impl Iterator<Item = FieldId> {
    FIELDS.iter().filter(|d| d.editable && d.id != FieldId::Caption).map(|d| d.id)
}

/// Can `id` be edited? ("Bildtext" is the description under its Lightroom name.)
pub fn editable(id: FieldId) -> bool {
    meta_fields::def(id).editable
}

/// The field that owns the value of `id` (the caption is the description).
pub fn owner(id: FieldId) -> FieldId {
    if id == FieldId::Caption { FieldId::Description } else { id }
}

/// The SQL of the value set in graineo for `id` (`?1` = image); `None` for a field that cannot be set.
fn edited_sql(id: FieldId) -> Option<&'static str> {
    Some(match owner(id) {
        FieldId::Title => "SELECT title FROM image_meta WHERE image=?1",
        FieldId::Description => "SELECT caption FROM image WHERE id=?1",
        FieldId::Copyright => "SELECT copyright FROM image WHERE id=?1",
        o if editable(o) => "SELECT value FROM image_field WHERE image=?1 AND key=?2",
        _ => return None,
    })
}

/// What graineo holds of its own for a field of an image. The stored form (column, `image_field` row, and the
/// `Option<&str>` of the XMP functions) is `None` / `Some("")` / `Some(text)`; only blanks count as nothing set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Own {
    /// never set: the file's value shows
    #[default]
    Unset,
    /// emptied by the user: the field is empty, whatever the file says
    Cleared,
    Text(String),
}

impl Own {
    pub fn from_stored(v: Option<String>) -> Own {
        match v {
            None => Own::Unset,
            Some(t) if t.is_empty() => Own::Cleared,
            Some(t) if t.trim().is_empty() => Own::Unset,
            Some(t) => Own::Text(t),
        }
    }

    /// A text to set (trimmed); a blank one sets nothing.
    pub fn set_to(v: &str) -> Own {
        Own::from_stored(Some(v.trim().to_string()).filter(|t| !t.is_empty()))
    }

    pub fn stored(&self) -> Option<&str> {
        match self {
            Own::Unset => None,
            Own::Cleared => Some(""),
            Own::Text(t) => Some(t),
        }
    }

    pub fn text(&self) -> Option<&str> {
        self.stored().filter(|t| !t.is_empty())
    }

    /// The value in effect: the own one, else the file's; none for an emptied field.
    pub fn or_file(self, file: impl FnOnce() -> Option<String>) -> Option<String> {
        match self {
            Own::Unset => file(),
            Own::Cleared => None,
            Own::Text(t) => Some(t),
        }
    }
}

/// The text set in graineo for `id` of `image` (`None`: nothing set, or emptied; [`own`] tells them apart).
pub fn get(conn: &Connection, image: i64, id: FieldId) -> Option<String> {
    own(conn, image, id).text().map(str::to_string)
}

/// The own value of `id` of `image`.
pub fn own(conn: &Connection, image: i64, id: FieldId) -> Own {
    let Some(sql) = edited_sql(id) else { return Own::Unset };
    let key = meta_fields::def(owner(id)).key;
    let r = if sql.contains("?2") { conn.query_row(sql, params![image, key], |r| r.get::<_, Option<String>>(0)) } else { conn.query_row(sql, [image], |r| r.get::<_, Option<String>>(0)) };
    Own::from_stored(r.optional().ok().flatten().flatten())
}

/// The value of `id` read from the file of `image` (`file_text`).
fn file_value(conn: &Connection, image: i64, id: FieldId) -> Option<String> {
    conn.prepare_cached("SELECT t.value FROM file_text t JOIN image i ON i.file = t.file WHERE i.id=?1 AND t.key=?2")
        .and_then(|mut st| st.query_row(params![image, meta_fields::def(owner(id)).key], |r| r.get::<_, String>(0)))
        .ok()
        .filter(|t| !t.trim().is_empty())
}

/// What emptying `id` of `image` stores: [`Own::Cleared`] where a value has to stay hidden (graineo or the file has
/// one, or the file is not read yet), else nothing.
pub(crate) fn emptied(conn: &Connection, image: i64, id: FieldId) -> Own {
    let read = || conn.query_row("SELECT d.text_read = 1 FROM file d JOIN image i ON i.file = d.id WHERE i.id=?1", [image], |r| r.get::<_, bool>(0)).unwrap_or(false);
    if own(conn, image, id) == Own::Unset && file_value(conn, image, id).is_none() && read() { Own::Unset } else { Own::Cleared }
}

/// Can `image` have texts set in graineo, apart from its description? (`false`: [`get`] finds none.)
pub fn has_own(conn: &Connection, image: i64) -> bool {
    conn.prepare_cached("SELECT i.copyright IS NOT NULL OR EXISTS(SELECT 1 FROM image_meta WHERE image = i.id) OR EXISTS(SELECT 1 FROM image_field WHERE image = i.id) FROM image i WHERE i.id = ?1")
        .and_then(|mut st| st.query_row([image], |r| r.get(0)))
        .unwrap_or(true)
}

/// Where a stored value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// set in graineo (or taken over from Lightroom or a sidecar)
    Library,
    /// read from the file
    File,
}

/// The stored texts of one image.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stored {
    /// the file has been read into the library (otherwise the file's fields are not known yet)
    pub read: bool,
    /// every field with a value, the one set in graineo before the file's
    pub fields: Vec<(FieldId, String, Origin)>,
    /// fields the user emptied: they have no value, whatever the file says
    pub cleared: Vec<FieldId>,
}

impl Stored {
    pub fn get(&self, id: FieldId) -> Option<(&str, Origin)> {
        self.fields.iter().find(|(f, ..)| *f == id).map(|(_, v, o)| (v.as_str(), *o))
    }
}

/// Every stored text of `image` (one look at the tables).
pub fn values(conn: &Connection, image: i64) -> Stored {
    let mut out = Stored::default();
    let file = conn.query_row("SELECT file, (SELECT text_read FROM file WHERE id=image.file) FROM image WHERE id=?1", [image], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))).optional().ok().flatten();
    let Some((file, text_read)) = file else { return out };
    out.read = text_read == Some(1);
    let mut take = |id: FieldId, v: Own| match v {
        Own::Unset => {}
        Own::Cleared => out.cleared.push(id),
        Own::Text(t) => out.fields.push((id, t, Origin::Library)),
    };
    for id in [FieldId::Title, FieldId::Description, FieldId::Copyright] {
        take(id, own(conn, image, id));
    }
    let rows = |sql: &str, at: i64| -> Vec<(String, String)> {
        conn.prepare_cached(sql).and_then(|mut st| st.query_map([at], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect())).unwrap_or_default()
    };
    for (k, v) in rows("SELECT key, value FROM image_field WHERE image=?1", image) {
        if let Some(id) = meta_fields::by_key(&k).filter(|id| editable(*id)) {
            take(id, Own::from_stored(Some(v)));
        }
    }
    for (k, v) in rows("SELECT key, value FROM file_text WHERE file=?1", file) {
        if let Some(id) = meta_fields::by_key(&k) {
            if out.get(id).is_none() && !out.cleared.contains(&id) && !v.trim().is_empty() {
                out.fields.push((id, v, Origin::File));
            }
        }
    }
    out
}

/// Store what was read from a file (inside the caller's transaction): the rows of the file are replaced. The rows say
/// what the file holds, also for a field its XMP marks as emptied ([`crate::xmp::CLEARED`]): that mark is an image's
/// ([`Own::Cleared`], taken over with the sidecar), and a virtual copy still shows the file's value.
pub fn store_read(conn: &Connection, file: i64, m: &crate::meta_read::FileMeta) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM file_text WHERE file=?1", [file])?;
    let mut st = conn.prepare_cached("INSERT OR REPLACE INTO file_text(file, key, value) VALUES(?1, ?2, ?3)")?;
    for (id, v) in &m.texts {
        let d = meta_fields::def(*id);
        if d.stored() {
            st.execute(params![file, d.key, v])?;
        }
    }
    changed();
    Ok(())
}

/// The value of `id` for every image that has one (set in graineo before read from the file), for sorting. Read
/// only from the library (an index per key), never from files; images without a value are not listed.
pub fn sort_keys(conn: &Connection, id: FieldId) -> R<std::collections::HashMap<i64, SortKey>> {
    let f = |e: rusqlite::Error| e.to_string();
    let d = meta_fields::def(owner(id));
    let edited = match d.id {
        FieldId::Title => "(SELECT title FROM image_meta WHERE image=i.id)",
        FieldId::Description => "i.caption",
        FieldId::Copyright => "i.copyright",
        _ if d.editable => "(SELECT value FROM image_field WHERE image=i.id AND key=?1)",
        _ => "NULL",
    };
    let sql = format!(
        // '' = emptied ([`Own::Cleared`]): no value, not the file's
        "SELECT id, v FROM (SELECT id, CASE WHEN own = '' THEN NULL ELSE COALESCE(NULLIF(TRIM(own), ''), (SELECT value FROM file_text WHERE file=f AND key=?1)) END AS v
                            FROM (SELECT i.id AS id, i.file AS f, {edited} AS own FROM image i)) WHERE v IS NOT NULL AND TRIM(v) <> ''"
    );
    let mut st = conn.prepare(&sql).map_err(f)?;
    let rows = st.query_map([d.key], |r| Ok((r.get::<_, i64>(0)?, SortKey::new(&r.get::<_, String>(1)?)))).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
    Ok(rows)
}

/// `info` key: the files of a library from before 1.9.1 were read once more for the fields ([`mark_reread_once`]).
pub const REREAD_KEY: &str = "text_fields_read_1";

/// Once per library: every file read before 1.9.1 (search texts only) is read again by the header pass, which now
/// also stores the fields. Uses the pass's own state (`file.text_read = 0`): in the background, at its pace,
/// continued after a restart, unreachable files later.
pub fn mark_reread_once(db: &crate::db::Db) {
    if db.info(REREAD_KEY).is_some() {
        return;
    }
    let done = db.conn.execute("UPDATE file SET text_read = 0 WHERE text_read = 1 AND NOT EXISTS(SELECT 1 FROM file_text t WHERE t.file = file.id)", []).is_ok();
    if done {
        let _ = db.set_info(REREAD_KEY, "1");
    }
}

/// Are files still waiting to have their texts read (the header pass is behind)? For the line under a sort by a field.
pub fn reading_pending(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM file WHERE text_read = 0 AND status = 0 AND format <> 'VIDEO')", [], |r| r.get::<_, bool>(0)).unwrap_or(false)
}

/// The value of a photo in a sort by a text field: compared without case and accents (`ä` beside `a`, `ß` as `ss`),
/// then by the exact text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortKey {
    folded: String,
    text: String,
}

impl SortKey {
    pub fn new(text: &str) -> SortKey {
        SortKey { folded: crate::search::fold_text(text.trim()), text: text.trim().to_string() }
    }

    /// The value as written (trimmed).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The value without case and accents: equal values of a sort compare equal here.
    pub fn folded(&self) -> &str {
        &self.folded
    }
}

/// The order of two photos in a sort by a text field: a photo without a value after every photo with one, in both
/// directions (`descending` turns only the values round). `Equal`: the caller decides (capture time, then name).
pub fn cmp_keys(a: Option<&SortKey>, b: Option<&SortKey>, descending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(a), Some(b)) => {
            let o = a.folded.cmp(&b.folded).then_with(|| a.text.cmp(&b.text));
            if descending { o.reverse() } else { o }
        }
    }
}

/// Set `id` of these images to `value` (`None` or blank: emptied by the user, [`Own::Cleared`]), in one transaction.
/// Returns the values before (for ⌘Z, [`restore`]).
pub fn set(conn: &Connection, images: &[i64], id: FieldId, value: Option<&str>) -> R<Vec<(i64, Own)>> {
    let value = Own::set_to(value.unwrap_or(""));
    let before: Vec<(i64, Own)> = images.iter().map(|&b| (b, own(conn, b, id))).collect();
    let items: Vec<(i64, Own)> = images.iter().map(|&b| (b, if value == Own::Unset { emptied(conn, b, id) } else { value.clone() })).collect();
    put(conn, id, &items)?;
    Ok(before)
}

/// Put the values of [`set`] back.
pub fn restore(conn: &Connection, id: FieldId, before: &[(i64, Own)]) -> R<()> {
    put(conn, id, before)
}

fn put(conn: &Connection, id: FieldId, items: &[(i64, Own)]) -> R<()> {
    let f = |e: rusqlite::Error| e.to_string();
    let tx = conn.unchecked_transaction().map_err(f)?;
    for (image, v) in items {
        put_quiet(&tx, *image, id, v)?;
        // the sidecar carries the texts (only when writing sidecars is on)
        if let Some(file) = tx.query_row("SELECT file FROM image WHERE id=?1", [image], |r| r.get::<_, i64>(0)).optional().map_err(f)? {
            crate::store::queue_sidecar(&tx, file)?;
        }
    }
    tx.commit().map_err(f)?;
    Ok(())
}

/// Write one value inside the caller's transaction (no sidecar queued, no search update): the reading of a sidecar.
pub fn put_quiet(conn: &Connection, image: i64, id: FieldId, v: &Own) -> R<()> {
    let f = |e: rusqlite::Error| e.to_string();
    let now = crate::now();
    let v = v.stored().map(str::trim);
    match owner(id) {
        FieldId::Title => {
            conn.execute("INSERT INTO image_meta(image, title) VALUES(?1, ?2) ON CONFLICT(image) DO UPDATE SET title=excluded.title", params![image, v]).map_err(f)?;
        }
        FieldId::Description => {
            conn.execute("UPDATE image SET caption=?2, changed=?3 WHERE id=?1", params![image, v, now]).map_err(f)?;
        }
        FieldId::Copyright => {
            conn.execute("UPDATE image SET copyright=?2, changed=?3 WHERE id=?1", params![image, v, now]).map_err(f)?;
        }
        o if editable(o) => {
            let key = meta_fields::def(o).key;
            match v {
                Some(v) => {
                    conn.execute("INSERT INTO image_field(image, key, value, time) VALUES(?1, ?2, ?3, ?4) ON CONFLICT(image, key) DO UPDATE SET value=excluded.value, time=excluded.time", params![image, key, v, now]).map_err(f)?;
                }
                None => {
                    conn.execute("DELETE FROM image_field WHERE image=?1 AND key=?2", params![image, key]).map_err(f)?;
                }
            }
        }
        _ => return Err(format!("field {id:?} is not editable")),
    }
    changed();
    Ok(())
}

/// The own texts of an image as a sidecar written from the library carries them, by XMP name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidecarTexts {
    /// title, description, creator and copyright in their stored form (`Some("")`: emptied)
    pub title: Option<String>,
    pub description: Option<String>,
    pub creator: Option<String>,
    pub copyright: Option<String>,
    /// every other editable field set or emptied in graineo
    pub extra: Vec<(&'static str, String)>,
    /// the fields without an own value, with what the file said when it was read: a packet that marks one of them as
    /// emptied is out of date (⌘Z), the mark goes and the value comes back
    pub unset: Vec<(&'static str, Option<String>)>,
}

pub fn sidecar_texts(conn: &Connection, image: i64) -> SidecarTexts {
    let mut out = SidecarTexts::default();
    for id in editable_fields() {
        let v = own(conn, image, id);
        let (name, stored) = (xmp_name(id), v.stored().map(str::to_string));
        if v == Own::Unset {
            out.unset.push((name, file_value(conn, image, id)));
        }
        match id {
            FieldId::Title => out.title = stored,
            FieldId::Description => out.description = stored,
            FieldId::Creator => out.creator = stored,
            FieldId::Copyright => out.copyright = stored,
            _ => out.extra.extend(stored.map(|t| (name, t))),
        }
    }
    out
}

/// The XMP name of an editable field in a sidecar.
pub fn xmp_name(id: FieldId) -> &'static str {
    meta_fields::def(owner(id)).xmp.first().copied().unwrap_or("dc:rights")
}

/// The editable field an XMP name stands for.
pub fn by_xmp_name(name: &str) -> Option<FieldId> {
    editable_fields().find(|id| xmp_name(*id) == name)
}

/// Set a text in these sidecars (photos only viewed, with the switch for XMP on; `None` or blank: emptied by the
/// user); returns the values before.
pub fn set_sidecars(paths: &[std::path::PathBuf], xmp: &str, value: Option<&str>) -> R<Vec<(std::path::PathBuf, Own)>> {
    let mut before = Vec::new();
    for p in paths {
        let old = crate::xmp::read_limited(p).ok().and_then(|t| crate::xmp::stored_text(&t, xmp));
        crate::xmp::set_texts(p, &[(xmp, Some(value.unwrap_or("")))])?;
        before.push((p.clone(), Own::from_stored(old)));
    }
    Ok(before)
}

/// Put the sidecar texts of [`set_sidecars`] back.
pub fn restore_sidecars(before: &[(std::path::PathBuf, Own)], id: FieldId) -> R<()> {
    for (p, v) in before {
        crate::xmp::set_texts(p, &[(xmp_name(id), v.stored())])?;
    }
    Ok(())
}

/// Copy the own fields (`image_field`, emptied ones too) of `from` to `to` where `to` has none (merging moved photos).
pub fn copy_missing(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<usize> {
    conn.execute("INSERT OR IGNORE INTO image_field(image, key, value, time) SELECT ?2, key, value, time FROM image_field WHERE image=?1", params![from, to])
}

/// The descriptive texts of an exported file: the value set in graineo (library photos, `image > 0`; an emptied field
/// has none), else the one of the original (its EXIF/IPTC/XMP and its sidecar, [`crate::meta_read`]). The fields the catalogue marks as
/// personal (title, description, contact, places …) only with the level "Alles" (`personal`), the others (creator,
/// copyright, credit, source, usage terms) always. Serial numbers and other read-only fields never.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportTexts {
    pub creator: Option<String>,
    pub copyright: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// the further editable fields (XMP name, value), already filtered by `personal`
    pub extra: Vec<(&'static str, String)>,
}

pub fn for_export(conn: Option<&Connection>, image: i64, original: &std::path::Path, personal: bool) -> ExportTexts {
    let file = crate::meta_read::read(original);
    let pick = |id: FieldId| conn.filter(|_| image > 0).map_or(Own::Unset, |c| own(c, image, id)).or_file(|| file.text(id).map(str::to_string));
    ExportTexts {
        creator: pick(FieldId::Creator),
        copyright: pick(FieldId::Copyright),
        title: personal.then(|| pick(FieldId::Title)).flatten(),
        description: personal.then(|| pick(FieldId::Description)).flatten(),
        extra: export_extras(personal, pick),
    }
}

/// The editable fields besides the four of [`ExportTexts`] that leave graineo on export, with their values.
fn export_extras(personal: bool, pick: impl Fn(FieldId) -> Option<String>) -> Vec<(&'static str, String)> {
    FIELDS
        .iter()
        .filter(|d| d.editable && (personal || !d.personal))
        .filter(|d| !matches!(d.id, FieldId::Title | FieldId::Caption | FieldId::Description | FieldId::Creator | FieldId::Copyright))
        .filter_map(|d| Some((*d.xmp.first()?, pick(d.id)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_restore_every_field() {
        let d = std::env::temp_dir().join(format!("graineo-text-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = crate::db::Db::open(&d.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'), (11, 1, 'b.jpg', 'JPG');
                 INSERT INTO image(id, file) VALUES(20, 10), (21, 11);",
            )
            .unwrap();
        let (a, b) = (20, 21);
        for id in editable_fields() {
            let before = set(&db.conn, &[a, b], id, Some(" Wert ")).unwrap();
            assert_eq!(before, vec![(a, Own::Unset), (b, Own::Unset)]);
            assert_eq!(get(&db.conn, a, id).as_deref(), Some("Wert"));
            let before2 = set(&db.conn, &[a], id, Some("")).unwrap();
            assert_eq!(get(&db.conn, a, id), None);
            restore(&db.conn, id, &before2).unwrap();
            assert_eq!(get(&db.conn, a, id).as_deref(), Some("Wert"));
            restore(&db.conn, id, &before).unwrap();
            assert_eq!(get(&db.conn, b, id), None);
        }
        assert_eq!(get(&db.conn, a, FieldId::Caption), get(&db.conn, a, FieldId::Description));
        set(&db.conn, &[a], FieldId::Creator, Some("C")).unwrap();
        assert_eq!(copy_missing(&db.conn, a, b).unwrap(), 1);
        assert_eq!(get(&db.conn, b, FieldId::Creator).as_deref(), Some("C"));
        assert!(set(&db.conn, &[a], FieldId::Software, Some("x")).is_err());
        // RAW+JPEG pair: the JPEG's creator goes to the RAW that has none; a virtual copy starts with the texts
        set(&db.conn, &[b], FieldId::Creator, None).unwrap();
        assert!(crate::pairs::transfer_of(&db, a, b).unwrap().texts.is_empty(), "emptied on the RAW: nothing goes there");
        restore(&db.conn, FieldId::Creator, &[(b, Own::Unset)]).unwrap();
        let t = crate::pairs::transfer_of(&db, a, b).unwrap();
        assert!(t.texts.contains(&(FieldId::Creator, "C".to_string())), "{t:?}");
        crate::pairs::apply_transfer(&db, b, 11, &t).unwrap();
        assert_eq!(get(&db.conn, b, FieldId::Creator).as_deref(), Some("C"));
        let copy = crate::sync::create_copy(&db, a, None).unwrap();
        assert_eq!(get(&db.conn, copy, FieldId::Creator).as_deref(), Some("C"));
        // the search finds the texts set in graineo
        crate::search::build_index(&db).unwrap();
        set(&db.conn, &[a], FieldId::Creator, Some("Zauberfotograf")).unwrap();
        crate::search::update_images(&db, &[a]).unwrap();
        assert!(crate::search::word_matches(&db, "zauberfotograf", false, false).contains(&a));
        set(&db.conn, &[a], FieldId::Creator, Some("C")).unwrap();
        // the sidecar written from the library carries the texts (option "write sidecars")
        set(&db.conn, &[a], FieldId::Title, Some("T")).unwrap();
        let (_, w) = crate::sync::db_values(&db, 10).unwrap().unwrap();
        assert_eq!((w.title.as_deref(), w.creator.as_deref()), (Some("T"), Some("C")));
        let text = crate::xmp::insert_into(&crate::xmp::set_texts_in("<x><rdf:Description rdf:about=\"\"></rdf:Description></x>", &[]).unwrap(), &w).unwrap();
        assert_eq!(crate::xmp::named_text(&text, "dc:creator").as_deref(), Some("C"));
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Stage 3 of the metadata fields: the exported file carries creator, copyright (and with "Alles" title and
/// description), graineo's value before the original's, for a library photo and a photo only viewed; JPEG and TIFF.
#[cfg(test)]
mod export_tests {
    use super::*;
    use crate::exif_header::tests as tf;

    fn original(dir: &std::path::Path) -> std::path::PathBuf {
        let t = tf::TiffBuilder::new(true);
        let exif = t.build(vec![t.ascii(0x010F, "SIGMA"), t.ascii(0x0110, "DP3 Merrill"), t.ascii(0x013B, "Kamera-Urheber"), t.ascii(0x8298, "© Kamera")], vec![t.ascii(0xA431, "SERIAL-1")], vec![]);
        let p = dir.join("orig.jpg");
        std::fs::write(&p, tf::jpeg_with(Some(&exif))).unwrap();
        // the original's sidecar names title and description (read for a viewed photo)
        crate::xmp::set_texts(&p.with_extension("xmp"), &[("dc:title", Some("Titel Datei")), ("dc:description", Some("Beschreibung Datei"))]).unwrap();
        p
    }

    fn export(dir: &std::path::Path, orig: &std::path::Path, ext: &str, texts: &ExportTexts, personal: bool) -> crate::meta_read::FileMeta {
        let out = dir.join(format!("out-{}-{personal}.{ext}", texts.creator.as_deref().unwrap_or("-").len()));
        if ext == "tif" {
            std::fs::write(&out, small_tiff()).unwrap();
        } else {
            image::RgbImage::from_pixel(8, 8, image::Rgb([120, 90, 60])).save(&out).unwrap();
        }
        let f = crate::imageio::ExportFields { personal, creator: texts.creator.clone(), copyright: texts.copyright.clone(), title: texts.title.clone(), description: texts.description.clone(), ..Default::default() };
        crate::export_meta::write(&out, orig, &f).unwrap();
        crate::meta_read::read(&out)
    }

    /// A 4×3 RGB TIFF, one strip, written by hand.
    fn small_tiff() -> Vec<u8> {
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&44u32.to_le_bytes());
        t.extend_from_slice(&[7u8; 36]);
        let entries: [(u16, u16, u32); 7] = [(256, 3, 4), (257, 3, 3), (262, 3, 2), (273, 4, 8), (277, 3, 3), (278, 3, 3), (279, 4, 36)];
        t.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, ty, v) in entries {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&ty.to_le_bytes());
            t.extend_from_slice(&1u32.to_le_bytes());
            if ty == 3 {
                t.extend_from_slice(&(v as u16).to_le_bytes());
                t.extend_from_slice(&[0, 0]);
            } else {
                t.extend_from_slice(&v.to_le_bytes());
            }
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        t
    }

    #[test]
    fn exported_files_carry_the_texts() {
        let dir = std::env::temp_dir().join(format!("graineo-export-texts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // XMP writing next to files is allowed in this test (temp folder)
        let orig = original(&dir);
        // a photo only viewed: everything from the original
        let viewed = for_export(None, 0, &orig, true);
        assert_eq!(viewed.creator.as_deref(), Some("Kamera-Urheber"));
        assert_eq!(viewed.title.as_deref(), Some("Titel Datei"));
        assert_eq!(for_export(None, 0, &orig, false).title, None, "title only with \"Alles\"");
        // a library photo: graineo's value first
        let db = crate::db::Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG');
                 INSERT INTO image(id, file) VALUES(20, 10);",
            )
            .unwrap();
        set(&db.conn, &[20], FieldId::Creator, Some("Bibliothek-Urheber")).unwrap();
        set(&db.conn, &[20], FieldId::Description, Some("Beschreibung Bibliothek")).unwrap();
        let lib = for_export(Some(&db.conn), 20, &orig, true);
        assert_eq!(lib.creator.as_deref(), Some("Bibliothek-Urheber"));
        assert_eq!(lib.copyright.as_deref(), Some("© Kamera"));
        assert_eq!(lib.description.as_deref(), Some("Beschreibung Bibliothek"));
        for ext in ["jpg", "tif"] {
            for (texts, personal) in [(&viewed, true), (&lib, true)] {
                let m = export(&dir, &orig, ext, texts, personal);
                assert_eq!(m.text(FieldId::Creator), texts.creator.as_deref(), "{ext} creator");
                assert_eq!(m.text(FieldId::Copyright), texts.copyright.as_deref(), "{ext} copyright");
                assert_eq!(m.text(FieldId::Title), texts.title.as_deref(), "{ext} title");
                assert_eq!(m.text(FieldId::Description), texts.description.as_deref(), "{ext} description");
                assert_eq!(m.text(FieldId::CameraSerial), None, "{ext}: never serial numbers");
                // the XMP of the file names creator and rights as well (not only EXIF)
                let out = crate::exif_header::read(&dir.join(format!("out-{}-{personal}.{ext}", texts.creator.as_deref().unwrap_or("-").len()))).unwrap();
                // EXIF Artist and Copyright in the file's IFD0 (not only XMP)
                assert_eq!(out.texts.artist.as_deref(), texts.creator.as_deref(), "{ext} EXIF Artist");
                assert_eq!(out.texts.copyright.as_deref(), texts.copyright.as_deref(), "{ext} EXIF Copyright");
                let x = String::from_utf8_lossy(out.xmp.as_deref().unwrap_or_default()).into_owned();
                assert_eq!(crate::xmp::named_text(&x, "dc:creator").as_deref(), texts.creator.as_deref(), "{ext} dc:creator");
                assert_eq!(crate::xmp::named_text(&x, "dc:rights").as_deref(), texts.copyright.as_deref(), "{ext} dc:rights");
                assert_eq!(crate::xmp::named_text(&x, "dc:title").as_deref(), texts.title.as_deref(), "{ext} dc:title");
                assert_eq!(crate::xmp::named_text(&x, "dc:description").as_deref(), texts.description.as_deref(), "{ext} dc:description");
            }
        }
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 1.9.1: the IPTC fields in the library: read values per file, edited ones before them and never overwritten by a
/// new read, sorting, the one-time read of an older library, export levels, sidecar.
#[cfg(test)]
mod library_tests {
    use super::*;
    use crate::meta_read::FileMeta;

    fn library(name: &str) -> (std::path::PathBuf, crate::db::Db) {
        let d = std::env::temp_dir().join(format!("graineo-text-fields-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = crate::db::Db::open(&d.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');",
            )
            .unwrap();
        (d, db)
    }

    fn meta(list: &[(FieldId, &str)]) -> FileMeta {
        FileMeta { texts: list.iter().map(|(f, v)| (*f, v.to_string())).collect(), ..Default::default() }
    }

    #[test]
    fn edited_values_go_first_and_survive_reading() {
        let (d, db) = library("prec");
        db.conn.execute_batch("INSERT INTO file(id, folder, name, format, text_read) VALUES(10, 1, 'a.jpg', 'JPG', 1); INSERT INTO image(id, file) VALUES(20, 10); INSERT INTO image(id, file, copy) VALUES(21, 10, 'Kopie 1');").unwrap();
        store_read(&db.conn, 10, &meta(&[(FieldId::City, "Datei-Stadt"), (FieldId::ContactEmail, "datei@example.org"), (FieldId::CameraSerial, "123")])).unwrap();
        let v = values(&db.conn, 20);
        assert!(v.read);
        assert_eq!(v.get(FieldId::City), Some(("Datei-Stadt", Origin::File)));
        assert_eq!(v.get(FieldId::CameraSerial), Some(("123", Origin::File)));
        // set in graineo for one of the two images of the file (a virtual copy keeps the file's value)
        let gen = generation();
        set(&db.conn, &[20], FieldId::City, Some("Eigene Stadt")).unwrap();
        assert!(generation() > gen);
        assert_eq!(values(&db.conn, 20).get(FieldId::City), Some(("Eigene Stadt", Origin::Library)));
        assert_eq!(values(&db.conn, 21).get(FieldId::City), Some(("Datei-Stadt", Origin::File)));
        // reading the file again (changed by another program) replaces only the read values
        store_read(&db.conn, 10, &meta(&[(FieldId::City, "Neue Datei-Stadt")])).unwrap();
        assert_eq!(values(&db.conn, 20).get(FieldId::City), Some(("Eigene Stadt", Origin::Library)));
        assert_eq!(values(&db.conn, 21).get(FieldId::City), Some(("Neue Datei-Stadt", Origin::File)));
        assert_eq!(values(&db.conn, 21).get(FieldId::ContactEmail), None, "gone from the file: gone");
        // nothing set of its own: the file's shows again
        restore(&db.conn, FieldId::City, &[(20, Own::Unset)]).unwrap();
        assert_eq!(values(&db.conn, 20).get(FieldId::City), Some(("Neue Datei-Stadt", Origin::File)));
        // every editable field round trips through set/get/restore
        for id in editable_fields() {
            let before = set(&db.conn, &[20], id, Some("W")).unwrap();
            assert_eq!(get(&db.conn, 20, id).as_deref(), Some("W"), "{id:?}");
            restore(&db.conn, id, &before).unwrap();
        }
        // a file not read yet: the panel falls back to the file
        db.conn.execute("UPDATE file SET text_read=0 WHERE id=10", []).unwrap();
        assert!(!values(&db.conn, 20).read);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Reported: a field emptied in the Info panel showed the file's text again. It stays empty, also after the file is
    /// read again; ⌘Z brings the file's value back.
    #[test]
    fn emptied_field_stays_empty() {
        let (d, db) = library("emptied");
        db.conn.execute_batch("INSERT INTO file(id, folder, name, format, text_read) VALUES(10, 1, 'a.jpg', 'JPG', 1); INSERT INTO image(id, file) VALUES(20, 10);").unwrap();
        for id in editable_fields() {
            store_read(&db.conn, 10, &meta(&[(id, "Datei")])).unwrap();
            let before = set(&db.conn, &[20], id, None).unwrap();
            assert_eq!(values(&db.conn, 20).get(id), None, "{id:?} stays empty");
            assert!(!sort_keys(&db.conn, id).unwrap().contains_key(&20), "{id:?} sorts as empty");
            store_read(&db.conn, 10, &meta(&[(id, "Datei neu")])).unwrap();
            assert_eq!(values(&db.conn, 20).get(id), None, "{id:?} stays empty after a new read");
            restore(&db.conn, id, &before).unwrap();
            assert_eq!(values(&db.conn, 20).get(id), Some(("Datei neu", Origin::File)), "{id:?} back by undo");
        }
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sort_keys_empty_last_ties_case_and_umlauts() {
        let (d, db) = library("sort");
        for i in 1..=6 {
            db.conn.execute("INSERT INTO file(id, folder, name, format, text_read) VALUES(?1, 1, ?2, 'JPG', 1)", rusqlite::params![i, format!("{i}.jpg")]).unwrap();
            db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
        }
        store_read(&db.conn, 1, &meta(&[(FieldId::City, "Zürich")])).unwrap();
        store_read(&db.conn, 2, &meta(&[(FieldId::City, "ärzteort")])).unwrap();
        store_read(&db.conn, 3, &meta(&[(FieldId::City, "Berlin")])).unwrap();
        store_read(&db.conn, 4, &meta(&[(FieldId::City, "berlin")])).unwrap();
        set(&db.conn, &[5], FieldId::City, Some("Aachen")).unwrap();
        // image 6 without a value; a blank one counts as none
        let keys = sort_keys(&db.conn, FieldId::City).unwrap();
        assert_eq!(keys.len(), 5);
        let order = |desc: bool| {
            let mut v: Vec<i64> = (1..=6).collect();
            v.sort_by(|a, b| cmp_keys(keys.get(a), keys.get(b), desc).then(a.cmp(b)));
            v
        };
        // Aachen, ärzteort (ä beside a), Berlin, berlin (case only decides after the text), Zürich, then the empty
        assert_eq!(order(false), vec![5, 2, 3, 4, 1, 6]);
        assert_eq!(order(true), vec![1, 4, 3, 2, 5, 6], "empty stays at the end");
        let berlin = (SortKey::new("Berlin"), SortKey::new("Berlin"));
        assert_eq!(cmp_keys(Some(&berlin.0), Some(&berlin.1), false), std::cmp::Ordering::Equal, "a tie goes to the caller");
        // title and copyright from their own columns
        set(&db.conn, &[6], FieldId::Title, Some("Titel")).unwrap();
        assert_eq!(sort_keys(&db.conn, FieldId::Title).unwrap().len(), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A library of 1.9.0: no schema step (1.9.0 opens it, `schema_compatible` unchanged); the files already read
    /// are read once more, unreachable ones later.
    #[test]
    fn older_library_is_read_once_and_stays_compatible() {
        let (d, db) = library("compat");
        db.conn.execute_batch("INSERT INTO file(id, folder, name, format, text_read) VALUES(1, 1, 'a.jpg', 'JPG', 1), (2, 1, 'b.jpg', 'JPG', -1);").unwrap();
        mark_reread_once(&db);
        let state = |id: i64| db.conn.query_row("SELECT text_read FROM file WHERE id=?1", [id], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((state(1), state(2)), (0, -1));
        assert!(reading_pending(&db.conn));
        db.conn.execute("UPDATE file SET text_read=1 WHERE id=1", []).unwrap();
        mark_reread_once(&db);
        assert_eq!(state(1), 1, "only once");
        assert!(!reading_pending(&db.conn));
        let version: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, i64::from(crate::db::VERSION), "no version step of its own");
        assert!(crate::db::SCHEMA_COMPATIBLE <= 23, "1.9.0 (schema 23) still opens the library");
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn export_with_and_without_personal_data() {
        let (d, db) = library("export");
        let orig = d.join("o.jpg");
        std::fs::write(&orig, crate::exif_header::tests::jpeg_with(None)).unwrap();
        db.conn.execute_batch("INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'o.jpg', 'JPG'); INSERT INTO image(id, file) VALUES(20, 10);").unwrap();
        set(&db.conn, &[20], FieldId::Credit, Some("Agentur")).unwrap();
        set(&db.conn, &[20], FieldId::ContactEmail, Some("ich@example.org")).unwrap();
        set(&db.conn, &[20], FieldId::City, Some("Bremen")).unwrap();
        let open = for_export(Some(&db.conn), 20, &orig, false);
        assert_eq!(open.extra, vec![("photoshop:Credit", "Agentur".to_string())], "no contact, no place without the personal level");
        let all = for_export(Some(&db.conn), 20, &orig, true);
        for want in [("photoshop:Credit", "Agentur"), ("Iptc4xmpCore:CiEmailWork", "ich@example.org"), ("photoshop:City", "Bremen")] {
            assert!(all.extra.contains(&(want.0, want.1.to_string())), "{want:?} in {:?}", all.extra);
        }
        // the own writer (Windows, Linux, PNG): the exported XMP carries them, the contact as its struct
        let own = crate::export_meta::OwnFields { fields: crate::imageio::ExportFields { personal: true, texts: all.extra.clone(), ..Default::default() }, width: 1, height: 1 };
        let packet = crate::export_meta::xmp_packet_for_tests(&own).unwrap();
        let m = crate::meta_read::from_parts(None, Some(&packet));
        assert_eq!(m.text(FieldId::ContactEmail), Some("ich@example.org"));
        assert_eq!(m.text(FieldId::Credit), Some("Agentur"));
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The sidecar written from the library and the one of a viewed photo carry the further texts; the contact parts
    /// stay together in their struct and the parts not changed are kept.
    #[test]
    fn sidecar_texts_and_contact_struct() {
        let old = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""><Iptc4xmpCore:CreatorContactInfo Iptc4xmpCore:CiAdrCity="Alt-Stadt" Iptc4xmpCore:CiTelWork="0421"/></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let new = crate::xmp::set_texts_in(old, &[("Iptc4xmpCore:CiAdrCity", Some("Bremen")), ("photoshop:AuthorsPosition", Some("Fotografin"))]).unwrap();
        assert!(new.contains("xmlns:photoshop=") && new.contains("xmlns:Iptc4xmpCore="), "{new}");
        let m = crate::meta_read::from_parts(None, Some(&new));
        assert_eq!(m.text(FieldId::ContactCity), Some("Bremen"));
        assert_eq!(m.text(FieldId::ContactPhone), Some("0421"), "kept: {new}");
        assert_eq!(m.text(FieldId::CreatorJobTitle), Some("Fotografin"));
        assert_eq!(new.matches("CreatorContactInfo").count(), 2, "one struct: {new}");
        let removed = crate::xmp::set_texts_in(&new, &[("Iptc4xmpCore:CiAdrCity", None), ("Iptc4xmpCore:CiTelWork", None)]).unwrap();
        assert!(!removed.contains("CreatorContactInfo"), "{removed}");
        // the library's sidecar
        let (d, db) = library("sidecar");
        db.conn.execute_batch("INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'); INSERT INTO image(id, file) VALUES(20, 10);").unwrap();
        set(&db.conn, &[20], FieldId::Headline, Some("Schlagzeile")).unwrap();
        set(&db.conn, &[20], FieldId::ContactUrl, Some("https://example.org")).unwrap();
        let (_, w) = crate::sync::db_values(&db, 10).unwrap().unwrap();
        let text = crate::xmp::insert_into(old, &w).unwrap();
        let m = crate::meta_read::from_parts(None, Some(&text));
        assert_eq!(m.text(FieldId::Headline), Some("Schlagzeile"));
        assert_eq!(m.text(FieldId::ContactUrl), Some("https://example.org"));
        assert_eq!(m.text(FieldId::ContactCity), Some("Alt-Stadt"));
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Measurement (not run by default): sorting by a text field in a library of 100 000 photos, and the size of
/// `file_text`. `cargo test -p library --release -- --ignored --nocapture measure_sort_100k`
#[cfg(test)]
mod measure {
    use super::*;

    #[test]
    #[ignore]
    fn measure_sort_100k() {
        let d = std::env::temp_dir().join(format!("graineo-text-fields-measure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = crate::db::Db::open(&d.join("library.sqlite")).unwrap();
        db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, '');").unwrap();
        let n = 100_000i64;
        let cities = ["Bremen", "Hamburg", "Zürich", "Ålesund", "berlin", "Oia", "Kyōto", "Aachen"];
        let tx = db.conn.unchecked_transaction().unwrap();
        for i in 1..=n {
            tx.execute("INSERT INTO file(id, folder, name, format, text_read) VALUES(?1, 1, ?2, 'JPG', 1)", rusqlite::params![i, format!("IMG_{i:06}.jpg")]).unwrap();
            tx.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
            // typical photo: creator, copyright, city, country, headline on most; nothing on 30 %
            if i % 10 < 7 {
                let m = crate::meta_read::FileMeta {
                    texts: vec![
                        (FieldId::Creator, "Christiane Beispiel".into()),
                        (FieldId::Copyright, "© 2026 Christiane Beispiel".into()),
                        (FieldId::City, format!("{} {}", cities[(i % 8) as usize], i % 97)),
                        (FieldId::Country, "Deutschland".into()),
                        (FieldId::Headline, format!("Überschrift {}", i % 1000)),
                        (FieldId::DateCreated, "2026-05-04T10:11:12".into()),
                    ],
                    ..Default::default()
                };
                store_read(&tx, i, &m).unwrap();
            }
        }
        tx.commit().unwrap();
        db.conn.execute_batch("ANALYZE").unwrap();
        let size: i64 = db.conn.query_row("SELECT sum(pgsize) FROM dbstat WHERE name IN ('file_text', 'file_text_key')", [], |r| r.get(0)).unwrap_or(-1);
        let rows: i64 = db.conn.query_row("SELECT count(*) FROM file_text", [], |r| r.get(0)).unwrap();
        for _ in 0..2 {
            let t = sysdirs::clock::Instant::now();
            let keys = sort_keys(&db.conn, FieldId::City).unwrap();
            let q = t.elapsed();
            let mut v: Vec<i64> = (1..=n).collect();
            let t2 = sysdirs::clock::Instant::now();
            v.sort_by(|a, b| cmp_keys(keys.get(a), keys.get(b), false).then(a.cmp(b)));
            eprintln!("sort 100k by city: query {:.1} ms ({} values), order {:.1} ms", q.as_secs_f64() * 1000.0, keys.len(), t2.elapsed().as_secs_f64() * 1000.0);
        }
        let t = sysdirs::clock::Instant::now();
        let _ = sort_keys(&db.conn, FieldId::Title).unwrap();
        eprintln!("sort 100k by title (own column, no values): query {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        eprintln!("file_text: {rows} rows, {:.1} MB with index ({:.0} bytes per photo)", size as f64 / 1e6, size as f64 / n as f64);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// 1.9.1: the further IPTC texts in an exported JPEG (on the Mac through ImageIO, elsewhere the own writer):
/// the contact as its struct, read back by the own reader; without the personal level no personal field.
#[cfg(test)]
mod export_iptc_tests {
    use super::*;

    #[test]
    fn exported_file_carries_contact_only_with_personal() {
        let dir = std::env::temp_dir().join(format!("graineo-export-iptc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("orig.jpg");
        std::fs::write(&orig, crate::exif_header::tests::jpeg_with(None)).unwrap();
        let pick = |id: FieldId| -> Option<String> {
            Some(match id {
                FieldId::ContactEmail => "ich@example.org".into(),
                FieldId::ContactCity => "Bremen".into(),
                FieldId::Credit => "Agentur".into(),
                FieldId::Sublocation => "Altstadt".into(),
                _ => return None,
            })
        };
        for personal in [true, false] {
            let texts = export_extras(personal, pick);
            // JPEG: ImageIO on the Mac, the own writer elsewhere (the own reader reads no PNG XMP back)
            for ext in ["jpg"] {
                let out = dir.join(format!("out-{personal}.{ext}"));
                image::RgbImage::from_pixel(8, 8, image::Rgb([120, 90, 60])).save(&out).unwrap();
                let f = crate::imageio::ExportFields { personal, texts: texts.clone(), ..Default::default() };
                crate::export_meta::write(&out, &orig, &f).unwrap();
                let m = crate::meta_read::read(&out);
                assert_eq!(m.text(FieldId::Credit), Some("Agentur"), "{ext} {personal}");
                if personal {
                    assert_eq!(m.text(FieldId::ContactEmail), Some("ich@example.org"), "{ext}: contact through the struct");
                    assert_eq!(m.text(FieldId::ContactCity), Some("Bremen"), "{ext}");
                    assert_eq!(m.text(FieldId::Sublocation), Some("Altstadt"), "{ext}");
                    let x = String::from_utf8_lossy(crate::exif_header::read(&out).unwrap().xmp.as_deref().unwrap_or_default()).into_owned();
                    assert!(x.contains("CreatorContactInfo"), "{ext}: {x}");
                } else {
                    for id in [FieldId::ContactEmail, FieldId::ContactCity, FieldId::Sublocation] {
                        assert_eq!(m.text(id), None, "{ext}: {id:?} without the personal level");
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
