//! The look stage on the graphics card in tiles, for an image whose whole look chain does not fit the card's budget (a
//! 2-GB card and a 28- or 50-MP photo, [`pools::gpu_job_fits`]); otherwise the processor computes the whole stage.
//!
//! Each tile runs the chain ([`crate::look_chain::Chain`]) on the card with the reach of its stages around it
//! ([`crate::region::look_margin`]) and keeps its inner part. The tile is a crop of the same image with its offset in
//! the frame ([`Geo`]), as the zoomed view and the export in strips compute crops, so the tiles together give the pixels
//! of the whole image on the card. Only at full resolution (`geo.scale == 1`, the export and crops; downscaled
//! renderings are small) and where nothing in the chain measures the rendered image itself (the sharpening's
//! statistics come from the photo, `geo.detail`).
//!
//! Use: [`run`] before the whole chain; `false` leaves the image untouched (the whole chain or the processor follows).

use rayon::prelude::*;

use crate::look::Geo;
use crate::{Rgb16, Settings};

/// Smallest edge of a tile (smaller tiles pay more for their margins and calls than the card saves).
const MIN_TILE: usize = 512;

/// The look chain of `s` over `img` in tiles on the card, when the whole image does not fit its budget and the tiles
/// do. `true`: `img` holds the result; `false`: untouched (whole image fits, no card, a tile failed, or tiles would be
/// all margin).
pub fn run(img: &mut Rgb16, s: &Settings, geo: Geo) -> bool {
    let (w, h) = (img.width, img.height);
    // (the device first: opening it sets the card's budget the question below reads)
    // the whole chain books its estimate ([`pools::GPU_BYTES_PER_PIXEL`]) and then its images on top of it: it needs
    // about twice the estimate, as a tile here gets half the budget
    if !crate::look_gpu::card_ready() || pools::gpu_job_fits(2 * w * h) || geo.scale != 1.0 || (geo.detail.is_none() && (s.sharpen > 0.0 || s.lens_deblur > 0.0)) {
        return false;
    }
    let m = crate::region::look_margin(s, [geo.full_w, geo.full_h]);
    let Some(edge) = tile_edge(m) else {
        if std::env::var_os("GRAINEO_LOG").is_some() {
            eprintln!("look stage: {w}×{h} does not fit the card, tiles would be all margin ({m} px, {} MP per job)", pools::gpu_job_pixels() / 1_000_000);
        }
        return false;
    };
    let t = sysdirs::clock::Instant::now();
    let tiles: Vec<[usize; 4]> = (0..h).step_by(edge).flat_map(|y| (0..w).step_by(edge).map(move |x| [x, y, edge.min(w - x), edge.min(h - y)])).collect();
    let mut out = vec![0u16; img.data.len()];
    for &[x, y, tw, th] in &tiles {
        let (ex, ey) = (x.saturating_sub(m), y.saturating_sub(m));
        let (ew, eh) = ((x + tw + m).min(w) - ex, (y + th + m).min(h) - ey);
        let mut tile = Rgb16 { width: ew, height: eh, data: img.data.par_chunks(w * 3).skip(ey).take(eh).flat_map_iter(|row| row[ex * 3..(ex + ew) * 3].iter().copied()).collect() };
        let tg = Geo { off_x: geo.off_x + ex, off_y: geo.off_y + ey, ..geo };
        let Some(chain) = crate::look_chain::Chain::plan_resident(s, tg, ew, eh) else { return false };
        if !chain.run(&mut tile) {
            return false;
        }
        for (i, row) in tile.data.chunks_exact(ew * 3).skip(y - ey).take(th).enumerate() {
            out[((y + i) * w + x) * 3..((y + i) * w + x + tw) * 3].copy_from_slice(&row[(x - ex) * 3..(x - ex + tw) * 3]);
        }
    }
    img.data = out;
    if std::env::var_os("GRAINEO_LOG").is_some() {
        eprintln!("look stage in {} tiles of {edge}² (margin {m}) on the card: {:.0?}", tiles.len(), t.elapsed());
    }
    true
}

/// Edge of a tile whose chain, with `margin` on every side, fits half the budget of one job on the card
/// ([`pools::gpu_job_pixels`]; the other half for what is booked besides); `None` when it would be smaller than
/// [`MIN_TILE`] or than twice the margin (the card would then compute more than four times the tile; measured on an
/// M1 Pro, 50 MP with clarity, 400 MB: tiles of 869² with a margin of 657 took 7.0 s against 5.8 s on the processor).
fn tile_edge(margin: usize) -> Option<usize> {
    let edge = ((pools::gpu_job_pixels() / 2) as f64).sqrt() as usize;
    let inner = edge.checked_sub(2 * margin)?;
    (inner >= MIN_TILE.max(2 * margin)).then_some(inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_leaves_room_for_its_margins() {
        // whatever the budget: a tile is never smaller than twice its margin nor than the minimum
        for m in [0, 8, 100, 400, 2000] {
            if let Some(e) = tile_edge(m) {
                assert!(e >= MIN_TILE && e >= 2 * m, "margin {m}: edge {e}");
            }
        }
    }
}
