//! Finding merged photos for the merge area: which of them lie in the place the user came from, and which the search of
//! the library names. The same search as in the grid ([`super::search_job`]), run over the merged photos only.

use super::*;

#[derive(Default)]
pub(crate) struct MergeSearch {
    job: search_job::SearchJob,
    /// the merged photos as rows, of this version of the library
    rows: Arc<Vec<Row>>,
    version: Option<(u64, u64)>,
    text: String,
    hits: Option<HashSet<i64>>,
    /// changes with every result
    pub stamp: u64,
    /// collections of the photo asked for last
    collections: Option<(i64, String)>,
}

impl LibraryView {
    /// The merged photos (images) of the source the library shows, whatever its filters, with its name; `None`: it is the
    /// whole library.
    pub(crate) fn merges_here(&self) -> Option<(String, HashSet<i64>)> {
        let list = self.merges.all();
        let of = |f: &dyn Fn(&library_merges::Merge) -> bool| list.iter().filter(|m| f(m)).map(|m| m.image).collect::<HashSet<i64>>();
        let row = |m: &library_merges::Merge| self.index.get(&m.image).map(|&i| &self.rows[i]);
        let images = match &self.source {
            Source::All | Source::Merged | Source::NotInCatalog | Source::Browse(_) => return None,
            Source::Folder(root, path) => {
                let folders: HashSet<i64> = self.folder.iter().filter(|o| o.root == *root && o.path.starts_with(path.as_str())).map(|o| o.id).collect();
                of(&|m| folders.contains(&m.folder))
            }
            Source::Collection(_) | Source::Quick | Source::Keyword(_) | Source::Smart(_) => {
                let ids = self.source_ids.as_ref()?;
                of(&|m| ids.contains(&m.image))
            }
            Source::Date(d) if d.is_empty() => of(&|m| m.capture.as_deref().is_none_or(|c| c.len() < 10)),
            Source::Date(d) => of(&|m| m.capture.as_deref().is_some_and(|c| c.starts_with(d.as_str()))),
            Source::Recent => of(&|m| self.last_run.is_some() && row(m).is_some_and(|z| z.run == self.last_run)),
            Source::Run(r) => of(&|m| row(m).is_some_and(|z| z.run == Some(*r))),
            _ => of(&|m| self.in_view(m.image)),
        };
        let name = self.source_name();
        // (the folder alone: its root stands in the library)
        let name = if matches!(self.source, Source::Folder(..)) { name.rsplit(" / ").next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string() } else { name };
        Some((name, images))
    }

    /// The merged photos `text` finds; `None`: nothing is searched for. While it is looked up, those of the last text.
    pub(crate) fn merge_hits(&mut self, ctx: &egui::Context, text: &str) -> Option<&HashSet<i64>> {
        let text = text.trim();
        let version = (self.merges.version, self.list_version);
        let s = &mut self.merge_search;
        if text.is_empty() {
            if !s.text.is_empty() {
                s.job.cancel();
                s.text.clear();
                s.hits = None;
                s.stamp += 1;
            }
            return None;
        }
        if s.version != Some(version) {
            s.rows = Arc::new(self.merges.all().iter().filter_map(|m| self.index.get(&m.image)).map(|&i| self.rows[i].clone()).collect());
            s.version = Some(version);
            s.text.clear();
        }
        if s.text != text {
            s.text = text.to_string();
            s.job.wish(text);
        }
        if let Some(done) = s.job.poll(ctx, &s.rows, &self.folder_paths, self.db.is_some()) {
            let m = done.matches.unwrap_or_default();
            s.hits = Some(s.rows.iter().zip(m).filter(|(_, hit)| *hit).map(|(z, _)| z.image).collect());
            s.stamp += 1;
        }
        s.hits.as_ref()
    }

    /// Changes with every result of [`Self::merge_hits`].
    pub(crate) fn merge_search_stamp(&self) -> u64 {
        self.merge_search.stamp
    }

    /// Is a search still running (its hits are those of the text before)?
    pub(crate) fn merge_search_busy(&self) -> bool {
        self.merge_search.job.busy()
    }

    /// Name of the folder a merged photo lies in.
    pub(crate) fn merge_folder(&self, folder: i64) -> String {
        let o = self.folder.iter().find(|o| o.id == folder);
        let name = o.and_then(|o| o.path.trim_end_matches('/').rsplit('/').next()).unwrap_or("");
        match o {
            Some(o) if name.is_empty() => self.roots.iter().find(|r| r.id == o.root).map(|r| r.name.clone()).unwrap_or_default(),
            _ => name.to_string(),
        }
    }

    /// The same for the photo `image`.
    pub(crate) fn merge_folder_of(&self, image: i64) -> String {
        self.index.get(&image).map(|&i| self.merge_folder(self.rows[i].folder)).unwrap_or_default()
    }

    /// Names of the collections the photo `image` is in; read beside the window, once per photo asked for.
    pub(crate) fn merge_collections(&mut self, image: i64) -> String {
        match &self.merge_search.collections {
            Some((i, names)) if *i == image => return names.clone(),
            _ => self.merge_search.collections = Some((image, String::new())),
        }
        self.in_background(
            move |db| db.collections_of(image).map_err(|e| e.to_string()),
            move |b, _, r| {
                if let (Some(c), Ok(names)) = (b.merge_search.collections.as_mut().filter(|c| c.0 == image), r) {
                    c.1 = names.join(", ");
                }
            },
        );
        String::new()
    }

    /// Collections a photo can be put into, as (number, name).
    pub(crate) fn collections_to_fill(&self) -> Vec<(i64, String)> {
        self.collections.iter().filter(|c| c.kind as i64 == library::manage::COLLECTION && !c.apple).map(|c| (c.id, c.name.clone())).collect()
    }

    pub(crate) fn put_into_collection(&mut self, id: i64, image: i64) {
        self.drop_on_collection(id, vec![image]);
        self.merge_search.collections = None;
    }
}
