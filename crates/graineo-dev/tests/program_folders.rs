//! The command-line tool is a real program: without `GRAINEO_DATA_DIR` it means the library in the user's data folder
//! (and refuses it without its switch), not a folder in the temp directory.

#[test]
fn the_tool_knows_the_users_library() {
    let home = std::env::temp_dir().join(format!("graineo-tool-home-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_graineo-dev"));
    c.arg("lr-handover-dry-run").env_remove("GRAINEO_DATA_DIR").env_remove("GRAINEO_LIBRARY_DB");
    for k in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
        c.env(k, &home);
    }
    let out = c.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success() && text.contains("refusing to open the real library") && text.contains(&*home.to_string_lossy()), "{text}");
    std::fs::remove_dir_all(&home).unwrap();
}
