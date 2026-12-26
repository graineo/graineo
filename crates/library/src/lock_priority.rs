//! A background thread is not starved while it holds the write lock of the library.
//!
//! The background services run in the lowest priority class. On a busy computer that class may get no processor time
//! for minutes; a thread stopped in the middle of a write then keeps everybody waiting for the lock: the user's stars,
//! a merge, removing a folder. So a thread of that class runs one class higher ([`pools::platform::not_starved`]) from
//! the start of its first writing statement until the lock is free again.
//!
//! This hangs on the connection (SQLite's own report of statements beginning and ending), not on the places that
//! write: single statements, blocks and transactions are all covered.

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use pools::platform::{not_starved, NotStarved};
    use rusqlite::{ffi, Connection};
    use std::cell::RefCell;
    use std::ffi::{c_int, c_uint, c_void};

    thread_local! {
        /// The connection this thread writes with right now, and its raised priority.
        static WRITING: RefCell<Option<(*mut ffi::sqlite3, NotStarved)>> = const { RefCell::new(None) };
    }

    /// Watch the writes of this connection.
    pub fn watch(conn: &Connection) {
        let events = ffi::SQLITE_TRACE_STMT | ffi::SQLITE_TRACE_PROFILE | ffi::SQLITE_TRACE_CLOSE;
        // SAFETY: the handle is alive for the call; the callback is a plain function without a context
        unsafe {
            ffi::sqlite3_trace_v2(conn.handle(), events as c_uint, Some(report), std::ptr::null_mut());
        }
    }

    /// `p`: the statement (beginning, ended) or the connection (closing). Only reads, never changes the connection.
    unsafe extern "C" fn report(event: c_uint, _: *mut c_void, p: *mut c_void, _: *mut c_void) -> c_int {
        // (the thread may be ending: then there is nothing to keep)
        let _ = WRITING.try_with(|w| {
            let Ok(mut w) = w.try_borrow_mut() else { return };
            // SAFETY: SQLite passes a live statement or connection
            unsafe {
                match event as _ {
                    ffi::SQLITE_TRACE_STMT if w.is_none() => {
                        let st = p.cast::<ffi::sqlite3_stmt>();
                        if ffi::sqlite3_stmt_readonly(st) == 0 {
                            *w = Some((ffi::sqlite3_db_handle(st), not_starved()));
                        }
                    }
                    ffi::SQLITE_TRACE_PROFILE => {
                        let st = p.cast::<ffi::sqlite3_stmt>();
                        let db = ffi::sqlite3_db_handle(st);
                        if w.as_ref().is_some_and(|(d, _)| *d == db) && ffi::sqlite3_get_autocommit(db) != 0 && !others_running(db, st) {
                            *w = None;
                        }
                    }
                    ffi::SQLITE_TRACE_CLOSE if w.as_ref().is_some_and(|(d, _)| *d == p.cast()) => *w = None,
                    _ => {}
                }
            }
        });
        0
    }

    /// Does another statement of the connection still run? The search index runs statements of its own inside a
    /// `DELETE` and inside a `COMMIT`: their end does not free the lock.
    unsafe fn others_running(db: *mut ffi::sqlite3, ended: *mut ffi::sqlite3_stmt) -> bool {
        // SAFETY: walks the live statements of a live connection
        unsafe {
            let mut st = ffi::sqlite3_next_stmt(db, std::ptr::null_mut());
            while !st.is_null() {
                if st != ended && ffi::sqlite3_stmt_busy(st) != 0 {
                    return true;
                }
                st = ffi::sqlite3_next_stmt(db, st);
            }
        }
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use imp::watch;

/// The browser has no priority classes.
#[cfg(target_arch = "wasm32")]
pub(crate) fn watch(_: &rusqlite::Connection) {}

#[cfg(test)]
mod tests {
    use super::*;
    use pools::platform::{current_priority, set_priority, Priority};
    use rusqlite::{functions::FunctionFlags, Connection};
    use std::sync::{Arc, Mutex};

    /// A connection with an SQL function `seen()` that notes the class of the thread in the middle of a statement.
    fn connection() -> (Connection, Arc<Mutex<Vec<Option<Priority>>>>) {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t(x); CREATE VIRTUAL TABLE f USING fts5(text); INSERT INTO f VALUES('one'), ('two')").unwrap();
        watch(&c);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        c.create_scalar_function("seen", 0, FunctionFlags::SQLITE_UTF8, move |_| {
            s.lock().unwrap().push(current_priority());
            Ok(1)
        })
        .unwrap();
        (c, seen)
    }

    #[test]
    fn a_background_thread_is_raised_exactly_while_it_writes() {
        std::thread::spawn(|| {
            let (c, seen) = connection();
            let during = || std::mem::take(&mut *seen.lock().unwrap());
            let (low, up) = (Some(Priority::Background), Some(Priority::Utility));
            set_priority(Priority::Background);
            // reading: stays low
            c.query_row("SELECT seen()", [], |_| Ok(())).unwrap();
            assert_eq!(during(), [low]);
            // one statement on its own, also one that fails
            c.execute("INSERT INTO t VALUES(seen())", []).unwrap();
            assert_eq!(during(), [up]);
            assert_eq!(current_priority(), low);
            assert!(c.execute("INSERT INTO t SELECT abs(-9223372036854775808 + 0 * seen())", []).is_err());
            assert_eq!(during(), [up]);
            assert_eq!(current_priority(), low);
            // the search index runs statements of its own: the outer one still holds the lock afterwards
            c.execute("DELETE FROM f WHERE rowid IN (SELECT rowid FROM f) AND seen()", []).unwrap();
            assert_eq!(during(), [up, up]);
            assert_eq!(current_priority(), low);
            // a transaction: from its first write to its end, committed or not
            for commit in [true, false] {
                let tx = c.unchecked_transaction().unwrap();
                assert_eq!(current_priority(), low, "nothing written yet");
                tx.execute("INSERT INTO f VALUES('three')", []).unwrap();
                assert_eq!(current_priority(), up);
                tx.query_row("SELECT seen()", [], |_| Ok(())).unwrap();
                assert_eq!(during(), [up]);
                if commit {
                    tx.commit().unwrap();
                } else {
                    drop(tx);
                }
                assert_eq!(current_priority(), low);
            }
            // closed in the middle of a transaction
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            assert_eq!(current_priority(), up);
            drop(c);
            assert_eq!(current_priority(), low);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn two_connections_of_a_thread_do_not_lower_each_other() {
        std::thread::spawn(|| {
            let ((a, _), (b, _)) = (connection(), connection());
            set_priority(Priority::Background);
            let tx = a.unchecked_transaction().unwrap();
            tx.execute("INSERT INTO t VALUES(1)", []).unwrap();
            b.execute("INSERT INTO t VALUES(1)", []).unwrap();
            assert_eq!(current_priority(), Some(Priority::Utility));
            tx.commit().unwrap();
            assert_eq!(current_priority(), Some(Priority::Background));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn other_threads_keep_their_priority() {
        std::thread::spawn(|| {
            let (c, seen) = connection();
            set_priority(Priority::UserInitiated);
            c.execute("INSERT INTO t VALUES(seen())", []).unwrap();
            assert_eq!(*seen.lock().unwrap(), [Some(Priority::UserInitiated)]);
            assert_eq!(current_priority(), Some(Priority::UserInitiated));
        })
        .join()
        .unwrap();
    }
}
