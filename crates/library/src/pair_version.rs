//! RAW+JPEG pairs: which version of a pair is shown, and who holds the pair's marks.
//!
//! A RAW and a camera JPEG in the same folder with the same name (without extension, upper/lower case ignored) are
//! one shot ([`mark_pairs`]). Both stay photos of their own in the library (each keeps its own development), but the
//! grid shows the pair as one tile:
//!
//! - **Shown version** (RAW or JPEG, default RAW): stored here, one row in `pair_shown` per pair that shows its JPEG
//!   (keyed by the RAW's image). Older versions ignore the table (added without a schema step).
//! - **Marks are shared** (stars, flag, label, keywords): the RAW is their only owner ([`mark_owner`]). Reads and
//!   writes through the library (`Db::set_ratings`, `store::rating`/`set_meta`, `keywords::change`/`ids_of`) are
//!   redirected from the camera JPEG to its RAW; [`mark_pairs`] mirrors the RAW's rating onto the JPEG's grid row, so
//!   the grid, the filters and the Info panel see the pair's values on both halves.
//!
//! Pairs Lightroom showed as two photos (the JPEG has a Lightroom id) stay two photos, virtual copies are never part
//! of a pair. `crate::pairs` is something else: it removes camera JPEGs imported twice (cleanup on request).

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::{Db, Row};

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Which version of a pair is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Shown {
    #[default]
    Raw,
    Jpeg,
}

/// Name without extension, lower case: the key two files of a pair share.
fn root(name: &str) -> String {
    name.rsplit_once('.').map_or(name, |(s, _)| s).to_lowercase()
}

/// Can this original be the camera JPEG of a pair? (not from the Lightroom catalog: Lightroom showed it on its own)
fn jpeg_candidate(format: &str, from_lightroom: bool) -> bool {
    format == "JPG" && !from_lightroom
}

/// Largest share by which a camera JPEG's edge may exceed the RAW's edge (decoders report the active area, cameras
/// write a few pixels more), and the least number of pixels allowed in any case.
const EDGE_SHARE: f64 = 0.02;
const EDGE_MIN: f64 = 64.0;
/// Aspect ratios (long/short edge) that differ by more than this share are different shapes.
const ASPECT_TOLERANCE: f64 = 0.03;

fn dims(w: Option<i64>, h: Option<i64>) -> Option<(i64, i64)> {
    Some((w?, h?)).filter(|&(w, h)| w > 0 && h > 0)
}

/// Can a JPEG of this size be the camera JPEG of a RAW of that size? A camera JPEG is never larger than its RAW in the
/// sense of a bigger picture: a JPEG that has more pixels than the RAW along its long OR short edge (more than 2 %, at
/// least 64 px; orientation ignored, long edge against long edge) AND another aspect ratio is a stitched panorama or
/// a merge that happens to carry the RAW's name, not a pair. Same aspect ratio stays a pair even when larger: a
/// Quattro's high-resolution JPEG, a Canon S-RAW/M-RAW with the full-size JPEG. Unknown sizes speak for the pair (no
/// change without data; the pairing is judged again when the sizes are there).
pub fn camera_jpeg_fits(raw: Option<(i64, i64)>, jpeg: Option<(i64, i64)>) -> bool {
    let (Some((rw, rh)), Some((jw, jh))) = (raw.filter(|d| d.0 > 0 && d.1 > 0), jpeg.filter(|d| d.0 > 0 && d.1 > 0)) else { return true };
    let (rl, rs) = (rw.max(rh) as f64, rw.min(rh) as f64);
    let (jl, js) = (jw.max(jh) as f64, jw.min(jh) as f64);
    let over = |j: f64, r: f64| j > r + (r * EDGE_SHARE).max(EDGE_MIN);
    if !over(jl, rl) && !over(js, rs) {
        return true;
    }
    let (ra, ja) = (rl / rs, jl / js);
    (ra - ja).abs() / ra <= ASPECT_TOLERANCE
}

/// Detect RAW+JPEG pairs in grid rows: same folder, same name (see the module text); sets `sidecar_jpeg` on the RAW and
/// `jpeg_for` on the JPEG and mirrors the RAW's stars, flag and label onto the JPEG (the RAW owns the pair's marks).
/// Originals only, no copies.
pub fn mark_pairs(rows: &mut [Row]) {
    let mut raws: HashMap<(i64, String), usize> = HashMap::new();
    for (i, z) in rows.iter().enumerate() {
        if z.copy.is_none() && crate::is_raw(&z.format) {
            raws.insert((z.folder, root(&z.name)), i);
        }
    }
    let mut pairs = Vec::new();
    for (i, z) in rows.iter().enumerate() {
        if z.copy.is_none() && jpeg_candidate(&z.format, z.from_lightroom) {
            if let Some(&r) = raws.get(&(z.folder, root(&z.name))) {
                if camera_jpeg_fits(dims(rows[r].width, rows[r].height), dims(z.width, z.height)) {
                    pairs.push((r, i));
                }
            }
        }
    }
    for (r, j) in pairs {
        let (rb, jb) = (rows[r].image, rows[j].image);
        let (stars, flag, label) = (rows[r].stars, rows[r].flag, rows[r].label);
        // the RAW stands for one JPEG (the last, `a.jpg` and `a.jpeg` side by side): only that one is a hidden half; a
        // second one stays a photo of its own (it still shows the pair's marks, the RAW owns them)
        if let Some(p) = rows[r].sidecar_jpeg.replace(jb).and_then(|p| rows.iter().position(|z| z.image == p)) {
            rows[p].jpeg_for = None;
        }
        let z = &mut rows[j];
        z.jpeg_for = Some(rb);
        (z.stars, z.flag, z.label) = (stars, flag, label);
    }
}

/// Per collection: the pairs with both halves in it (`halves`: camera JPEG → its RAW, image ids).
pub fn pairs_in_collections(conn: &Connection, halves: &HashMap<i64, i64>) -> rusqlite::Result<HashMap<i64, usize>> {
    let mut found = HashMap::new();
    if halves.is_empty() {
        return Ok(found);
    }
    let mut st = conn.prepare_cached("SELECT collection, image FROM collection_image")?;
    let raws: std::collections::HashSet<i64> = halves.values().copied().collect();
    let mut all: std::collections::HashSet<(i64, i64)> = Default::default();
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let (collection, image) = (r.get(0)?, r.get(1)?);
        if halves.contains_key(&image) || raws.contains(&image) {
            all.insert((collection, image));
        }
    }
    for &(collection, image) in &all {
        if halves.get(&image).is_some_and(|raw| all.contains(&(collection, *raw))) {
            *found.entry(collection).or_default() += 1;
        }
    }
    Ok(found)
}

/// The file that holds the marks of `file`'s original: for the camera JPEG of a pair its RAW, else `file` itself.
/// Same rule as [`mark_pairs`] (that one works on the grid rows, this one on the database).
pub fn mark_owner_file(conn: &Connection, file: i64) -> i64 {
    owner_file(conn, file).ok().flatten().unwrap_or(file)
}

fn owner_file(conn: &Connection, file: i64) -> rusqlite::Result<Option<i64>> {
    let Some((folder, name, format, lr, jpeg_size)) = conn
        .prepare_cached("SELECT folder, name, format, lr_id IS NOT NULL, width, height FROM file WHERE id = ?1 AND status <> 4")?
        .query_row([file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, bool>(3)?, dims(r.get(4)?, r.get(5)?))))
        .optional()?
    else {
        return Ok(None);
    };
    if !jpeg_candidate(&format, lr) {
        return Ok(None);
    }
    let key = root(&name);
    // the names `KEY.*` as a range on the index (folder, name NOCASE): a flat folder of 20 000 photos is no scan per photo
    let (lo, hi) = (format!("{key}."), format!("{key}/"));
    let mut st = conn.prepare_cached(
        "SELECT d.id, d.name, d.format, d.width, d.height FROM file d WHERE d.folder = ?1 AND d.id <> ?2 AND d.status <> 4 AND d.name >= ?3 COLLATE NOCASE AND d.name < ?4 COLLATE NOCASE
           AND EXISTS (SELECT 1 FROM image b WHERE b.file = d.id AND b.copy IS NULL) ORDER BY d.id",
    )?;
    let found = st
        .query_map(params![folder, file, lo, hi], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, dims(r.get(3)?, r.get(4)?))))?
        .filter_map(Result::ok)
        .filter(|(_, n, fm, raw_size)| crate::is_raw(fm) && root(n) == key && camera_jpeg_fits(*raw_size, jpeg_size))
        .map(|(id, ..)| id)
        .last();
    Ok(found)
}

/// The camera JPEGs whose marks the RAW `file` holds (the other direction of [`mark_owner_file`]; more than one when
/// `a.jpg` and `a.jpeg` lie beside it), in id order; none when it has none.
pub fn camera_jpeg_files(conn: &Connection, file: i64) -> Vec<i64> {
    let Some((folder, name, format)) = conn
        .prepare_cached("SELECT folder, name, format FROM file WHERE id = ?1 AND status <> 4")
        .ok()
        .and_then(|mut st| st.query_row([file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).optional().ok().flatten())
    else {
        return Vec::new();
    };
    if !crate::is_raw(&format) {
        return Vec::new();
    }
    let key = root(&name);
    let (lo, hi) = (format!("{key}."), format!("{key}/"));
    let Ok(mut st) = conn.prepare_cached("SELECT d.id, d.name FROM file d WHERE d.folder = ?1 AND d.id <> ?2 AND d.status <> 4 AND d.format = 'JPG' AND d.lr_id IS NULL AND d.name >= ?3 COLLATE NOCASE AND d.name < ?4 COLLATE NOCASE ORDER BY d.id") else { return Vec::new() };
    let candidates: Vec<(i64, String)> = st.query_map(params![folder, file, lo, hi], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.filter_map(Result::ok).collect()).unwrap_or_default();
    candidates.into_iter().filter(|(_, n)| root(n) == key).map(|(id, _)| id).filter(|&j| owner_file(conn, j).ok().flatten() == Some(file)).collect()
}

/// What a JPEG lying beside a RAW is, for the actions that take "the camera JPEG" along (delete, move, rename).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Beside {
    /// No library row for the RAW or the JPEG (a viewed folder, not synced yet): the name alone decides, as before.
    Unknown,
    /// A photo of its own (a panorama, a Lightroom JPEG, a non-RAW's neighbour): never taken along.
    Own,
    /// The camera JPEG of this RAW (the file id of the JPEG): same decision as [`camera_jpeg_files`] and the grid.
    Half(i64),
}

/// The one answer to "is the JPEG `jpeg_name` in the folder of the RAW `raw_file` its camera JPEG?" for everything that
/// acts on files ([`camera_jpeg_files`] is the decision, the name only finds the row; the name's case is ignored).
pub fn jpeg_beside(conn: &Connection, raw_file: i64, jpeg_name: &str) -> Beside {
    let Some(folder) = conn
        .prepare_cached("SELECT folder FROM file WHERE id = ?1 AND status <> 4")
        .ok()
        .and_then(|mut st| st.query_row([raw_file], |r| r.get::<_, i64>(0)).optional().ok().flatten())
    else {
        return Beside::Unknown;
    };
    let Some(jpeg) = conn
        .prepare_cached("SELECT id FROM file WHERE folder = ?1 AND name = ?2 COLLATE NOCASE AND status <> 4 AND id <> ?3 ORDER BY id")
        .ok()
        .and_then(|mut st| st.query_row(params![folder, crate::nfc(jpeg_name), raw_file], |r| r.get::<_, i64>(0)).optional().ok().flatten())
    else {
        return Beside::Unknown;
    };
    if camera_jpeg_files(conn, raw_file).contains(&jpeg) {
        Beside::Half(jpeg)
    } else {
        Beside::Own
    }
}

/// The image that holds the marks of `image` (stars, flag, label, keywords): for the camera JPEG of a pair the RAW's
/// original, else `image` itself (virtual copies always themselves).
pub fn mark_owner(conn: &Connection, image: i64) -> i64 {
    let Ok(Some((file, copy))) = conn
        .prepare_cached("SELECT file, copy FROM image WHERE id = ?1")
        .and_then(|mut st| st.query_row([image], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))).optional())
    else {
        return image;
    };
    if copy.is_some() {
        return image;
    }
    match owner_file(conn, file).ok().flatten() {
        Some(raw) => conn
            .prepare_cached("SELECT id FROM image WHERE file = ?1 AND copy IS NULL")
            .and_then(|mut st| st.query_row([raw], |r| r.get(0)).optional())
            .ok()
            .flatten()
            .unwrap_or(image),
        None => image,
    }
}

/// [`mark_owner`] of several images, each owner once, in the order given.
pub fn mark_owners(conn: &Connection, images: &[i64]) -> Vec<i64> {
    let mut seen = HashSet::new();
    images.iter().map(|&b| mark_owner(conn, b)).filter(|b| seen.insert(*b)).collect()
}

/// The RAWs (image ids) of the pairs that show their JPEG.
pub fn jpeg_shown(conn: &Connection) -> R<HashSet<i64>> {
    let mut st = conn.prepare_cached("SELECT image FROM pair_shown").map_err(f)?;
    let v = st.query_map([], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<HashSet<i64>>>().map_err(f)?;
    Ok(v)
}

/// Set the shown version of these pairs (`raws`: the RAW's image of each pair), in one transaction. Returns the state
/// before, for ⌘Z ([`restore`]).
pub fn set(db: &Db, raws: &[i64], shown: Shown) -> R<Vec<(i64, Shown)>> {
    let before = states(&db.conn, raws)?;
    let changes: Vec<(i64, Shown)> = raws.iter().map(|&b| (b, shown)).collect();
    restore(db, &changes)?;
    Ok(before)
}

/// Put pairs back to these states (⌘Z of [`set`]).
pub fn restore(db: &Db, states: &[(i64, Shown)]) -> R<()> {
    let t = crate::now();
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    {
        let mut on = tx.prepare_cached("INSERT INTO pair_shown(image, time) VALUES(?1, ?2) ON CONFLICT(image) DO UPDATE SET time = excluded.time").map_err(f)?;
        let mut off = tx.prepare_cached("DELETE FROM pair_shown WHERE image = ?1").map_err(f)?;
        for &(b, s) in states {
            match s {
                Shown::Jpeg => on.execute(params![b, t]).map_err(f)?,
                Shown::Raw => off.execute([b]).map_err(f)?,
            };
        }
    }
    tx.commit().map_err(f)
}

fn states(conn: &Connection, raws: &[i64]) -> R<Vec<(i64, Shown)>> {
    let mut st = conn.prepare_cached("SELECT 1 FROM pair_shown WHERE image = ?1").map_err(f)?;
    raws.iter()
        .map(|&b| st.query_row([b], |_| Ok(())).optional().map(|o| (b, if o.is_some() { Shown::Jpeg } else { Shown::Raw })).map_err(f))
        .collect()
}

/// `info` key: the marks camera JPEGs had of their own (from before 1.9, or set while the pair showed as two photos)
/// were taken over by their RAWs ([`adopt_jpeg_marks`]).
pub const ADOPTED_KEY: &str = "pair_marks_adopted";

/// Pairs per transaction in [`adopt_jpeg_marks`] (short write locks: the UI's writes get in between).
const ADOPT_BATCH: usize = 64;

/// Once per library: camera JPEGs that carry marks of their own (stars, flag, label, keywords; set while they were
/// photos of their own) give them to their RAW, which owns the pair's marks since 1.9: stars, flag and label only where
/// the RAW has none, keywords joined. The JPEG's own values stay untouched (nothing reads them any more). Short
/// transactions; run in the background. Returns the number of RAWs that got something (0 also when done before).
pub fn adopt_jpeg_marks(db: &Db) -> R<usize> {
    if db.info(ADOPTED_KEY).is_some() {
        return Ok(0);
    }
    // camera JPEG candidates with own marks (originals, not from the Lightroom catalog)
    let jpegs: Vec<i64> = {
        let mut st = db
            .conn
            .prepare(
                "SELECT b.id FROM image b JOIN file d ON d.id = b.file
                 WHERE b.copy IS NULL AND d.format = 'JPG' AND d.lr_id IS NULL AND d.status <> 4
                   AND (b.stars <> 0 OR b.flag <> 0 OR b.label <> 0 OR EXISTS (SELECT 1 FROM image_keyword k WHERE k.image = b.id))
                 ORDER BY b.id",
            )
            .map_err(f)?;
        let v = st.query_map([], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<Vec<i64>>>().map_err(f)?;
        v
    };
    let pairs: Vec<(i64, i64)> = jpegs.into_iter().map(|j| (j, mark_owner(&db.conn, j))).filter(|(j, r)| j != r).collect();
    let mut got = HashSet::new();
    let mut keywords: Vec<(i64, Vec<i64>)> = Vec::new();
    for chunk in pairs.chunks(ADOPT_BATCH) {
        let t = crate::now();
        let (marked, kws) = db.write_block(|tx, _| -> R<(Vec<i64>, Vec<(i64, Vec<i64>)>)> {
        let (mut marked, mut kws) = (Vec::new(), Vec::new());
        {
            let mut get = tx.prepare_cached("SELECT stars, flag, label FROM image WHERE id = ?1").map_err(f)?;
            let mut put = tx.prepare_cached("UPDATE image SET stars = ?2, flag = ?3, label = ?4, changed = ?5, rating_time = ?5 WHERE id = ?1").map_err(f)?;
            let mut kw = tx.prepare_cached("SELECT keyword FROM image_keyword WHERE image = ?1 ORDER BY keyword").map_err(f)?;
            for &(jpg, raw) in chunk {
                let read = |st: &mut rusqlite::CachedStatement, b: i64| st.query_row([b], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)));
                let (js, jf, jl) = read(&mut get, jpg).map_err(f)?;
                let (rs, rf, rl) = read(&mut get, raw).map_err(f)?;
                let pick = |own: i64, other: i64| if own == 0 { other } else { own };
                let new = (pick(rs, js), pick(rf, jf), pick(rl, jl));
                if new != (rs, rf, rl) {
                    put.execute(params![raw, new.0, new.1, new.2, t]).map_err(f)?;
                    marked.push(raw);
                }
                let k = kw.query_map([jpg], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<Vec<i64>>>().map_err(f)?;
                if !k.is_empty() {
                    kws.push((raw, k));
                }
            }
        }
        Ok((marked, kws))
        })?;
        got.extend(marked);
        keywords.extend(kws);
    }
    // keywords: the usual way (only new ones are written; search entry and sidecar follow), one short step per RAW
    for (raw, k) in keywords {
        let have: HashSet<i64> = crate::keywords::ids_of(&db.conn, raw)?.into_iter().collect();
        if k.iter().any(|x| !have.contains(x)) {
            crate::keywords::change(db, &[raw], &k, &[])?;
            got.insert(raw);
        }
    }
    // sidecars (only written where the user switched them on) of the RAWs whose rating changed
    for &raw in &got {
        if let Ok(file) = db.conn.query_row("SELECT file FROM image WHERE id = ?1", [raw], |r| r.get::<_, i64>(0)) {
            let _ = crate::sync::write_sidecar(db, file);
        }
    }
    db.set_info(ADOPTED_KEY, &crate::now().to_string()).map_err(f)?;
    Ok(got.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library in its own temporary folder (removed when the guard goes).
    pub(crate) struct TempLib(std::path::PathBuf);
    impl Drop for TempLib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn library() -> (TempLib, Db) {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("graineo-pairs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own')", []).unwrap();
        db.conn.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).unwrap();
        (TempLib(dir), db)
    }

    /// A file with its original image; returns (file, image).
    fn photo(db: &Db, name: &str, format: &str, lr: Option<i64>) -> (i64, i64) {
        db.conn.execute("INSERT INTO file(folder, name, format, lr_id) VALUES(1, ?1, ?2, ?3)", params![name, format, lr]).unwrap();
        let file = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
        (file, db.conn.last_insert_rowid())
    }

    #[test]
    fn the_raw_owns_the_marks_of_its_camera_jpeg() {
        let (_d, db) = library();
        let (raw_f, raw) = photo(&db, "DSCF7106.RAF", "RAF", None);
        let (jpg_f, jpg) = photo(&db, "dscf7106.JPG", "JPG", None);
        let (_, alone) = photo(&db, "DSCF7107.JPG", "JPG", None);
        assert_eq!(mark_owner(&db.conn, jpg), raw);
        assert_eq!(mark_owner_file(&db.conn, jpg_f), raw_f);
        assert_eq!(mark_owner(&db.conn, raw), raw);
        assert_eq!(mark_owner(&db.conn, alone), alone, "a JPEG without RAW is its own owner");
        assert_eq!(mark_owners(&db.conn, &[jpg, raw, alone]), vec![raw, alone]);
        // a virtual copy of the JPEG keeps its own marks
        db.conn.execute("INSERT INTO image(file, copy) VALUES(?1, 'Kopie 1')", [jpg_f]).unwrap();
        let copy = db.conn.last_insert_rowid();
        assert_eq!(mark_owner(&db.conn, copy), copy);
    }

    #[test]
    fn a_lightroom_jpeg_and_names_like_patterns_stay_apart() {
        let (_d, db) = library();
        let (_, _raw) = photo(&db, "IMG_1.CR2", "CR2", Some(1));
        let (_, lr_jpg) = photo(&db, "IMG_1.JPG", "JPG", Some(2));
        assert_eq!(mark_owner(&db.conn, lr_jpg), lr_jpg, "Lightroom showed both: they stay two photos");
        // `_` and `%` in names are no wildcards
        let (_, _r) = photo(&db, "AB1.RAF", "RAF", None);
        let (_, j) = photo(&db, "A_1.JPG", "JPG", None);
        assert_eq!(mark_owner(&db.conn, j), j);
    }

    #[test]
    fn shown_version_is_stored_and_restored() {
        let (_d, db) = library();
        let (_, raw) = photo(&db, "A.RAF", "RAF", None);
        let (_, raw2) = photo(&db, "B.RAF", "RAF", None);
        assert!(jpeg_shown(&db.conn).unwrap().is_empty(), "default: the RAW");
        let before = set(&db, &[raw, raw2], Shown::Jpeg).unwrap();
        assert_eq!(before, vec![(raw, Shown::Raw), (raw2, Shown::Raw)]);
        assert_eq!(jpeg_shown(&db.conn).unwrap(), HashSet::from([raw, raw2]));
        let before2 = set(&db, &[raw2], Shown::Raw).unwrap();
        assert_eq!(jpeg_shown(&db.conn).unwrap(), HashSet::from([raw]));
        restore(&db, &before2).unwrap();
        restore(&db, &before).unwrap();
        assert!(jpeg_shown(&db.conn).unwrap().is_empty(), "⌘Z of both steps: as before");
        // removing the RAW takes its row along
        set(&db, &[raw], Shown::Jpeg).unwrap();
        db.conn.execute("DELETE FROM image WHERE id = ?1", [raw]).unwrap();
        assert!(jpeg_shown(&db.conn).unwrap().is_empty());
    }

    #[test]
    fn rating_and_keywords_of_the_jpeg_go_to_the_raw() {
        let (_d, db) = library();
        let (raw_f, raw) = photo(&db, "P.RAF", "RAF", None);
        let (jpg_f, jpg) = photo(&db, "P.JPG", "JPG", None);
        let stars = |b: i64| db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [b], |r| r.get::<_, i64>(0)).unwrap();
        db.set_ratings(&[(jpg, 4, 1, 2)]).unwrap();
        assert_eq!((stars(raw), stars(jpg)), (4, 0), "one owner: only the RAW holds the rating");
        assert_eq!(crate::store::rating(&db.conn, jpg_f, None), Some((4, 1, 2)), "the JPEG reads the pair's rating");
        assert_eq!(crate::store::rating(&db.conn, raw_f, None), Some((4, 1, 2)));
        db.set_rating(&[jpg, raw], Some(2), None, None).unwrap();
        assert_eq!((stars(raw), stars(jpg)), (2, 0));
        // keywords: assigned on the JPEG, held by the RAW, read on both
        let k = crate::keywords::child(&db.conn, None, "Libelle").unwrap();
        crate::keywords::change(&db, &[jpg], &[k], &[]).unwrap();
        assert_eq!(crate::keywords::ids_of(&db.conn, raw).unwrap(), vec![k]);
        assert_eq!(crate::keywords::ids_of(&db.conn, jpg).unwrap(), vec![k]);
        assert_eq!(db.keywords_of(jpg).unwrap(), vec!["Libelle".to_string()]);
        let on_jpg: i64 = db.conn.query_row("SELECT count(*) FROM image_keyword WHERE image = ?1", [jpg], |r| r.get(0)).unwrap();
        assert_eq!(on_jpg, 0);
        crate::keywords::change(&db, &[jpg, raw], &[], &[k]).unwrap();
        assert!(crate::keywords::ids_of(&db.conn, raw).unwrap().is_empty());
    }

    #[test]
    fn old_jpeg_marks_go_to_the_raw_once() {
        let (_d, db) = library();
        let stars = |b: i64| db.conn.query_row("SELECT stars, flag, label FROM image WHERE id = ?1", [b], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).unwrap();
        let set = |b: i64, s: i64, m: i64, e: i64| db.conn.execute("UPDATE image SET stars = ?2, flag = ?3, label = ?4 WHERE id = ?1", params![b, s, m, e]).unwrap();
        let kw = |b: i64, k: i64| db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, ?2)", params![b, k]).unwrap();
        let k1 = crate::keywords::child(&db.conn, None, "Libelle").unwrap();
        let k2 = crate::keywords::child(&db.conn, None, "Teich").unwrap();
        // A: RAW empty, JPEG rated with keyword → all to the RAW
        let (_, a_raw) = photo(&db, "A.RAF", "RAF", None);
        let (_, a_jpg) = photo(&db, "A.JPG", "JPG", None);
        set(a_jpg, 4, 1, 2);
        kw(a_jpg, k1);
        // B: RAW has stars and a keyword of its own, JPEG other stars, a flag and another keyword → RAW keeps its
        // stars, takes the flag, keywords joined
        let (_, b_raw) = photo(&db, "B.X3F", "X3F", None);
        let (_, b_jpg) = photo(&db, "B.JPG", "JPG", None);
        set(b_raw, 2, 0, 0);
        set(b_jpg, 5, -1, 0);
        kw(b_raw, k2);
        kw(b_jpg, k1);
        // C: a JPEG of its own (no RAW) and a Lightroom JPEG next to its RAW stay as they are
        let (_, c_jpg) = photo(&db, "C.JPG", "JPG", None);
        set(c_jpg, 3, 0, 0);
        let (_, d_raw) = photo(&db, "D.CR2", "CR2", Some(1));
        let (_, d_jpg) = photo(&db, "D.JPG", "JPG", Some(2));
        set(d_jpg, 1, 0, 0);
        assert_eq!(adopt_jpeg_marks(&db).unwrap(), 2);
        assert_eq!(stars(a_raw), (4, 1, 2));
        assert_eq!(crate::keywords::ids_of(&db.conn, a_raw).unwrap(), vec![k1]);
        assert_eq!(stars(b_raw), (2, -1, 0), "own stars stay, the empty flag is taken");
        let mut b_kw = crate::keywords::ids_of(&db.conn, b_raw).unwrap();
        b_kw.sort();
        let mut want = vec![k1, k2];
        want.sort();
        assert_eq!(b_kw, want, "keywords joined");
        assert_eq!((stars(c_jpg), stars(d_raw), stars(d_jpg)), ((3, 0, 0), (0, 0, 0), (1, 0, 0)));
        assert!(db.info(ADOPTED_KEY).is_some());
        // once per library: later JPEG values (none can be set through the library any more) are not taken again
        set(a_raw, 0, 0, 0);
        assert_eq!(adopt_jpeg_marks(&db).unwrap(), 0);
        assert_eq!(stars(a_raw), (0, 0, 0));
    }

    #[test]
    fn mark_pairs_mirrors_the_raws_rating() {
        let raw = Row { image: 1, file: 1, folder: 1, name: "X.RAF".into(), format: "RAF".into(), stars: 4, flag: 1, label: 2, ..Row::default() };
        let jpg = Row { image: 2, file: 2, folder: 1, name: "X.JPG".into(), format: "JPG".into(), stars: 1, ..Row::default() };
        let mut rows = vec![raw, jpg];
        mark_pairs(&mut rows);
        assert_eq!((rows[0].sidecar_jpeg, rows[1].jpeg_for), (Some(2), Some(1)));
        assert_eq!((rows[1].stars, rows[1].flag, rows[1].label), (4, 1, 2));
    }

    /// `a.jpg` and `a.jpeg` beside `a.CR3`: the RAW stands for one of them, the other stays a photo of its own.
    #[test]
    fn two_jpegs_of_one_name_leave_one_visible() {
        let row = |image: i64, name: &str, format: &str| Row { image, file: image, folder: 1, name: name.into(), format: format.into(), ..Row::default() };
        let mut rows = vec![row(1, "a.CR3", "CR3"), row(2, "a.jpg", "JPG"), row(3, "a.jpeg", "JPG")];
        mark_pairs(&mut rows);
        assert_eq!(rows[0].sidecar_jpeg, Some(3));
        assert_eq!((rows[1].jpeg_for, rows[2].jpeg_for), (None, Some(1)));
    }

    fn sized(db: &Db, file: i64, w: i64, h: i64) {
        db.conn.execute("UPDATE file SET width = ?2, height = ?3 WHERE id = ?1", params![file, w, h]).unwrap();
    }

    #[test]
    fn size_rule_keeps_camera_pairs_and_drops_panoramas() {
        let (raw, tall, wide) = (Some((6000, 4000)), Some((4000, 6000)), Some((12000, 3000)));
        assert!(camera_jpeg_fits(raw, Some((6000, 4000))), "same size");
        assert!(camera_jpeg_fits(raw, Some((6016, 4016))), "a few pixels more");
        assert!(camera_jpeg_fits(raw, Some((3000, 2000))), "smaller");
        assert!(camera_jpeg_fits(raw, Some((6000, 3376))), "16:9 from 3:2 is smaller");
        assert!(camera_jpeg_fits(raw, tall) && camera_jpeg_fits(tall, raw), "rotated: long against long edge");
        assert!(!camera_jpeg_fits(raw, wide), "a panorama is wider than the RAW");
        assert!(!camera_jpeg_fits(raw, Some((6000, 7000))), "taller, other shape");
        assert!(camera_jpeg_fits(raw, Some((6000, 9000))), "same shape (3:2 rotated and larger) is a larger copy, not a panorama");
        assert!(!camera_jpeg_fits(tall, Some((3000, 12000))), "rotated RAW, panorama");
        assert!(camera_jpeg_fits(Some((5424, 3616)), Some((7680, 5120))), "Quattro high-resolution JPEG: same shape, larger");
        assert!(camera_jpeg_fits(Some((3000, 2000)), Some((6000, 4000))), "S-RAW with the full-size JPEG");
        assert!(camera_jpeg_fits(None, wide) && camera_jpeg_fits(raw, None) && camera_jpeg_fits(raw, Some((0, 0))), "no data: pair as before");
    }

    #[test]
    fn a_panorama_with_the_name_of_a_raw_is_no_half_of_it() {
        let (_d, db) = library();
        let (raw_f, raw) = photo(&db, "DSC01234.ARW", "ARW", None);
        let (pano_f, pano) = photo(&db, "DSC01234.jpg", "JPG", None);
        sized(&db, raw_f, 6000, 4000);
        // no size on the JPEG yet: a pair as before
        assert_eq!(mark_owner(&db.conn, pano), raw);
        assert_eq!(camera_jpeg_files(&db.conn, raw_f), vec![pano_f]);
        // the size arrives: the pair is judged again (the database side asks every time)
        sized(&db, pano_f, 14000, 4000);
        assert_eq!(mark_owner(&db.conn, pano), pano);
        assert_eq!(mark_owner_file(&db.conn, pano_f), pano_f);
        assert!(camera_jpeg_files(&db.conn, raw_f).is_empty(), "actions on the RAW leave the panorama alone");
        // a rating of the panorama stays on the panorama
        db.set_ratings(&[(pano, 3, 0, 0)]).unwrap();
        let st = |b: i64| db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [b], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((st(pano), st(raw)), (3, 0));
    }

    #[test]
    fn the_camera_jpeg_wins_over_a_panorama_of_the_same_name() {
        let (_d, db) = library();
        let (raw_f, raw) = photo(&db, "A.CR3", "CR3", None);
        let (cam_f, cam) = photo(&db, "A.jpg", "JPG", None);
        let (pano_f, pano) = photo(&db, "A.jpeg", "JPG", None);
        sized(&db, raw_f, 6000, 4000);
        sized(&db, cam_f, 6000, 4000);
        sized(&db, pano_f, 15000, 4000);
        assert_eq!((mark_owner(&db.conn, cam), mark_owner(&db.conn, pano)), (raw, pano));
        assert_eq!(camera_jpeg_files(&db.conn, raw_f), vec![cam_f]);
        // the grid: the camera JPEG is the hidden half although the panorama's name sorts after it
        let row = |image: i64, file: i64, name: &str, format: &str, w: i64, h: i64| Row { image, file, folder: 1, name: name.into(), format: format.into(), width: Some(w), height: Some(h), ..Row::default() };
        let mut rows = vec![row(raw, raw_f, "A.CR3", "CR3", 6000, 4000), row(cam, cam_f, "A.jpg", "JPG", 6000, 4000), row(pano, pano_f, "A.jpeg", "JPG", 15000, 4000)];
        mark_pairs(&mut rows);
        assert_eq!(rows[0].sidecar_jpeg, Some(cam));
        assert_eq!((rows[1].jpeg_for, rows[2].jpeg_for), (Some(raw), None));
    }

    #[test]
    fn mark_pairs_follows_the_sizes() {
        let row = |image: i64, name: &str, format: &str, size: Option<(i64, i64)>| Row { image, file: image, folder: 1, name: name.into(), format: format.into(), width: size.map(|s| s.0), height: size.map(|s| s.1), stars: 2, ..Row::default() };
        // no size: a pair
        let mut rows = vec![row(1, "P.RAF", "RAF", None), row(2, "P.JPG", "JPG", None)];
        mark_pairs(&mut rows);
        assert_eq!(rows[1].jpeg_for, Some(1));
        // the sizes there: apart, the panorama keeps its own marks
        let mut rows = vec![row(1, "P.RAF", "RAF", Some((6000, 4000))), Row { stars: 0, ..row(2, "P.JPG", "JPG", Some((12000, 3000))) }];
        mark_pairs(&mut rows);
        assert_eq!((rows[0].sidecar_jpeg, rows[1].jpeg_for, rows[1].stars), (None, None, 0));
        // the Quattro case and a rotated camera JPEG stay pairs
        let mut rows = vec![row(1, "Q.X3F", "X3F", Some((5424, 3616))), row(2, "Q.JPG", "JPG", Some((7680, 5120))), row(3, "R.CR3", "CR3", Some((6000, 4000))), row(4, "R.JPG", "JPG", Some((4000, 6000)))];
        mark_pairs(&mut rows);
        assert_eq!((rows[1].jpeg_for, rows[3].jpeg_for), (Some(1), Some(3)));
    }
    #[test]
    fn jpeg_beside_follows_the_pair_decision() {
        let (_d, db) = library();
        let (raw_f, _) = photo(&db, "A.CR3", "CR3", None);
        let (cam_f, _) = photo(&db, "A.jpg", "JPG", None);
        let (pano_f, _) = photo(&db, "A.jpeg", "JPG", None);
        let (lr_f, _) = photo(&db, "B.JPG", "JPG", Some(5));
        let (_, _) = photo(&db, "B.CR3", "CR3", None);
        for (f, w, h) in [(raw_f, 6000, 4000), (cam_f, 6000, 4000), (pano_f, 15000, 4000)] {
            db.conn.execute("UPDATE file SET width = ?2, height = ?3 WHERE id = ?1", params![f, w, h]).unwrap();
        }
        // the name's case is ignored, the panorama is a photo of its own
        assert_eq!(jpeg_beside(&db.conn, raw_f, "A.JPG"), Beside::Half(cam_f));
        assert_eq!(jpeg_beside(&db.conn, raw_f, "a.jpeg"), Beside::Own);
        assert_eq!(jpeg_beside(&db.conn, raw_f, "A.jpg"), Beside::Half(cam_f));
        // not in the library: the name decides (caller), and a Lightroom JPEG never is a camera JPEG
        assert_eq!(jpeg_beside(&db.conn, raw_f, "A.png"), Beside::Unknown);
        let b_raw: i64 = db.conn.query_row("SELECT id FROM file WHERE name = 'B.CR3'", [], |r| r.get(0)).unwrap();
        assert_eq!(jpeg_beside(&db.conn, b_raw, "B.JPG"), Beside::Own);
        assert_eq!(jpeg_beside(&db.conn, 9999, "A.jpg"), Beside::Unknown);
        let _ = lr_f;
    }
}
