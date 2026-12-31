//! Open files and folders with the system or reveal them in the file manager (macOS Finder, Windows Explorer, Linux `xdg-open`),
//! or open a file with a program the user chose ([`open_with`]).

use std::ffi::OsStr;

pub mod open_with;

/// Open a file, folder or address with the responsible application.
pub fn open(p: impl AsRef<OsStr>) {
    // a test run never opens windows on the desktop of whoever runs it
    if cfg!(test) {
        return;
    }
    // browser: no files of its own to open, only addresses; the page opens them in a new tab
    if crate::browser::ACTIVE {
        crate::browser::open_link(&p.as_ref().to_string_lossy());
        return;
    }
    #[cfg(windows)]
    {
        shell_execute(p.as_ref());
        return;
    }
    #[allow(unreachable_code)]
    let program = if cfg!(target_os = "linux") {
        "xdg-open"
    } else {
        "open"
    };
    let _ = sysdirs::process::Command::new(program).arg(p.as_ref()).spawn();
}

/// Windows: `ShellExecuteW` with "open" hands files, folders and addresses to their default application.
/// `explorer.exe <url>` fails on long addresses with a query (the pre-filled issue page of Help → Report a
/// Problem …) and silently opens a folder window instead.
#[cfg(windows)]
fn shell_execute(p: &OsStr) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let target = wide(p);
    let verb = wide(OsStr::new("open"));
    // SAFETY: both strings are NUL-terminated UTF-16 buffers that live until the call returns.
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // values <= 32 are errors; fall back to explorer for files and folders
    if r as isize <= 32 {
        let _ = std::process::Command::new("explorer").arg(p).spawn();
    }
}

/// Reveal a file in the file manager (selected).
pub fn show(p: impl AsRef<OsStr>) {
    // a test run never opens windows on the desktop of whoever runs it
    if cfg!(test) {
        return;
    }
    if cfg!(windows) {
        let mut a = std::ffi::OsString::from("/select,");
        a.push(p.as_ref());
        let _ = sysdirs::process::Command::new("explorer").arg(a).spawn();
    } else if cfg!(target_os = "linux") {
        // no portable "select": open the folder (for a folder: the folder itself)
        let p = std::path::Path::new(p.as_ref());
        let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
        let _ = sysdirs::process::Command::new("xdg-open").arg(dir).spawn();
    } else {
        let _ = sysdirs::process::Command::new("open").arg("-R").arg(p.as_ref()).spawn();
    }
}

/// The file manager of this system, as the UI names it: Finder (macOS), Explorer (Windows), file manager (Linux).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileManager {
    Finder,
    Explorer,
    Other,
}

impl FileManager {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Explorer
        } else if cfg!(target_os = "macos") {
            Self::Finder
        } else {
            Self::Other
        }
    }
}

/// "Im Finder zeigen" in the words of this system (menu entries and buttons that call [`show`]).
pub fn show_label() -> &'static str {
    show_label_on(FileManager::current())
}

pub fn show_label_on(m: FileManager) -> &'static str {
    match m {
        FileManager::Finder => crate::tr("Im Finder zeigen"),
        FileManager::Explorer => crate::tr("Im Explorer zeigen"),
        FileManager::Other => crate::tr("Im Dateimanager zeigen"),
    }
}

/// "Bericht im Finder zeigen" in the words of this system.
pub fn show_report_label() -> &'static str {
    match FileManager::current() {
        FileManager::Finder => crate::tr("Bericht im Finder zeigen"),
        FileManager::Explorer => crate::tr("Bericht im Explorer zeigen"),
        FileManager::Other => crate::tr("Bericht im Dateimanager zeigen"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows says Explorer, Linux file manager: "Finder" only on the Mac.
    #[test]
    fn file_manager_named_per_system() {
        assert_eq!(show_label_on(FileManager::Finder), "Im Finder zeigen");
        assert_eq!(show_label_on(FileManager::Explorer), "Im Explorer zeigen");
        assert_eq!(show_label_on(FileManager::Other), "Im Dateimanager zeigen");
        if !cfg!(target_os = "macos") {
            for t in [show_label(), show_report_label()] {
                assert!(!t.contains("Finder"), "{t}");
            }
        }
    }
}

/// The system trash (macOS, Windows, Linux: the `trash` crate). The browser build has no trash: every call fails
/// with [`trash::Error`] and the caller shows its usual error (moving into the trash is never silently skipped).
pub mod trash {
    #[cfg(not(target_family = "wasm"))]
    pub use ::trash::{delete, delete_all, Error};

    #[cfg(target_family = "wasm")]
    pub use web::{delete, delete_all, Error};

    /// An app replaced by an update into the trash, from this process itself. On the Mac [`delete`] asks the Finder
    /// through `osascript`, which does not carry our signature: macOS refuses it another app's bundle and says so to the
    /// user ("App Management"). Photos keep the Finder's way: only with it "Put Back" works on every system.
    pub fn delete_app<T: AsRef<std::path::Path>>(path: T) -> Result<(), Error> {
        #[cfg(target_os = "macos")]
        {
            use ::trash::macos::{DeleteMethod, TrashContextExtMacos};
            let mut context = ::trash::TrashContext::new();
            context.set_delete_method(DeleteMethod::NsFileManager);
            context.delete(path)
        }
        #[cfg(not(target_os = "macos"))]
        delete(path)
    }

    /// Only a throwaway bundle made here is moved, and taken out of the trash again.
    #[cfg(all(test, target_os = "macos"))]
    mod tests {
        #[test]
        fn a_replaced_app_goes_to_the_trash_and_is_not_deleted() {
            let name = format!("graineo-trash-test-{}.app", std::process::id());
            let dir = std::env::temp_dir().join("graineo-trash-test");
            let app = dir.join(&name);
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/nothing"), b"throwaway").unwrap();
            super::delete_app(&app).unwrap();
            assert!(!app.exists());
            // the list of the trash itself may be closed to this process, a path in it is not
            let there = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".Trash").join(&name);
            assert_eq!(std::fs::read(there.join("Contents/MacOS/nothing")).unwrap(), b"throwaway");
            std::fs::remove_dir_all(&there).unwrap();
            let _ = std::fs::remove_dir(&dir);
        }
    }

    #[cfg(target_family = "wasm")]
    mod web {
        use std::path::Path;

        /// No trash in a browser.
        #[derive(Debug)]
        pub struct Error;

        impl std::fmt::Display for Error {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("no trash in the browser")
            }
        }

        impl std::error::Error for Error {}

        pub fn delete<T: AsRef<Path>>(_path: T) -> Result<(), Error> {
            Err(Error)
        }

        pub fn delete_all<I, T>(_paths: I) -> Result<(), Error>
        where
            I: IntoIterator<Item = T>,
            T: AsRef<Path>,
        {
            Err(Error)
        }
    }
}
