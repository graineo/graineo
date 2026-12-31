//! The masked photosites around the picture (some cameras record them) are black and stay in place: their edge would
//! be the strongest structure of every frame, hold the alignment back and look sharp wherever the picture moves over it.

use merge_core::frames::Frame;
use rayon::prelude::*;

/// Period of every colour pattern.
const PATTERN: usize = 6;

/// The nearest position inside `from .. from + size`, for the mosaic one of the same colour (`period`).
fn inside(v: usize, from: usize, size: usize, period: usize) -> usize {
    let last = from + size - 1;
    if v < from {
        from + (period - (from - v) % period) % period
    } else if v > last {
        last - (period - (v - last) % period) % period
    } else {
        v
    }
}

fn extend<T: Copy + Send + Sync>(p: &mut [T], w: usize, [x, y, cw, ch]: [usize; 4], period: usize) {
    if cw < period || ch < period {
        return;
    }
    p.par_chunks_mut(w).skip(y).take(ch).for_each(|row| {
        for i in (0..x).chain(x + cw..w) {
            row[i] = row[inside(i, x, cw, period)];
        }
    });
    let h = p.len() / w;
    for j in (0..y).chain(y + ch..h) {
        let from = inside(j, y, ch, period) * w;
        p.copy_within(from..from + w, j * w);
    }
}

/// The part of the sensor that holds picture.
pub fn picture(info: &raw::Info, w: usize, h: usize) -> raw::Region {
    let a = info.active.unwrap_or(raw::Region { x: 0, y: 0, w, h });
    raw::Region { x: a.x.min(w), y: a.y.min(h), w: a.w.min(w - a.x.min(w)), h: a.h.min(h - a.y.min(h)) }
}

/// Continue the picture over what lies around it, in the mosaic and in the proxies.
pub fn cover(f: &mut Frame) {
    let c = picture(&f.info, f.w, f.h);
    if (c.w, c.h) == (f.w, f.h) || c.w == 0 || c.h == 0 {
        return;
    }
    let part = [c.x, c.y, c.w, c.h];
    extend(&mut f.mosaic, f.w, part, PATTERN);
    if let Some(p) = f.planar.as_mut() {
        extend(p, f.w, part, 1);
    }
    // blocks that lie in the picture as a whole
    let (x, y) = (c.x.div_ceil(f.pf), c.y.div_ceil(f.pf));
    let (r, b) = (((c.x + c.w) / f.pf).min(f.g.w), ((c.y + c.h) / f.pf).min(f.g.h));
    let part = [x, y, r.saturating_sub(x), b.saturating_sub(y)];
    extend(&mut f.g.p, f.g.w, part, 1);
    extend(&mut f.mx.p, f.mx.w, part, 1);
}
