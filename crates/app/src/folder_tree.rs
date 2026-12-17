//! FOLDERS as a real folder tree per volume (folder model, user's decisions F2/F3 of 02.12.2026).
//!
//! The per-root-folder trees built by `build_tree_with` are placed at their real place: one heading per volume
//! ("Macintosh HD", the NAS, an external drive), below it the compact tree from the common parents of the folders in the
//! library. Parents that are not in the library themselves are grey **group nodes** (no source of their own, they only
//! group and show the number of library photos below them). Chains of group nodes with a single child are drawn as one
//! row ("~/Pictures/2026 ▸ 2026-08-14"); the home folder is written as "~". A root folder lying inside another one
//! (Lightroom, never merged) hangs below it at its place instead of standing at the top as well.
//!
//! Submodule of `library_ui` (accesses its fields).

use super::*;

/// `Node::root` of a group node (its `path` is the absolute folder path, ending in '/').
pub(super) const GROUP: i64 = -1;

/// One heading of FOLDERS: a volume with the rows at its top.
#[derive(Clone, Debug, Default)]
pub(super) struct Volume {
    pub name: String,
    /// every root folder on it is unreachable (drive not connected)
    pub offline: bool,
    pub rows: Vec<usize>,
}

/// Name of the startup volume ("Macintosh HD"): the link in `/Volumes` pointing at `/`.
fn startup_volume() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        #[cfg(target_os = "macos")]
        for e in sysdirs::vfs::read_dir("/Volumes").into_iter().flatten().flatten() {
            if sysdirs::vfs::read_link(e.path()).is_ok_and(|t| t == Path::new("/")) {
                return e.file_name().to_string_lossy().into_owned();
            }
        }
        crate::tr("Startvolume").to_string()
    })
    .clone()
}

/// Volume of an absolute folder path: (heading, the path prefix of the volume, with '/' at the end).
pub(super) fn volume_of(path: &str) -> (String, String) {
    match library::relink::volume_root(Path::new(path)) {
        Some(v) => {
            let prefix = format!("{}/", library::slash_path(&v.to_string_lossy()).trim_end_matches('/'));
            let name = v.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| prefix.trim_end_matches('/').to_string());
            (name, prefix)
        }
        None => (startup_volume(), "/".to_string()),
    }
}

/// Home folder as an absolute path with '/' at the end (written "~" in the tree).
fn home() -> Option<String> {
    let h = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(format!("{}/", library::slash_path(&library::nfc(&h.to_string_lossy())).trim_end_matches('/')))
}

/// Tree of path components inside one volume.
#[derive(Default)]
struct Trie {
    /// the node of a root folder placed here
    node: Option<usize>,
    children: BTreeMap<String, Trie>,
}

impl LibraryView {
    /// Place the trees of the root folders (`tops`: node index and absolute path, every root folder not lying inside
    /// another one) per volume; group nodes for common parents, chains drawn as one row.
    pub(super) fn place_tops(&mut self, tops: &[(usize, String, bool)]) {
        self.volumes.clear();
        let mut by_volume: BTreeMap<(String, String), Vec<(usize, String, bool)>> = BTreeMap::new();
        for (i, path, offline) in tops {
            let (name, prefix) = volume_of(path);
            by_volume.entry((name, prefix)).or_default().push((*i, path.clone(), *offline));
        }
        let home = home();
        for ((name, prefix), list) in by_volume {
            let mut trie = Trie::default();
            for (i, path, _) in &list {
                let rel = path.strip_prefix(prefix.as_str()).unwrap_or(path.as_str());
                let mut t = &mut trie;
                for part in rel.split('/').filter(|p| !p.is_empty()) {
                    t = t.children.entry(part.to_string()).or_default();
                }
                t.node = Some(*i);
            }
            let offline = list.iter().all(|(_, _, o)| *o);
            // the chain down to the common parent of everything on this volume is not drawn ("ab dem obersten
            // gemeinsamen Elternordner"); below the home folder it is written from "~"
            let mut abs = prefix.clone();
            let mut t = trie;
            while t.node.is_none() && t.children.len() == 1 {
                let (part, child) = t.children.into_iter().next().expect("one child");
                abs = format!("{abs}{part}/");
                t = child;
            }
            let base = match home.as_deref() {
                Some(h) if abs == h => "~".to_string(),
                Some(h) if abs.starts_with(h) => format!("~/{}", abs[h.len()..].trim_end_matches('/')),
                _ => String::new(),
            };
            let mut rows = Vec::new();
            if t.node.is_some() {
                let own = abs.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
                rows.extend(self.emit(t, &abs, if base.is_empty() { own } else { base }, None));
            } else {
                for (part, child) in t.children {
                    let label = if base.is_empty() { part.clone() } else { format!("{base}/{part}") };
                    rows.extend(self.emit(child, &format!("{abs}{part}/"), label, home.as_deref()));
                }
            }
            self.volumes.push(Volume { name, offline, rows });
        }
        // the startup volume first, the others by name
        let first = startup_volume();
        self.volumes.sort_by_key(|v| (v.name != first, v.name.to_lowercase()));
    }

    /// Rows for trie node `t` at absolute path `abs` (ending in '/'), shown as `label` (the chain so far).
    fn emit(&mut self, t: Trie, abs: &str, label: String, home: Option<&str>) -> Vec<usize> {
        let label = if home == Some(abs) { "~".to_string() } else { label };
        if let Some(i) = t.node {
            // a root folder: its own name stays when the chain is just its path; a chain above it is written in front
            let own = self.nodes[i].name.clone();
            let chain = label.rsplit_once('/').map(|(c, _)| c.to_string());
            self.nodes[i].name = match chain {
                Some(c) if c == "~" => format!("~/{own}"),
                Some(c) if !c.is_empty() => format!("{c} ▸ {own}"),
                _ => own,
            };
            // root folders below it that were not nested by `nest_roots` (none expected): their rows hang below it
            for (part, child) in t.children {
                let rows = self.emit(child, &format!("{abs}{part}/"), part, home);
                self.nodes[i].children.extend(rows);
            }
            return vec![i];
        }
        // the home folder with several children: no row of its own, its children start with "~/"
        if label == "~" && t.children.len() > 1 {
            let mut rows = Vec::new();
            for (part, child) in t.children {
                rows.extend(self.emit(child, &format!("{abs}{part}/"), format!("~/{part}"), home));
            }
            return rows;
        }
        if t.children.len() == 1 {
            let (part, child) = t.children.into_iter().next().expect("one child");
            return self.emit(child, &format!("{abs}{part}/"), format!("{label}/{part}"), home);
        }
        // a group: common parent of several folders of the library, not in it itself
        let i = self.nodes.len();
        self.nodes.push(Node { root: GROUP, path: abs.to_string(), name: label, group: true, ..Default::default() });
        let mut kids = Vec::new();
        for (part, child) in t.children {
            kids.extend(self.emit(child, &format!("{abs}{part}/"), part, home));
        }
        self.nodes[i].count = kids.iter().map(|&k| self.nodes[k].count).sum();
        self.nodes[i].foreign = kids.iter().map(|&k| self.nodes[k].foreign).sum();
        self.nodes[i].children = kids;
        vec![i]
    }

    /// Parent links of every node (after the tree is complete).
    pub(super) fn link_parents(&mut self) {
        for k in &mut self.nodes {
            k.parent = None;
        }
        for i in 0..self.nodes.len() {
            for c in self.nodes[i].children.clone() {
                self.nodes[c].parent = Some(i);
            }
        }
    }

    /// Expand the tree down to folder `rel` of root folder `root`, select it and scroll there (after "+", "Ganzen
    /// Ordner hinzufügen", an import in place). Returns `false` when the tree does not hold it yet (it is tried again
    /// after the next rebuild, [`Self::reveal_pending`]).
    pub(super) fn reveal_folder(&mut self, root: i64, rel: &str) -> bool {
        let Some(i) = self.nodes.iter().position(|k| k.root == root && k.path == rel && !k.disk_only) else {
            self.pending_reveal = Some((root, rel.to_string()));
            return false;
        };
        let mut up = self.nodes[i].parent;
        while let Some(p) = up {
            self.open_folders.insert((self.nodes[p].root, self.nodes[p].path.clone()));
            up = self.nodes[p].parent;
        }
        if !self.nodes[i].children.is_empty() {
            self.open_folders.insert((root, rel.to_string()));
        }
        self.pending_reveal = None;
        self.set_source(Source::Folder(root, rel.to_string()));
        self.scroll_to_folder = Some((root, rel.to_string()));
        true
    }

    /// A reveal asked for before the tree held the folder (the library was still loading).
    pub(super) fn reveal_pending(&mut self) {
        if let Some((root, rel)) = self.pending_reveal.clone() {
            self.reveal_folder(root, &rel);
        }
    }

    /// Reveal the folder at absolute path `dir` (root folder and relative path looked up in the loaded library).
    pub(super) fn reveal_dir(&mut self, dir: &Path) -> bool {
        let key = library::path_key(&format!("{}/", library::slash_path(&library::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/')));
        let found = self
            .roots
            .iter()
            .filter_map(|r| key.strip_prefix(library::path_key(&r.path).as_str()).map(|_| (r.id, r.path.clone())))
            .max_by_key(|(_, p)| p.len())
            .map(|(id, p)| (id, library::slash_path(&library::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\']))).get(library::slash_path(&p).len()..).map(|s| if s.is_empty() { String::new() } else { format!("{}/", s.trim_end_matches('/')) }).unwrap_or_default()));
        match found {
            Some((root, rel)) => self.reveal_folder(root, &rel),
            None => false,
        }
    }

    /// FOLDERS: one heading per volume, its rows below.
    pub(super) fn folder_volumes(&mut self, ui: &mut egui::Ui) {
        let volumes = self.volumes.clone();
        for v in &volumes {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
            if ui.is_rect_visible(rect) {
                let text = if v.offline { crate::trf!("{name} · nicht verbunden", name = v.name) } else { v.name.clone() };
                lr::subheading_paint_ex(ui.painter(), rect.shrink2(egui::vec2(8.0, 0.0)), &text, lr::SUBHEAD_LABEL(), false);
            }
            for &k in &v.rows {
                self.folder_node(ui, k, 0, v.offline);
            }
        }
    }

    /// Context menu of a group node: show it, take it in as a whole (with the question of F10 when part of it is in).
    pub(super) fn group_menu(&mut self, ui: &mut egui::Ui, abs: &str) {
        let dir = PathBuf::from(abs.trim_end_matches('/'));
        if lr::menu_item(ui, crate::system::show_label(), "", true) {
            crate::system::show(dir.clone());
        }
        ui.separator();
        if lr::menu_item(ui, crate::tr("Ganzen Ordner hinzufügen …"), "", true) {
            self.ask_whole_folder(ui.ctx(), dir);
            ui.close();
        }
    }
}

/// A row name too wide for the panel, shortened in the middle at its '/' parts ("~/Pictures/…/2026-08-14"): the
/// start and the last part (the folder itself) stay; without room for that, "…/" + the last part, cut at its end.
/// `fits` tells whether a text fits. Text without '/' is cut at its end ("Sigma-Testbil…").
pub(super) fn elide_path(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_string();
    }
    let parts: Vec<&str> = text.split('/').collect();
    if parts.len() >= 3 {
        let n = parts.len();
        // the start ("~/Pictures") as context, then as many parts of the end as fit; with less room only "~"
        for front in [2, 1] {
            if front + 1 >= n {
                continue;
            }
            for back in (1..n - front).rev() {
                let s = format!("{}/…/{}", parts[..front].join("/"), parts[n - back..].join("/"));
                if fits(&s) {
                    return s;
                }
            }
        }
    }
    if parts.len() >= 2 {
        let s = format!("…/{}", parts[parts.len() - 1]);
        if fits(&s) {
            return s;
        }
        return cut_end(&s, &fits);
    }
    cut_end(text, &fits)
}

/// `text` cut at its end with "…" so that it fits (at least "…").
fn cut_end(text: &str, fits: &impl Fn(&str) -> bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    for n in (0..chars.len()).rev() {
        let s: String = chars[..n].iter().chain(std::iter::once(&'…')).collect();
        if fits(&s) {
            return s;
        }
    }
    "…".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_of_paths() {
        assert_eq!(volume_of("/Volumes/NAS/Fotos/").1, "/Volumes/NAS/");
        assert_eq!(volume_of("/Volumes/NAS/Fotos/").0, "NAS");
        assert_eq!(volume_of("/Users/x/Pictures/").1, "/");
    }

    #[test]
    fn long_chains_are_shortened_in_the_middle() {
        let fits = |n: usize| move |s: &str| s.chars().count() <= n;
        let t = "~/Pictures/2026/2026-08/2026-08-14";
        assert_eq!(elide_path(t, fits(40)), t);
        assert_eq!(elide_path(t, fits(31)), "~/Pictures/…/2026-08/2026-08-14");
        assert_eq!(elide_path(t, fits(30)), "~/Pictures/…/2026-08-14");
        assert_eq!(elide_path(t, fits(24)), "~/Pictures/…/2026-08-14");
        assert_eq!(elide_path(t, fits(14)), "~/…/2026-08-14");
        assert_eq!(elide_path(t, fits(12)), "…/2026-08-14");
        assert_eq!(elide_path(t, fits(8)), "…/2026-…");
        assert_eq!(elide_path("Sigma-Testbilder", fits(10)), "Sigma-Tes…");
        assert_eq!(elide_path("~/Downloads/a ▸ hdr-testreihen", fits(26)), "~/…/a ▸ hdr-testreihen");
    }
}
