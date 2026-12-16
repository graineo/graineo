//! Schema discovery for Capture One catalogs: which tables/columns exist, entity numbers by name, value helpers.
//!
//! Capture One stores Core-Data-style tables (`Z_PK`, `Z_ENT`) without Core Data's metadata tables; entity numbers
//! differ between versions and must always be resolved through `ZENTITIES(Z_ENT, ZNAME)`. References may be `-1`
//! instead of NULL and numbers are sometimes stored as REAL.

use rusqlite::types::Value;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

pub(crate) struct Schema {
    tables: HashMap<String, HashSet<String>>,
    entities: HashMap<String, i64>,
}

impl Schema {
    pub(crate) fn load(conn: &Connection) -> rusqlite::Result<Schema> {
        let names: Vec<String> = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let mut tables = HashMap::new();
        for name in names {
            // table names come from the catalog itself: quote them
            let sql = format!("PRAGMA table_info(\"{}\")", name.replace('"', "\"\""));
            let cols: HashSet<String> = conn.prepare(&sql)?.query_map([], |r| r.get::<_, String>(1))?.filter_map(|c| c.ok()).map(|c| c.to_uppercase()).collect();
            tables.insert(name.to_uppercase(), cols);
        }
        let mut schema = Schema { tables, entities: HashMap::new() };
        if schema.has("ZENTITIES", "ZNAME") && schema.has("ZENTITIES", "Z_ENT") {
            let mut st = conn.prepare("SELECT Z_ENT, ZNAME FROM ZENTITIES")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, Value>(0)?, r.get::<_, Value>(1)?)))?;
            for (ent, name) in rows.flatten() {
                if let (Some(ent), Value::Text(name)) = (int(&ent), name) {
                    schema.entities.insert(name, ent);
                }
            }
        }
        Ok(schema)
    }

    pub(crate) fn has(&self, table: &str, column: &str) -> bool {
        self.tables.get(table).is_some_and(|c| c.contains(column))
    }

    /// Column list for a SELECT: present columns by name, missing ones as NULL (so another version's missing column
    /// reads as "no value" instead of failing).
    pub(crate) fn select(&self, table: &str, columns: &[&str]) -> String {
        columns.iter().map(|c| if self.has(table, c) { (*c).to_string() } else { "NULL".to_string() }).collect::<Vec<_>>().join(", ")
    }

    /// Entity number of an entity name (`AlbumCollection` …), if the catalog has `ZENTITIES` and the entity.
    pub(crate) fn entity(&self, name: &str) -> Option<i64> {
        self.entities.get(name).copied()
    }

    pub(crate) fn has_entities(&self) -> bool {
        !self.entities.is_empty()
    }
}

/// Integer from a SQLite value: integers and whole REALs; NULL, text, fractions are `None`.
pub(crate) fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Real(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 => Some(*f as i64),
        _ => None,
    }
}

/// Reference to another row: like [`int`], but `-1`/`0` (no reference) are `None`.
pub(crate) fn reference(v: &Value) -> Option<i64> {
    int(v).filter(|i| *i > 0)
}

pub(crate) fn real(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

pub(crate) fn text(v: &Value) -> Option<String> {
    match v {
        Value::Text(t) => Some(t.clone()),
        Value::Blob(b) => std::str::from_utf8(b).ok().map(str::to_string),
        _ => None,
    }
}

/// Non-empty trimmed text.
pub(crate) fn nonempty(v: &Value) -> Option<String> {
    text(v).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}
