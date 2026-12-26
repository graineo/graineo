//! Which program may open and migrate the real library.
//!
//! Only the app migrates the user's library: it shows the migration window, holds the instance lock and backs the
//! library up first. Development tools (the `library` command line, `graineo-dev`) built from a newer version would
//! otherwise migrate it silently the moment they open it, after which the installed version no longer opens it.
//!
//! - [`Db::open`](crate::db::Db::open) refuses to migrate the real library (the default location, see
//!   [`is_real_library`]) unless the process is the app ([`mark_app`]) or `GRAINEO_ALLOW_MIGRATION=1` is set.
//! - Tools open the library through [`open_for_tool`]: a test folder (`GRAINEO_DATA_DIR`, `GRAINEO_LIBRARY_DB`) as
//!   always; the real library only when asked for explicitly (`--real-library`) and only while no app holds it
//!   (the same instance lock as the app).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::db::Db;

/// Set by the app at start ([`mark_app`]).
static APP: AtomicBool = AtomicBool::new(false);

/// The command line switch that lets a tool open the real library.
pub const REAL_LIBRARY_FLAG: &str = "--real-library";

/// The app process: it may migrate the real library (the migration window, the instance lock and the backup are its
/// own). Call once at start, before anything opens the library.
pub fn mark_app() {
    // an app without `sysdirs::declare_real_program` would show an empty library in a temp folder: end instead
    assert!(sysdirs::test_program_dir().is_none(), "the app did not declare itself a real program");
    APP.store(true, Ordering::SeqCst);
}

#[cfg(test)]
static TEST_REAL: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Tests: treat `p` as the real library (never the real one itself).
#[cfg(test)]
pub(crate) fn set_test_real_library(p: Option<PathBuf>) {
    *TEST_REAL.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

/// The library file at the default location of the user's data folder, regardless of `GRAINEO_DATA_DIR`.
#[cfg(not(test))]
fn real_library() -> Option<PathBuf> {
    sysdirs::users_data_dir().map(|d| d.join(crate::APP).join("library.sqlite"))
}

#[cfg(test)]
fn real_library() -> Option<PathBuf> {
    TEST_REAL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn same_file(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).ok().or_else(|| Some(p.parent()?.canonicalize().ok()?.join(p.file_name()?)));
    match (canon(a), canon(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Is `path` the user's real library (the default location)?
pub fn is_real_library(path: &Path) -> bool {
    real_library().is_some_and(|r| same_file(path, &r))
}

/// May this process migrate the library at `path`? Everything except the real library may; the real one only the
/// app or a run with `GRAINEO_ALLOW_MIGRATION=1`. `Err`: the message for the refusal.
pub fn may_migrate(path: &Path) -> Result<(), String> {
    if APP.load(Ordering::SeqCst) || !is_real_library(path) || std::env::var_os("GRAINEO_ALLOW_MIGRATION").is_some_and(|v| v == "1") {
        return Ok(());
    }
    Err(format!("{}: the library needs a schema migration, only the graineo app migrates it (or GRAINEO_ALLOW_MIGRATION=1) – nothing changed", path.display()))
}

/// What a tool may open, from its situation (kept apart from the environment for the tests).
#[derive(Debug, PartialEq, Eq)]
enum ToolAccess {
    /// any library but the real one (own data folder or library file)
    Test,
    /// the real library, asked for with [`REAL_LIBRARY_FLAG`]
    Real,
    /// the real library without the switch: refused
    Refused,
}

fn tool_access(test_library: bool, real_flag: bool) -> ToolAccess {
    match (test_library, real_flag) {
        (true, _) => ToolAccess::Test,
        (false, true) => ToolAccess::Real,
        (false, false) => ToolAccess::Refused,
    }
}

/// Is [`REAL_LIBRARY_FLAG`] among the arguments of this process?
pub fn real_flag_given() -> bool {
    std::env::args().any(|a| a == REAL_LIBRARY_FLAG)
}

/// The library path a tool may use (`GRAINEO_DATA_DIR`, `GRAINEO_LIBRARY_DB`, else the default location): a test
/// library as always; the real one only with `real_flag`, and then only
/// while no running app holds it (the instance lock is taken and kept for the rest of the process).
pub fn tool_library_path(real_flag: bool) -> Result<PathBuf, String> {
    let path = crate::real_db_path();
    match tool_access(!is_real_library(&path), real_flag) {
        ToolAccess::Test => Ok(path),
        ToolAccess::Refused => Err(format!(
            "refusing to open the real library {} – set GRAINEO_DATA_DIR to a test folder, or pass {REAL_LIBRARY_FLAG} to work on the real one",
            path.display()
        )),
        ToolAccess::Real => match crate::instance_lock::acquire(&path, std::time::Duration::ZERO)? {
            crate::instance_lock::Outcome::Acquired => Ok(path),
            crate::instance_lock::Outcome::Busy(pid) => Err(format!("the library {} is in use by graineo (process {pid:?}) – quit it first", path.display())),
        },
    }
}

/// Open the library for a tool ([`tool_library_path`]); the real one is never migrated here ([`may_migrate`]).
pub fn open_for_tool(real_flag: bool) -> Result<Db, String> {
    let path = tool_library_path(real_flag)?;
    Db::open(&path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_need_the_switch_for_the_real_library() {
        assert_eq!(tool_access(true, false), ToolAccess::Test);
        assert_eq!(tool_access(true, true), ToolAccess::Test);
        assert_eq!(tool_access(false, true), ToolAccess::Real);
        assert_eq!(tool_access(false, false), ToolAccess::Refused);
    }
}
