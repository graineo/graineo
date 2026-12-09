//! The memory book of the compute device: every image-sized buffer that lives longer than one stage books its bytes
//! here, against one budget ([`crate::GpuDevice::budget`]).
//!
//! Before, five places kept their own accounts next to [`crate::GpuDevice::fits`], which only checked one request
//! against the budget: the resident images of the Sigma output (4 images / 1 GB), the inputs of the Quattro chain,
//! the idle buffers of the buffer pools (a share of the memory), the resident detail stage of other RAW formats
//! (no account at all) and the images of the card chain. Together they could exceed the card's memory without any of
//! them noticing.
//!
//! Now:
//! - A buffer books its bytes in a [`Class`] and gets a [`Booking`]; dropping the booking gives the bytes back.
//! - [`Ledger::book`] (and `fits`) make room first: owners of resting buffers (resident images, idle pool buffers)
//!   register an [`Evict`] and give back their least recently used buffer, across all owners, until the request fits.
//! - What does not fit even then is refused: the caller computes on the processor instead of the card running out of
//!   memory.
//! - `GRAINEO_GPU_TIMING=1` writes the state after every eviction and refusal (`gpu memory: …`); [`Ledger::report`]
//!   gives it as text.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

/// What a booked buffer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// an input kept on the card between jobs (Sigma base, Quattro inputs, detail stage of other formats)
    Resident = 0,
    /// images of a running chain ([`crate::GpuImage`])
    Work = 1,
    /// idle buffers of the buffer pools
    Pool = 2,
}

const CLASSES: usize = 3;
const NAMES: [&str; CLASSES] = ["resident", "work", "pool"];

/// An owner of resting buffers that can give them back.
pub trait Evict: Send + Sync {
    /// When its least recently used resting buffer was used last (`None`: nothing to give back right now).
    fn oldest(&self) -> Option<Instant>;
    /// Gives back that buffer; the bytes it freed (0 when it was busy meanwhile).
    fn evict_oldest(&self) -> u64;
}

/// The bytes of one buffer in the book; given back on drop.
pub struct Booking {
    ledger: Arc<Inner>,
    class: Class,
    bytes: u64,
}

impl Booking {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for Booking {
    fn drop(&mut self) {
        self.ledger.used[self.class as usize].fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for Booking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Booking({:?}, {} bytes)", self.class, self.bytes)
    }
}

struct Inner {
    budget: u64,
    used: [AtomicU64; CLASSES],
    owners: Mutex<Vec<(&'static str, Weak<dyn Evict>)>>,
    /// one eviction round at a time (an owner's `evict_oldest` may book again)
    evicting: Mutex<()>,
    refused: AtomicU64,
    evicted: AtomicU64,
}

/// The book of one device.
#[derive(Clone)]
pub struct Ledger(Arc<Inner>);

impl Ledger {
    pub fn new(budget: u64) -> Ledger {
        Ledger(Arc::new(Inner { budget, used: Default::default(), owners: Mutex::new(Vec::new()), evicting: Mutex::new(()), refused: AtomicU64::new(0), evicted: AtomicU64::new(0) }))
    }

    pub fn budget(&self) -> u64 {
        self.0.budget
    }

    /// Bytes booked in all classes.
    pub fn used(&self) -> u64 {
        self.0.used.iter().map(|u| u.load(Ordering::Relaxed)).sum()
    }

    /// Bytes booked in `class`.
    pub fn used_in(&self, class: Class) -> u64 {
        self.0.used[class as usize].load(Ordering::Relaxed)
    }

    /// Registers an owner of resting buffers (kept as long as the caller keeps its `Arc`).
    pub fn register(&self, name: &'static str, owner: &Arc<dyn Evict>) {
        let mut o = self.0.owners.lock().unwrap_or_else(|e| e.into_inner());
        o.retain(|(_, w)| w.strong_count() > 0);
        o.push((name, Arc::downgrade(owner)));
    }

    /// Makes room for `bytes` more by giving back resting buffers, least recently used first across all owners;
    /// `true` when they fit then.
    pub fn make_room(&self, bytes: u64) -> bool {
        if self.used().saturating_add(bytes) <= self.0.budget {
            return true;
        }
        if bytes > self.0.budget {
            return false;
        }
        // an owner evicting books nothing, but a nested request (from an owner's lock) must not wait for this round
        let Ok(_round) = self.0.evicting.try_lock() else { return self.used().saturating_add(bytes) <= self.0.budget };
        while self.used().saturating_add(bytes) > self.0.budget {
            let owners: Vec<(&'static str, Arc<dyn Evict>)> = self.0.owners.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|(n, w)| w.upgrade().map(|o| (*n, o))).collect();
            let Some((name, oldest)) = owners.iter().filter_map(|(n, o)| o.oldest().map(|t| (*n, t, o))).min_by_key(|(_, t, _)| *t).map(|(n, _, o)| (n, o.clone())) else { break };
            let freed = oldest.evict_oldest();
            if freed == 0 {
                // busy right now: nothing else of it this round
                break;
            }
            self.0.evicted.fetch_add(1, Ordering::Relaxed);
            if crate::gpu_timing::enabled() {
                eprintln!("[{}] gpu memory: evicted {} MB of {name}; {}", crate::gpu_timing::stamp(), freed >> 20, self.report());
            }
        }
        self.used().saturating_add(bytes) <= self.0.budget
    }

    /// Books `bytes` in `class` after making room; `None` when they do not fit (the caller computes on the processor).
    pub fn book(&self, class: Class, bytes: u64) -> Option<Booking> {
        if !self.make_room(bytes) {
            self.0.refused.fetch_add(1, Ordering::Relaxed);
            crate::compute_path::note_fallback(crate::compute_path::Reason::Memory);
            if crate::gpu_timing::enabled() {
                eprintln!("[{}] gpu memory: refused {} MB {}; {}", crate::gpu_timing::stamp(), bytes >> 20, NAMES[class as usize], self.report());
            }
            return None;
        }
        Some(self.book_anyway(class, bytes))
    }

    /// Books `bytes` without checking (a buffer that exists already, e.g. handed over by another stage).
    pub fn book_anyway(&self, class: Class, bytes: u64) -> Booking {
        self.0.used[class as usize].fetch_add(bytes, Ordering::Relaxed);
        Booking { ledger: self.0.clone(), class, bytes }
    }

    /// The state as one line: `used/budget MB (resident …, work …, pool …), evicted n, refused n`.
    pub fn report(&self) -> String {
        let mb = |c: usize| self.0.used[c].load(Ordering::Relaxed) >> 20;
        format!(
            "{}/{} MB (resident {}, work {}, pool {}), evicted {}, refused {}",
            self.used() >> 20,
            self.0.budget >> 20,
            mb(0),
            mb(1),
            mb(2),
            self.0.evicted.load(Ordering::Relaxed),
            self.0.refused.load(Ordering::Relaxed)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Owner {
        ledger: Ledger,
        kept: Mutex<Vec<(Instant, Booking)>>,
    }

    impl Evict for Owner {
        fn oldest(&self) -> Option<Instant> {
            self.kept.lock().unwrap().iter().map(|(t, _)| *t).min()
        }
        fn evict_oldest(&self) -> u64 {
            let mut k = self.kept.lock().unwrap();
            let Some(i) = k.iter().enumerate().min_by_key(|(_, (t, _))| *t).map(|(i, _)| i) else { return 0 };
            k.remove(i).1.bytes()
        }
    }

    #[test]
    fn books_evicts_least_recent_across_owners_and_refuses() {
        let l = Ledger::new(100);
        let a = Arc::new(Owner { ledger: l.clone(), kept: Mutex::new(Vec::new()) });
        let b = Arc::new(Owner { ledger: l.clone(), kept: Mutex::new(Vec::new()) });
        let (ad, bd): (Arc<dyn Evict>, Arc<dyn Evict>) = (a.clone(), b.clone());
        l.register("a", &ad);
        l.register("b", &bd);
        let t0 = Instant::now();
        a.kept.lock().unwrap().push((t0, a.ledger.book(Class::Resident, 40).unwrap()));
        b.kept.lock().unwrap().push((t0 + std::time::Duration::from_millis(1), b.ledger.book(Class::Pool, 40).unwrap()));
        assert_eq!(l.used(), 80);
        // 30 more: the oldest (a's) goes
        let w = l.book(Class::Work, 30).unwrap();
        assert_eq!((a.kept.lock().unwrap().len(), b.kept.lock().unwrap().len()), (0, 1));
        assert_eq!(l.used(), 70);
        // more than the budget: refused, nothing evicted for it
        assert!(l.book(Class::Work, 101).is_none());
        // 60 more: b's goes, then still too much → refused
        assert!(l.book(Class::Work, 80).is_none());
        assert_eq!(b.kept.lock().unwrap().len(), 0);
        drop(w);
        assert_eq!(l.used(), 0);
        assert!(l.report().contains("refused 2"));
    }
}
