//! Wide-gamut export boundary. Standard sRGB calls the unchanged production renderer.
use graineo_color::{self as color, Space};
use develop::{Rgb16,Settings,look::Geo};
use pools::compute_path::{on_processor,Cause};
use rayon::prelude::*;
use crate::RawDoc;

pub fn render(doc:&RawDoc,s:&Settings,space:Space)->Result<Rgb16,String>{
 if space==Space::Srgb{return doc.render_full(s)}
 crate::film_profiles::check(s)?;
 let eff=doc.effective_settings(s);let s=&*eff;
 // The film's profile/scan output is an sRGB-defined rendering. Convert its actual colors;
 // do not mislabel its pixels or change spectral/film equations for an export setting.
 if s.film.is_active(){let mut img=doc.render_full(s)?;img.data=color::transcode_srgb16(&img.data,space)?;return Ok(img)}
 let st=doc.full_stage(s)?;let (w,h)=(st.w,st.h);
 // (the wide-gamut view of the same settings has a card path, `render_full_encoded`; the files do not use it)
 let step=on_processor(pools::Stage::RawFusion,Some(Cause::Planned("file in a wide colour space")));
 let params=crate::render::Params::new(doc,s);let mask=st.mask(doc.lum());
 // dehaze / noise brake as in the sRGB path
 let prepared=crate::render::prepare(doc,&st.px,w,h,mask,s,doc.haze_for(s,w,h,[0,0,w,h]).as_ref(),doc.fill_for(s,w,h,[0,0,w,h]).as_ref(),doc.toneq_for(s,w,h,[0,0,w,h]).as_ref(),doc.fog_for(s,w,h,[0,0,w,h]).as_ref(),crate::render::brake_active(s).then(||st.brake_base().to_vec()));
 let px:&[[f32;3]]=prepared.as_deref().unwrap_or(&st.px);
 let mut data=vec![0f32;w*h*3];
 data.par_chunks_mut(3).enumerate().for_each(|(i,p)|p.copy_from_slice(&params.pixel_extended(px[i],mask[i])));
 let geo=Geo{full_w:doc.full_size[0],full_h:doc.full_size[1],off_x:0,off_y:0,scale:doc.full_size[0] as f32/w as f32,camera:doc.orientation,detail:doc.detail_for(s,Some((w,h)))};
 false_colors(doc,&mut data,w,h,s,geo);
 legacy_texture(&mut data,w,h,s,geo.scale);
 drop(step);
 develop::look::wide::apply(&mut data,w,h,s,geo)?;
 let linear:Vec<f32>=data.par_iter().map(|&v|color::srgb_decode(v)).collect();
 Ok(Rgb16{width:w,height:h,data:color::encode_rgb16(&linear,space)?})
}
/// The texture of process 1 on extended values (as `render::structure` on the 16-bit image); later processes have it
/// in the look stage.
fn legacy_texture(data:&mut[f32],w:usize,h:usize,s:&Settings,scale:f32){
 if s.raw.texture!=0.0&&!develop::process::modern(s){texture(data,w,h,s.raw.texture,scale)}
}

/// The X-Trans false colours on the wide output computed on the processor (the card does them inside the output job),
/// before the texture and the look as in the 16-bit path.
fn false_colors(doc:&RawDoc,data:&mut[f32],w:usize,h:usize,s:&Settings,geo:Geo){
 if let Some(strength)=doc.false_color_strength(s,crate::render::full_resolution(geo)){crate::false_color::suppress_wide_cpu(data,w,h,strength)}
}

/// May the wide output stage run on the card? `GRAINEO_RAW_WIDE_CARD=0`: on the processor as before 1.9 (comparisons).
fn wide_on_card()->bool{std::env::var("GRAINEO_RAW_WIDE_CARD").as_deref()!=Ok("0")}

/// May the wide output stay on the card for the look chain? Not with the texture of process 1 (processor);
/// `GRAINEO_RAW_LOOK_CARD=0`: always read back (comparisons).
fn wide_keep(s:&Settings)->bool{
 !(s.raw.texture!=0.0&&!develop::process::modern(s))&&std::env::var("GRAINEO_RAW_LOOK_CARD").as_deref()!=Ok("0")
}

/// The wide output of the GPU stage (`w` × `h`, effective settings `s`) through the wide look stage: from the card into
/// the chain when it stayed there, else the texture and the look on the processor. `Ok(None)`: nothing usable came
/// from the card – the caller computes on the processor.
fn finish_wide(s:&Settings,developed:crate::gpu::Developed,w:usize,h:usize,geo:Geo)->Result<Option<Vec<f32>>,String>{
 match developed{
  crate::gpu::Developed::Card(image)=>Ok(develop::look::wide::apply_on_card(&image,s,geo)),
  crate::gpu::Developed::Wide(mut data)=>{legacy_texture(&mut data,w,h,s,geo.scale);develop::look::wide::apply(&mut data,w,h,s,geo)?;Ok(Some(data))}
  _=>Ok(None),
 }
}

fn texture(data:&mut[f32],w:usize,h:usize,amount:f32,scale:f32){
 if w<8||h<8{return}
 let l:Vec<f32>=data.par_chunks(3).map(|p|0.2126*p[0]+0.7152*p[1]+0.0722*p[2]).collect();
 let r=((2.5/scale.max(1.)).round() as usize).max(1);
 let b=crate::render::box_blur(&crate::render::box_blur(&l,w,h,r),w,h,r);
 let k=amount.clamp(-1.,1.)*if amount>0.{1.2}else{0.8};
 data.par_chunks_mut(3).enumerate().for_each(|(i,p)|{if l[i]>1e-5{let d=(l[i]-b[i]).clamp(-0.08,0.08);let f=((l[i]+k*d).max(0.)/l[i]).clamp(0.,3.);for v in p{*v*=f;}}});
}

/// Image for display on a wide-gamut screen: linear RGB values in the space `space` without
/// clipping (colors outside the space remain as values below 0 or above 1), in sensor orientation.
pub struct Wide{pub width:usize,pub height:usize,pub rgb:Vec<f32>}

/// Convert encoded, extended sRGB values (as delivered by the look stage) to linear values of `space`.
fn wide_from_encoded(data:Vec<f32>,w:usize,h:usize,space:Space)->Result<Wide,String>{
 let linear:Vec<f32>=data.par_iter().map(|&v|color::srgb_decode(v)).collect();
 Ok(Wide{width:w,height:h,rgb:color::convert_linear(&linear,Space::Srgb,space)?})
}

/// The preview (like [`RawDoc::render_preview`]) with preserved gamut. `None`: there is no
/// wide path for it (film simulation: it is fixed to sRGB) – then the sRGB display remains.
pub fn render_preview_wide(doc:&RawDoc,s:&Settings,space:Space)->Result<Option<Wide>,String>{
 match render_preview_encoded(doc,s)?{Some(e)=>wide_from_encoded(e.rgb,e.width,e.height,space).map(Some),None=>Ok(None)}
}

/// Like [`render_preview_wide`], but the values stay extended sRGB-encoded (as the look stage delivers them:
/// sRGB transfer, mirrored below 0) – for the display, which shows exactly these values.
pub fn render_preview_encoded(doc:&RawDoc,s:&Settings)->Result<Option<Wide>,String>{
 // the tone equalizer mask is shown on the sRGB path
 if s.film.is_active()||s.tone_eq_mask{return Ok(None)}
 let eff=doc.effective_settings(s);let s=&*eff;
 // noise brake only at full resolution (see RawDoc::render_stage)
 let nb;let s=if crate::render::brake_active(s){nb=Settings{noise_brake:develop::NoiseBrake::Off,..s.clone()};&nb}else{s};
 let st=doc.preview_stage(s);let (w,h)=(st.w,st.h);
 let geo=Geo{full_w:doc.full_size[0],full_h:doc.full_size[1],off_x:0,off_y:0,scale:doc.full_size[0] as f32/w as f32,camera:doc.orientation,detail:doc.detail_for(s,Some((w,h)))};
 // output stage on the card, its result into the wide look chain there (the processor below is the reference)
 if let Some(d)=wide_on_card().then(||doc.stage_developed(&st,s,crate::gpu::OutKind::Wide,wide_keep(s))).flatten(){
  if let Some(rgb)=finish_wide(s,d,w,h,geo)?{return Ok(Some(Wide{width:w,height:h,rgb}))}
 }
 Ok(Some(Wide{width:w,height:h,rgb:stage_wide_cpu(doc,&st,s,geo)?}))
}

/// The wide output and look of a whole stage on the processor (reference and fallback of the card): dehaze, noise
/// brake, tone equalizer as in the sRGB path, `Params::pixel_extended`, texture of process 1, wide look stage.
fn stage_wide_cpu(doc:&RawDoc,st:&crate::doc::Stage,s:&Settings,geo:Geo)->Result<Vec<f32>,String>{
 let (w,h)=(st.w,st.h);
 let step=on_processor(pools::Stage::RawFusion,None);
 let params=crate::render::Params::new(doc,s);let mask=st.mask(doc.lum());
 let prepared=crate::render::prepare(doc,&st.px,w,h,mask,s,doc.haze_for(s,w,h,[0,0,w,h]).as_ref(),doc.fill_for(s,w,h,[0,0,w,h]).as_ref(),doc.toneq_for(s,w,h,[0,0,w,h]).as_ref(),doc.fog_for(s,w,h,[0,0,w,h]).as_ref(),crate::render::brake_active(s).then(||st.brake_base().to_vec()));
 let px:&[[f32;3]]=prepared.as_deref().unwrap_or(&st.px);
 let mut data=vec![0f32;w*h*3];
 data.par_chunks_mut(3).enumerate().for_each(|(i,p)|p.copy_from_slice(&params.pixel_extended(px[i],mask[i])));
 false_colors(doc,&mut data,w,h,s,geo);
 legacy_texture(&mut data,w,h,s,geo.scale);
 drop(step);
 develop::look::wide::apply(&mut data,w,h,s,geo)?;
 Ok(data)
}

/// Full-resolution crop (like [`RawDoc::render_region`], x, y, w, h in image pixels) with preserved gamut.
/// `None`: no wide path (film, local adjustments).
pub fn render_region_wide(doc:&RawDoc,s:&Settings,region:[usize;4],space:Space)->Result<Option<Wide>,String>{
 match render_region_encoded(doc,s,region)?{Some(e)=>wide_from_encoded(e.rgb,e.width,e.height,space).map(Some),None=>Ok(None)}
}

/// Like [`render_region_wide`], values extended sRGB-encoded (see [`render_preview_encoded`]).
pub fn render_region_encoded(doc:&RawDoc,s:&Settings,region:[usize;4])->Result<Option<Wide>,String>{
 render_region_encoded_in(doc,s,region,None)
}

/// [`render_region_encoded`] where the view's planner asked only for a part of the detail stage (`part`, see
/// `RawDoc::render_region_in`).
pub fn render_region_encoded_in(doc:&RawDoc,s:&Settings,region:[usize;4],part:Option<[usize;4]>)->Result<Option<Wide>,String>{
 if s.film.is_active()||s.tone_eq_mask||develop::local::active(s){return Ok(None)}
 let s0=s;
 let eff=doc.effective_settings(s);let s=&*eff;
 // a part of the detail stage computed on its own (weak computers zoomed in)
 if let Some((st,origin))=doc.region_part(s0,region,part)?{return encoded_from(doc,&st,origin,s,region).map(Some)}
 // the detail stage of this state is on the card: output stage of the crop and wide look chain there
 let on_card=||->Result<Option<Wide>,String>{
  if let Some(c)=wide_on_card().then(||doc.region_developed(s0,s,region,crate::gpu::OutKind::Wide,wide_keep(s))).flatten(){
   let [_,_,ew,eh]=c.ext;
   if let Some(data)=finish_wide(s,c.developed,ew,eh,c.geo)?{return Ok(Some(cut(&data,ew,c.ext,c.inner)))}
  }
  Ok(None)
 };
 if let Some(w)=on_card()?{return Ok(Some(w))}
 // first crop of this detail state: computing the stage leaves it on the card (`gpu::detail_resident`), so the
 // crop's output stage runs there as for every later crop (X-Trans false colours included) instead of here
 let st=doc.full_stage(s0)?;
 if let Some(w)=on_card()?{return Ok(Some(w))}
 encoded_from(doc,&st,[0,0],s,region).map(Some)
}

/// The wide-gamut crop on the processor from a detail stage `st` whose first pixel is at `origin` of the whole stage
/// (a part: its brightness map from the preview, its noise brake from its own pixels, `RawDoc::region_input`).
fn encoded_from(doc:&RawDoc,st:&crate::doc::Stage,origin:[usize;2],s:&Settings,region:[usize;4])->Result<Wide,String>{
 let whole=origin==[0,0]&&[st.w,st.h]==doc.full_size;
 let full=if whole{[st.w,st.h]}else{doc.full_size};
 let (ox,oy)=(origin[0],origin[1]);
 // margin for the legacy texture, plus the reach of every look stage with a neighbourhood (`develop::region::margin`)
 let ([x,y,w,h],[ex,ey,ew,eh])=RawDoc::region_extent(s,full,region);
 let step=on_processor(pools::Stage::RawFusion,(!whole).then_some(Cause::Planned("part of the detail stage")));
 let params=crate::render::Params::new(doc,s);
 // crop with margin (a part: its whole-image companions from the preview, `RawDoc::region_input`), then dehaze /
 // noise brake as in the sRGB path (cropped dehaze analysis)
 let (cpx,cmk)=doc.region_input(st,origin,s,[ex,ey,ew,eh]);
 let haze=doc.haze_for(s,full[0],full[1],[ex,ey,ew,eh]);
 let fill=doc.fill_for(s,full[0],full[1],[ex,ey,ew,eh]);
 let toneq=doc.toneq_for(s,full[0],full[1],[ex,ey,ew,eh]);let fog=doc.fog_for(s,full[0],full[1],[ex,ey,ew,eh]);let prepared=crate::render::prepare(doc,&cpx,ew,eh,&cmk,s,haze.as_ref(),fill.as_ref(),toneq.as_ref(),fog.as_ref(),crate::render::brake_active(s).then(||st.brake_base_crop(ex-ox,ey-oy,ew,eh)));
 let cpx:&[[f32;3]]=prepared.as_deref().unwrap_or(&cpx);
 let mut data=vec![0f32;ew*eh*3];
 data.par_chunks_mut(ew*3).enumerate().for_each(|(yy,row)|{
  for (xx,o) in row.chunks_exact_mut(3).enumerate(){let i=yy*ew+xx;o.copy_from_slice(&params.pixel_extended(cpx[i],cmk[i]))}
 });
 let geo=Geo{full_w:full[0],full_h:full[1],off_x:ex,off_y:ey,scale:1.0,camera:doc.orientation,detail:doc.detail_for(s,None)};
 false_colors(doc,&mut data,ew,eh,s,geo);
 legacy_texture(&mut data,ew,eh,s,geo.scale);
 drop(step);
 develop::look::wide::apply(&mut data,ew,eh,s,geo)?;
 Ok(cut(&data,ew,[ex,ey,ew,eh],[x,y,w,h]))
}

/// The crop `inner` out of the computed rectangle `ext` (row length `ew`).
fn cut(data:&[f32],ew:usize,ext:[usize;4],inner:[usize;4])->Wide{
 let ([ex,ey,..],[x,y,w,h])=(ext,inner);
 let mut out_px=Vec::with_capacity(w*h*3);
 for yy in y-ey..y-ey+h{out_px.extend_from_slice(&data[(yy*ew+(x-ex))*3..(yy*ew+(x-ex)+w)*3])}
 Wide{width:w,height:h,rgb:out_px}
}

/// The whole image at full resolution with preserved gamut (as [`render`] computes it for a wide-gamut export),
/// values extended sRGB-encoded (see [`render_preview_encoded`]). `None` for the film simulation.
pub fn render_full_encoded(doc:&RawDoc,s:&Settings)->Result<Option<Wide>,String>{
 crate::film_profiles::check(s)?;
 if s.film.is_active(){return Ok(None)}
 let s0=s;
 let eff=doc.effective_settings(s);let s=&*eff;
 let geo=|w:usize,h:usize|Geo{full_w:doc.full_size[0],full_h:doc.full_size[1],off_x:0,off_y:0,scale:doc.full_size[0] as f32/w as f32,camera:doc.orientation,detail:doc.detail_for(s,Some((w,h)))};
 // output stage on the card (from the detail stage kept there, or in one job from the mosaic), into the wide look
 // chain there; with the stage computed on the processor only, its output stage on the card
 if let Some((d,w,h))=if wide_on_card(){doc.full_developed(s0,s,crate::gpu::OutKind::Wide,wide_keep(s))?}else{None}{
  if let Some(rgb)=finish_wide(s,d,w,h,geo(w,h))?{return Ok(Some(Wide{width:w,height:h,rgb}))}
 }
 let st=doc.full_stage(s0)?;let (w,h)=(st.w,st.h);
 if let Some(d)=wide_on_card().then(||doc.stage_developed(&st,s,crate::gpu::OutKind::Wide,wide_keep(s))).flatten(){
  if let Some(rgb)=finish_wide(s,d,w,h,geo(w,h))?{return Ok(Some(Wide{width:w,height:h,rgb}))}
 }
 Ok(Some(Wide{width:w,height:h,rgb:stage_wide_cpu(doc,&st,s,geo(w,h))?}))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
 use super::*;

 /// A black & white camera look (here Fujifilm Monochrom + Ye-Filter) gives R = G = B on the display path
 /// (extended sRGB) as in the export – also for saturated and overexposed colors, which leave the sRGB cube.
 #[test]
 fn monochrome_look_is_gray_on_display_and_export(){
  let dir=sysdirs::temp_dir().join(format!("graineo-mono-look-{}",sysdirs::process::id()));
  sysdirs::vfs::create_dir_all(&dir).unwrap();
  let path=dir.join("farben.tif");
  // stripes of saturated colors and a gray ramp
  let colors:[[u16;3];8]=[[0,65535,65535],[0,20000,65535],[65535,0,0],[0,65535,0],[65535,0,65535],[65535,65535,0],[5000,40000,52000],[65535,65535,65535]];
  let (w,h)=(64usize,48usize);
  let mut data=Vec::with_capacity(w*h*3);
  for y in 0..h{for x in 0..w{let c=colors[x*8/w];let k=(y as u32*65535/(h as u32-1)) as u16;data.extend(c.map(|v|((v as u32*k as u32)/65535) as u16));}}
  develop::export::write_tiff16(&Rgb16{width:w,height:h,data},&path).unwrap();
  let doc=RawDoc::open(&path,&||true).unwrap().unwrap();
  for (exposure,saturation) in [(0.0,0.0),(2.0,0.0),(1.0,0.8)]{
   let mut s=Settings::default();
   s.raw.look="x100/monochrome-ye".into();
   s.exposure=exposure;s.saturation=saturation;
   let e=render_preview_encoded(&doc,&s).unwrap().expect("display path");
   let spread=e.rgb.chunks_exact(3).map(|p|p[0].max(p[1]).max(p[2])-p[0].min(p[1]).min(p[2])).fold(0f32,f32::max);
   assert!(spread<2e-3,"display: R, G, B differ by up to {spread} (exposure {exposure}, saturation {saturation})");
   let x=doc.render_preview(&s);
   let spread=x.data.chunks_exact(3).map(|p|p[0].max(p[1]).max(p[2])-p[0].min(p[1]).min(p[2])).max().unwrap();
   assert!(spread<=1,"export: R, G, B differ by up to {spread} (exposure {exposure}, saturation {saturation})");
   // the colors really leave the sRGB cube without the look
   if exposure>1.5{s.raw.look="neutral".into();let n=render_preview_encoded(&doc,&s).unwrap().unwrap();assert!(n.rgb.iter().any(|v|*v>1.0||*v<0.0),"test colors stay inside sRGB");}
  }
  let _=sysdirs::vfs::remove_dir_all(&dir);
 }
}
