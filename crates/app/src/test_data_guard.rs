//! Guard of the UI tests: they must never touch the user's real library, settings or previews.

/// Does this test program have a data folder of its own? Either `GRAINEO_DATA_DIR` names one, or the program is a
/// cargo test program, which gets `<temp>/graineo-test-<pid>` for data, caches and logs (`sysdirs::test_program_dir`,
/// used by `library::data_dir` and `sysdirs::app_logs_dir`), so a bare `cargo test` is safe, too.
pub fn own_data() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() || sysdirs::test_program_dir().is_some()
}
