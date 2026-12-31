//! Retouching (spots, removed objects, red eyes, [`crate::spots`]) on an image that stays on the graphics card.
//!
//! Before 1.12 a document with one spot made the whole local stage leave the card: the image came back, every sample
//! was converted to linear light, the spots were computed, every sample was converted back and the result went up
//! again. A retouch only reads and changes small boxes ([`crate::spots::touched_boxes`]: the box of a spot and of its
//! source, the region of a removal), so this stage carries only those: it reads the boxes' rows back (one submit), runs
//! the unchanged processor code ([`crate::spots::apply_linear_checked`], with the memo of [`crate::removal_memo`]) on
//! them, and writes the rows that changed into a copy of the image on the card. The rest of the image never leaves the
//! card. The processor path stays the reference: the work buffer has the full size (so the spots read and write the
//! same coordinates; an untouched part of it is never written, the operating system hands out its zero pages
//! lazily), and only samples whose linear value changed are encoded again, as in [`crate::spots::apply`]; the 16-bit
//! result is therefore bit for bit the processor's.
use pools::compute_path;
use crate::srgb16::{linear_lut, to_srgb16};
use crate::Settings;

/// What retouching did to the image on the card.
pub enum Retouched {
    /// nothing changed: the input image is the result
    Same,
    /// a copy of the input with the retouched rows
    New(pools::GpuImage),
}

/// Merged sample ranges `[start, end)` (indices into the packed 16-bit RGB samples, both even: whole 4-byte words) that
/// cover `boxes` on an image of `w` pixels with `total` samples.
fn spans_of(boxes: &[[usize; 4]], w: usize, total: usize) -> Vec<(usize, usize)> {
    let end = total.div_ceil(2) * 2;
    let mut list: Vec<(usize, usize)> = Vec::new();
    for &[x, y, bw, bh] in boxes {
        for row in y..y + bh {
            let a = ((row * w + x) * 3) & !1;
            let b = (((row * w + x + bw) * 3 + 1) & !1).min(end);
            list.push((a, b));
        }
    }
    list.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(list.len());
    for (a, b) in list {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Runs the retouch of `s` on the samples of `spans` (`samples` holds them one after the other, 16-bit encoded) of an
/// image of `w × h` pixels. Returns, for every span, whether it changed (the new values are in `samples`).
fn retouch_spans(spans: &[(usize, usize)], samples: &mut [u16], w: usize, h: usize, s: &Settings, fills: &crate::spots::Fills) -> Vec<bool> {
    let total = w * h * 3;
    let lut = linear_lut();
    // zero pages the operating system maps when first written: only the spans are ever touched
    let mut lin = vec![0.0f32; total];
    let mut at = 0;
    for &(a, b) in spans {
        for (o, &v) in lin[a.min(total)..b.min(total)].iter_mut().zip(&samples[at..at + (b - a)]) {
            *o = lut[v as usize];
        }
        at += b - a;
    }
    // every sample of a 16-bit image is finite: no scan of the whole buffer
    let mut changed = vec![false; spans.len()];
    if !crate::spots::apply_linear_checked(&mut lin, w, h, s, true, fills) {
        return changed;
    }
    let mut at = 0;
    for (k, &(a, b)) in spans.iter().enumerate() {
        for (o, &v) in samples[at..at + (b - a)].iter_mut().zip(&lin[a.min(total)..b.min(total)]) {
            if v.to_bits() != lut[*o as usize].to_bits() {
                *o = to_srgb16(v);
                changed[k] = true;
            }
        }
        at += b - a;
    }
    changed
}

/// Retouching on `image` (packed 16-bit RGB on the card, as the output stage leaves it, the whole image): the result
/// leaves `image` as it is (the output stage keeps it for the next change of the look). `None`: the card does not take
/// it (switched off, no card, not the whole image, a failure written to stderr); the caller reads the image back and
/// [`crate::spots::apply`] computes on the processor.
pub fn on_card(image: &pools::GpuImage, s: &Settings) -> Option<Retouched> {
    if !crate::spots::active(s) || !pools::gpu_allowed() || !pools::exec::stage(pools::Stage::Retouch) {
        return None;
    }
    // Retouching alone (no masks after it) gains nothing on the card with many spots: every spot is a box to read and
    // to write, and the processor path of the chain pays no round trip when the look is not on the card either
    // (measured 22.12.2026: 10 spots equal, 50 spots not faster). With masks the card
    // keeps the picture for them and wins at every number of spots. `GRAINEO_RETOUCH_GPU=1` skips the rule.
    const MANY_SPOTS_ALONE: usize = 20;
    if !crate::local::masks_active(s) && s.spots.len() + s.removals.len() > MANY_SPOTS_ALONE && std::env::var_os("GRAINEO_RETOUCH_GPU").is_none() {
        compute_path::refuse(pools::Stage::Retouch, compute_path::Cause::Planned("many spots and no masks"));
        return None;
    }
    let (w, h) = (image.width as usize, image.height as usize);
    if image.format != pools::GpuFormat::U16 || image.channels != 3 || w < 8 || h < 8 {
        return None;
    }
    // the fills of the removals once: the boxes read below and the solving must see the same ones
    let fills = crate::spots::Fills::of(s);
    let boxes = crate::spots::touched_boxes(s, w, h, &fills);
    if boxes.is_empty() {
        return Some(Retouched::Same);
    }
    let dev = pools::shared_gpu().ok()?;
    let _t = pools::gpu_timing::Span::start("retouch on card");
    let trace = std::env::var_os("GRAINEO_RETOUCH_TRACE").is_some();
    let t0 = sysdirs::clock::Instant::now();
    let total = w * h * 3;
    let spans = spans_of(&boxes, w, total);
    let byte_spans: Vec<(u64, u64)> = spans.iter().map(|&(a, b)| (a as u64 * 2, (b - a) as u64 * 2)).collect();
    // The card is held for the two trips only: the solving in between is work of the processor (seconds for a large
    // marking), and the input image does not change meanwhile.
    let bytes = {
        let _turn = pools::card::turn("retouch")?;
        match image.read_spans(dev, &byte_spans).wait(dev, pools::gpu_stage::PATIENCE) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("retouch: not on the card ({e:?}), the processor computes it");
                return None;
            }
        }
    };
    let t1 = t0.elapsed();
    let mut samples: Vec<u16> = bytemuck::pod_collect_to_vec::<u8, u16>(&bytes);
    let changed = retouch_spans(&spans, &mut samples, w, h, s, &fills);
    let t2 = t0.elapsed();
    if !changed.iter().any(|&c| c) {
        return Some(Retouched::Same);
    }
    let (mut at, mut offsets, mut data) = (0, Vec::new(), Vec::<u8>::new());
    for (k, &(a, b)) in spans.iter().enumerate() {
        if changed[k] {
            offsets.push((a as u64 * 2, (b - a) as u64 * 2));
            data.extend_from_slice(bytemuck::cast_slice(&samples[at..at + (b - a)]));
        }
        at += b - a;
    }
    // copy and write are checked together: a copy the driver dropped must not be handed on as the retouched image
    let out = {
        let _turn = pools::card::turn("retouch")?;
        match image.duplicate_with_spans(dev, &offsets, &data, pools::gpu_stage::PATIENCE) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("retouch: not on the card ({e:?}), the processor computes it");
                return None;
            }
        }
    };
    if trace {
        eprintln!("retouch trace: {} spans, read {:.1} ms, solve {:.1} ms, write {:.1} ms", spans.len(), t1.as_secs_f64() * 1e3, (t2 - t1).as_secs_f64() * 1e3, (t0.elapsed() - t2).as_secs_f64() * 1e3);
    }
    Some(Retouched::New(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spots::{RedEye, Spot};
    use crate::Rgb16;

    fn photo(w: usize, h: usize) -> Rgb16 {
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let n = ((x * 2654435761 + y * 40503) % 2000) as u16;
                data.extend_from_slice(&[(9000 + x * 40 + y * 25) as u16 + n, (12000 + x * 30) as u16 + n, (15000 + y * 50) as u16 + n]);
            }
        }
        Rgb16 { width: w, height: h, data }
    }

    fn spot(x: f32, y: f32, sx: f32, sy: f32, r: f32, clone: bool) -> Spot {
        Spot { clone, center: [x, y], source: [sx, sy], radius: r, opacity: 1.0 }
    }

    /// The processor's retouch (`spots::apply`) and the boxes-only one give the same 16-bit image.
    fn same_as_processor(s: &Settings, w: usize, h: usize) {
        let mut want = photo(w, h);
        crate::spots::apply(&mut want, s);
        let img = photo(w, h);
        let total = w * h * 3;
        // the card's buffer holds whole words
        let mut padded = img.data.clone();
        padded.resize(total.div_ceil(2) * 2, 0);
        let fills = crate::spots::Fills::of(s);
        let spans = spans_of(&crate::spots::touched_boxes(s, w, h, &fills), w, total);
        let mut samples: Vec<u16> = spans.iter().flat_map(|&(a, b)| padded[a..b].iter().copied()).collect();
        retouch_spans(&spans, &mut samples, w, h, s, &fills);
        let mut got = padded;
        let mut at = 0;
        for &(a, b) in &spans {
            got[a..b].copy_from_slice(&samples[at..at + (b - a)]);
            at += b - a;
        }
        got.truncate(total);
        assert!(got == want.data, "boxes-only retouch differs from the processor");
        assert_ne!(want.data, img.data, "the retouch changed nothing");
    }

    #[test]
    fn spans_cover_the_boxes_and_merge() {
        let boxes = [[3usize, 2usize, 5usize, 2usize], [4, 3, 2, 2]];
        let spans = spans_of(&boxes, 20, 20 * 10 * 3);
        for w in spans.windows(2) {
            assert!(w[0].1 < w[1].0);
        }
        for &(a, b) in &spans {
            assert!(a % 2 == 0 && b % 2 == 0);
        }
        for &[x, y, bw, bh] in &boxes {
            for row in y..y + bh {
                for c in (row * 20 + x) * 3..(row * 20 + x + bw) * 3 {
                    assert!(spans.iter().any(|&(a, b)| a <= c && c < b), "{c}");
                }
            }
        }
    }

    #[test]
    fn one_ten_and_fifty_spots_overlapping_and_at_the_border() {
        let (w, h) = (640, 400);
        for n in [1usize, 10, 50] {
            let spots: Vec<Spot> = (0..n)
                .map(|i| {
                    let f = i as f32;
                    // spread over the image, every third is a clone, some overlap their neighbour
                    let (x, y) = (0.06 + (f * 0.137) % 0.80, 0.08 + (f * 0.211) % 0.76);
                    spot(x, y, x + 0.12, y + 0.07, 0.012 + 0.002 * (i % 4) as f32, i % 3 == 1)
                })
                .collect();
            let s = Settings { spots, ..Settings::default() };
            same_as_processor(&s, w, h);
        }
        // a spot on a spot (the second reads what the first wrote), one at the border
        let s = Settings { spots: vec![spot(0.5, 0.5, 0.6, 0.5, 0.03, false), spot(0.51, 0.5, 0.35, 0.5, 0.03, false), spot(0.012, 0.5, 0.2, 0.5, 0.01, false), spot(0.5, 0.99, 0.5, 0.8, 0.01, true)], ..Settings::default() };
        same_as_processor(&s, w, h);
    }

    #[test]
    fn red_eyes_and_odd_sizes() {
        let (w, h) = (331, 207);
        let s = Settings {
            spots: vec![spot(0.4, 0.4, 0.55, 0.45, 0.04, false)],
            red_eyes: vec![RedEye { center: [0.7, 0.3], size: [0.03, 0.02], angle: 0.4, density: 1.0, darken: 0.5 }],
            ..Settings::default()
        };
        same_as_processor(&s, w, h);
    }
}
