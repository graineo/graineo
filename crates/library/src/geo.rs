//! Where a photo was taken, as the filters and the search see it: country, region, city, sublocation. One rule for
//! both, so a filter and the search rule made from it find the same photos.
//!
//! **Source:** if any of the five location fields (sublocation, city, state, country, country code) has a value, only
//! those count; otherwise the place of the GPS position ([`crate::places`]). The two are never mixed. The camera JPEG
//! of a RAW+JPEG pair without entered fields takes those of its RAW, like its keywords.
//!
//! **Equality:** names compare without case and outer blanks ([`key`]); accents count (Münster is not Munster).
//! Countries also compare by their code ([`crate::countries`]). Regions and cities are never guessed to be the same.
//!
//! Only read here: nothing computed is written into a field, a file or a sidecar.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rusqlite::Connection;

use crate::db::Row;
use crate::meta_fields::{def, FieldId};

/// Levels from the top.
pub const COUNTRY: usize = 0;
pub const REGION: usize = 1;
pub const CITY: usize = 2;
pub const SUBLOCATION: usize = 3;
pub const LEVELS: usize = 4;

/// A missing level in a written path ([`parse_path`]).
pub const MISSING: &str = "?";

/// What a name is compared by.
pub fn key(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    name.trim().nfc().flat_map(char::to_lowercase).collect()
}

/// What a country is compared by: its code (upper case, so never equal to a name), else its name.
pub fn country_key(name: &str) -> String {
    crate::countries::code_of(name).map_or_else(|| key(name), str::to_string)
}

/// One level of a location.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Part {
    pub key: String,
    /// as written (trimmed)
    pub text: String,
}

/// The location of a photo; at least one level is there. Shared between the photos of one place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Geo {
    pub parts: [Option<Part>; LEVELS],
    /// from the location fields (`false`: from the GPS position)
    pub entered: bool,
    /// hash of the content (the fingerprint of the filters asks for it per photo)
    pub hash: u64,
}

impl Geo {
    /// Location of these texts (country, region, city, sublocation) and the country code; `None` if all are blank.
    pub fn new(names: [&str; LEVELS], code: &str, entered: bool) -> Option<Geo> {
        let mut parts = names.map(|n| Some(n.trim()).filter(|n| !n.is_empty()).map(|n| Part { key: key(n), text: n.to_string() }));
        // the name says which country it is, the code where the name is unknown or missing
        let by_code = crate::countries::code_of(code);
        match &mut parts[COUNTRY] {
            Some(p) => {
                if let Some(c) = crate::countries::code_of(&p.text).or(by_code) {
                    p.key = c.to_string();
                }
            }
            none => {
                let text = by_code.and_then(crate::countries::name_of).unwrap_or(code.trim());
                *none = (!text.is_empty()).then(|| Part { key: by_code.map_or_else(|| key(text), str::to_string), text: text.to_string() });
            }
        }
        if parts.iter().all(Option::is_none) {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        parts.hash(&mut h);
        Some(Geo { parts, entered, hash: h.finish() })
    }

    pub fn key_at(&self, level: usize) -> Option<&str> {
        self.parts[level].as_ref().map(|p| p.key.as_str())
    }

    /// Lies this location at or below `path`?
    pub fn within(&self, path: &Path) -> bool {
        path.iter().enumerate().all(|(level, k)| self.key_at(level) == k.as_deref())
    }
}

/// A place by its keys from the country down; `None` = the level is not given.
pub type Path = Vec<Option<String>>;

/// Read a written path: "France > Île-de-France > Paris", a missing level as "?" ("France > ? > Paris"); "?" alone is
/// everything whose country is not given. `None`: not a path (a plain name).
pub fn parse_path(text: &str) -> Option<Path> {
    if !text.contains('>') && text.trim() != MISSING {
        return None;
    }
    let path: Path = text.split('>').map(str::trim).enumerate().map(|(level, s)| (s != MISSING).then(|| if level == COUNTRY { country_key(s) } else { key(s) })).collect();
    (path.len() <= LEVELS && path.iter().flatten().all(|k| !k.is_empty())).then_some(path)
}

/// Can `name` stand in a written path or rule?
pub fn writable(name: &str) -> bool {
    !name.contains(['>', '"']) && name.trim() != MISSING
}

/// Field of each level, then the country code.
const FIELDS: [FieldId; LEVELS + 1] = [FieldId::Country, FieldId::State, FieldId::City, FieldId::Sublocation, FieldId::CountryCode];

/// Does a change of this field change where a photo lies?
pub fn is_location_field(id: FieldId) -> bool {
    FIELDS.contains(&id)
}

/// Text ids of a location ([`Reader`]): the levels, then the country code; 0 = nothing.
type Ids = [u32; LEVELS + 1];
/// The user emptied the field: the file's value stays hidden.
const CLEARED: u32 = u32::MAX;

/// Reads the locations of all photos ([`crate::db::Db::rows`]). Every distinct text and place is kept once.
pub struct Reader {
    texts: Vec<String>,
    ids: HashMap<String, u32>,
    made: HashMap<(Ids, bool), Option<Arc<Geo>>>,
    /// per file, as read from it
    file: HashMap<i64, Ids>,
    /// per image, as set in graineo
    own: HashMap<i64, Ids>,
}

impl Reader {
    pub fn new(conn: &Connection) -> rusqlite::Result<Reader> {
        let mut r = Reader { texts: vec![String::new()], ids: HashMap::new(), made: HashMap::new(), file: HashMap::new(), own: HashMap::new() };
        r.file = r.table(conn, "SELECT file, value FROM file_text WHERE key = ?1", false)?;
        r.own = r.table(conn, "SELECT image, value FROM image_field WHERE key = ?1", true)?;
        Ok(r)
    }

    fn table(&mut self, conn: &Connection, sql: &str, own: bool) -> rusqlite::Result<HashMap<i64, Ids>> {
        let mut out: HashMap<i64, Ids> = HashMap::new();
        let mut st = conn.prepare(sql)?;
        for (n, field) in FIELDS.iter().enumerate() {
            let mut rows = st.query([def(*field).key])?;
            while let Some(row) = rows.next()? {
                let value = row.get_ref(1)?.as_str().unwrap_or("");
                // stored '' in the own table: emptied ([`crate::text_fields::Own`])
                let id = if own && value.is_empty() { CLEARED } else { self.id(value) };
                if id != 0 {
                    out.entry(row.get(0)?).or_default()[n] = id;
                }
            }
        }
        Ok(out)
    }

    fn id(&mut self, text: &str) -> u32 {
        let text = text.trim();
        if text.is_empty() {
            return 0;
        }
        if let Some(&i) = self.ids.get(text) {
            return i;
        }
        let i = self.texts.len() as u32;
        self.texts.push(text.to_string());
        self.ids.insert(text.to_string(), i);
        i
    }

    /// The location of a photo; `gps`: country, region, city, "", country code of its position.
    pub fn of(&mut self, image: i64, file: i64, gps: [&str; LEVELS + 1]) -> Option<Arc<Geo>> {
        let from_file = self.file.get(&file).copied().unwrap_or_default();
        let ids: Ids = match self.own.get(&image) {
            Some(own) => std::array::from_fn(|n| match own[n] {
                0 => from_file[n],
                CLEARED => 0,
                id => id,
            }),
            None => from_file,
        };
        let entered = ids != Ids::default();
        let ids = if entered { ids } else { gps.map(|t| self.id(t)) };
        if ids == Ids::default() {
            return None;
        }
        if let Some(g) = self.made.get(&(ids, entered)) {
            return g.clone();
        }
        let t = ids.map(|i| self.texts[i as usize].as_str());
        let g = Geo::new([t[0], t[1], t[2], t[3]], t[4], entered).map(Arc::new);
        self.made.insert((ids, entered), g.clone());
        g
    }
}

/// The camera JPEG of a pair ([`crate::pair_version::mark_pairs`]) lies where its RAW lies, unless it says otherwise:
/// own fields, fields of the RAW, own position, position of the RAW.
pub fn share_in_pairs(rows: &mut [Row]) {
    if !rows.iter().any(|z| z.jpeg_for.is_some()) {
        return;
    }
    let raws: std::collections::HashSet<i64> = rows.iter().filter_map(|z| z.jpeg_for).collect();
    let of_raw: HashMap<i64, Arc<Geo>> = rows.iter().filter(|z| raws.contains(&z.image)).filter_map(|z| Some((z.image, z.geo.clone()?))).collect();
    for z in rows {
        if let Some(raw) = z.jpeg_for.and_then(|r| of_raw.get(&r)) {
            if z.geo.as_ref().is_none_or(|own| !own.entered && raw.entered) {
                z.geo = Some(raw.clone());
            }
        }
    }
}

#[cfg(test)]
#[path = "geo_tests.rs"]
mod tests;
