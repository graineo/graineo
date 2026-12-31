//! Extended, encoded sRGB effects for wide-gamut exports. Shares scalar look helpers.
//! No quantization or output-gamut clipping here; those happen after ICC conversion.
use pools::compute_path::{self, Cause};
use super::*;
fn apply_local(data:&mut[f32],w:usize,h:usize,s:&Settings)->Result<(),String>{
 if !crate::local::active(s){return Ok(())}
 // retouching (spots, removed objects, red eyes) first, as in `local::apply_view`
 crate::spots::apply_encoded(data,w,h,s);
 let Some(doc)=s.local.as_ref()else{return Ok(())};
 let linear:Vec<f32>=data.par_iter().map(|&v|graineo_color::srgb_decode(v)).collect();
 let tables=crate::mask_grading::tables(s,doc);
 let image=masks::Image::new(w,h,&linear)?;
 let result=masks::gpu::apply_auto_view_graded(image,doc,masks::View::whole(&image),&tables)?;
 data.par_iter_mut().zip(result).for_each(|(o,v)|*o=graineo_color::srgb_encode(v));Ok(())
}
fn local_contrast(data: &mut [f32], w:usize, h:usize, clarity: f32, s: &Settings, geo: Geo) {
    if w < 4 || h < 4 {
        return;
    }
    let luma: Vec<f32> = data
        .par_chunks(3)
        .map(|p| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
        .collect();
    let mut target = luma.clone();
    if clarity != 0.0 {
        // Radius ≈ 0.8 % of the image width (≈ 38 px at 4704 px), in output pixels
        let r = ((geo.full_w as f32 * 0.008) / geo.scale.max(1.0) / 1.7).round().max(1.0) as usize;
        let base = blur(&luma, w, h, r);
        let k = clarity.clamp(-1.0, 1.0) * 0.8;
        target.par_iter_mut().zip(luma.par_iter().zip(base.par_iter())).for_each(|(t, (&l, &b))| {
            // Emphasise midtones, spare highlights and shadows
            let m = (4.0 * l * (1.0 - l)).clamp(0.0, 1.0);
            *t = l + k * m * (l - b);
        });
    }
    // Sharpening only visible from a radius ≥ 0.5 output pixels (hardly in the downscaled preview); classic, halo-free
    // and the noise threshold in [`crate::detail_sharpen`]
    // remove lens blur (1.8, deconvolution, [`crate::lens_deblur`]) before the sharpening
    crate::lens_deblur::apply(&mut target, w, h, crate::lens_deblur::Params::from_settings(s, geo.scale), blur);
    // statistics of the whole photo, shared by preview, crops and export ([`crate::detail_stats`])
    let sharpen = crate::detail_sharpen::Params::from_settings(s, geo.scale);
    let stats = sharpen.uses_stats().then(|| crate::detail_stats::resolve(&target, w, h, s, sharpen.scale, geo.detail));
    if crate::reveal::after_sharpening(s) {
        let stats = stats.or_else(|| Some(crate::detail_stats::resolve(&target, w, h, s, sharpen.scale, geo.detail)));
        if let Some(grey) = crate::detail_sharpen::reveal(&target, w, h, sharpen, blur, stats, crate::reveal::effective(s)) {
            data.par_chunks_mut(3).zip(grey.par_iter()).for_each(|(p, &g)| p.fill(g.clamp(0.0, 1.0)));
        }
        return;
    }
    crate::detail_sharpen::apply(&mut target, w, h, sharpen, blur, stats);
    data.par_chunks_mut(3).zip(luma.par_iter().zip(target.par_iter())).for_each(|(p, (&l, &t))| {
        if l <= 1e-5 {
            return;
        }
        let f = crate::look::luma_gain(l, t, p[0].max(p[1]).max(p[2]));
        for v in p.iter_mut() {
            *v = *v * f;
        }
    });
}

pub fn apply(data: &mut [f32], width:usize, height:usize, s: &Settings, geo: Geo) -> Result<(),String> {
    if crate::reveal::past_look(s) {
        return Ok(());
    }
    apply_local(data,width,height,s)?;
    // the rest of the stage on the card when it can: the same resident chain as the 16-bit look, on floats
    // ([`crate::look_chain`]); the processor below stays the reference and the fallback
    let _step = if active(s) {
        let mut refused = None;
        let done = compute_path::on_card(pools::Stage::Look, || {
            let chain = crate::look_chain::Chain::plan(s, geo, width, height).map_err(|c| refused = Some(c)).ok()?;
            chain.run_f32(data).then_some(())
        });
        if done.is_some() {
            return Ok(());
        }
        Some(compute_path::on_processor(pools::Stage::Look, refused))
    } else {
        crate::defringe::active(s).then(|| compute_path::on_processor(pools::Stage::Look, Some(Cause::Planned("colour fringes alone"))))
    };
    // Remove colour fringes before all look steps (own detection on the output of the
    // Sigma tone curve, see there); no effect without an amount
    crate::defringe::wide::apply(data,width,height,s,geo);
    if !active(s) {
        return Ok(());
    }
    // process 2: clarity and texture as a multi-scale decomposition ([`crate::local_contrast`]); sharpening stays
    let modern = crate::process::modern(s);
    let texture = if modern { s.raw.texture } else { 0.0 };
    if modern && crate::local_contrast::active(s.clarity, texture) {
        crate::local_contrast::apply(data, width, height, s.clarity, texture, geo.full_w.max(geo.full_h) as f32, geo.scale, crate::process::mid_texture(s), geo.origin());
    }
    let clarity = if modern { 0.0 } else { s.clarity };
    if clarity != 0.0 || s.sharpen > 0.0 || s.lens_deblur > 0.0 || crate::reveal::after_sharpening(s) {
        local_contrast(data,width,height,clarity,s,geo);
    }
    if crate::reveal::after_sharpening(s) {
        return Ok(());
    }
    // glow of bright areas (1.8, linear light, [`crate::glow`]) before the tone curve
    crate::glow::apply_encoded(data, width, height, s, &geo);
    // ⌥ on a glow slider: its grey preview is shown as it is
    if crate::reveal::after_glow(s) {
        return Ok(());
    }
    // Tone curve as a table (None = diagonal, step skipped). It acts as the first
    // colour step after clarity/sharpening: as in common photo apps it belongs to the base tonality on
    // which colour mixer and color grading build (so the grading zones follow the
    // brightness you see). Vignette, grain and matte shadows are effects on top; a
    // steep curve should not push the raised black point back down.
    let curve = crate::curve::CurveLut::new(&s.tone_curve);
    let hsl_on = !s.monochrome && s.hsl.iter().flatten().any(|&v| v != 0.0);
    // Process 2: the colour mixer is a spatial pass (guided filter, [`crate::color_eq`]) after the tone curve
    // The colour harmony ([`crate::harmony`]) is a pass of its own on the same buffer, after the colour mixer.
    let harmony_on = crate::harmony::active(s);
    let pre: Option<Vec<f32>> = ((hsl_on && crate::process::modern(s)) || harmony_on).then(|| {
        let legacy_hsl = hsl_on && !crate::process::modern(s);
        let mut d: Vec<f32> = data.par_chunks(3).flat_map_iter(|p| {
            let c = [p[0], p[1], p[2]];
            let c = curve.as_ref().map_or(c, |lut| lut.apply(c));
            if legacy_hsl { apply_hsl(c, &s.hsl, &s.hsl_width) } else { c }
        }).collect();
        let h = data.len() / 3 / width.max(1);
        if hsl_on && !legacy_hsl {
            crate::color_eq::apply(&mut d, width, h, &s.hsl, &s.hsl_width, crate::process::smooth_mixer(s), geo.scale);
        }
        crate::harmony::apply(&mut d, width, h, &s.harmony, crate::skin::smooth_radius(geo.full_w, geo.full_h, geo.scale));
        d
    });
    let hsl_on = hsl_on && pre.is_none();
    let skin_on = crate::skin::active(s);
    // skin-tone weights after tone curve and colour mixer, smoothed edge-preserving (empty when the stage is off)
    let skin_w: Vec<f32> = if skin_on {
        let pre = |i: usize| {
            if let Some(p) = &pre {
                return [p[i * 3], p[i * 3 + 1], p[i * 3 + 2]];
            }
            let mut c = [data[i * 3], data[i * 3 + 1], data[i * 3 + 2]];
            if let Some(lut) = &curve {
                c = lut.apply(c);
            }
            if hsl_on {
                c = apply_hsl(c, &s.hsl, &s.hsl_width);
            }
            c
        };
        let height = data.len() / 3 / width.max(1);
        crate::skin::weight_map(width, height, crate::skin::smooth_radius(geo.full_w, geo.full_h, geo.scale), pre)
    } else {
        Vec::new()
    };
    // the per-pixel loop shared with the 16-bit look ([`crate::look_pixel`]), unclipped
    let plan = crate::look_pixel::Plan::new(s, geo, width, data.len() / 3 / width.max(1), pre.as_deref(), hsl_on, &skin_w);
    crate::look_pixel::cpu_f32(data, &plan);
    crate::free_grain::apply_f32(data, width, data.len() / 3 / width.max(1), s, geo);
    Ok(())
}


/// [`apply`] on the wide-gamut output of Sigma's stage that is still on the card ([`crate::counts_output_wide`]), see
/// [`apply_on_card`].
pub fn apply_resident(out: &crate::sigma_out_gpu::Output, s: &Settings, geo: Geo) -> Option<Vec<f32>> {
    apply_on_card(&out.image, s, geo)
}

/// The entry of the wide look chain for any extended sRGB-encoded image already on the card (floats, three per pixel,
/// format `F32`): Sigma's wide output ([`apply_resident`]) and the wide output stage of the other raw formats
/// (`rawdev`). When the chain covers the whole stage (no local adjustments, no mask view; colour fringes alone stay on
/// the processor as in [`crate::look::apply_on_card`]) the image goes into the look chain on the card and comes back
/// once; otherwise it is read back and [`apply`] runs as usual. `None` only when reading back or the local adjustments
/// fail.
pub fn apply_on_card(image: &pools::GpuImage, s: &Settings, geo: Geo) -> Option<Vec<f32>> {
    if image.format != pools::GpuFormat::F32 || image.channels != 3 {
        return None;
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let card_only = !crate::reveal::past_look(s) && !crate::local::active(s) && active(s);
    if card_only {
        let chain = crate::look_chain::Chain::plan_resident(s, geo, w, h).ok();
        if let Some(data) = chain.and_then(|chain| compute_path::on_card(pools::Stage::Look, || chain.run_from_f32(&image.buffer))) {
            return Some(data);
        }
    }
    let dev = pools::shared_gpu().ok()?;
    let _t = pools::gpu_timing::Span::start("wide look read back");
    let bytes = image.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE).ok()?;
    let mut data = bytemuck::pod_collect_to_vec::<u8, f32>(bytes.get(..w * h * 3 * 4)?);
    apply(&mut data, w, h, s, geo).ok()?;
    Some(data)
}
