//! Capture One collections: projects, groups, albums, smart albums.
//!
//! Collection names are stored in the user interface language, so roles are taken only from the entity
//! (`ProjectCollection`, `VirtualFolderCollection` = group, `AlbumCollection`, `SmartCollection`,
//! `CatalogFolderCollection`, `TrashCollection`) and from the system pointers (`ZALLIMAGESCOLLECTION`,
//! `ZLASTIMPORTSCOLLECTION`, `ZLASTCAPTURESCOLLECTION`, `ZTRASHCOLLECTION`). Everything below a system collection is
//! ignored. Only albums get members (Capture One also lists album photos at the enclosing project).
//!
//! Members: catalogs from Capture One 21 on use `ZIMAGEINCOLLECTION` (the first variant of an image) and
//! `ZVARIANTINCOLLECTION` (further variants); older catalogs (Capture One 11, as darktable's migration script reads
//! them) use `ZSTACKIMAGELINK` → `ZSTACK.ZCOLLECTION`. The reader looks at which tables exist, not at version numbers.
//! Versions 12–20 are **[unconfirmed]**.

use super::schema::{int, nonempty, reference, Schema};
use crate::{CollectionKind, ForeignCollection, ForeignImport, WarningCode};
use rusqlite::types::Value;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

/// Deepest collection path that is followed (also stops parent cycles).
pub const MAX_DEPTH: usize = 64;

/// Albums of a catalog and their members.
#[derive(Default)]
pub(crate) struct Collections {
    /// Album or smart album by `Z_PK`.
    pub(crate) by_pk: HashMap<i64, ForeignCollection>,
    /// Albums of an image's first variant (`ZIMAGEINCOLLECTION`, `ZSTACKIMAGELINK`).
    pub(crate) by_image: HashMap<i64, Vec<i64>>,
    /// Albums of a variant (`ZVARIANTINCOLLECTION`).
    pub(crate) by_variant: HashMap<i64, Vec<i64>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Container,
    Album,
    Smart,
    System,
}

struct Row {
    kind: Kind,
    name: String,
    parent: Option<i64>,
    rule: Option<String>,
}

pub(crate) fn load(conn: &Connection, schema: &Schema, root_hint: Option<i64>, import: &mut ForeignImport) -> rusqlite::Result<Collections> {
    let mut out = Collections::default();
    if !schema.has("ZCOLLECTION", "Z_PK") {
        import.warn(WarningCode::SchemaGap, "no ZCOLLECTION table: albums are not read");
        return Ok(out);
    }
    let ent_of = |name: &str| schema.entity(name);
    let kinds: Vec<(Option<i64>, Kind)> = vec![
        (ent_of("AlbumCollection"), Kind::Album),
        (ent_of("SmartCollection"), Kind::Smart),
        (ent_of("ProjectCollection"), Kind::Container),
        (ent_of("VirtualFolderCollection"), Kind::Container),
        (ent_of("CatalogFolderCollection"), Kind::System),
        (ent_of("TrashCollection"), Kind::System),
    ];
    let with_entities = schema.has_entities() && schema.has("ZCOLLECTION", "Z_ENT");
    if !with_entities {
        import.warn(WarningCode::SchemaGap, "collection kinds unknown (no ZENTITIES): every collection below the root is read as album");
    }
    let sql = format!(
        "SELECT {} FROM ZCOLLECTION",
        schema.select("ZCOLLECTION", &["Z_PK", "Z_ENT", "ZNAME", "ZPARENT", "ZSMARTCRITERIA", "ZALLIMAGESCOLLECTION", "ZLASTIMPORTSCOLLECTION", "ZLASTCAPTURESCOLLECTION", "ZTRASHCOLLECTION"])
    );
    let mut rows: HashMap<i64, Row> = HashMap::new();
    let mut system: HashSet<i64> = HashSet::new();
    let mut st = conn.prepare(&sql)?;
    let mut q = st.query([])?;
    while let Some(r) = q.next()? {
        let v = |i: usize| r.get::<_, Value>(i);
        let Some(pk) = int(&v(0)?) else { continue };
        let ent = int(&v(1)?);
        let kind = if with_entities {
            kinds.iter().find(|(e, _)| e.is_some() && *e == ent).map(|(_, k)| *k).unwrap_or(Kind::System)
        } else {
            Kind::Album
        };
        for i in 5..9 {
            if let Some(p) = reference(&v(i)?) {
                system.insert(p);
            }
        }
        rows.insert(pk, Row { kind, name: nonempty(&v(2)?).unwrap_or_default(), parent: reference(&v(3)?).filter(|p| *p != pk), rule: nonempty(&v(4)?) });
    }
    let roots: HashSet<i64> = match root_hint.filter(|r| rows.contains_key(r)) {
        Some(r) => [r].into(),
        None => rows.iter().filter(|(_, r)| r.parent.is_none()).map(|(pk, _)| *pk).collect(),
    };
    let mut pks: Vec<i64> = rows.keys().copied().collect();
    pks.sort_unstable();
    for pk in pks {
        let row = &rows[&pk];
        if !matches!(row.kind, Kind::Album | Kind::Smart) || roots.contains(&pk) {
            continue;
        }
        // walk up to the root; anything below a system collection or not reaching the root is skipped
        let mut path = vec![row.name.clone()];
        let mut cur = row.parent;
        let mut ok = !system.contains(&pk);
        let mut depth = 0;
        while ok {
            match cur {
                Some(p) if roots.contains(&p) => break,
                Some(p) if depth < MAX_DEPTH => match rows.get(&p) {
                    Some(parent) if !system.contains(&p) && parent.kind == Kind::Container || (!with_entities && !system.contains(&p)) => {
                        path.push(parent.name.clone());
                        cur = parent.parent;
                        depth += 1;
                    }
                    _ => ok = false,
                },
                None if roots.is_empty() => break,
                _ => ok = false,
            }
        }
        if !ok {
            import.skipped.collections += 1;
            if depth >= MAX_DEPTH {
                import.warn(WarningCode::Truncated, format!("collection {pk}: parent chain deeper than {MAX_DEPTH} or cyclic"));
            }
            continue;
        }
        path.reverse();
        let kind = if row.kind == Kind::Smart { CollectionKind::Smart } else { CollectionKind::Album };
        out.by_pk.insert(pk, ForeignCollection { path, kind, rule: if kind == CollectionKind::Smart { row.rule.clone() } else { None } });
    }
    drop(q);
    drop(st);

    let albums: HashSet<i64> = out.by_pk.iter().filter(|(_, c)| c.kind == CollectionKind::Album).map(|(pk, _)| *pk).collect();
    let pairs = |sql: &str, into: &mut HashMap<i64, Vec<i64>>| -> rusqlite::Result<()> {
        let mut st = conn.prepare(sql)?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            if let (Some(member), Some(col)) = (reference(&r.get::<_, Value>(0)?), reference(&r.get::<_, Value>(1)?)) {
                if albums.contains(&col) {
                    let list = into.entry(member).or_default();
                    if !list.contains(&col) {
                        list.push(col);
                    }
                }
            }
        }
        Ok(())
    };
    let mut found_members = false;
    if schema.has("ZIMAGEINCOLLECTION", "ZIMAGE") && schema.has("ZIMAGEINCOLLECTION", "ZCOLLECTION") {
        pairs("SELECT ZIMAGE, ZCOLLECTION FROM ZIMAGEINCOLLECTION", &mut out.by_image)?;
        found_members = true;
    }
    if schema.has("ZVARIANTINCOLLECTION", "ZVARIANT") && schema.has("ZVARIANTINCOLLECTION", "ZCOLLECTION") {
        pairs("SELECT ZVARIANT, ZCOLLECTION FROM ZVARIANTINCOLLECTION", &mut out.by_variant)?;
        found_members = true;
    }
    if schema.has("ZSTACKIMAGELINK", "ZIMAGE") && schema.has("ZSTACKIMAGELINK", "ZSTACK") && schema.has("ZSTACK", "ZCOLLECTION") {
        pairs("SELECT l.ZIMAGE, s.ZCOLLECTION FROM ZSTACKIMAGELINK l JOIN ZSTACK s ON s.Z_PK = l.ZSTACK", &mut out.by_image)?;
        found_members = true;
    }
    if !found_members && !albums.is_empty() {
        import.warn(WarningCode::SchemaGap, "no album membership table: albums are read without photos");
    }
    let mut list: Vec<ForeignCollection> = out.by_pk.values().cloned().collect();
    list.sort_by(|a, b| a.path.cmp(&b.path));
    import.collections = list;
    Ok(out)
}
