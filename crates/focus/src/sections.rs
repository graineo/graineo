//! Long stacks in sections: neighbouring frames, about as many in each. The order of focusing is the order of depth, so a
//! section is a slice of the depth of the scene.

use std::ops::Range;

/// From this many frames on a stack has sections.
pub const FROM: usize = 60;
/// Frames of a section, about.
const FRAMES: usize = 25;

/// The sections of `n` frames in their order; one with all of them when there are few.
pub fn of(n: usize) -> Vec<Range<usize>> {
    let k = if n < FROM { 1 } else { (n + FRAMES / 2) / FRAMES };
    (0..k).map(|i| i * n / k..(i + 1) * n / k).collect()
}

/// The section of `sections` frame `i` is in.
pub fn at(sections: &[Range<usize>], i: usize) -> usize {
    sections.partition_point(|s| s.end <= i).min(sections.len().saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_is_in_one_section_of_about_25() {
        for n in [0, 1, 59, 60, 99, 200, 613, 1000] {
            let s = of(n);
            assert_eq!((s[0].start, s[s.len() - 1].end), (0, n));
            assert!(s.windows(2).all(|w| w[0].end == w[1].start));
            assert_eq!(s.len() == 1, n < FROM, "{n}");
            assert!(n < FROM || s.iter().all(|r| (20..=31).contains(&r.len())), "{n}: {s:?}");
            assert!((0..n).all(|i| s[at(&s, i)].contains(&i)));
        }
        assert_eq!(of(1000).len(), 40);
    }
}
