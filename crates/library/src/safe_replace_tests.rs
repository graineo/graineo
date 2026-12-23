//! Tests of the safe replacement of a file: attributes survive, every failure leaves the original as it was, a crash in
//! any phase leaves either the whole old or the whole new file.

use super::*;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-safe-replace-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(p: &Path, bytes: &[u8]) -> Stamp {
    std::fs::write(p, bytes).unwrap();
    Stamp::of(p).unwrap()
}

fn go(p: &Path, data: &[u8], expect: &Stamp, hooks: &Hooks) -> Result<Stamp, Fail> {
    replace_preserving(p, data, expect, Duration::from_secs(30), Flush::Drive, hooks, &mut Timing::default(), &mut |_| Ok(()))
}

fn leftovers(d: &Path) -> Vec<String> {
    std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tmp")).collect()
}

#[test]
fn replaces_whole_and_leaves_nothing_behind() {
    let d = dir("whole");
    let p = d.join("a.jpg");
    let st = put(&p, b"old content");
    let new = go(&p, b"new content, longer", &st, &Hooks::default()).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"new content, longer");
    assert_eq!(new, Stamp::of(&p).unwrap());
    assert!(leftovers(&d).is_empty());
}

#[cfg(unix)]
#[test]
fn rights_attributes_and_creation_date_survive() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("attrs");
    let p = d.join("a.jpg");
    put(&p, b"old");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
    #[cfg(target_os = "macos")]
    let born = std::fs::metadata(&p).unwrap().created().ok();
    #[cfg(target_os = "macos")]
    {
        let tag = std::process::Command::new("xattr").args(["-w", "com.apple.metadata:_kMDItemUserTags", "bplist", p.to_str().unwrap()]).status().unwrap();
        assert!(tag.success());
        assert!(std::process::Command::new("xattr").args(["-w", "user.graineo-test", "hello", p.to_str().unwrap()]).status().unwrap().success());
    }
    // the stamp is taken after the attributes were set (they change the change time too)
    let st = Stamp::of(&p).unwrap();
    // a day later in the old file's creation date would show: make the old file "older" than the replacement
    std::thread::sleep(Duration::from_millis(1100));
    go(&p, b"new", &st, &Hooks::default()).unwrap();
    let m = std::fs::metadata(&p).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o640);
    // Linux has no call that sets the birth time: not kept there, and not asserted
    #[cfg(target_os = "macos")]
    if let (Some(a), Some(b)) = (born, m.created().ok()) {
        let diff = if a > b { a.duration_since(b) } else { b.duration_since(a) }.unwrap();
        assert!(diff < Duration::from_millis(50), "creation date kept ({diff:?})");
    }
    #[cfg(target_os = "macos")]
    {
        let read = |name: &str| String::from_utf8(std::process::Command::new("xattr").args(["-p", name, p.to_str().unwrap()]).output().unwrap().stdout).unwrap();
        assert_eq!(read("user.graineo-test").trim(), "hello");
        assert_eq!(read("com.apple.metadata:_kMDItemUserTags").trim(), "bplist", "Finder tags survive");
    }
}

#[test]
fn read_only_link_and_changed_files_are_not_touched() {
    let d = dir("refuse");
    // read-only
    let p = d.join("ro.jpg");
    let st = put(&p, b"old");
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&p, perm).unwrap();
    assert!(matches!(go(&p, b"new", &st, &Hooks::default()), Err(Fail::ReadOnly)));
    assert_eq!(std::fs::read(&p).unwrap(), b"old");
    // changed since it was read
    let q = d.join("c.jpg");
    let st = put(&q, b"old");
    std::fs::write(&q, b"someone else").unwrap();
    assert!(matches!(go(&q, b"new", &st, &Hooks::default()), Err(Fail::Changed)));
    assert_eq!(std::fs::read(&q).unwrap(), b"someone else");
    // changed during the write (between reading back and the last look)
    let r = d.join("r.jpg");
    let st = put(&r, b"old");
    assert!(matches!(go(&r, b"new", &st, &Hooks { touch_original: true, ..Default::default() }), Err(Fail::Changed)));
    assert_eq!(std::fs::read(&r).unwrap(), b"old");
    let target = d.join("t.jpg");
    let st = put(&target, b"old");
    // a symbolic link (on Windows only where the person may create one)
    let link = d.join("l.jpg");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, &link).is_ok();
    if made {
        assert!(matches!(go(&link, b"new", &st, &Hooks::default()), Err(Fail::ReadOnly)), "a link is never replaced");
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
    } else {
        eprintln!("symbolic link not allowed here: link case skipped");
    }
    let hard = d.join("h.jpg");
    std::fs::hard_link(&target, &hard).unwrap();
    assert!(matches!(go(&target, b"new", &Stamp::of(&target).unwrap(), &Hooks::default()), Err(Fail::ReadOnly)), "hard links would keep the old content");
    assert_eq!(std::fs::read(&hard).unwrap(), b"old");
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
}

#[test]
fn apple_photos_library_is_never_written() {
    let d = dir("apple").join("Meine.photoslibrary").join("originals");
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("a.jpg");
    let st = put(&p, b"old");
    assert!(matches!(go(&p, b"new", &st, &Hooks::default()), Err(Fail::Apple)));
    assert_eq!(std::fs::read(&p).unwrap(), b"old");
}

/// Crash (the process ends) after each phase: in a child process, the parent then looks at the folder.
#[test]
fn crash_in_every_phase_leaves_the_old_or_the_new_file_whole() {
    if std::env::var_os("GRAINEO_SAFE_REPLACE_CHILD").is_some() {
        return;
    }
    for phase in ["created", "written", "flushed", "verified", "replaced"] {
        let d = dir(&format!("crash-{phase}"));
        let p = d.join("a.jpg");
        let old = vec![1u8; 300_000];
        let mut new = vec![2u8; 400_000];
        new[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
        put(&p, &old);
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new(exe)
            .args(["--exact", "safe_replace::tests::crash_child", "--nocapture", "--test-threads=1"])
            .env("GRAINEO_SAFE_REPLACE_CHILD", &d)
            .env("GRAINEO_SAFE_REPLACE_PHASE", phase)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{phase}: the child ends abnormally");
        let now = std::fs::read(&p).unwrap();
        if phase == "replaced" {
            assert_eq!(now, new, "{phase}");
        } else {
            assert_eq!(now, old, "{phase}: the original is whole");
        }
        // a leftover is one of ours and is cleaned up later, only when old
        let left = leftovers(&d);
        assert!(left.len() <= 1 && left.iter().all(|n| n.starts_with(".a.jpg.graineo-")), "{phase}: {left:?}");
        assert_eq!(sweep_orphans(&d), 0, "fresh leftovers stay for the hour");
        for n in &left {
            let f = std::fs::OpenOptions::new().write(true).open(d.join(n)).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
        }
        assert_eq!(sweep_orphans(&d), left.len(), "{phase}");
        assert_eq!(std::fs::read(&p).unwrap(), now);
    }
}

#[test]
fn crash_child() {
    let (Some(d), Ok(phase)) = (std::env::var_os("GRAINEO_SAFE_REPLACE_CHILD"), std::env::var("GRAINEO_SAFE_REPLACE_PHASE")) else { return };
    let p = PathBuf::from(d).join("a.jpg");
    let st = Stamp::of(&p).unwrap();
    let phase: &'static str = ["created", "written", "flushed", "verified", "replaced"].into_iter().find(|n| *n == phase).unwrap();
    let mut new = vec![2u8; 400_000];
    new[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    let _ = go(&p, &new, &st, &Hooks { crash_after: Some(phase), ..Default::default() });
}

#[test]
fn sweep_removes_only_old_files_of_the_own_pattern() {
    let d = dir("sweep");
    let old = |n: &str| {
        let p = d.join(n);
        std::fs::write(&p, [0xFF, 0xD8, 0xFF, 0xE0, 1]).unwrap();
        std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
        p
    };
    let ours = old(".a.jpg.graineo-4242-7.tmp");
    let others = [old(".a.jpg.tmp"), old("b.graineo-1-2.tmp"), old(".x.graineo-abc-1.tmp"), old("photo.jpg"), old(".x.graineo-1-2-3.tmp"), old(".a.jpg.graineo-4242-8.txt")];
    let fresh = d.join(".b.jpg.graineo-4242-9.tmp");
    std::fs::write(&fresh, b"x").unwrap();
    // old, of the pattern, but not what we write (no JPEG): not ours to remove
    let alien = d.join(".c.jpg.graineo-4242-3.tmp");
    std::fs::write(&alien, b"my notes").unwrap();
    std::fs::OpenOptions::new().write(true).open(&alien).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
    assert_eq!(sweep_orphans(&d), 1);
    assert!(!ours.exists() && fresh.exists() && alien.exists() && others.iter().all(|p| p.exists()));
}

/// The old file kept aside while it is exchanged (Windows) is given back when its name is missing, never removed.
#[test]
fn sweep_gives_back_an_old_file_kept_aside_and_never_removes_it() {
    let d = dir("sweep-backup");
    let aside = |n: &str, body: &[u8]| {
        let p = d.join(n);
        std::fs::write(&p, body).unwrap();
        std::fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
        p
    };
    // the replacement stopped between its renames: no a.jpg, the original under the backup name, the new file under its own
    let original = aside(".a.jpg.graineo-orig-4242-1.bak", b"the original photo");
    let new = aside(".a.jpg.graineo-4242-2.tmp", &[0xFF, 0xD8, 0xFF, 9]);
    // here the name is taken (the replacement went through, the removal did not): the old version goes
    let taken = d.join("b.jpg");
    std::fs::write(&taken, b"new b").unwrap();
    let stale = aside(".b.jpg.graineo-orig-4242-3.bak", b"old b");
    // the replacement went through, the removal failed, and the person moved the photo away later: no ghost, no new file
    let ghost = aside(".c.jpg.graineo-orig-4242-5.bak", b"old c");
    assert_eq!(sweep_orphans(&d), 3, "one given back, the stale one of b removed, the new file of the stopped replacement removed");
    assert_eq!(std::fs::read(d.join("a.jpg")).unwrap(), b"the original photo");
    assert!(!original.exists() && !new.exists());
    assert!(!stale.exists() && std::fs::read(&taken).unwrap() == b"new b");
    assert!(ghost.exists() && !d.join("c.jpg").exists(), "never given back without the mark of a stopped replacement");
    assert_eq!(sweep_orphans(&d), 0);
    // the pattern of the new file never matches a backup name
    assert_ne!(backup_path(&d.join("a.jpg")).extension(), temp_path(&d.join("a.jpg")).extension());
}

fn go_announcing(p: &Path, data: &[u8], expect: &Stamp, announce: &mut dyn FnMut(&Stamp) -> Result<(), String>) -> Result<Stamp, Fail> {
    replace_preserving(p, data, expect, Duration::from_secs(30), Flush::Drive, &Hooks::default(), &mut Timing::default(), announce)
}

/// The caller's bookkeeping (`announce`) can wait for a lock for a long time: whatever happens to the original meanwhile
/// is seen by the last look, which comes after it, right before the rename.
#[test]
fn a_change_while_the_caller_notes_the_new_state_is_seen_before_the_rename() {
    let d = dir("announce-change");
    let p = d.join("a.jpg");
    let st = put(&p, b"old content");
    // another program saves the photo meanwhile
    let r = go_announcing(&p, b"our new content", &st, &mut |_| {
        std::fs::write(&p, b"someone elses new content").unwrap();
        Ok(())
    });
    assert!(matches!(r, Err(Fail::Changed)), "{r:?}");
    assert_eq!(std::fs::read(&p).unwrap(), b"someone elses new content");
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
    // same size, modification time set back (a program that keeps the time): the change time gives it away
    let q = d.join("q.jpg");
    let st = put(&q, b"old content");
    let r = go_announcing(&q, b"our new content", &st, &mut |_| {
        let o = std::fs::OpenOptions::new().write(true).open(&q).unwrap();
        std::io::Write::write_all(&mut &o, b"OLD CONTENT").unwrap();
        o.set_modified(std::time::UNIX_EPOCH + Duration::from_nanos((st.mtime_ns) as u64)).unwrap();
        drop(o);
        eprintln!("DIAG expected {st:?}\nDIAG now      {:?}", Stamp::of(&q));
        Ok(())
    });
    assert!(matches!(r, Err(Fail::Changed)), "{r:?} expected {st:?} now {:?}", Stamp::of(&q));
    assert_eq!(std::fs::read(&q).unwrap(), b"OLD CONTENT");
}

#[test]
fn a_file_moved_while_the_caller_notes_the_new_state_is_not_written_at_its_old_place() {
    let d = dir("announce-move");
    let p = d.join("a.jpg");
    let st = put(&p, b"old content");
    let moved = d.join("moved.jpg");
    let r = go_announcing(&p, b"our new content", &st, &mut |_| {
        std::fs::rename(&p, &moved).unwrap();
        Ok(())
    });
    assert!(matches!(r, Err(Fail::Gone)), "{r:?}");
    assert!(!p.exists(), "no file appears at the old place");
    assert_eq!(std::fs::read(&moved).unwrap(), b"old content");
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
}

#[cfg(unix)]
#[test]
fn file_systems_without_a_full_flush_or_attributes_are_told_from_real_errors() {
    assert!(crate::safe_replace_sys::full_flush_unsupported(Some(libc::ENOTSUP)));
    assert!(crate::safe_replace_sys::full_flush_unsupported(Some(libc::ENOTTY)));
    assert!(!crate::safe_replace_sys::full_flush_unsupported(Some(libc::EIO)), "a real write error is not a missing feature");
    assert!(!crate::safe_replace_sys::full_flush_unsupported(Some(libc::ENOSPC)));
    assert!(crate::safe_replace_sys::attr_unsupported(Some(libc::EINVAL)));
    assert!(!crate::safe_replace_sys::attr_unsupported(Some(libc::EACCES)));
    // a local drive takes the full flush
    let d = dir("flush");
    let f = std::fs::File::create(d.join("x")).unwrap();
    assert!(crate::safe_replace_sys::flush(&f, Flush::Full).is_ok());
}

#[cfg(target_os = "macos")]
#[test]
fn full_drive_leaves_the_original_whole() {
    let base = dir("full");
    let img = base.join("small.dmg");
    let mount = base.join("mnt");
    std::fs::create_dir_all(&mount).unwrap();
    let run = |args: &[&str]| std::process::Command::new("hdiutil").args(args).output().unwrap();
    assert!(run(&["create", "-size", "6m", "-fs", "HFS+", "-volname", "EMBEDFULL", img.to_str().unwrap()]).status.success());
    assert!(run(&["attach", img.to_str().unwrap(), "-mountpoint", mount.to_str().unwrap(), "-nobrowse"]).status.success());
    let result = std::panic::catch_unwind(|| {
        let p = mount.join("a.jpg");
        let old = vec![1u8; 2 << 20];
        let st = put(&p, &old);
        let r = go(&p, &vec![2u8; 3 << 20], &st, &Hooks::default());
        assert!(matches!(r, Err(Fail::Full)), "{r:?}");
        assert_eq!(std::fs::read(&p).unwrap(), old, "the original is whole");
        assert!(leftovers(&mount).is_empty(), "{:?}", leftovers(&mount));
    });
    let _ = run(&["detach", mount.to_str().unwrap(), "-force"]);
    let _ = std::fs::remove_file(&img);
    result.unwrap();
}

/// The folder is flushed after the replacement (Unix; the counter is bumped by every successful folder `fsync`).
#[cfg(unix)]
#[test]
fn the_folder_is_flushed_after_the_rename() {
    let d = dir("dirsync");
    let p = d.join("a.jpg");
    let st = put(&p, b"old");
    let before = crate::safe_replace_sys::DIR_SYNCS.load(Ordering::Relaxed);
    go(&p, b"new", &st, &Hooks::default()).unwrap();
    assert!(crate::safe_replace_sys::DIR_SYNCS.load(Ordering::Relaxed) > before);
}

/// Extended attributes (`user.*`) and a POSIX ACL survive; the group of the old file too.
#[cfg(target_os = "linux")]
#[test]
fn linux_xattrs_acl_and_group_survive() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let d = dir("linux-attrs");
    let p = d.join("a.jpg");
    let st = put(&p, b"old");
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: valid C strings and buffer
    let r = unsafe { libc::setxattr(c.as_ptr(), c"user.graineo-test".as_ptr(), b"hello".as_ptr() as *const _, 5, 0) };
    if r != 0 {
        eprintln!("no user xattrs on this file system: skipped");
        return;
    }
    let acl = std::process::Command::new("setfacl").args(["-m", "u:nobody:r", p.to_str().unwrap()]).status().map(|s| s.success()).unwrap_or(false);
    // a group of the process other than the primary one
    let mut groups = [0 as libc::gid_t; 64];
    // SAFETY: buffer of 64 entries
    let n = unsafe { libc::getgroups(64, groups.as_mut_ptr()) }.max(0) as usize;
    let st = if let Some(g) = groups[..n].iter().copied().find(|g| *g != std::fs::metadata(&p).unwrap().gid()) {
        std::os::unix::fs::chown(&p, None, Some(g)).unwrap();
        Stamp::of(&p).unwrap()
    } else {
        eprintln!("no second group: group case skipped");
        st
    };
    let facl = |p: &Path| String::from_utf8_lossy(&std::process::Command::new("getfacl").args(["-c", "-p"]).arg(p).output().map(|o| o.stdout).unwrap_or_default()).into_owned();
    let (mode0, gid0, facl0) = (std::fs::metadata(&p).unwrap().mode(), std::fs::metadata(&p).unwrap().gid(), facl(&p));
    go(&p, b"new", &st, &Hooks::default()).unwrap();
    let mut buf = [0u8; 16];
    // SAFETY: buffer of 16 bytes
    let n = unsafe { libc::getxattr(c.as_ptr(), c"user.graineo-test".as_ptr(), buf.as_mut_ptr() as *mut _, 16) };
    assert_eq!(&buf[..n.max(0) as usize], b"hello", "user attribute kept");
    let m = std::fs::metadata(&p).unwrap();
    assert_eq!((m.mode(), m.gid()), (mode0, gid0), "mode and group kept");
    if acl {
        assert_eq!(facl(&p), facl0, "ACL kept");
        assert!(facl0.contains("user:nobody:r"), "{facl0}");
    } else {
        eprintln!("setfacl missing: ACL case skipped");
    }
}

/// A file system that cannot hold the new file: the original stays whole. `GRAINEO_TEST_SMALL_DIR` is a folder on a small
/// file system (a few MB); without it the test says so and does nothing (the scripts that run on Linux set it).
#[cfg(not(target_os = "macos"))]
#[test]
fn full_drive_leaves_the_original_whole_on_a_small_file_system() {
    let Some(base) = std::env::var_os("GRAINEO_TEST_SMALL_DIR").map(PathBuf::from) else {
        eprintln!("GRAINEO_TEST_SMALL_DIR not set: skipped");
        return;
    };
    let d = base.join(format!("t-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("a.jpg");
    let old = vec![1u8; 2 << 20];
    let st = put(&p, &old);
    let r = go(&p, &vec![2u8; 6 << 20], &st, &Hooks::default());
    let left = leftovers(&d);
    let same = std::fs::read(&p).unwrap() == old;
    let _ = std::fs::remove_dir_all(&d);
    assert!(matches!(r, Err(Fail::Full)), "{r:?}");
    assert!(same, "the original is whole");
    assert!(left.is_empty(), "{left:?}");
}

/// A write error "no room" (the room was there when looked at, gone while writing) is "drive full", not a fault.
#[cfg(unix)]
#[test]
fn no_room_while_writing_counts_as_full() {
    assert!(matches!(Fail::from(std::io::Error::from_raw_os_error(libc::ENOSPC)), Fail::Full));
    assert!(matches!(Fail::from(std::io::Error::from_raw_os_error(libc::EDQUOT)), Fail::Full));
    assert!(matches!(Fail::from(std::io::Error::from_raw_os_error(libc::EROFS)), Fail::ReadOnly));
}

/// Windows: alternate data streams (Mark of the Web), the creation date and the read-only/hidden state of the old file
/// survive, the temporary file is hidden, a backup of the old file is not left.
#[cfg(windows)]
#[test]
fn windows_streams_creation_date_and_attributes_survive() {
    use std::os::windows::fs::MetadataExt;
    let d = dir("win-attrs");
    let p = d.join("a.jpg");
    put(&p, b"old");
    let stream = format!("{}:Zone.Identifier", p.display());
    std::fs::write(&stream, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    let st = Stamp::of(&p).unwrap();
    let born = std::fs::metadata(&p).unwrap().created().unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    go(&p, b"new", &st, &Hooks::default()).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"new");
    assert_eq!(std::fs::read(&stream).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n", "alternate data stream kept");
    let m = std::fs::metadata(&p).unwrap();
    let diff = {
        let a = m.created().unwrap();
        if a > born { a.duration_since(born) } else { born.duration_since(a) }.unwrap()
    };
    assert!(diff < Duration::from_millis(50), "creation date kept ({diff:?})");
    assert_eq!(m.file_attributes() & 0x2, 0, "not hidden");
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
}

/// Windows: a file another program holds open without allowing deletion is "busy" (tried again later), not an error.
#[cfg(windows)]
#[test]
fn windows_open_file_is_busy_and_stays_whole() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = dir("win-busy");
    let p = d.join("a.jpg");
    let st = put(&p, b"old");
    // read and write allowed to others, deleting (= replacing) not
    let _held = std::fs::OpenOptions::new().read(true).share_mode(3).open(&p).unwrap();
    let r = go(&p, b"new", &st, &Hooks::default());
    assert!(matches!(r, Err(Fail::Busy)), "{r:?}");
    assert_eq!(std::fs::read(&p).unwrap(), b"old");
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
    // nothing allowed to others at all
    drop(_held);
    let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
    let r = go(&p, b"new", &st, &Hooks::default());
    assert!(matches!(r, Err(Fail::Busy)), "{r:?}");
    assert!(leftovers(&d).is_empty(), "{:?}", leftovers(&d));
}

/// Windows: paths beyond 259 characters.
#[cfg(windows)]
#[test]
fn windows_long_paths_work() {
    let mut d = dir("win-long");
    while d.as_os_str().len() < 300 {
        d = d.join("a-folder-with-a-fairly-long-name-to-reach-the-limit");
    }
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("a.jpg");
    let st = put(&p, b"old");
    go(&p, b"new content", &st, &Hooks::default()).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"new content");
    assert!(leftovers(&d).is_empty());
}

/// Windows: a hidden old file stays hidden, and the plain attributes of the old file are the new file's (the new file is
/// created hidden, which must not hide a photo that was not).
#[cfg(windows)]
#[test]
fn windows_hidden_state_follows_the_old_file() {
    use std::os::windows::fs::MetadataExt;
    let d = dir("win-hidden");
    let p = d.join("hidden.jpg");
    put(&p, b"old");
    assert!(std::process::Command::new("attrib").args(["+H", p.to_str().unwrap()]).status().unwrap().success());
    let st = Stamp::of(&p).unwrap();
    go(&p, b"new", &st, &Hooks::default()).unwrap();
    assert_ne!(std::fs::metadata(&p).unwrap().file_attributes() & 0x2, 0, "still hidden");
    assert!(leftovers(&d).is_empty() && std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".bak")), "no backup is left");
}
