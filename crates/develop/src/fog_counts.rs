//! The fog on Sigma's counts: the adapter between the output stage ([`crate::render_counts_impl`]) and [`crate::fog`].
//!
//! The stage sits right after the sharpening and before every regulator (dehaze, tone equalizer, Fill Light, the
//! tone table with the exposure). Sigma's counts are linear light in the output primaries and the exposure lies in
//! the tone table behind this point, so the fog light is given in count units: the median brightness of the counts,
//! not touched by the exposure. The tone regulators then act on the fogged picture – the fog is part of the scene.
//!
//! The field is made once from the whole picture and kept in the slot the picture carries ([`Linear::fog`]); a crop
//! or a downscaled preview of it shares the slot and renders with the field of the whole.
//! Sigma Classic (the chain's own output step) does not take the fog yet.

use std::sync::Arc;

use crate::fog::{FogField, FogPx, Input, Place, Space};
use crate::{Linear, Settings};

/// Luminance of the counts' primaries (Rec. 709 weights, as the other stages of the counts use)
const LUM: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The fog of one rendering: the field of the whole photo and the numbers of the sliders at the place of `counts`.
pub(crate) struct CountsFog {
    field: Arc<FogField>,
    px: FogPx,
}


/// Is `counts` the whole photo (the field may be made from it)?
fn is_whole(counts: &Linear, place: Place) -> bool {
    // a downscaled preview of the whole picture has a place that is fractional by less than a pixel
    let (w, h) = (counts.width as f32, counts.height as f32);
    place.offset == [0.0, 0.0] && (place.full[0] - w).abs() < 1.0 && (place.full[1] - h).abs() < 1.0
}

/// The field for `s` from the slot of `counts`; made from `counts` itself when it is the whole picture and the slot
/// holds none for this depth map. `None`: no fog (off, no slot, the depth map is not there, or a crop that has to
/// wait for the whole picture).
fn field_of(counts: &Linear, s: &Settings) -> Option<(Arc<FogField>, Place)> {
    if !crate::atmosphere::active(s) {
        return None;
    }
    let fog = counts.fog.as_ref()?;
    let depth = if s.atmosphere.depth { Some(masks::raster::resolve_depth(&s.atmosphere.depth_map)?) } else { None };
    let key = crate::atmosphere::field_key(s);
    let key = key.as_str();
    if let Some(f) = fog.slot.get(key) {
        return Some((f, fog.place));
    }
    if !is_whole(counts, fog.place) || counts.width == 0 || counts.height == 0 {
        return None;
    }
    let f = fog.slot.get_or_make(key, || FogField::build(Input { data: &counts.data, width: counts.width, height: counts.height, lum: LUM }, depth.as_deref(), crate::atmosphere::sky_mask(s).as_ref()));
    Some((f, fog.place))
}

impl CountsFog {
    /// The fog for rendering `counts` with `s`, `None` when nothing is to be done.
    pub(crate) fn of(counts: &Linear, s: &Settings) -> Option<CountsFog> {
        let (field, place) = field_of(counts, s)?;
        let px = FogPx::new(&s.atmosphere, &field, &Space::srgb(), place);
        Some(CountsFog { field, px })
    }

    /// Make the field from the whole picture now, so that crops rendered afterwards find it.
    pub(crate) fn ensure(counts: &Linear, s: &Settings) {
        let _ = field_of(counts, s);
    }

    /// The data for the card ([`crate::fog::pack`]).
    pub(crate) fn pack(&self) -> Vec<f32> {
        crate::fog::pack(&self.field, &self.px)
    }

    /// One pixel at `(x, y)` of the picture.
    #[inline]
    pub(crate) fn pixel(&self, p: [f32; 3], x: usize, y: usize) -> [f32; 3] {
        let l = (LUM[0] * p[0] + LUM[1] * p[1] + LUM[2] * p[2]).max(0.0);
        crate::fog::shade(p, l, x, y, &self.field, &self.px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atmosphere::Atmosphere;

    fn counts(w: usize, h: usize) -> Linear {
        let data = (0..w * h * 3).map(|i| 0.05 + 0.4 * (((i / 3) * 37 % 101) as f32 / 101.0)).collect();
        Linear { mono: false, haze: None, toneq: None, fog: Some(crate::fog::FogRef::whole(w, h)), highlights: None, width: w, height: h, data, detail: None }
    }

    fn settings() -> Settings {
        Settings { atmosphere: Atmosphere { amount: 0.8, depth: false, ..Atmosphere::default() }, ..Settings::default() }
    }

    #[test]
    fn a_crop_renders_with_the_field_of_the_whole_picture() {
        crate::experimental::with(&[crate::atmosphere::EXPERIMENT], a_crop_renders_with_the_field_of_the_whole_picture_on)
    }

    fn a_crop_renders_with_the_field_of_the_whole_picture_on() {
        let whole = counts(80, 60);
        let s = settings();
        let f = CountsFog::of(&whole, &s).expect("the whole picture makes its field");
        let crop = whole.crop(20, 10, 30, 25);
        let g = CountsFog::of(&crop, &s).expect("a crop finds it in the slot");
        for (x, y) in [(0usize, 0usize), (7, 3), (29, 24)] {
            let p = crop.pixel(x, y);
            assert_eq!(g.pixel(p, x, y).map(f32::to_bits), f.pixel(p, x + 20, y + 10).map(f32::to_bits));
        }
        // a downscaled preview shares the slot as well
        let small = whole.downsample(2);
        assert!(CountsFog::of(&small, &s).is_some());
    }

    #[test]
    fn a_crop_alone_makes_no_field() {
        crate::experimental::with(&[crate::atmosphere::EXPERIMENT], a_crop_alone_makes_no_field_on)
    }

    fn a_crop_alone_makes_no_field_on() {
        let whole = counts(80, 60);
        let crop = whole.crop(20, 10, 30, 25);
        assert!(CountsFog::of(&crop, &settings()).is_none(), "the crop waits for the whole picture");
        CountsFog::ensure(&whole, &settings());
        assert!(CountsFog::of(&crop, &settings()).is_some());
    }

    #[test]
    fn off_is_nothing() {
        assert!(CountsFog::of(&counts(8, 8), &Settings::default()).is_none());
    }
}
