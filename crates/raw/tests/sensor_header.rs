//! `raw::sensor_of` (header only) gives the same sensor kind as a full decode, much faster.
//! `GRAINEO_RAW_DIR=<folder of RAWs> cargo test -p raw --release --test sensor_header -- --ignored --nocapture`

use std::time::Instant;

#[test]
#[ignore]
fn header_sensor_matches_the_decode() {
    let Ok(dir) = std::env::var("GRAINEO_RAW_DIR") else { return };
    let (mut header, mut decode) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let t = Instant::now();
        let Ok(full) = raw::RawFile::open(&p) else { continue };
        decode += t.elapsed();
        let t = Instant::now();
        let s = raw::sensor_of(&p).unwrap();
        header += t.elapsed();
        assert_eq!(s, full.info.sensor, "{}", p.display());
        n += 1;
    }
    println!("{n} files: header {:.1} ms per file, decode {:.0} ms per file", header.as_secs_f64() * 1e3 / n.max(1) as f64, decode.as_secs_f64() * 1e3 / n.max(1) as f64);
}
