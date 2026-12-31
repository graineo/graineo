//! Export of a non-Sigma RAW: full resolution, crop/straighten, JPEG, JPEG XL, WebP, 16-bit TIFF or PNG
//! via the writers of [`develop::export`]. There is no DNG here (yet): the original is
//! already a RAW.

use std::path::Path;

use develop::export::Format;
use develop::geometry::Frame;
use develop::Settings;

use crate::RawDoc;

/// Develop and write the image. Returns: error text.
pub fn export(doc: &RawDoc, s: &Settings, format: Format, path: &Path) -> Result<(), String> {
    export_color(doc, s, format, path, graineo_color::Space::Srgb)
}

/// SDR luminance at half size of an exported JPEG ([`gainmap::sdr_luminance_half`] of the 8-bit pixels it was
/// encoded from), for its gain map without decoding the file again ([`write_gain_map_with`]).
pub type SdrLuminance = (Vec<f32>, usize, usize);

/// Image frame with which [`export`] derives the image from the original (rotation, crop,
/// fine angle, perspective) – needed for the gain map.
pub fn export_frame(doc: &RawDoc, s: &Settings) -> Frame {
    Frame::from_settings(s, doc.full_size[0], doc.full_size[1], doc.orientation)
}

/// Attach the original's gain map to the exported JPEG `dest`, in the geometry of the image
/// (`f` from [`export_frame`]). The JPEG is re-encoded with `quality` in the process.
/// Ok(false): original without a gain map or map not convertible – nothing changed.
pub fn append_gain_map(f: &Frame, original: &Path, dest: &Path, quality: u8) -> Result<bool, String> {
    let map_to_src = |u: [f32; 2]| f.to_src(u);
    // unchanged image (no rotation, no crop): map 1:1; otherwise convert into the geometry of the image
    // output size of the finished file (smaller than the crop when exporting with a size limit)
    let output = crate::host::get().image_properties(dest).and_then(|e| Some((e.width? as usize, e.height? as usize))).unwrap_or((f.w.round().max(1.0) as usize, f.h.round().max(1.0) as usize));
    let downscaled = output != (f.w.round().max(1.0) as usize, f.h.round().max(1.0) as usize);
    let map_px = (!f.is_identity() || downscaled).then(|| photo_meta::image::Mapping { source: (f.sw as usize, f.sh as usize), output: output, to_source: &map_to_src });
    crate::host::get().append_gain_map(dest, original, map_px.as_ref(), quality as f32 / 100.0)
}

/// Is HDR on for this photo when the settings leave it automatic: merged HDR photos and photos with an HDR gain map;
/// with the setting [`develop::HdrOutput::default_on`] every photo with light above SDR white ([`hdr_source`]).
pub fn hdr_auto(doc: &RawDoc) -> bool {
    crate::facts::hdr_auto(doc.merged.as_ref().is_some_and(|m| m.source.focus.is_none()), doc.hdr().is_some(), hdr_source(doc))
}

/// Does the photo carry light above SDR white, so that the switch "HDR-Leuchtkraft" has an effect of its own: every
/// RAW (the sensor data reach past white), merged HDR photos, photos with an HDR gain map and finished images with
/// floating-point values above white. Plain 8/16-bit JPEG/HEIC/TIFF/PNG end at white.
pub fn hdr_source(doc: &RawDoc) -> bool {
    crate::facts::hdr_source(doc.finished, doc.merged.is_some(), doc.hdr().is_some(), doc.above_white)
}

/// Scene luminance of the exported image for the HDR gain map: the development up to the scene-linear stage (exposure,
/// shadows/highlights, dehaze, tone equalizer; before tone curve, look and film), the original's own gain map applied
/// (iPhone & co.: their highlights are brighter than the SDR file), crop and rotation as in the export. Linear Rec.709
/// luminance, `w × h` of the crop at full resolution.
pub fn hdr_scene(doc: &RawDoc, s: &Settings) -> Result<(Vec<f32>, usize, usize), String> {
    let eff = doc.effective_settings(s);
    let s = &*eff;
    let st = doc.full_stage(s)?;
    // the map has half the output resolution at most: the scene at half resolution is enough and costs a quarter
    let half;
    let st = if st.w * st.h > 4_000_000 && std::env::var_os("GRAINEO_GAINMAP_FULL_SCENE").is_none() {
        let (hw, hh) = (st.w.div_ceil(2), st.h.div_ceil(2));
        half = crate::doc::Stage::new(raw::development::downscale(&st.px, st.w, st.h, hw, hh), hw, hh, None);
        &half
    } else {
        &*st
    };
    let scene = stage_scene(doc, s, st);
    // the luminance first, then the geometry on that one plane: the same weighted sums as resampling the colour image
    // and taking its luminance afterwards (resampling is linear), a third of the work; the filter's ringing is clamped
    // as `luminance` clamps
    let lum = luminance(&scene.data);
    let (mut lum, w, h) = develop::geometry::apply_plane(lum, scene.width, scene.height, s, doc.orientation);
    lum.iter_mut().for_each(|v| *v = v.max(0.0));
    Ok((lum, w, h))
}

/// Scene-linear sRGB of a stage (full or preview, sensor orientation) with the original's own gain map applied.
fn stage_scene(doc: &RawDoc, s: &Settings, st: &crate::doc::Stage) -> develop::Linear {
    use rayon::prelude::*;
    let (w, h) = (st.w, st.h);
    let params = crate::render::Params::new(doc, s);
    let mask = st.mask(doc.lum());
    let prepared = crate::render::prepare(doc, &st.px, w, h, mask, s, doc.haze_for(s, w, h, [0, 0, w, h]).as_ref(), doc.fill_for(s, w, h, [0, 0, w, h]).as_ref(), doc.toneq_for(s, w, h, [0, 0, w, h]).as_ref(), doc.fog_for(s, w, h, [0, 0, w, h]).as_ref(), crate::render::brake_active(s).then(|| st.brake_base().to_vec()));
    let px: &[[f32; 3]] = prepared.as_deref().unwrap_or(&st.px);
    let mut scene = crate::render::scene_linear(&params, px, w, h, mask);
    drop(prepared);
    if let Some(m) = doc.hdr().filter(|m| m.w > 0 && m.h > 0) {
        // the original's map (preview size, same orientation as the stage), bilinear to full size
        scene.data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
            let fy = ((y as f32 + 0.5) * m.h as f32 / h as f32 - 0.5).clamp(0.0, (m.h - 1) as f32);
            let (y0, ty) = (fy.floor() as usize, fy.fract());
            let y1 = (y0 + 1).min(m.h - 1);
            for x in 0..w {
                let fx = ((x as f32 + 0.5) * m.w as f32 / w as f32 - 0.5).clamp(0.0, (m.w - 1) as f32);
                let (x0, tx) = (fx.floor() as usize, fx.fract());
                let x1 = (x0 + 1).min(m.w - 1);
                let v = |xx: usize, yy: usize| m.log2[yy * m.w + xx];
                let a = v(x0, y0) + tx * (v(x1, y0) - v(x0, y0));
                let b = v(x0, y1) + tx * (v(x1, y1) - v(x0, y1));
                let g = (a + ty * (b - a)).exp2();
                row[x * 3..x * 3 + 3].iter_mut().for_each(|c| *c *= g);
            }
        });
    }
    scene
}

/// HDR rendition of the preview as a gain map at half the preview size, in the same frame as the rendered preview
/// `rgb` (`w × h`, 8-bit sRGB, sensor orientation, uncropped): same computation as the export, from the preview stage.
/// None: HDR off for these settings, nothing above SDR white, or a preview of another framing.
pub fn hdr_preview_map(doc: &RawDoc, s: &Settings, rgb: &[u8], w: usize, h: usize) -> Option<crate::doc::HdrMap> {
    let headroom = s.hdr.effective(hdr_auto(doc), s.film.is_active())?;
    let eff = doc.effective_settings(s);
    let s = &*eff;
    let st = doc.preview_stage(s);
    // same framing only (aspect within 2 %)
    if rgb.len() != w * h * 3 || ((st.w as f32 / st.h as f32) / (w as f32 / h as f32) - 1.0).abs() > 0.02 {
        return None;
    }
    let scene = stage_scene(doc, s, &st);
    let lum = luminance(&scene.data);
    let (sdr, mw, mh) = gainmap::sdr_luminance_half(rgb, w, h);
    let mut sc = gainmap::resample(&lum, st.w, st.h, mw, mh);
    let k = gainmap::midtone_scale(&sdr, &sc);
    sc.iter_mut().for_each(|v| *v *= k);
    let log2 = gainmap::compute(&sdr, &sc, headroom);
    let max = log2.iter().copied().fold(0.0f32, f32::max);
    (max >= 0.05).then(|| crate::doc::HdrMap { w: mw, h: mh, log2, headroom: max.exp2(), iso: true, base_headroom: 0.0, alt_headroom: max })
}

/// Rec.709 luminance of interleaved linear RGB (non-finite values count as 0).
pub fn luminance(rgb: &[f32]) -> Vec<f32> {
    use rayon::prelude::*;
    rgb.par_chunks(3)
        .map(|p| {
            let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
            if y.is_finite() {
                y.max(0.0)
            } else {
                0.0
            }
        })
        .collect()
}

/// Add an HDR gain map to the finished JPEG `path` (written and with its metadata): SDR pixels stay byte for byte,
/// `scene` = scene luminance of the same framing (see [`hdr_scene`]). Ok(None): nothing above SDR white, the file is
/// unchanged. The file is rewritten in place (it is the export's side file).
pub fn write_gain_map(path: &Path, scene: &(Vec<f32>, usize, usize), headroom: f32) -> Result<Option<gainmap::Written>, String> {
    write_gain_map_with(path, &HdrPlan::Scene(scene.clone()), headroom, None)
}

/// What the gain map of an export is made from ([`hdr_plan`]).
pub enum HdrPlan {
    /// scene luminance of the export's framing ([`hdr_scene`]: a second development to the scene-linear stage)
    Scene((Vec<f32>, usize, usize)),
    /// the photo is unchanged in tone and colour: the original's own gain map in the export's framing (log2 gains,
    /// `w × h`), applied to the SDR luminance of the export – no development at all
    Original((Vec<f32>, usize, usize)),
}

/// The gain map of an export with HDR (the photo's own HDR data, see [`hdr_source`]): an unedited photo with a gain
/// map of its own (exposure, tone and colour as on opening; crop, rotation and output may differ) keeps that map;
/// otherwise the scene is developed ([`hdr_scene`]). `None` is never answered for a photo without HDR data – the caller
/// does not ask (`hdr_source`).
pub fn hdr_plan(doc: &RawDoc, s: &Settings) -> Result<HdrPlan, String> {
    if let Some(m) = doc.hdr().filter(|m| m.w > 0 && m.h > 0 && doc.finished && doc.merged.is_none() && tone_unchanged(s)) {
        // the map (preview size, sensor orientation) in the export's geometry, as the scene would be
        let gains = develop::Linear { width: m.w, height: m.h, data: m.log2.iter().flat_map(|&v| [v, v, v]).collect(), detail: None, haze: None, toneq: None, fog: None, highlights: None, mono: false };
        let g = develop::geometry::apply_f32(gains, s, doc.orientation);
        let log2 = g.data.chunks_exact(3).map(|p| p[0]).collect();
        return Ok(HdrPlan::Original((log2, g.width, g.height)));
    }
    hdr_scene(doc, s).map(HdrPlan::Scene)
}

/// Tone and colour as a finished image opens (`Settings::finished_start`): everything but the geometry, the output
/// (size, sharpening), the HDR switch and the view.
fn tone_unchanged(s: &Settings) -> bool {
    let n = Settings {
        process: s.process,
        crop: s.crop,
        crop_angle: s.crop_angle,
        rotate: s.rotate,
        perspective_v: s.perspective_v,
        perspective_h: s.perspective_h,
        perspective_guides: s.perspective_guides.clone(),
        wide_angle: s.wide_angle.clone(),
        output_size: s.output_size.clone(),
        output_filter: s.output_filter.clone(),
        output_sharpen: s.output_sharpen.clone(),
        output_watermark: s.output_watermark.clone(),
        output_upscale: s.output_upscale,
        hdr: s.hdr.clone(),
        view: s.view,
        ..Settings::default().finished_start()
    };
    n == *s
}

/// [`write_gain_map`] from a [`HdrPlan`], with the export's SDR luminance where it is known (`sdr`; otherwise the file
/// is decoded for it).
pub fn write_gain_map_with(path: &Path, plan: &HdrPlan, headroom: f32, sdr: Option<SdrLuminance>) -> Result<Option<gainmap::Written>, String> {
    let jpeg = sysdirs::vfs::read(path).map_err(|e| e.to_string())?;
    let Some((out, info)) = gain_map_bytes(&jpeg, plan, headroom, sdr)? else { return Ok(None) };
    crate::host::get().write_atomic(path, &out).map_err(|e| e.to_string())?;
    Ok(Some(info))
}

/// [`write_gain_map_with`] on a JPEG in memory: the file with the map appended, `None` when there is nothing above
/// white (the JPEG stays as it is).
pub fn gain_map_bytes(jpeg: &[u8], plan: &HdrPlan, headroom: f32, sdr: Option<SdrLuminance>) -> Result<Option<(Vec<u8>, gainmap::Written)>, String> {
    let (data, sw, sh) = match plan {
        HdrPlan::Scene((d, w, h)) | HdrPlan::Original((d, w, h)) => (d, *w, *h),
    };
    if sw == 0 || sh == 0 {
        return Ok(None);
    }
    let original = matches!(plan, HdrPlan::Original(_));
    let sample = |mw: usize, mh: usize, sdr: &[f32]| {
        let v = gainmap::resample(data, sw, sh, mw, mh);
        // the original's gains on the export's SDR luminance: the scene the original's map describes
        Some(if original { v.iter().zip(sdr).map(|(g, y)| y * g.exp2()).collect() } else { v })
    };
    gainmap::add_to_jpeg_with(jpeg, sdr, &sample, headroom, 90)
}

/// Develop and write the image in the colour space `space`; DNG is camera-profiled.
pub fn export_color(doc:&RawDoc,s:&Settings,format:Format,path:&Path,space:graineo_color::Space)->Result<(),String>{
 export_color_opts(doc,s,format,path,space,&Default::default())
}

/// [`export_color`] with export options (TIFF compression). Finished images (JPEG/TIFF/PNG) and, for RAWs, the
/// scene-linear formats (TIFF 32 bit, OpenEXR, linear DNG, see [`scene`] and [`export_dng`]).
pub fn export_color_opts(doc:&RawDoc,s:&Settings,format:Format,path:&Path,space:graineo_color::Space,opts:&develop::export::Options)->Result<(),String>{
 export_color_sdr(doc,s,format,path,space,opts).map(|_|())
}

/// [`export_color_opts`], giving back a JPEG's SDR luminance at half size for its gain map ([`SdrLuminance`]);
/// `None` for other formats. The app makes the pictures of its files through `engine::picture` instead ([`file_from`]).
pub fn export_color_sdr(doc:&RawDoc,s:&Settings,format:Format,path:&Path,space:graineo_color::Space,opts:&develop::export::Options)->Result<Option<SdrLuminance>,String>{
 if format.is_scene_linear(){write_scene(doc,scene(doc,s)?,format,path,opts)?;return Ok(None)}
 if format==Format::Dng{export_dng(doc,s,path,opts)?;return Ok(None)}
 let develop=|part:Part|match part{
  Part::Whole=>render_color(doc,s,space),
  Part::Rows(rows)=>render_rows(doc,s,space,rows),
 };
 match file_from(doc,s,format,path,space,opts,&develop)?()?{
  Encoded::Written(sdr)=>Ok(sdr),
  Encoded::Jpeg{bytes,sdr}=>{develop::export::write_file(path,&bytes).map_err(|e|e.to_string())?;Ok(Some(sdr))}
 }
}

/// What the last step of an export ([`Pending`]) produced.
pub enum Encoded {
 /// the file is written (streamed and scene-linear formats, TIFF, PNG …); for a JPEG written in strips its SDR
 /// luminance for the gain map
 Written(Option<SdrLuminance>),
 /// a JPEG encoded in memory, not written yet (metadata and gain map are added before the one write), with the SDR
 /// luminance of the 8-bit pixels it was encoded from
 Jpeg{bytes:Vec<u8>,sdr:SdrLuminance},
}

/// The rest of an export after the development: encoding (and for formats other than JPEG writing to `path`). It
/// holds only the finished 8- or 16-bit image, never the document, so a batch export runs it on another thread while
/// the next photo develops (`Job::Export`).
pub type Pending=Box<dyn FnOnce()->Result<Encoded,String>+Send>;

/// What a file needs of the finished picture ([`render_color`]) at a time.
pub enum Part{
 Whole,
 /// some of its rows, from the top: very large files are written while they are developed ([`render_rows`])
 Rows(std::ops::Range<usize>),
}

/// The file `path` of a finished image: `develop` makes its picture, the rest of the work is given back ([`Pending`]).
/// Very large files (`crate::strip_export`) ask for the rows one part after the other and are written here already.
pub fn file_from(doc:&RawDoc,s:&Settings,format:Format,path:&Path,space:graineo_color::Space,opts:&develop::export::Options,develop:&dyn Fn(Part)->Result<develop::Rgb16,String>)->Result<Pending,String>{
 if !format.is_finished_image(){return Err("Dieses Exportformat gibt es nur für Sigma-X3F (hier JPEG, TIFF oder PNG)".into())}
 // very large finished images: in strips straight into the encoder (same pixels, a fraction of the memory)
 if let Some(plan)=crate::strip_export::plan(doc,s,format,space,crate::strip_export::FROM_PIXELS){
  let rows=|r|develop(Part::Rows(r));
  if let Format::Jpeg{quality}=format{
   let (w,h)=plan.size();
   let rgb=plan.rgb8(&rows)?;
   return Ok(jpeg_pending(rgb,w,h,quality,space));
  }
  plan.write(format,opts.tiff_compression,path,&rows)?;
  return Ok(Box::new(||Ok(Encoded::Written(None))));
 }
 let img=develop(Part::Whole)?;
 match format{
  // (the 16-bit image is dropped here: only its 8-bit pixels wait for the encoder)
  Format::Jpeg{quality}=>{
   let (w,h)=(img.width,img.height);
   let rgb=img.to_rgb8();
   drop(img);
   Ok(jpeg_pending(rgb,w,h,quality,space))
  }
  _=>{
   let (path,opts)=(path.to_path_buf(),opts.clone());
   Ok(Box::new(move||{
    develop::export::write_finished(&img,&path,format,space,&opts).map_err(|e|e.to_string())?;
    Ok(Encoded::Written(None))
   }))
  }
 }
}

/// Rows of the finished picture in `space`, only for photos and settings [`crate::strip_export::picture`] serves.
pub fn render_rows(doc:&RawDoc,s:&Settings,space:graineo_color::Space,rows:std::ops::Range<usize>)->Result<develop::Rgb16,String>{
 crate::film_profiles::check(s)?;
 crate::strip_export::picture(doc,s,space).ok_or("no rows of this picture")?.render_rows(doc,s,rows)
}

/// Encoding of a JPEG from its 8-bit pixels, as the whole-image and strip writers do ([`develop::export::jpeg_icc`],
/// [`develop::export::encode_jpeg_rgb8`]).
fn jpeg_pending(rgb:Vec<u8>,w:usize,h:usize,quality:u8,space:graineo_color::Space)->Pending{
 Box::new(move||{
  let (jw,jh)=develop::export::jpeg_dimensions(w,h).map_err(|e|e.to_string())?;
  let icc=develop::export::jpeg_icc(space).map_err(|e|e.to_string())?;
  let bytes=develop::export::encode_jpeg_rgb8(&rgb,quality,jw,jh,icc.as_deref()).map_err(|e|e.to_string())?;
  Ok(Encoded::Jpeg{bytes,sdr:gainmap::sdr_luminance_half(&rgb,w,h)})
 })
}

/// Scene-linear and DNG files exist for RAWs only.
fn raw_only(doc: &RawDoc) -> Result<(), String> {
    if doc.finished { Err("Gleitkomma- und lineare Formate gibt es nur für RAW-Fotos".into()) } else { Ok(()) }
}

/// The scene-linear picture of a RAW (also a merged photo, whose highlights above the reference white stay) for its
/// floating-point files: the developed image without tone curve or look, crop and rotation applied, unclipped, linear
/// sRGB primaries (as `develop::export::scene` for Sigma).
pub fn scene(doc: &RawDoc, s: &Settings) -> Result<develop::Linear, String> {
    crate::film_profiles::check(s)?;
    raw_only(doc)?;
    let eff = doc.effective_settings(s);
    let s = &*eff;
    let st = doc.full_stage(s)?;
    let (w, h) = (st.w, st.h);
    let params = crate::render::Params::new(doc, s);
    let mask = st.mask(doc.lum());
    let prepared = crate::render::prepare(doc, &st.px, w, h, mask, s, doc.haze_for(s, w, h, [0, 0, w, h]).as_ref(), doc.fill_for(s, w, h, [0, 0, w, h]).as_ref(), doc.toneq_for(s, w, h, [0, 0, w, h]).as_ref(), doc.fog_for(s, w, h, [0, 0, w, h]).as_ref(), crate::render::brake_active(s).then(|| st.brake_base().to_vec()));
    let px: &[[f32; 3]] = prepared.as_deref().unwrap_or(&st.px);
    let scene = crate::render::scene_linear(&params, px, w, h, mask);
    Ok(develop::geometry::apply_f32(scene, s, doc.orientation))
}

/// Writes the picture of [`scene`] as TIFF 32 bit or OpenEXR in the linear working space of `opts`.
pub fn write_scene(doc: &RawDoc, scene: develop::Linear, format: Format, path: &Path, opts: &develop::export::Options) -> Result<(), String> {
    let date = doc.info.exif.capture_date.as_deref().and_then(photo_meta::date::normalize_date);
    develop::export::write_scene(scene, format, path, opts, &doc.info.model, date).map_err(|e| e.to_string())
}

/// Linear DNG of a RAW (32-bit float with `opts.dng_float`): the camera values after the stage (noise reduction, lens
/// correction) without white balance, uncropped in sensor orientation, with the camera matrices and the as-shot neutral,
/// so other programs and graineo itself can develop it again. No developed picture.
pub fn export_dng(doc: &RawDoc, s: &Settings, path: &Path, opts: &develop::export::Options) -> Result<(), String> {
    crate::film_profiles::check(s)?;
    raw_only(doc)?;
    let eff = doc.effective_settings(s);
    export_camera_dng(doc, &eff, path, opts)
}

/// EXIF LightSource code of an illuminant temperature.
fn illuminant_code(kelvin: f32) -> u16 {
    const CODES: [(f32, u16); 5] = [(2856.0, 17), (4874.0, 18), (5003.0, 23), (5503.0, 20), (6504.0, 21)];
    CODES.iter().min_by(|a, b| (a.0 - kelvin).abs().total_cmp(&(b.0 - kelvin).abs())).map_or(21, |c| c.1)
}

/// Camera matrices of the decoder as the colour description of a DNG: up to two illuminants (warmest first), else
/// the single matrix of the file.
fn camera_color(info: &raw::Info) -> Option<develop::dng::CameraColor> {
    let flat = |m: &[[f32; 3]; 3]| -> [f64; 9] { std::array::from_fn(|i| m[i / 3][i % 3] as f64) };
    let mut cals: Vec<&raw::color::Calibration> = info.calibration.iter().collect();
    cals.sort_by(|a, b| a.kelvin.total_cmp(&b.kelvin));
    let mut matrices: Vec<([f64; 9], u16)> = Vec::new();
    if let (Some(first), Some(last)) = (cals.first(), cals.last()) {
        matrices.push((flat(&first.color), illuminant_code(first.kelvin)));
        if cals.len() > 1 && (last.kelvin - first.kelvin).abs() > 500.0 {
            matrices.push((flat(&last.color), illuminant_code(last.kelvin)));
        }
    } else if let Some((ill, m)) = &info.matrix {
        let code = match ill.to_ascii_uppercase().as_str() {
            "A" => 17,
            "D50" => 23,
            "D55" => 20,
            _ => 21,
        };
        matrices.push((flat(m), code));
    }
    let wb = info.wb.unwrap_or([1.0; 3]);
    let neutral = [1.0 / wb[0].max(1e-6) as f64, 1.0 / wb[1].max(1e-6) as f64, 1.0 / wb[2].max(1e-6) as f64];
    let most = neutral.into_iter().fold(0.0, f64::max);
    (!matrices.is_empty()).then(|| develop::dng::CameraColor { matrices, neutral: neutral.map(|v| v / most) })
}

fn export_camera_dng(doc: &RawDoc, s: &Settings, path: &Path, opts: &develop::export::Options) -> Result<(), String> {
    use rayon::prelude::*;
    let color = camera_color(&doc.info).ok_or("Dieses Foto hat keine Kameramatrix für ein DNG")?;
    let st = doc.full_stage(s)?;
    let (w, h) = (st.w, st.h);
    let wb = doc.info.wb.unwrap_or([1.0; 3]);
    let i = &doc.info;
    // the photo opens as bright as this one (what the file of the camera said of its exposure is not in the DNG)
    let ev = doc.base_ev - raw::development::BASE_EV - raw::development::fuji_compensation(&i.maker, &i.model, i.exif.iso, None);
    let green = color.neutral[1].log2();
    let baseline = |scaled: f64| raw::development::baseline_exposure_for(&i.maker, &i.model, ev + scaled as f32) as f64 + green;
    // the stage is white-balanced as shot: back to camera values, the balance is `neutral`. Several programs ignore the
    // black level of such a DNG and would give the shadows a cast: a merged photo, with hardly any noise around black,
    // does without
    let clean = doc.merged.is_some() && !opts.dng_float;
    let mut data = vec![0f32; w * h * 3];
    data.par_chunks_mut(3).zip(st.px.par_iter()).for_each(|(o, p)| {
        for c in 0..3 {
            let v = p[c] / wb[c].max(1e-6);
            o[c] = if v.is_finite() && !(clean && v < 0.0) { v } else { 0.0 };
        }
    });
    let mut shot = develop::dng::ShotInfo {
        model: i.model.clone(),
        maker: Some(i.maker.clone()).filter(|m| !m.trim().is_empty()),
        orientation: Some([1u16, 6, 3, 8][(doc.orientation % 4) as usize]),
        date: i.exif.capture_date.as_deref().and_then(photo_meta::date::normalize_date),
        exposure_time: i.exif.exposure_time.map(f64::from).filter(|v| *v > 0.0),
        f_number: i.exif.aperture.map(f64::from).filter(|v| *v > 0.0),
        iso: i.exif.iso.map(|v| v as f64).filter(|v| *v > 0.0),
        focal_length: i.exif.focal_length.map(f64::from).filter(|v| *v > 0.0),
        ..Default::default()
    };
    shot.lens_model = i.exif.lens.clone();
    let options = develop::dng::DngOptions { float: opts.dng_float, embed_original: None, identifying: false };
    let meta = develop::dng::DngMeta { shot: &shot, xmp: None, preview: None, options: &options };
    develop::dng::write_camera_dng(&data, w, h, &color, &baseline, format!("{} {}", i.maker.trim(), i.model.trim()).trim().to_string(), meta, path).map_err(|e| e.to_string())
}

/// The finished picture in `space`: developed, crop, rotation, border, output size and sharpening of `s` applied; for
/// files and prints.
pub fn render_color(doc:&RawDoc,s:&Settings,space:graineo_color::Space)->Result<develop::Rgb16,String>{
 use graineo_color::Space;
 crate::film_profiles::check(s)?;
 let finished=|img,space|develop::export::finish_output(develop::film::apply_border(img,&s.film),s,space).map_err(|e|e.to_string());
 // Film: print and border are defined in sRGB (paper white can be tinted). First compute the complete sRGB image with border,
 // then convert to the target space; otherwise a tinted border would get wrong colors.
 if space==Space::Srgb||doc.effective_settings(s).film.is_active(){
  let mut img=finished(doc.render_full_cropped(s)?,Space::Srgb)?;
  if space!=Space::Srgb{img.data=graineo_color::transcode_srgb16(&img.data,space)?}
  return Ok(img);
 }
 // Without film the border is neutral (paper/black); the profile does not change neutrals.
 finished(develop::geometry::apply(crate::color::render(doc,s,space)?,s,doc.orientation),space)
}

/// [`render_color`] from the preview stage (at most [`crate::PREVIEW_EDGE`] pixels long, what the fitted view shows)
/// instead of the full resolution: the same stages in the same order, for outputs that need only a small image of the
/// photo (print cells of a contact sheet). The caller decides whether that size is enough.
pub fn render_color_preview(doc:&RawDoc,s:&Settings,space:graineo_color::Space)->Result<develop::Rgb16,String>{
 crate::film_profiles::check(s)?;
 let film=doc.effective_settings(s).film.is_active();
 // the wide path of the preview; without one (film, see `render_color`) the sRGB rendering, converted at the end
 let wide=if film||space==graineo_color::Space::Srgb{None}else{crate::color::render_preview_encoded(doc,s)?};
 let img=match wide{
  Some(e)=>{
   let linear:Vec<f32>=e.rgb.iter().map(|&v|graineo_color::srgb_decode(v)).collect();
   let img=develop::Rgb16{width:e.width,height:e.height,data:graineo_color::encode_rgb16(&linear,space)?};
   let img=develop::geometry::apply(img,s,doc.orientation);
   develop::export::finish_output(develop::film::apply_border(img,&s.film),s,space).map_err(|e|e.to_string())?
  }
  None=>{
   let img=develop::geometry::apply(doc.render_preview(s),s,doc.orientation);
   let mut img=develop::export::finish_output(develop::film::apply_border(img,&s.film),s,graineo_color::Space::Srgb).map_err(|e|e.to_string())?;
   img.data=graineo_color::transcode_srgb16(&img.data,space)?;
   img
  }
 };
 Ok(img)
}

/// Shooting data of a non-Sigma RAW as the decoder reads it: written where the original's metadata
/// cannot be read by the system (without ImageIO) and as a fallback for fields ImageIO does not know.
/// Never the serial number.
pub fn shot(info: &raw::Info) -> photo_meta::export_meta::Shot {
    let e = &info.exif;
    let text = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    photo_meta::export_meta::Shot {
        make: text(&info.maker),
        model: text(&info.model),
        lens_make: e.lens_maker.as_deref().and_then(text),
        lens: e.lens.as_deref().and_then(text).or_else(|| e.lens_db.as_deref().and_then(text)),
        date: e.capture_date.as_deref().and_then(photo_meta::date::normalize_date),
        exposure_time: e.exposure_time.map(f64::from).filter(|v| *v > 0.0),
        f_number: e.aperture.map(|v| (v as f64 * 100.0).round() / 100.0).filter(|v| *v > 0.0),
        iso: e.iso.filter(|v| *v > 0),
        focal_length: e.focal_length.map(|v| (v as f64 * 100.0).round() / 100.0).filter(|v| *v > 0.0),
        ..Default::default()
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;

    /// A linear float DNG with values above 1 (the headroom of a merged photo) is read back by the RAW decoder with
    /// the same values, the as-shot neutral and the matrix.
    #[test]
    fn camera_dng_round_trip_keeps_headroom() {
        let (w, h) = (16usize, 8usize);
        let data: Vec<f32> = (0..w * h * 3).map(|i| 0.02 + (i % 48) as f32 * 0.07).collect();
        let peak = data.iter().copied().fold(0f32, f32::max);
        assert!(peak > 3.0);
        let color = develop::dng::CameraColor { matrices: vec![([0.9, 0.1, 0.0, 0.1, 0.8, 0.1, 0.0, 0.2, 0.7], 21)], neutral: [0.5, 1.0, 0.7] };
        let shot = develop::dng::ShotInfo { model: "Test Cam".into(), maker: Some("TestMaker".into()), orientation: Some(6), ..Default::default() };
        let options = develop::dng::DngOptions { float: true, embed_original: None, identifying: false };
        let meta = develop::dng::DngMeta { shot: &shot, xmp: None, preview: None, options: &options };
        let dir = sysdirs::temp_dir().join(format!("scene-dng-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.dng");
        develop::dng::write_camera_dng(&data, w, h, &color, &|ev| ev, "TestMaker Test Cam".into(), meta, &path).unwrap();
        let f = raw::RawFile::open(&path).unwrap();
        assert_eq!(f.info.sensor, raw::Sensor::Linear);
        assert_eq!((f.info.width, f.info.height), (w, h));
        let wb = f.info.wb.expect("as-shot white balance");
        assert!((wb[0] - 2.0).abs() < 0.01 && (wb[2] - 1.0 / 0.7).abs() < 0.01, "{wb:?}");
        let lin = f.linear().unwrap();
        let back = &lin.px;
        let worst = data.iter().zip(back.iter().flat_map(|p| p.iter())).map(|(a, b)| ((a - b) / a).abs()).fold(0f32, f32::max);
        assert!(worst < 1e-5, "worst relative deviation {worst}");
        sysdirs::vfs::remove_dir_all(&dir).ok();
    }

    /// What the format counts from the strongest channel comes back counted from green, in both depths, and with the
    /// maker's own offset only once. The tag holds all of it, for other programs; a DNG of an earlier version, without
    /// the mark, opens as it did.
    #[test]
    fn camera_dng_opens_as_bright_as_it_was() {
        use raw::development::{baseline_exposure_for, camera_ev_for};
        let dir = sysdirs::temp_dir().join(format!("scene-dng-ev-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.dng");
        let data: Vec<f32> = (0..16 * 8 * 3).map(|i| (i % 48) as f32 * 0.7).collect();
        for (maker, model) in [("SIGMA", "DP2 Merrill"), ("NIKON CORPORATION", "NIKON D850"), ("Canon", "EOS RP"), ("SONY", "DSC-RX100M3")] {
            for (neutral, float) in [([0.27, 0.6, 1.0], true), ([0.27, 0.6, 1.0], false), ([0.5, 1.0, 0.7], true), ([0.5, 1.0, 0.7], false)] {
                let wanted = camera_ev_for(maker, model, 0.0);
                let color = develop::dng::CameraColor { matrices: vec![([0.9, 0.1, 0.0, 0.1, 0.8, 0.1, 0.0, 0.2, 0.7], 21)], neutral };
                let baseline = |scaled: f64| baseline_exposure_for(maker, model, wanted + scaled as f32) as f64 + neutral[1].log2();
                let shot = develop::dng::ShotInfo { model: model.into(), maker: Some(maker.into()), ..Default::default() };
                let options = develop::dng::DngOptions { float, ..Default::default() };
                let meta = develop::dng::DngMeta { shot: &shot, xmp: None, preview: None, options: &options };
                develop::dng::write_camera_dng(&data, 16, 8, &color, &baseline, model.into(), meta, &path).unwrap();
                let f = raw::RawFile::open(&path).unwrap();
                let i = &f.info;
                let ev = camera_ev_for(&i.maker, &i.model, i.baseline_exposure) + i.baseline_exposure;
                let last = f.linear().unwrap().px[15][2];
                let got = ev + (last / data[47]).log2();
                assert!((got - wanted).abs() < 0.01, "{model}, float {float}, {neutral:?}: {got} EV, wanted {wanted}");
                // the same tag without the mark: the table comes on top
                let table = raw::development::camera_ev(maker, model);
                let mut old = sysdirs::vfs::read(&path).unwrap();
                let mark = raw::development::WHOLE_EXPOSURE;
                let at = old.windows(mark.len()).position(|w| w == mark).expect("marked");
                old[at] = b'x';
                sysdirs::vfs::write(&path, &old).unwrap();
                let i = raw::RawFile::open(&path).unwrap().info;
                let unmarked = camera_ev_for(&i.maker, &i.model, i.baseline_exposure) + i.baseline_exposure;
                assert!((unmarked - ev - table).abs() < 1e-3, "{model}: {unmarked} EV without the mark, {ev} with it");
            }
        }
        sysdirs::vfs::remove_dir_all(&dir).ok();
    }
}
