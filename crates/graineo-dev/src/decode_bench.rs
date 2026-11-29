//! `decode-bench <X3F>…`: time of the pure entropy decoding (RAW planes and CAMF) in both X3F decoders (own
//! `x3f` crate and x3fuse-core) against "open → first picture" (`Session::open` + first preview), plus
//! fingerprints of the decoded data (checks that decoder changes stay bit-identical; compare a run with
//! `GRAINEO_X3F_SEQUENTIAL=1`). Best of `GRAINEO_BENCH_RUNS` runs (default 5).

use std::time::{Duration, Instant};

use anyhow::Result;

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h = (*h ^ b as u64).wrapping_mul(0x100000001b3);
    }
}

fn best<T>(runs: usize, mut f: impl FnMut() -> Result<(Duration, T)>) -> Result<(Duration, T)> {
    // `GRAINEO_BENCH_MEDIAN=1`: median of the runs instead of the best
    let mut out = None;
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let (t, v) = f()?;
        times.push(t);
        out = Some(v);
    }
    times.sort();
    let t = if std::env::var("GRAINEO_BENCH_MEDIAN").is_ok_and(|v| v == "1") { times[times.len() / 2] } else { times[0] };
    Ok((t, out.unwrap()))
}

fn timed<T>(f: impl FnOnce() -> Result<T>) -> Result<(Duration, T)> {
    let t = Instant::now();
    let v = f()?;
    Ok((t.elapsed(), v))
}

/// Non-Sigma RAW: rawler's decoding (sensor data, `RawSource` from the file) against open → first picture in
/// rawdev (open + detail stage + first render, as `graineo-dev rawapp`).
fn raw_file(file: &str, name: &str, runs: usize, open_runs: usize) -> Result<()> {
    use rawler::decoders::RawDecodeParams;
    let path = std::path::Path::new(file);
    let (t_dec, _) = best(runs, || {
        timed(|| {
            let source = rawler::rawsource::RawSource::new(path)?;
            let decoder = rawler::get_decoder(&source)?;
            let img = decoder.raw_image(&source, &RawDecodeParams::default(), false)?;
            Ok((img.width, img.height))
        })
    })?;
    let (t_open, ()) = best(open_runs.max(1), || {
        timed(|| {
            let s = develop::Settings::default();
            let doc = rawdev::RawDoc::open_for(path, &s, &|| true).map_err(anyhow::Error::msg)?.ok_or_else(|| anyhow::anyhow!("cancelled"))?;
            let st = doc.preview_stage(&s);
            let _img = doc.render_stage(&st, &s);
            Ok(())
        })
    })?;
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    println!("{name}\trawler decode {:.1} ms\topen→picture {:.0} ms\tshare {:.0} %", ms(t_dec), ms(t_open), 100.0 * ms(t_dec) / ms(t_open));
    Ok(())
}

/// `GRAINEO_BENCH_STAGES=1`: open → first picture of an X3F handled by the own pipeline, split into its stages
/// (best of `runs` per stage, each stage run on the result of the previous one).
fn stages(file: &str, name: &str, runs: usize) -> Result<()> {
    let ms = |d: Duration| format!("{:.1}", d.as_secs_f64() * 1e3);
    let opt = |d: Option<Duration>| d.map_or("-".to_string(), ms);
    let (t_file, _) = best(runs, || timed(|| Ok(x3f::X3fFile::open(file)?)))?;
    let f = x3f::X3fFile::open(file)?;
    // raw planes, calibration and defects through the own decoder (Merrill and Classic TRUE); other formats go
    // straight to the session, which reads them its own way
    let own = f.decode_raw_rescue().is_ok();
    let (mut t_raw, mut t_cal, mut t_def) = (None, None, None);
    if own {
        t_raw = Some(best(runs, || timed(|| Ok(f.decode_raw_rescue()?)))?.0);
        let (raw, _) = f.decode_raw_rescue()?;
        t_cal = Some(best(runs, || timed(|| Ok(develop::calib::Calibration::read(&f, &raw)?)))?.0);
        let cal = develop::calib::Calibration::read(&f, &raw)?;
        t_def = Some(
            best(runs, || {
                let mut r = f.decode_raw()?;
                timed(|| Ok(develop::defects::replace_bad_pixels_raw(&mut r, &cal)))
            })?
            .0,
        );
    }
    let (t_camf, _) = best(runs, || timed(|| Ok(f.camf()?)))?;
    let (t_prop, _) = best(runs, || timed(|| Ok(f.properties()?)))?;
    let (t_session, session) = best(runs, || timed(|| Ok(develop::Session::open(file)?)))?;
    let s = develop::Settings::default();
    let (t_lin, (small, fac)) = best(runs, || timed(|| Ok(session.preview_linear(2000))))?;
    let (t_dev, p) = best(runs, || timed(|| Ok(develop::session::Preview::developed(small.clone(), fac, &session.cal, &s))))?;
    let (t_render, _) = best(runs, || timed(|| Ok(p.render(&session.cal, &s))))?;
    println!(
        "{name}\tfile {}\traw {}\tcamf {}\tcalibration(incl. camf) {}\tprops {}\tdefects {}\tSession::open {}\tlinearize {}\tdevelop {}\trender {}",
        ms(t_file), opt(t_raw), ms(t_camf), opt(t_cal), ms(t_prop), opt(t_def), ms(t_session), ms(t_lin), ms(t_dev), ms(t_render)
    );
    Ok(())
}

pub fn run(files: &[String]) -> Result<()> {
    let runs: usize = std::env::var("GRAINEO_BENCH_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let open_runs: usize = std::env::var("GRAINEO_BENCH_OPEN_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let ms = |d: Duration| format!("{:.1}", d.as_secs_f64() * 1e3);
    let opt = |d: Option<Duration>| d.map_or("-".to_string(), ms);
    let hex = |h: Option<u64>| h.map_or("-".to_string(), |h| format!("{h:016x}"));
    println!("file\town_raw_ms\town_camf_ms\tx3fuse_camf_ms\tx3fuse_raw_ms\topen_picture_ms\town_camf_hash\town_raw_hash\tx3fuse_raw_hash\tx3fuse_camf_hash");
    for file in files {
        let name = std::path::Path::new(file).file_name().unwrap().to_string_lossy().into_owned();
        if !name.to_ascii_lowercase().ends_with(".x3f") {
            raw_file(file, &name, runs, open_runs)?;
            continue;
        }
        if std::env::var("GRAINEO_BENCH_STAGES").is_ok_and(|v| v == "1") {
            stages(file, &name, runs)?;
            continue;
        }
        // own decoder (Merrill and Classic TRUE, format 6 of SD9/SD10/SD14)
        let f = x3f::X3fFile::open(file)?;
        let decode = |f: &x3f::X3fFile| f.decode_raw().or_else(|_| f.decode_raw_format6());
        let (t_raw, raw_hash) = if decode(&f).is_ok() {
            let (t, h) = best(runs, || {
                timed(|| Ok(decode(&f)?)).map(|(t, r)| {
                    let mut h = 0xcbf29ce484222325u64;
                    for p in &r.planes {
                        for v in p {
                            fnv(&mut h, &v.to_le_bytes());
                        }
                    }
                    (t, h)
                })
            })?;
            (Some(t), Some(h))
        } else {
            (None, None)
        };
        let camf = best(runs, || timed(|| Ok(f.camf()?))).ok();
        let t_camf = camf.as_ref().map(|x| x.0);
        let camf_hash = camf.map(|(_, c)| {
            let mut h = 0xcbf29ce484222325u64;
            fnv(&mut h, format!("{:?}", c.entries).as_bytes());
            h
        });
        // x3fuse-core: section read + entropy decoding
        let (t_xc, _) = best(runs, || {
            let mut r = x3f_core::Reader::open(file)?;
            timed(|| Ok(r.load_camf()?))
        })?;
        let (t_xr, (xraw, xcamf)) = best(runs, || {
            let mut r = x3f_core::Reader::open(file)?;
            r.load_camf()?;
            let (t, ()) = timed(|| Ok(r.load_raw()?))?;
            Ok((t, r.decoded_fingerprint()))
        })?;
        // open → first picture as in the app
        let t_open = if open_runs == 0 {
            None
        } else {
            Some(
                best(open_runs, || {
                    timed(|| {
                        let session = develop::Session::open(file)?;
                        let s = develop::Settings::default();
                        let (small, fac) = session.preview_linear(2000);
                        let p = develop::session::Preview::developed(small, fac, &session.cal, &s);
                        let _img = p.render(&session.cal, &s);
                        Ok(())
                    })
                })?
                .0,
            )
        };
        println!(
            "{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            opt(t_raw),
            opt(t_camf),
            ms(t_xc),
            ms(t_xr),
            opt(t_open),
            hex(camf_hash),
            hex(raw_hash),
            hex(xraw),
            hex(xcamf)
        );
    }
    Ok(())
}
