//! Home, End, Page Up and Page Down in the grid and the filmstrip (issue #52): where the active photo goes. Pure
//! functions on positions of the list; the keys themselves are read in `rating.rs` (`shortcuts_ordered`), the grid
//! applies the result in `library_ui.rs` (`jump_external`), the filmstrip in `main.rs` (`jump_strip`).

use crate::grid_rows::RowTable;

/// The four keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    Home,
    End,
    PageUp,
    PageDown,
}

impl Jump {
    pub fn of(key: eframe::egui::Key) -> Option<Jump> {
        use eframe::egui::Key;
        match key {
            Key::Home => Some(Jump::Home),
            Key::End => Some(Jump::End),
            Key::PageUp => Some(Jump::PageUp),
            Key::PageDown => Some(Jump::PageDown),
            _ => None,
        }
    }

    pub fn is_page(self) -> bool {
        matches!(self, Jump::PageUp | Jump::PageDown)
    }

    fn forward(self) -> bool {
        matches!(self, Jump::End | Jump::PageDown)
    }
}

/// Grid: the position `jump` leads to from `pos`. A page moves by `page_rows` photo rows (headers and the separator
/// are skipped like with ↑/↓, the column stays, the ends clamp); Home and End are the first and the last photo.
pub fn grid_target(table: &RowTable, pos: usize, jump: Jump, page_rows: usize) -> usize {
    let n = table.total();
    if n == 0 {
        return 0;
    }
    match jump {
        Jump::Home => 0,
        Jump::End => n - 1,
        Jump::PageUp | Jump::PageDown => {
            let mut p = pos.min(n - 1);
            for _ in 0..page_rows.max(1) {
                let next = table.vertical(p, jump.forward());
                if next == p {
                    break;
                }
                p = next;
            }
            p
        }
    }
}

/// Filmstrip: the position `jump` leads to from `pos` in a list of `n` photos of which `page` are fully visible (at
/// least one step).
pub fn strip_target(pos: usize, n: usize, jump: Jump, page: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let pos = pos.min(n - 1);
    match jump {
        Jump::Home => 0,
        Jump::End => n - 1,
        Jump::PageUp => pos.saturating_sub(page.max(1)),
        Jump::PageDown => (pos + page.max(1)).min(n - 1),
    }
}

/// Number of photo rows of a page: the rows that fit whole into the view (at least one).
pub fn rows_per_page(view_h: f32, pitch: f32) -> usize {
    if pitch <= 0.0 {
        return 1;
    }
    ((view_h / pitch).floor() as usize).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid_rows::{Block, RowTable};

    fn flat(total: usize, columns: usize) -> RowTable {
        RowTable::build(&[Block::Photos(total)], columns, 100.0, 30.0)
    }

    #[test]
    fn grid_ends_and_pages() {
        let t = flat(23, 4);
        assert_eq!(grid_target(&t, 9, Jump::Home, 3), 0);
        assert_eq!(grid_target(&t, 9, Jump::End, 3), 22);
        // 3 rows of 4 further, same column
        assert_eq!(grid_target(&t, 1, Jump::PageDown, 3), 13);
        assert_eq!(grid_target(&t, 13, Jump::PageUp, 3), 1);
        // the ends clamp (like ↑/↓: the first or the last photo)
        assert_eq!(grid_target(&t, 2, Jump::PageUp, 3), 0);
        assert_eq!(grid_target(&t, 18, Jump::PageDown, 3), 22);
        // already there: no move
        assert_eq!(grid_target(&t, 22, Jump::PageDown, 3), 22);
        assert_eq!(grid_target(&t, 0, Jump::PageUp, 3), 0);
    }

    #[test]
    fn grid_pages_skip_headers_and_survive_odd_lists() {
        let t = RowTable::build(&[Block::Header, Block::Photos(5), Block::Header, Block::Photos(5)], 4, 100.0, 30.0);
        // rows: [0..3] [4], header, [5..8] [9]; from 1: row of 4 (short row: its last photo), over the header: 5
        assert_eq!(grid_target(&t, 1, Jump::PageDown, 2), 5);
        assert_eq!(grid_target(&t, 5, Jump::PageUp, 2), 0);
        let empty = flat(0, 4);
        assert_eq!(grid_target(&empty, 0, Jump::End, 3), 0);
        assert_eq!(grid_target(&empty, 0, Jump::PageDown, 3), 0);
        let one = flat(1, 4);
        for j in [Jump::Home, Jump::End, Jump::PageUp, Jump::PageDown] {
            assert_eq!(grid_target(&one, 0, j, 3), 0);
        }
    }

    #[test]
    fn strip_ends_and_pages() {
        assert_eq!(strip_target(5, 40, Jump::Home, 7), 0);
        assert_eq!(strip_target(5, 40, Jump::End, 7), 39);
        assert_eq!(strip_target(5, 40, Jump::PageDown, 7), 12);
        assert_eq!(strip_target(5, 40, Jump::PageUp, 7), 0);
        assert_eq!(strip_target(36, 40, Jump::PageDown, 7), 39);
        // never less than one step, empty and single lists
        assert_eq!(strip_target(5, 40, Jump::PageDown, 0), 6);
        assert_eq!(strip_target(0, 0, Jump::End, 7), 0);
        assert_eq!(strip_target(0, 1, Jump::PageDown, 7), 0);
    }

    #[test]
    fn extending_to_a_target_uses_the_same_span() {
        // ⇧: the moving end goes to the target, the anchor stays (library_select::next_head clamps)
        let (anchor, head) = (4usize, 4usize);
        let target = strip_target(head, 40, Jump::PageDown, 7);
        let d = target as isize - head as isize;
        assert_eq!(crate::library_select::next_head(head, d, 40), 11);
        assert_eq!(crate::library_select::span(anchor, 11), 4..=11);
    }

    #[test]
    fn page_rows_from_the_view() {
        assert_eq!(rows_per_page(650.0, 200.0), 3);
        assert_eq!(rows_per_page(50.0, 200.0), 1);
        assert_eq!(rows_per_page(500.0, 0.0), 1);
    }

    #[test]
    fn a_focused_text_field_keeps_the_keys() {
        // `shortcuts_ordered` leaves every key alone while this is true (the text field moves its cursor)
        let ctx = eframe::egui::Context::default();
        let mut text = String::from("abc");
        let mut id = None;
        for _ in 0..3 {
            let _ = ctx.run_ui(Default::default(), |ui| {
                let r = ui.text_edit_singleline(&mut text);
                id = Some(r.id);
                r.request_focus();
            });
        }
        assert!(ctx.egui_wants_keyboard_input());
        assert!(id.is_some());
    }

    #[test]
    fn keys() {
        use eframe::egui::Key;
        assert_eq!(Jump::of(Key::Home), Some(Jump::Home));
        assert_eq!(Jump::of(Key::PageDown), Some(Jump::PageDown));
        assert_eq!(Jump::of(Key::ArrowUp), None);
    }
}
