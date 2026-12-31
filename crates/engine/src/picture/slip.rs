//! The slip of one picture: the computing steps it really took ([`pools::compute_path::collect`]), where each one ran and
//! why not on the card.
//!
//! It names every step of the thread that made the picture and of the pools it handed work to. Not on it: what other
//! threads computed for it (Sigma's base from the job that made it for the view, the neural denoising on its own
//! threads, a step inside the film's own pool, which takes no sheet along); those are only in the list of the session.
//! The film simulation itself is counted in neither.

use pools::compute_path::{Row, Way};
use pools::Stage;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Slip(pub Vec<Row>);

impl Slip {
    /// The steps the card was meant to compute and did not.
    pub fn evaded(&self) -> impl Iterator<Item = &Row> {
        self.0.iter().filter(|r| r.way == Way::Evaded)
    }

    pub fn of(&self, stage: Stage) -> impl Iterator<Item = &Row> {
        self.0.iter().filter(move |r| r.stage == stage)
    }
}
