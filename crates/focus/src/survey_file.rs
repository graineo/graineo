//! A survey as a file: what makes another choice of frames quick after the program was started again or gave its memory
//! back. All values are kept exactly, so a plan from the file is the plan of the first pass. The camera data are not in
//! it: they come with the reference frame, which is read again.
//!
//! Header: magic, the identity the caller gave (which files, which version of the algorithm). Then parts, each deflated
//! on its own and with its length in front: whole numbers, single and double precision, one part per frame.

use crate::depth::Volume;
use crate::geometry::Breathing;
use crate::glare::Light;
use crate::movement::Coarse;
use crate::pictures::{Pictures, Size};
use crate::survey::{grids, Survey};
use crate::{Control, Error, Source};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use half::f16;
use merge_core::frames::Frame;
use rayon::prelude::*;
use std::io::{Read, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"GRNFOC02";
/// Whole numbers before the lists.
const FIXED: usize = 9;

fn deflate(raw: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(raw)?;
    z.finish()
}

/// Takes typed values from the front of a part; `None` when it is too short.
struct Part(Vec<u8>, usize);

impl Part {
    fn inflate(z: &[u8]) -> Option<Part> {
        let mut raw = Vec::new();
        ZlibDecoder::new(z).read_to_end(&mut raw).ok()?;
        Some(Part(raw, 0))
    }

    fn take<T: bytemuck::Pod>(&mut self, n: usize) -> Option<Vec<T>> {
        let end = self.1.checked_add(n.checked_mul(size_of::<T>())?)?;
        let v = bytemuck::pod_collect_to_vec(self.0.get(self.1..end)?);
        self.1 = end;
        Some(v)
    }
}

/// High bytes first, then the low ones: they compress better apart.
fn split(p: &[[f16; 3]]) -> impl Iterator<Item = u8> + '_ {
    let bits = || p.iter().flatten().map(|v| v.to_bits());
    bits().map(|b| (b >> 8) as u8).chain(bits().map(|b| b as u8))
}

fn join(b: &[u8]) -> Vec<[f16; 3]> {
    let (high, low) = b.split_at(b.len() / 2);
    high.chunks_exact(3).zip(low.chunks_exact(3)).map(|(h, l)| std::array::from_fn(|c| f16::from_bits((h[c] as u16) << 8 | l[c] as u16))).collect()
}

impl Survey {
    /// Write it to `path` (atomically). `id`: what [`Survey::read`] has to ask for to get it.
    pub fn write(&self, path: &Path, id: &[u8]) -> std::io::Result<()> {
        let size = self.pictures.as_ref().map(Pictures::size);
        let mut whole: Vec<u32> = [self.w, self.h, self.cell, self.frames(), self.reference, self.lost.len(), self.defects.len(), size.map_or(0, |s| s.by), size.map_or(0, |s| s.px)].map(|v| v as u32).to_vec();
        whole.extend(self.lost.iter().map(|i| *i as u32).chain(self.defects.iter().copied()));
        let mut single = vec![self.noise.0, self.noise.1];
        single.extend(self.wb.iter().chain(self.gain.iter().flatten()).chain(&self.share).chain(&self.level).chain(&self.loss).chain(&self.hot).chain(&self.glare));
        let double: Vec<f64> = self.motion.iter().flat_map(|m| m.a.into_iter().chain([m.k])).collect();
        merge_core::store::replace(path, |f| {
            for head in [&MAGIC[..], &(id.len() as u32).to_le_bytes(), id] {
                f.write_all(head)?;
            }
            let mut part = |raw: &[u8]| -> std::io::Result<()> {
                let z = deflate(raw)?;
                f.write_all(&(z.len() as u64).to_le_bytes())?;
                f.write_all(&z)
            };
            part(bytemuck::cast_slice(&whole))?;
            part(bytemuck::cast_slice(&single))?;
            part(bytemuck::cast_slice(&double))?;
            for i in 0..self.frames() {
                let mut raw = self.volume.slices[i].clone();
                raw.extend(self.light.slices[i].iter().chain(&self.light.blown[i]));
                self.coarse.slices[i].iter().for_each(|c| raw.extend_from_slice(bytemuck::cast_slice(c)));
                if let Some(p) = &self.pictures {
                    raw.extend(split(&p.frames[i]));
                }
                part(&raw)?;
            }
            Ok(())
        })
    }

    /// The survey of `source` in the file `path`; `Ok(None)`: there is none with this `id`, or it is damaged.
    pub fn read(path: &Path, id: &[u8], source: &dyn Source, ctl: &Control) -> Result<Option<Survey>, Error> {
        let Ok(file) = sysdirs::vfs::read(path) else { return Ok(None) };
        let head = [MAGIC, &(id.len() as u32).to_le_bytes()[..], id].concat();
        let Some(mut rest) = file.strip_prefix(&head[..]) else { return Ok(None) };
        let mut parts = Vec::new();
        while let Some((n, more)) = rest.split_first_chunk::<8>() {
            let Some((z, more)) = usize::try_from(u64::from_le_bytes(*n)).ok().and_then(|n| more.split_at_checked(n)) else { return Ok(None) };
            parts.push(z);
            rest = more;
        }
        ctl.check()?;
        let Some(reference) = parts.first().and_then(|p| Part::inflate(p)).and_then(|mut p| p.take::<u32>(FIXED)).map(|v| v[4] as usize).filter(|r| *r < source.len()) else { return Ok(None) };
        // (which end is near is asked anew: the files say it at once)
        let (survey, frame) = rayon::join(|| Survey::of_parts(&parts, crate::survey::near_last(source)), || source.load(reference));
        let frame = frame?;
        ctl.check()?;
        Ok(survey.map(|with| with(frame)).filter(|s| s.frames() == source.len()))
    }

    /// Reads the parts; the reference frame completes them.
    fn of_parts(parts: &[&[u8]], near_last: bool) -> Option<impl FnOnce(Frame) -> Survey + Send + use<>> {
        let [whole, single, double, frames @ ..] = parts else { return None };
        let (mut whole, mut single, mut double) = (Part::inflate(whole)?, Part::inflate(single)?, Part::inflate(double)?);
        let [w, h, cell, n, reference, lost, defects, by, px] = <[u32; FIXED]>::try_from(whole.take::<u32>(FIXED)?).ok()?.map(|v| v as usize);
        if frames.len() != n || cell == 0 || w == 0 || h == 0 || w.checked_mul(h)? > merge_core::store::MAX_PIXELS {
            return None;
        }
        let [(cw, ch), (lw, lh), (bw, bh)] = grids(w, h, cell);
        let size = (by > 0 && px >= by).then(|| Size { w: w / px, h: h / px, by, px });
        let (cells, lights, blocks, pixels) = (cw * ch, lw * lh, bw * bh, size.map_or(0, |s| s.w * s.h));
        type Slices = (Vec<u8>, Vec<u8>, Vec<u8>, [Vec<f32>; 3], Vec<[f16; 3]>);
        let slices: Vec<Slices> = frames
            .par_iter()
            .map(|z| {
                let mut p = Part::inflate(z)?;
                Some((p.take(cells)?, p.take(lights)?, p.take(lights)?, [p.take(blocks)?, p.take(blocks)?, p.take(blocks)?], join(&p.take::<u8>(pixels * 6)?)))
            })
            .collect::<Option<_>>()?;
        let (mut volume, mut light, mut coarse, mut pictures) = (Vec::new(), (Vec::new(), Vec::new()), Vec::new(), Vec::new());
        for (v, l, b, c, p) in slices {
            volume.push(v);
            light.0.push(l);
            light.1.push(b);
            coarse.push(c);
            pictures.push(std::sync::Arc::new(p));
        }
        let noise = single.take::<f32>(2)?;
        let wb = single.take::<[f32; 3]>(1)?[0];
        let lost = whole.take::<u32>(lost)?.into_iter().map(|i| i as usize).collect();
        let defects = whole.take(defects)?;
        let motion = double.take::<[f64; 7]>(n)?.into_iter().map(|[a @ .., k]| Breathing { a, k }).collect();
        let (gain, share, level, loss, hot, glare) = (single.take(n)?, single.take(n)?, single.take(n)?, single.take(n)?, single.take(cells)?, single.take(blocks)?);
        Some(move |frame: Frame| Survey {
            w,
            h,
            pattern: frame.pattern,
            planar: frame.planar.is_some(),
            info: frame.info,
            wb,
            noise: (noise[0], noise[1]),
            reference,
            defects,
            motion,
            gain,
            lost,
            cell,
            volume: Volume { w: cw, h: ch, slices: volume, near_last },
            hot,
            glare,
            light: Light { w: lw, h: lh, slices: light.0, blown: light.1 },
            coarse: Coarse { w: bw, h: bh, slices: coarse },
            share,
            level,
            loss,
            pictures: size.map(|size| Pictures { size, frames: pictures }),
            whole: Default::default(),
        })
    }
}
