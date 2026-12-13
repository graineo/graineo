//! Open a file with a program the user chose (export → "Danach: Öffnen mit …", issue #34). The command is always an
//! argument list handed to the process start, never a string for a shell, so spaces, quotes and umlauts in the program
//! or file path stay what they are.
//!
//! The program per system: macOS an `.app` bundle (`open -a <app> <file>`), Windows an `.exe` (started with the file as
//! its one argument), Linux an executable, a command name in `PATH` or a `.desktop` file (its `Exec` line with the
//! file in place of `%f`/`%u`/`%F`/`%U`).

use std::ffi::OsString;
use std::path::Path;

/// The systems whose commands differ (the command is built for any of them, so the tests cover all three).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub const fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }

    /// File extensions the program dialog offers (`None`: any file).
    pub fn program_extensions(self) -> Option<&'static [&'static str]> {
        match self {
            Os::Mac => Some(&["app"]),
            Os::Windows => Some(&["exe"]),
            Os::Linux => None,
        }
    }
}

/// Why a program could not be started.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// the chosen program is no longer there (uninstalled, drive gone)
    ProgramMissing,
    /// the exported file is not there (moved away in the meantime)
    FileMissing,
    /// a `.desktop` file without a usable `Exec` line
    NoCommand,
    /// the process start failed (the system's message)
    Start(String),
}

/// Program and arguments that open `file` with `program` on `os`. `desktop`: the text of the `.desktop` file when
/// `program` is one (Linux).
pub fn command(os: Os, program: &Path, file: &Path, desktop: Option<&str>) -> Result<(OsString, Vec<OsString>), Error> {
    match os {
        // `-a` takes the bundle path; the file is absolute, so it can never be read as an option of `open`
        Os::Mac => Ok(("open".into(), vec!["-a".into(), program.into(), file.into()])),
        Os::Windows => Ok((program.into(), vec![file.into()])),
        Os::Linux => match desktop {
            Some(text) => {
                let exec = desktop_exec(text).ok_or(Error::NoCommand)?;
                let mut args = exec_args(&exec, file);
                if args.is_empty() {
                    return Err(Error::NoCommand);
                }
                let program = args.remove(0);
                Ok((program, args))
            }
            None => Ok((program.into(), vec![file.into()])),
        },
    }
}

/// Is `program` a Linux desktop entry?
pub fn is_desktop_entry(program: &Path) -> bool {
    program.extension().is_some_and(|e| e.eq_ignore_ascii_case("desktop"))
}

/// The `Exec` line of the `[Desktop Entry]` group.
pub fn desktop_exec(text: &str) -> Option<String> {
    desktop_key(text, "Exec").filter(|e| !e.trim().is_empty())
}

/// The (unlocalised) `Name` of the `[Desktop Entry]` group.
pub fn desktop_name(text: &str) -> Option<String> {
    desktop_key(text, "Name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

fn desktop_key(text: &str, key: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// The arguments of an `Exec` line (Desktop Entry Specification): words split at blanks, double quotes group with the
/// escapes `\"`, `` \` ``, `\$`, `\\`; `%f %F %u %U` become the file (appended when the line has none), `%%` a percent
/// sign, every other field code (`%i %c %k`, deprecated ones) is dropped.
pub fn exec_args(exec: &str, file: &Path) -> Vec<OsString> {
    // the value's own escapes of the key file format first (`\s`, `\\` …)
    let mut value = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => value.push(' '),
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('r') => value.push('\r'),
                Some('\\') => value.push('\\'),
                Some(o) => {
                    value.push('\\');
                    value.push(o);
                }
                None => value.push('\\'),
            }
        } else {
            value.push(c);
        }
    }
    // words
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut in_word) = (false, false);
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    word.push(n);
                }
            }
            ' ' | '\t' if !quoted => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            _ => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    // field codes
    let mut args = Vec::new();
    let mut has_file = false;
    for w in words {
        if matches!(w.as_str(), "%f" | "%F" | "%u" | "%U") {
            args.push(file.as_os_str().to_os_string());
            has_file = true;
            continue;
        }
        let mut out = String::new();
        let mut it = w.chars().peekable();
        let mut dropped = false;
        while let Some(c) = it.next() {
            if c == '%' {
                match it.next() {
                    Some('%') => out.push('%'),
                    Some(_) => dropped = true,
                    None => out.push('%'),
                }
            } else {
                out.push(c);
            }
        }
        if !(dropped && out.is_empty()) {
            args.push(out.into());
        }
    }
    if !has_file {
        args.push(file.as_os_str().to_os_string());
    }
    args
}

/// The name a program is shown with: macOS the bundle name without ".app", Windows the file name without ".exe",
/// Linux the `Name` of a desktop entry or the file name.
pub fn display_name(program: &Path) -> String {
    if is_desktop_entry(program) {
        if let Some(n) = sysdirs::vfs::read_to_string(program).ok().as_deref().and_then(desktop_name) {
            return n;
        }
    }
    let stem = program.file_stem().unwrap_or(program.as_os_str()).to_string_lossy().into_owned();
    if stem.is_empty() {
        program.display().to_string()
    } else {
        stem
    }
}

/// Open `file` with `program` (returns once the process is started – macOS: once `open` handed the file over; the
/// program runs on its own). Called on a helper thread.
pub fn run(program: &Path, file: &Path) -> Result<(), Error> {
    // a bare command name (Linux) is looked up in PATH by the process start; a path must exist
    let has_path = program.components().count() > 1;
    if has_path && sysdirs::vfs::metadata(program).is_err() {
        return Err(Error::ProgramMissing);
    }
    if sysdirs::vfs::metadata(file).is_err() {
        return Err(Error::FileMissing);
    }
    let os = Os::current();
    let desktop = (os == Os::Linux && is_desktop_entry(program)).then(|| sysdirs::vfs::read_to_string(program)).transpose().map_err(|_| Error::ProgramMissing)?;
    let (exe, args) = command(os, program, file, desktop.as_deref())?;
    let start_error = |e: std::io::Error| if e.kind() == std::io::ErrorKind::NotFound { Error::ProgramMissing } else { Error::Start(e.to_string()) };
    if os == Os::Mac {
        // `open` hands the file over and returns at once; its status says whether the program took it
        let out = sysdirs::process::Command::new(&exe).args(&args).output().map_err(start_error)?;
        if !out.status.success() {
            let message = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(Error::Start(if message.is_empty() { format!("open: {}", out.status) } else { message }));
        }
        return Ok(());
    }
    // the program itself: it runs on its own
    sysdirs::process::Command::new(&exe).args(&args).spawn().map(|_| ()).map_err(start_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    /// Spaces, quotes and umlauts stay inside one argument on every system: nothing is joined into a shell string.
    #[test]
    fn command_per_system_is_an_argument_list() {
        let file = Path::new("/Users/me/Bilder/Grüße aus \"Köln\"/DP1M 0100.jpg");
        let (p, a) = command(Os::Mac, Path::new("/Applications/Faststone Viewer.app"), file, None).unwrap();
        assert_eq!(p, "open");
        assert_eq!(strings(&a), ["-a", "/Applications/Faststone Viewer.app", "/Users/me/Bilder/Grüße aus \"Köln\"/DP1M 0100.jpg"]);
        let wfile = Path::new(r"C:\Users\Philipp\Bilder\Export Ä\bild 1.jpg");
        let (p, a) = command(Os::Windows, Path::new(r"C:\Program Files (x86)\FastStone Image Viewer\FSViewer.exe"), wfile, None).unwrap();
        assert_eq!(p, r"C:\Program Files (x86)\FastStone Image Viewer\FSViewer.exe");
        assert_eq!(strings(&a), [r"C:\Users\Philipp\Bilder\Export Ä\bild 1.jpg"]);
        let (p, a) = command(Os::Linux, Path::new("/usr/bin/gimp"), file, None).unwrap();
        assert_eq!(p, "/usr/bin/gimp");
        assert_eq!(a.len(), 1);
        // a command name without a path (Linux): looked up in PATH
        let (p, _) = command(Os::Linux, Path::new("eog"), file, None).unwrap();
        assert_eq!(p, "eog");
    }

    #[test]
    fn desktop_entries() {
        let text = "[Desktop Action new]\nExec=wrong %U\n\n[Desktop Entry]\nName=Image Viewer\nName[de]=Bildbetrachter\nExec=eog --new-instance %U\nIcon=eog\n";
        assert_eq!(desktop_name(text).as_deref(), Some("Image Viewer"));
        let file = Path::new("/home/p/Export Ö/a b.jpg");
        let (p, a) = command(Os::Linux, Path::new("/usr/share/applications/org.gnome.eog.desktop"), file, Some(text)).unwrap();
        assert_eq!(p, "eog");
        assert_eq!(strings(&a), ["--new-instance", "/home/p/Export Ö/a b.jpg"]);
        // quotes, escapes, dropped codes, %% and the file appended when the line has no code
        assert_eq!(strings(&exec_args(r#""/opt/My App/run" --name=%c %i -x "a \"b\"" 100%%"#, file)), ["/opt/My App/run", "--name=", "-x", "a \"b\"", "100%", "/home/p/Export Ö/a b.jpg"]);
        assert_eq!(strings(&exec_args(r"run\sme %f", file)), ["run", "me", "/home/p/Export Ö/a b.jpg"]);
        // no Exec line, an empty one
        assert_eq!(command(Os::Linux, Path::new("x.desktop"), file, Some("[Desktop Entry]\nName=x\n")), Err(Error::NoCommand));
        assert_eq!(command(Os::Linux, Path::new("x.desktop"), file, Some("[Desktop Entry]\nExec=\n")), Err(Error::NoCommand));
    }

    #[test]
    fn names_and_missing_programs() {
        assert_eq!(display_name(Path::new("/Applications/Preview.app")), "Preview");
        assert_eq!(display_name(Path::new("/Programme/FSViewer.exe")), "FSViewer");
        assert_eq!(display_name(Path::new("eog")), "eog");
        let dir = sysdirs::temp_dir().join(format!("graineo-open-with-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let file = dir.join("ä b.jpg");
        sysdirs::vfs::write(&file, b"x").unwrap();
        assert_eq!(run(&dir.join("Gone.app"), &file), Err(Error::ProgramMissing));
        assert_eq!(run(Path::new("/bin/echo"), &dir.join("fehlt.jpg")), Err(Error::FileMissing));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}
