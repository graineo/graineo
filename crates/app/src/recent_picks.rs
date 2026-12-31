//! What the photo menu offers first: the looks and the collections used last, newest first, kept in `settings.json`
//! ([`LOOKS`], [`COLLECTIONS`]). A look is noted where it is chosen (fach Look, look list of Edit, presets, the menu
//! itself), a collection where photos go into it (`LibraryView::drop_on_collection`, a new collection with photos).
//!
//! The lists live in memory (the menu asks for them in every frame) and are written on change only.

use std::path::Path;
use std::sync::Mutex;

use develop::film::FilmSettings;
use develop::settings::LookOrigin;
use develop::Settings;
use engine::image_kind::ImageKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::film_look::Choice;
use crate::presets::{self, Preset};

/// Keys in `settings.json`.
const LOOKS: &str = "recentLooks";
const COLLECTIONS: &str = "recentCollections";
/// Entries kept: looks (across cameras, the menu shows those that suit the photos) and collections.
const MAX_LOOKS: usize = 24;
const MAX_COLLECTIONS: usize = 12;
/// Entries the menu shows as used last.
pub const SHOWN: usize = 6;

/// What a kept look puts on a photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Kept {
    Film(String),
    Look(String),
    Sigma(String),
    SigmaMono,
    Foveon2003,
    Recipe(Box<FilmSettings>, Option<LookOrigin>),
    /// reference of the profile; only for photos of [`RecentLook::camera`]
    CameraProfile(String),
    /// preset by its name
    Preset { name: String, built_in: bool },
}

/// One look used before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentLook {
    /// as shown when it was chosen (built-in ones are kept by their key and translated on display)
    name: String,
    what: Kept,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera: Option<String>,
}

impl RecentLook {
    /// `None`: not a look worth offering again (the camera's own rendering).
    pub fn of(name: &str, choice: &Choice, camera: Option<String>) -> Option<Self> {
        let mut own = None;
        let what = match choice {
            Choice::Film(id) => Kept::Film(id.clone()),
            Choice::Look(l) | Choice::Sigma(l) if l.is_empty() => return None,
            Choice::Look(l) => Kept::Look(l.clone()),
            Choice::Sigma(m) => Kept::Sigma(m.clone()),
            Choice::SigmaMono => Kept::SigmaMono,
            Choice::Foveon2003 { .. } => Kept::Foveon2003,
            Choice::Recipe(f, o) => {
                own = o.as_ref().map(|o| o.name.clone());
                Kept::Recipe(Box::new(f.clone()), o.clone())
            }
            Choice::CameraProfile(p) => Kept::CameraProfile(p.clone()),
        };
        let camera = camera.filter(|_| matches!(what, Kept::CameraProfile(_)));
        Some(RecentLook { name: own.unwrap_or_else(|| name.to_string()), what, camera })
    }

    pub fn preset(name: &str, built_in: bool) -> Self {
        RecentLook { name: name.to_string(), what: Kept::Preset { name: name.to_string(), built_in }, camera: None }
    }

    /// The name in the language of the interface.
    pub fn label(&self) -> &str {
        match &self.what {
            Kept::Preset { built_in: true, .. } | Kept::Recipe(_, Some(LookOrigin { built_in: true, .. })) => crate::tr(&self.name),
            _ => &self.name,
        }
    }

    /// Name and kind as the develop history writes them.
    pub fn hint(&self) -> crate::history::Hint {
        match &self.what {
            Kept::Preset { name, .. } => crate::history::Hint::preset(name),
            Kept::Film(_) | Kept::Recipe(..) => crate::history::Hint::film(&self.name, false),
            _ => crate::history::Hint::film(&self.name, true),
        }
    }

    /// Does the look belong to photos of this kind and camera?
    pub fn suits(&self, kind: ImageKind, camera: Option<&str>) -> bool {
        match &self.what {
            Kept::Film(_) | Kept::Recipe(..) => kind.editable() && develop::film::film_available(),
            Kept::Look(l) if l == rawdev::learn::LINEAR_LOOK || l == rawdev::learn::MATCHED_LOOK => kind == ImageKind::Raw,
            Kept::Look(_) => matches!(kind, ImageKind::Raw | ImageKind::Done),
            Kept::CameraProfile(_) => kind == ImageKind::Raw && self.camera.is_some() && self.camera.as_deref() == camera,
            Kept::Sigma(_) | Kept::SigmaMono | Kept::Foveon2003 => kind == ImageKind::Foveon,
            // the built-in ones are the group "Foveon-Spezial"
            Kept::Preset { built_in: true, .. } => kind == ImageKind::Foveon,
            Kept::Preset { .. } => kind.editable(),
        }
    }

    fn find_preset(&self, own: &[Preset]) -> Option<Preset> {
        let Kept::Preset { name, built_in } = &self.what else { return None };
        if *built_in {
            return presets::presets_library().into_iter().flat_map(|c| c.presets).find(|p| p.name == *name);
        }
        own.iter().find(|p| p.name == *name && p.scope != presets::Scope::Film).cloned()
    }

    /// The change it makes, for many photos (`own`: the user's presets).
    pub fn step(&self, own: &[Preset]) -> Option<crate::multi_apply::Step> {
        let choice = match &self.what {
            Kept::Preset { .. } => {
                let p = self.find_preset(own)?;
                return Some(std::sync::Arc::new(move |s: &Settings| p.apply(s)));
            }
            Kept::Film(id) => Choice::Film(id.clone()),
            Kept::Look(l) => Choice::Look(l.clone()),
            Kept::Sigma(m) => Choice::Sigma(m.clone()),
            Kept::SigmaMono => Choice::SigmaMono,
            Kept::Foveon2003 => Choice::Foveon2003 { classic: false },
            Kept::Recipe(f, o) => Choice::Recipe((**f).clone(), o.clone()),
            Kept::CameraProfile(p) => Choice::CameraProfile(p.clone()),
        };
        Some(std::sync::Arc::new(move |s: &Settings| {
            let mut t = choice.apply(s);
            rawdev::film_profiles::remember_reference(&mut t);
            t
        }))
    }
}

/// `x` to the top of `list`, the oldest beyond `max` dropped; `same` tells what counts as the same entry.
fn push<T>(list: &mut Vec<T>, x: T, max: usize, same: impl Fn(&T, &T) -> bool) {
    list.retain(|y| !same(y, &x));
    list.insert(0, x);
    list.truncate(max);
}

/// The lists in memory, read once.
struct Lists {
    looks: Vec<RecentLook>,
    collections: Vec<i64>,
}

static LISTS: Mutex<Option<Lists>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Lists) -> R) -> R {
    let mut g = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Lists {
        // an entry of a later version is skipped, the others stay
        looks: library::settings::value(LOOKS).as_array().into_iter().flatten().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect(),
        collections: library::settings::value(COLLECTIONS).as_array().into_iter().flatten().filter_map(Value::as_i64).collect(),
    }))
}

/// An own preset got another name, or is gone (`None`).
pub fn preset_renamed(from: &str, to: Option<&str>) {
    let old = Kept::Preset { name: from.to_string(), built_in: false };
    let v = with(|l| {
        if !l.looks.iter().any(|r| r.what == old) {
            return None;
        }
        match to {
            Some(to) => l.looks.iter_mut().filter(|r| r.what == old).for_each(|r| *r = RecentLook::preset(to, false)),
            None => l.looks.retain(|r| r.what != old),
        }
        serde_json::to_value(&l.looks).ok()
    });
    if let Some(v) = v {
        library::settings::set(LOOKS, v);
    }
}

/// A look was chosen.
pub fn note_look(look: Option<RecentLook>) {
    let Some(look) = look else { return };
    let v = with(|l| {
        // the same recipe with other film values replaces its older entry
        push(&mut l.looks, look, MAX_LOOKS, |a, b| a.what == b.what && a.camera == b.camera || a.name == b.name && matches!((&a.what, &b.what), (Kept::Recipe(_, x), Kept::Recipe(_, y)) if x == y));
        serde_json::to_value(&l.looks)
    });
    if let Ok(v) = v {
        library::settings::set(LOOKS, v);
    }
}

impl crate::App {
    /// The look `choice` was put on the open photo.
    pub(crate) fn note_recent_look(&self, name: &str, choice: &Choice) {
        let camera = self.current.as_ref().and_then(|c| self.lib.row_of_image(c.image)).and_then(|r| r.camera.clone());
        note_look(RecentLook::of(name, choice, camera));
    }
}

/// Photos went into this collection.
pub fn note_collection(id: i64) {
    let v = with(|l| {
        push(&mut l.collections, id, MAX_COLLECTIONS, |a, b| a == b);
        serde_json::json!(l.collections)
    });
    library::settings::set(COLLECTIONS, v);
}

/// The looks used last that suit one of these photos, newest first.
pub fn looks_for(photos: &[(ImageKind, Option<&str>)]) -> Vec<RecentLook> {
    with(|l| l.looks.iter().filter(|r| photos.iter().any(|(k, c)| r.suits(*k, *c))).take(SHOWN).cloned().collect())
}

/// The kind of a photo by its file name (the menu reads no files).
pub fn kind_by_name(path: &Path) -> ImageKind {
    engine::image_kind::from_extension(path.extension().and_then(|e| e.to_str()).unwrap_or(""))
}

/// `all` collections (in the order of the panel) as the menu lists them: those used last first (at most [`SHOWN`]), then
/// the others.
fn split(all: Vec<(i64, String)>, recent: &[i64]) -> (Vec<(i64, String)>, Vec<(i64, String)>) {
    let first: Vec<i64> = recent.iter().copied().filter(|r| all.iter().any(|c| c.0 == *r)).take(SHOWN).collect();
    let (mut top, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| first.contains(&c.0));
    top.sort_by_key(|c| first.iter().position(|r| *r == c.0));
    (top, rest)
}

/// [`split`] with the collections used last.
pub fn collections(all: Vec<(i64, String)>) -> (Vec<(i64, String)>, Vec<(i64, String)>) {
    let recent = with(|l| l.collections.clone());
    split(all, &recent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collections_used_last_come_first_the_others_in_their_order() {
        let all: Vec<(i64, String)> = (1..=5).map(|i| (i, format!("S{i}"))).collect();
        let (top, rest) = split(all, &[4, 99, 2]);
        assert_eq!(top.iter().map(|c| c.0).collect::<Vec<_>>(), [4, 2], "newest first, a deleted one is left out");
        assert_eq!(rest.iter().map(|c| c.0).collect::<Vec<_>>(), [1, 3, 5]);
        let many: Vec<(i64, String)> = (1..=20).map(|i| (i, String::new())).collect();
        let (top, rest) = split(many, &(1..=12).collect::<Vec<_>>());
        assert_eq!((top.len(), rest.len()), (SHOWN, 20 - SHOWN), "nothing is lost");
    }

    #[test]
    fn an_entry_used_again_moves_up() {
        let mut v = vec![1, 2, 3];
        push(&mut v, 3, 3, |a, b| a == b);
        assert_eq!(v, [3, 1, 2]);
        push(&mut v, 9, 3, |a, b| a == b);
        assert_eq!(v, [9, 3, 1]);
    }

    #[test]
    fn looks_only_for_the_photos_they_suit() {
        let profile = RecentLook::of("P", &Choice::CameraProfile("p.dcp".into()), Some("Canon R5".into())).unwrap();
        assert!(profile.suits(ImageKind::Raw, Some("Canon R5")));
        assert!(!profile.suits(ImageKind::Raw, Some("Nikon Z6")) && !profile.suits(ImageKind::Raw, None) && !profile.suits(ImageKind::Foveon, Some("Canon R5")));
        let sigma = RecentLook::of("Porträt", &Choice::Sigma("Portrait".into()), Some("DP2 Merrill".into())).unwrap();
        assert!(sigma.suits(ImageKind::Foveon, None) && !sigma.suits(ImageKind::Raw, None));
        assert!(RecentLook::of("Neutral", &Choice::Look(String::new()), None).is_none(), "the camera's own rendering is no look");
        assert!(RecentLook::preset("Weg", false).step(&[]).is_none(), "a preset that is gone does nothing");
    }

    /// What is kept comes back the same from `settings.json`, and puts the same look on a photo as the choice itself.
    #[test]
    fn a_kept_look_is_the_look() {
        let film = FilmSettings { active: true, stock: "kodak_portra_400".into(), exposure: 0.7, ..Default::default() };
        for c in [Choice::Film("kodak_portra_400".into()), Choice::Recipe(film, Some(LookOrigin { name: "X".into(), built_in: false })), Choice::Look("Velvia".into()), Choice::SigmaMono] {
            let r = RecentLook::of("X", &c, None).unwrap();
            let back: RecentLook = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
            assert_eq!(back, r);
            let s = Settings { exposure: 0.3, ..Settings::default() };
            assert!(back.step(&[]).unwrap()(&s) == c.apply(&s));
        }
    }
}
