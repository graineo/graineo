//! Which aesthetic value counts for a photo: one scorer, or the scorers together ("mindestens einer", "alle"). The one
//! rule shared by the column filter, the sort order, the tile value and the search fields `aesthetic.<choice>:`.
//!
//! - [`PhotoRanks`]: the ranks 0–100 of one photo per scorer, plus the combined values; built from
//!   [`super::disagreement::AllRanks`] (the ranks of all scorers in the library).
//! - "mindestens einer" (`any`): the highest rank of the scorers that have a value (some scorer thinks it is good).
//! - "alle" (`all`): the lowest rank of the scorers that have values in the library at all; a photo missing a value of
//!   one of them has none (all must agree; a scorer never run in this library does not count).
//! - [`cmp_values`]: order by value, photos without a value at the end in both directions.

use std::cmp::Ordering;

use super::{ScorerKind, KINDS};

/// One scorer, or the scorers together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    Scorer(ScorerKind),
    /// the highest rank of the scorers with a value
    Any,
    /// the lowest rank; every scorer that has values in the library must have one for the photo
    All,
}

/// All choices in the order of the menus.
pub const CHOICES: [Choice; 5] = [Choice::Scorer(ScorerKind::Personal), Choice::Scorer(ScorerKind::Improved), Choice::Scorer(ScorerKind::Topiq), Choice::Any, Choice::All];

impl Choice {
    /// Stable key (search field suffix, test aids): `personal`, `improved`, `topiq`, `any`, `all`.
    pub fn key(self) -> &'static str {
        match self {
            Choice::Scorer(k) => k.key(),
            Choice::Any => "any",
            Choice::All => "all",
        }
    }

    pub fn from_key(k: &str) -> Option<Choice> {
        CHOICES.into_iter().find(|c| c.key() == k)
    }

    /// Short name (German; translated where displayed).
    pub fn title(self) -> &'static str {
        match self {
            Choice::Scorer(k) => k.title(),
            Choice::Any => "mindestens einer",
            Choice::All => "alle",
        }
    }

    /// The choice of a search field (`aesthetic.personal` …; `None`: not an aesthetic field of a choice).
    pub fn of_search_field(id: &str) -> Option<Choice> {
        match id {
            "aesthetic.personal" => Some(Choice::Scorer(ScorerKind::Personal)),
            "aesthetic.general" => Some(Choice::Scorer(ScorerKind::Improved)),
            "aesthetic.topiq" => Some(Choice::Scorer(ScorerKind::Topiq)),
            "aesthetic.any" => Some(Choice::Any),
            "aesthetic.all" => Some(Choice::All),
            _ => None,
        }
    }
}

/// The ranks of one photo: per scorer (order of [`KINDS`]) and combined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhotoRanks {
    by: [Option<u8>; 3],
    any: Option<u8>,
    all: Option<u8>,
}

impl PhotoRanks {
    /// From the ranks per scorer (order of [`KINDS`]) and which scorers have values in the library at all.
    pub fn new(by: [Option<u8>; 3], active: [bool; 3]) -> PhotoRanks {
        let any = by.iter().flatten().copied().max();
        let mut all: Option<u8> = None;
        let mut complete = active.iter().any(|a| *a);
        for (r, a) in by.iter().zip(active) {
            match (r, a) {
                (Some(v), _) => all = Some(all.map_or(*v, |m| m.min(*v))),
                (None, true) => complete = false,
                (None, false) => {}
            }
        }
        PhotoRanks { by, any, all: all.filter(|_| complete) }
    }

    /// The value for a choice (`None`: no value).
    pub fn get(&self, c: Choice) -> Option<u8> {
        match c {
            Choice::Scorer(k) => KINDS.iter().position(|x| *x == k).and_then(|i| self.by[i]),
            Choice::Any => self.any,
            Choice::All => self.all,
        }
    }
}

/// Order of two values: higher first (`descending`) or lower first; no value always at the end.
pub fn cmp_values(a: Option<u8>, b: Option<u8>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) if descending => y.cmp(&x),
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Choice = Choice::Scorer(ScorerKind::Personal);
    const G: Choice = Choice::Scorer(ScorerKind::Improved);
    const T: Choice = Choice::Scorer(ScorerKind::Topiq);

    #[test]
    fn single_scorers() {
        let r = PhotoRanks::new([Some(80), None, Some(20)], [true, true, true]);
        assert_eq!((r.get(P), r.get(G), r.get(T)), (Some(80), None, Some(20)));
    }

    #[test]
    fn any_is_the_highest_value_there() {
        assert_eq!(PhotoRanks::new([Some(80), None, Some(20)], [true, true, true]).get(Choice::Any), Some(80));
        assert_eq!(PhotoRanks::new([None, Some(5), None], [true, true, false]).get(Choice::Any), Some(5));
        assert_eq!(PhotoRanks::new([None, None, None], [true, true, true]).get(Choice::Any), None);
    }

    #[test]
    fn all_needs_every_active_scorer() {
        // TOPIQ never ran in this library: two values are enough
        assert_eq!(PhotoRanks::new([Some(80), Some(60), None], [true, true, false]).get(Choice::All), Some(60));
        // general ran, but not for this photo: no value
        assert_eq!(PhotoRanks::new([Some(80), None, None], [true, true, false]).get(Choice::All), None);
        // only one scorer in the library: its value
        assert_eq!(PhotoRanks::new([Some(70), None, None], [true, false, false]).get(Choice::All), Some(70));
        // nothing scored anywhere
        assert_eq!(PhotoRanks::new([None, None, None], [false, false, false]).get(Choice::All), None);
    }

    #[test]
    fn ordering_keeps_missing_values_last() {
        let mut v = vec![Some(10), None, Some(90), Some(50), None];
        v.sort_by(|a, b| cmp_values(*a, *b, true));
        assert_eq!(v, vec![Some(90), Some(50), Some(10), None, None]);
        v.sort_by(|a, b| cmp_values(*a, *b, false));
        assert_eq!(v, vec![Some(10), Some(50), Some(90), None, None]);
    }

    #[test]
    fn keys_round_trip() {
        for c in CHOICES {
            assert_eq!(Choice::from_key(c.key()), Some(c));
        }
        assert_eq!(Choice::of_search_field("aesthetic.general"), Some(G));
        assert_eq!(Choice::of_search_field("aesthetic"), None);
    }
}
