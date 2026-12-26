//! Who may write to the library, and who gives way: the class of a connection ([`Class`]) and its write block
//! ([`Conn::write_block`]).
//!
//! SQLite has one write lock. Background work must never keep a write of the user, an export or an import waiting for
//! it. That does not depend on the code that writes:
//!
//! - **Every connection has a class** ([`Class`]), taken from its thread ([`run_as`]). A thread that says nothing is
//!   background, so forgetting it slows down nobody (the UI's main thread is the user).
//! - **A background connection cannot write outside a block**: it is switched to read-only (`PRAGMA query_only`), and
//!   only [`Conn::write_block`] lifts that. A single [`Conn::execute`] is a block of its own.
//! - **Whoever stands higher interrupts**: a connection of the user or of a job that waits for the lock says so by
//!   waiting (SQLite's busy handler, nothing to announce). A background block still running after [`GRACE`] is broken
//!   off in the middle of its statement (SQLite's progress handler), rolled back and tried again later. However slow a
//!   statement is, it does not decide how long the user waits.
//! - **The user's pause** ([`crate::upkeep::set_paused`]) interrupts the same way: a background block frees the lock at
//!   once and starts again after "Fortsetzen".
//! - **Background work is announced**: its thread holds a piece of the planner ([`crate::upkeep::Piece`]). A block without
//!   one fails in tests; the app notes it once per thread and goes on.
//! - **The background gets there all the same**: a block that was broken off gets less work ([`BlockTimer`]) and, when
//!   that is not enough, more time ([`grace`]).
//!
//! A block may run several times: it must not change anything but the database before it has returned.

use crate::write_priority::BlockTimer;
use rusqlite::{ffi, Connection, Params};
use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::Duration;
use sysdirs::clock::Instant;

/// Who works through a connection. Higher classes interrupt [`Class::Background`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Class {
    /// work nobody waits for
    Background = 0,
    /// something the user ordered and watches: export, import, moving, print
    Job = 1,
    /// a change by the user (stars, develop settings, a dialog)
    User = 2,
}

impl Class {
    fn of(n: u8) -> Class {
        match n {
            0 => Class::Background,
            1 => Class::Job,
            _ => Class::User,
        }
    }
}

// ───────────────────────────────────────────── the class of a thread

thread_local! {
    static THREAD: Cell<Option<Class>> = const { Cell::new(None) };
}

/// This thread works as `class` until the guard is dropped; connections opened meanwhile get that class.
#[must_use = "the class ends when the guard is dropped"]
pub struct RunAs(Option<Class>, std::marker::PhantomData<*const ()>);

pub fn run_as(class: Class) -> RunAs {
    RunAs(THREAD.with(|t| t.replace(Some(class))), std::marker::PhantomData)
}

/// This thread carries out something the user did or answered.
pub fn as_user() -> RunAs {
    run_as(Class::User)
}

/// This thread works on something the user ordered and watches.
pub fn as_job() -> RunAs {
    run_as(Class::Job)
}

impl Drop for RunAs {
    fn drop(&mut self) {
        let _ = THREAD.try_with(|t| t.set(self.0));
    }
}

/// The class of this thread: as told ([`run_as`]), the user on the main thread, else background.
pub fn thread_class() -> Class {
    THREAD.with(|t| t.get()).unwrap_or_else(|| if crate::db::on_main_thread() || test_thread() { test_class() } else { Class::Background })
}

/// The thread of a `cargo test` function (named after it): it stands for whoever calls the function.
fn test_thread() -> bool {
    static TESTS: OnceLock<bool> = OnceLock::new();
    *TESTS.get_or_init(|| sysdirs::test_program_dir().is_some()) && std::thread::current().name().is_some_and(|n| (n.contains('_') || n.contains("::")) && !n.contains('-'))
}

/// `GRAINEO_DB_TEST_CLASS=background|job` runs the tests as background or job: finds writes outside a block.
fn test_class() -> Class {
    static CLASS: OnceLock<Class> = OnceLock::new();
    *CLASS.get_or_init(|| match std::env::var("GRAINEO_DB_TEST_CLASS").as_deref() {
        Ok("background") if sysdirs::test_program_dir().is_some() => Class::Background,
        Ok("job") if sysdirs::test_program_dir().is_some() => Class::Job,
        _ => Class::User,
    })
}

// ───────────────────────────────────────────── who waits for the lock

/// A wait counts as over when it was not renewed for this long (the busy handlers renew it every few milliseconds).
const FRESH: Duration = Duration::from_millis(30);

/// Since when, and when last, a connection of [`Class::Job`] / [`Class::User`] waited (microseconds, 0 = never).
struct Waiting {
    since: AtomicU64,
    last: AtomicU64,
}

static WAITING: [Waiting; 2] = [const { Waiting { since: AtomicU64::new(0), last: AtomicU64::new(0) } }; 2];

fn now_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

fn note_waiting(class: Class) {
    let Some(w) = (class as usize).checked_sub(1).map(|i| &WAITING[i]) else { return };
    let now = now_us();
    let last = w.last.swap(now, Relaxed);
    if last == 0 || now.saturating_sub(last) > FRESH.as_micros() as u64 {
        w.since.store(now, Relaxed);
    }
}

/// How long somebody above `class` has been waiting for the write lock (`None`: nobody waits).
pub fn waited_above(class: Class) -> Option<Duration> {
    let now = now_us();
    WAITING[class as usize..]
        .iter()
        .filter(|w| {
            let last = w.last.load(Relaxed);
            last > 0 && now.saturating_sub(last) <= FRESH.as_micros() as u64
        })
        .map(|w| Duration::from_micros(now.saturating_sub(w.since.load(Relaxed))))
        .max()
}

// ───────────────────────────────────────────── the connection

/// How long a background block may go on once somebody above waits. Ordinary blocks end by themselves sooner.
pub const GRACE: Duration = Duration::from_millis(40);
/// Interruptions of one block before it gets more time than [`GRACE`].
const PATIENT: u32 = 6;
/// Longest time a block gets (one single slow statement that is interrupted again and again).
const GRACE_MAX: Duration = Duration::from_millis(2000);
/// SQLite looks whether to stop after this many steps of a statement. Few: on a slow disk each step may load a page.
const STEPS: c_int = 50;

/// The time a block gets that was broken off `aborts` times: [`GRACE`], and after [`PATIENT`] times twice as much each
/// time, so that it is done at some point even if somebody waits all the time.
fn grace(aborts: u32) -> Duration {
    GRACE.saturating_mul(1 << aborts.saturating_sub(PATIENT).min(10)).min(GRACE_MAX)
}

/// What SQLite's callbacks of one connection know. Atomics: the connection may move to another thread.
struct State {
    class: AtomicU8,
    in_block: AtomicBool,
    aborted: AtomicBool,
    grace_us: AtomicU64,
    /// begin of the current wait for a lock (microseconds)
    wait_from: AtomicU64,
}

/// A connection to the library with its class. Reads like a [`Connection`]; see the module text for writes.
pub struct Conn {
    // (dropped first: closing ends the callbacks before their state goes)
    conn: Connection,
    state: Box<State>,
}

impl std::ops::Deref for Conn {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl std::ops::DerefMut for Conn {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// An error type a block can return: made from the database's own error.
pub trait BlockError {
    fn of(e: rusqlite::Error) -> Self;
}

impl BlockError for rusqlite::Error {
    fn of(e: rusqlite::Error) -> Self {
        e
    }
}

impl BlockError for String {
    fn of(e: rusqlite::Error) -> Self {
        e.to_string()
    }
}

fn outside_a_block() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_READONLY), Some("background work writes to the library only in a block (Conn::write_block)".into()))
}

/// [`outside_a_block`] where the caller may drop the error: in the app also a line in the log.
fn refused() -> rusqlite::Error {
    if sysdirs::test_program_dir().is_none() {
        say_once("a background transaction outside of a block was refused");
    }
    outside_a_block()
}

/// One line per thread and kind, with the way there.
fn say_once(what: &'static str) {
    static SAID: std::sync::Mutex<Vec<(String, &'static str)>> = std::sync::Mutex::new(Vec::new());
    let name = std::thread::current().name().unwrap_or("unnamed").to_string();
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|(n, w)| *n == name && *w == what) {
        eprintln!("library: {what}, thread {name}: {}", std::backtrace::Backtrace::force_capture());
        said.push((name, what));
    }
}

/// A background block on a thread that did not ask the planner: an error in tests, in the app a line in the log.
fn unannounced() -> rusqlite::Result<()> {
    let t = std::thread::current();
    let name = t.name().unwrap_or("unnamed");
    if sysdirs::test_program_dir().is_some() {
        return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_READONLY), Some(format!("background work without a piece of the planner (upkeep::piece), thread {name}"))));
    }
    say_once("background write without a piece of the planner");
    Ok(())
}

impl Conn {
    /// Take over an open connection. It has the class of the user until [`Self::set_class`].
    pub fn new(conn: Connection) -> Conn {
        let state = Box::new(State { class: AtomicU8::new(Class::User as u8), in_block: AtomicBool::new(false), aborted: AtomicBool::new(false), grace_us: AtomicU64::new(0), wait_from: AtomicU64::new(0) });
        Conn { conn, state }
    }

    /// Open the library file `path` with the class of this thread, without looking at its schema ([`crate::db::Db::open`]
    /// does): for a single write of a part that keeps its own table.
    pub fn open(path: &std::path::Path) -> rusqlite::Result<Conn> {
        let conn = Conn::new(Connection::open(path)?);
        conn.set_class(thread_class())?;
        Ok(conn)
    }

    pub fn class(&self) -> Class {
        Class::of(self.state.class.load(Relaxed))
    }

    /// The connection works as `class` from now on (outside a transaction).
    pub fn set_class(&self, class: Class) -> rusqlite::Result<()> {
        self.state.class.store(class as u8, Relaxed);
        let state: *const State = &*self.state;
        let state = state.cast_mut().cast::<c_void>();
        // SAFETY: the connection is alive; the state lives in a box of its own as long as the connection
        unsafe {
            let db = self.conn.handle();
            ffi::sqlite3_busy_handler(db, Some(busy), state);
            ffi::sqlite3_progress_handler(db, STEPS, Some(progress), state);
            ffi::sqlite3_commit_hook(db, Some(before_commit), state);
        }
        self.read_only(class == Class::Background)
    }

    /// A background connection works as a job until the guard is dropped: for a short piece that a job may wait for
    /// (it must not stop at the user's pause).
    pub fn as_job(&self) -> rusqlite::Result<Raised<'_>> {
        let before = self.class();
        if before == Class::Background {
            self.set_class(Class::Job)?;
        }
        Ok(Raised(self, before))
    }

    fn read_only(&self, on: bool) -> rusqlite::Result<()> {
        self.conn.execute_batch(if on { "PRAGMA query_only = 1" } else { "PRAGMA query_only = 0" })
    }

    /// One statement. For background work outside a block it is a block of its own.
    pub fn execute<P: Params + Clone>(&self, sql: &str, params: P) -> rusqlite::Result<usize> {
        if self.class() == Class::Background && self.conn.is_autocommit() && !self.state.in_block.load(Relaxed) {
            return self.write_block(|c, _| c.execute(sql, params.clone()));
        }
        self.conn.execute(sql, params)
    }

    /// A transaction that is not a block: for the user and jobs only (nothing could interrupt and repeat it).
    pub fn unchecked_transaction(&self) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        if self.class() == Class::Background {
            return Err(refused());
        }
        self.conn.unchecked_transaction()
    }

    /// Write in one transaction: all of `work` or nothing. Keep it short: `work` gets a timer and returns early when it
    /// has [`BlockTimer::expired`] (loops then start the next block).
    ///
    /// `work` may run several times (it is interrupted when somebody above waits, see the module text): what it counts
    /// or collects belongs into its result. Inside a transaction of the caller it is a part of that one.
    pub fn write_block<T, E: BlockError>(&self, mut work: impl FnMut(&Connection, &BlockTimer) -> Result<T, E>) -> Result<T, E> {
        let class = self.class();
        if !self.conn.is_autocommit() {
            return self.part(|c| work(c, &BlockTimer::of(class, 0)));
        }
        if self.state.in_block.load(Relaxed) {
            // the block around this one was interrupted and is gone; it starts over as a whole
            return Err(E::of(rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_INTERRUPT), None)));
        }
        if class == Class::Background && crate::upkeep::current().is_none() {
            unannounced().map_err(E::of)?;
        }
        let mut aborts = 0u32;
        loop {
            if class == Class::Background && crate::upkeep::leaves_here() {
                return Err(E::of(rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_INTERRUPT), Some("paused".into()))));
            }
            give_way(class, aborts);
            let block = Block::begin(self, aborts).map_err(E::of)?;
            let r = work(&self.conn, &BlockTimer::of(class, aborts));
            let r = match r {
                Ok(v) if !block.aborted() => block.commit().map(|_| v).map_err(E::of),
                r => r,
            };
            let aborted = block.aborted();
            drop(block);
            if !aborted {
                return r;
            }
            aborts += 1;
        }
    }

    /// A part of the caller's transaction, all or nothing.
    fn part<T, E: BlockError>(&self, work: impl FnOnce(&Connection) -> Result<T, E>) -> Result<T, E> {
        self.conn.execute_batch("SAVEPOINT write_block").map_err(E::of)?;
        let r = work(&self.conn);
        // (the whole transaction may be gone: then there is no savepoint any more and the caller learns it)
        match &r {
            Ok(_) => self.conn.execute_batch("RELEASE write_block").map_err(E::of)?,
            Err(_) => {
                let _ = self.conn.execute_batch("ROLLBACK TO write_block; RELEASE write_block");
            }
        }
        r
    }
}

/// Before a block: background waits while somebody above waits or has announced a write; longer after each
/// interruption. Bounded, so that a steady stream of writes does not hold the background back for ever.
///
/// While the user paused the background work its blocks wait here, without the lock. Never start one while holding
/// something an export or a write of the user needs (a mutex): work they may wait for runs as a job.
fn give_way(class: Class, aborts: u32) {
    if class == Class::User {
        return;
    }
    if class == Class::Background {
        while crate::upkeep::paused_here() && !crate::upkeep::leaves_here() && !crate::upkeep::stopping() {
            sysdirs::thread::sleep(Duration::from_millis(200));
        }
    }
    crate::write_priority::yield_to_user(crate::write_priority::MAX_YIELD);
    if aborts > 0 {
        sysdirs::thread::sleep(Duration::from_millis(5 << aborts.min(6)));
    }
    let t = Instant::now();
    while waited_above(class).is_some() && t.elapsed() < crate::write_priority::MAX_YIELD {
        sysdirs::thread::sleep(Duration::from_millis(2));
    }
}

/// See [`Conn::as_job`].
#[must_use = "the class ends when the guard is dropped"]
pub struct Raised<'a>(&'a Conn, Class);

impl Drop for Raised<'_> {
    fn drop(&mut self) {
        if self.0.class() != self.1 {
            let _ = self.0.set_class(self.1);
        }
    }
}

/// An open block. Dropping it rolls back what is not committed and makes a background connection read-only again,
/// also when the work panics.
struct Block<'a> {
    conn: &'a Conn,
}

impl<'a> Block<'a> {
    fn begin(conn: &'a Conn, aborts: u32) -> rusqlite::Result<Block<'a>> {
        let s = &conn.state;
        s.aborted.store(false, Relaxed);
        s.grace_us.store(grace(aborts).as_micros() as u64, Relaxed);
        if conn.class() == Class::Background {
            conn.read_only(false)?;
        }
        let block = Block { conn };
        conn.conn.execute_batch("BEGIN IMMEDIATE")?;
        s.in_block.store(true, Relaxed);
        Ok(block)
    }

    fn aborted(&self) -> bool {
        self.conn.state.aborted.load(Relaxed)
    }

    fn commit(&self) -> rusqlite::Result<()> {
        self.conn.conn.execute_batch("COMMIT")
    }
}

impl Drop for Block<'_> {
    fn drop(&mut self) {
        // (nothing interrupts the way back)
        self.conn.state.in_block.store(false, Relaxed);
        if !self.conn.conn.is_autocommit() {
            let _ = self.conn.conn.execute_batch("ROLLBACK");
        }
        if self.conn.class() == Class::Background {
            let _ = self.conn.read_only(true);
        }
    }
}

// ───────────────────────────────────────────── SQLite's callbacks

/// Longest wait of a connection for a lock; the main thread (UI) must never hang.
const WAIT: Duration = Duration::from_secs(120);

/// The lock is taken: wait a little and try again (nonzero). While waiting the class counts as waiting.
unsafe extern "C" fn busy(state: *mut c_void, tries: c_int) -> c_int {
    // SAFETY: the state of this connection (`Conn::set_class`)
    let s = unsafe { &*state.cast::<State>() };
    let class = Class::of(s.class.load(Relaxed));
    let now = now_us();
    if tries == 0 {
        s.wait_from.store(now, Relaxed);
    }
    let waited = Duration::from_micros(now.saturating_sub(s.wait_from.load(Relaxed)));
    let longest = if crate::db::on_main_thread() { Duration::from_millis(crate::db::MAIN_THREAD_WAIT_MS) } else { WAIT };
    if waited >= longest {
        return 0;
    }
    note_waiting(class);
    let pause = match class {
        Class::Background => (1 + tries as u64).min(25),
        _ if tries < 200 => 1,
        _ => 5,
    };
    sysdirs::thread::sleep(Duration::from_millis(pause));
    // the lock is not handed out in order: let those above have it first
    let t = Instant::now();
    while class < Class::User && waited_above(class).is_some() && t.elapsed() < crate::write_priority::MAX_YIELD {
        if class == Class::Job {
            note_waiting(class);
        }
        sysdirs::thread::sleep(Duration::from_millis(2));
    }
    1
}

/// Every [`STEPS`] steps of a statement: nonzero breaks it off (`SQLITE_INTERRUPT`).
unsafe extern "C" fn progress(state: *mut c_void) -> c_int {
    // SAFETY: as in `busy`
    let s = unsafe { &*state.cast::<State>() };
    if !s.in_block.load(Relaxed) || s.class.load(Relaxed) != Class::Background as u8 {
        return 0;
    }
    if s.aborted.load(Relaxed) || crate::upkeep::paused_here() && !crate::upkeep::stopping() || waited_above(Class::Background).is_some_and(|w| w.as_micros() as u64 >= s.grace_us.load(Relaxed)) {
        s.aborted.store(true, Relaxed);
        return 1;
    }
    0
}

/// Before a commit: nonzero turns it into a rollback. A background connection commits only a whole block: after an
/// interruption SQLite has ended the transaction, and whatever `work` still writes would be committed on its own.
unsafe extern "C" fn before_commit(state: *mut c_void) -> c_int {
    // SAFETY: as in `busy`
    let s = unsafe { &*state.cast::<State>() };
    let background = s.class.load(Relaxed) == Class::Background as u8;
    c_int::from(background && (!s.in_block.load(Relaxed) || s.aborted.load(Relaxed)))
}
