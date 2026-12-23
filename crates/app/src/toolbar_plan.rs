//! One measured width rule for the bar below the image (Develop and Darkroom): groups in a fixed rank;
//! when the space runs short the lowest groups move completely into the menu "MEHR", before anything touches.

/// Groups of the bar. The order of the variants is the rank in which they give way (first = first to go).
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Group {
    Labels,
    Flag,
    Stars,
    Darkroom,
    Rotate,
    Overlays,
    ZoomButtons,
    View,
}

impl Group {
    pub fn key(self) -> &'static str {
        match self {
            Group::Labels => "labels",
            Group::Flag => "flag",
            Group::Stars => "stars",
            Group::Darkroom => "darkroom",
            Group::Rotate => "rotate",
            Group::Overlays => "overlays",
            Group::ZoomButtons => "zoom-buttons",
            Group::View => "view",
        }
    }
}

/// Fixed distance between groups.
pub const GAP: f32 = 10.0;
/// Width of the "MEHR" button.
pub const MORE_W: f32 = 28.0;

/// `fixed`: width of the groups that always stay (view, zoom, help, condition mark);
/// `groups`: the others with their measured widths. Returns the groups that stay visible.
pub fn plan(available: f32, fixed: &[f32], groups: &[(Group, f32)]) -> Vec<Group> {
    let width = |set: &[(Group, f32)], more: bool| {
        let n = fixed.len() + set.len() + usize::from(more);
        fixed.iter().sum::<f32>() + set.iter().map(|g| g.1).sum::<f32>() + if more { MORE_W } else { 0.0 } + GAP * n.saturating_sub(1) as f32
    };
    let mut shown: Vec<(Group, f32)> = groups.to_vec();
    shown.sort_by_key(|g| g.0);
    while !shown.is_empty() && width(&shown, shown.len() < groups.len()) > available {
        shown.remove(0);
    }
    let mut v: Vec<Group> = shown.iter().map(|g| g.0).collect();
    v.sort();
    v
}

/// Room a group needs beyond its width to come back, and the room it may lose before it goes (hysteresis).
pub const HYSTERESIS: f32 = 4.0;

/// [`plan`] without flicker: `last` is what the previous frame showed. A group that was shown stays until it is
/// [`HYSTERESIS`] short, a group that was hidden returns when it fits with [`HYSTERESIS`] to spare, so a width that
/// swings by a point around a boundary (scroll bar, animation, text measuring) changes nothing. With `freeze` (the menu
/// of the hidden groups is open) the shown groups stay exactly as they were.
pub fn plan_stable(available: f32, fixed: &[f32], groups: &[(Group, f32)], last: &[Group], freeze: bool) -> Vec<Group> {
    if freeze && !last.is_empty() {
        let mut v: Vec<Group> = groups.iter().map(|g| g.0).filter(|g| last.contains(g)).collect();
        v.sort();
        return v;
    }
    let (stay, come) = (plan(available + HYSTERESIS, fixed, groups), plan(available - HYSTERESIS, fixed, groups));
    let mut v: Vec<Group> = groups.iter().map(|g| g.0).filter(|g| if last.contains(g) { stay.contains(g) } else { come.contains(g) }).collect();
    v.sort();
    v
}

/// Total width the plan uses (for the tests).
pub fn used(available: f32, fixed: &[f32], groups: &[(Group, f32)]) -> f32 {
    let shown = plan(available, fixed, groups);
    let more = shown.len() < groups.len();
    let n = fixed.len() + shown.len() + usize::from(more);
    fixed.iter().sum::<f32>() + groups.iter().filter(|g| shown.contains(&g.0)).map(|g| g.1).sum::<f32>() + if more { MORE_W } else { 0.0 } + GAP * n.saturating_sub(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_never_overlap_and_go_whole() {
        let fixed = [140.0];
        let groups = [(Group::View, 120.0), (Group::ZoomButtons, 60.0), (Group::Flag, 60.0), (Group::Stars, 110.0), (Group::Labels, 110.0), (Group::Rotate, 60.0), (Group::Overlays, 180.0), (Group::Darkroom, 200.0)];
        let mut w = 200.0;
        let mut last = 0;
        while w <= 1600.0 {
            let shown = plan(w, &fixed, &groups);
            assert!(shown.len() >= last, "more room never hides more groups ({w})");
            last = shown.len();
            if shown.len() > 0 || used(w, &fixed, &groups) <= w {
                assert!(used(w, &fixed, &groups) <= w + 0.01, "overlap at {w} pt");
            }
            w += 20.0;
        }
        assert_eq!(plan(2000.0, &fixed, &groups).len(), groups.len());
        // the lowest rank goes first
        let p = plan(900.0, &fixed, &groups);
        assert!(!p.contains(&Group::Labels) || p.len() == groups.len());
    }

    fn sample() -> ([f32; 1], Vec<(Group, f32)>) {
        ([140.0], vec![(Group::View, 120.0), (Group::ZoomButtons, 60.0), (Group::Flag, 60.0), (Group::Stars, 110.0), (Group::Labels, 110.0), (Group::Rotate, 60.0), (Group::Overlays, 180.0), (Group::Darkroom, 200.0)])
    }

    #[test]
    fn a_width_swinging_around_a_boundary_changes_nothing() {
        let (fixed, groups) = sample();
        let mut w = 300.0;
        while w <= 1600.0 {
            let mut last = plan(w, &fixed, &groups);
            // swing +-1 pt, and +-3 pt (inside the hysteresis), for many frames: the shown groups never change
            for swing in [1.0, 3.0] {
                let start = last.clone();
                for k in 0..20 {
                    let width = if k % 2 == 0 { w + swing } else { w - swing };
                    last = plan_stable(width, &fixed, &groups, &last, false);
                    assert_eq!(last, start, "width {w} swing {swing} frame {k}");
                }
            }
            w += 0.5;
        }
    }

    #[test]
    fn a_stable_plan_follows_real_changes_and_never_overlaps_much() {
        let (fixed, groups) = sample();
        // far from any boundary it equals the plain plan, growing and shrinking
        let mut last = Vec::new();
        for w in (300..1600).step_by(7) {
            last = plan_stable(w as f32, &fixed, &groups, &last, false);
            assert!(used_by(&last, w as f32, &fixed, &groups) <= w as f32 + HYSTERESIS + 0.01, "overlap at {w}");
        }
        assert_eq!(last.len(), groups.len());
        for w in (300..1600).rev().step_by(7) {
            last = plan_stable(w as f32, &fixed, &groups, &last, false);
            assert!(used_by(&last, w as f32, &fixed, &groups) <= w as f32 + HYSTERESIS + 0.01, "overlap at {w}");
        }
    }

    #[test]
    fn an_open_menu_freezes_the_plan() {
        let (fixed, groups) = sample();
        let last = plan(700.0, &fixed, &groups);
        assert!(last.len() < groups.len());
        // even a much narrower bar changes nothing while the menu is open
        assert_eq!(plan_stable(400.0, &fixed, &groups, &last, true), last);
        assert_ne!(plan_stable(400.0, &fixed, &groups, &last, false), last);
    }

    fn used_by(shown: &[Group], available: f32, fixed: &[f32], groups: &[(Group, f32)]) -> f32 {
        let _ = available;
        let more = shown.len() < groups.len();
        let n = fixed.len() + shown.len() + usize::from(more);
        fixed.iter().sum::<f32>() + groups.iter().filter(|g| shown.contains(&g.0)).map(|g| g.1).sum::<f32>() + if more { MORE_W } else { 0.0 } + GAP * n.saturating_sub(1) as f32
    }
}
