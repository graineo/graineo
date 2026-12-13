//! The trace log of the app: with `GRAINEO_LOG` on stderr (complete), additionally in the logs folder
//! (`~/Library/Logs/graineo/run.log`, recreated at every start, at most ≈ 2 MB) so that a hang can be traced
//! afterwards. The file on disk only contains file names, no folder paths; detailed (full paths) only with
//! `GRAINEO_LOG` or in the test data folder.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Logs folder and the name of the trace log (test runs: own data folder).
pub fn folder() -> Option<(PathBuf, &'static str)> {
    match crate::env::var_os("GRAINEO_DATA_DIR") {
        Some(dir) => Some((PathBuf::from(dir).join("logs"), "trace.log")),
        // a cargo test program gets a temp folder from `app_logs_dir`, never the real one
        None if sysdirs::test_program_dir().is_some() => Some((sysdirs::app_logs_dir(sysdirs::APP)?, "trace.log")),
        None => Some((sysdirs::app_logs_dir(sysdirs::APP)?, "run.log")),
    }
}

/// Name of the kept log of the previous run (`run.log` → `run-previous.log`).
pub fn previous_name(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}-previous.{ext}"),
        None => format!("{name}-previous"),
    }
}

/// At startup, before the first line is written: keep the trace log of the previous run.
pub fn keep_previous(dir: &Path, name: &str) {
    let old = dir.join(name);
    if sysdirs::vfs::metadata(&old).is_ok_and(|m| m.len() > 0) {
        let _ = sysdirs::vfs::rename(&old, dir.join(previous_name(name)));
    }
}

/// Shorten paths in the log to the file name: "open /Users/x/Photos/a.RAF: …" → "open a.RAF: …".
/// A path starts at the start of a word with "/", a UNC prefix or a drive ("C:", then a separator); it runs over
/// single spaces as long as the next word still holds a separator (folders with spaces: "/Users/x/My Photos/a.RAF")
/// and ends before trailing punctuation, which stays.
fn shorten_paths(msg: &str) -> String {
    let is_sep = |c: char| c == '/' || c == '\\';
    // a path starts at byte `i` of `msg`
    let starts = |i: usize| -> bool {
        let before_ok = msg[..i].chars().next_back().is_none_or(|c| c.is_whitespace() || "([\"'=:".contains(c));
        let rest = &msg[i..];
        let mut ch = rest.chars();
        let drive = matches!((ch.next(), ch.next(), ch.next()), (Some(d), Some(':'), Some(s)) if d.is_ascii_alphabetic() && is_sep(s));
        before_ok && (rest.starts_with('/') || rest.starts_with("\\\\") || drive)
    };
    let word_end = |i: usize| msg[i..].find(char::is_whitespace).map_or(msg.len(), |e| i + e);
    let trim = |t: &str| t.trim_end_matches(|c| ":,;)]\"'".contains(c)).len();
    let mut out = String::with_capacity(msg.len());
    let mut i = 0;
    while i < msg.len() {
        if !starts(i) {
            let c = msg[i..].chars().next().expect("inside the text");
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        let mut end = word_end(i);
        // over single spaces while the next word is still part of the path (holds a separator, starts no new path)
        while trim(&msg[i..end]) == end - i && msg[end..].starts_with(' ') && !msg[end + 1..].starts_with(char::is_whitespace) {
            let next = end + 1;
            let next_end = word_end(next);
            if next_end == next || starts(next) || !msg[next..next_end].contains(is_sep) {
                break;
            }
            end = next_end;
        }
        let token = &msg[i..end];
        let core = &token[..trim(token)];
        out.push_str(core.rsplit(is_sep).next().unwrap_or(""));
        out.push_str(&token[core.len()..]);
        i = end;
    }
    out
}

static SINK: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Also hand every line to `sink` (once; the browser's interface module: the console, it has no stderr).
pub fn set_sink(sink: fn(&str)) {
    let _ = SINK.set(sink);
}

pub fn log(msg: &str) {
    use std::io::Write;
    if let Some(sink) = SINK.get() {
        sink(msg);
    }
    static FILE: std::sync::OnceLock<Option<Mutex<(sysdirs::vfs::File, usize)>>> = std::sync::OnceLock::new();
    let t = sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_millis() % 100_000_000;
    if crate::env::var_os("GRAINEO_LOG").is_some() {
        eprintln!("[{t}] {msg}");
    }
    let file = FILE.get_or_init(|| {
        let (dir, name) = folder()?;
        sysdirs::vfs::create_dir_all(&dir).ok()?;
        // the previous run's log stays (a crash there is otherwise lost at the next start)
        keep_previous(&dir, name);
        sysdirs::vfs::File::create(dir.join(name)).ok().map(|f| Mutex::new((f, 0)))
    });
    if let Some(m) = file {
        if let Ok(mut g) = m.lock() {
            if g.1 < 2_000_000 {
                // Unless explicitly enabled, the log only contains file names, no folders (they reveal names)
                let verbose = crate::env::var_os("GRAINEO_LOG").is_some() || crate::env::var_os("GRAINEO_DATA_DIR").is_some();
                let msg = if verbose {
                    let home = sysdirs::home().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
                    if home.len() > 1 { msg.replace(&home, "~") } else { msg.to_string() }
                } else {
                    shorten_paths(msg)
                };
                let line = format!("[{t}] {msg}\n");
                g.1 += line.len();
                let _ = g.0.write_all(line.as_bytes());
            }
        }
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

    #[test]
    fn log_names_only_file_names() {
        assert_eq!(shorten_paths("öffnen /Users/name/Fotos/IMG_1.CR3: Kamera-RAW"), "öffnen IMG_1.CR3: Kamera-RAW");
        assert_eq!(shorten_paths("export /Users/c/a.jpg: Metadaten ok"), "export a.jpg: Metadaten ok");
        assert_eq!(shorten_paths("Fehler (/Volumes/nas/x/y.RAF)"), "Fehler (y.RAF)");
        // Fractions and ratios stay
        assert_eq!(shorten_paths("Zeile 3/4, Stufe 1/2"), "Zeile 3/4, Stufe 1/2");
        assert_eq!(shorten_paths("ohne Pfad"), "ohne Pfad");
        // folders with spaces and Windows paths: no folder name is left
        assert_eq!(shorten_paths("focus /Users/x/Meine Fotos/a.CR3: 3 field(s)"), "focus a.CR3: 3 field(s)");
        assert_eq!(shorten_paths("öffnen C:\\Users\\x\\Mein Ordner\\foto.raw: ok"), "öffnen foto.raw: ok");
        assert_eq!(shorten_paths("Fehler (D:/Bilder/Neue Fotos/b.NEF)"), "Fehler (b.NEF)");
        assert_eq!(shorten_paths("netz \\\\nas\\Fotos\\c.ARW fertig"), "netz c.ARW fertig");
        // a file name with a space keeps its second word; two paths stay two
        assert_eq!(shorten_paths("öffnen /a/b/Mein Foto.jpg"), "öffnen Mein Foto.jpg");
        assert_eq!(shorten_paths("von /a/b.jpg nach /c/d.jpg"), "von b.jpg nach d.jpg");
        assert_eq!(shorten_paths("kopiert /a/b.jpg /c/d.jpg"), "kopiert b.jpg d.jpg");
        assert_eq!(shorten_paths("Verhältnis 16:9, Fläche 3/4"), "Verhältnis 16:9, Fläche 3/4");
    }

    #[test]
    fn previous_log_is_kept() {
        assert_eq!(previous_name("run.log"), "run-previous.log");
        assert_eq!(previous_name("trace.log"), "trace-previous.log");
        let dir = sysdirs::temp_dir().join(format!("graineo-crashlog-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        sysdirs::vfs::write(dir.join("run.log"), "crash: vorher\n").unwrap();
        keep_previous(&dir, "run.log");
        assert!(!dir.join("run.log").exists());
        assert_eq!(sysdirs::vfs::read_to_string(dir.join("run-previous.log")).unwrap(), "crash: vorher\n");
        // an empty log does not replace the kept one
        sysdirs::vfs::write(dir.join("run.log"), "").unwrap();
        keep_previous(&dir, "run.log");
        assert_eq!(sysdirs::vfs::read_to_string(dir.join("run-previous.log")).unwrap(), "crash: vorher\n");
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }
}
