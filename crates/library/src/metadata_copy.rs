//! "Metadaten kopieren … / Metadaten einfügen": the descriptive metadata of one photo onto others, by groups
//! or single fields.
//!
//! - [`Part`]: the groups the dialog offers. The text fields of each group come from the field catalogue
//!   ([`crate::meta_fields`], editable fields only), never from a list of their own; keywords and rating/label are
//!   the two parts outside the catalogue.
//! - [`Choice`]: what is chosen, per part everything or single [`Item`]s (remembered in the settings); [`Draft`]: the
//!   choice applied to one source photo, with its values.
//! - [`capture`] reads the chosen parts of the source photo into a [`Clip`] (the value shown in the Info panel:
//!   set in graineo, else read from the file).
//! - [`paste`] writes a clip onto the targets in one transaction and returns an [`Undo`] holding exactly what it
//!   changed; [`undo`] puts that back (one ⌘Z for the whole paste).
//!
//! **Empty values are skipped**: a field, the keyword list, the stars or the label the source does not have leaves the
//! target's value as it is. Reasons: an empty value of the source is often "not known" rather than "none" (a file not
//! read yet, a field the camera never writes), clearing other photos' texts by copying would be a silent loss, and
//! the dialog then needs no extra rule per group. The dialog greys such fields out.

use std::collections::{BTreeMap, BTreeSet};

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

    /// What of this part can be chosen on its own (none for the keywords, see [`Item`]).
    pub fn items(self) -> Vec<Item> {
        match self {
            Part::Keywords => Vec::new(),
            Part::Rating => vec![Item::Stars, Item::Label],
            _ => self.fields().into_iter().map(Item::Text).collect(),
        }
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

/// One thing of a part that can be chosen on its own: a text field of the catalogue, the stars, the label. The
/// keywords of a photo are not items (they differ from photo to photo): [`Draft`] leaves single ones out of one copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    Text(FieldId),
    Stars,
    Label,
}

impl Item {
    /// Key in the settings (English; the catalogue's key for a field).
    pub fn key(self) -> &'static str {
        match self {
            Item::Text(id) => crate::meta_fields::def(id).key,
            Item::Stars => "stars",
            Item::Label => "label",
        }
    }

    pub fn from_key(k: &str) -> Option<Item> {
        Part::ALL.into_iter().flat_map(Part::items).find(|i| i.key() == k)
    }

    /// Display name (German translation key).
    pub fn label(self) -> &'static str {
        match self {
            Item::Text(id) => crate::meta_fields::def(id).label,
            Item::Stars => "Sterne",
            Item::Label => "Farbetikett",
        }
    }

    pub fn part(self) -> Option<Part> {
        match self {
            Item::Text(id) => part_of(id),
            Item::Stars | Item::Label => Some(Part::Rating),
        }
    }
}

/// How much of a part is chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// the whole part, including fields the catalogue gains later
    Whole,
    /// only these items (never empty, never all of the part)
    Items(BTreeSet<Item>),
}

/// What the dialog chose (remembered in the settings): per part nothing, everything or single items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    parts: BTreeMap<Part, Pick>,
    pub keywords: KeywordMode,
}

impl Default for Choice {
    fn default() -> Self {
        Choice::of([Part::Keywords, Part::Texts, Part::Rights, Part::Location], KeywordMode::Add)
    }
}

impl Choice {
    /// These parts as a whole.
    pub fn of(parts: impl IntoIterator<Item = Part>, keywords: KeywordMode) -> Choice {
        Choice { parts: parts.into_iter().map(|p| (p, Pick::Whole)).collect(), keywords }
    }

    pub fn pick(&self, part: Part) -> Option<&Pick> {
        self.parts.get(&part)
    }

    pub fn has(&self, item: Item) -> bool {
        match item.part().and_then(|p| self.pick(p)) {
            Some(Pick::Whole) => true,
            Some(Pick::Items(set)) => set.contains(&item),
            None => false,
        }
    }

    /// The whole part, or nothing of it.
    pub fn set_part(&mut self, part: Part, on: bool) {
        if on {
            self.parts.insert(part, Pick::Whole);
        } else {
            self.parts.remove(&part);
        }
    }

    pub fn toggle(&mut self, item: Item) {
        let Some(part) = item.part() else { return };
        let mut set: BTreeSet<Item> = part.items().into_iter().filter(|&i| self.has(i)).collect();
        if !set.remove(&item) {
            set.insert(item);
        }
        self.set_items(part, set);
    }

    /// Exactly these items of `part`; all of them are the whole part.
    fn set_items(&mut self, part: Part, set: BTreeSet<Item>) {
        if set.is_empty() || set.len() == part.items().len() {
            self.set_part(part, !set.is_empty());
        } else {
            self.parts.insert(part, Pick::Items(set));
        }
    }

    /// `parts`: the parts chosen as a whole (all there was before 1.12.3), `fields`: single items of other parts.
    pub fn to_json(&self) -> serde_json::Value {
        let whole: Vec<&str> = self.parts.iter().filter(|(_, k)| **k == Pick::Whole).map(|(p, _)| p.key()).collect();
        let single: Vec<&str> = self.parts.values().flat_map(|k| match k {
            Pick::Whole => Vec::new(),
            Pick::Items(set) => set.iter().map(|i| i.key()).collect(),
        }).collect();
        serde_json::json!({
            "parts": whole,
            "fields": single,
            "keywords": match self.keywords { KeywordMode::Replace => "replace", KeywordMode::Add => "add" },
        })
    }

    pub fn from_json(v: &serde_json::Value) -> Choice {
        let keys = |name: &str| v.get(name).and_then(|p| p.as_array()).map(|a| a.iter().filter_map(|k| k.as_str()).collect::<Vec<_>>());
        let Some(parts) = keys("parts") else { return Choice::default() };
        let keywords = if v.get("keywords").and_then(|k| k.as_str()) == Some("replace") { KeywordMode::Replace } else { KeywordMode::Add };
        let mut c = Choice::of(parts.into_iter().filter_map(Part::from_key), keywords);
        let single: BTreeSet<Item> = keys("fields").unwrap_or_default().into_iter().filter_map(Item::from_key).collect();
        for part in Part::ALL {
            let set: BTreeSet<Item> = single.iter().copied().filter(|i| i.part() == Some(part)).collect();
            if c.pick(part).is_none() && !set.is_empty() {
                c.set_items(part, set);
            }
        }
        c
    }

    /// The choice remembered in the settings.
    pub fn load() -> Choice {
        Choice::from_json(&crate::settings::value(SETTINGS_KEY))
    }

    pub fn save(&self) {
        crate::settings::set(SETTINGS_KEY, self.to_json());
    }
}

/// What a clip carries: the text fields, the keywords (and how they go on), stars and label. Made from a [`Choice`];
/// the Info panel copies a single field ([`Scope::field`]) or the keywords alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope {
    pub fields: Vec<FieldId>,
    pub keywords: Option<KeywordMode>,
    pub stars: bool,
    pub label: bool,
}

impl Scope {
    pub fn of_choice(c: &Choice) -> Scope {
        Scope {
            fields: Part::ALL.into_iter().flat_map(Part::fields).filter(|&id| c.has(Item::Text(id))).collect(),
            keywords: c.pick(Part::Keywords).map(|_| c.keywords),
            stars: c.has(Item::Stars),
            label: c.has(Item::Label),
        }
    }
    /// Everything a photo has to copy.
    pub fn everything() -> Scope {
        Scope::of_choice(&Choice::of(Part::ALL, KeywordMode::Add))
    }
    /// Only the keywords ("Stichwörter kopieren").
    pub fn keywords(mode: KeywordMode) -> Scope {
        Scope { keywords: Some(mode), ..Scope::default() }
    }
    /// Only this field ("Feld kopieren").
    pub fn field(id: FieldId) -> Scope {
        Scope { fields: vec![text_fields::owner(id)], ..Scope::default() }
    }
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.keywords.is_none() && !self.stars && !self.label
    }
    fn has(&self, item: Item) -> bool {
        match item {
            Item::Text(id) => self.fields.contains(&id),
            Item::Stars => self.stars,
            Item::Label => self.label,
        }
    }
}

/// What pasting does with a value beyond setting it ([`Clip::summary`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Add,
    Replace,
    Clear,
}

/// The copied metadata: what it carries ([`Scope`]) and the values the source has (empty ones are skipped, see the
/// module text).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
    /// the photo copied from
    pub source: i64,
    pub scope: Scope,
    pub texts: Vec<(FieldId, String)>,
    /// fields to empty on the targets (only a template asks for that, [`crate::metadata_template`])
    pub cleared: Vec<FieldId>,
    /// keyword ids and how they go onto the targets (`None`: not carried or the source has none)
    pub keywords: Option<(Vec<i64>, KeywordMode)>,
    /// the keywords as paths ("A|B|C"): copied from a photo without a library entry (its sidecar), or for pasting
    /// onto such photos
    pub keyword_paths: Vec<String>,
    pub stars: Option<i64>,
    pub label: Option<i64>,
}

impl Clip {
    pub fn text(&self, id: FieldId) -> Option<&str> {
        self.texts.iter().find(|(k, _)| *k == id).map(|(_, v)| v.as_str())
    }
    /// Short description of the content in order (German translation keys): the parts wholly carried by their name, other
    /// fields by theirs, those that are emptied each with [`Effect::Clear`].
    pub fn summary(&self) -> Vec<(&'static str, Option<Effect>)> {
        let mut out = Vec::new();
        if let Some(m) = self.scope.keywords {
            let none = self.keywords.as_ref().is_some_and(|k| k.0.is_empty()) && self.keyword_paths.is_empty();
            out.push(("Stichwörter", Some(if m == KeywordMode::Add { Effect::Add } else if none { Effect::Clear } else { Effect::Replace })));
        }
        let clears = |i: &Item| match i {
            Item::Text(id) => self.cleared.contains(id),
            Item::Stars => self.stars == Some(0),
            Item::Label => self.label == Some(0),
        };
        for p in [Part::Texts, Part::Rights, Part::Contact, Part::Location, Part::Rating] {
            let all = p.items();
            if all.iter().all(|i| self.scope.has(*i) && !clears(i)) {
                out.push((p.label(), None));
            } else {
                out.extend(all.iter().filter(|i| self.scope.has(**i)).map(|i| (i.label(), clears(i).then_some(Effect::Clear))));
            }
        }
        out
    }
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty() && self.cleared.is_empty() && self.keywords.is_none() && self.keyword_paths.is_empty() && self.stars.is_none() && self.label.is_none()
    }
}

/// How much of a part goes along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Off,
    Some,
    On,
}

/// A copy being put together (the dialog): everything the source photo has, the remembered [`Choice`], and the
/// keywords of this photo left out. [`Draft::clip`] is what goes into the clipboard.
#[derive(Clone, Debug)]
pub struct Draft {
    source: Clip,
    choice: Choice,
    /// paths of the source's keywords not to copy; only for this copy, never remembered
    left_out: BTreeSet<String>,
}

impl Draft {
    /// `source`: the photo captured with [`Scope::everything`].
    pub fn new(source: Clip, choice: Choice) -> Draft {
        Draft { source, choice, left_out: BTreeSet::new() }
    }

    /// The source's values, read again (its file answered later).
    pub fn set_source(&mut self, source: Clip) {
        self.source = source;
    }

    pub fn source(&self) -> &Clip {
        &self.source
    }

    pub fn choice(&self) -> &Choice {
        &self.choice
    }

    pub fn set_keyword_mode(&mut self, mode: KeywordMode) {
        self.choice.keywords = mode;
    }

    pub fn has_value(&self, item: Item) -> bool {
        match item {
            Item::Text(id) => self.source.text(id).is_some(),
            Item::Stars => self.source.stars.is_some(),
            Item::Label => self.source.label.is_some(),
        }
    }

    /// Values of `part`: (going along, the source has).
    pub fn count(&self, part: Part) -> (usize, usize) {
        if part == Part::Keywords {
            let all = &self.source.keyword_paths;
            return (all.iter().filter(|k| self.takes_keyword(k)).count(), all.len());
        }
        let there: Vec<Item> = part.items().into_iter().filter(|&i| self.has_value(i)).collect();
        (there.iter().filter(|&&i| self.choice.has(i)).count(), there.len())
    }

    /// Values going along in all.
    pub fn total(&self) -> usize {
        Part::ALL.into_iter().map(|p| self.count(p).0).sum()
    }

    /// The state of the part's tick: what is remembered, so it agrees with the ticks of all its rows (also of the
    /// fields this photo has no value for).
    pub fn tick(&self, part: Part) -> Tick {
        match self.choice.pick(part) {
            None => Tick::Off,
            Some(Pick::Whole) if part != Part::Keywords || self.left_out.is_empty() => Tick::On,
            Some(_) => Tick::Some,
        }
    }

    /// The tick of a part: partly or not chosen → the whole part, whole → nothing.
    pub fn toggle_part(&mut self, part: Part) {
        let on = self.tick(part) != Tick::On;
        self.choice.set_part(part, on);
        if part == Part::Keywords {
            self.left_out.clear();
        }
    }

    pub fn toggle(&mut self, item: Item) {
        self.choice.toggle(item);
    }

    pub fn takes_keyword(&self, path: &str) -> bool {
        self.choice.pick(Part::Keywords).is_some() && !self.left_out.contains(path)
    }

    /// One keyword of the source in or out. The first one in takes the part along, the last one out leaves it.
    pub fn toggle_keyword(&mut self, path: &str) {
        if self.choice.pick(Part::Keywords).is_none() {
            self.choice.set_part(Part::Keywords, true);
            self.left_out = self.source.keyword_paths.iter().filter(|k| *k != path).cloned().collect();
            return;
        }
        if !self.left_out.remove(path) {
            self.left_out.insert(path.to_string());
        }
        if self.source.keyword_paths.iter().all(|k| self.left_out.contains(k)) {
            self.choice.set_part(Part::Keywords, false);
            self.left_out.clear();
        }
    }

    /// The chosen values. Its scope names only what has a value, so its summary promises nothing else.
    pub fn clip(&self) -> Clip {
        let chosen = Scope::of_choice(&self.choice);
        let taken: Vec<bool> = self.source.keyword_paths.iter().map(|k| self.takes_keyword(k)).collect();
        fn keep<T: Clone>(all: &[T], taken: &[bool]) -> Vec<T> {
            all.iter().zip(taken).filter(|(_, on)| **on).map(|(v, _)| v.clone()).collect()
        }
        let mut clip = Clip {
            source: self.source.source,
            scope: Scope::default(),
            texts: self.source.texts.iter().filter(|(id, _)| chosen.fields.contains(id)).cloned().collect(),
            cleared: Vec::new(),
            keywords: self.source.keywords.as_ref().map(|(ids, _)| (keep(ids, &taken), self.choice.keywords)).filter(|(ids, _)| !ids.is_empty()),
            keyword_paths: keep(&self.source.keyword_paths, &taken),
            stars: self.source.stars.filter(|_| chosen.stars),
            label: self.source.label.filter(|_| chosen.label),
        };
        clip.scope = Scope {
            fields: clip.texts.iter().map(|(id, _)| *id).collect(),
            keywords: chosen.keywords.filter(|_| !clip.keyword_paths.is_empty()),
            stars: clip.stars.is_some(),
            label: clip.label.is_some(),
        };
        clip
    }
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
    if scope.stars || scope.label {
        let (stars, label): (i64, i64) = db.conn.query_row("SELECT stars, label FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
        clip.stars = (scope.stars && stars > 0).then_some(stars);
        clip.label = (scope.label && label > 0).then_some(label);
    }
    Ok(clip)
}

/// The state before a paste, exactly what it changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Undo {
    /// image, field, own value before
    texts: Vec<(i64, FieldId, text_fields::Own)>,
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
/// the XMP sidecars of the changed files (the option "write sidecars", [`crate::store::write_sidecars`]); the metadata
/// inside JPEG files follow their own option.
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
    let mut seen = BTreeSet::new();
    let targets: Vec<i64> = targets.iter().copied().filter(|b| *b > 0 && seen.insert(*b)).collect();
    // (an import pastes too, on a connection that gives way: the block may run again)
    let out = db.write_block(|tx, _| write(tx, clip, &targets, sidecars))?;
    let _ = crate::search::update_images(db, &out.changed);
    Ok(out)
}

/// [`paste`] inside a transaction; everything it did is in the result.
fn write(tx: &rusqlite::Connection, clip: &Clip, targets: &[i64], sidecars: bool) -> R<Outcome> {
    let mut out = Outcome::default();
    let now = crate::now();
    let mut changed: BTreeSet<i64> = BTreeSet::new();
    for &b in targets {
        let Some((stars, label, rating_time)) = tx.query_row("SELECT stars, label, rating_time FROM image WHERE id = ?1", [b], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Value>(2)?))).optional().map_err(f)? else {
            continue;
        };
        for (id, v) in &clip.texts {
            let before = text_fields::own(tx, b, *id);
            if before.text() != Some(v.as_str()) {
                text_fields::put_quiet(tx, b, *id, &text_fields::Own::set_to(v))?;
                out.undo.texts.push((b, *id, before));
                changed.insert(b);
            }
        }
        for &id in &clip.cleared {
            let before = text_fields::own(tx, b, id);
            let after = text_fields::emptied(tx, b, id);
            if before != after {
                text_fields::put_quiet(tx, b, id, &after)?;
                out.undo.texts.push((b, id, before));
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
            let owner = crate::pair_version::mark_owner(tx, b);
            if out.undo.keywords.iter().any(|k| k.0 == owner) {
                continue;
            }
            let have = crate::keywords::ids_of(tx, owner)?;
            let want: BTreeSet<i64> = match mode {
                KeywordMode::Replace => ids.iter().copied().collect(),
                KeywordMode::Add => have.iter().chain(ids).copied().collect(),
            };
            if want != have.iter().copied().collect::<BTreeSet<i64>>() {
                let (time, own): (Value, Value) = tx.query_row("SELECT keywords_time, keywords_changed FROM image WHERE id = ?1", [owner], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
                write_keywords(tx, owner, &want.into_iter().collect::<Vec<_>>(), Value::Integer(now), Value::Integer(now))?;
                out.undo.keywords.push((owner, have, time, own));
                changed.insert(owner);
            }
        }
    }
    queue_outputs(tx, &changed, sidecars)?;
    out.changed = changed.into_iter().collect();
    Ok(out)
}

fn file_of(conn: &rusqlite::Connection, image: i64) -> R<Option<i64>> {
    conn.query_row("SELECT file FROM image WHERE id = ?1", [image], |r| r.get(0)).optional().map_err(f)
}

/// What the library holds of these photos goes out: into their sidecars (`sidecars`) and into JPEG files (by its option).
fn queue_outputs(conn: &rusqlite::Connection, images: &BTreeSet<i64>, sidecars: bool) -> R<()> {
    for &b in images {
        if let Some(file) = file_of(conn, b)? {
            if sidecars {
                crate::store::enqueue(conn, file)?;
            } else {
                crate::embed_writer::queue(conn, file)?;
            }
        }
    }
    Ok(())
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
        text_fields::put_quiet(&tx, *b, *id, v)?;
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
    queue_outputs(&tx, &touched, sidecars)?;
    tx.commit().map_err(f)?;
    let touched: Vec<i64> = touched.into_iter().collect();
    let _ = crate::search::update_images(db, &touched);
    Ok(touched)
}

#[cfg(test)]
mod tests;
