//! The list of computing steps: every step that ran on the processor instead of the card, with its named reason, how
//! often and how long, and the card's share beside it. The program keeps the list itself while it computes.
//!
//! Three ways ([`Way`]): on the card; on the processor as planned (nothing is wrong: a setting, the kind of photo, a
//! step without a card path); on the processor although the card was planned ([`Cause::Evaded`]: no room, busy, an error).
//!
//! Where a stage tries the card, [`on_card`] is around the attempt and counts it when it delivered. Where the
//! processor computes a stage that has a card path, [`on_processor`] is held for exactly that work. The reason is given by
//! the place that decides; a place that only learns "the card did not take it" gives `None`, and the reason is the
//! one noted since the attempt began ([`refuse`], [`super::note_fallback`]) or the state of the session.
//!
//! A stage inside the same stage is not counted again (the look stage and its colour mixer), a different stage inside
//! is: the times of different stages may overlap and are not to be added up. The time of a stage on the card is that of the
//! whole attempt as the caller waited for it (turn, upload, read back).
//!
//! The steps of one picture alone: [`collect`]. Its sheet belongs to the thread and is taken along where the work changes
//! to a pool ([`crate::Turn`], otherwise [`sheet`]); work on another thread without it is only in the list of the session.
//!
//! Cost: two clock readings and one short lock per stage and picture, nothing per pixel (test `the_list_costs_nothing`).

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sysdirs::clock::Instant;

use super::Reason;
use crate::card::Purpose;
use crate::exec::Stage;

/// Why a stage with a card path computes on the processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cause {
    /// decided before: this picture, these settings or this session compute here on the processor
    Planned(&'static str),
    /// the card was meant to compute and did not
    Evaded(&'static str),
}

impl Cause {
    pub fn text(self) -> &'static str {
        match self {
            Cause::Planned(t) | Cause::Evaded(t) => t,
        }
    }
}

impl From<Reason> for Cause {
    fn from(r: Reason) -> Cause {
        if r.unexpected() { Cause::Evaded(r.key()) } else { Cause::Planned(r.key()) }
    }
}

/// Where a step ran and whether that was the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Way {
    Card,
    Processor,
    Evaded,
}

impl Way {
    pub fn key(self) -> &'static str {
        match self {
            Way::Card => "card",
            Way::Processor => "processor (planned)",
            Way::Evaded => "processor (card planned)",
        }
    }
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub stage: Stage,
    pub way: Way,
    /// empty for the card
    pub reason: &'static str,
    /// what the picture was for (screen, export, work ahead)
    pub purpose: Purpose,
    pub count: u64,
    pub total: Duration,
}

impl Row {
    fn same(&self, o: &Row) -> bool {
        (self.stage, self.way, self.reason, self.purpose) == (o.stage, o.way, o.reason, o.purpose)
    }

    /// `Look: processor (planned), slider picture (option key), Display, 3 times, 41 ms`
    pub fn line(&self) -> String {
        let reason = if self.reason.is_empty() { String::new() } else { format!(", {}", self.reason) };
        let times = if self.count == 1 { "once".to_string() } else { format!("{} times", self.count) };
        format!("{:?}: {}{reason}, {:?}, {times}, {:.0} ms", self.stage, self.way.key(), self.purpose, self.total.as_secs_f64() * 1e3)
    }
}

struct Entry {
    row: Row,
    /// handed to the log already ([`first_seen`])
    told: bool,
}

/// The one list of the session. Its keys are fixed texts of the program, so it stays short.
static LIST: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

thread_local! {
    /// the stages this thread is in (one bit each)
    static INSIDE: Cell<u32> = const { Cell::new(0) };
    /// the picture this thread computes ([`collect`])
    static SHEET: RefCell<Option<Sheet>> = const { RefCell::new(None) };
    /// why the card did not take a stage, noted since its last attempt began; the last place: for whatever stage asks next
    static REFUSED: Cell<[Option<Cause>; STAGES + 1]> = const { Cell::new([None; STAGES + 1]) };
}

/// Where the steps of one picture are written besides the list of the session.
#[derive(Clone, Default)]
pub struct Sheet(Option<Arc<Mutex<Vec<Row>>>>);

/// The sheet of the picture this thread computes, to go along to another thread ([`Sheet::with`]).
pub fn sheet() -> Sheet {
    SHEET.with(|s| s.borrow().clone()).unwrap_or_default()
}

impl Sheet {
    /// Runs `f` on this thread as part of the picture of this sheet.
    pub fn with<R>(self, f: impl FnOnce() -> R) -> R {
        /// puts the previous sheet back, also when `f` panics
        struct Back(Option<Sheet>);
        impl Drop for Back {
            fn drop(&mut self) {
                let before = self.0.take();
                SHEET.with(|s| *s.borrow_mut() = before);
            }
        }
        let _back = Back(SHEET.with(|s| s.replace(Some(self))));
        f()
    }

    fn write(&self, row: &Row) {
        if let Some(rows) = &self.0 {
            count(&mut rows.lock().unwrap_or_else(|e| e.into_inner()), row);
        }
    }
}

/// Runs `f` and returns the steps it took beside its result. Inside another collection the steps count for both.
pub fn collect<R>(f: impl FnOnce() -> R) -> (R, Vec<Row>) {
    let outer = sheet();
    let own = Arc::new(Mutex::new(Vec::new()));
    let r = Sheet(Some(own.clone())).with(f);
    let mut rows = std::mem::take(&mut *own.lock().unwrap_or_else(|e| e.into_inner()));
    rows.iter().for_each(|row| outer.write(row));
    sort(&mut rows);
    (r, rows)
}

fn count(rows: &mut Vec<Row>, row: &Row) {
    match rows.iter_mut().find(|r| r.same(row)) {
        Some(r) => {
            r.count += row.count;
            r.total += row.total;
        }
        None => rows.push(*row),
    }
}

fn sort(rows: &mut [Row]) {
    rows.sort_by_key(|r| (r.stage as u32, r.way, r.reason));
}

/// Number of stages ([`Stage`] in the order of its declaration, [`Stage::RawDetail`] the last).
const STAGES: usize = Stage::RawDetail as usize + 1;
const _: () = assert!(STAGES <= u32::BITS as usize);

fn set_refused(place: usize, c: Option<Cause>) {
    REFUSED.with(|r| {
        let mut all = r.get();
        all[place] = c;
        r.set(all);
    });
}

fn bit(s: Stage) -> u32 {
    1 << s as u32
}

fn list() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    LIST.lock().unwrap_or_else(|e| e.into_inner())
}

fn add(stage: Stage, way: Way, reason: &'static str, time: Duration) {
    let row = Row { stage, way, reason, purpose: crate::card::purpose(), count: 1, total: time };
    sheet().write(&row);
    let mut l = list();
    match l.iter_mut().find(|e| e.row.same(&row)) {
        Some(e) => {
            e.row.count += 1;
            e.row.total += time;
        }
        None => l.push(Entry { row, told: false }),
    }
}

/// The card does not take `stage` for this picture, for `cause`; the processor's [`on_processor`] on this thread names it.
pub fn refuse(stage: Stage, cause: Cause) {
    set_refused(stage as usize, Some(cause));
}

/// A fallback inside a job on the card (memory, turn, error): the stage it belongs to asks for it next.
pub(super) fn noted(r: Reason) {
    set_refused(STAGES, Some(r.into()));
}

/// The refusal noted for `stage` on this thread, once.
pub fn refusal(stage: Stage) -> Option<Cause> {
    let all = REFUSED.with(|r| r.get());
    let place = [stage as usize, STAGES].into_iter().find(|&i| all[i].is_some())?;
    set_refused(place, None);
    all[place]
}

/// Why `stage` computes on the processor when the place itself does not know: the session, the plan of the stage
/// ([`crate::exec`]), the refusal noted, else a card that did not deliver.
pub fn cause(stage: Stage) -> Cause {
    let noted = refusal(stage);
    if let Some(r) = super::session_reason() {
        return r.into();
    }
    if !crate::exec::stage(stage) {
        return Cause::Planned("stage planned on the processor");
    }
    noted.unwrap_or(Cause::Evaded("card did not deliver"))
}

/// Counts for one stage of one picture until dropped. Bound to its thread.
#[must_use = "held for the work it measures"]
pub struct Step {
    /// `None`: inside the same stage already
    work: Option<(Stage, Way, &'static str, Instant)>,
    _thread: PhantomData<*const ()>,
}

fn enter(stage: Stage) -> bool {
    INSIDE.with(|i| {
        let free = i.get() & bit(stage) == 0;
        i.set(i.get() | bit(stage));
        free
    })
}

fn leave(stage: Stage) {
    INSIDE.with(|i| i.set(i.get() & !bit(stage)));
}

impl Drop for Step {
    fn drop(&mut self) {
        if let Some((stage, way, reason, since)) = self.work.take() {
            leave(stage);
            add(stage, way, reason, since.elapsed());
        }
    }
}

/// The processor computes `stage` from here until the result is dropped, for `cause` (`None`: the refusal noted, or
/// the state of the session).
pub fn on_processor(stage: Stage, cause: Option<Cause>) -> Step {
    let work = enter(stage).then(|| {
        let cause = cause.unwrap_or_else(|| self::cause(stage));
        let way = if matches!(cause, Cause::Planned(_)) { Way::Processor } else { Way::Evaded };
        (stage, way, cause.text(), Instant::now())
    });
    Step { work, _thread: PhantomData }
}

/// `run` tries `stage` on the card: counted when it delivers, otherwise its reason stays noted for the
/// [`on_processor`] that follows.
pub fn on_card<T>(stage: Stage, run: impl FnOnce() -> Option<T>) -> Option<T> {
    if !enter(stage) {
        return run();
    }
    /// leaves the stage also when `run` panics
    struct Out(Stage);
    impl Drop for Out {
        fn drop(&mut self) {
            leave(self.0);
        }
    }
    let out = Out(stage);
    set_refused(stage as usize, None);
    set_refused(STAGES, None);
    let since = Instant::now();
    let done = run();
    drop(out);
    if done.is_some() {
        add(stage, Way::Card, "", since.elapsed());
    }
    done
}

/// A step whose way is known only afterwards (the Merrill noise reduction reports whether it used the card).
pub fn ran(stage: Stage, cause: Option<Cause>, time: Duration) {
    match cause {
        None => add(stage, Way::Card, "", time),
        Some(Cause::Planned(t)) => add(stage, Way::Processor, t, time),
        Some(Cause::Evaded(t)) => add(stage, Way::Evaded, t, time),
    }
}

/// The list so far, by stage and way.
pub fn all() -> Vec<Row> {
    let mut v: Vec<Row> = list().iter().map(|e| e.row).collect();
    sort(&mut v);
    v
}

/// What came to the list since `before` was taken ([`all`]).
pub fn since(before: &[Row]) -> Vec<Row> {
    all()
        .into_iter()
        .filter_map(|r| {
            let (count, total) = before.iter().find(|b| b.same(&r)).map_or((0, Duration::ZERO), |b| (b.count, b.total));
            (r.count > count).then(|| Row { count: r.count - count, total: r.total.saturating_sub(total), ..r })
        })
        .collect()
}

/// The processor's lines that appeared for the first time in this session, each handed out once (for the log).
pub fn first_seen() -> Vec<Row> {
    list().iter_mut().filter_map(|e| (e.row.way != Way::Card && !std::mem::replace(&mut e.told, true)).then_some(e.row)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stages no other test of this crate counts, so tests running beside each other do not disturb the numbers.
    fn row(stage: Stage, way: Way, reason: &str) -> Option<Row> {
        all().into_iter().find(|r| r.stage == stage && r.way == way && r.reason == reason)
    }

    #[test]
    fn three_ways_with_their_reasons() {
        assert_eq!(on_card(Stage::Aesthetic, || Some(7)), Some(7));
        assert_eq!(row(Stage::Aesthetic, Way::Card, "").unwrap().count, 1);
        drop(on_processor(Stage::Aesthetic, Some(Cause::Planned("test plan"))));
        assert_eq!(row(Stage::Aesthetic, Way::Processor, "test plan").unwrap().count, 1);
        // a refusal noted by the attempt names the processor's work after it
        assert!(on_card(Stage::Aesthetic, || {
            refuse(Stage::Aesthetic, Cause::Evaded("test refusal"));
            None::<()>
        })
        .is_none());
        drop(on_processor(Stage::Aesthetic, refusal(Stage::Aesthetic)));
        assert_eq!(row(Stage::Aesthetic, Way::Evaded, "test refusal").unwrap().count, 1);
        assert_eq!(refusal(Stage::Aesthetic), None, "asked for once");
    }

    #[test]
    fn a_refusal_belongs_to_its_stage() {
        refuse(Stage::Depth, Cause::Planned("mine"));
        assert_eq!(refusal(Stage::SceneClasses), None);
        assert_eq!(refusal(Stage::Depth), Some(Cause::Planned("mine")));
        // a fallback inside a job belongs to whoever asks next
        noted(Reason::Memory);
        assert_eq!(refusal(Stage::Depth), Some(Cause::Evaded("memory-budget")));
        // an attempt forgets what was noted before it
        noted(Reason::Memory);
        assert!(on_card(Stage::Depth, || None::<()>).is_none());
        assert_eq!(refusal(Stage::Depth), None);
    }

    #[test]
    fn a_stage_inside_itself_counts_once() {
        {
            let _outer = on_processor(Stage::Resize, Some(Cause::Planned("outer")));
            drop(on_processor(Stage::Resize, Some(Cause::Planned("inner"))));
            on_card(Stage::Resize, || Some(()));
            drop(on_processor(Stage::ClassicChain, Some(Cause::Planned("another stage inside"))));
        }
        assert_eq!(row(Stage::Resize, Way::Processor, "outer").unwrap().count, 1);
        assert!(row(Stage::Resize, Way::Processor, "inner").is_none() && row(Stage::Resize, Way::Card, "").is_none());
        assert_eq!(row(Stage::ClassicChain, Way::Processor, "another stage inside").unwrap().count, 1);
        // and the stage is free again
        drop(on_processor(Stage::Resize, Some(Cause::Planned("later"))));
        assert_eq!(row(Stage::Resize, Way::Processor, "later").unwrap().count, 1);
    }

    #[test]
    fn differences_and_first_lines() {
        let before = all();
        drop(on_processor(Stage::FocusStack, Some(Cause::Planned("first line"))));
        drop(on_processor(Stage::FocusStack, Some(Cause::Planned("first line"))));
        let new: Vec<Row> = since(&before).into_iter().filter(|r| r.stage == Stage::FocusStack).collect();
        assert_eq!((new.len(), new[0].count), (1, 2));
        assert!(new[0].line().starts_with("FocusStack: processor (planned), first line, "), "{}", new[0].line());
        assert!(first_seen().iter().any(|r| r.reason == "first line"));
        assert!(!first_seen().iter().any(|r| r.reason == "first line"), "told once");
    }

    #[test]
    fn a_picture_has_its_own_steps() {
        static POOL: crate::Turn = crate::Turn::new(crate::Pool::Background);
        let step = |why| drop(on_processor(Stage::Aesthetic, Some(Cause::Planned(why))));
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        step("before");
        let ((), outer) = collect(|| {
            step("own");
            let ((), inner) = collect(|| POOL.run(&pool, || step("own")));
            assert_eq!((inner.len(), inner[0].count), (1, 1), "also on the pool's thread");
            let along = sheet();
            std::thread::scope(|t| {
                t.spawn(|| along.with(|| step("own")));
                t.spawn(|| step("somebody else"));
            });
        });
        assert_eq!((outer.len(), outer[0].reason, outer[0].count), (1, "own", 3));
        step("after");
        assert_eq!(collect(|| ()).1, Vec::new());
    }

    /// A picture has some ten stages: a thousandth of a millisecond each is far below anything measurable. The limit is
    /// a hundred times that, so a loaded computer does not fail it.
    #[test]
    fn the_list_costs_nothing() {
        let t = Instant::now();
        for _ in 0..10_000 {
            drop(on_processor(Stage::QuattroGrid, Some(Cause::Planned("cost"))));
        }
        let each = t.elapsed() / 10_000;
        eprintln!("one step in the list: {each:?}");
        assert!(each < Duration::from_micros(100), "{each:?}");
    }
}
