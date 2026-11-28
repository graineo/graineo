//! `graineo-dev hdr-clip FILE...`: the clip levels the HDR merge derives from the data, per file and channel.
//! X3F: the layers as `hdr-foveon` loads them (linearised, every layer relative to its own saturation value), each
//! file alone and – with `--bracket` – all X3F together; printed are the candidate (99.99 % value), the share of the
//! samples in the top band, the density ratio top band / band below (`jump`), the level of
//! [`hdr::frames::planar_clip`] and the level of the former rule (pile-up = 0.05 % of the samples within 5 % below the
//! candidate, without the density step). Other RAW: the clip levels of the mosaic loader and the same density ratio
//! around the per-channel maximum (bands of its rule: 1 % / 5 %).

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The former rule of `planar_clip` (before 1.6.1), kept here for comparisons only.
pub fn legacy_planar_clip(planes: &[&[[f32; 3]]]) -> [f32; 3] {
    let mut clip = [0.97f32; 3];
    for (c, cl) in clip.iter_mut().enumerate() {
        let tops: Vec<(f32, Vec<f32>)> = planes
            .iter()
            .filter(|pl| !pl.is_empty())
            .map(|pl| {
                let mut v: Vec<f32> = pl.iter().step_by(7).map(|p| p[c]).collect();
                v.sort_by(|a, b| a.total_cmp(b));
                (v[((v.len() - 1) as f64 * 0.9999) as usize], v)
            })
            .collect();
        let top = tops.iter().map(|t| t.0).fold(0f32, f32::max);
        if tops.iter().any(|(_, v)| top > 0.3 && v.iter().rev().take_while(|x| **x >= 0.95 * top).count() * 2000 >= v.len()) {
            *cl = 0.97 * top;
        }
    }
    clip
}

fn foveon_layers(path: &Path) -> Result<Vec<[f32; 3]>> {
    let s = develop::Session::open(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    let lin = develop::linearize(s.raw(), &s.cal);
    let cm = crate::hdr_foveon::clip_map(&s);
    Ok(lin.data.chunks_exact(3).zip(cm.chunks_exact(3)).map(|(c, m)| [c[0] / m[0].max(1e-6), c[1] / m[1].max(1e-6), c[2] / m[2].max(1e-6)]).collect())
}

fn print_planar(name: &str, planes: &[&[[f32; 3]]]) {
    let probe = hdr::frames::planar_clip_probe(planes);
    let old = legacy_planar_clip(planes);
    for c in 0..3 {
        let p = probe[c];
        println!("{name}\tlayer {c}\ttop {:.4}\tshare {:.5}\tjump {:.2}\told {:.4}\tnew {:.4}", p.top, p.share, p.jump, old[c], p.level);
    }
}

fn print_mosaic(path: &Path) -> Result<()> {
    let f = hdr::frames::load(path).map_err(|e| anyhow::anyhow!("{e}"))?;
    let col = |x: usize, y: usize| f.pattern[y % 6][x % 6] as usize;
    let mut top = [0f32; 3];
    for (i, v) in f.mosaic.iter().enumerate() {
        let c = col(i % f.w, i / f.w);
        top[c] = top[c].max(*v);
    }
    let (mut n, mut up, mut below) = ([0usize; 3], [0usize; 3], [0usize; 3]);
    for (i, v) in f.mosaic.iter().enumerate() {
        let c = col(i % f.w, i / f.w);
        n[c] += 1;
        if *v >= 0.99 * top[c] {
            up[c] += 1;
        } else if *v >= 0.95 * top[c] {
            below[c] += 1;
        }
    }
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    for c in 0..3 {
        let share = up[c] as f32 / n[c].max(1) as f32;
        let jump = (share / 0.01) / ((below[c] as f32 / n[c].max(1) as f32) / 0.04).max(1e-9);
        println!("{name}\tchannel {c}\tmax {:.4}\tshare {share:.5}\tjump {jump:.2}\tclip {:.4}", top[c], f.clip[c]);
    }
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let bracket = args.iter().any(|a| a == "--bracket");
    let files: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect();
    let mut layers: Vec<Vec<[f32; 3]>> = Vec::new();
    for p in &files {
        if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("x3f")) {
            let l = foveon_layers(p).with_context(|| p.display().to_string())?;
            print_planar(&p.file_name().unwrap_or_default().to_string_lossy(), &[&l]);
            if bracket {
                layers.push(l);
            }
        } else if let Err(e) = print_mosaic(p) {
            println!("{}\terror {e}", p.display());
        }
    }
    if bracket && !layers.is_empty() {
        print_planar("bracket", &layers.iter().map(|l| l.as_slice()).collect::<Vec<_>>());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two real DP2 Merrill brackets: `GRAINEO_TEST_HDR_CLIP_DIR` names a folder with DP2M5547–5549 (sky clipped in
    /// the brighter frames) and DP2M5550–5552 (only the top layer of the brightest frame clips); skipped without it.
    #[test]
    fn merrill_brackets_clip_only_where_they_pile_up() {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_HDR_CLIP_DIR").map(PathBuf::from) else {
            eprintln!("GRAINEO_TEST_HDR_CLIP_DIR not set, skipped");
            return;
        };
        let load = |names: [&str; 3]| -> Vec<Vec<[f32; 3]>> { names.iter().map(|n| foveon_layers(&dir.join(format!("DP2M{n}.X3F"))).unwrap()).collect() };
        let b = load(["5550", "5551", "5552"]);
        let p = hdr::frames::planar_clip_probe(&b.iter().map(|l| l.as_slice()).collect::<Vec<_>>());
        // the lower layers end in a smooth tail (formerly levels 0.34 / 0.83): nominal
        assert!(p[0].level == 0.97 && p[1].level == 0.97, "{p:?}");
        assert!(p[0].top > 0.3 && p[1].top > 0.8, "{p:?}");
        assert!(legacy_planar_clip(&b.iter().map(|l| l.as_slice()).collect::<Vec<_>>())[0] < 0.5, "the former rule's false level");
        drop(b);
        let a = load(["5547", "5548", "5549"]);
        let p = hdr::frames::planar_clip_probe(&a.iter().map(|l| l.as_slice()).collect::<Vec<_>>());
        // every layer saturates in a brighter frame: the level sits at the pile-up just below 1
        assert!(p.iter().all(|p| p.jump >= hdr::frames::PILE_JUMP && p.level > 0.95 && p.level <= 0.97), "{p:?}");
    }
}
