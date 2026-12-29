//! Which file is a photo of Apple Photos? The one place that decides it: the grid, the single photo, the large preview,
//! the export and the print all ask here, so they show the same version.
//!
//! - Not edited in Apple Photos: the original.
//! - Edited there (cropped, rotated or only colour and light): Apple's edited version in full size, the one Photos
//!   shows – its render in the Photos library when it is on this Mac, otherwise a working copy fetched through PhotoKit
//!   ([`crate::apple_originals`]). Photos' small previews only stand in on screen, they are never the photo.
//! - A RAW edited there in colour or light only: the RAW. Apple's rendered JPEG/HEIC does not replace its data. Cropped
//!   or rotated there it follows Photos like the others (shape, faces).
//! - A photo with an own development in graineo keeps the version the development was made on: its crop and masks lie on
//!   that picture. An edit made in Apple Photos later does not move them.
//!
//! The sync with Apple Photos reads which photos are edited and writes the decision to `apple-photos/versions.json`
//! (per Photos library, read again at every sync); everything else only asks.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

/// The version of an edited photo graineo works with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Base {
    Original,
    /// Apple's edited version
    Edited,
}

/// A photo edited in Apple Photos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub base: Base,
    /// time of the last edit there (Unix seconds)
    pub time: i64,
    /// cropped, straightened or rotated there
    #[serde(default)]
    pub reshaped: bool,
}

/// The edited photos of one Photos library by identifier; a photo not in it is shown as its original.
pub type Versions = BTreeMap<String, Version>;

/// What the sync reads about an edited photo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edit {
    pub time: i64,
    pub reshaped: bool,
    pub raw: bool,
}

fn file() -> PathBuf {
    crate::data_dir().join("apple-photos").join("versions.json")
}

/// Photos cropped or rotated in Apple Photos, as written up to 1.12.2 (those were shown in Apple's version already).
fn earlier_file() -> PathBuf {
    crate::data_dir().join("apple-photos").join("reshaped.json")
}

type State = BTreeMap<String, Versions>;

static STATE: RwLock<Option<Arc<State>>> = RwLock::new(None);

fn state() -> Arc<State> {
    if let Some(s) = STATE.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return s.clone();
    }
    let s: Arc<State> = Arc::new(std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    STATE.write().unwrap_or_else(|e| e.into_inner()).get_or_insert(s).clone()
}

/// The state before the first sync that writes `versions.json`: the photos known as cropped or rotated.
fn earlier() -> &'static Versions {
    static EARLIER: std::sync::OnceLock<Versions> = std::sync::OnceLock::new();
    EARLIER.get_or_init(|| {
        let v: Vec<String> = std::fs::read(earlier_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        v.into_iter().map(|u| (u, Version { base: Base::Edited, time: 0, reshaped: true })).collect()
    })
}

fn library_of(path: &Path) -> Option<&Path> {
    path.ancestors().find(|a| a.extension().is_some_and(|e| e == "photoslibrary"))
}

/// The Photos library, the identifier and the edit of a photo edited in Apple Photos; `None` for every other file.
fn edited(path: &Path) -> Option<(&Path, String, Version)> {
    let library = library_of(path)?;
    let uuid = crate::apple_photos::uuid_from_path(path)?;
    let v = match state().get(library.to_string_lossy().as_ref()) {
        Some(known) => known.get(&uuid).copied(),
        None => earlier().get(&uuid).copied(),
    }?;
    Some((library, uuid, v))
}

/// The photo's file in full size, if it is on this Mac: the original or Apple's edited version, in the Photos library
/// or as a working copy. A file outside a Photos library: itself.
pub fn local(path: &Path) -> Option<PathBuf> {
    match edited(path) {
        Some((library, uuid, v)) if v.base == Base::Edited => crate::apple_photos::render_for(library, &uuid).or_else(|| crate::apple_originals::edited_copy(&uuid, v.time)),
        _ if path.is_file() => Some(path.to_path_buf()),
        _ if crate::apple_photos::in_photos_library(path) => crate::apple_originals::original_copy(path),
        _ => None,
    }
}

/// The photo's file in full size, fetched through PhotoKit when it is not on this Mac (waits for the download:
/// background threads only). Never a small version: `Err` says why there is no full one. A file outside a Photos
/// library: itself, unchecked.
pub fn file_of(path: &Path) -> Result<PathBuf, String> {
    if !crate::apple_photos::in_photos_library(path) {
        return Ok(path.to_path_buf());
    }
    if let Some(p) = local(path) {
        return Ok(p);
    }
    match edited(path) {
        Some((_, uuid, v)) if v.base == Base::Edited => crate::apple_originals::fetch_edited(&uuid, v.time),
        _ => crate::apple_originals::original(path),
    }
}

/// A file that shows the photo on screen: the full one if it is on this Mac, otherwise Photos' small preview (up to
/// 1024 pixels), at last the original of an edited photo. Only for previews.
pub fn for_preview(path: &Path) -> Option<PathBuf> {
    let small = || crate::apple_photos::preview_for(library_of(path)?, &crate::apple_photos::uuid_from_path(path)?);
    local(path).or_else(small).or_else(|| path.is_file().then(|| path.to_path_buf()))
}

/// Apple's edited version of a photo whatever graineo works with, as large as it is on this Mac (Apple's face boxes
/// refer to it).
pub(crate) fn of_apple(path: &Path) -> Option<PathBuf> {
    let (library, uuid) = (library_of(path)?, crate::apple_photos::uuid_from_path(path)?);
    crate::apple_photos::render_for(library, &uuid)
        .or_else(|| edited(path).and_then(|(_, u, v)| crate::apple_originals::edited_copy(&u, v.time)))
        .or_else(|| crate::apple_photos::preview_for(library, &uuid))
}

/// Do the stored face boxes lie on another picture than the one graineo works with? Cropped or rotated in Apple Photos
/// after it was developed in graineo: the boxes refer to Apple's version, the photo stays on its original.
pub fn faces_elsewhere(path: &Path) -> bool {
    edited(path).is_some_and(|(_, _, v)| v.base == Base::Original && v.reshaped)
}

/// The decision (see the module): `edits` as read now, `before` as known until now, `developed`: has graineo an own
/// development of the photo?
fn decide(edits: &HashMap<String, Edit>, before: &Versions, developed: &dyn Fn(&str) -> bool) -> Versions {
    let base = |uuid: &str, e: &Edit| {
        if developed(uuid) {
            // not known as edited until now: the development was made on the original
            before.get(uuid).map_or(Base::Original, |v| v.base)
        } else if e.raw && !e.reshaped {
            Base::Original
        } else {
            Base::Edited
        }
    };
    edits.iter().map(|(u, e)| (u.clone(), Version { base: base(u, e), time: e.time, reshaped: e.reshaped })).collect()
}

/// Do two states of a photo show another picture?
fn shows_other(a: Option<&Version>, b: Option<&Version>) -> bool {
    let shown = |v: Option<&Version>| v.filter(|v| v.base == Base::Edited).map(|v| v.time);
    shown(a) != shown(b)
}

/// After a sync: decide anew for the photos of `library`. `renew` gets the identifiers of the photos that now show
/// another picture, before the new state is on disk (a sync cut off in between finds them again).
pub(crate) fn update(library: &Path, edits: &HashMap<String, Edit>, developed: &dyn Fn(&str) -> bool, renew: &mut dyn FnMut(&[String])) {
    let key = library.to_string_lossy().into_owned();
    let old = state();
    let known = old.get(&key);
    let before = known.unwrap_or_else(|| earlier());
    let now = decide(edits, before, developed);
    if known == Some(&now) {
        return;
    }
    let mut changed: Vec<String> = now.keys().chain(before.keys().filter(|u| !now.contains_key(*u))).filter(|u| shows_other(before.get(*u), now.get(*u))).cloned().collect();
    changed.sort();
    let mut next = (*old).clone();
    next.insert(key, now);
    let next = Arc::new(next);
    *STATE.write().unwrap_or_else(|e| e.into_inner()) = Some(next.clone());
    renew(&changed);
    let p = file();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = crate::files::write_atomic(&p, serde_json::to_string(&*next).unwrap_or_default().as_bytes()) {
        eprintln!("apple-photos: {}: {e}", p.display());
    }
}

/// For tests of other crates: the edited photos of `library` as a sync would have found them (memory only).
#[doc(hidden)]
pub fn set_for_test(library: &Path, versions: Versions) {
    let mut s = (*state()).clone();
    s.insert(library.to_string_lossy().into_owned(), versions);
    *STATE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(s));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(time: i64, reshaped: bool, raw: bool) -> Edit {
        Edit { time, reshaped, raw }
    }

    fn bases(edits: &[(&str, Edit)], before: &Versions, developed: &[&str]) -> Vec<Base> {
        let m: HashMap<String, Edit> = edits.iter().map(|(u, e)| (u.to_string(), *e)).collect();
        let v = decide(&m, before, &|u| developed.contains(&u));
        edits.iter().map(|(u, _)| v[*u].base).collect()
    }

    #[test]
    fn edited_photos_take_apples_version_a_raw_only_when_reshaped() {
        let e = [("jpg", edit(1, false, false)), ("cropped", edit(1, true, false)), ("raw", edit(1, false, true)), ("raw-cropped", edit(1, true, true))];
        assert_eq!(bases(&e, &Versions::new(), &[]), [Base::Edited, Base::Edited, Base::Original, Base::Edited]);
    }

    /// Crop and masks of a development lie on the picture it was made on.
    #[test]
    fn a_development_keeps_its_version() {
        let e = [("a", edit(5, true, false))];
        assert_eq!(bases(&e, &Versions::new(), &["a"]), [Base::Original], "developed on the original, cropped in Apple Photos later");
        let shown: Versions = [("a".to_string(), Version { base: Base::Edited, time: 1, reshaped: true })].into();
        assert_eq!(bases(&e, &shown, &["a"]), [Base::Edited], "developed on Apple's version");
        let kept: Versions = [("a".to_string(), Version { base: Base::Original, time: 5, reshaped: true })].into();
        assert_eq!(bases(&e, &kept, &["a"]), [Base::Original], "stays at the next sync");
        assert_eq!(bases(&e, &kept, &[]), [Base::Edited], "development taken back: Apple's version");
    }

    #[test]
    fn only_another_picture_is_renewed() {
        let v = |base, time| Version { base, time, reshaped: false };
        assert!(shows_other(None, Some(&v(Base::Edited, 1))));
        assert!(shows_other(Some(&v(Base::Edited, 1)), Some(&v(Base::Edited, 2))), "edited again");
        assert!(shows_other(Some(&v(Base::Edited, 1)), None), "reverted");
        assert!(!shows_other(None, Some(&v(Base::Original, 1))), "the original stays");
        assert!(!shows_other(Some(&v(Base::Original, 1)), Some(&v(Base::Original, 2))));
    }
}
