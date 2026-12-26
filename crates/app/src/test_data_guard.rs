//! Guard of the UI tests: they must never touch the user's real library, settings or previews.

/// Does this test program have a data folder of its own? Either `GRAINEO_DATA_DIR` names one, or the program is a
/// cargo test program, which gets `<temp>/graineo-test-<pid>` for data, caches and logs (`sysdirs::test_program_dir`,
/// used by `library::data_dir` and `sysdirs::app_logs_dir`), so a bare `cargo test` is safe, too.
pub fn own_data() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() || sysdirs::test_program_dir().is_some()
}

#[cfg(test)]
mod tests {
    /// The app declares itself a real program before anything else in `main`: without it the user would see an empty
    /// library in a temp folder. (Every start of the app goes through this `main`: updates, "Sicherung ansehen", the
    /// restart after a lost graphics device.) The browser build has no user folders and needs no call.
    #[test]
    fn the_app_declares_itself_first() {
        let main = include_str!("main.rs");
        let body = main.split("fn main() -> eframe::Result {\n").nth(1).expect("main of the app");
        let first = body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")).unwrap();
        assert_eq!(first, "sysdirs::declare_real_program();");
    }
}
