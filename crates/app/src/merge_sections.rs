//! The frames of a long series in the list of the merge area: in sections ([`focus::sections`]) of which one is open.
//! The open one follows the current frame when that is chosen elsewhere (ruler, keys).

use eframe::egui;
use egui::Rect;
use std::ops::Range;

use crate::lr;

const HEAD_H: f32 = 26.0;
const HEAD_GAP: f32 = 3.0;

/// Which section is open.
#[derive(Default)]
pub(crate) struct State {
    /// `None`: that of the current frame
    open: Option<Open>,
}

#[derive(Clone, Copy, PartialEq)]
enum Open {
    One(usize),
    /// closed by the user
    Closed,
}

/// Something in the list, at its height below the top of the list.
pub(crate) enum Item {
    Head { section: usize, top: f32 },
    /// column and height of a frame
    Frame { frame: usize, column: usize, top: f32 },
}

/// The list laid out.
pub(crate) struct Layout {
    pub items: Vec<Item>,
    pub height: f32,
}

/// Size of the tiles (with the gap to the next) and how many stand in a row.
#[derive(Clone, Copy)]
pub(crate) struct Tiles {
    pub columns: usize,
    pub row: f32,
}

/// `frames` without sections.
pub(crate) fn plain(frames: &[usize], tiles: Tiles) -> Layout {
    let mut l = Layout { items: Vec::new(), height: 0.0 };
    l.add(frames.iter().copied(), tiles);
    l
}

impl Layout {
    fn add(&mut self, frames: impl ExactSizeIterator<Item = usize>, tiles: Tiles) {
        let (top, n) = (self.height, frames.len());
        self.items.extend(frames.enumerate().map(|(k, frame)| Item::Frame { frame, column: k % tiles.columns, top: top + (k / tiles.columns) as f32 * tiles.row }));
        self.height += n.div_ceil(tiles.columns) as f32 * tiles.row;
    }
}

impl State {
    /// The section open now, of the current frame `at`; `follow`: that one was chosen elsewhere.
    fn open(&mut self, sections: &[Range<usize>], at: usize, follow: bool) -> Option<usize> {
        let current = focus::sections::at(sections, at);
        if follow || self.open.is_none() {
            self.open = Some(Open::One(current));
        }
        match self.open {
            // (another series may have fewer)
            Some(Open::One(i)) => Some(i.min(sections.len() - 1)),
            _ => None,
        }
    }

    /// Lay out the sections, the open one with its frames.
    pub fn layout(&mut self, sections: &[Range<usize>], at: usize, follow: bool, tiles: Tiles) -> Layout {
        let open = self.open(sections, at, follow);
        let mut l = Layout { items: Vec::new(), height: 0.0 };
        for (i, s) in sections.iter().enumerate() {
            l.items.push(Item::Head { section: i, top: l.height });
            l.height += HEAD_H + HEAD_GAP;
            if open == Some(i) {
                l.add(s.clone(), tiles);
            }
        }
        l
    }

    pub fn is_open(&self, section: usize) -> bool {
        self.open == Some(Open::One(section))
    }

    fn toggle(&mut self, section: usize) {
        self.open = Some(if self.is_open(section) { Open::Closed } else { Open::One(section) });
    }
}

/// What the head of a section says of its frames.
pub(crate) struct Head {
    pub section: usize,
    pub frames: Range<usize>,
    /// how much of the picture they give, beside the section that gives most (0 … 1)
    pub share: f32,
    pub notable: bool,
    /// the current frame is among them
    pub current: bool,
}

/// The head at `top` of the list `area`; a click opens or closes it.
pub(crate) fn head(ui: &egui::Ui, area: Rect, top: f32, state: &mut State, h: &Head) {
    let rect = Rect::from_min_size(area.min + egui::vec2(0.0, top), egui::vec2(area.width(), HEAD_H));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let r = ui.interact(rect, ui.scope_id().with(("merge-section", h.section)), egui::Sense::click());
    let open = state.is_open(h.section);
    let p = ui.painter();
    p.rect_filled(rect, lr::RADIUS_INNER, lr::gray(if r.hovered() { 0x38 } else { 0x2c }));
    let y = rect.center().y - 1.0;
    lr::paint_icon(p, Rect::from_center_size(egui::pos2(rect.left() + 11.0, y), egui::vec2(10.0, 10.0)), if open { lr::Icon::CaretDown } else { lr::Icon::CaretRight }, lr::TEXT_DIM());
    let font = egui::FontId::proportional(lr::SMALL_SIZE);
    let strong = open || h.current || r.hovered();
    p.text(egui::pos2(rect.left() + 22.0, y), egui::Align2::LEFT_CENTER, crate::trf!("Abschnitt {n}", n = h.section + 1), font.clone(), if strong { lr::TEXT_STRONG() } else { lr::TEXT() });
    let range = p.text(egui::pos2(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, format!("{}–{}", h.frames.start + 1, h.frames.end), font, lr::TEXT_DIM());
    if h.notable {
        p.circle_filled(egui::pos2(range.left() - 9.0, y), 3.0, lr::STATE_WARN());
    }
    if h.share > 0.0 {
        let w = (rect.width() * h.share.clamp(0.0, 1.0)).max(1.0);
        p.rect_filled(Rect::from_min_size(egui::pos2(rect.left(), rect.bottom() - 2.0), egui::vec2(w, 2.0)), 0.0, lr::TEXT_DIM());
    }
    if r.clicked() {
        state.toggle(h.section);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TILES: Tiles = Tiles { columns: 3, row: 60.0 };

    fn shown(l: &Layout) -> (usize, Vec<usize>) {
        let heads = l.items.iter().filter(|i| matches!(i, Item::Head { .. })).count();
        (heads, l.items.iter().filter_map(|i| if let Item::Frame { frame, .. } = i { Some(*frame) } else { None }).collect())
    }

    #[test]
    fn one_section_is_open_and_follows_the_ruler() {
        let sections = focus::sections::of(1000);
        let mut s = State::default();
        assert_eq!(shown(&s.layout(&sections, 612, false, TILES)), (40, (600..625).collect()));
        // the user looks elsewhere, the current frame stays
        s.toggle(3);
        assert_eq!(shown(&s.layout(&sections, 612, false, TILES)).1, (75..100).collect::<Vec<_>>());
        s.toggle(3);
        assert!(shown(&s.layout(&sections, 612, false, TILES)).1.is_empty());
        // the ruler goes on
        let l = s.layout(&sections, 640, true, TILES);
        assert_eq!(shown(&l).1, (625..650).collect::<Vec<_>>());
        assert_eq!(l.height, 40.0 * (HEAD_H + HEAD_GAP) + 9.0 * 60.0);
    }

    #[test]
    fn few_frames_have_no_heads() {
        let l = plain(&[4, 1, 7, 2], TILES);
        assert_eq!((shown(&l), l.height), ((0, vec![4, 1, 7, 2]), 120.0));
        assert!(matches!(l.items[3], Item::Frame { frame: 2, column: 0, top } if top == 60.0));
    }
}
