//! Summary of a read source for the preview before importing.

use crate::{CollectionKind, Flag, ForeignImport, Program, Storage, Warning};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignScan {
    pub program: Program,
    pub version: Option<String>,
    pub catalog_id: Option<String>,
    /// Photos that would be imported (selected variants; all variants with `all_variants`).
    pub photos: usize,
    pub virtual_copies: usize,
    pub managed: usize,
    pub referenced: usize,
    /// Photos whose original is not reachable now.
    pub offline: usize,
    /// Photos per star count 0–5; photos without a rating are in `unrated`.
    pub ratings: [usize; 6],
    pub unrated: usize,
    pub picks: usize,
    pub rejects: usize,
    /// Used labels: canonical key → (native values seen, number of photos).
    pub labels: BTreeMap<String, (BTreeSet<String>, usize)>,
    pub without_label: usize,
    pub albums: usize,
    pub smart_albums: usize,
    /// Distinct keyword paths.
    pub keywords: usize,
    pub trashed_skipped: usize,
    pub other_variants_skipped: usize,
    pub collections_skipped: usize,
    pub unreadable_files: usize,
    pub warnings: Vec<Warning>,
}

impl ForeignScan {
    pub fn of(import: &ForeignImport) -> ForeignScan {
        let mut s = ForeignScan {
            program: import.source.program,
            version: import.source.version.clone(),
            catalog_id: import.source.catalog_id.clone(),
            photos: import.photos.len(),
            virtual_copies: 0,
            managed: 0,
            referenced: 0,
            offline: 0,
            ratings: [0; 6],
            unrated: 0,
            picks: 0,
            rejects: 0,
            labels: BTreeMap::new(),
            without_label: 0,
            albums: import.collections.iter().filter(|c| c.kind == CollectionKind::Album).count(),
            smart_albums: import.collections.iter().filter(|c| c.kind == CollectionKind::Smart).count(),
            keywords: 0,
            trashed_skipped: import.skipped.trashed,
            other_variants_skipped: import.skipped.other_variants,
            collections_skipped: import.skipped.collections,
            unreadable_files: import.skipped.unreadable_files,
            warnings: import.warnings.clone(),
        };
        let mut words: BTreeSet<&Vec<String>> = BTreeSet::new();
        for p in &import.photos {
            s.virtual_copies += p.is_virtual_copy as usize;
            match p.storage {
                Storage::Managed => s.managed += 1,
                Storage::Referenced => s.referenced += 1,
                Storage::Sidecar => {}
            }
            s.offline += !p.online as usize;
            match p.rating {
                Some(r) => s.ratings[(r as usize).min(5)] += 1,
                None => s.unrated += 1,
            }
            match p.flag {
                Some(Flag::Pick) => s.picks += 1,
                Some(Flag::Reject) => s.rejects += 1,
                None => {}
            }
            match &p.label {
                Some(l) => {
                    let e = s.labels.entry(l.canonical.clone()).or_default();
                    e.0.insert(l.native.clone());
                    e.1 += 1;
                }
                None => s.without_label += 1,
            }
            words.extend(p.keywords.iter());
        }
        s.keywords = words.len();
        s
    }
}
