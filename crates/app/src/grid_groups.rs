//! Groups of the library grid: the one key every sort order puts on its photos, and the runs it forms.
//!
//! The grid cuts its (already sorted) list into runs of equal key: one divider row each in the grid
//! ([`crate::grid_rows`]), one mark each on the jump bar ([`crate::grid_jump_bar`]). Because a group is a run of the
//! list as sorted, groups and order always agree; this module never sorts.
//!
//! | sort order | key | text |
//! |---|---|---|
//! | capture time | month | "März 2024", without date last |
//! | name | initial letter (`A`–`Z`, `0–9`, `#`), or, when most names share one initial (camera files), prefix and block of the number | "IMG_0000–0999" |
//! | stars | 0–5 | "★★★★★", "ohne Sterne" |
//! | aesthetic | band of the column "Ästhetik" | "90–100", "ohne Wert" |
//! | text field | the value (case and accents ignored) | the value, without value "—" |
//!
//! Name mode: letters, unless more than [`PREFIX_SHARE`] of the names begin with the same letter. Then the key is the
//! name without extension split into prefix and trailing number (`DP2M5418` → `DP2M` + 5418); numbers are cut into
//! blocks of 1000 (more than [`BIG_LIST`] photos) or 100. Names without a trailing number keep their letter group.
//! The list is sorted by the whole lower-case name, so a block is a run when the numbers have the same length
//! (`IMG_0999` before `IMG_1000`); numbers of different length simply make more, shorter runs.
//!
//! Cost: one pass over the list, O(n); the caller keeps the result for the generation of the list.

use crate::library_filter::{aesthetic_band, AESTHETIC_BANDS};

/// More than this share of the names with the same initial letter: prefix mode.
pub const PREFIX_SHARE: f32 = 0.6;
/// More photos than this: blocks of 1000 numbers (else 100).
pub const BIG_LIST: usize = 2000;
/// More groups than this with text keys: the jump bar marks only the first of each initial letter.
pub const COARSE_ABOVE: usize = 40;

/// What the photos of a group have in common.
#[derive(Clone, Debug)]
pub enum GroupKey {
    /// month of the capture time as written (`None`: without date)
    Month(Option<(i32, u8)>),
    /// a name from the data: equal when `fold` is equal, shown as `label` (the first photo's)
    Text { fold: String, label: String },
    Stars(u8),
    /// band of [`AESTHETIC_BANDS`] (`None`: without value)
    Band(Option<usize>),
    /// text field without a value
    Empty,
    /// a chapter of the own sequence of a collection (`id` `None`: the photos before the first chapter, number 0);
    /// equal when the ID is equal (a rename does not make a new group)
    Chapter { id: Option<i64>, number: u32, title: String },
    /// the photos set aside, the last group of the own sequence
    Aside,
}

impl PartialEq for GroupKey {
    fn eq(&self, other: &GroupKey) -> bool {
        match (self, other) {
            (GroupKey::Month(a), GroupKey::Month(b)) => a == b,
            (GroupKey::Text { fold: a, .. }, GroupKey::Text { fold: b, .. }) => a == b,
            (GroupKey::Stars(a), GroupKey::Stars(b)) => a == b,
            (GroupKey::Band(a), GroupKey::Band(b)) => a == b,
            (GroupKey::Empty, GroupKey::Empty) => true,
            (GroupKey::Chapter { id: a, .. }, GroupKey::Chapter { id: b, .. }) => a == b,
            (GroupKey::Aside, GroupKey::Aside) => true,
            _ => false,
        }
    }
}

impl GroupKey {
    /// Month of a capture time `YYYY-MM-…` (as stored, local time of the camera).
    pub fn month_of(capture: Option<&str>) -> GroupKey {
        GroupKey::Month(month_of(capture))
    }

    /// Keys with the same class belong to one "major" mark (year, initial letter): only the first of a class is long.
    fn class(&self) -> (u8, i64) {
        match self {
            GroupKey::Month(Some((y, _))) => (0, *y as i64),
            GroupKey::Month(None) => (0, i64::MIN),
            GroupKey::Text { label, .. } => (1, label.chars().next().map_or(0, |c| c.to_uppercase().next().unwrap_or(c) as i64)),
            GroupKey::Stars(n) => (2, *n as i64),
            GroupKey::Band(b) => (3, b.map_or(-1, |b| b as i64)),
            GroupKey::Empty => (4, 0),
            GroupKey::Chapter { number, .. } => (5, *number as i64),
            GroupKey::Aside => (6, 0),
        }
    }

    /// Short text written on the lane beside a major mark: two-digit year, initial letter, number of stars, lowest
    /// rank of a band; "–" for "without".
    pub fn lane_text(&self) -> String {
        match self {
            GroupKey::Month(Some((y, _))) => format!("{:02}", y % 100),
            GroupKey::Text { label, .. } => label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "–".into()),
            GroupKey::Stars(n) if *n > 0 => n.to_string(),
            GroupKey::Band(Some(b)) => AESTHETIC_BANDS[*b].1.to_string(),
            GroupKey::Chapter { number, .. } if *number > 0 => number.to_string(),
            _ => "–".into(),
        }
    }

    /// Name of a chapter standing alone (title slide of the slideshow): its title, "Kapitel 3" without one; `None` for
    /// any other group.
    pub fn chapter_title(&self) -> Option<String> {
        match self {
            GroupKey::Chapter { id: None, .. } => None,
            GroupKey::Chapter { title, .. } if !title.trim().is_empty() => Some(title.trim().to_string()),
            GroupKey::Chapter { .. } => Some(self.text(false)),
            _ => None,
        }
    }

    /// Text of the divider and the card; `short` (narrow grid) shortens months ("Mär 24") and star rows.
    pub fn text(&self, short: bool) -> String {
        match self {
            GroupKey::Month(Some((y, m))) => {
                let name = crate::library_ui::month_name(&format!("{y:04}-{m:02}"));
                if short {
                    format!("{} {:02}", name.chars().take(3).collect::<String>(), y % 100)
                } else {
                    format!("{name} {y}")
                }
            }
            GroupKey::Month(None) => crate::tr("Ohne Datum").to_string(),
            GroupKey::Text { label, .. } => label.clone(),
            GroupKey::Stars(0) => crate::tr("ohne Sterne").to_string(),
            GroupKey::Stars(n) if short => format!("★{n}"),
            GroupKey::Stars(n) => "★".repeat(*n as usize),
            GroupKey::Band(Some(b)) => AESTHETIC_BANDS[*b].0.to_string(),
            GroupKey::Band(None) => crate::tr("ohne Wert").to_string(),
            GroupKey::Empty => "—".to_string(),
            GroupKey::Chapter { id: None, .. } => crate::tr("Ohne Kapitel").to_string(),
            GroupKey::Chapter { number, title, .. } if title.trim().is_empty() => crate::trf!("Kapitel {a}", a = number),
            GroupKey::Chapter { number, title, .. } => format!("{number} · {}", title.trim()),
            GroupKey::Aside => crate::tr("Beiseite").to_string(),
        }
    }
}

/// Month of a capture time `YYYY-MM-…` (as stored, local time of the camera): (year, month 1–12).
pub fn month_of(capture: Option<&str>) -> Option<(i32, u8)> {
    let c = capture?;
    let y: i32 = c.get(..4)?.parse().ok()?;
    let m: u8 = c.get(5..7)?.parse().ok()?;
    (c.as_bytes().get(4) == Some(&b'-') && (1..=12).contains(&m) && y > 0).then_some((y, m))
}

/// A run of photos with the same key in the order of the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub key: GroupKey,
    pub first: usize,
    pub count: usize,
    /// first of its class (year, initial letter …): a long mark, never thinned out
    pub major: bool,
}

/// The groups of a list and how the jump bar shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grouping {
    pub groups: Vec<Group>,
    /// many text groups: the bar marks only the major ones (the dividers in the grid stay one per group)
    pub coarse: bool,
}

/// Runs of equal keys in list order.
pub fn build_groups(keys: impl IntoIterator<Item = GroupKey>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for (pos, k) in keys.into_iter().enumerate() {
        match out.last_mut() {
            Some(g) if g.key == k => g.count += 1,
            _ => {
                let major = out.last().is_none_or(|p| p.key.class() != k.class());
                out.push(Group { key: k, first: pos, count: 1, major });
            }
        }
    }
    out
}

/// Groups of a list with the bar's presentation.
pub fn grouping(keys: impl IntoIterator<Item = GroupKey>) -> Grouping {
    let groups = build_groups(keys);
    let coarse = groups.len() > COARSE_ABOVE && groups.iter().all(|g| matches!(g.key, GroupKey::Text { .. } | GroupKey::Empty));
    Grouping { groups, coarse }
}

/// Group of a list position.
pub fn group_at(groups: &[Group], pos: usize) -> Option<usize> {
    let i = groups.partition_point(|g| g.first <= pos).checked_sub(1)?;
    (pos < groups[i].first + groups[i].count).then_some(i)
}

pub fn star_key(stars: u8) -> GroupKey {
    GroupKey::Stars(stars.min(5))
}

/// Band of the column "Ästhetik" for a rank.
pub fn band_key(rank: Option<u8>) -> GroupKey {
    GroupKey::Band(rank.map(aesthetic_band))
}

/// Key of a text field value; no value or only blanks: [`GroupKey::Empty`].
pub fn value_key(folded: &str, text: &str) -> GroupKey {
    if text.trim().is_empty() {
        GroupKey::Empty
    } else {
        GroupKey::Text { fold: folded.to_string(), label: text.trim().to_string() }
    }
}

/// Initial of a name for the letter mode: `A`–`Z` (other letters as they are, accents folded), `0–9`, `#`.
fn initial_key(name: &str) -> GroupKey {
    let first = library::search::fold_text(name.trim_start()).chars().next();
    match first {
        Some(c) if c.is_alphabetic() => {
            let up: String = c.to_uppercase().collect();
            GroupKey::Text { fold: format!("L:{up}"), label: up }
        }
        Some(c) if c.is_numeric() => GroupKey::Text { fold: "0-9".into(), label: "0–9".into() },
        _ => GroupKey::Text { fold: "#".into(), label: "#".into() },
    }
}

/// Name without extension (at most five characters after the last dot) split into prefix and trailing number
/// (`None` without trailing digits or beyond 18 digits).
fn split_number(name: &str) -> Option<(&str, u64, usize)> {
    let stem = match name.rsplit_once('.') {
        Some((s, ext)) if !s.is_empty() && ext.len() <= 5 => s,
        _ => name,
    };
    let digits = stem.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 18 {
        return None;
    }
    let (prefix, num) = stem.split_at(stem.len() - digits);
    Some((prefix, num.parse().ok()?, digits))
}

/// Do most names begin with the same letter (camera files)? Then the prefix mode applies.
fn prefix_mode(names: &[&str]) -> bool {
    if names.is_empty() {
        return false;
    }
    let mut counts: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    for n in names {
        let c = library::search::fold_text(n.trim_start()).chars().next().unwrap_or('#');
        *counts.entry(c).or_default() += 1;
    }
    counts.values().copied().max().unwrap_or(0) as f32 > PREFIX_SHARE * names.len() as f32
}

/// Keys of a list of file names (in list order): letters, or prefix and number block for camera files.
pub fn name_keys(names: &[&str]) -> Vec<GroupKey> {
    if !prefix_mode(names) {
        return names.iter().map(|n| initial_key(n)).collect();
    }
    let block: u64 = if names.len() > BIG_LIST { 1000 } else { 100 };
    names
        .iter()
        .map(|n| match split_number(n) {
            Some((prefix, num, width)) => {
                let lo = num / block * block;
                let hi = lo + block - 1;
                GroupKey::Text { fold: format!("P:{}:{lo}", library::search::fold_text(prefix)), label: format!("{prefix}{lo:0width$}–{hi:0width$}") }
            }
            None => initial_key(n),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(keys: &[GroupKey]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for k in keys {
            let t = k.text(false);
            if out.last() != Some(&t) {
                out.push(t);
            }
        }
        out
    }

    #[test]
    fn months_from_capture_times() {
        assert_eq!(month_of(Some("2024-03-01T00:00:00")), Some((2024, 3)));
        assert_eq!(month_of(Some("2023-12-31T23:59:59")), Some((2023, 12)));
        assert_eq!(month_of(Some("2024-13-01")), None);
        assert_eq!(month_of(Some("garbage")), None);
        assert_eq!(month_of(None), None);
    }

    #[test]
    fn runs_and_majors() {
        assert!(build_groups(Vec::new()).is_empty());
        let m = |s| GroupKey::month_of(Some(s));
        let g = build_groups(vec![m("2024-02-01"), m("2024-02-03"), m("2024-01-31"), m("2023-12-31"), m("2023-12-01"), GroupKey::Month(None), GroupKey::Month(None)]);
        assert_eq!(g.len(), 4);
        assert_eq!((g[0].first, g[0].count), (0, 2));
        assert_eq!(g.iter().map(|g| g.major).collect::<Vec<_>>(), vec![true, false, true, true], "first of a year, the undated group");
        assert_eq!(group_at(&g, 6), Some(3));
        assert_eq!(group_at(&g, 2), Some(1));
        assert_eq!(group_at(&g, 7), None);
        assert_eq!(build_groups(vec![m("2024-05-05"); 50]).len(), 1);
    }

    #[test]
    fn letters_digits_and_the_rest() {
        let names = ["Anna_001.jpg", "anton.jpg", "Bern_12.jpg", "Älg.jpg", "Zoe.png", "7th.jpg", "123.jpg", "_x.jpg", "Éclair.jpg"];
        let keys = name_keys(&names);
        let t: Vec<String> = keys.iter().map(|k| k.text(false)).collect();
        assert_eq!(t, ["A", "A", "B", "A", "Z", "0–9", "0–9", "#", "E"], "umlauts and accents folded: Älg under A, Éclair under E");
        // groups of a sorted list: runs
        let sorted = ["a1.jpg", "Ab.jpg", "b.jpg", "c.jpg", "d.jpg", "Ä.jpg"];
        assert_eq!(labels(&name_keys(&sorted)), ["A", "B", "C", "D", "A"]);
        assert_eq!(name_keys(&[]).len(), 0);
    }

    #[test]
    fn camera_files_group_by_prefix_and_block() {
        let mut names: Vec<String> = (1..=30).map(|i| format!("IMG_{i:04}.CR3")).collect();
        names.extend((990..=1010).map(|i| format!("IMG_{i:04}.CR3")));
        names.extend((5418..=5420).map(|i| format!("DP2M{i}.X3F")));
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let keys = name_keys(&refs);
        assert!(prefix_mode(&refs));
        let l = labels(&keys);
        assert!(l.contains(&"IMG_0000–0099".to_string()), "{l:?}");
        assert!(l.contains(&"IMG_0900–0999".to_string()) && l.contains(&"IMG_1000–1099".to_string()), "{l:?}");
        assert!(l.contains(&"DP2M5400–5499".to_string()), "{l:?}");
        // all in one block: one group
        assert_eq!(build_groups(keys[..30].to_vec()).len(), 1);
        // a big list: blocks of 1000
        let big: Vec<String> = (0..2500).map(|i| format!("IMG_{i:04}.jpg")).collect();
        let br: Vec<&str> = big.iter().map(String::as_str).collect();
        assert_eq!(labels(&name_keys(&br)), ["IMG_0000–0999", "IMG_1000–1999", "IMG_2000–2999"]);
        // no number: the letter group
        let mixed = ["IMG_0001.jpg", "IMG_0002.jpg", "IMG_0003.jpg", "IMG_0004.jpg", "Zebra.jpg"];
        assert_eq!(labels(&name_keys(&mixed)), ["IMG_0000–0099", "Z"]);
        // varied initials: letters, not prefixes
        assert!(!prefix_mode(&["a1", "b2", "c3", "a4"]));
    }

    #[test]
    fn trailing_numbers() {
        assert_eq!(split_number("R3009621.DNG"), Some(("R", 3009621, 7)));
        assert_eq!(split_number("DP2M5418.X3F"), Some(("DP2M", 5418, 4)));
        assert_eq!(split_number("IMG_0001"), Some(("IMG_", 1, 4)));
        assert_eq!(split_number("Anna.jpg"), None);
        assert_eq!(split_number("2023 Urlaub.jpg"), None);
        assert_eq!(split_number("x123456789012345678901.jpg"), None, "too long for a number");
    }

    #[test]
    fn stars_and_bands() {
        let g = build_groups([5u8, 5, 3, 0, 0].map(star_key));
        assert_eq!(g.iter().map(|g| g.key.text(false)).collect::<Vec<_>>(), ["★★★★★", "★★★", "ohne Sterne"]);
        assert!(g.iter().all(|g| g.major));
        assert_eq!(star_key(9), GroupKey::Stars(5));
        let b = build_groups([Some(95), Some(91), Some(80), Some(10), None].map(band_key));
        assert_eq!(b.iter().map(|g| g.key.text(false)).collect::<Vec<_>>(), ["90–100", "75–89", "0–49", "ohne Wert"]);
        assert_eq!(b[0].key.lane_text(), "90");
        assert_eq!(b[3].key.lane_text(), "–");
    }

    #[test]
    fn text_values_with_empty_ones_last() {
        let v = |s: &str| value_key(&library::search::fold_text(s), s);
        let g = build_groups(vec![v("Bern"), v("bern"), v("Basel"), v("Zürich"), v("  "), GroupKey::Empty]);
        assert_eq!(g.len(), 4, "Bern and bern are one group (case ignored), blanks are no value");
        assert_eq!(g[0].count, 2);
        assert_eq!(g[0].key.text(false), "Bern", "the first photo's spelling");
        assert_eq!(g[3].key.text(false), "—");
        assert_eq!(g.iter().map(|g| g.major).collect::<Vec<_>>(), vec![true, false, true, true], "Bern and Basel share the B");
    }

    #[test]
    fn many_values_make_a_coarse_bar() {
        let keys: Vec<GroupKey> = (0..100).map(|i| value_key(&format!("v{i:03}"), &format!("{}{i:03}", (b'A' + (i / 10) as u8) as char))).collect();
        let g = grouping(keys);
        assert_eq!(g.groups.len(), 100);
        assert!(g.coarse);
        assert_eq!(g.groups.iter().filter(|g| g.major).count(), 10);
        let few = grouping((0..5).map(|i| value_key(&format!("v{i}"), &format!("V{i}"))));
        assert!(!few.coarse);
        // months are never coarse
        assert!(!grouping((0..100).map(|i| GroupKey::Month(Some((2000 + i / 12, (i % 12 + 1) as u8))))).coarse);
    }

    /// 60 000 and 100 000 names: one pass, a fraction of a second.
    #[test]
    fn large_lists_are_fast() {
        for n in [60_000usize, 100_000] {
            let names: Vec<String> = (0..n).map(|i| format!("IMG_{:05}.CR3", i)).collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let t0 = sysdirs::clock::Instant::now();
            let g = grouping(name_keys(&refs));
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            eprintln!("jump bar groups: {n} names -> {} groups in {ms:.1} ms", g.groups.len());
            assert_eq!(g.groups.len(), n / 1000);
            assert!(ms < 1000.0, "{ms} ms");
        }
    }
}
