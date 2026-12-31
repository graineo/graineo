//! Comparing pictures of a stack: the sums behind every step of a fit ([`crate::geometry::fit`], [`crate::tie::bonds`]).
//! The fits themselves – what is fitted, solving the small system, when to stop – are one code for both ways; only
//! adding up a million samples is asked of [`Comparer`], which has it done by the graphics card
//! ([`crate::compare_card`]) or by the processor, the reference.

use crate::card::Trust;
use crate::compare_card::{Copies, Room};
use crate::geometry::{Fit, Levels};
use crate::tie::Comparison;
use merge_core::align::{advance, gather, Centre, Sums};
use merge_core::img::Img;
use rayon::prelude::*;
use std::ops::Range;

const WHAT: &str = "focus stack (alignment)";

/// What is fitted.
#[derive(Clone, Copy)]
pub(crate) enum Model {
    /// a frame onto its neighbour
    Chain(Fit),
    /// two frames, with blur and light as a factor
    Tie(Comparison),
}

/// The samples of the reference that are looked at (never the outermost pixels).
#[derive(Clone, Copy)]
pub(crate) enum Over {
    /// every `n`-th, in one sum
    All(usize),
    /// all, with a sum for each of the parts (across, down)
    Parts(usize, usize),
}

/// Level `m.1` of a frame compared with level `r.1` of what it is laid onto.
#[derive(Clone, Copy)]
pub(crate) struct Ask<'a> {
    pub r: (&'a Levels, usize),
    pub m: (&'a Levels, usize),
    pub model: Model,
    /// values between these count
    pub lo: f32,
    pub hi: f32,
    pub over: Over,
}

impl<'a> Ask<'a> {
    pub fn reference(&self) -> &'a Img {
        &self.r.0.img[self.r.1]
    }
    pub fn frame(&self) -> &'a Img {
        &self.m.0.img[self.m.1]
    }
    pub fn centre(&self) -> &'a Centre {
        &self.r.0.centre[self.r.1]
    }
    pub fn copies(&self) -> [(&'a Copies, usize); 2] {
        [(&self.r.0.copies, self.r.1), (&self.m.0.copies, self.m.1)]
    }

    /// The rectangles (across, down) with a sum of their own, and the distance of the samples.
    pub fn parts(&self) -> (Vec<(Range<usize>, Range<usize>)>, usize) {
        let (w, h) = (self.reference().w, self.reference().h);
        let span = |k: usize, of: usize, size: usize| 1 + (size - 2) * k / of..1 + (size - 2) * (k + 1) / of;
        match self.over {
            Over::All(step) => (vec![(1..w - 1, 1..h - 1)], step),
            Over::Parts(pw, ph) => ((0..pw * ph).map(|k| (span(k % pw, pw, w), span(k / pw, ph, h))).collect(), 1),
        }
    }

    fn samples(&self) -> usize {
        let step = if let Over::All(n) = self.over { n } else { 1 };
        self.reference().p.len() / (step * step)
    }

    fn too_small(&self) -> bool {
        let r = self.reference();
        r.w < 3 || r.h < 3
    }

    /// The sums on the processor.
    fn sums(&self) -> Vec<Sums> {
        match &self.model {
            Model::Chain(f) => self.gathered(f),
            Model::Tie(f) => self.gathered(f),
        }
    }

    fn gathered<M: merge_core::align::Motion>(&self, f: &M) -> Vec<Sums> {
        let (parts, step) = self.parts();
        let part = |xs: Range<usize>, ys: Range<usize>| gather(self.reference(), self.frame(), f, self.centre(), self.lo, self.hi, xs, ys, step);
        if let Over::Parts(..) = self.over {
            return parts.into_par_iter().map(|(xs, ys)| part(xs, ys)).collect();
        }
        let (xs, ys) = parts[0].clone();
        let rows: Vec<Sums> = ys.into_par_iter().step_by(step).map(|y| part(xs.clone(), y..y + 1)).collect();
        let mut all = Sums::new(f.parameters());
        rows.iter().for_each(|r| all.add(r));
        vec![all]
    }
}

/// Fewer samples than this are added up on the processor before the card has answered.
const WORTH_A_TRIP: usize = 20_000;

/// Who adds up. A card that fails in the middle of a fit leaves that very sum to the processor; the fit goes on.
pub(crate) struct Comparer {
    trust: Trust,
    room: Option<Room>,
    /// sums the card delivered, and samples from which it is asked (tests: 0)
    pub delivered: usize,
    pub worth: usize,
    /// how the frames of a synthetic stack really lie: what comes after the alignment is measured without its errors
    #[cfg(test)]
    pub known: Option<Vec<crate::geometry::Breathing>>,
}

impl Comparer {
    pub fn of_the_session() -> Comparer {
        Comparer { trust: Trust::of_the_session(), room: None, delivered: 0, worth: WORTH_A_TRIP, #[cfg(test)] known: None }
    }

    /// Everything on the processor.
    #[cfg(test)]
    pub fn processor() -> Comparer {
        Comparer { trust: Trust::none(), ..Comparer::of_the_session() }
    }

    /// Per ask the sum of each of its parts.
    pub fn sums(&mut self, asks: &[Ask]) -> Vec<Vec<Sums>> {
        while self.trust.may_compute() && asks.iter().map(Ask::samples).sum::<usize>() >= self.worth {
            let mut failed = pools::GpuError::Unavailable;
            match pools::compute_path::on_card(pools::Stage::FocusStack, || crate::compare_card::sums(asks, &mut self.room).map_err(|e| failed = e).ok()).ok_or(failed) {
                Ok(sums) => {
                    self.delivered += 1;
                    return sums;
                }
                Err(e) => self.trust.failed(&e, WHAT),
            }
        }
        let few = asks.iter().map(Ask::samples).sum::<usize>() < self.worth;
        let _step = pools::compute_path::on_processor(pools::Stage::FocusStack, few.then_some(pools::compute_path::Cause::Planned("few samples of an alignment")));
        asks.iter().map(Ask::sums).collect()
    }

    /// Gauss-Newton with Huber weights, at most `steps` steps, for all `asks` side by side.
    pub fn refine(&mut self, asks: &mut [Ask], steps: usize) {
        let mut open: Vec<usize> = (0..asks.len()).filter(|&i| !asks[i].too_small()).collect();
        for _ in 0..steps {
            if open.is_empty() {
                break;
            }
            let now: Vec<Ask> = open.iter().map(|&i| asks[i]).collect();
            let sums = self.sums(&now);
            open = open.into_iter().zip(sums).filter(|(i, s)| {
                let c = asks[*i].centre();
                !match &mut asks[*i].model {
                    Model::Chain(f) => advance(&s[0], f, c),
                    Model::Tie(f) => advance(&s[0], f, c),
                }
            }).map(|(i, _)| i).collect();
        }
    }
}
