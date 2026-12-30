//! Was something drawn in this pass or the one before? The one answer for state that remembers its last pass process-wide.

/// `drawn`: the pass it was last drawn in, `now`: the current one. Counted in passes, since a pause of the user draws none.
/// A pass later than `now` belongs to another egui context (tests run several in one process): not on this screen.
pub fn recent(drawn: u64, now: u64) -> bool {
    now.checked_sub(drawn).is_some_and(|passes| passes <= 1)
}

#[cfg(test)]
mod tests {
    use super::recent;

    #[test]
    fn only_this_pass_and_the_one_before_count() {
        assert!(recent(41, 42) && recent(42, 42));
        assert!(!recent(40, 42));
    }

    #[test]
    fn a_pass_of_another_context_does_not_count() {
        assert!(!recent(120, 9));
    }
}
