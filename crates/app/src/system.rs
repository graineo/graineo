//! Open files and folders with the system or reveal them in the file manager (macOS Finder, Windows Explorer, Linux `xdg-open`).

use std::ffi::OsStr;

/// Open a file, folder or address with the responsible application.
pub fn open(p: impl AsRef<OsStr>) {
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
    let _ = std::process::Command::new(program).arg(p.as_ref()).spawn();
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
    if cfg!(windows) {
        let mut a = std::ffi::OsString::from("/select,");
        a.push(p.as_ref());
        let _ = std::process::Command::new("explorer").arg(a).spawn();
    } else if cfg!(target_os = "linux") {
        // no portable "select": open the folder (for a folder: the folder itself)
        let p = std::path::Path::new(p.as_ref());
        let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    } else {
        let _ = std::process::Command::new("open").arg("-R").arg(p.as_ref()).spawn();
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

/// "Danach im Finder zeigen" (export) in the words of this system.
pub fn show_after_label() -> &'static str {
    match FileManager::current() {
        FileManager::Finder => crate::tr("Danach im Finder zeigen"),
        FileManager::Explorer => crate::tr("Danach im Explorer zeigen"),
        FileManager::Other => crate::tr("Danach im Dateimanager zeigen"),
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
            for t in [show_label(), show_after_label(), show_report_label()] {
                assert!(!t.contains("Finder"), "{t}");
            }
        }
    }
}
