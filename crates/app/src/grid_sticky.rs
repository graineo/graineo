//! Sticky group headings of the photo grids: while a group (month, name, stars, chapter ...; in the import window a day)
//! is in view, its heading stays at the top of the grid until the next one pushes it out, as the section headers of the
//! panels do ([`crate::sticky`]: same rule, same ground).
//!
//! The grids draw only the rows in view, so the heading that sticks is usually not among them: it is looked up in the
//! row table by binary search ([`pick`]), and the grid draws the *same* heading (same function, same widget id) in the
//! band given here instead of at its place in the list. There is never a second copy, so a click, the menu and the
//! title field of a chapter work without any hand-over.
//!
//! A photo under a stuck heading does not count as in view: whoever scrolls to a photo leaves [`RowTable::head_cover`]
//! free at the top ([`crate::grid_jump`]).

use crate::grid_rows::{RowTable, HEAD_H};
use crate::sticky::{self, Head, Stuck};
use eframe::egui::{self, Color32, Rect};

/// Which of `n` headings of the height `height` (tops ascending) sticks at `view_top`? Only the heading above the view
/// and the next one are looked at, so the cost does not grow with the list.
pub fn pick(n: usize, top: impl Fn(usize) -> f32, height: f32, view_top: f32) -> Option<Stuck> {
    // number of headings that begin above the view (tolerance as in `sticky::pick`)
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if top(mid) < view_top - 0.5 { lo = mid + 1 } else { hi = mid }
    }
    let index = lo.checked_sub(1)?;
    let heads = [index, index + 1].map(|i| Head { top: if i < n { top(i) } else { f32::INFINITY }, height });
    Some(Stuck { index, shift: sticky::pick(&heads, view_top)?.shift })
}

/// The heading (group) of the library grid that sticks at scroll position `y`.
pub fn pick_row(rows: &RowTable, y: f32) -> Option<Stuck> {
    pick(rows.heads().len(), |i| rows.top(rows.heads()[i]), HEAD_H, y)
}

/// The band of the stuck heading on screen (`view_top`: top of the view), with its opaque ground drawn. The photos
/// underneath get neither clicks nor drags. `None`: pushed out.
pub fn ground(ui: &egui::Ui, salt: &str, view_top: f32, height: f32, width: f32, shift: f32, fill: Color32) -> Option<Rect> {
    let bar = Rect::from_min_size(egui::pos2(ui.max_rect().left(), view_top + shift), egui::vec2(width, height));
    sticky::plate(ui, egui::Id::unique((salt, "stuck-heading")), bar, 0.0, fill, egui::Sense::click_and_drag())?;
    Some(bar)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid_rows::Block;

    /// Three groups of 8, 1 and 5 photos in 4 columns: headings at 0, 232 and 364.
    fn rows() -> RowTable {
        RowTable::build(&[Block::Header, Block::Photos(8), Block::Header, Block::Photos(1), Block::Header, Block::Photos(5)], 4, 100.0, HEAD_H + 2.0)
    }

    #[test]
    fn the_heading_of_the_group_in_view_sticks_and_is_pushed_out() {
        let t = rows();
        assert_eq!(pick_row(&t, 0.0), None, "the first heading stands at its place");
        assert_eq!(pick_row(&t, 50.0), Some(Stuck { index: 0, shift: 0.0 }));
        // the next heading (232) is 20 below the top: 10 of the 30 points are pushed out
        assert_eq!(pick_row(&t, 212.0), Some(Stuck { index: 0, shift: -10.0 }));
        assert_eq!(pick_row(&t, 233.0), Some(Stuck { index: 1, shift: 0.0 }));
        assert_eq!(pick_row(&t, 5000.0), Some(Stuck { index: 2, shift: 0.0 }));
        // no headings
        assert_eq!(pick_row(&RowTable::for_list(40, None, 4, 100.0, 72.0), 500.0), None);
        // overscroll above the start
        assert_eq!(pick_row(&t, -30.0), None);
    }

    #[test]
    fn the_same_answer_as_the_rule_of_the_panels() {
        let t = rows();
        let heads: Vec<Head> = t.heads().iter().map(|&r| Head { top: t.top(r), height: HEAD_H }).collect();
        for y in 0..1200 {
            let y = y as f32 * 0.5;
            assert_eq!(pick_row(&t, y), sticky::pick(&heads, y), "at {y}");
        }
    }

    #[test]
    fn a_photo_scrolled_to_is_never_under_the_heading() {
        use crate::grid_jump::{center_offset, first_in_view, in_view};
        let t = RowTable::build(&[Block::Header, Block::Photos(400), Block::Header, Block::Photos(400)], 4, 100.0, HEAD_H + 2.0);
        let cover = t.head_cover();
        assert_eq!(cover, HEAD_H + 2.0);
        for view_h in [110.0, 140.0, 500.0] {
            for pos in [0, 4, 200, 399, 400, 404, 799] {
                let top = t.top_of_pos(pos).unwrap();
                let y = center_offset(top, 98.0, view_h, cover);
                assert!(top - y >= cover - 0.01, "photo {pos} at {} in a view of {view_h}", top - y);
            }
        }
        // a photo half under the heading is not in view, the next row is the first one that is
        let y = t.top_of_pos(8).unwrap() - 10.0;
        assert!(!in_view(t.top_of_pos(8).unwrap(), 98.0, y, 500.0, cover));
        assert_eq!(first_in_view(&t, 98.0, y, 500.0), Some(12));
        // at the very top the first row stands right below its heading
        assert_eq!(first_in_view(&t, 98.0, 0.0, 500.0), Some(0));
    }
}
