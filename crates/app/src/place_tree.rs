//! The place columns of the library filters: "Ort" as a tree country › region › city › sublocation
//! ([`super::facet_tree`]; fold state: setting `placeTreeOpen`), and country, region and city as flat columns. The
//! location of a photo and what counts as the same name come from [`library::geo`], which the search uses too.
//!
//! - A level that is not given is left out of the tree (country › city); a location without a country lies below
//!   "Land nicht angegeben"; the same city name in two countries or regions stays two entries.
//! - Shown is the most frequent spelling of a name; if several are equally frequent, one that is not all capitals,
//!   then the first in character order.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use eframe::egui;
use library::geo::{self, Geo};

use super::facet_tree::{ArrowTips, OpenSet, TreeRow};
use super::{Facets, NO_VALUE, PLACE_COL, PLACE_LEVEL_COLS};

static OPEN: OpenSet<String> = OpenSet::new("placeTreeOpen");

/// Between the key and the name of a remembered place value (`Facets::remember`).
const NAME_MARK: char = '\u{1}';

/// The tree and the keys of the flat columns (names and counts are in [`Facets`] like those of every column).
#[derive(Default, Debug, PartialEq)]
pub struct Places {
    /// per tree value: itself and its parents from the top
    chains: Vec<Vec<u32>>,
    /// per tree value: its keys from the country down (`None` = not given)
    paths: Vec<geo::Path>,
    /// per tree value: its path as written in the settings
    ids: Vec<String>,
    /// tree values whose name occurs more than once: shown with their path where they stand alone
    ambiguous: HashSet<u32>,
    /// per flat column (country, region, city) the key of each value
    keys: [Vec<String>; PLACE_LEVEL_COLS.len()],
}

/// Written form of a path in the settings: the keys joined by " > ", "?" for a level not given.
fn written(path: &geo::Path) -> String {
    path.iter().map(|k| k.as_deref().unwrap_or(geo::MISSING)).collect::<Vec<_>>().join(" > ")
}

impl Places {
    pub(super) fn chain(&self, v: u32) -> Vec<u32> {
        self.chains.get(v as usize).cloned().unwrap_or_else(|| vec![v])
    }

    /// The entries a photo with the tree value `v` counts for.
    pub(super) fn list(&self, v: u32) -> &[u32] {
        if v == NO_VALUE { &[NO_VALUE] } else { &self.chains[v as usize] }
    }

    fn level(&self, v: u32) -> usize {
        self.paths[v as usize].len() - 1
    }

    /// The country is not given (the entry "Land nicht angegeben").
    fn no_country(&self, v: u32) -> bool {
        self.paths.get(v as usize).is_some_and(|p| p.len() == 1 && p[0].is_none())
    }
}

/// Collects the places while the rows are looked at (`library_facets_build.rs`).
#[derive(Default)]
pub struct Collector {
    /// location (by address: the photos of a place share one) → index in `seen`
    index: HashMap<usize, usize>,
    /// each location, its photos, its value in the tree and in the flat columns
    seen: Vec<(Arc<Geo>, usize, [u32; 1 + PLACE_LEVEL_COLS.len()])>,
    nodes: HashMap<geo::Path, u32>,
    flat: [HashMap<String, u32>; PLACE_LEVEL_COLS.len()],
    places: Places,
}

impl Collector {
    /// Values of a photo: the tree, then the flat columns.
    pub fn add(&mut self, g: Option<&Arc<Geo>>) -> [u32; 1 + PLACE_LEVEL_COLS.len()] {
        let Some(g) = g else { return [NO_VALUE; 1 + PLACE_LEVEL_COLS.len()] };
        let at = Arc::as_ptr(g) as usize;
        if let Some(&i) = self.index.get(&at) {
            self.seen[i].1 += 1;
            return self.seen[i].2;
        }
        let mut values = [NO_VALUE; 1 + PLACE_LEVEL_COLS.len()];
        values[0] = self.node(g);
        for (level, dict) in self.flat.iter_mut().enumerate() {
            if let Some(k) = g.key_at(level) {
                let keys = &mut self.places.keys[level];
                values[1 + level] = *dict.entry(k.to_string()).or_insert_with(|| {
                    keys.push(k.to_string());
                    keys.len() as u32 - 1
                });
            }
        }
        self.index.insert(at, self.seen.len());
        self.seen.push((g.clone(), 1, values));
        values
    }

    /// The deepest tree value of a location; its parents are made with it.
    fn node(&mut self, g: &Geo) -> u32 {
        let mut path: geo::Path = Vec::new();
        let mut chain: Vec<u32> = Vec::new();
        for level in 0..geo::LEVELS {
            path.push(g.key_at(level).map(str::to_string));
            // a level not given has no entry, except the country, below which everything hangs
            if level != geo::COUNTRY && path[level].is_none() {
                continue;
            }
            let v = match self.nodes.get(&path) {
                Some(&v) => v,
                None => {
                    let v = self.places.paths.len() as u32;
                    chain.push(v);
                    self.places.chains.push(chain.clone());
                    chain.pop();
                    self.places.paths.push(path.clone());
                    self.nodes.insert(path.clone(), v);
                    v
                }
            };
            chain.push(v);
        }
        chain[chain.len() - 1]
    }

    /// The finished places; fills in the names of their columns.
    pub fn finish(&mut self, names: &mut [Vec<String>; super::N]) -> Places {
        // spellings per level and key with their photos
        let mut spellings: [HashMap<&str, BTreeMap<&str, usize>>; geo::LEVELS] = Default::default();
        for (g, n, _) in &self.seen {
            for (level, p) in g.parts.iter().enumerate() {
                if let Some(p) = p {
                    *spellings[level].entry(&p.key).or_default().entry(&p.text).or_default() += n;
                }
            }
        }
        let labels = spellings.map(|keys| keys.into_iter().map(|(k, texts)| (k, spelling(&texts))).collect::<HashMap<&str, String>>());
        let label = |level: usize, key: &str| labels[level].get(key).cloned().unwrap_or_default();
        for (level, col) in PLACE_LEVEL_COLS.into_iter().enumerate() {
            names[col] = self.places.keys[level].iter().map(|k| label(level, k)).collect();
        }
        names[PLACE_COL] = self.places.paths.iter().map(|p| p.last().and_then(|k| k.as_deref()).map_or_else(String::new, |k| label(p.len() - 1, k))).collect();
        self.places.ids = self.places.paths.iter().map(written).collect();
        let mut same: HashMap<String, Vec<u32>> = HashMap::new();
        for (v, n) in names[PLACE_COL].iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            same.entry(geo::key(n)).or_default().push(v as u32);
        }
        self.places.ambiguous = same.into_values().filter(|v| v.len() > 1).flatten().collect();
        std::mem::take(&mut self.places)
    }
}

/// The spelling shown for a name: the most frequent; equally frequent ones: not all capitals, then the first in order.
fn spelling(texts: &BTreeMap<&str, usize>) -> String {
    let capitals = |t: &str| t.chars().any(char::is_uppercase) && !t.chars().any(char::is_lowercase);
    texts.iter().min_by_key(|(t, n)| (std::cmp::Reverse(**n), capitals(t), **t)).map_or_else(String::new, |(t, _)| t.to_string())
}

/// Index of a flat place column in [`Places::keys`].
fn flat(k: usize) -> Option<usize> {
    PLACE_LEVEL_COLS.iter().position(|c| *c == k)
}

/// Is `k` one of the place columns?
pub(super) fn is_place_col(k: usize) -> bool {
    k == PLACE_COL || flat(k).is_some()
}

/// The name in a remembered value.
pub(super) fn remembered_name(n: &str) -> &str {
    n.split_once(NAME_MARK).map_or(n, |(_, name)| name)
}

/// The key in a remembered value.
pub(super) fn remembered_key(n: &str) -> &str {
    n.split_once(NAME_MARK).map_or(n, |(key, _)| key)
}

impl Facets {
    /// A remembered place no photo has, as an entry of its column (`Facets::choose_absent`).
    pub(super) fn add_absent_place(&mut self, k: usize, text: &str) {
        let (key, name) = (remembered_key(text).to_string(), remembered_name(text).to_string());
        self.names[k].push(name);
        match flat(k) {
            Some(i) => self.places.keys[i].push(key),
            None => {
                self.places.chains.push(vec![self.places.paths.len() as u32]);
                self.places.paths.push(key.split(" > ").map(|p| (p != geo::MISSING).then(|| p.to_string())).collect());
                self.places.ids.push(key);
            }
        }
    }

    /// Name of an entry of the tree.
    pub(super) fn place_name(&self, v: u32) -> String {
        if self.places.no_country(v) { crate::tr("Land nicht angegeben").to_string() } else { self.names[PLACE_COL].get(v as usize).cloned().unwrap_or_default() }
    }

    /// "Frankreich › Paris".
    fn place_path(&self, v: u32) -> String {
        self.places.chain(v).into_iter().map(|x| self.place_name(x)).collect::<Vec<_>>().join(library::keywords::SHOWN_SEPARATOR)
    }

    /// Name of an entry where it stands without its parents (the filter button).
    pub(super) fn place_name_alone(&self, v: u32) -> String {
        if self.places.ambiguous.contains(&v) { self.place_path(v) } else { self.place_name(v) }
    }

    /// The selected value of a place column for [`Facets::remember`]: by its keys, the shown spelling may change.
    pub(super) fn remember_place(&self, k: usize, v: u32) -> Option<String> {
        let (key, name) = match flat(k) {
            Some(i) => (self.places.keys[i].get(v as usize)?.clone(), self.names[k].get(v as usize)?.clone()),
            None => (self.places.ids.get(v as usize)?.clone(), self.place_name_alone(v)),
        };
        Some(format!("{key}{NAME_MARK}{name}"))
    }

    /// The value of a remembered text; also a GPS name as remembered before 1.12.3 ("Paris, Île-de-France, France")
    /// and a name or path as shown.
    pub(super) fn find_place(&self, k: usize, text: &str) -> Option<u32> {
        let key = text.split_once(NAME_MARK).map_or(text, |(key, _)| key);
        let found = match flat(k) {
            Some(i) => {
                let typed = if i == geo::COUNTRY { geo::country_key(key) } else { geo::key(key) };
                self.places.keys[i].iter().position(|x| *x == key || *x == typed)
            }
            None => self.places.ids.iter().position(|id| id == key).or_else(|| {
                let old = geo::key(key);
                (0..self.places.paths.len()).find(|&v| gps_name(&self.places.paths[v]) == old || self.place_path(v as u32) == key || self.place_name(v as u32) == key)
            }),
        };
        found.map(|v| v as u32)
    }

    /// A selected place as a search rule that finds the same photos.
    pub(super) fn place_rule(&self, k: usize, v: u32) -> Result<String, String> {
        if let Some(level) = flat(k) {
            return rule_name(level, &self.places.keys[level][v as usize], &self.names[k][v as usize]).map(|n| format!("{}:=\"{n}\"", ["country", "region", "city"][level]));
        }
        let path = &self.places.paths[v as usize];
        // a country alone: the field a user would type
        if let ([Some(key)], Some(name)) = (path.as_slice(), self.names[k].get(v as usize)) {
            return rule_name(geo::COUNTRY, key, name).map(|n| format!("country:=\"{n}\""));
        }
        let chain = self.places.chain(v);
        let name_at = |level: usize| chain.iter().find(|x| self.places.level(**x) == level).map(|x| self.names[k][*x as usize].as_str()).unwrap_or_default();
        let parts: Vec<String> = path.iter().enumerate().map(|(level, key)| key.as_ref().map_or(Ok(geo::MISSING.to_string()), |key| rule_name(level, key, name_at(level)))).collect::<Result<_, _>>()?;
        Ok(format!("place:=\"{}\"", parts.join(" > ")))
    }

    /// The column "Ort". Returns: selection changed.
    pub(super) fn place_list(&mut self, ui: &mut egui::Ui, w: f32) -> bool {
        // test aid (screenshots): GRAINEO_PLACE_SEARCH fills the column search once
        static TEST_SEARCH: std::sync::Once = std::sync::Once::new();
        TEST_SEARCH.call_once(|| {
            if let Ok(t) = std::env::var("GRAINEO_PLACE_SEARCH") {
                self.search[PLACE_COL] = t;
            }
        });
        // (taken out while the column draws: it borrows the filters)
        let ids = std::mem::take(&mut self.places.ids);
        let tip_of = |f: &Self, r: &TreeRow| if r.depth > 0 && f.places.ambiguous.contains(&r.value) { f.place_path(r.value) } else { String::new() };
        let tips = ArrowTips { open: crate::tr("Aufklappen (⌥-Klick: mit allem darunter)"), close: crate::tr("Zuklappen (⌥-Klick: mit allem darunter)") };
        let (selected, fold) = self.tree_column(ui, PLACE_COL, w, &|v| ids.get(v as usize).is_some_and(|id| OPEN.is_open(id)), &tip_of, tips, None);
        self.places.ids = ids;
        let fold: Vec<String> = fold.into_iter().filter_map(|v| self.places.ids.get(v as usize).cloned()).collect();
        if let Some(first) = fold.first() {
            OPEN.set(&fold, !OPEN.is_open(first));
        }
        selected
    }
}

/// How a name stands in a rule: as shown, if that means the same place; a country known only by the code of its photos
/// ("Schottland" with GB) by its code. `Err`: it cannot be written.
fn rule_name(level: usize, key: &str, name: &str) -> Result<String, String> {
    let same = if level == geo::COUNTRY { geo::country_key(name) == key } else { geo::key(name) == key };
    let name = if same { name } else { key };
    if !geo::writable(name) {
        return Err(crate::trf!("„{a}“ enthält ein Sonderzeichen und lässt sich nicht als Regel sichern", a = name));
    }
    Ok(name.to_string())
}

/// The name of a GPS place ([`library::places::Place::display`]) for a path down to the city, as [`geo::key`].
fn gps_name(path: &geo::Path) -> String {
    if path.len() != geo::CITY + 1 {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    for (level, k) in path.iter().enumerate().rev() {
        let Some(k) = k else { continue };
        let name = if level == geo::COUNTRY { library::countries::name_of(k).map_or_else(|| k.clone(), geo::key) } else { k.clone() };
        if !parts.contains(&name) {
            parts.push(name);
        }
    }
    parts.join(", ")
}

#[cfg(test)]
#[path = "place_tree_tests.rs"]
mod tests;
