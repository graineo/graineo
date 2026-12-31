//! Import templates: named sets of what an import does (mode, target, folder pattern, second copy and "apply on
//! import"), kept in `settings.json` ([`SETTING`]), and the template last used per source ([`SETTING_BY_SOURCE`],
//! [`source_key`]). The template [`STANDARD`] is always there and is not stored: it is what the import window offers
//! without a template (the remembered target and pattern, the mode by the kind of source). Choosing a template only
//! fills the window's fields; nothing is ever imported without the user's click.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::card_import::{CollectionTarget, Mode};

/// Settings: the templates (list) and the template per source (object source key → name).
pub const SETTING: &str = "importTemplates";
pub const SETTING_BY_SOURCE: &str = "importTemplateBySource";
/// Name of the built-in template (also the key: shown translated).
pub const STANDARD: &str = "Standard";

/// What a template sets in the import window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values {
    /// `None`: by the kind of source (only [`STANDARD`])
    pub mode: Option<Mode>,
    pub target: Option<PathBuf>,
    pub by_date: bool,
    /// folder pattern ([`crate::folder_pattern`]; empty = default)
    pub pattern: String,
    /// new file names ([`crate::name_pattern`]; empty = the photos keep theirs, also in templates saved without it)
    pub name_pattern: String,
    /// running number of the first photo
    pub name_start: u32,
    pub backup: Option<PathBuf>,
    /// `New("")`: a new collection named after the day of the import
    pub collection: CollectionTarget,
    pub under_imports: bool,
    /// as typed, comma separated
    pub keywords: String,
    /// develop preset ("" = none) and whether it applies to JPEG and HEIC too
    pub preset: String,
    pub preset_jpeg: bool,
    pub stars: u8,
    pub label: u8,
    pub creator: String,
    pub copyright: String,
    /// id of the metadata template ([`crate::metadata_template`]; "" = none, also in templates saved without it)
    pub metadata: String,
    /// Per-import notification; absent in templates saved before this field existed.
    pub notify: Option<bool>,
    /// which source wins where a photo has metadata in its file and in an XMP file ([`crate::meta_source`]); a template
    /// saved without it means the default, the newer one
    pub meta_source: crate::meta_source::MetaSource,
}

impl Values {
    pub fn to_json(&self) -> Value {
        let collection = match &self.collection {
            CollectionTarget::Nothing => Value::Null,
            CollectionTarget::Existing(id) => json!({"id": id}),
            CollectionTarget::New(n) => json!({"new": n}),
        };
        json!({
            "mode": self.mode.map(Mode::key), "target": self.target, "byDate": self.by_date, "pattern": self.pattern,
            "namePattern": self.name_pattern, "nameStart": self.name_start,
            "backup": self.backup, "collection": collection, "underImports": self.under_imports, "keywords": self.keywords,
            "preset": self.preset, "presetJpeg": self.preset_jpeg, "stars": self.stars, "label": self.label,
            "creator": self.creator, "copyright": self.copyright, "metadataTemplate": self.metadata, "notify": self.notify, "metaSource": self.meta_source.key(),
        })
    }

    /// Missing keys take the values of a fresh window (a template saved by an older version stays usable).
    pub fn from_json(v: &Value) -> Values {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let path = |k: &str| v[k].as_str().filter(|p| !p.is_empty()).map(PathBuf::from);
        let collection = if let Some(id) = v["collection"]["id"].as_i64() {
            CollectionTarget::Existing(id)
        } else if let Some(n) = v["collection"]["new"].as_str() {
            CollectionTarget::New(n.to_string())
        } else {
            CollectionTarget::Nothing
        };
        Values {
            mode: v["mode"].as_str().map(Mode::from_key),
            target: path("target"),
            by_date: v["byDate"].as_bool().unwrap_or(true),
            pattern: s("pattern"),
            name_pattern: s("namePattern"),
            name_start: v["nameStart"].as_u64().map_or(1, |n| n.min(u64::from(u32::MAX)) as u32),
            backup: path("backup"),
            collection,
            under_imports: v["underImports"].as_bool().unwrap_or(true),
            keywords: s("keywords"),
            preset: s("preset"),
            preset_jpeg: v["presetJpeg"].as_bool().unwrap_or(false),
            stars: v["stars"].as_u64().unwrap_or(0).min(5) as u8,
            label: v["label"].as_u64().unwrap_or(0).min(9) as u8,
            creator: s("creator"),
            copyright: s("copyright"),
            metadata: s("metadataTemplate"),
            notify: v["notify"].as_bool(),
            meta_source: v["metaSource"].as_str().and_then(crate::meta_source::MetaSource::from_key).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    pub values: Values,
}

/// Why a name cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    /// [`STANDARD`]
    Reserved,
    /// another template has it
    Taken,
}

/// The saved templates and the template per source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Templates {
    pub list: Vec<Template>,
    pub by_source: BTreeMap<String, String>,
}

impl Templates {
    fn find(&self, name: &str) -> Option<usize> {
        self.list.iter().position(|t| t.name.eq_ignore_ascii_case(name.trim()))
    }

    pub fn get(&self, name: &str) -> Option<&Values> {
        self.find(name).map(|i| &self.list[i].values)
    }

    /// The names, [`STANDARD`] first.
    pub fn names(&self) -> Vec<String> {
        std::iter::once(STANDARD.to_string()).chain(self.list.iter().map(|t| t.name.clone())).collect()
    }

    fn check(&self, name: &str, except: Option<usize>) -> Result<String, NameError> {
        let n = name.trim();
        if n.is_empty() {
            return Err(NameError::Empty);
        }
        if n.eq_ignore_ascii_case(STANDARD) {
            return Err(NameError::Reserved);
        }
        match self.find(n) {
            Some(i) if Some(i) != except => Err(NameError::Taken),
            _ => Ok(n.to_string()),
        }
    }

    /// A new template.
    pub fn add(&mut self, name: &str, values: Values) -> Result<String, NameError> {
        let n = self.check(name, None)?;
        self.list.push(Template { name: n.clone(), values });
        Ok(n)
    }

    /// New values for a saved template (`false` for [`STANDARD`] and unknown names).
    pub fn update(&mut self, name: &str, values: Values) -> bool {
        match self.find(name) {
            Some(i) => {
                self.list[i].values = values;
                true
            }
            None => false,
        }
    }

    /// Rename a saved template; sources that remembered it keep it.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<String, NameError> {
        let i = self.find(old).ok_or(NameError::Reserved)?;
        let n = self.check(new, Some(i))?;
        let was = std::mem::replace(&mut self.list[i].name, n.clone());
        for v in self.by_source.values_mut() {
            if *v == was {
                *v = n.clone();
            }
        }
        Ok(n)
    }

    /// Delete a saved template ([`STANDARD`] cannot be deleted); sources that remembered it forget it.
    pub fn remove(&mut self, name: &str) -> bool {
        let Some(i) = self.find(name) else { return false };
        let was = self.list.remove(i).name;
        self.by_source.retain(|_, v| *v != was);
        true
    }

    /// Remember the template used for a source.
    pub fn remember(&mut self, source: &str, name: &str) {
        self.by_source.insert(source.to_string(), name.to_string());
    }

    /// The template last used for a source, if it still exists.
    pub fn for_source(&self, source: &str) -> Option<&str> {
        let n = self.by_source.get(source)?;
        (n == STANDARD || self.find(n).is_some()).then_some(n.as_str())
    }

    pub fn to_json(&self) -> (Value, Value) {
        let list = self.list.iter().map(|t| json!({"name": t.name, "values": t.values.to_json()})).collect::<Vec<_>>();
        (json!(list), json!(self.by_source))
    }

    /// Unreadable entries are left out; missing settings = no templates.
    pub fn from_json(list: &Value, by_source: &Value) -> Templates {
        let mut t = Templates::default();
        for e in list.as_array().into_iter().flatten() {
            if let Some(name) = e["name"].as_str() {
                let _ = t.add(name, Values::from_json(&e["values"]));
            }
        }
        if let Some(m) = by_source.as_object() {
            for (k, v) in m {
                if let Some(n) = v.as_str() {
                    t.by_source.insert(k.clone(), n.to_string());
                }
            }
        }
        t
    }
}

pub fn load() -> Templates {
    Templates::from_json(&crate::settings::value(SETTING), &crate::settings::value(SETTING_BY_SOURCE))
}

pub fn save(t: &Templates) {
    let (list, by_source) = t.to_json();
    crate::settings::set(SETTING, list);
    crate::settings::set(SETTING_BY_SOURCE, by_source);
}

/// Key of a source for "the template last used": a camera over USB by its name (model), a memory card or other drive
/// by its identity (else its name; the same card in another reader is the same source), a folder by its path.
pub fn source_key(p: &Path) -> String {
    if crate::import_source::is_camera(p) {
        let id = crate::import_source::parts(p).map(|(id, _)| id).unwrap_or_default();
        let name = crate::import_source::active(&id).map(|s| s.name()).unwrap_or(id);
        return format!("camera:{name}");
    }
    if crate::card_watch::is_on_card(p) {
        if let Some(v) = crate::platform::volume::identify(p) {
            return format!("volume:{}", v.id.unwrap_or(v.name));
        }
    }
    format!("folder:{}", p.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pattern: &str) -> Values {
        Values { mode: Some(Mode::CopyFiles), target: Some("/Volumes/HD/Foveon".into()), by_date: true, pattern: pattern.into(), ..Default::default() }
    }

    /// A template saved before the notification moved into it has no `notify`: it keeps the window's default
    /// (`None`), a new one stores the choice.
    #[test]
    fn old_templates_without_notify_keep_the_default() {
        let old = json!({"mode": "copy", "target": "/Volumes/HD/Foveon", "byDate": true, "pattern": ""});
        let v = Values::from_json(&old);
        assert_eq!(v.notify, None);
        assert_eq!(v.mode, Some(Mode::CopyFiles));
        let new = Values { notify: Some(false), ..values("") };
        assert_eq!(Values::from_json(&new.to_json()), new);
    }

    #[test]
    fn names_are_checked() {
        let mut t = Templates::default();
        assert_eq!(t.add("  ", values("")), Err(NameError::Empty));
        assert_eq!(t.add("standard", values("")), Err(NameError::Reserved));
        assert_eq!(t.add(" Foveon-Archiv ", values("{Camera}")), Ok("Foveon-Archiv".into()));
        assert_eq!(t.add("foveon-archiv", values("")), Err(NameError::Taken));
        assert_eq!(t.names(), vec![STANDARD.to_string(), "Foveon-Archiv".into()]);
        assert!(!t.remove(STANDARD), "Standard cannot be deleted");
        assert!(!t.update(STANDARD, values("x")));
    }

    #[test]
    fn rename_update_remove_keep_sources_consistent() {
        let mut t = Templates::default();
        t.add("Reise", values("{YYYY}")).unwrap();
        t.add("Alltag", values("")).unwrap();
        t.remember("volume:ABC", "Reise");
        t.remember("folder:/x", STANDARD);
        assert_eq!(t.for_source("volume:ABC"), Some("Reise"));
        assert_eq!(t.rename("Reise", "Alltag"), Err(NameError::Taken));
        assert_eq!(t.rename("Reise", "reise 2026"), Ok("reise 2026".into()));
        assert_eq!(t.rename("Reise 2026", "REISE 2026"), Ok("REISE 2026".into()), "only the case changes");
        assert_eq!(t.for_source("volume:ABC"), Some("REISE 2026"));
        assert!(t.update("reise 2026", values("{Camera}")));
        assert_eq!(t.get("REISE 2026").map(|v| v.pattern.as_str()), Some("{Camera}"));
        assert!(t.remove("REISE 2026"));
        assert_eq!(t.for_source("volume:ABC"), None);
        assert_eq!(t.for_source("folder:/x"), Some(STANDARD));
        assert_eq!(t.for_source("camera:X"), None);
    }

    #[test]
    fn json_round_trip_and_old_settings() {
        let mut t = Templates::default();
        let full = Values {
            mode: Some(Mode::MoveFiles),
            target: Some("/a".into()),
            by_date: false,
            pattern: "{Sensor}/{Camera}".into(),
            name_pattern: "{YYYY}_{n:4}".into(),
            name_start: 12,
            backup: Some("/b".into()),
            collection: CollectionTarget::New(String::new()),
            under_imports: false,
            keywords: "a, b".into(),
            preset: "Look X".into(),
            preset_jpeg: true,
            stars: 3,
            label: 2,
            creator: "C".into(),
            copyright: "© C".into(),
            metadata: "agency".into(),
            notify: Some(true),
            meta_source: crate::meta_source::MetaSource::SidecarFile,
        };
        t.add("Voll", full.clone()).unwrap();
        t.add("Sammlung", Values { collection: CollectionTarget::Existing(7), ..values("") }).unwrap();
        t.remember("camera:Canon EOS R5", "Voll");
        let (a, b) = t.to_json();
        assert_eq!(Templates::from_json(&a, &b), t);
        // settings without templates (before 1.9.4), broken entries, a template of an older version without keys
        assert_eq!(Templates::from_json(&Value::Null, &Value::Null), Templates::default());
        let old = Templates::from_json(&json!([{"name": "Alt", "values": {"pattern": "{YYYY}"}}, {"values": {}}, 5]), &json!({"k": 3}));
        assert_eq!(old.list.len(), 1);
        let v = old.get("Alt").unwrap();
        assert_eq!((v.mode, v.by_date, v.under_imports, v.pattern.as_str()), (None, true, true, "{YYYY}"));
        assert_eq!((v.name_pattern.as_str(), v.name_start), ("", 1), "a template without the keys keeps the names");
        assert_eq!(v.meta_source, crate::meta_source::MetaSource::Newer, "a template without the key: the newer one");
        assert!(old.by_source.is_empty());
    }
}
