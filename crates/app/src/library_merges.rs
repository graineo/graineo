//! What is merged of what: every merged photo of the library with its frames, and from each frame to the merged photos
//! made of it. The one owner of this for menus, badges, the Info panel and the lists of the merge area. Read with every
//! load of the library ([`super::library_load`]) and again after a recipe changed; asked while drawing it only looks up.

use super::*;
use crate::merge_kind::Kind;
use library::merge::STATUS_VIRTUAL;

/// One merged photo.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Merge {
    pub file: i64,
    pub image: i64,
    pub kind: Kind,
    /// as the grid names it
    pub name: String,
    /// library files of its frames, in the order of the recipe
    pub sources: Vec<i64>,
    /// frames that are gone or whose file is missing
    pub missing: usize,
    pub folder: i64,
    /// time of the photo (`YYYY-MM-DDThh:mm:ss`)
    pub capture: Option<String>,
}

impl Merge {
    /// The name without what only says its kind: "IMG_1-Focus-2" is "IMG_1 · 2".
    pub fn title(&self) -> String {
        title(&self.name)
    }

    pub fn frames(&self) -> usize {
        self.sources.len()
    }
}

pub(crate) fn title(name: &str) -> String {
    let Some(plain) = library::merge::plain_stem(name) else { return name.to_string() };
    match name[plain.len()..].rsplit_once('-') {
        Some((_, n)) if n.bytes().all(|b| b.is_ascii_digit()) => format!("{plain} · {n}"),
        _ => plain.to_string(),
    }
}

/// All of them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Merges {
    list: Vec<Merge>,
    by_image: HashMap<i64, usize>,
    /// frame (file) → the merged photos it is part of
    of_frame: HashMap<i64, Vec<usize>>,
    /// changes with every reading
    pub version: u64,
}

impl Merges {
    pub(super) fn read(db: &Db, rows: &[Row]) -> Result<Merges, String> {
        let recipes = library::merge::all_sources(&db.conn)?;
        if recipes.is_empty() {
            return Ok(Merges::default());
        }
        let wanted: HashSet<i64> = recipes.iter().flat_map(|(file, _, s)| s.iter().map(|s| s.file).chain([*file])).collect();
        // (the original stands for its virtual copies)
        let rows: HashMap<i64, &Row> = rows.iter().filter(|z| z.copy.is_none() && wanted.contains(&z.file)).map(|z| (z.file, z)).collect();
        let mut out = Merges::default();
        for (file, kind, sources) in recipes {
            let (Some(z), Some(kind)) = (rows.get(&file).filter(|z| z.status as i64 == STATUS_VIRTUAL), Kind::from_key(&kind)) else { continue };
            let frames: Vec<Option<&Row>> = sources.iter().map(|s| rows.get(&s.file).copied().filter(|r| is_source(s, r))).collect();
            let k = out.list.len();
            for f in frames.iter().flatten() {
                let list = out.of_frame.entry(f.file).or_default();
                if !list.contains(&k) {
                    list.push(k);
                }
            }
            out.by_image.insert(z.image, k);
            out.list.push(Merge {
                file,
                image: z.image,
                kind,
                name: library::merge::shown_name(&z.name, z.status as i64),
                sources: sources.iter().map(|s| s.file).collect(),
                missing: frames.iter().filter(|f| f.is_none_or(|r| r.status == 1)).count(),
                folder: z.folder,
                capture: z.capture.clone(),
            });
        }
        Ok(out)
    }

    #[cfg(test)]
    pub(crate) fn of(list: Vec<Merge>) -> Merges {
        Merges { by_image: list.iter().enumerate().map(|(k, m)| (m.image, k)).collect(), list, ..Default::default() }
    }

    pub fn all(&self) -> &[Merge] {
        &self.list
    }

    pub fn get(&self, image: i64) -> Option<&Merge> {
        self.by_image.get(&image).map(|&k| &self.list[k])
    }

    /// The merged photos the library file `file` is a frame of.
    pub fn of_file(&self, file: i64) -> impl Iterator<Item = &Merge> {
        self.of_frame.get(&file).into_iter().flatten().map(|&k| &self.list[k])
    }
}

/// Is the library row still the photo the recipe means (`library::merge::source_row`)? Its file id may belong to
/// another photo by now.
fn is_source(s: &library::merge::Source, z: &Row) -> bool {
    let name = Path::new(&s.path).file_name().map(|n| library::nfc(&n.to_string_lossy()).to_lowercase());
    name.is_some_and(|n| n == library::nfc(&z.name).to_lowercase()) || z.size.is_some() && z.mtime.is_some() && z.size == s.size && z.mtime == s.mtime
}

impl LibraryView {
    /// A load brought them (`read`: [`LibraryView::merges_read`] when it began).
    pub(super) fn merges_loaded(&mut self, merges: Merges, read: u64) {
        self.set_merges(merges);
        if read != self.merges_read {
            // (a recipe changed while it ran: it may have read the old one)
            self.read_merges();
        }
    }

    fn set_merges(&mut self, merges: Merges) {
        let version = self.merges.version + 1;
        self.merges = Merges { version, ..merges };
    }

    /// A recipe got other frames: read them again.
    pub(super) fn read_merges(&mut self) {
        self.merges_read += 1;
        let (read, rows) = (self.merges_read, self.rows.clone());
        self.in_background(
            move |db| Merges::read(db, &rows),
            move |b, _, r| {
                if let Some(m) = r.ok().filter(|_| read == b.merges_read) {
                    b.set_merges(m);
                }
            },
        );
    }

    /// The merged photos this photo is a frame of (a camera JPEG counts as its RAW).
    pub(crate) fn merges_of(&self, image: i64) -> Vec<&Merge> {
        let Some(z) = self.index.get(&image).map(|&i| &self.rows[i]) else { return Vec::new() };
        let raw = || z.jpeg_for.and_then(|r| self.index.get(&r)).map(|&i| self.rows[i].file);
        let own: Vec<&Merge> = self.merges.of_file(z.file).collect();
        if own.is_empty() { raw().map(|f| self.merges.of_file(f).collect()).unwrap_or_default() } else { own }
    }

    /// The file that stands for the photo `z` in the merged photo `image`.
    pub(super) fn frame_file(&self, image: i64, z: &Row) -> i64 {
        let raw = z.jpeg_for.and_then(|r| self.index.get(&r)).map(|&i| self.rows[i].file);
        let holds = |f: &i64| self.merges.get(image).is_some_and(|m| m.sources.contains(f));
        [Some(z.file), raw].into_iter().flatten().find(holds).unwrap_or(z.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_say_the_kind_nowhere() {
        assert_eq!(title("IMG_1-Focus"), "IMG_1");
        assert_eq!(title("IMG_1-HDR-2"), "IMG_1 · 2");
        assert_eq!(title("IMG-HDR-12-Focus"), "IMG-HDR-12");
        assert_eq!(title("IMG_1"), "IMG_1");
    }
}
