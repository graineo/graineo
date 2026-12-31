//! The frames of a focus stack as small pictures that lie on the result: aligned and in its exposure, for looking
//! through a stack without waiting. They are made while the full resolution of the stack is computed (every frame is
//! read for that anyway); what is missing then – frames that are left out, a result from before – is made by [`make`] in
//! the background.
//!
//! They do not depend on what is left out or on the border, so they have a key of their own ([`key_of`]) and stay when
//! those change. Stored is linear camera RGB in a root curve as JPEG (some 100 KB a frame): the development of the
//! photo is applied when a frame is shown ([`developed`]), so it looks like the result beside it.

use crate::merged::{cache_dir, MergedSource, Meta};
use focus::geometry::{centre_of, Breathing};
use focus::store::MAX_PIXELS;
use merge_core::frames::Frame;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};

/// Longest edge of a picture.
const EDGE: usize = 1700;
const QUALITY: u8 = 92;
/// Settings text that names the pictures among the keys of a merged photo; the number is their format.
pub(crate) const KEY_TEXT: &str = "{\"frames\":1}";

/// How the frames of a stack lie on its reference, and how bright they are: all that is needed to make a picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lay {
    /// sensor
    pub w: usize,
    pub h: usize,
    pub wb: [f32; 3],
    /// noise model of the result (a, b per colour)
    pub noise: [[f32; 3]; 2],
    pub motion: Vec<Breathing>,
    pub gain: Vec<[f32; 3]>,
}

impl Lay {
    pub(crate) fn of(survey: &focus::Survey) -> Lay {
        let ((w, h), noise, (motion, gain)) = (survey.size(), survey.noise(), survey.laid());
        Lay { w, h, wb: survey.wb(), noise: [noise.a, noise.b], motion: motion.to_vec(), gain: gain.to_vec() }
    }

    /// The brightest value a picture holds: a blown photosite of any frame.
    fn top(&self) -> f32 {
        let most = |v: &[f32; 3]| v.iter().copied().fold(0.0, f32::max);
        (most(&self.wb) * self.gain.iter().map(most).fold(1.0, f32::max)).clamp(1.0, 64.0)
    }
}

/// The key of the pictures of `src` (`None`: not in the library).
pub fn key_of(src: &MergedSource) -> Option<String> {
    crate::host::get().merge_keys_for(src.file, &[KEY_TEXT])?.pop()
}

fn lay_path(key: &str) -> PathBuf {
    cache_dir().join(format!("{key}-lay.json"))
}

fn path(key: &str, i: usize) -> PathBuf {
    cache_dir().join(format!("{key}-frame{i:03}.jpg"))
}

/// Is this file of the cache one of the pictures (they may go when the cache is over its limit)?
pub(crate) fn is_picture(p: &std::path::Path) -> bool {
    p.extension().is_some_and(|e| e == "jpg")
}

pub fn read_lay(key: &str) -> Option<Lay> {
    serde_json::from_slice(&sysdirs::vfs::read(lay_path(key)).ok()?).ok()
}

/// Counts the times the frames of a stack turned out to lie differently.
static LAID: AtomicU32 = AtomicU32::new(0);

/// Changes when pictures shown so far no longer lie right.
pub fn laid() -> u32 {
    LAID.load(Relaxed)
}

/// Note how the frames lie. Pictures there that were made for another place go; those made for this one stay.
pub(crate) fn store_lay(key: &str, lay: &Lay) -> Result<(), String> {
    let text = serde_json::to_vec(lay).map_err(|e| e.to_string())?;
    // (compared as written: numbers read back may differ in their last digit)
    if sysdirs::vfs::read(lay_path(key)).is_ok_and(|there| there == text) {
        return Ok(());
    }
    sysdirs::cache_root::create_dir_all(cache_dir()).map_err(|e| e.to_string())?;
    // (the pictures first: should this end in between, none is left that does not fit)
    (0..lay.motion.len()).for_each(|i| drop(sysdirs::vfs::remove_file(path(key, i))));
    write(&lay_path(key), &text)?;
    *last() = None;
    LAID.fetch_add(1, Relaxed);
    Ok(())
}

/// Written beside and put in place, so nobody reads half a file (a leftover is swept with those of the merges).
fn write(to: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = to.with_extension(format!("{}-{n}.{}", sysdirs::process::id(), focus::store::TMP_EXTENSION));
    let done = sysdirs::vfs::write(&tmp, bytes).and_then(|()| sysdirs::vfs::rename(&tmp, to));
    if done.is_err() {
        let _ = sysdirs::vfs::remove_file(&tmp);
    }
    done.map_err(|e| e.to_string())
}

/// Photosites per pixel of a picture.
fn step(w: usize, h: usize, pf: usize) -> usize {
    pf * (w.max(h) / pf).div_ceil(EDGE).max(1)
}

/// Frame `i` over the whole sensor, on the reference: (width, height, linear pixels).
fn picture(f: &Frame, lay: &Lay, i: usize) -> (usize, usize, Vec<[f32; 3]>) {
    let rgb = merge_core::render::binned_rgb(f, lay.wb);
    let px = step(f.w, f.h, f.pf);
    let (by, pw) = (px / f.pf, f.g.w);
    let (w, h) = (f.g.w / by, f.g.h / by);
    let small: Vec<[f32; 3]> = (0..w * h)
        .into_par_iter()
        .map(|j| {
            let mut s = [0f32; 3];
            for y in 0..by {
                let row = ((j / w) * by + y) * pw + (j % w) * by;
                for p in &rgb[row..row + by] {
                    s = std::array::from_fn(|c| s[c] + p[c]);
                }
            }
            s.map(|v| v / (by * by) as f32)
        })
        .collect();
    let (m, g, c) = (lay.motion[i], lay.gain[i], centre_of(f.w, f.h, px as f64));
    let lz = merge_core::img::Lanczos::new();
    let out = (0..w * h)
        .into_par_iter()
        .map(|j| {
            let (x, y) = m.at((j % w) as f64, (j / w) as f64, &c);
            if x < -0.5 || y < -0.5 || x > w as f64 - 0.5 || y > h as f64 - 0.5 {
                return [0.0; 3];
            }
            let p = merge_core::render::sample_rgb(&small, w, h, &lz, x.clamp(0.0, (w - 1) as f64), y.clamp(0.0, (h - 1) as f64));
            std::array::from_fn(|c| p[c] * g[c])
        })
        .collect();
    (w, h, out)
}

/// Make and store the picture of frame `i` unless it is there.
pub(crate) fn keep(key: &str, lay: &Lay, i: usize, f: &Frame) -> Result<(), String> {
    let to = path(key, i);
    if to.is_file() || i >= lay.motion.len() || (f.w, f.h) != (lay.w, lay.h) {
        return Ok(());
    }
    let (w, h, px) = picture(f, lay, i);
    let top = lay.top();
    let rgb: Vec<u8> = px.par_iter().flat_map_iter(|p| p.map(|v| ((v / top).clamp(0.0, 1.0).sqrt() * 255.0 + 0.5) as u8)).collect();
    let jpg = develop::export::encode_jpeg_rgb8(&rgb, QUALITY, w as u16, h as u16, None).map_err(|e| e.to_string())?;
    write(&to, &jpg)
}

/// The pictures of a stack that are there.
pub fn there(key: &str, n: usize) -> Vec<bool> {
    (0..n).map(|i| path(key, i).is_file()).collect()
}

/// Make what is missing of the pictures of `src`: `next` is asked before every frame for the one wanted most (of those
/// missing), and may wait there; `None` ends the work. `made` is told every picture.
pub fn make(src: &MergedSource, next: &(dyn Fn(&[usize]) -> Option<usize> + Sync), made: &dyn Fn(usize)) -> Result<(), String> {
    let key = key_of(src).ok_or("no key")?;
    let n = src.sources.len();
    let mut missing: Vec<usize> = there(&key, n).iter().enumerate().filter(|t| !t.1).map(|t| t.0).collect();
    if missing.is_empty() {
        return Ok(());
    }
    // a result from before the pictures: how its frames lie is found out once more
    let lay = match read_lay(&key).filter(|l| l.motion.len() == n) {
        Some(l) => l,
        None => {
            let Some(_) = next(&missing) else { return Ok(()) };
            let stop = AtomicBool::new(false);
            let ctl = focus::Control { cancel: &stop, progress: &|_| stop.store(next(&missing).is_none(), Relaxed) };
            let files = crate::focus_merged::Files::new(&src.sources);
            let lay = Lay::of(&*crate::focus_survey::of(src, &files, &ctl).map_err(|e| e.to_string())?);
            store_lay(&key, &lay)?;
            lay
        }
    };
    while let Some(i) = next(&missing) {
        missing.retain(|m| *m != i);
        if !path(&key, i).is_file() {
            let f = crate::focus_merged::Files::frame(src.sources.get(i).ok_or("no such frame")?).map_err(|e| e.to_string())?;
            keep(&key, &lay, i, &f)?;
        }
        made(i);
        if missing.is_empty() {
            break;
        }
    }
    Ok(())
}

/// Frame `i` over the area `meta` shows, linear, its longest edge at most `edge`.
fn read(key: &str, lay: &Lay, i: usize, meta: &Meta, edge: usize) -> Option<hdr::Merged> {
    let img = image::load_from_memory_with_format(&sysdirs::vfs::read(path(key, i)).ok()?, image::ImageFormat::Jpeg).ok()?.into_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w * h > MAX_PIXELS || w < 2 || h < 2 {
        return None;
    }
    let top = lay.top();
    let curve: Vec<f32> = (0..256).map(|v| (v as f32 / 255.0).powi(2) * top).collect();
    let px: Vec<[f32; 3]> = img.as_raw().chunks_exact(3).map(|p| [curve[p[0] as usize], curve[p[1] as usize], curve[p[2] as usize]]).collect();
    let area = meta.focus.as_ref().map(|f| f.area).filter(|a| a[2] > 0 && a[3] > 0).unwrap_or([0, 0, lay.w, lay.h]);
    let per = lay.w as f64 / w as f64;
    let (cw, ch) = (((area[2] as f64 / per).round() as usize).max(1), ((area[3] as f64 / per).round() as usize).max(1));
    let (sx, sy) = (area[2] as f64 / per / cw as f64, area[3] as f64 / per / ch as f64);
    let (x0, y0) = (area[0] as f64 / per, area[1] as f64 / per);
    let lz = merge_core::img::Lanczos::new();
    let at = |o: f64, s: f64, v: usize, n: usize| (o + (v as f64 + 0.5) * s - 0.5).clamp(0.0, (n - 1) as f64);
    let cut: Vec<[f32; 3]> = (0..cw * ch).into_par_iter().map(|j| merge_core::render::sample_rgb(&px, w, h, &lz, at(x0, sx, j % cw, w), at(y0, sy, j / cw, h)).map(|v| v.max(0.0))).collect();
    let f = (edge as f64 / cw.max(ch) as f64).min(1.0);
    let (nw, nh) = (((cw as f64 * f).round() as usize).max(1), ((ch as f64 * f).round() as usize).max(1));
    let px = if f < 1.0 { raw::development::downscale(&cut, cw, ch, nw, nh) } else { cut };
    Some(hdr::Merged { px, w: nw, h: nh, noise: raw::noise::NoiseModel { a: lay.noise[0], b: lay.noise[1] } })
}

/// The key of the last result asked for, with the key of its pictures and how its frames lie.
type Last = Option<(String, Arc<(String, Lay)>)>;
static LAST: Mutex<Last> = Mutex::new(None);

fn last() -> MutexGuard<'static, Last> {
    LAST.lock().unwrap_or_else(|e| e.into_inner())
}

/// Frame `i` of the stack `doc` developed like it; `None`: its picture is not there (yet).
pub fn developed(doc: &crate::RawDoc, i: usize, edge: usize, settings: &develop::Settings) -> Option<develop::Rgb16> {
    let m = doc.merged.as_ref()?;
    // (the same for every frame of the photo on screen)
    let known = last().as_ref().filter(|l| l.0 == m.source.key).map(|l| l.1.clone());
    let lay = match known {
        Some(l) => l,
        None => {
            let key = key_of(&m.source)?;
            let l = Arc::new((key.clone(), read_lay(&key)?));
            *last() = Some((m.source.key.clone(), l.clone()));
            l
        }
    };
    let f = read(&lay.0, &lay.1, i, &m.meta, edge)?;
    Some(doc.with_merged(Some(&f), None, m.source.clone(), m.meta.clone()).render_preview(settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use focus::synth::{scene, Shot, Stack};
    use focus::Source;

    /// Mean difference of two pictures away from the margins, relative to their brightness.
    fn apart(a: &[[f32; 3]], b: &[[f32; 3]], w: usize, h: usize) -> f32 {
        let (mut d, mut sum) = (0.0, 0.0);
        for y in h / 6..h * 5 / 6 {
            for x in w / 6..w * 5 / 6 {
                let (p, q) = (a[y * w + x][1], b[y * w + x][1]);
                d += (p - q).abs();
                sum += q;
            }
        }
        d / sum
    }

    #[test]
    fn the_pictures_lie_on_each_other() {
        // hardly any blur, but strong breathing, shake and drift: what differs between the frames is how they lie
        let shot = Shot { w: 720, h: 480, n: 7, blur: 0.02, breathing: 0.006, radial: 0.0004, shake: 1.5, drift: 0.05, gain: 0.0001, read: 1e-6 };
        let stack = Stack::new(scene("slope", &shot), shot, 5);
        let cancel = AtomicBool::new(false);
        let lay = Lay::of(&focus::survey(&stack, false, &focus::Control { cancel: &cancel, progress: &|_| {} }).expect("survey"));
        let shown = |lay: &Lay, i: usize| picture(&stack.load(i).expect("frame"), lay, i);
        let (w, h, middle) = shown(&lay, 3);
        let mut as_taken = lay.clone();
        as_taken.motion = vec![lay.motion[3]; shot.n];
        for i in [0, 6] {
            let (aligned, raw) = (apart(&shown(&lay, i).2, &middle, w, h), apart(&shown(&as_taken, i).2, &middle, w, h));
            assert!(aligned < 0.4 * raw, "frame {i}: {aligned} aligned, {raw} as taken");
        }
    }

    /// Computing a stack once more keeps its pictures; only when its frames lie differently they go.
    #[test]
    fn pictures_stay_as_long_as_the_frames_lie_the_same() {
        let shot = Shot { w: 320, h: 240, n: 3, blur: 1.1, breathing: 0.0025, radial: 0.0, shake: 0.0, drift: 0.0, gain: 0.0004, read: 1e-6 };
        let stack = Stack::new(scene("slope", &shot), shot, 1);
        let cancel = AtomicBool::new(false);
        let mut lay = Lay::of(&focus::survey(&stack, false, &focus::Control { cancel: &cancel, progress: &|_| {} }).expect("survey"));
        let key = format!("f4712-{:016x}", std::process::id());
        store_lay(&key, &lay).unwrap();
        (0..3).for_each(|i| keep(&key, &lay, i, &stack.load(i).unwrap()).unwrap());
        let written = |i: usize| std::fs::metadata(path(&key, i)).unwrap().modified().unwrap();
        let before = [0, 1, 2].map(written);
        store_lay(&key, &lay).unwrap();
        (0..3).for_each(|i| keep(&key, &lay, i, &stack.load(i).unwrap()).unwrap());
        assert_eq!([0, 1, 2].map(written), before);
        lay.motion[2] = lay.motion[0];
        let count = laid();
        store_lay(&key, &lay).unwrap();
        assert_eq!(there(&key, 3), [false; 3]);
        assert!(laid() != count);
        std::fs::remove_file(lay_path(&key)).unwrap();
    }

    #[test]
    fn a_picture_is_never_larger_than_wanted() {
        for (w, h) in [(720, 480), (6000, 4000), (9504, 6336), (4000, 6000)] {
            for pf in [2, 6] {
                assert!((w.max(h) / step(w, h, pf)) <= EDGE, "{w} × {h}, {pf}");
            }
        }
    }
}
