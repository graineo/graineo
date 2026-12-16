//! Windows probe for moving files into the Recycle Bin while another handle holds them.
//!
//! Works only inside `%TEMP%\graineo-trashtest\` on files it creates itself, and removes from the Recycle Bin only
//! the entries it put there (matched by the original folder). Cases:
//! A old call (`trash::delete_all`) while two files are held (memory map / handle without delete sharing),
//! B `library::trash_retry` while the holder lets go after ~300 ms, C a file that stays locked, D paths with "/",
//! E Recycle Bin check and clean-up after every case.
#[cfg(not(windows))]
fn main() {
    eprintln!("trash_probe runs on Windows only");
}

#[cfg(windows)]
mod probe {
    use library::trash_retry::{self, DELAYS};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const NAMES: [&str; 6] = ["DSCF1180", "DSCF1181", "DSCF1182", "DSCF1183", "DSCF1184", "DSCF1185"];

    /// How a file is held.
    #[derive(Clone, Copy, Debug)]
    enum Hold {
        /// `File::open` + `Mmap::map` (std opens with read/write/delete sharing)
        Mmap,
        /// plain handle without `FILE_SHARE_DELETE` (many libraries open like this)
        NoDeleteShare,
        /// exclusive (`share_mode(0)`)
        Exclusive,
    }

    /// Only kept alive; never read.
    #[allow(dead_code)]
    enum Held {
        Map(memmap2::Mmap, std::fs::File),
        File(std::fs::File),
    }

    fn open(path: &Path, how: Hold) -> Held {
        match how {
            Hold::Mmap => {
                let f = std::fs::File::open(path).unwrap();
                let m = unsafe { memmap2::Mmap::map(&f).unwrap() };
                Held::Map(m, f)
            }
            Hold::NoDeleteShare => Held::File(std::fs::OpenOptions::new().read(true).share_mode(1 | 2).open(path).unwrap()),
            Hold::Exclusive => Held::File(std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()),
        }
    }

    fn root() -> PathBuf {
        PathBuf::from(std::env::var_os("TEMP").expect("TEMP")).join("graineo-trashtest")
    }

    /// Six RAW-like files of 2 MB of pseudo-random bytes plus a sidecar each; returns all 12 paths (RAF first).
    fn create(dir: &Path) -> Vec<PathBuf> {
        std::fs::create_dir_all(dir).unwrap();
        let mut x: u64 = 0x9E3779B97F4A7C15 ^ dir.to_string_lossy().len() as u64;
        let mut all = Vec::new();
        let mut sidecars = Vec::new();
        for n in NAMES {
            let mut data = vec![0u8; 2 << 20];
            for b in data.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let raw = dir.join(format!("{n}.RAF"));
            std::fs::write(&raw, data).unwrap();
            let xmp = dir.join(format!("{n}.xmp"));
            std::fs::write(&xmp, "<x:xmpmeta/>").unwrap();
            all.push(raw);
            sidecars.push(xmp);
        }
        all.extend(sidecars);
        all
    }

    fn norm(p: &Path) -> String {
        p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase()
    }

    /// Recycle Bin entries put there from the test folder `dir` (matched by the last two folder names, because
    /// `%TEMP%` is an 8.3 short path while the Recycle Bin stores the long one).
    fn bin_entries(dir: &Path) -> Vec<trash::TrashItem> {
        let tail = format!("graineo-trashtest\\{}", dir.file_name().unwrap().to_string_lossy().to_ascii_lowercase());
        trash::os_limited::list().map(|v| v.into_iter().filter(|i| norm(&i.original_parent).ends_with(&tail)).collect()).unwrap_or_default()
    }

    /// Recycle Bin check (E) and removal of exactly the entries of this case.
    fn check_and_purge(dir: &Path) -> (usize, String) {
        let items = bin_entries(dir);
        let n = items.len();
        let purged = if items.is_empty() { "nothing to remove".to_string() } else { format!("{:?}", trash::os_limited::purge_all(&items)) };
        let left = bin_entries(dir).len();
        (n, format!("purge: {purged}; left after purge: {left}"))
    }

    fn present(files: &[PathBuf]) -> usize {
        files.iter().filter(|p| p.exists()).count()
    }

    /// The retry logic of the app with a logging Trash call.
    fn run_new(files: &[PathBuf], log: &mut Vec<String>) -> (Result<(), trash_retry::Failure>, usize) {
        let t0 = Instant::now();
        let mut calls = 0;
        let r = {
            let mut op = |f: &[PathBuf]| {
                calls += 1;
                let r = trash::delete_all(f).map_err(|e| e.to_string());
                log.push(format!("  try {calls} at {} ms, {} files: {}", t0.elapsed().as_millis(), f.len(), r.as_ref().map(|_| "ok".into()).unwrap_or_else(|e| e.clone())));
                r
            };
            trash_retry::retry(files, &mut op, &DELAYS, &mut |d| std::thread::sleep(d), &library::files::is_gone)
        };
        (r, calls)
    }

    fn row(case: &str, expect: &str, got: String, ms: u128, tries: usize) {
        println!("CASE {case} | expect: {expect} | got: {got} | {ms} ms | {tries} call(s)");
    }

    /// A: the old call.
    fn case_a(how: Hold) {
        let dir = root().join(format!("A-{how:?}"));
        let files = create(&dir);
        let held: Vec<Held> = files[..2].iter().map(|p| open(p, how)).collect();
        let t = Instant::now();
        let r = trash::delete_all(&files).map_err(|e| e.to_string());
        let ms = t.elapsed().as_millis();
        let left = present(&files);
        drop(held);
        let (bin, purge) = check_and_purge(&dir);
        row(&format!("A/{how:?}"), "Some operations were aborted, partly deleted", format!("{r:?}; on disk {left}/12; in bin {bin}; {purge}"), ms, 1);
    }

    /// B: the holder lets go after 300 ms while the retry runs.
    fn case_b(how: Hold) {
        let dir = root().join(format!("B-{how:?}"));
        let files = create(&dir);
        let held: Vec<Held> = files[..2].iter().map(|p| open(p, how)).collect();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let t = Instant::now();
        let mut log = Vec::new();
        let (r, calls) = run_new(&files, &mut log);
        let ms = t.elapsed().as_millis();
        h.join().unwrap();
        let left = present(&files);
        let (bin, purge) = check_and_purge(&dir);
        for l in &log {
            println!("{l}");
        }
        row(&format!("B/{how:?}"), "all 12 in bin", format!("{r:?}; on disk {left}/12; in bin {bin}; {purge}"), ms, calls);
    }

    /// C: one file stays locked for good.
    fn case_c() {
        let dir = root().join("C");
        let files = create(&dir);
        let _held = open(&files[0], Hold::Exclusive);
        let t = Instant::now();
        let mut log = Vec::new();
        let (r, calls) = run_new(&files, &mut log);
        let ms = t.elapsed().as_millis();
        for l in &log {
            println!("{l}");
        }
        let left: Vec<String> = files.iter().filter(|p| p.exists()).map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let verdict = match &r {
            Err(f) => format!("Failure {{ kind: {:?}, tries: {}, detail: {:?} }}", f.kind, f.tries, f.detail),
            Ok(()) => "Ok".into(),
        };
        drop(_held);
        let (bin, purge) = check_and_purge(&dir);
        row("C", "gives up, InUse, only the locked file stays", format!("{verdict}; stays on disk: {left:?}; in bin {bin}; {purge}"), ms, calls);
    }

    /// D: forward slashes, with `delete_all` of the library itself.
    fn case_d() {
        let dir = root().join("D");
        let files = create(&dir);
        let slashed: Vec<PathBuf> = files.iter().map(|p| PathBuf::from(p.to_string_lossy().replace('\\', "/"))).collect();
        let t = Instant::now();
        let r = trash_retry::delete_all(&slashed);
        let ms = t.elapsed().as_millis();
        let left = present(&files);
        let (bin, purge) = check_and_purge(&dir);
        row("D", "all 12 in bin", format!("{r:?}; on disk {left}/12; in bin {bin}; {purge}; first path {}", slashed[0].display()), ms, 1);
    }

    /// `trash_probe list|sweep`: show (or remove from the Recycle Bin) only entries that came from the test folder
    /// `graineo-trashtest` (used after running the app against its photos there).
    fn bin_of_test_folder(purge: bool) {
        let items: Vec<_> = trash::os_limited::list().map(|v| v.into_iter().filter(|i| norm(&i.original_parent).contains("\\graineo-trashtest\\")).collect()).unwrap_or_default();
        for i in &items {
            println!("bin: {} from {}", i.name.to_string_lossy(), i.original_parent.display());
        }
        println!("{} entries of the test folder in the bin", items.len());
        if purge && !items.is_empty() {
            println!("purge: {:?}", trash::os_limited::purge_all(&items));
        }
    }

    pub fn main() {
        match std::env::args().nth(1).as_deref() {
            Some("list") => return bin_of_test_folder(false),
            Some("sweep") => return bin_of_test_folder(true),
            _ => {}
        }
        let r = root();
        println!("probe folder {}", r.display());
        for how in [Hold::Mmap, Hold::NoDeleteShare] {
            case_a(how);
            case_b(how);
        }
        case_c();
        case_d();
        // sweep: anything of this probe that is still in the bin (matched by folder, never by name alone)
        let rest: Vec<_> = trash::os_limited::list().map(|v| v.into_iter().filter(|i| norm(&i.original_parent).contains("\\graineo-trashtest\\")).collect()).unwrap_or_default();
        println!("bin entries of this probe left before sweep: {}", rest.len());
        if !rest.is_empty() {
            println!("sweep purge: {:?}", trash::os_limited::purge_all(&rest));
        }
        println!("DONE (E is part of every case: bin count and purge)");
    }
}

#[cfg(windows)]
fn main() {
    probe::main();
}
