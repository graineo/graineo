//! System folders in one place. macOS: `~/Library/Application Support`, `~/Library/Caches`,
//! `~/Library/Logs`, `/Library/Application Support`. Windows: `%APPDATA%` (Roaming), `%LOCALAPPDATA%`
//! (cache, `…\Cache`) and `%LOCALAPPDATA%\…\Logs`, `%PROGRAMDATA%`.
//! Linux: XDG folders (`$XDG_DATA_HOME` or `~/.local/share`, `$XDG_CACHE_HOME` or `~/.cache`, logs in
//! `$XDG_STATE_HOME` or `~/.local/state`, system data `/usr/share`).
//! The functions return the base; the caller appends the program name (`graineo`).
//!
//! Also the platform facades of the engine (web version, phase 1): [`vfs`] (files), [`clock`] (time),
//! [`thread`] (threads) and [`process`] (process id, temporary folder, child processes). Natively they are the `std`
//! items themselves (aliases or `#[inline]` wrappers); a browser build swaps their inside, the callers stay the same.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

pub mod cache_root;
pub mod clock;
pub mod process;
pub mod thread;
pub mod vfs;

/// Name of the app's folders (Application Support, Caches, Logs) – in one place, so the app can be renamed.
pub const APP: &str = "graineo";

/// Free space on the volume of the caches below which nothing more is written (previews, offline copies, the stored
/// Sigma bases). The previews and offline copies delete nothing for it; the stored Sigma bases push out their own oldest
/// entries to stay above it. One value for all of them: a cache that fills the disk up to a lower threshold would keep
/// the others paused for good.
pub const CACHE_MIN_FREE: u64 = 20 << 30;

pub use process::temp_dir;

/// Linux: an XDG base folder (the variable, if it is an absolute path, otherwise `~/<fallback>`).
#[cfg(target_os = "linux")]
fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    env_path(var).filter(|p| p.is_absolute()).or_else(|| home().map(|h| h.join(fallback)))
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The user's home folder (`HOME`, on Windows `USERPROFILE`).
pub fn home() -> Option<PathBuf> {
    env_path("HOME").or_else(|| env_path("USERPROFILE"))
}

/// The user's catch-all folders: Downloads, Desktop, Documents and the home folder itself (on Linux the XDG user
/// folders when set). Files land there from everywhere, so a folder added from here does not take in new files later
/// by default (import window).
pub fn catch_all_dirs() -> Vec<PathBuf> {
    let Some(h) = home() else { return Vec::new() };
    #[cfg(target_os = "linux")]
    let mut v: Vec<PathBuf> = [xdg("XDG_DOWNLOAD_DIR", "Downloads"), xdg("XDG_DESKTOP_DIR", "Desktop"), xdg("XDG_DOCUMENTS_DIR", "Documents")].into_iter().flatten().collect();
    #[cfg(not(target_os = "linux"))]
    let mut v = vec![h.join("Downloads"), h.join("Desktop"), h.join("Documents")];
    v.push(h);
    v
}

/// Per-user application data (macOS `~/Library/Application Support`, Windows `%APPDATA%`).
pub fn app_data_dir() -> Option<PathBuf> {
    if let Some(d) = test_program_dir() {
        return Some(d.join("system-data"));
    }
    users_data_dir()
}

/// [`app_data_dir`] of the user also in a test program: only to recognise the real library by its path and refuse it,
/// never to open anything there.
pub fn users_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_path("APPDATA")
    } else if cfg!(target_os = "linux") {
        linux_data()
    } else {
        home().map(|h| h.join("Library/Application Support"))
    }
}

/// Cache (macOS `~/Library/Caches`, Windows `%LOCALAPPDATA%`). On Windows the app's folder lives
/// inside it; the caller appends `graineo`, on Windows also `Cache` via [`app_cache_dir`].
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(d) = test_program_dir() {
        return Some(d.join("system-cache"));
    }
    if cfg!(windows) {
        env_path("LOCALAPPDATA")
    } else if cfg!(target_os = "linux") {
        linux_cache()
    } else {
        home().map(|h| h.join("Library/Caches"))
    }
}

/// Cache folder of an app (macOS `~/Library/Caches/<app>`, Windows `%LOCALAPPDATA%\<app>\Cache`).
/// Test and development runs with their own data folder (`GRAINEO_DATA_DIR`) keep every cache inside it
/// (`<DATA>/cache`), never in the user's real cache.
pub fn app_cache_dir(app: &str) -> Option<PathBuf> {
    if let Some(d) = env_path("GRAINEO_DATA_DIR") {
        return Some(d.join("cache"));
    }
    let b = cache_dir()?.join(app);
    Some(if cfg!(windows) { b.join("Cache") } else { b })
}

/// Log folder of an app (macOS `~/Library/Logs/<app>`, Windows `%LOCALAPPDATA%\<app>\Logs`).
/// Test and development runs never write into the real logs folder: with `GRAINEO_DATA_DIR` the logs go to
/// `<DATA>/logs`, a test program without it gets `<temp>/graineo-test-<pid>/logs` (same folder as the
/// library's safety net for test programs).
pub fn app_logs_dir(app: &str) -> Option<PathBuf> {
    if let Some(d) = env_path("GRAINEO_DATA_DIR") {
        return Some(d.join("logs"));
    }
    if let Some(d) = test_program_dir() {
        return Some(d.join("logs"));
    }
    real_logs_dir(app)
}

static REAL_PROGRAM: AtomicBool = AtomicBool::new(false);

/// This process is a real graineo program and may use the user's own folders. Called first thing in the `main` of the
/// app and of the command-line tools, nowhere else: the `main` of a test program is written by the test framework, so
/// a test can never get the user's folders, whatever its file is called and wherever it was copied to. A new program
/// that forgets the call works in an empty folder of its own instead.
pub fn declare_real_program() {
    REAL_PROGRAM.store(true, Ordering::Relaxed);
}

/// The own folder in the temp directory of every process that did not [declare](declare_real_program) itself a real
/// program: cargo tests, examples. `None` in the real programs (and in the browser, which has no user folders).
pub fn test_program_dir() -> Option<PathBuf> {
    let real = cfg!(target_family = "wasm") || REAL_PROGRAM.load(Ordering::Relaxed);
    (!real).then(|| temp_dir().join(format!("graineo-test-{}", process::id())))
}

/// The user's real logs folder, without the test redirection of [`app_logs_dir`].
fn real_logs_dir(app: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        env_path("LOCALAPPDATA").map(|l| l.join(app).join("Logs"))
    } else if cfg!(target_os = "linux") {
        linux_state().map(|s| s.join(app).join("logs"))
    } else {
        home().map(|h| h.join("Library/Logs").join(app))
    }
}

/// Application data for all users (macOS `/Library/Application Support`, Windows `%PROGRAMDATA%`).
pub fn system_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env_path("PROGRAMDATA")
    } else if cfg!(target_os = "linux") {
        Some(PathBuf::from("/usr/share"))
    } else {
        Some(PathBuf::from("/Library/Application Support"))
    }
}

#[cfg(target_os = "linux")]
fn linux_data() -> Option<PathBuf> { xdg("XDG_DATA_HOME", ".local/share") }
#[cfg(target_os = "linux")]
fn linux_cache() -> Option<PathBuf> { xdg("XDG_CACHE_HOME", ".cache") }
#[cfg(target_os = "linux")]
fn linux_state() -> Option<PathBuf> { xdg("XDG_STATE_HOME", ".local/state") }
#[cfg(not(target_os = "linux"))]
fn linux_data() -> Option<PathBuf> { None }
#[cfg(not(target_os = "linux"))]
fn linux_cache() -> Option<PathBuf> { None }
#[cfg(not(target_os = "linux"))]
fn linux_state() -> Option<PathBuf> { None }

// ───────────────────────────────────────────── Paths for display and comparison

/// Text with the Windows "verbatim" path prefixes removed: `\\?\C:\x` → `C:\x`, `\\?\UNC\server\share` →
/// `\\server\share`. Other `\\?\` forms (volume GUIDs, devices) stay. Only for display and comparison: a path
/// longer than 260 characters needs the prefix for file access.
pub fn strip_verbatim(text: &str) -> std::borrow::Cow<'_, str> {
    const UNC: &str = "\\\\?\\UNC\\";
    const VERBATIM: &str = "\\\\?\\";
    if !text.contains(VERBATIM) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(VERBATIM) {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        if let Some(tail) = after.strip_prefix(UNC) {
            out.push_str("\\\\");
            rest = tail;
        } else {
            let tail = &after[VERBATIM.len()..];
            let b = tail.as_bytes();
            if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                rest = tail;
            } else {
                out.push_str(VERBATIM);
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// Does the path text point to a network place (UNC `\\\\server\\share`, `\\\\?\\UNC\\…`, `//server/share`, macOS
/// automount `/net/host/…`)? Such a path is never touched without a decision of the user (`is_dir`, `exists`):
/// Windows would connect to the server and send the login there. A text from a foreign file (catalog of another
/// program) counts only as text. Pure text test, the same on every system.
pub fn is_network_path(text: &str) -> bool {
    let t = strip_verbatim(text);
    let t = t.trim_start();
    if t.starts_with("\\\\") {
        return true;
    }
    if t.starts_with("//") && !t.starts_with("///") {
        return true;
    }
    t == "/net" || t.starts_with("/net/")
}

/// The path without the verbatim prefix (see [`strip_verbatim`]); unchanged on other systems. For display and
/// for comparing paths that came from `canonicalize` with ones that did not – never for opening files.
pub fn simplify(p: &std::path::Path) -> PathBuf {
    if !cfg!(windows) {
        return p.to_path_buf();
    }
    match p.to_str() {
        Some(t) => PathBuf::from(strip_verbatim(t).into_owned()),
        None => p.to_path_buf(),
    }
}

/// Path as shown to the user.
pub fn display_path(p: &std::path::Path) -> String {
    simplify(p).display().to_string()
}

/// Full path of a system program that graineo starts (`curl`, `tar`): never looked up in the working or program
/// folder or an arbitrary `PATH` entry. Windows: `%SystemRoot%\\System32\\<program>.exe` (Windows searches the
/// program folder first); macOS: `/usr/bin/<program>`; Linux: the first of `/usr/bin`, `/bin`, `/usr/local/bin` that
/// has it (else `/usr/bin/<program>`, which then fails to start).
pub fn system_program(program: &str) -> PathBuf {
    if std::path::Path::new(program).is_absolute() {
        return PathBuf::from(program);
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join(format!("{program}.exe"))
    }
    #[cfg(not(windows))]
    {
        let dirs: &[&str] = if cfg!(target_os = "macos") { &["/usr/bin"] } else { &["/usr/bin", "/bin", "/usr/local/bin"] };
        dirs.iter().map(|d| PathBuf::from(d).join(program)).find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("/usr/bin").join(program))
    }
}

/// [`system_program`] as a command, without a console window on Windows. (Part of the facades: starting programs is
/// a desktop matter; in the browser the command fails to start like a missing program.)
#[allow(clippy::disallowed_types)]
pub fn system_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(system_program(program));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn system_programs_have_a_fixed_path() {
        let p = super::system_program("curl");
        assert!(p.is_absolute(), "{}", p.display());
        #[cfg(target_os = "macos")]
        assert_eq!(p, std::path::Path::new("/usr/bin/curl"));
        #[cfg(windows)]
        assert!(p.ends_with("System32/curl.exe"));
    }

    use super::*;

    /// Held by the tests that read or change `GRAINEO_DATA_DIR` (they run side by side in one process).
    pub(crate) static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Every base folder of a test program is its own, whatever the program is called and wherever it lies.
    #[test]
    fn test_programs_never_get_the_users_folders() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let own = test_program_dir().expect("a test program");
        assert_eq!(app_data_dir(), Some(own.join("system-data")));
        assert_eq!(cache_dir(), Some(own.join("system-cache")));
        for d in [app_cache_dir(APP).unwrap(), app_logs_dir(APP).unwrap()] {
            assert!(d.starts_with(&own) || std::env::var_os("GRAINEO_DATA_DIR").is_some(), "{}", d.display());
        }
    }

    #[test]
    fn test_programs_never_get_the_real_logs_folder() {
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let logs = app_logs_dir(APP).unwrap();
        assert_ne!(Some(logs.clone()), real_logs_dir(APP));
        assert!(logs.starts_with(std::env::temp_dir()) || std::env::var_os("GRAINEO_DATA_DIR").is_some(), "{}", logs.display());
    }

    #[test]
    fn network_paths_are_recognised_as_text() {
        for p in ["\\\\server\\share\\Fotos", "\\\\?\\UNC\\server\\share", "//server/share/x", "/net/host/x", " \\\\h\\s", "\\\\?\\Volume{1234}\\"] {
            assert!(is_network_path(p), "{p}");
        }
        for p in ["C:\\Fotos", "\\\\?\\C:\\Fotos", "/Volumes/Bilder/", "/Users/x", "/network/x", "/netz/x", "relative/a", "///x", ""] {
            assert!(!is_network_path(p), "{p}");
        }
    }

    /// A run with its own data folder keeps every cache in it, never in the user's real cache.
    #[test]
    fn data_dir_run_keeps_caches_inside_it() {
        let data = std::env::temp_dir().join(format!("graineo-sysdirs-{}", std::process::id()));
        let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let before = std::env::var_os("GRAINEO_DATA_DIR");
        std::env::set_var("GRAINEO_DATA_DIR", &data);
        let c = app_cache_dir(APP).unwrap();
        // without it, the normal place
        std::env::remove_var("GRAINEO_DATA_DIR");
        let normal = app_cache_dir(APP);
        if let Some(v) = before {
            std::env::set_var("GRAINEO_DATA_DIR", v);
        }
        assert_eq!(c, data.join("cache"));
        if let Some(real) = cache_dir() {
            assert!(!c.starts_with(real), "{c:?}");
        }
        assert_ne!(normal, Some(data.join("cache")));
    }

    #[test]
    fn verbatim_prefixes_are_removed_for_display() {
        assert_eq!(strip_verbatim(r"\\?\C:\x\a.X3F"), r"C:\x\a.X3F");
        assert_eq!(strip_verbatim(r"\\?\UNC\server\share\a"), r"\\server\share\a");
        assert_eq!(strip_verbatim(r"\\?\Volume{1234}\a"), r"\\?\Volume{1234}\a");
        assert_eq!(strip_verbatim("/Users/x/a.jpg"), "/Users/x/a.jpg");
        // inside a message
        assert_eq!(strip_verbatim(r"\\?\C:\Users\a\Pictures\x.X3F: Access denied"), r"C:\Users\a\Pictures\x.X3F: Access denied");
        assert_eq!(strip_verbatim(r"von \\?\D:\a nach \\?\UNC\nas\fotos"), r"von D:\a nach \\nas\fotos");
    }
}
