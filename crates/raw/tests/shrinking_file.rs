//! A RAW file that gets shorter while it is read (another program saves over it, a network drive goes away) is an
//! error or a complete photo, never the end of the program: a memory mapping raises SIGBUS there.

use rawler::rawsource::RawSource;
use std::path::PathBuf;

const CHILD: &str = "GRAINEO_TEST_SHRINKING_CHILD";

fn file(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("graineo-shrinking-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// The dangerous part runs in a child process (this test again), so that a crash is a result and not the end.
#[test]
fn a_file_cut_short_after_opening_does_not_end_the_program() {
    if std::env::var_os(CHILD).is_some() {
        let path = file("cut.raw");
        std::fs::write(&path, vec![7u8; 8 << 20]).unwrap();
        let source = RawSource::new(&path).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_len(4096).unwrap();
        let sum: u64 = source.buf().iter().map(|&b| u64::from(b)).sum();
        assert_eq!(sum, 7 * (8 << 20), "what was opened stays readable");
        // cut short and written again while it is opened: whole, short or an error that says so
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let f = std::fs::File::options().write(true).open(&path).unwrap();
                    f.set_len(8 << 20).unwrap();
                    std::thread::yield_now();
                    f.set_len(4096).unwrap();
                }
            });
            for _ in 0..300 {
                match RawSource::new(&path) {
                    Ok(s) => assert!([4096, 8 << 20].contains(&s.buf().len())),
                    Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof, "{e}"),
                }
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            writer.join().unwrap();
        });
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_file_cut_short_after_opening_does_not_end_the_program", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
}
