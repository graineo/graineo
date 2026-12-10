//! "Metadaten kopieren … / Metadaten einfügen": the descriptive metadata of one photo onto others, by groups.
//!
//! - [`Part`]: the groups the dialog offers. The text fields of each group come from the field catalogue
//!   ([`crate::meta_fields`], editable fields only), never from a list of their own; keywords and rating/label are
//!   the two parts outside the catalogue.
//! - [`capture`] reads the chosen parts of the source photo into a [`Clip`] (the value shown in the Info panel:
//!   set in graineo, else read from the file).
//! - [`paste`] writes a clip onto the targets in one transaction and returns an [`Undo`] holding exactly what it
//!   changed; [`undo`] puts that back (one ⌘Z for the whole paste).
//!
//! **Empty values are skipped**: a field, the keyword list, the stars or the label the source does not have leaves the
//! target's value as it is. Reasons: an empty value of the source is often "not known" rather than "none" (a file not
//! read yet, a field the camera never writes), clearing other photos' texts by copying would be a silent loss, and
//! the dialog then needs no extra rule per group. The dialog says so in one line.

use std::collections::BTreeSet;

use rusqlite::types::Value;
use rusqlite::{params, OptionalExtension};

use crate::db::Db;
use crate::meta_fields::{FieldId, Group};
use crate::text_fields;

type R<T> = Result<T, String>;

fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Setting (`settings.json`): the parts last chosen and the keyword mode.
pub const SETTINGS_KEY: &str = "metadataCopy";

/// A group of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    Keywords,
    Texts,
    Rights,
    Contact,
    Location,
    Rating,
}

impl Part {
    pub const ALL: [Part; 6] = [Part::Keywords, Part::Texts, Part::Rights, Part::Contact, Part::Location, Part::Rating];

    /// Key in the settings (English).
    pub fn key(self) -> &'static str {
        match self {
            Part::Keywords => "keywords",
            Part::Texts => "texts",
            Part::Rights => "rights",
            Part::Contact => "contact",
            Part::Location => "location",
            Part::Rating => "rating",
        }
    }

    pub fn from_key(k: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.key() == k)
    }

    /// Display name (German translation key).
    pub fn label(self) -> &'static str {
        match self {
            Part::Keywords => "Stichwörter",
            Part::Texts => "Titel und Beschreibung",
            Part::Rights => "Urheber und Rechte",
            Part::Contact => "Kontakt des Urhebers",
            Part::Location => "Ort",
            Part::Rating => "Bewertung und Etikett",
        }
    }

    /// The text fields of this part, from the catalogue (each owner once: not the caption, which is the description).
    pub fn fields(self) -> Vec<FieldId> {
        text_fields::editable_fields().filter(|&id| part_of(id) == Some(self)).collect()
    }
}

/// The part an editable field belongs to: its catalogue group; the descriptive texts of "Urheber & Rechte" (title,
/// headline, description) form a part of their own.
pub fn part_of(id: FieldId) -> Option<Part> {
    let d = crate::meta_fields::def(id);
    if !d.editable {
        return None;
    }
    Some(match (d.group, text_fields::owner(id)) {
        (_, FieldId::Title | FieldId::Headline | FieldId::Description) => Part::Texts,
        (Group::CreatorRights, _) => Part::Rights,
        (Group::Contact, _) => Part::Contact,
        (Group::Location, _) => Part::Location,
        _ => return None,
    })
}

/// Keywords of the source: in place of the target's, or added to them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KeywordMode {
    Replace,
    #[default]
    Add,
}

/// What the dialog chose (remembered in the settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub parts: BTreeSet<Part>,
    pub keywords: KeywordMode,
}

impl Default for Choice {
    fn default() -> Self {
        Choice { parts: [Part::Keywords, Part::Texts, Part::Rights, Part::Location].into_iter().collect(), keywords: KeywordMode::Add }
    }
}

impl Choice {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "parts": self.parts.iter().map(|p| p.key()).collect::<Vec<_>>(),
            "keywords": match self.keywords { KeywordMode::Replace => "replace", KeywordMode::Add => "add" },
        })
    }

    pub fn from_json(v: &serde_json::Value) -> Choice {
        let Some(parts) = v.get("parts").and_then(|p| p.as_array()) else { return Choice::default() };
        let parts = parts.iter().filter_map(|p| p.as_str().and_then(Part::from_key)).collect();
        let keywords = if v.get("keywords").and_then(|k| k.as_str()) == Some("replace") { KeywordMode::Replace } else { KeywordMode::Add };
        Choice { parts, keywords }
    }

    /// The choice remembered in the settings.
    pub fn load() -> Choice {
        Choice::from_json(&crate::settings::value(SETTINGS_KEY))
    }

    pub fn save(&self) {
        crate::settings::set(SETTINGS_KEY, self.to_json());
    }
}

/// What a clip carries: the text fields, the keywords (and how they go on), stars and label. The dialog makes it from
/// a [`Choice`]; the ⋮ menu of the Info section STICHWÖRTER the keywords alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope {
    pub fields: Vec<FieldId>,
    pub keywords: Option<KeywordMode>,
    pub rating: bool,
}

impl Scope {
    pub fn of_choice(c: &Choice) -> Scope {
        Scope { fields: c.parts.iter().flat_map(|p| p.fields()).collect(), keywords: c.parts.contains(&Part::Keywords).then_some(c.keywords), rating: c.parts.contains(&Part::Rating) }
    }
    /// Only the keywords ("Stichwörter kopieren").
    pub fn keywords(mode: KeywordMode) -> Scope {
        Scope { keywords: Some(mode), ..Scope::default() }
    }
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.keywords.is_none() && !self.rating
    }
    /// Short description of the content (German translation keys, in order): the parts wholly carried by their name,
    /// other fields by theirs; keywords with their mode.
    pub fn summary(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if let Some(m) = self.keywords {
            out.push("Stichwörter");
            out.push(if m == KeywordMode::Replace { "ersetzen" } else { "ergänzen" });
        }
        for p in [Part::Texts, Part::Rights, Part::Contact, Part::Location] {
            let all = p.fields();
            if all.iter().all(|f| self.fields.contains(f)) {
                out.push(p.label());
            } else {
                out.extend(all.iter().filter(|f| self.fields.contains(f)).map(|f| crate::meta_fields::def(*f).label));
            }
        }
        if self.rating {
            out.push(Part::Rating.label());
        }
        out
    }
}

/// The copied metadata: what it carries ([`Scope`]) and the values the source has (empty ones are skipped, see the
/// module text).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
    /// the photo copied from
    pub source: i64,
    pub scope: Scope,
    pub texts: Vec<(FieldId, String)>,
    /// keyword ids and how they go onto the targets (`None`: not carried or the source has none)
    pub keywords: Option<(Vec<i64>, KeywordMode)>,
    /// the keywords as paths ("A|B|C"): copied from a photo without a library entry (its sidecar), or for pasting
    /// onto such photos
    pub keyword_paths: Vec<String>,
    pub stars: Option<i64>,
    pub label: Option<i64>,
}

impl Clip {
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty() && self.keywords.is_none() && self.keyword_paths.is_empty() && self.stars.is_none() && self.label.is_none()
    }
}

/// How many values the source has per part (shown in the dialog beside each part).
pub fn counts(db: &Db, image: i64) -> R<Vec<(Part, usize)>> {
    let all = Choice { parts: Part::ALL.into_iter().collect(), keywords: KeywordMode::Add };
    Ok(counts_of(&capture(db, image, &Scope::of_choice(&all))?))
}

/// [`counts`] of a clip carrying every part.
pub fn counts_of(c: &Clip) -> Vec<(Part, usize)> {
    Part::ALL
        .into_iter()
        .map(|p| {
            let n = match p {
                Part::Keywords => c.keywords.as_ref().map_or(c.keyword_paths.len(), |k| k.0.len()),
                Part::Rating => usize::from(c.stars.is_some()) + usize::from(c.label.is_some()),
                _ => c.texts.iter().filter(|(id, _)| part_of(*id) == Some(p)).count(),
            };
            (p, n)
        })
        .collect()
}

/// Read what `scope` carries from `image`.
pub fn capture(db: &Db, image: i64, scope: &Scope) -> R<Clip> {
    let mut clip = Clip { source: image, scope: scope.clone(), ..Clip::default() };
    let stored = text_fields::values(&db.conn, image);
    for &id in &scope.fields {
        if let Some((v, _)) = stored.get(id).filter(|(v, _)| !v.trim().is_empty()) {
            clip.texts.push((id, v.trim().to_string()));
        }
    }
    if let Some(mode) = scope.keywords {
        let ids = crate::keywords::ids_of(&db.conn, image)?;
        if !ids.is_empty() {
            clip.keyword_paths = ids.iter().map(|&id| crate::keywords::segments(&db.conn, id).map(|s| s.join("|"))).collect::<R<_>>()?;
            clip.keywords = Some((ids, mode));
        }
    }
    if scope.rating {
        let (stars, label): (i64, i64) = db.conn.query_row("SELECT stars, label FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
        clip.stars = (stars > 0).then_some(stars);
        clip.label = (label > 0).then_some(label);
    }
    Ok(clip)
}

/// The state before a paste, exactly what it changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Undo {
    /// image, field, value set in graineo before (`None`: none, the file's value showed)
    texts: Vec<(i64, FieldId, Option<String>)>,
    /// image (keyword owner), keyword ids before, `keywords_time`, `keywords_changed`
    keywords: Vec<(i64, Vec<i64>, Value, Value)>,
    /// image, stars, label, `rating_time`
    ratings: Vec<(i64, i64, i64, Value)>,
}

impl Undo {
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty() && self.keywords.is_empty() && self.ratings.is_empty()
    }
    /// Rows held (limit of the ⌘Z stack).
    pub fn size(&self) -> usize {
        self.texts.len() + self.keywords.len() + self.ratings.len()
    }
    /// The ratings [`undo`] puts back: (image, stars, label).
    pub fn ratings_before(&self) -> Vec<(i64, i64, i64)> {
        self.ratings.iter().map(|r| (r.0, r.1, r.2)).collect()
    }
}

/// Result of [`paste`].
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// photos whose metadata changed
    pub changed: Vec<i64>,
    /// photos whose rating changed: (image, stars, label) now
    pub rated: Vec<(i64, i64, i64)>,
    pub undo: Undo,
}

/// Write `clip` onto `targets` (one transaction; values equal to the target's are not written). `sidecars`: queue
/// the XMP sidecars of the changed files (the option "write sidecars", [`crate::store::write_sidecars`]).
pub fn paste(db: &Db, clip: &Clip, targets: &[i64], sidecars: bool) -> R<Outcome> {
    // keywords copied from a photo without a library entry come as paths: the library's keywords (made when missing)
    let resolved;
    let clip = if clip.keywords.is_none() && !clip.keyword_paths.is_empty() {
        let mut ids = Vec::new();
        for p in &clip.keyword_paths {
            match crate::keywords::resolve(db, p, true)? {
                crate::keywords::Resolved::Existing(id) | crate::keywords::Resolved::Created(id) => ids.push(id),
                crate::keywords::Resolved::Missing => {}
                crate::keywords::Resolved::Ambiguous(paths) => return Err(crate::keywords::ambiguous_message(p, &paths)),
            }
        }
        resolved = Clip { keywords: Some((ids, clip.scope.keywords.unwrap_or_default())), ..clip.clone() };
        &resolved
    } else {
        clip
    };
    let mut out = Outcome::default();
    let mut seen = BTreeSet::new();
    let targets: Vec<i64> = targets.iter().copied().filter(|b| *b > 0 && seen.insert(*b)).collect();
    let now = crate::now();
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    let mut changed: BTreeSet<i64> = BTreeSet::new();
    for &b in &targets {
        let Some((stars, label, rating_time)) = tx.query_row("SELECT stars, label, rating_time FROM image WHERE id = ?1", [b], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Value>(2)?))).optional().map_err(f)? else {
            continue;
        };
        for (id, v) in &clip.texts {
            let before = text_fields::get(&tx, b, *id);
            if before.as_deref() != Some(v.as_str()) {
                text_fields::put_quiet(&tx, b, *id, Some(v))?;
                out.undo.texts.push((b, *id, before));
                changed.insert(b);
            }
        }
        if clip.stars.is_some() || clip.label.is_some() {
            let (s, l) = (clip.stars.unwrap_or(stars), clip.label.unwrap_or(label));
            if (s, l) != (stars, label) {
                tx.execute("UPDATE image SET stars = ?2, label = ?3, rating_time = ?4, changed = ?4 WHERE id = ?1", params![b, s, l, now]).map_err(f)?;
                out.undo.ratings.push((b, stars, label, rating_time));
                out.rated.push((b, s, l));
                changed.insert(b);
            }
        }
        if let Some((ids, mode)) = &clip.keywords {
            // the camera JPEG of a RAW+JPEG pair carries the keywords of its RAW
            let owner = crate::pair_version::mark_owner(&tx, b);
            if out.undo.keywords.iter().any(|k| k.0 == owner) {
                continue;
            }
            let have = crate::keywords::ids_of(&tx, owner)?;
            let want: BTreeSet<i64> = match mode {
                KeywordMode::Replace => ids.iter().copied().collect(),
                KeywordMode::Add => have.iter().chain(ids).copied().collect(),
            };
            if want != have.iter().copied().collect::<BTreeSet<i64>>() {
                let (time, own): (Value, Value) = tx.query_row("SELECT keywords_time, keywords_changed FROM image WHERE id = ?1", [owner], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
                write_keywords(&tx, owner, &want.into_iter().collect::<Vec<_>>(), Value::Integer(now), Value::Integer(now))?;
                out.undo.keywords.push((owner, have, time, own));
                changed.insert(owner);
            }
        }
    }
    if sidecars {
        for &b in &changed {
            if let Some(file) = file_of(&tx, b)? {
                crate::store::enqueue(&tx, file)?;
            }
        }
    }
    tx.commit().map_err(f)?;
    out.changed = changed.into_iter().collect();
    let _ = crate::search::update_images(db, &out.changed);
    Ok(out)
}

fn file_of(conn: &rusqlite::Connection, image: i64) -> R<Option<i64>> {
    conn.query_row("SELECT file FROM image WHERE id = ?1", [image], |r| r.get(0)).optional().map_err(f)
}

fn write_keywords(conn: &rusqlite::Connection, image: i64, ids: &[i64], time: Value, own: Value) -> R<()> {
    conn.execute("DELETE FROM image_keyword WHERE image = ?1", [image]).map_err(f)?;
    let mut ins = conn.prepare_cached("INSERT OR IGNORE INTO image_keyword(image, keyword) VALUES(?1, ?2)").map_err(f)?;
    for id in ids {
        ins.execute(params![image, id]).map_err(f)?;
    }
    conn.execute("UPDATE image SET keywords_time = ?2, keywords_changed = ?3 WHERE id = ?1", params![image, time, own]).map_err(f)?;
    Ok(())
}

/// ⌘Z of [`paste`]: every target back as it was (one transaction). Returns the photos touched.
pub fn undo(db: &Db, u: &Undo, sidecars: bool) -> R<Vec<i64>> {
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    let mut touched: BTreeSet<i64> = BTreeSet::new();
    for (b, id, v) in u.texts.iter().rev() {
        text_fields::put_quiet(&tx, *b, *id, v.as_deref())?;
        touched.insert(*b);
    }
    for (b, stars, label, time) in &u.ratings {
        tx.execute("UPDATE image SET stars = ?2, label = ?3, rating_time = ?4, changed = ?5 WHERE id = ?1", params![b, stars, label, time, crate::now()]).map_err(f)?;
        touched.insert(*b);
    }
    for (b, ids, time, own) in &u.keywords {
        write_keywords(&tx, *b, ids, time.clone(), own.clone())?;
        touched.insert(*b);
    }
    if sidecars {
        for &b in &touched {
            if let Some(file) = file_of(&tx, b)? {
                crate::store::enqueue(&tx, file)?;
            }
        }
    }
    tx.commit().map_err(f)?;
    let touched: Vec<i64> = touched.into_iter().collect();
    let _ = crate::search::update_images(db, &touched);
    Ok(touched)
}

#[cfg(test)]
mod tests;
