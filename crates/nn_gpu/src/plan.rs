//! Buffer planning: tensors whose lives do not overlap share a buffer.
//!
//! A network's tensors are given as lives (first step that writes, last step that reads, size in values); the plan
//! gives every tensor a buffer and every buffer its size. Greedy in the order of first writes: a tensor takes the
//! smallest free buffer that is large enough, else a new one. A buffer is free for a tensor that is first written
//! strictly after the buffer's last read, so no step reads and writes one buffer.

/// The life of one tensor: steps of its first write and last read, its size in values.
#[derive(Clone, Copy, Debug)]
pub struct Life {
    pub first: usize,
    pub last: usize,
    pub values: usize,
}

/// Buffers for tensors with these lives: (buffer of each tensor, size of each buffer in values).
pub fn assign(lives: &[Life]) -> (Vec<usize>, Vec<usize>) {
    let mut order: Vec<usize> = (0..lives.len()).collect();
    order.sort_by_key(|i| lives[*i].first);
    let mut sizes: Vec<usize> = Vec::new();
    let mut free_after: Vec<usize> = Vec::new();
    let mut buffer_of = vec![usize::MAX; lives.len()];
    for t in order {
        let l = lives[t];
        let pick = (0..sizes.len()).filter(|b| free_after[*b] < l.first && sizes[*b] >= l.values).min_by_key(|b| sizes[*b]);
        let b = pick.unwrap_or_else(|| {
            sizes.push(l.values);
            free_after.push(0);
            sizes.len() - 1
        });
        free_after[b] = l.last;
        buffer_of[t] = b;
    }
    (buffer_of, sizes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lives_that_overlap_never_share() {
        let lives = [Life { first: 0, last: 2, values: 10 }, Life { first: 1, last: 3, values: 5 }, Life { first: 3, last: 4, values: 8 }, Life { first: 4, last: 5, values: 5 }];
        let (of, sizes) = assign(&lives);
        for a in 0..lives.len() {
            assert!(sizes[of[a]] >= lives[a].values);
            for b in 0..a {
                let overlap = lives[a].first <= lives[b].last && lives[b].first <= lives[a].last;
                assert!(!(overlap && of[a] == of[b]), "{a} and {b} share a buffer");
            }
        }
        // the third reuses the first one's buffer (free after step 2), the fourth the second's
        assert_eq!(sizes.len(), 2);
    }
}
