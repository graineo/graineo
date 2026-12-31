//! What the second pass takes of the memory, and into how many parts it is cut so that this stays within what there is.
//!
//! Counted is what is allocated at the fullest moment; `tests/memory.rs` counts every allocation of a stack and compares.
//! The room is the budget of a merge ([`merge_core::set_memory_budget`]) and what the system can hand out right now,
//! whichever is less. A stack that does not fit is cut into more parts, and in the end no frame is read ahead. When even
//! that is too much, the smallest way is taken all the same: it is slow, but it ends, and the system may still find room.

use crate::fuse::{levels_for, margin};
use crate::plan::Plan;
use crate::Source;

/// Bytes per pixel of a colour picture.
const COLOUR: u64 = 12;
/// Of a frame being read, per photosite: what the sensor counted, the same as numbers, the normalised mosaic.
const READING: u64 = 2 + 4 + 4;
/// Of a frame that waits, beside its mosaic or colour: the two proxies.
const PROXIES: u64 = 2;
const MOSAIC: u64 = 4;
/// Of the sums over all levels of the pyramid, per pixel of a band (16 on the finest, a third more for the others).
const SUMS: u64 = 22;
/// Of the sums and all that lives while a frame is taken apart on the processor: its colour, the bands, the next level,
/// brightness, structure and weight of the finest level.
const TAKING_APART: u64 = 61;
/// Tables, and the tiles every thread demosaics in.
const BESIDES: u64 = 16 << 20;
/// Of the memory that is free now a stack may take three quarters: the rest is for everything else that goes on.
const FREE: (u64, u64) = (3, 4);
/// More bands than this are never tried.
const MOST_BANDS: usize = 16;

/// Into how many parts the picture is cut, and whether the next frame is read while one is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub parts: usize,
    pub ahead: bool,
}

impl From<usize> for Cut {
    fn from(parts: usize) -> Cut {
        Cut { parts, ahead: true }
    }
}

/// Sizes the memory follows from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Size {
    /// photosites of a frame
    frame: u64,
    w: usize,
    h: usize,
    /// rows a part needs beside its own, above and below
    margin: usize,
    planar: bool,
}

impl Size {
    pub fn of(plan: &Plan) -> Size {
        Size { frame: (plan.w * plan.h) as u64, w: plan.area.w, h: plan.area.h, margin: margin(plan.area), planar: plan.planar }
    }

    fn result(&self) -> u64 {
        (self.w * self.h) as u64 * COLOUR
    }

    /// A frame while it is read.
    fn reading(&self) -> u64 {
        self.frame * if self.planar { COLOUR + MOSAIC + PROXIES } else { READING }
    }

    /// A frame while it becomes colour, with the colour.
    fn colouring(&self) -> u64 {
        self.frame * (COLOUR + PROXIES + if self.planar { COLOUR } else { MOSAIC })
    }

    fn rows(&self, bands: usize) -> usize {
        (self.h.div_ceil(bands).next_multiple_of(1 << (levels_for(self.w, self.h) - 1)) + if bands > 1 { 2 * self.margin } else { 0 }).min(self.h)
    }

    /// Bytes the processor takes in bands.
    pub fn processor(&self, cut: Cut) -> u64 {
        let band = (self.w * self.rows(cut.parts)) as u64;
        let busy = (band * TAKING_APART).max(band * SUMS + self.colouring());
        self.result() + busy + if cut.ahead { self.reading() } else { 0 } + BESIDES
    }

    /// Bytes beside the buffers of the card. (In strips every frame is read once, and its colour stays until the last.)
    pub fn beside_card(&self, ahead: bool) -> u64 {
        self.result() + self.colouring() + if ahead { self.frame * COLOUR } else { 0 } + BESIDES
    }

    /// The bands to compute in: the fewest that fit `room`, else those that take least.
    pub fn bands(&self, room: Option<u64>) -> Cut {
        let Some(room) = room else { return 1.into() };
        // with more, a band is mostly margin
        let most = (1..MOST_BANDS).find(|n| self.rows(*n) <= 4 * self.margin).unwrap_or(MOST_BANDS);
        let cuts = (1..=most).flat_map(|parts| [true, false].map(|ahead| Cut { parts, ahead }));
        cuts.clone().find(|c| self.processor(*c) <= room).or_else(|| cuts.min_by_key(|c| self.processor(*c))).unwrap_or(1.into())
    }
}

/// Bytes the second pass may take beside what the stack holds already; `None`: no limit.
pub(crate) fn room(source: &dyn Source, plan: &Plan) -> Option<u64> {
    let budget = merge_core::memory_budget();
    (budget > 0).then(|| within(budget, source.holds() + plan.bytes(), pools::platform::memory_available_now()))
}

fn within(budget: u64, held: u64, free: Option<u64>) -> u64 {
    budget.saturating_sub(held).min(free.map_or(u64::MAX, |f| f / FREE.1 * FREE.0))
}

/// Bytes a stack may keep of its files between the passes: an eighth of the budget, and of what is free now.
pub(crate) fn room_for_files() -> Option<u64> {
    let budget = merge_core::memory_budget();
    (budget > 0).then(|| budget.min(pools::platform::memory_available_now().unwrap_or(u64::MAX)) / 8)
}

/// What the second pass of a stack is going to take.
#[derive(Clone, Copy, Debug)]
pub struct Forecast {
    /// on the graphics card
    pub card: bool,
    pub cut: Cut,
    /// bytes beside what the stack holds already, with the buffers of a card that shares the memory
    pub bytes: u64,
    /// of these the buffers of the card
    pub buffers: u64,
    /// what it may take
    pub room: Option<u64>,
}

impl Forecast {
    /// As [`crate::fuse`] would compute now.
    pub fn of(source: &dyn Source, plan: &Plan) -> Forecast {
        let (size, room) = (Size::of(plan), room(source, plan));
        let levels = levels_for(plan.area.w, plan.area.h);
        match crate::card::Card::of_the_session().strips(plan, levels, size.margin, room) {
            Some((cut, buffers)) => Forecast { card: true, cut, bytes: size.beside_card(cut.ahead) + buffers, buffers, room },
            None => {
                let cut = size.bands(room);
                Forecast { card: false, cut, bytes: size.processor(cut), buffers: 0, room }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn size(w: usize, h: usize) -> Size {
        Size { frame: (w * h) as u64, w, h, margin: margin(raw::Region { x: 0, y: 0, w, h }), planar: false }
    }

    #[test]
    fn less_room_means_more_bands_and_never_none() {
        let s = size(6000, 4000);
        assert_eq!(s.bands(None), 1.into());
        let mut before = u64::MAX;
        for mb in [4000, 2000, 1600, 1400, 1200, 1000, 500, 0] {
            let cut = s.bands(Some(mb * MB));
            let takes = s.processor(cut);
            println!("room {mb} MB: {cut:?}, {} MB", takes / MB);
            assert!(takes <= before && (takes <= mb * MB || cut == s.bands(Some(0))));
            before = takes;
        }
        assert!(s.bands(Some(0)).parts > 1 && !s.bands(Some(0)).ahead);
    }

    #[test]
    fn what_is_free_counts_when_it_is_less_than_the_budget() {
        assert_eq!(within(4000, 500, None), 3500);
        assert_eq!(within(4000, 500, Some(10_000)), 3500);
        assert_eq!(within(4000, 500, Some(2000)), 1500);
        assert_eq!(within(400, 500, Some(2000)), 0);
    }
}
