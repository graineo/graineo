//! Metadata templates: named sets of descriptive metadata put onto photos in one go, by hand or on import. One JSON
//! file per template in `<data dir>/metadata-templates/<id>.json` (English keys, format id and version), like the
//! export and print templates; a broken file is skipped, never fatal. The folder a template is sorted into is a field
//! of the file, so a folder exists as long as a template names it.
//!
//! The file name ([`Template::id`]) is given once and stays when the template is renamed or moved: import templates
//! and the import window refer to it.
//!
//! A template holds only the fields ticked in it ([`Values`]). A ticked field with a text sets it, a ticked empty one
//! empties the field on the photo; a field not ticked leaves the photo's value alone. Applying goes through the same
//! writing as "Metadaten einfügen" ([`Values::clip`], [`crate::metadata_copy::paste`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::meta_fields::{self, FieldId};
use crate::metadata_copy::{Clip, Item, KeywordMode, Scope};
use crate::text_fields;

/// Format id of a template file.
pub const FORMAT: &str = "graineo-metadata-template";
pub const VERSION: u64 = 1;
/// Folder of the templates inside the data folder.
pub const FOLDER: &str = "metadata-templates";

/// The ticked fields of a template and their values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    /// text fields of the catalogue; an empty text empties the field on the photo
    pub texts: BTreeMap<FieldId, String>,
    /// how the keywords go on, and the keywords as paths ("A|B|C"); "replace" without any takes all away
    pub keywords: Option<(KeywordMode, Vec<String>)>,
    /// 0: takes the stars away
    pub stars: Option<u8>,
    /// 0: takes the label away
    pub label: Option<u8>,
}

impl Values {
    /// Everything a clip carries (a copy from a photo has no empty values).
    pub fn from_clip(c: &Clip) -> Values {
        let paths = c.keyword_paths.clone();
        Values {
            texts: c.texts.iter().cloned().chain(c.cleared.iter().map(|&id| (id, String::new()))).collect(),
            keywords: (!paths.is_empty()).then(|| (c.scope.keywords.unwrap_or_default(), paths)),
            stars: c.stars.map(|s| s.clamp(0, 5) as u8),
            label: c.label.map(|l| l.clamp(0, 9) as u8),
        }
    }

    /// What is written onto a photo. Keywords to add of which there are none are nothing.
    pub fn clip(&self) -> Clip {
        let text = |id: &FieldId| self.texts.get(id).map(|t| t.trim()).unwrap_or_default();
        let (set, cleared): (Vec<FieldId>, Vec<FieldId>) = text_fields::editable_fields().filter(|id| self.texts.contains_key(id)).partition(|id| !text(id).is_empty());
        let keywords = self.keywords.as_ref().filter(|(m, k)| *m == KeywordMode::Replace || !k.is_empty());
        Clip {
            source: 0,
            scope: Scope {
                fields: text_fields::editable_fields().filter(|id| self.texts.contains_key(id)).collect(),
                keywords: keywords.map(|k| k.0),
                stars: self.stars.is_some(),
                label: self.label.is_some(),
            },
            texts: set.into_iter().map(|id| (id, text(&id).to_string())).collect(),
            cleared,
            // paths are looked up (or made) when written; "replace" with none is carried as such
            keywords: keywords.filter(|(_, k)| k.is_empty()).map(|(m, _)| (Vec::new(), *m)),
            keyword_paths: keywords.map(|(_, k)| k.clone()).unwrap_or_default(),
            stars: self.stars.map(i64::from),
            label: self.label.map(i64::from),
        }
    }

    /// Nothing would be written.
    pub fn is_empty(&self) -> bool {
        self.clip().is_empty()
    }

    pub fn has(&self, item: Item) -> bool {
        match item {
            Item::Text(id) => self.texts.contains_key(&id),
            Item::Stars => self.stars.is_some(),
            Item::Label => self.label.is_some(),
        }
    }

    pub fn to_json(&self) -> Value {
        let fields: serde_json::Map<String, Value> = self.texts.iter().map(|(id, t)| (meta_fields::def(*id).key.to_string(), json!(t))).collect();
        let mut v = json!({ "fields": fields });
        if let Some((mode, list)) = &self.keywords {
            v["keywords"] = json!({ "mode": if *mode == KeywordMode::Replace { "replace" } else { "add" }, "list": list });
        }
        if let Some(s) = self.stars {
            v["stars"] = json!(s);
        }
        if let Some(l) = self.label {
            v["label"] = json!(l);
        }
        v
    }

    /// Unknown fields and fields that cannot be set are left out.
    pub fn from_json(v: &Value) -> Values {
        let field = |(k, t): (&String, &Value)| {
            let id = meta_fields::by_key(k).filter(|id| text_fields::editable(*id)).map(text_fields::owner)?;
            Some((id, t.as_str()?.to_string()))
        };
        let k = &v["keywords"];
        Values {
            texts: v["fields"].as_object().into_iter().flatten().filter_map(field).collect(),
            keywords: k.is_object().then(|| {
                let mode = if k["mode"].as_str() == Some("replace") { KeywordMode::Replace } else { KeywordMode::Add };
                (mode, k["list"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect())
            }),
            stars: v["stars"].as_u64().map(|n| n.min(5) as u8),
            label: v["label"].as_u64().map(|n| n.min(9) as u8),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Template {
    /// name of the file without its extension; never changes
    pub id: String,
    pub name: String,
    /// the folder it is sorted into; empty: none
    pub folder: String,
    pub values: Values,
}

impl Template {
    pub fn to_json(&self) -> Value {
        let mut v = self.values.to_json();
        v["format"] = json!(FORMAT);
        v["version"] = json!(VERSION);
        v["name"] = json!(self.name.trim());
        v["folder"] = json!(self.folder.trim());
        v
    }

    pub fn from_json(id: &str, v: &Value) -> Result<Template, String> {
        if v["format"].as_str() != Some(FORMAT) {
            return Err("not a metadata template".into());
        }
        if v["version"].as_u64().is_none_or(|n| n > VERSION) {
            return Err("template of a newer version".into());
        }
        let name = v["name"].as_str().unwrap_or_default().trim();
        if name.is_empty() {
            return Err("template without a name".into());
        }
        Ok(Template { id: id.to_string(), name: name.to_string(), folder: v["folder"].as_str().unwrap_or_default().trim().to_string(), values: Values::from_json(v) })
    }
}

pub fn path_of(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join(FOLDER).join(format!("{id}.json"))
}

/// A new id for a template called `name` that none of `taken` has.
pub fn new_id<'a>(name: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let mut base = String::new();
    for c in name.chars().flat_map(char::to_lowercase).take(48) {
        if c.is_alphanumeric() {
            base.push(c);
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = base.trim_end_matches('-');
    // (names of devices are no file names on Windows)
    let device = ["con", "prn", "aux", "nul"].contains(&base) || (base.len() == 4 && (base.starts_with("com") || base.starts_with("lpt")));
    let base = if base.is_empty() || device { format!("template{}{base}", if base.is_empty() { "" } else { "-" }) } else { base.to_string() };
    std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}-{n}"))).find(|id| !taken.clone().any(|t| t.eq_ignore_ascii_case(id))).unwrap_or(base)
}

/// Order of the list: templates without a folder first, then by folder and name.
pub fn sort(list: &mut [Template]) {
    list.sort_by_cached_key(|t| (t.folder.to_lowercase(), t.folder.clone(), t.name.to_lowercase(), t.id.clone()));
}

/// The templates in the order of the list; unreadable or broken files are skipped.
pub fn load_all(data_dir: &Path) -> Vec<Template> {
    let dir = data_dir.join(FOLDER);
    let mut out = Vec::new();
    for (name, is_dir) in sysdirs::vfs::list_dir(&dir).unwrap_or_default() {
        let p = dir.join(name);
        let Some(id) = p.file_stem().and_then(|s| s.to_str()).filter(|s| !s.starts_with('.')) else { continue };
        if is_dir || p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let read = sysdirs::vfs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
        if let Ok(t) = read.and_then(|v: Value| Template::from_json(id, &v)) {
            out.push(t);
        }
    }
    sort(&mut out);
    out
}

/// Save a template under its id (side file, then rename: a crash never leaves half a template).
pub fn save(data_dir: &Path, t: &Template) -> std::io::Result<()> {
    sysdirs::vfs::create_dir_all(data_dir.join(FOLDER))?;
    let text = serde_json::to_string_pretty(&t.to_json()).map_err(std::io::Error::other)?;
    crate::files::write_atomic(&path_of(data_dir, &t.id), text.as_bytes())
}

#[cfg(test)]
#[path = "metadata_template_tests.rs"]
mod tests;
