//! "Uneinig": where the scorers disagree. The one owner of the per-scorer ranks side by side and of their spread.
//!
//! Raw values of the scorers are not comparable (1–10, logits); their ranks 0–100 ([`Ranks`]) are. The spread of a
//! photo is the highest minus the lowest rank of the scorers that have a value for it, only where at least two do.
//! These photos are the ones a person should decide on (and their stars teach the personal scorer the most).

use super::store::Ranks;
use super::{ScorerKind, KINDS};
use crate::db::Db;

/// The ranks of all scorers (in the order of [`KINDS`]).
#[derive(Clone, Debug, Default)]
pub struct AllRanks {
    ranks: Vec<(ScorerKind, Ranks)>,
}

impl AllRanks {
    pub fn load(db: &Db) -> AllRanks {
        AllRanks { ranks: KINDS.iter().map(|k| (*k, Ranks::load(db, &k.scorer_id(db)))).collect() }
    }

    pub fn from_ranks(ranks: Vec<(ScorerKind, Ranks)>) -> AllRanks {
        AllRanks { ranks }
    }

    /// Does any scorer have a value in the library?
    pub fn any(&self) -> bool {
        self.ranks.iter().any(|(_, r)| !r.is_empty())
    }

    /// Per scorer: kind, rank and raw value of this file (`None`: no value).
    pub fn of(&self, file: i64) -> Vec<(ScorerKind, Option<u8>, Option<f32>)> {
        self.ranks.iter().map(|(k, r)| (*k, r.get(file), r.raw(file))).collect()
    }

    /// The ranks of this file per scorer and combined ([`super::choice`]).
    pub fn photo(&self, file: i64) -> super::choice::PhotoRanks {
        let mut by = [None; 3];
        let mut active = [false; 3];
        for (k, r) in &self.ranks {
            if let Some(i) = KINDS.iter().position(|x| x == k) {
                by[i] = r.get(file);
                active[i] = !r.is_empty();
            }
        }
        super::choice::PhotoRanks::new(by, active)
    }

    /// Spread of the ranks of this file (`None`: fewer than two scorers have a value).
    pub fn spread(&self, file: i64) -> Option<u8> {
        spread(self.ranks.iter().map(|(_, r)| r.get(file)))
    }
}

/// Highest minus lowest of the values that are there; `None` with fewer than two.
pub fn spread(ranks: impl IntoIterator<Item = Option<u8>>) -> Option<u8> {
    let v: Vec<u8> = ranks.into_iter().flatten().collect();
    if v.len() < 2 {
        return None;
    }
    Some(v.iter().max()? - v.iter().min()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn spread_needs_two() {
        assert_eq!(spread([Some(80), None, None]), None);
        assert_eq!(spread([Some(80), None, Some(20)]), Some(60));
        assert_eq!(spread([Some(10), Some(50), Some(30)]), Some(40));
        assert_eq!(spread([None, None, None]), None);
    }

    #[test]
    fn all_ranks_side_by_side() {
        let r = |s: &str, v: &[(i64, f32)]| Ranks::from_raw(s, v.iter().copied().collect::<HashMap<_, _>>());
        let a = AllRanks::from_ranks(vec![
            (ScorerKind::Personal, r("p", &[(1, 0.0), (2, 1.0), (3, 2.0)])),
            (ScorerKind::Improved, r("i", &[(1, 9.0), (2, 5.0), (3, 1.0)])),
            (ScorerKind::Topiq, r("t", &[(4, 5.0)])),
        ]);
        assert!(a.any());
        assert_eq!(a.spread(1), Some(100));
        assert_eq!(a.spread(2), Some(0));
        assert_eq!(a.spread(4), None);
        assert_eq!(a.of(3)[0], (ScorerKind::Personal, Some(100), Some(2.0)));
        assert_eq!(a.of(3)[2].1, None);
    }
}
