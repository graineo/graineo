//! Parallel entropy decoding (x3f-entropy) against sequential decoding on real files, for several thread counts.
//! Files from `GRAINEO_X3F_PARALLEL_FILES` (paths separated by `:`); skipped without it.

#[test]
fn parallel_equals_sequential_on_files() {
    let Ok(list) = std::env::var("GRAINEO_X3F_PARALLEL_FILES") else {
        eprintln!("GRAINEO_X3F_PARALLEL_FILES not set, skipped");
        return;
    };
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let f = x3f::X3fFile::open(path).unwrap();
        let camf = |n| x3f_entropy::with_threads(n, || f.camf().map(|c| format!("{:?}", c.entries)).ok());
        let raw = |n| x3f_entropy::with_threads(n, || f.decode_raw().map(|r| r.planes).ok());
        let (c1, r1) = (camf(1), raw(1));
        for n in [2, 3, 4, 6, 8] {
            assert!(camf(n) == c1, "{path}: CAMF differs with {n} threads");
            let force = || x3f_entropy::with_threads(n, || f.decode_raw().map(|r| r.planes).ok());
            assert!(raw(n) == r1 && force() == r1, "{path}: RAW differs with {n} threads");
        }
        eprintln!("{path}: same");
    }
}
