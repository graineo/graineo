//! Pictures of the frames of an HDR merge for the HDR tool: thumbnails and area crops "as shot", and a frame
//! developed like the merged photo (preview and full resolution of a region). Computed in the engine, shown by
//! `hdr_paint` of the app.

/// Linear RGB (reference units) → 8-bit sRGB with a gain.
pub fn to_srgb(px: &[[f32; 3]], gain: f32) -> Vec<u8> {
    let srgb = |v: f32| -> u8 {
        let v = (v * gain).clamp(0.0, 1.0);
        let e = if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (e * 255.0 + 0.5) as u8
    };
    px.iter().flat_map(|p| [srgb(p[0]), srgb(p[1]), srgb(p[2])]).collect()
}

/// A frame "as shot": its aligned values times its exposure factor, clipped like a camera (where the frame saturates
/// the channels go to a neutral white instead of the pink of unequally clipped channels).
pub fn as_shot(px: &[[f32; 3]], k: f32) -> Vec<[f32; 3]> {
    px.iter()
        .map(|p| {
            let v = p.map(|c| c * k);
            let m = v[0].max(v[1]).max(v[2]);
            let t = ((v[1] - 0.85) / 0.12).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            v.map(|c| (c + t * (m - c)).min(1.0))
        })
        .collect()
}

/// Common gain: the median green of the merge at mid grey.
pub fn gain_of(m: &hdr::Merged) -> f32 {
    let mut g: Vec<f32> = m.px.iter().step_by(17).map(|p| p[1]).collect();
    if g.is_empty() {
        return 1.0;
    }
    let k = g.len() / 2;
    let med = *g.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1;
    0.18 / med.max(1e-4)
}

/// Pictures of the frames of one merge: small thumbnails or, for the area chooser, the crops of one area (`crop`).
pub fn frame_pictures(base_key: &str, n: usize, crop: Option<[usize; 4]>) -> Option<([usize; 2], Vec<crate::pixels::Pixels>)> {
    let (meta, frames) = rawdev::merged::frames(base_key, n)?;
    let gain = frames.get(meta.summary.reference).map(|f| gain_of(f)).unwrap_or(1.0);
    let images = frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let k = meta.geometry.k.get(i).copied().unwrap_or(1.0) as f32;
            match crop {
                None => {
                    let step = (f.w.max(f.h) / 96).max(1);
                    let (tw, th) = (f.w / step, f.h / step);
                    let small: Vec<[f32; 3]> = (0..tw * th).map(|j| f.px[(j / tw) * step * f.w + (j % tw) * step]).collect();
                    crate::pixels::Pixels::from_rgb([tw, th], &to_srgb(&as_shot(&small, k), gain))
                }
                Some(bounds) => {
                    let px = hdr::regions::cut(&f.px, f.w, bounds);
                    crate::pixels::Pixels::from_rgb([bounds[2], bounds[3]], &to_srgb(&as_shot(&px, k), gain))
                }
            }
        })
        .collect();
    Some((meta.preview, images))
}

/// The engine's part of `Job::MergePeek`: frame `i` of the merge `base_key` (of `n` frames) as shot, developed with
/// the photo's settings like the merged photo `doc`.
pub fn render_peek(doc: &rawdev::RawDoc, base_key: &str, n: usize, i: usize, settings: &develop::Settings) -> Option<crate::pixels::Pixels> {
    let (meta, frames) = rawdev::merged::frames(base_key, n)?;
    let f = frames.get(i)?;
    let kf = meta.geometry.k.get(i).copied().unwrap_or(1.0) as f32;
    // as shot: the frame's own exposure relative to the reference white
    let shot = hdr::Merged { px: as_shot(&f.px, kf), w: f.w, h: f.h, noise: f.noise };
    let m = doc.merged.as_ref()?;
    let d = doc.with_merged(Some(&shot), None, m.source.clone(), m.meta.clone());
    let img = d.render_preview(settings);
    Some(crate::pixels::Pixels::from_rgb([img.width, img.height], &img.to_rgb8()))
}

/// One frame at full resolution for `region`: the merge's full resolution with the frame (as shot) pasted over the
/// region and a margin, developed like the merge (lens correction, noise reduction and sharpening need the whole image).
pub fn render_frame_region(doc: &rawdev::RawDoc, i: usize, region: [usize; 4], settings: &develop::Settings, preview: &hdr::Merged, k: f32) -> Option<develop::Rgb16> {
    let m = doc.merged.as_ref()?;
    let base = doc.full_base().ok()?;
    let (w, h) = (base.w, base.h);
    let margin = 256;
    let x0 = region[0].saturating_sub(margin);
    let y0 = region[1].saturating_sub(margin);
    let x1 = (region[0] + region[2] + margin).min(w);
    let y1 = (region[1] + region[3] + margin).min(h);
    let rect = [x0, y0, x1 - x0, y1 - y0];
    let patch = as_shot(&rawdev::merged::frame_patch(&m.source, i, rect)?, k);
    let mut px = base.px.clone();
    for y in 0..rect[3] {
        for x in 0..rect[2] {
            let v = patch[y * rect[2] + x];
            if v[0].is_finite() && v[1].is_finite() && v[2].is_finite() {
                px[(y0 + y) * w + x0 + x] = v;
            }
        }
    }
    let full = hdr::Merged { px, w, h, noise: preview.noise };
    let d = doc.with_merged(Some(preview), Some(&full), m.source.clone(), m.meta.clone());
    d.render_region(settings, region).ok()
}

/// The engine's part of `Job::MergePeekDetail`: every frame of the merge `base_key` at full resolution for `region`,
/// the frame held now first (`held`, followed while the job runs), then the others in order; each one sent as it is
/// done (`frame(i, image)`). Stops before the next frame once a newer job took over (`ticket`).
#[allow(clippy::too_many_arguments)]
pub fn render_peek_detail(doc: &rawdev::RawDoc, base_key: &str, n: usize, region: [usize; 4], settings: &develop::Settings, ticket: &crate::live::Latest, held: &crate::live::Choice, frame: &dyn Fn(usize, Option<crate::pixels::Pixels>)) {
    let Some((meta, frames)) = rawdev::merged::frames(base_key, n) else { return };
    let mut done = vec![false; n];
    while let Some(i) = {
        match held.get() {
            Some(h) if h < n && !done[h] => Some(h),
            _ => done.iter().position(|d| !d),
        }
    } {
        done[i] = true;
        if !ticket.is_latest() {
            return;
        }
        let k = meta.geometry.k.get(i).copied().unwrap_or(1.0) as f32;
        let pv = hdr::Merged { px: as_shot(&frames[i].px, k), w: frames[i].w, h: frames[i].h, noise: frames[i].noise };
        let t = sysdirs::clock::Instant::now();
        let img = render_frame_region(doc, i, region, settings, &pv, k);
        crate::log(&format!("hdr: frame {i} at full resolution {}×{} in {:.0} ms", region[2], region[3], t.elapsed().as_secs_f64() * 1000.0));
        frame(i, img.map(|im| crate::pixels::Pixels::from_rgb([im.width, im.height], &im.to_rgb8_dithered())));
    }
}

