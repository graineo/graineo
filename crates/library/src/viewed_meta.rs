//! Metadata of photos without a library entry (a folder only being viewed): keywords, the descriptive texts, rating,
//! label and flag live in the photo's XMP sidecar, always – independent of the option "write sidecars", as the
//! development of such a photo does. The original is never touched. Every change returns the
//! sidecars as they were ([`Before`]), and [`restore`] puts them back (⌘Z). When the photo is later taken into the
//! library, the sidecar is read once as usual.

use crate::meta_fields::FieldId;
use crate::metadata_copy::{Clip, KeywordMode, Scope};
use crate::{text_fields, xmp};
use std::path::{Path, PathBuf};

type R<T> = Result<T, String>;

/// A sidecar as it was before a change (`None`: there was none).
#[derive(Clone, Debug, PartialEq)]
pub struct Before {
    pub path: PathBuf,
    pub text: Option<String>,
}

fn snapshot(p: &Path) -> Before {
    Before { path: p.to_path_buf(), text: sysdirs::vfs::read_to_string(p).ok() }
}

/// Put the sidecars back as they were. One created by the change is removed again (it is graineo's own file, made a
/// moment ago); a sidecar changed meanwhile by something else is overwritten with the state before, as ⌘Z does in the
/// library.
pub fn restore(before: &[Before]) -> R<()> {
    for b in before.iter().rev() {
        match &b.text {
            Some(t) => crate::files::write_atomic(&b.path, t.as_bytes()).map_err(|e| format!("{}: {e}", b.path.display()))?,
            None => match sysdirs::vfs::remove_file(&b.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", b.path.display())),
                _ => {}
            },
        }
    }
    Ok(())
}

fn values(p: &Path) -> R<xmp::Values> {
    match xmp::read(p) {
        xmp::ReadResult::Ok(v) => Ok(v),
        xmp::ReadResult::Missing => Ok(xmp::Values::default()),
        // never replace a sidecar that cannot be read (it may be another program's)
        xmp::ReadResult::Broken => Err(format!("{}: keine lesbare XMP-Datei", p.display())),
    }
}

/// A keyword path in the form the sidecar keeps ("A|B|C") from a typed or shown one ("A › B › C").
pub fn stored_path(text: &str) -> String {
    crate::keywords::split_typed(text).join("|")
}

/// The keywords of a sidecar, as shown ("A › B › C"), sorted.
pub fn keywords(sidecar: &Path) -> Vec<String> {
    let mut v: Vec<String> = values(sidecar).map(|w| w.keywords).unwrap_or_default().iter().map(|k| k.split('|').collect::<Vec<_>>().join(crate::keywords::SHOWN_SEPARATOR)).collect();
    v.sort_by_key(|p| p.to_lowercase());
    v
}

fn same(a: &str, b: &str) -> bool {
    crate::search::fold_text(a) == crate::search::fold_text(b)
}

/// Add and remove keywords (typed or shown paths) in these sidecars. Returns the sidecars changed, as they were.
pub fn change_keywords(sidecars: &[PathBuf], add: &[String], remove: &[String]) -> R<Vec<Before>> {
    let add: Vec<String> = add.iter().map(|k| stored_path(k)).filter(|k| !k.is_empty()).collect();
    let remove: Vec<String> = remove.iter().map(|k| stored_path(k)).collect();
    let mut out = Vec::new();
    for p in sidecars {
        let mut w = values(p)?;
        let old = w.keywords.clone();
        w.keywords.retain(|k| !remove.iter().any(|r| same(k, r)));
        for a in &add {
            if !w.keywords.iter().any(|k| same(k, a)) {
                w.keywords.push(a.clone());
            }
        }
        if w.keywords != old {
            let before = snapshot(p);
            w.keyword_time = Some(crate::now());
            w.has_keywords = true;
            xmp::write(p, &w)?;
            out.push(before);
        }
    }
    Ok(out)
}

/// Read what `scope` carries from the sidecar of a viewed photo (`image`: its view ID), texts it does not have from
/// the photo's own file (`file`, once read), as the Info panel shows them. Keywords travel as paths.
pub fn capture(sidecar: &Path, file: Option<&crate::meta_read::FileMeta>, image: i64, scope: &Scope) -> Clip {
    let mut clip = Clip { source: image, scope: scope.clone(), ..Clip::default() };
    let text = xmp::read_limited(sidecar).ok();
    for &id in &scope.fields {
        let own = text_fields::Own::from_stored(text.as_deref().and_then(|t| xmp::stored_text(t, text_fields::xmp_name(id))));
        if let Some(v) = own.or_file(|| file.and_then(|m| m.text(id)).map(str::to_string)).filter(|v| !v.trim().is_empty()) {
            clip.texts.push((id, v.trim().to_string()));
        }
    }
    let w = values(sidecar).unwrap_or_default();
    if scope.keywords.is_some() && !w.keywords.is_empty() {
        clip.keyword_paths = w.keywords.clone();
    }
    clip.stars = (scope.stars && w.stars > 0).then_some(i64::from(w.stars));
    clip.label = (scope.label && w.label > 0).then_some(i64::from(w.label));
    clip
}

/// Write `clip` into these sidecars (empty values of the source were left out when copying: the target keeps its
/// own). Returns the sidecars changed, as they were.
pub fn paste(clip: &Clip, sidecars: &[PathBuf]) -> R<Vec<Before>> {
    let mode = clip.scope.keywords.unwrap_or(KeywordMode::Add);
    let mut out = Vec::new();
    for p in sidecars {
        let before = snapshot(p);
        let mut changed = false;
        let mut w = values(p)?;
        // "replace" with no keywords takes all away (a template)
        let none_left = clip.keywords.as_ref().is_some_and(|(ids, m)| ids.is_empty() && *m == KeywordMode::Replace);
        if !clip.keyword_paths.is_empty() || none_left {
            let old = w.keywords.clone();
            if mode == KeywordMode::Replace {
                w.keywords.clear();
            }
            for k in &clip.keyword_paths {
                if !w.keywords.iter().any(|x| same(x, k)) {
                    w.keywords.push(k.clone());
                }
            }
            if w.keywords != old {
                w.keyword_time = Some(crate::now());
                w.has_keywords = true;
                changed = true;
            }
        }
        let (stars, label) = (clip.stars.map_or(w.stars, |s| s.clamp(0, 5) as u8), clip.label.map_or(w.label, |l| l.clamp(0, 255) as u8));
        if (stars, label) != (w.stars, w.label) {
            (w.stars, w.label) = (stars, label);
            w.rating_time = Some(crate::now());
            w.has_rating = true;
            changed = true;
        }
        if changed {
            xmp::write(p, &w)?;
        }
        let old_text = xmp::read_limited(p).ok();
        let texts: Vec<(&str, Option<&str>)> = clip
            .texts
            .iter()
            .filter(|(id, v)| old_text.as_deref().and_then(|t| xmp::named_text(t, text_fields::xmp_name(*id))).as_deref() != Some(v.as_str()))
            .map(|(id, v): &(FieldId, String)| (text_fields::xmp_name(*id), Some(v.as_str())))
            // fields to empty: the mark that hides what the photo's own file says
            .chain(clip.cleared.iter().map(|id| text_fields::xmp_name(*id)).filter(|n| old_text.as_deref().and_then(|t| xmp::stored_text(t, n)).as_deref() != Some("")).map(|n| (n, Some(""))))
            .collect();
        if !texts.is_empty() {
            xmp::set_texts(p, &texts)?;
            changed = true;
        }
        if changed {
            out.push(before);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-viewed-meta-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn keywords_go_into_the_sidecar_and_back() {
        let d = dir("kw");
        let p = d.join("a.xmp");
        let before = change_keywords(std::slice::from_ref(&p), &["Orte > Italien > Rom".into(), "Hund".into()], &[]).unwrap();
        assert_eq!(keywords(&p), vec!["Hund".to_string(), "Orte › Italien › Rom".to_string()]);
        // nothing new: no change, no undo step
        assert!(change_keywords(std::slice::from_ref(&p), &["hund".into()], &[]).unwrap().is_empty());
        let second = change_keywords(std::slice::from_ref(&p), &[], &["Orte › Italien › Rom".into()]).unwrap();
        assert_eq!(keywords(&p), vec!["Hund".to_string()]);
        restore(&second).unwrap();
        assert_eq!(keywords(&p).len(), 2);
        // the first change made the file: ⌘Z takes it away again
        restore(&before).unwrap();
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn metadata_copies_between_sidecars_and_skips_what_is_equal() {
        let d = dir("paste");
        let (a, b) = (d.join("a.xmp"), d.join("b.xmp"));
        change_keywords(std::slice::from_ref(&a), &["Tiere|Libelle".into()], &[]).unwrap();
        xmp::set_texts(&a, &[(text_fields::xmp_name(FieldId::Title), Some("Libelle am Teich"))]).unwrap();
        let mut w = values(&a).unwrap();
        w.stars = 4;
        w.label = 2;
        xmp::write(&a, &w).unwrap();
        change_keywords(std::slice::from_ref(&b), &["Wasser".into()], &[]).unwrap();
        let scope = Scope { fields: vec![FieldId::Title], keywords: Some(KeywordMode::Add), stars: true, label: true };
        let clip = capture(&a, None, -5, &scope);
        assert_eq!(clip.keyword_paths, vec!["Tiere|Libelle".to_string()]);
        assert_eq!((clip.stars, clip.label), (Some(4), Some(2)));
        let before = paste(&clip, std::slice::from_ref(&b)).unwrap();
        assert_eq!(keywords(&b), vec!["Tiere › Libelle".to_string(), "Wasser".to_string()]);
        let t = xmp::read_limited(&b).unwrap();
        assert_eq!(xmp::named_text(&t, text_fields::xmp_name(FieldId::Title)).as_deref(), Some("Libelle am Teich"));
        assert_eq!(values(&b).unwrap().stars, 4);
        // a second paste changes nothing
        assert!(paste(&clip, std::slice::from_ref(&b)).unwrap().is_empty());
        restore(&before).unwrap();
        assert_eq!(keywords(&b), vec!["Wasser".to_string()]);
        assert_eq!(values(&b).unwrap().stars, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Single fields between viewed photos: only the chosen ones, a text only the file has included; ⌘Z puts the
    /// sidecar back.
    #[test]
    fn single_fields_between_viewed_photos() {
        use crate::metadata_copy::{Choice, Draft, Item, Part};
        let d = dir("single");
        let (a, b) = (d.join("a.xmp"), d.join("b.xmp"));
        change_keywords(std::slice::from_ref(&a), &["Tiere|Libelle".into(), "Teich".into()], &[]).unwrap();
        xmp::set_texts(&a, &[(text_fields::xmp_name(FieldId::City), Some("Rom")), (text_fields::xmp_name(FieldId::Title), Some("Libelle"))]).unwrap();
        let mut w = values(&a).unwrap();
        (w.stars, w.label) = (4, 2);
        xmp::write(&a, &w).unwrap();
        let file = crate::meta_read::FileMeta { texts: vec![(FieldId::Title, "older".into()), (FieldId::Country, "Italien".into())], ..Default::default() };
        let mut draft = Draft::new(capture(&a, Some(&file), -5, &Scope::everything()), Choice::of([], KeywordMode::Add));
        assert_eq!((draft.source().text(FieldId::Title), draft.source().text(FieldId::Country)), (Some("Libelle"), Some("Italien")));
        draft.toggle(Item::Text(FieldId::Country));
        draft.toggle(Item::Label);
        draft.toggle_keyword("Teich");
        assert_eq!(draft.count(Part::Keywords), (1, 2));
        xmp::set_texts(&b, &[(text_fields::xmp_name(FieldId::City), Some("Paris"))]).unwrap();
        let text_before = xmp::read_limited(&b).unwrap();
        let before = paste(&draft.clip(), std::slice::from_ref(&b)).unwrap();
        let got = capture(&b, None, -6, &Scope::everything());
        assert_eq!((got.text(FieldId::Country), got.text(FieldId::City), got.text(FieldId::Title)), (Some("Italien"), Some("Paris"), None));
        assert_eq!((got.stars, got.label, got.keyword_paths), (None, Some(2), vec!["Teich".to_string()]));
        restore(&before).unwrap();
        assert_eq!(xmp::read_limited(&b).unwrap(), text_before);
        let _ = std::fs::remove_dir_all(&d);
    }
}
