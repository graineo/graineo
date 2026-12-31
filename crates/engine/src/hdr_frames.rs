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

/// A frame "as shot": its aligned values times its exposure factor. Where the frame saturates the channels go to a
/// neutral white (unequally clipped they are pink), as high as the highest of them: that is where the development of
/// the photo alone puts blown places (`raw::highlights`), so both views show them equally bright.
pub fn as_shot(px: &[[f32; 3]], k: f32) -> Vec<[f32; 3]> {
    px.iter()
        .map(|p| {
            let v = p.map(|c| c * k);
            let m = v[0].max(v[1]).max(v[2]);
            let t = ((v[1] - 0.85) / 0.12).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            // (not a number: the frame does not cover the place; there is nothing)
            v.map(|c| if c.is_finite() { c + t * (m - c) } else { 0.0 })
        })
        .collect()
}

/// What the development knows about the merge, for one of its frames: that has nothing above its own white.
fn single(meta: &rawdev::merged::Meta) -> rawdev::merged::Meta {
    rawdev::merged::Meta { headroom: 1.0, ..meta.clone() }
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

/// [`as_shot`] in the photo's own colour (`m`: camera to linear sRGB, [`rawdev::RawDoc::shot_to_srgb`]).
fn coloured(px: &[[f32; 3]], k: f32, m: &raw::color::M3) -> Vec<[f32; 3]> {
    as_shot(px, k).into_iter().map(|p| raw::color::mulv(m, p)).collect()
}

/// Pictures of the frames of one merge of the photo `doc`: small thumbnails or, for the area chooser, the crops of one
/// area (`crop`), as they lie on the sensor. `None`: the photo is not this merge, or its frames are not kept.
pub fn frame_pictures(doc: &rawdev::RawDoc, base_key: &str, n: usize, crop: Option<[usize; 4]>) -> Option<([usize; 2], Vec<crate::pixels::Pixels>)> {
    let (meta, frames) = rawdev::merged::frames(base_key, n)?;
    rawdev::merged::of_base(&doc.merged.as_ref()?.source, base_key)?;
    let m = doc.shot_to_srgb();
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
                    crate::pixels::Pixels::from_rgb([tw, th], &to_srgb(&coloured(&small, k, &m), gain))
                }
                Some(bounds) => {
                    let px = hdr::regions::cut(&f.px, f.w, bounds);
                    crate::pixels::Pixels::from_rgb([bounds[2], bounds[3]], &to_srgb(&coloured(&px, k, &m), gain))
                }
            }
        })
        .collect();
    Some((meta.preview, images))
}

/// The engine's part of `Job::MergeOrigin`: which frame each place of the merge `base_key` comes from.
pub fn origin(doc: &rawdev::RawDoc, base_key: &str) -> Option<hdr::origin::Origin> {
    let src = rawdev::merged::of_base(&doc.merged.as_ref()?.source, base_key)?;
    rawdev::merged::origin(&src).map(|o| (*o).clone())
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
    let d = doc.with_merged(Some(&shot), None, m.source.clone(), single(&m.meta));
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
    let d = doc.with_merged(Some(preview), Some(&full), m.source.clone(), single(&m.meta));
    d.render_region(settings, region).ok()
}

/// The engine's part of `Job::MergePeekDetail`: every frame of the merge `base_key` at full resolution for `region`,
/// the frame held now first (`held`, followed while the job runs), then the others in order; each one sent as it is
/// done (`frame(i, image)`). Stops before the next frame once a newer job took over (`ticket`).
#[allow(clippy::too_many_arguments)]
pub fn render_peek_detail(doc: &rawdev::RawDoc, base_key: &str, n: usize, region: [usize; 4], settings: &develop::Settings, ticket: &crate::live::Latest, held: &crate::live::Choice, frame: &dyn Fn(usize, Option<crate::pixels::Pixels>)) {
    let Some((meta, frames)) = rawdev::merged::frames(base_key, n) else { return };
    let n = n.min(frames.len());
    // the pixels come from the same merge as the exposure factors, also when the document is at another state by now
    // (otherwise frame 3 of the one is shown with the factor of frame 3 of the other: pink where it is blown)
    let Some(m) = doc.merged.as_ref() else { return };
    let own;
    let doc = if m.source.base_key == base_key {
        doc
    } else {
        let Some(src) = rawdev::merged::of_base(&m.source, base_key) else { return };
        if meta.geometry.crop[2..] != doc.full_size {
            return;
        }
        own = doc.with_merged(None, None, src, m.meta.clone());
        &own
    };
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


#[cfg(test)]
mod tests {
    const W: usize = 96;
    const H: usize = 64;

    /// A tiny Bayer DNG: a smooth scene with a bright window, exposed with `k`, clipped at white.
    fn tiny_dng(path: &std::path::Path, k: f64, seconds: f64, second_of_day: u32, seed: u64) {
        use develop::tiffw::{rat, srat, Ifd, Value::*};
        let (black, white) = (256.0f64, 4095.0f64);
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut noise = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        };
        let mut data = Vec::with_capacity(W * H * 2);
        for y in 0..H {
            for x in 0..W {
                let (u, v) = (x as f64 / W as f64, y as f64 / H as f64);
                // scene radiance per channel: a ramp over four stops, a bright window and a dark corner
                let mut l = 0.02 * (2.0f64).powf(4.0 * u) * (0.6 + 0.4 * v);
                if (0.6..0.8).contains(&u) && (0.2..0.5).contains(&v) {
                    l *= 6.0;
                }
                let c = match (x % 2, y % 2) {
                    (0, 0) => 0.55,
                    (1, 1) => 0.7,
                    _ => 1.0,
                };
                // a red cloth
                let red = (0.4..0.6).contains(&u) && (0.65..0.9).contains(&v);
                let s = l * c * k * if red && (x % 2, y % 2) != (0, 0) { 0.75 } else { 1.0 };
                let val = (black + (white - black) * s + 6.0 * noise() * (1.0 + 30.0 * s).sqrt()).clamp(0.0, white);
                data.extend_from_slice(&(val.round() as u16).to_le_bytes());
            }
        }
        let date = format!("2026:11:01 10:{:02}:{:02}", second_of_day / 60, second_of_day % 60);
        let exif = Ifd {
            tags: vec![(33434, Rational(vec![rat(seconds)])), (33437, Rational(vec![rat(8.0)])), (34855, Short(vec![100])), (36864, Undefined(b"0230".to_vec())), (36867, Ascii(date.clone())), (36868, Ascii(date.clone())), (37386, Rational(vec![rat(35.0)]))],
            ..Default::default()
        };
        let tags = vec![
            (254, Long(vec![0])),
            (256, Long(vec![W as u32])),
            (257, Long(vec![H as u32])),
            (258, Short(vec![16])),
            (259, Short(vec![1])),
            (262, Short(vec![32803])),
            (271, Ascii("Testcam".into())),
            (272, Ascii("Frames One".into())),
            (274, Short(vec![1])),
            (277, Short(vec![1])),
            (278, Long(vec![H as u32])),
            (284, Short(vec![1])),
            (306, Ascii(date)),
            (33421, Short(vec![2, 2])),
            (33422, Byte(vec![0, 1, 1, 2])),
            (50706, Byte(vec![1, 4, 0, 0])),
            (50707, Byte(vec![1, 1, 0, 0])),
            (50708, Ascii("Testcam Frames One".into())),
            (50714, Short(vec![black as u16])),
            (50717, Short(vec![white as u16])),
            (50721, SRational([0.8, -0.2, -0.1, -0.4, 1.2, 0.2, -0.1, 0.2, 0.7].iter().map(|v| srat(*v)).collect())),
            (50728, Rational(vec![rat(0.55), rat(1.0), rat(0.7)])),
            (50778, Short(vec![21])),
        ];
        let ifd = Ifd { tags, strips: vec![data], sub_ifds: Vec::new(), exif: Some(Box::new(exif)) };
        develop::tiffw::write_ifd(std::io::BufWriter::new(sysdirs::vfs::File::create(path).unwrap()), ifd).unwrap();
    }

    /// A job asks for the frames of one merge while the document is already at another one (a frame left out): the
    /// sharp crop shows the frame asked for, as it does when both are at the same state, and what is blown is white.
    #[test]
    fn sharp_frames_are_those_of_the_merge_asked_for() {
        let tag = sysdirs::process::id();
        let dir = sysdirs::temp_dir().join(format!("graineo-hdr-frames-{tag}"));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let all: Vec<std::path::PathBuf> = (0..5).map(|i| dir.join(format!("F{i}.dng"))).collect();
        for (i, p) in all.iter().enumerate() {
            let k = 4f64.powi(i as i32 - 2);
            tiny_dng(p, k, 0.01 * k, 20 + i as u32, 7 + i as u64);
        }
        let fewer: Vec<_> = [0, 1, 2, 4].map(|i: usize| all[i].clone()).to_vec();
        let open = |sources: &[std::path::PathBuf], name: &str| {
            let src = rawdev::merged::MergedSource::new(4300, sources.to_vec(), hdr::Settings { reference: Some(2), ..Default::default() }, format!("frames-{name}-{tag}"), format!("frames-base-{name}-{tag}"));
            let meta = rawdev::merged::compute(&src, &std::sync::atomic::AtomicBool::new(false), &|_, _| {}, &mut |_, _| {}).expect("merge");
            let (pv, full) = (rawdev::merged::read_preview(&src.key).unwrap(), rawdev::merged::read_full(&src.key).unwrap());
            let doc = rawdev::RawDoc::open(&all[2], &|| true).unwrap().unwrap().with_merged(Some(&pv), Some(&full), src.clone(), meta);
            (src, doc)
        };
        let (_, now) = open(&fewer, "fewer");
        let (asked, own) = open(&all, "all");
        let [w, h] = own.full_size;
        let shown = |doc: &rawdev::RawDoc| {
            let got = std::sync::Mutex::new(Vec::new());
            let ticket = crate::live::Latest::new(0, crate::live::Counter::default());
            super::render_peek_detail(doc, &asked.base_key, 5, [0, 0, w, h], &develop::Settings::default(), &ticket, &Default::default(), &|i, p| got.lock().unwrap().push((i, serde_json::to_value(p.expect("rendered")).unwrap())));
            got.into_inner().unwrap()
        };
        let right = shown(&own);
        assert_eq!(right.len(), 5);
        let got = shown(&now);
        assert_eq!(got.len(), 5);
        // (outside the frame's own pixels nothing differs either: the crop is the whole picture)
        for (a, b) in got.iter().zip(&right) {
            assert!(a == b, "frame {} is another picture", a.0);
        }
        // the small picture of a frame shows the red cloth in the colour of the photo, not in the pale one of the camera
        // (red to green there: 1 / 0.75)
        let (_, small) = super::frame_pictures(&own, &asked.base_key, 5, None).unwrap();
        let [sw, sh] = small[2].size;
        let at = (sh * 3 / 4 * sw + sw / 2) * 4;
        let [r, g] = [0, 1].map(|c| (f64::from(small[2].rgba[at + c]) / 255.0).powf(2.2));
        assert!(r / g > 1.6, "red to green {}", r / g);
        let (bm, frames) = rawdev::merged::frames(&asked.base_key, 5).unwrap();
        let k = bm.geometry.k[3] as f32;
        let pv = hdr::Merged { px: super::as_shot(&frames[3].px, k), w: frames[3].w, h: frames[3].h, noise: frames[3].noise };
        let img = super::render_frame_region(&own, 3, [0, 0, w, h], &develop::Settings::default(), &pv, k).unwrap();
        let i = (h * 35 / 100 * img.width + w * 7 / 10) * 3;
        let p = &img.to_rgb8()[i..i + 3];
        assert!(p.iter().all(|v| *v > 235) && p.iter().max().unwrap() - p.iter().min().unwrap() <= 2, "blown is white: {p:?}");
        // the frame looks as it does opened alone: where it is blown and where it is not
        let alone = rawdev::RawDoc::open(&all[3], &|| true).unwrap().unwrap().render_region(&develop::Settings::default(), [0, 0, w, h]).unwrap().to_rgb8();
        let mean = |px: &[u8], at: [usize; 2]| -> f64 { (0..5).flat_map(|y| (0..5).map(move |x| [x, y])).flat_map(|[x, y]| { let i = ((at[1] + y) * img.width + at[0] + x) * 3; px[i..i + 3].to_vec() }).map(f64::from).sum::<f64>() / 75.0 };
        for at in [[w * 7 / 10, h * 35 / 100], [w / 4, h / 4], [w / 4, h * 3 / 4]] {
            let (a, b) = (mean(&img.to_rgb8(), at), mean(&alone, at));
            assert!((a - b).abs() < 3.0, "at {at:?}: {a} in the merge, {b} alone");
        }
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}
