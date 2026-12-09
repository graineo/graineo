//! graineo addition: the last stages of the Merrill preparation – despeckle and row offsets – on the graphics card
//! (`Fits::Card`, the fast way only), with the prepared image kept there for the tile noise reduction.
//!
//! The image goes up once after the highlight reconstruction (which stays on the processor). On the card:
//! - the speckle detection of [`Despeckle::detect`] (same comparisons, every pixel in parallel); the host sorts the
//!   marks into raster order, groups touching ones (8-neighbourhood) and the card replaces them group by group, each
//!   group in raster order: a replacement reads only its 3 × 3 neighbourhood, so groups that do not touch never read
//!   each other's pixels and the result is the one of the sequential replacement;
//! - the row sums of the moment fits of the row offset correction (f32 per patch row); the host forms the fits in
//!   f64 from them ([`crate::cr_offset::CardFits`]), the card subtracts the row offsets.
//!
//! Where anything is not possible on the card (no shared device, too many marks, unusual geometry, an error) nothing
//! has changed the host's image and the processor computes the stages as before.

use crate::control::{Control, Result};
use crate::cr_offset::{CardFits, OffsetStats};
use crate::float_front::{Despeckle, SPECKLE_KEEP, SPECKLE_LAYER_EVIDENCE};
use crate::spp_denoise::gpu::prepare::{PrepareJob, Speckle};
use crate::spp_denoise::gpu::CardImage;

/// The marks the detection keeps at most (its native limit is 624 999; more go to the processor, which truncates).
const MARK_LIMIT: u32 = 624_999;

/// What the card did: speckles replaced, offset statistics.
pub(crate) struct CardStages {
    pub card: CardImage,
    pub speckles: Option<usize>,
    pub offsets: Option<OffsetStats>,
}

/// Runs despeckle (when `despeckle`) and the row offsets (when `offsets`) on the card, reads the result back into
/// `data` and keeps it on the card. `Ok(None)`: the card cannot, `data` is unchanged.
pub(crate) fn run(
    data: &mut [f32],
    width: usize,
    height: usize,
    row_stride: usize,
    despeckle: Option<&Despeckle>,
    offsets: Option<&CardFits>,
    control: Control<'_>,
) -> Result<Option<CardStages>> {
    let area = match despeckle {
        Some(d) if !d.is_native() => return Ok(None),
        Some(d) => match d.scan_area(width, height, row_stride, data.len()) {
            Some(area) => Some(area),
            None => return Ok(None),
        },
        None => None,
    };
    // the host's turn for the card, before the preparation locks the noise reduction's context (`x3f_base::gpu_host`)
    let Ok(_turn) = x3f_base::gpu_host::turn("Merrill preparation") else { return Ok(None) };
    match run_on_card(data, width, height, row_stride, despeckle.zip(area), offsets, control) {
        Ok(stages) => Ok(stages),
        Err(crate::Error::Cancelled) => Err(crate::Error::Cancelled),
        Err(error) => {
            eprintln!("SPP preparation on the GPU not usable, computing on the CPU: {error}");
            Ok(None)
        }
    }
}

fn run_on_card(
    data: &mut [f32],
    width: usize,
    height: usize,
    row_stride: usize,
    despeckle: Option<(&Despeckle, ([u32; 2], [u32; 2]))>,
    offsets: Option<&CardFits>,
    control: Control<'_>,
) -> Result<Option<CardStages>> {
    let timing = x3f_base::spp_switches::timing();
    let mut last = std::time::Instant::now();
    let mut lap = |what: &str| {
        if timing {
            eprintln!("SPP card {what}: {:.1?}", last.elapsed());
            last = std::time::Instant::now();
        }
    };
    let job = PrepareJob::upload(data, row_stride)?;
    let mut speckles = None;
    if let Some((d, (rows, columns))) = despeckle {
        let lut: Vec<f32> = d.thresholds().iter().flatten().copied().collect();
        let Some(found) = job.detect_speckles(&lut, rows, columns, MARK_LIMIT, control)? else {
            return Ok(None);
        };
        let (starts, ordered) = groups(&found);
        job.replace_speckles(&starts, &ordered, width as u32, height as u32, &lut, SPECKLE_LAYER_EVIDENCE, SPECKLE_KEEP)?;
        speckles = Some(found.len());
        if std::env::var_os("X3F_SPP_PREPARE_CHECK").is_some() {
            let mut cpu = data.to_vec();
            let n = d.apply(&mut cpu, width, height, row_stride, control)?;
            let mut card = vec![0.0; data.len()];
            job.read(&mut card, control)?;
            let differ = cpu.iter().zip(&card).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
            let max = cpu.iter().zip(&card).map(|(a, b)| (a - b).abs()).fold(0.0_f32, f32::max);
            eprintln!("SPP card despeckle check: marks processor {n} card {} | values differing {differ}, max |Δ| {max}", found.len());
        }
    }
    control.check()?;
    lap("upload + despeckle");
    let mut stats = None;
    if let Some(fits) = offsets {
        let (sums, first) = job.offset_sums(fits.patches(), fits.coordinates(), fits.rows(), control)?;
        lap("offset sums");
        let (row_offsets, s) = fits.offsets(&sums, &first)?;
        lap("offset fits (processor)");
        // `X3F_SPP_PREPARE_CHECK=1`: the decisions and offsets of the processor's moment fits on the same image
        if std::env::var_os("X3F_SPP_PREPARE_CHECK").is_some() {
            let mut image = vec![0.0; data.len()];
            job.read(&mut image, control)?;
            fits.compare(&image, width, row_stride, &sums, &first)?;
        }
        job.subtract_rows(&row_offsets, fits.columns())?;
        stats = Some(s);
    }
    let card = job.finish(data, control)?;
    lap("offsets + readback");
    Ok(Some(CardStages { card, speckles, offsets: stats }))
}

/// Groups of touching marks (8-neighbourhood, transitively), each in raster order, the groups in the raster order of
/// their first mark: group starts (`groups + 1` entries) and the marks in group order. `marks` is in raster order.
fn groups(marks: &[Speckle]) -> (Vec<u32>, Vec<Speckle>) {
    let n = marks.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn root(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }
    let position = |m: &Speckle| (m[0] >> 16, m[0] & 0xffff);
    let index: std::collections::HashMap<u32, u32> = marks.iter().enumerate().map(|(i, m)| (m[0], i as u32)).collect();
    for (i, m) in marks.iter().enumerate() {
        let (y, x) = position(m);
        // the earlier neighbours in raster order: the row above and the left one
        for (dy, dx) in [(-1i32, -1i32), (-1, 0), (-1, 1), (0, -1)] {
            let (ny, nx) = (y as i32 + dy, x as i32 + dx);
            if ny < 0 || nx < 0 {
                continue;
            }
            if let Some(&j) = index.get(&(((ny as u32) << 16) | nx as u32)) {
                let (a, b) = (root(&mut parent, i as u32), root(&mut parent, j));
                if a != b {
                    // the root is the earliest mark of the group
                    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                    parent[hi as usize] = lo;
                }
            }
        }
    }
    // members per root, kept in raster order; groups in the order of their roots
    let mut slot = vec![u32::MAX; n];
    let mut members: Vec<Vec<u32>> = Vec::new();
    for i in 0..n as u32 {
        let r = root(&mut parent, i) as usize;
        if slot[r] == u32::MAX {
            slot[r] = members.len() as u32;
            members.push(Vec::new());
        }
        members[slot[r] as usize].push(i);
    }
    let mut starts = Vec::with_capacity(members.len() + 1);
    let mut ordered = Vec::with_capacity(n);
    for group in &members {
        starts.push(ordered.len() as u32);
        ordered.extend(group.iter().map(|&i| marks[i as usize]));
    }
    starts.push(ordered.len() as u32);
    (starts, ordered)
}

#[cfg(test)]
mod tests {
    use super::groups;

    #[test]
    fn touching_marks_form_one_group_in_raster_order() {
        let at = |y: u32, x: u32| [(y << 16) | x, 4];
        // a diagonal chain (10,10)-(11,11)-(12,10), a lone mark, a V shape joined only below
        let marks = vec![at(10, 10), at(10, 40), at(10, 42), at(11, 11), at(11, 41), at(12, 10), at(20, 5)];
        let (starts, ordered) = groups(&marks);
        assert_eq!(starts, vec![0, 3, 6, 7]);
        assert_eq!(ordered, vec![at(10, 10), at(11, 11), at(12, 10), at(10, 40), at(10, 42), at(11, 41), at(20, 5)]);
    }
}
