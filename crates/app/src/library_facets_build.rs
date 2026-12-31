//! Building the column filters ([`Facets::build`]) from the rows of the library, the keywords and their assignments.
//!
//! The build is a [`Builder`] that works in steps within a time budget ([`Builder::step`]): a thread builds it in one
//! go ([`Builder::finish`]), the browser's interface (no threads) takes a few milliseconds of each frame
//! (`library_facets_job.rs`). One algorithm for both, so both give the same filters.
//!
//! The values of the text columns are looked up by their text (a string is made only for the first row carrying a
//! value), the small number columns (year, month, day, weekday, time of day, stars …) by their number in a table; the
//! keyword list of a row comes from the chain of each assigned keyword (the term and its parents), computed once per
//! keyword instead of walking the parents per assignment. The result is the same as before (`library_facets_bench.rs`
//! compares it with the earlier algorithm). [`inputs_fingerprint`] tells whether a rebuild would give the same
//! filters at all.

use super::*;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use sysdirs::clock::Instant;

/// Time per phase of a build (ms), for the log.
#[derive(Clone, Copy, Debug, Default)]
pub struct BuildTimes {
    /// value per row and column
    pub rows: f64,
    /// keyword and person lists per row (with the parents)
    pub keywords: f64,
    /// number lists (aperture, focal length, ISO, shutter speed)
    pub numbers: f64,
}

/// The descriptive texts of the photos for the columns [`TEXT_COLS`]: per column the value of each image.
#[derive(Default)]
pub struct Texts {
    pub values: [HashMap<i64, String>; TEXT_COLS.len()],
    /// `library::text_fields::generation` before they were read
    pub generation: u64,
}

impl Texts {
    /// Read from the library (never from the photos).
    pub fn read(db: &library::db::Db) -> Texts {
        let generation = library::text_fields::generation();
        let values = TEXT_FIELDS.map(|f| library::text_fields::sort_keys(&db.conn, f).unwrap_or_default().into_iter().map(|(image, v)| (image, v.text().to_string())).collect());
        Texts { values, generation }
    }

    /// Fingerprint of the values (they are not among the [`inputs_fingerprint`]).
    pub fn fingerprint(&self, rows: &[Row]) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for z in rows {
            for v in &self.values {
                v.get(&z.image).hash(&mut h);
            }
        }
        h.finish() | 1
    }
}

/// Rows handled between two looks at the clock.
const CHUNK: usize = 256;

/// Index of a value in a column with few possible values (`slot` = the value as a number): the name is made only
/// for the first row carrying it.
fn small_value(table: &mut [u32], slot: usize, names: &mut Vec<String>, name: impl FnOnce() -> String) -> u32 {
    let i = &mut table[slot];
    if *i == NO_VALUE {
        *i = names.len() as u32;
        names.push(name());
    }
    *i
}

/// Index of a text value (the name is copied once per distinct value).
fn text_value(dict: &mut HashMap<String, u32>, s: &str, names: &mut Vec<String>) -> u32 {
    if let Some(&i) = dict.get(s) {
        return i;
    }
    let i = names.len() as u32;
    names.push(s.to_string());
    dict.insert(s.to_string(), i);
    i
}

/// Where a [`Builder`] stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// the value of each row and column (`next` = next row)
    Rows,
    /// keyword index, chains, hierarchy
    KeywordSetup,
    /// keyword and person lists per row (`next` = next row)
    KeywordRows,
    /// the number list of column `next` (0 aperture … 3 shutter speed)
    Numbers,
    Done,
}

/// The tables of the text and small number columns while the rows are looked at.
struct Dicts {
    cameras: HashMap<String, u32>,
    lenses: HashMap<String, u32>,
    formats: HashMap<String, u32>,
    texts: [HashMap<String, u32>; TEXT_COLS.len()],
    places: place_tree::Collector,
    years: HashMap<u16, u32>,
    months: [u32; 13],
    days: [u32; 32],
    weekdays: [u32; 8],
    times_of_day: [u32; 4],
    qualities: [u32; crate::library_filter::AESTHETIC_BANDS.len()],
    labels: [u32; 6],
    stars: [u32; 256],
    /// the camera column shows display names: one label per distinct stored text
    camera_labels: HashMap<String, String>,
}

/// A build of the column filters in steps ([`Self::step`]); the result is [`Facets`] without a selection.
pub struct Builder {
    rows: Arc<Vec<Row>>,
    keywords: Vec<Keyword>,
    assignments: HashMap<i64, Vec<i64>>,
    texts: Option<Texts>,
    phase: Phase,
    next: usize,
    times: BuildTimes,
    names: [Vec<String>; N],
    dicts: Dicts,
    values: Vec<[u32; N]>,
    keyword_index: HashMap<i64, u32>,
    person_index: HashMap<i64, u32>,
    kw_ids: Vec<(i64, bool)>,
    chains: HashMap<i64, Vec<u32>>,
    kw_parent: Vec<Option<u32>>,
    kw_direct: Vec<usize>,
    kw_ambiguous: HashSet<u32>,
    places: place_tree::Places,
    kw: Vec<Vec<u32>>,
    persons: Vec<Vec<u32>>,
    bands: [Vec<Band>; 4],
    band_rows: Vec<[u32; 4]>,
}

impl Builder {
    pub fn new(rows: Arc<Vec<Row>>, keywords: Vec<Keyword>, assignments: HashMap<i64, Vec<i64>>) -> Self {
        let n = rows.len();
        let dicts = Dicts {
            cameras: HashMap::new(),
            lenses: HashMap::new(),
            formats: HashMap::new(),
            texts: Default::default(),
            places: Default::default(),
            years: HashMap::new(),
            months: [NO_VALUE; 13],
            days: [NO_VALUE; 32],
            weekdays: [NO_VALUE; 8],
            times_of_day: [NO_VALUE; 4],
            qualities: [NO_VALUE; crate::library_filter::AESTHETIC_BANDS.len()],
            labels: [NO_VALUE; 6],
            stars: [NO_VALUE; 256],
            camera_labels: HashMap::new(),
        };
        Self {
            band_rows: vec![[NO_VALUE; 4]; n],
            values: Vec::with_capacity(n),
            rows,
            keywords,
            assignments,
            texts: None,
            phase: Phase::Rows,
            next: 0,
            times: BuildTimes::default(),
            names: Default::default(),
            dicts,
            keyword_index: HashMap::new(),
            person_index: HashMap::new(),
            kw_ids: Vec::new(),
            chains: HashMap::new(),
            kw_parent: Vec::new(),
            kw_direct: Vec::new(),
            kw_ambiguous: HashSet::new(),
            places: Default::default(),
            kw: Vec::with_capacity(n),
            persons: Vec::with_capacity(n),
            bands: Default::default(),
        }
    }

    /// With the columns of the descriptive texts.
    pub fn with_texts(mut self, texts: Option<Texts>) -> Self {
        self.texts = texts;
        self
    }

    /// Work for about `budget` (at least one unit: some rows, or one phase); the result once everything is done.
    pub fn step(&mut self, budget: Duration) -> Option<(Facets, BuildTimes)> {
        let started = Instant::now();
        while self.phase != Phase::Done {
            let t = Instant::now();
            match self.phase {
                Phase::Rows => {
                    self.rows_chunk();
                    self.times.rows += ms_since(t);
                }
                Phase::KeywordSetup => {
                    self.keyword_setup();
                    self.times.keywords += ms_since(t);
                }
                Phase::KeywordRows => {
                    self.keyword_chunk();
                    self.times.keywords += ms_since(t);
                }
                Phase::Numbers => {
                    self.numbers_column();
                    self.times.numbers += ms_since(t);
                }
                Phase::Done => {}
            }
            if started.elapsed() >= budget {
                break;
            }
        }
        (self.phase == Phase::Done).then(|| self.take_result())
    }

    /// Build everything now.
    pub fn finish(mut self) -> (Facets, BuildTimes) {
        loop {
            if let Some(r) = self.step(Duration::MAX) {
                return r;
            }
        }
    }

    /// The value of the next [`CHUNK`] rows per column.
    fn rows_chunk(&mut self) {
        let rows = self.rows.clone();
        let end = (self.next + CHUNK).min(rows.len());
        let (names, d) = (&mut self.names, &mut self.dicts);
        for z in &rows[self.next..end] {
            let mut w = [NO_VALUE; N];
            if let Some(k) = z.camera.as_deref() {
                if !d.camera_labels.contains_key(k) {
                    d.camera_labels.insert(k.to_string(), raw::camera_label(k));
                }
                w[0] = text_value(&mut d.cameras, &d.camera_labels[k], &mut names[0]);
            }
            if let Some(o) = &z.lens {
                w[1] = text_value(&mut d.lenses, o, &mut names[1]);
            }
            let [tree, levels @ ..] = d.places.add(z.geo.as_ref());
            w[PLACE_COL] = tree;
            for (col, v) in PLACE_LEVEL_COLS.into_iter().zip(levels) {
                w[col] = v;
            }
            if let Some(j) = z.year() {
                let next = names[2].len() as u32;
                w[2] = *d.years.entry(j).or_insert_with(|| {
                    names[2].push(j.to_string());
                    next
                });
            }
            if let Some(month) = z.month().filter(|m| (1..=12).contains(m)) {
                w[9] = small_value(&mut d.months, month as usize, &mut names[9], || format!("{month:02}"));
            }
            if let Some(day) = z.day() {
                w[10] = small_value(&mut d.days, day as usize, &mut names[10], || format!("{day:02}"));
            }
            // Weekday (1 Monday … 7 Sunday) and time of day (0 night … 3 evening)
            if let Some(wd) = library::search::weekday_of(z) {
                w[WEEKDAY_COL] = small_value(&mut d.weekdays, wd as usize, &mut names[WEEKDAY_COL], || wd.to_string());
            }
            if let Some(h) = library::search::hour_of(z) {
                let part = library::search_fields::time_of_day(h);
                w[TIME_COL] = small_value(&mut d.times_of_day, part as usize, &mut names[TIME_COL], || part.to_string());
            }
            if let Some(r) = z.aesthetic {
                let b = crate::library_filter::aesthetic_band(r);
                w[4] = small_value(&mut d.qualities, b, &mut names[4], || crate::library_filter::AESTHETIC_BANDS[b].0.to_string());
            }
            w[5] = text_value(&mut d.formats, z.format.as_str(), &mut names[5]);
            let label = z.label as usize % 6;
            w[6] = small_value(&mut d.labels, label, &mut names[6], || library::label_names::search_key(label as u8).to_string());
            for (i, col) in TEXT_COLS.into_iter().enumerate() {
                let Some(t) = self.texts.as_ref().map(|t| &t.values[i]) else { break };
                // the camera JPEG of a pair carries the texts of its RAW too, as with the keywords
                if let Some(v) = t.get(&z.image).or_else(|| t.get(&z.jpeg_for?)) {
                    w[col] = text_value(&mut d.texts[i], v, &mut names[col]);
                }
            }
            let s = z.stars;
            w[7] = small_value(&mut d.stars, s as usize, &mut names[7], || if s == 0 { "ohne".into() } else { "★".repeat(s as usize) });
            self.values.push(w);
        }
        self.next = end;
        if end == rows.len() {
            self.places = d.places.finish(names);
            self.phase = Phase::KeywordSetup;
            self.next = 0;
        }
    }

    /// Keyword and person index, the chain of every keyword and the hierarchy.
    fn keyword_setup(&mut self) {
        // People are in the "Person" column, not in the keyword column
        self.keyword_index = HashMap::with_capacity(self.keywords.len());
        for s in &self.keywords {
            let (index, k) = if s.person { (&mut self.person_index, PERSON_COL) } else { (&mut self.keyword_index, KEYWORD_COL) };
            index.insert(s.id, self.names[k].len() as u32);
            self.names[k].push(s.name.clone());
            if !s.person {
                self.kw_ids.push((s.id, s.parent.is_some()));
            }
        }
        // hierarchy: a parent term includes its children (a photo with "Rom" also counts for "Italien" and "Orte", once
        // each); the parents of a person (Lightroom "Personen › Christa") count as keywords as well. The chain of a
        // keyword (itself and its parents, as column values, at most 65 steps against cycles) is computed once.
        let parent_of: HashMap<i64, Option<i64>> = self.keywords.iter().map(|s| (s.id, s.parent)).collect();
        self.chains = HashMap::with_capacity(parent_of.len());
        for &id in parent_of.keys() {
            let mut chain: Vec<u32> = Vec::new();
            let mut cur = Some(id);
            let mut steps = 0;
            while let Some(k) = cur {
                if let Some(&i) = self.keyword_index.get(&k) {
                    if !chain.contains(&i) {
                        chain.push(i);
                    }
                }
                cur = parent_of.get(&k).copied().flatten();
                steps += 1;
                if steps > 64 {
                    break;
                }
            }
            self.chains.insert(id, chain);
        }
        self.kw_parent = self.keywords.iter().filter(|s| !s.person).map(|s| s.parent.and_then(|p| self.keyword_index.get(&p).copied())).collect();
        self.kw_direct = self.keywords.iter().filter(|s| !s.person).map(|s| s.count).collect();
        self.kw_ambiguous = {
            let mut seen: HashMap<String, Vec<u32>> = HashMap::new();
            for (i, n) in self.names[KEYWORD_COL].iter().enumerate() {
                seen.entry(n.trim().to_lowercase()).or_default().push(i as u32);
            }
            seen.into_values().filter(|v| v.len() > 1).flatten().collect()
        };
        self.phase = Phase::KeywordRows;
        self.next = 0;
    }

    /// The keyword and person lists of the next [`CHUNK`] rows.
    fn keyword_chunk(&mut self) {
        let end = (self.next + CHUNK).min(self.rows.len());
        for z in &self.rows[self.next..end] {
            // the camera JPEG of a pair carries the keywords of its RAW too (`library::pair_version`)
            let of = |image: i64| self.assignments.get(&image).map(Vec::as_slice).unwrap_or_default();
            let assigned = of(z.image).iter().chain(z.jpeg_for.map(of).unwrap_or_default());
            let mut list: Vec<u32> = Vec::new();
            let mut people: Vec<u32> = Vec::new();
            for id in assigned {
                if let Some(chain) = self.chains.get(id) {
                    for &i in chain {
                        if !list.contains(&i) {
                            list.push(i);
                        }
                    }
                }
                if let Some(&p) = self.person_index.get(id) {
                    people.push(p);
                }
            }
            self.kw.push(list);
            self.persons.push(people);
        }
        self.next = end;
        if end == self.rows.len() {
            self.phase = Phase::Numbers;
            self.next = 0;
        }
    }

    /// The number list of column `next`: only the values or groups that occur, ascending; "(none)" last.
    fn numbers_column(&mut self) {
        let k = self.next;
        // key per row once; only the distinct keys are sorted
        let row_keys: Vec<Option<i64>> = self.rows.iter().map(|z| range_value(z, k).filter(|v| v.is_finite() && *v > 0.0).map(|v| band_key(k, v))).collect();
        let mut keys: Vec<i64> = row_keys.iter().flatten().copied().collect();
        keys.sort_unstable();
        keys.dedup();
        keys.sort_by(|a, b| library::search::key_value(FIELDS[k], *a).total_cmp(&library::search::key_value(FIELDS[k], *b)));
        let index: HashMap<i64, u32> = keys.iter().enumerate().map(|(i, key)| (*key, i as u32)).collect();
        self.bands[k] = keys.iter().map(|key| band_of(k, *key)).collect();
        for (key, b) in row_keys.iter().zip(self.band_rows.iter_mut()) {
            if let Some(key) = key {
                b[k] = index[key];
            }
        }
        self.next += 1;
        if self.next == 4 {
            self.phase = Phase::Done;
        }
    }

    fn take_result(&mut self) -> (Facets, BuildTimes) {
        let facets = Facets {
            names: std::mem::take(&mut self.names),
            values: std::mem::take(&mut self.values),
            kw: std::mem::take(&mut self.kw),
            persons: std::mem::take(&mut self.persons),
            selection: Default::default(),
            numbers: Default::default(),
            bands: std::mem::take(&mut self.bands),
            band_rows: std::mem::take(&mut self.band_rows),
            band_selection: Default::default(),
            band_numbers: Default::default(),
            anchor: [None; N + 4],
            search: Default::default(),
            slots: load_slots(),
            usual_slots: None,
            shown: 0,
            texts: self.texts.as_ref().map(|t| t.generation),
            kw_ids: std::mem::take(&mut self.kw_ids),
            kw_parent: std::mem::take(&mut self.kw_parent),
            kw_direct: std::mem::take(&mut self.kw_direct),
            kw_ambiguous: std::mem::take(&mut self.kw_ambiguous),
            places: std::mem::take(&mut self.places),
            keyword_request: None,
            aesthetic_choice: None,
            aesthetic_offered: Vec::new(),
            aesthetic_request: None,
            fingerprint: 0,
        };
        (facets, self.times)
    }
}

impl Facets {
    /// [`Facets::build`] with the time of its phases.
    pub fn build_timed(rows: &[Row], keywords: &[Keyword], keywords_per_image: &HashMap<i64, Vec<i64>>) -> (Self, BuildTimes) {
        Builder::new(Arc::new(rows.to_vec()), keywords.to_vec(), keywords_per_image.clone()).finish()
    }
}

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Fingerprint of everything [`Facets::build`] reads: equal fingerprints give equal filters, so a library load that
/// changed nothing of it keeps the finished filters (a few milliseconds instead of a rebuild). Row order counts (the
/// filters address rows by position).
pub fn inputs_fingerprint(rows: &[Row], keywords: &[Keyword], keywords_per_image: &HashMap<i64, Vec<i64>>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rows.len().hash(&mut h);
    for z in rows {
        z.image.hash(&mut h);
        z.camera.hash(&mut h);
        z.lens.hash(&mut h);
        z.geo.as_ref().map(|g| g.hash).hash(&mut h);
        z.capture.hash(&mut h);
        z.format.hash(&mut h);
        (z.stars, z.label, z.aesthetic).hash(&mut h);
        for v in [z.aperture, z.focal, z.time] {
            v.map(f64::to_bits).hash(&mut h);
        }
        z.iso.hash(&mut h);
        keywords_per_image.get(&z.image).map(Vec::as_slice).unwrap_or_default().hash(&mut h);
    }
    keywords.len().hash(&mut h);
    for s in keywords {
        (s.id, &s.name, s.parent, s.count, s.person).hash(&mut h);
    }
    h.finish()
}
