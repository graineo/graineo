//! `graineo-dev auto-look FILE OUT.json [--jacobian] [--mono]`: the automatic look ("Auto", ⌘U) as in the app.
//!
//! Writes the settings with the solved sliders to OUT.json (readable by `develop --settings=` and
//! `rawapp --settings`) and prints the starting features, the target and the vector. `--jacobian` additionally
//! measures the sensitivity of every feature to every slider with one probe rendering per slider from the neutral
//! start (the numbers behind the fixed matrices in `develop::auto_look`). `--mono`: black and white.

use anyhow::{anyhow, Context, Result};
use develop::auto_look as al;
use develop::session::Preview;
use develop::{Session, Settings};
use std::path::Path;

const STEP: al::Vector = [0.5, 0.2, -0.3, 0.3, 0.2, -0.2, 0.25, 0.15, 0.03, 0.9];

pub fn run(file: &str, args: &[String]) -> Result<()> {
    // high ISO photos of the sd Quattro are binned as in the app (base and session must agree)
    develop::quattro::enable_binning(true);
    let out = args.first().context("OUT.json missing")?;
    let jac = args.iter().any(|a| a == "--jacobian");
    if args.iter().any(|a| a == "--study") {
        return study(file, out);
    }
    let path = Path::new(file);
    let sigma = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f"));
    let mut s = Settings { monochrome: args.iter().any(|a| a == "--mono"), ..Settings::default() };
    let probe = |r: &mut dyn FnMut(&al::Vector) -> Option<al::Features>| {
        let f0 = r(&[0.0; al::NS]);
        let mut j = vec![[0f64; al::NS]; al::NF];
        if jac {
            if let Some(f0) = f0 {
                for a in 0..al::NS {
                    let mut x = [0.0; al::NS];
                    x[a] = STEP[a];
                    if let Some(f) = r(&x) {
                        for k in 0..al::NF {
                            j[k][a] = (f[k] - f0[k]) / STEP[a];
                        }
                    }
                }
            }
        }
        (f0, j)
    };
    let (x, (f0, j)) = if sigma {
        let mut session = Session::open_for(path, &s).map_err(|e| anyhow!("{e}"))?;
        let preview = if Session::uses_spp(&s) {
            session.ensure_spp(&s).map_err(|e| anyhow!(e))?;
            Preview::from_spp(&*session.spp_base().context("spp")?, session.spp_matrix().context("matrix")?, 2400)
        } else {
            let (lin, f) = session.preview_linear(2400);
            Preview::developed(lin, f, &session.cal, &s)
        };
        let cal = session.cal.clone();
        let t0 = std::time::Instant::now();
        let x = develop::auto::auto_look(&preview, &cal, &s).context("no analysis")?;
        eprintln!("solve {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        (x, develop::auto::with_look_render(&preview, &cal, &s, probe).context("no analysis")?)
    } else {
        let doc = rawdev::RawDoc::open_for(path, &s, &|| true).map_err(|e| anyhow!(e))?.context("cancelled")?;
        let t0 = std::time::Instant::now();
        let x = doc.auto_look(&s).context("no analysis")?;
        eprintln!("solve {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        (x, doc.with_look_render(&s, probe))
    };
    al::apply(&x, &mut s);
    std::fs::write(out, serde_json::to_string_pretty(&s)?)?;
    let f0 = f0.context("no features")?;
    let json = serde_json::json!({
        "file": path.file_name().map(|n| n.to_string_lossy().to_string()),
        "f0": f0, "target": al::target(&f0),
        "x": al::SLIDERS.iter().zip(x).map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect::<serde_json::Map<String, serde_json::Value>>(),
        "J": if jac { serde_json::to_value(&j)? } else { serde_json::Value::Null },
    });
    println!("{json}");
    Ok(())
}

/// Study of the automatic tone (12/2026): writes `<prefix>-A.json` (current: regression + levels curve),
/// `<prefix>-B.json` (sliders only: the regression without the curve) and `<prefix>-C.json` (the levels result of A
/// expressed with sliders: exposure, contrast, highlights, shadows, whites, blacks fitted to A's L* statistics, no
/// curve), and prints the features of each analysis rendering.
fn study(file: &str, prefix: &str) -> Result<()> {
    let path = Path::new(file);
    let sigma = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f"));
    let s = Settings::default();
    let run = |r: &mut dyn FnMut(&al::Vector) -> Option<al::Features>, pipe: al::Pipeline, iso: f64| -> Option<(al::Vector, al::Vector, al::Vector, Vec<al::Features>)> {
        let a = al::solve(pipe, iso, true, r)?;
        let b = al::solve(pipe, iso, false, r)?;
        let fa = r(&a)?;
        let c = fit_sliders(pipe, &a, &fa, r);
        let fb = r(&b)?;
        let fc = r(&c)?;
        let f0 = r(&[0.0; al::NS])?;
        Some((a, b, c, vec![f0, fa, fb, fc]))
    };
    let (mut a, mut b, mut c, feats) = if sigma {
        let mut session = Session::open(path).map_err(|e| anyhow!("{e}"))?;
        let preview = if Session::uses_spp(&s) {
            session.ensure_spp(&s).map_err(|e| anyhow!(e))?;
            Preview::from_spp(&*session.spp_base().context("spp")?, session.spp_matrix().context("matrix")?, 2400)
        } else {
            let (lin, f) = session.preview_linear(2400);
            Preview::developed(lin, f, &session.cal, &s)
        };
        let cal = session.cal.clone();
        develop::auto::with_look_render(&preview, &cal, &s, |r| run(r, al::Pipeline::Sigma, cal.iso)).flatten().context("no analysis")?
    } else {
        let doc = rawdev::RawDoc::open_for(path, &s, &|| true).map_err(|e| anyhow!(e))?.context("cancelled")?;
        let iso = doc.info.exif.iso.unwrap_or(100) as f64;
        let (a, b, c, f) = doc.with_look_render(&s, |r| run(r, al::Pipeline::Raw, iso)).context("no analysis")?;
        // the app adds the Lightroom exposure offset to the solved exposure
        let app = doc.auto_look(&s).context("no analysis")?;
        let off = app[0] - a[0];
        let (mut a, mut b, mut c) = (a, b, c);
        a[0] += off;
        b[0] += off;
        c[0] += off;
        (a, b, c, f)
    };
    for v in [&mut a, &mut b, &mut c] {
        *v = al::snapped(v);
    }
    let mut out = serde_json::Map::new();
    for (name, x, f) in [("A", a, feats[1]), ("B", b, feats[2]), ("C", c, feats[3])] {
        let mut st = Settings::default();
        al::apply(&x, &mut st);
        std::fs::write(format!("{prefix}-{name}.json"), serde_json::to_string_pretty(&st)?)?;
        out.insert(name.into(), serde_json::json!({
            "x": al::SLIDERS.iter().zip(x).map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect::<serde_json::Map<String, serde_json::Value>>(),
            "f": f,
        }));
    }
    out.insert("f0".into(), serde_json::json!(feats[0]));
    out.insert("file".into(), serde_json::json!(path.file_name().map(|n| n.to_string_lossy().to_string())));
    println!("{}", serde_json::Value::Object(out));
    Ok(())
}

/// Sliders (exposure, contrast, highlights, shadows, whites, blacks; Sigma without whites/blacks) that reproduce the
/// L* statistics (mean, p10, p90, p0.5, p99.5) and clipping of the rendering of `a`, without the curve. Vibrance and
/// saturation stay as in `a`. Damped Gauss-Newton with finite differences on the analysis rendering.
fn fit_sliders(pipe: al::Pipeline, a: &al::Vector, fa: &al::Features, r: &mut dyn FnMut(&al::Vector) -> Option<al::Features>) -> al::Vector {
    let free: Vec<usize> = if pipe == al::Pipeline::Sigma { vec![0, 1, 2, 3] } else { vec![0, 1, 2, 3, 4, 5] };
    let lo = [-3.0, -1.0, -1.0, -1.0, -1.0, -1.0];
    let hi = [3.0, 1.0, 1.0, 1.0, 1.0, 1.0];
    let rows = [(0usize, 1.0), (1, 1.0), (2, 1.0), (4, 1.5), (5, 1.0), (7, 3.0)];
    let mut x = *a;
    x[8] = 0.0;
    x[9] = 0.0;
    let resid = |f: &al::Features| -> Vec<f64> { rows.iter().map(|&(k, w)| w * (f[k] - fa[k])).collect() };
    let Some(mut f) = r(&x) else { return x };
    let mut err: f64 = resid(&f).iter().map(|v| v * v).sum();
    let mut lambda = 1.0;
    for _ in 0..25 {
        let r0 = resid(&f);
        let mut jac = vec![vec![0.0; free.len()]; rows.len()];
        for (i, &a) in free.iter().enumerate() {
            let h = if a == 0 { 0.1 } else { 0.05 };
            let mut xp = x;
            xp[a] += h;
            let Some(fp) = r(&xp) else { continue };
            let rp = resid(&fp);
            for k in 0..rows.len() {
                jac[k][i] = (rp[k] - r0[k]) / h;
            }
        }
        // (JᵀJ + λ diag) d = −Jᵀ r, solved by Gaussian elimination
        let n = free.len();
        let mut m = vec![vec![0.0; n + 1]; n];
        for i in 0..n {
            for j in 0..n {
                m[i][j] = (0..rows.len()).map(|k| jac[k][i] * jac[k][j]).sum::<f64>();
            }
            m[i][i] += lambda * (m[i][i] + 1e-3);
            m[i][n] = -(0..rows.len()).map(|k| jac[k][i] * r0[k]).sum::<f64>();
        }
        for i in 0..n {
            let p = (i..n).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs())).unwrap();
            m.swap(i, p);
            let d = m[i][i];
            if d.abs() < 1e-12 {
                continue;
            }
            for j in 0..n {
                if j != i {
                    let k = m[j][i] / d;
                    for c in i..=n {
                        m[j][c] -= k * m[i][c];
                    }
                }
            }
        }
        let mut xn = x;
        for (i, &a) in free.iter().enumerate() {
            let d = if m[i][i].abs() > 1e-12 { m[i][n] / m[i][i] } else { 0.0 };
            xn[a] = (x[a] + d).clamp(lo[a], hi[a]);
        }
        let Some(fn_) = r(&xn) else { break };
        let en: f64 = resid(&fn_).iter().map(|v| v * v).sum();
        if en < err {
            let gain = err - en;
            x = xn;
            f = fn_;
            err = en;
            lambda = (lambda * 0.4).max(1e-3);
            if gain < 1e-3 {
                break;
            }
        } else {
            lambda *= 4.0;
            if lambda > 1e4 {
                break;
            }
        }
    }
    x
}
