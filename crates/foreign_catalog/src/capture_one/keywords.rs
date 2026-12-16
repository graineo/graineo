//! Capture One keyword field (`ZVARIANTMETADATA.ZCONTENT_KEYWORDS`).
//!
//! Comma-separated entries `path||n`, levels of a path separated by `|`, `n` the order; every parent is listed as its
//! own entry (`Nature||0,Nature|Water||1`). How a comma or `|` inside a keyword name is written is **[unconfirmed]**;
//! such names are split like separators. Limits against hostile input: 10 000 entries, depth 64.

pub const MAX_ENTRIES: usize = 10_000;
pub const MAX_DEPTH: usize = 64;

/// Keyword paths of a field (parents that only appear as prefix of a deeper path are dropped), ordered by `n`; the
/// flag says whether a limit cut the field.
pub fn parse(field: &str) -> (Vec<Vec<String>>, bool) {
    let mut truncated = false;
    let mut entries: Vec<(u64, usize, Vec<String>)> = Vec::new();
    for (pos, raw) in field.split(',').enumerate() {
        if entries.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let (path, order) = match raw.rsplit_once("||") {
            Some((p, n)) => (p, n.trim().parse::<u64>().unwrap_or(u64::MAX)),
            None => (raw, u64::MAX),
        };
        let mut levels: Vec<String> = path.split('|').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if levels.len() > MAX_DEPTH {
            levels.truncate(MAX_DEPTH);
            truncated = true;
        }
        if !levels.is_empty() {
            entries.push((order, pos, levels));
        }
    }
    entries.sort_by_key(|(n, pos, _)| (*n, *pos));
    (crate::leaf_keywords(entries.into_iter().map(|(_, _, l)| l).collect()), truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(paths: &[&[&str]]) -> Vec<Vec<String>> {
        paths.iter().map(|p| p.iter().map(|x| x.to_string()).collect()).collect()
    }

    #[test]
    fn drops_parents_and_orders() {
        let (k, cut) = parse("Ort||0,Ort|Garten||1,Natur||2,Natur|Pflanzen||3");
        assert_eq!(k, s(&[&["Ort", "Garten"], &["Natur", "Pflanzen"]]));
        assert!(!cut);
        let (k, _) = parse("B|C||1,B||0,A||2");
        assert_eq!(k, s(&[&["B", "C"], &["A"]]));
        assert_eq!(parse("").0, Vec::<Vec<String>>::new());
        assert_eq!(parse(",,||,|||x||y").0, s(&[&["x"]]));
    }

    #[test]
    fn limits() {
        let huge: String = (0..20_000).map(|i| format!("k{i}||{i}")).collect::<Vec<_>>().join(",");
        let (k, cut) = parse(&huge);
        assert_eq!(k.len(), MAX_ENTRIES);
        assert!(cut);
        let deep = vec!["a"; 100].join("|") + "||0";
        let (k, cut) = parse(&deep);
        assert_eq!(k[0].len(), MAX_DEPTH);
        assert!(cut);
    }
}
