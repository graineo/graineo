//! Reading a Capture One catalog (`Name.cocatalog/Name.cocatalogdb`).
//!
//! Safety: the catalog is never opened in place. A non-empty `-journal` or `-wal` next to the database means Capture
//! One is writing: refused ([`Error::CatalogBusy`]). A `writelock` file in the package means the catalog may be open:
//! read anyway, with a warning. The database is copied to a private snapshot in the temp folder, the snapshot is
//! opened read-only (`query_only`), and size/modification time of the original are compared before and after; a
//! change means one retry, then [`Error::ChangedWhileReading`].
//!
//! Values (see the module docs of [`crate::capture_one`] for sources):
//! - rating `ZVARIANTMETADATA.ZBASIC_RATING` 0–5; color `ZCOLOR_TAG_INDEX` 0 none, 1 red, 2 orange, 3 yellow,
//!   4 green, 5 blue, 6 pink, 7 purple; the metadata layer that counts is combined > adjustment > default;
//! - no pick/reject flag in catalogs ([`ForeignPhoto::flag`] is `None`) **[unconfirmed that none exists]**;
//! - times are Unix seconds (REAL); `-62135596800` (year 1) = no date; `ZEXP_DATE` is the camera clock stored as UTC
//!   and is returned as wall-clock time without zone;
//! - variants are ordered by `ZINDEX` (only for ordering); only the first one is returned unless
//!   [`ReadOptions::all_variants`]. Whether `ZSELECTEDVARIANTS` marks a different "selected" variant is
//!   **[unconfirmed]**, so the first by `ZINDEX` counts as selected;
//! - trashed images (`ZIMAGE.ZISTRASHED`) are skipped and counted.

use super::collections;
use super::keywords;
use super::paths::{resolve, Location, Resolved, System};
use super::schema::{int, nonempty, real, reference, text, Schema};
use crate::{label, time::CaptureTime, Error, ForeignImport, ForeignPhoto, ForeignSource, Program, ReadOptions, Result, Storage, WarningCode};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Capture One's "no date" (0001-01-01 in Unix seconds).
pub const NO_DATE: f64 = -62_135_596_800.0;

/// Reads the catalog at `path` (the `.cocatalog` package/folder or the `.cocatalogdb` file).
pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    let db = locate_database(path)?;
    let catalog_dir = db.parent().map(Path::to_path_buf).unwrap_or_default();
    for _attempt in 0..2 {
        check_not_busy(&db)?;
        let before = stamp(&db)?;
        let snapshot = Snapshot::take(&db)?;
        let result = read_snapshot(&snapshot.path, &catalog_dir, options);
        drop(snapshot);
        if stamp(&db)? == before {
            let mut import = result?;
            if catalog_dir.join("writelock").exists() {
                import.warn(WarningCode::CatalogMayBeOpen, "writelock present: the catalog may be open in Capture One; read from a snapshot");
            }
            return Ok(import);
        }
    }
    Err(Error::ChangedWhileReading { path: db })
}

/// The `.cocatalogdb` of a package/folder, or the file itself.
pub fn locate_database(path: &Path) -> Result<PathBuf> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, e))?;
    if meta.is_file() {
        return Ok(path.to_path_buf());
    }
    let mut dbs: Vec<PathBuf> = fs::read_dir(path)
        .map_err(|e| Error::io(path, e))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cocatalogdb")) && p.is_file())
        .collect();
    dbs.sort();
    match dbs.len() {
        1 => Ok(dbs.remove(0)),
        0 => Err(Error::NotRecognized { path: path.to_path_buf(), reason: "no .cocatalogdb inside".into() }),
        _ => {
            // a package holds one database; prefer the one named like the package
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase());
            dbs.iter()
                .find(|d| d.file_stem().map(|s| s.to_string_lossy().to_lowercase()) == stem)
                .cloned()
                .ok_or_else(|| Error::NotRecognized { path: path.to_path_buf(), reason: "several .cocatalogdb inside".into() })
        }
    }
}

fn sibling(db: &Path, suffix: &str) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn check_not_busy(db: &Path) -> Result<()> {
    for suffix in ["-journal", "-wal"] {
        if fs::metadata(sibling(db, suffix)).map(|m| m.len() > 0).unwrap_or(false) {
            return Err(Error::CatalogBusy { path: db.to_path_buf() });
        }
    }
    Ok(())
}

fn stamp(db: &Path) -> Result<(u64, Option<SystemTime>)> {
    let m = fs::metadata(db).map_err(|e| Error::io(db, e))?;
    Ok((m.len(), m.modified().ok()))
}

/// Private copy of the database in the temp folder, removed on drop.
struct Snapshot {
    path: PathBuf,
}

impl Snapshot {
    fn take(db: &Path) -> Result<Snapshot> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let name = format!("foreign-catalog-{}-{nanos}-{}.sqlite", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        fs::copy(db, &path).map_err(|e| Error::io(db, e))?;
        Ok(Snapshot { path })
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn read_snapshot(snapshot: &Path, catalog_dir: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    let conn = Connection::open_with_flags(snapshot, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.pragma_update(None, "query_only", 1)?;
    // foreign file: no functions in views/triggers, no tampering with the schema (best effort)
    let _ = conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false);
    let _ = conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true);
    // fails here, not later, if the file is no SQLite database
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase => Error::NotRecognized { path: catalog_dir.to_path_buf(), reason: "not an SQLite database".into() },
        e => Error::Sqlite(e),
    })?;
    read_connection(&conn, catalog_dir, options, System::current())
}

struct Image {
    pk: i64,
    location: Option<i64>,
    file_name: String,
    uuid: Option<String>,
    trashed: bool,
    capture: Option<f64>,
}

struct Variant {
    pk: i64,
    order: i64,
    uuid: Option<String>,
    /// combined, adjustment, default
    layers: [Option<i64>; 3],
}

#[derive(Default)]
struct Meta {
    rating: Option<i64>,
    color: Option<i64>,
    keywords: Option<String>,
    title: Option<String>,
    caption: Option<String>,
}

/// Reads an already opened catalog connection. `system` decides which root counts as local.
pub(crate) fn read_connection(conn: &Connection, catalog_dir: &Path, options: &ReadOptions, system: System) -> Result<ForeignImport> {
    let schema = Schema::load(conn)?;
    if !schema.has("ZIMAGE", "Z_PK") || !schema.has("ZIMAGE", "ZIMAGEFILENAME") {
        return Err(Error::NotRecognized { path: catalog_dir.to_path_buf(), reason: "no ZIMAGE table: not a Capture One catalog".into() });
    }
    for col in ["ZIMAGELOCATION"] {
        if !schema.has("ZIMAGE", col) {
            return Err(Error::MissingSchema { what: format!("ZIMAGE.{col}") });
        }
    }
    for col in ["Z_PK", "ZRELATIVEPATH"] {
        if !schema.has("ZPATHLOCATION", col) {
            return Err(Error::MissingSchema { what: format!("ZPATHLOCATION.{col}") });
        }
    }

    // catalog identity and version
    let (doc_uuid, root) = if schema.has("ZDOCUMENTCONTENT", "ZDOCUMENTUUID") {
        conn.query_row(&format!("SELECT {} FROM ZDOCUMENTCONTENT LIMIT 1", schema.select("ZDOCUMENTCONTENT", &["ZDOCUMENTUUID", "ZROOTCOLLECTION"])), [], |r| {
            Ok((nonempty(&r.get::<_, Value>(0)?), reference(&r.get::<_, Value>(1)?)))
        })
        .unwrap_or((None, None))
    } else {
        (None, None)
    };
    let version = if schema.has("ZVERSIONINFO", "ZVERSION") {
        conn.query_row(&format!("SELECT {} FROM ZVERSIONINFO ORDER BY ZVERSION DESC LIMIT 1", schema.select("ZVERSIONINFO", &["ZVERSION", "ZAUTHOR"])), [], |r| {
            Ok((int(&r.get::<_, Value>(0)?), nonempty(&r.get::<_, Value>(1)?)))
        })
        .ok()
        .and_then(|(v, author)| match (v, author) {
            (Some(v), Some(a)) => Some(format!("{a} (schema {v})")),
            (Some(v), None) => Some(format!("schema {v}")),
            (None, a) => a,
        })
    } else {
        None
    };
    let source = ForeignSource { program: Program::CaptureOne, version, catalog_id: doc_uuid.clone() };
    let mut import = ForeignImport::new(source.clone());

    // locations
    let mut locations: HashMap<i64, Location> = HashMap::new();
    {
        let sql = format!("SELECT {} FROM ZPATHLOCATION", schema.select("ZPATHLOCATION", &["Z_PK", "ZISRELATIVE", "ZRELATIVEPATH", "ZMACROOT", "ZWINROOT"]));
        let mut st = conn.prepare(&sql)?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            let v = |i: usize| r.get::<_, Value>(i);
            let Some(pk) = int(&v(0)?) else { continue };
            locations.insert(
                pk,
                Location { is_relative: int(&v(1)?) == Some(1), relative: text(&v(2)?).unwrap_or_default(), mac_root: text(&v(3)?), win_root: text(&v(4)?) },
            );
        }
    }

    // metadata by layer
    let mut metas: HashMap<i64, Meta> = HashMap::new();
    if schema.has("ZVARIANTMETADATA", "ZLAYER") {
        let sql = format!(
            "SELECT {} FROM ZVARIANTMETADATA",
            schema.select("ZVARIANTMETADATA", &["ZLAYER", "ZBASIC_RATING", "ZCOLOR_TAG_INDEX", "ZCONTENT_KEYWORDS", "ZSTATUS_TITLE", "ZCONTENT_DESCRIPTION"])
        );
        let mut st = conn.prepare(&sql)?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            let v = |i: usize| r.get::<_, Value>(i);
            let Some(layer) = reference(&v(0)?) else { continue };
            metas.entry(layer).or_insert(Meta {
                rating: int(&v(1)?),
                color: int(&v(2)?),
                keywords: text(&v(3)?),
                title: nonempty(&v(4)?),
                caption: nonempty(&v(5)?),
            });
        }
    } else {
        import.warn(WarningCode::SchemaGap, "no ZVARIANTMETADATA table: ratings, colors and keywords are not read");
    }

    // variants by image
    let mut variants: HashMap<i64, Vec<Variant>> = HashMap::new();
    if schema.has("ZVARIANT", "ZIMAGE") && schema.has("ZVARIANT", "Z_PK") {
        let sql = format!(
            "SELECT {} FROM ZVARIANT",
            schema.select("ZVARIANT", &["Z_PK", "ZIMAGE", "ZINDEX", "ZVARIANTUUID", "ZCOMBINEDSETTINGS", "ZADJUSTMENTLAYER", "ZDEFAULTLAYER"])
        );
        let mut st = conn.prepare(&sql)?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            let v = |i: usize| r.get::<_, Value>(i);
            let (Some(pk), Some(image)) = (int(&v(0)?), reference(&v(1)?)) else { continue };
            variants.entry(image).or_default().push(Variant {
                pk,
                order: int(&v(2)?).unwrap_or(i64::MAX),
                uuid: nonempty(&v(3)?),
                layers: [reference(&v(4)?), reference(&v(5)?), reference(&v(6)?)],
            });
        }
        for list in variants.values_mut() {
            list.sort_by_key(|v| (v.order, v.pk));
        }
    } else {
        import.warn(WarningCode::SchemaGap, "no ZVARIANT table: one photo per image, without ratings and colors");
    }

    let cols = collections::load(conn, &schema, root, &mut import)?;

    // images
    let sql = format!("SELECT {} FROM ZIMAGE ORDER BY Z_PK", schema.select("ZIMAGE", &["Z_PK", "ZIMAGELOCATION", "ZIMAGEFILENAME", "ZIMAGEUUID", "ZISTRASHED", "ZEXP_DATE"]));
    let mut st = conn.prepare(&sql)?;
    let mut q = st.query([])?;
    let mut images = Vec::new();
    while let Some(r) = q.next()? {
        let v = |i: usize| r.get::<_, Value>(i);
        let Some(pk) = int(&v(0)?) else { continue };
        images.push(Image {
            pk,
            location: reference(&v(1)?),
            file_name: text(&v(2)?).unwrap_or_default(),
            uuid: nonempty(&v(3)?),
            trashed: int(&v(4)?).unwrap_or(0) != 0,
            capture: real(&v(5)?),
        });
    }
    drop(q);
    drop(st);

    let none: Vec<Variant> = Vec::new();
    for image in images {
        if image.trashed {
            import.skipped.trashed += 1;
            continue;
        }
        let (path, storage, online) = match image.location.and_then(|l| locations.get(&l)) {
            Some(loc) => match resolve(catalog_dir, loc, &image.file_name, system) {
                Resolved::Local { path, managed } => {
                    let online = path.is_file();
                    (path, if managed { Storage::Managed } else { Storage::Referenced }, online)
                }
                Resolved::OtherSystem { recorded } => (PathBuf::from(recorded), Storage::Referenced, false),
                Resolved::Rejected { reason } => {
                    import.warn(WarningCode::BadPath, format!("image {}: {reason}", image.pk));
                    (PathBuf::from(&image.file_name), Storage::Referenced, false)
                }
            },
            None => {
                import.warn(WarningCode::BadPath, format!("image {}: no path location", image.pk));
                (PathBuf::from(&image.file_name), Storage::Referenced, false)
            }
        };
        let capture_time = image.capture.filter(|t| *t > NO_DATE + 86_400.0 && *t < 1.0e11).map(|t| CaptureTime { local_seconds: t.floor() as i64, offset_minutes: None });
        let list = variants.get(&image.pk).unwrap_or(&none);
        let count = list.len().max(1);
        for index in 0..count {
            if index > 0 && !options.all_variants {
                import.skipped.other_variants += 1;
                continue;
            }
            let variant = list.get(index);
            let image_key = image.uuid.clone().unwrap_or_else(|| format!("image-{}", image.pk));
            let variant_key = variant.map(|v| v.uuid.clone().unwrap_or_else(|| format!("variant-{}", v.pk))).unwrap_or(image_key);
            let source_key = match &doc_uuid {
                Some(d) => format!("{d}/{variant_key}"),
                None => variant_key,
            };
            let mut photo = ForeignPhoto::new(source.clone(), source_key, path.clone(), storage);
            photo.file_name = image.file_name.clone();
            photo.online = online;
            photo.capture_time = capture_time;
            photo.variant_index = Some(index as u32);
            photo.is_virtual_copy = index > 0;
            if let Some(meta) = variant.and_then(|v| v.layers.iter().flatten().find_map(|l| metas.get(l))) {
                apply_meta(meta, &mut photo, &mut import, image.pk);
            }
            // album membership: the image row means its first variant, variant rows mean that variant
            let mut albums: Vec<i64> = Vec::new();
            if index == 0 {
                albums.extend(cols.by_image.get(&image.pk).into_iter().flatten());
            }
            if let Some(v) = variant {
                albums.extend(cols.by_variant.get(&v.pk).into_iter().flatten());
            }
            for pk in albums {
                if let Some(c) = cols.by_pk.get(&pk) {
                    if !photo.collections.contains(c) {
                        photo.collections.push(c.clone());
                    }
                }
            }
            import.photos.push(photo);
        }
    }
    Ok(import)
}

fn apply_meta(meta: &Meta, photo: &mut ForeignPhoto, import: &mut ForeignImport, image: i64) {
    photo.rating = match meta.rating {
        None => None,
        Some(r @ 0..=5) => Some(r as u8),
        Some(r) if r < 0 => {
            import.warn(WarningCode::ValueOutOfRange, format!("negative rating {r} read as 0 (meaning unconfirmed)"));
            Some(0)
        }
        Some(r) => {
            import.warn(WarningCode::ValueOutOfRange, format!("rating {r} read as 5"));
            Some(5)
        }
    };
    if let Some(c) = meta.color {
        if !(0..=7).contains(&c) {
            import.warn(WarningCode::ValueOutOfRange, format!("image {image}: color index {c} ignored"));
        }
        photo.label = label::from_capture_one_index(c);
    }
    if let Some(field) = &meta.keywords {
        let (k, cut) = keywords::parse(field);
        if cut {
            import.warn(WarningCode::Truncated, format!("image {image}: keyword field cut at its limit"));
        }
        photo.keywords = k;
    }
    photo.title = meta.title.clone();
    photo.caption = meta.caption.clone();
}
