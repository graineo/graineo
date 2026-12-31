//! Where an export job computed: on the graphics card, on the processor, or partly on both, and why the processor.
//!
//! One place for the answer (export diagnosis, `timings.log` and the export message): the session-wide reasons are
//! read from the switches that decide them ([`crate::gpu_allowed`] and its parts, [`crate::exec::mode`]); the
//! per-job reasons are noted where the decision falls (the card's turn in [`crate::card`], the memory checks in
//! [`crate::gpu_fits_memory`] and [`crate::gpu_ledger`], caught GPU errors). Only work of [`Purpose::Export`] is
//! counted, so a preview computed meanwhile does not count for the export.
//!
//! Use: [`Watch::start`] before a photo, [`Watch::finish`] after it.
//!
//! Finer than the whole job is the list of the computing steps ([`steps`]): every stage that ran on the processor, with
//! its reason and time, for every purpose.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::card::Purpose;

mod steps;
pub use steps::{all, cause, collect, first_seen, on_card, on_processor, ran, refusal, refuse, sheet, since, Cause, Row, Sheet, Step, Way};

/// Why work computed on the processor although a graphics card path exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// `GRAINEO_EXEC=reference`: every stage on the processor (bit-exact reference)
    Reference,
    /// the window draws with a software renderer ("without graphics card")
    Software,
    /// no adapter is safe to compute on
    NoSafeAdapter,
    /// the session gave up the card: lost again and again on every adapter it may use ([`crate::gpu_health`])
    DeviceLost,
    /// the card was lost (or did not answer) during this job; the next job opens a new device
    CardReset,
    /// setting "use graphics card" off (or `GRAINEO_GPU=0`)
    SettingOff,
    /// no usable graphics card (no adapter, or the device could not be opened)
    NoCard,
    /// the card was busy longer than the patience of the card's turn
    CardBusy,
    /// the job did not fit into the card's memory (memory share, learnt ceiling, memory book)
    Memory,
    /// the card reported an error; the processor computed the work again
    GpuError,
    /// with the chosen method no stage of this photo has a graphics card path (e.g. the reference path for Sigma)
    NoCardStage,
}

impl Reason {
    /// Short English key for logs.
    pub fn key(self) -> &'static str {
        match self {
            Reason::Reference => "reference-mode",
            Reason::Software => "software-renderer",
            Reason::NoSafeAdapter => "no-safe-adapter",
            Reason::DeviceLost => "device-lost",
            Reason::CardReset => "card-reset",
            Reason::SettingOff => "setting-off",
            Reason::NoCard => "no-card",
            Reason::CardBusy => "card-busy-20s",
            Reason::Memory => "memory-budget",
            Reason::GpuError => "gpu-error",
            Reason::NoCardStage => "no-card-stage",
        }
    }

    /// Would the user expect the card here (the reason is not his own choice or the nature of the photo)?
    pub fn unexpected(self) -> bool {
        !matches!(self, Reason::Reference | Reason::SettingOff | Reason::NoCardStage | Reason::Software)
    }

    const ALL: [Reason; 11] = [
        Reason::Reference,
        Reason::Software,
        Reason::NoSafeAdapter,
        Reason::DeviceLost,
        Reason::CardReset,
        Reason::SettingOff,
        Reason::NoCard,
        Reason::CardBusy,
        Reason::Memory,
        Reason::GpuError,
        Reason::NoCardStage,
    ];
}

/// Per-job processor fallbacks of export work, counted by reason (index = position in [`Reason::ALL`]).
static FALLBACKS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
/// Card turns granted to export work.
static CARD_TURNS: AtomicU64 = AtomicU64::new(0);

fn index(r: Reason) -> usize {
    Reason::ALL.iter().position(|x| *x == r).unwrap_or(0)
}

/// A job of this thread computes on the processor for `r` (counted for export work only).
pub fn note_fallback(r: Reason) {
    note_fallback_for(crate::card::purpose(), r);
}

/// [`note_fallback`] with the purpose of the job.
pub fn note_fallback_for(p: Purpose, r: Reason) {
    steps::noted(r);
    if p == Purpose::Export {
        FALLBACKS[index(r)].fetch_add(1, Ordering::Relaxed);
    }
}

/// Work of this thread ran on the card outside the card's turn (the Merrill noise reduction).
pub fn note_card_work() {
    note_card(crate::card::purpose());
}

/// The card's turn was granted to a job of purpose `p`.
pub(crate) fn note_card(p: Purpose) {
    if p == Purpose::Export {
        CARD_TURNS.fetch_add(1, Ordering::Relaxed);
    }
}

/// The reason why the whole session computes on the processor, `None` when the card may be used. Never opens a
/// device.
pub fn session_reason() -> Option<Reason> {
    if crate::exec::mode() == crate::Exec::Reference {
        return Some(Reason::Reference);
    }
    if crate::software_render() {
        return Some(Reason::Software);
    }
    if crate::no_safe_adapter() {
        return Some(Reason::NoSafeAdapter);
    }
    if crate::gpu::lost() {
        return Some(Reason::DeviceLost);
    }
    if !crate::gpu_allowed() {
        return Some(Reason::SettingOff);
    }
    if crate::gpu_device::failed() {
        return Some(Reason::NoCard);
    }
    None
}

/// Where one job computed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// some of its work ran on the card
    pub card: bool,
    /// why (some of) its work ran on the processor; empty = all on the card
    pub reasons: Vec<Reason>,
    /// the computing steps of export work meanwhile ([`steps`]), card and processor
    pub steps: Vec<Row>,
}

impl Outcome {
    /// `card`, `cpu` or `card+cpu`.
    pub fn path(&self) -> &'static str {
        match (self.card, self.reasons.is_empty()) {
            (true, true) => "card",
            (true, false) => "card+cpu",
            (false, _) => "cpu",
        }
    }

    /// The reasons as `a,b` (`-` when none).
    pub fn reason_keys(&self) -> String {
        if self.reasons.is_empty() {
            return "-".into();
        }
        self.reasons.iter().map(|r| r.key()).collect::<Vec<_>>().join(",")
    }

    /// The first reason the user would not expect (see [`Reason::unexpected`]).
    pub fn unexpected(&self) -> Option<Reason> {
        self.reasons.iter().copied().find(|r| r.unexpected())
    }
}

/// Watches one export job (see the module documentation).
pub struct Watch {
    fallbacks: [u64; 11],
    turns: u64,
    errors: u64,
    losses: u64,
    steps: Vec<Row>,
}

impl Watch {
    pub fn start() -> Watch {
        Watch { fallbacks: std::array::from_fn(|i| FALLBACKS[i].load(Ordering::Relaxed)), turns: CARD_TURNS.load(Ordering::Relaxed), errors: crate::gpu_errors(), losses: crate::gpu_health::losses(), steps: all() }
    }

    /// Where the job computed since [`Watch::start`].
    pub fn finish(&self) -> Outcome {
        let turns = CARD_TURNS.load(Ordering::Relaxed) - self.turns;
        let mut reasons: Vec<Reason> = Reason::ALL.iter().copied().filter(|r| FALLBACKS[index(*r)].load(Ordering::Relaxed) > self.fallbacks[index(*r)]).collect();
        // a loss or a timeout during the job (the card came back for the next one; given up: the session reason)
        if crate::gpu_health::losses() > self.losses && !crate::gpu::lost() {
            reasons.push(Reason::CardReset);
        } else if crate::gpu_errors() > self.errors && !crate::gpu::lost() && !reasons.contains(&Reason::GpuError) {
            // caught GPU errors (any purpose: they are global)
            reasons.push(Reason::GpuError);
        }
        let steps = since(&self.steps).into_iter().filter(|r| r.purpose == Purpose::Export).collect();
        Outcome { steps, ..combine(turns > 0, session_reason(), reasons) }
    }
}

/// The outcome from card use, the session reason and the per-job reasons. Pure (tests).
pub fn combine(card: bool, session: Option<Reason>, mut reasons: Vec<Reason>) -> Outcome {
    if let Some(s) = session {
        if !reasons.contains(&s) {
            reasons.insert(0, s);
        }
    }
    if !card && reasons.is_empty() {
        reasons.push(Reason::NoCardStage);
    }
    Outcome { card, reasons, steps: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes() {
        assert_eq!(combine(true, None, vec![]).path(), "card");
        let o = combine(false, None, vec![]);
        assert_eq!((o.path(), o.reason_keys().as_str()), ("cpu", "no-card-stage"));
        assert_eq!(o.unexpected(), None);
        let o = combine(true, None, vec![Reason::Memory]);
        assert_eq!((o.path(), o.reason_keys().as_str(), o.unexpected()), ("card+cpu", "memory-budget", Some(Reason::Memory)));
        let o = combine(false, Some(Reason::DeviceLost), vec![Reason::GpuError]);
        assert_eq!(o.reason_keys(), "device-lost,gpu-error");
        assert_eq!(combine(false, Some(Reason::SettingOff), vec![]).unexpected(), None);
    }

    #[test]
    fn only_export_work_counts() {
        let w = Watch { fallbacks: std::array::from_fn(|i| FALLBACKS[i].load(Ordering::Relaxed)), turns: CARD_TURNS.load(Ordering::Relaxed), errors: u64::MAX, losses: u64::MAX, steps: Vec::new() };
        note_fallback_for(Purpose::Display, Reason::CardBusy);
        note_card(Purpose::Display);
        assert!(FALLBACKS[index(Reason::CardBusy)].load(Ordering::Relaxed) == w.fallbacks[index(Reason::CardBusy)]);
        note_fallback_for(Purpose::Export, Reason::CardBusy);
        note_card(Purpose::Export);
        assert!(FALLBACKS[index(Reason::CardBusy)].load(Ordering::Relaxed) > w.fallbacks[index(Reason::CardBusy)]);
        assert!(CARD_TURNS.load(Ordering::Relaxed) > w.turns);
    }
}
