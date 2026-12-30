//! What a slider shows while it is dragged with ⌥ held (1.9.2, display only, never stored): where it acts, as in
//! common photo apps. One state for all such sliders ([`crate::Settings::reveal`], set by the app while the button is
//! down, `Off` on release).
//!
//! Three kinds of pictures:
//! - **in the output stage** ([`of_return`]): what "Lichter zurückholen" brings back ([`crate::highlight_return::view`]). It
//!   needs the counts before the tone curve, on the card and on the processor; film and look stage are left out.
//! - **in the look stage** ([`Reveal::in_look`]): a grey picture of an intermediate step that only exists inside the
//!   pipeline – the edge mask and the noise threshold of the sharpening ([`crate::detail_sharpen::reveal`]), the
//!   glow's threshold and reach ([`crate::glow`]). The look stage stops after that step and shows it as it is.
//! - **on the display** ([`Reveal::on_display`]): a function of the finished 8-bit picture ([`display_rgb8`]) – the
//!   clipped highlights on black, the crushed shadows on white, the picture in luminance. The pipeline computes as
//!   always (also on the graphics card); the app maps the pixels of the textures only, so histogram and scopes keep
//!   the real picture.
//!
//! The value is part of the settings (`serde(skip)`): a change computes the photo anew, crops and the zoomed view
//! carry it along, and no stored state (sidecars, history, previews of the grid) ever sees it.

/// The picture shown instead of the photo while a slider is dragged with ⌥.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Reveal {
    #[default]
    Off,
    /// Exposure, highlights, whites: only the clipped pixels, in the colour of their clipped channels, on black
    HighlightClip,
    /// Shadows, blacks: only the crushed pixels, in the colour of the channels that are not crushed, on white
    ShadowClip,
    /// Sharpening amount and radius: the photo in luminance (the sharpening without colour)
    Luminance,
    /// Sharpening "Maskieren": the edge mask in grey, white = sharpened
    SharpenMask,
    /// Sharpening "Rauschschwelle": white where the detail lies above the threshold (is sharpened), black in the noise
    NoiseThreshold,
    /// Glow "Schwelle": how strongly each pixel counts as bright
    GlowThreshold,
    /// Glow "Größe": how far the glow spreads
    GlowSize,
    /// "Lichter zurückholen": what is still white, brought back or clipped, on the dark grey photo. `film`: the photo has a
    /// film, whose end is the white to look at (set by [`crate::Settings::effective`], which takes the film away)
    HighlightReturn { film: bool },
}

impl Reveal {
    pub fn is_off(self) -> bool {
        self == Reveal::Off
    }

    /// A grey picture of a step inside the look stage (the stage stops after it).
    pub fn in_look(self) -> bool {
        matches!(self, Reveal::SharpenMask | Reveal::NoiseThreshold | Reveal::GlowThreshold | Reveal::GlowSize)
    }

    /// A mapping of the finished picture's pixels ([`display_rgb8`]).
    pub fn on_display(self) -> bool {
        matches!(self, Reveal::HighlightClip | Reveal::ShadowClip | Reveal::Luminance)
    }

    /// One of the sharpening's pictures in the look stage.
    pub fn of_sharpening(self) -> bool {
        matches!(self, Reveal::SharpenMask | Reveal::NoiseThreshold)
    }

    /// One of the glow's pictures.
    pub fn of_glow(self) -> bool {
        matches!(self, Reveal::GlowThreshold | Reveal::GlowSize)
    }
}

/// The picture in effect for `s`: `Off` where the step it shows does not act (the glow off or under a film, another
/// view than the developed photo, the tone equalizer's mask shown).
pub fn effective(s: &crate::Settings) -> Reveal {
    let r = s.reveal;
    if r.is_off() || s.view != crate::View::Developed || s.tone_eq_mask {
        return Reveal::Off;
    }
    if r.of_glow() && !crate::glow::active(s) {
        return Reveal::Off;
    }
    r
}

/// Does the look stage show a grey picture of one of its steps for `s` (and skip the card chain and everything after)?
pub fn in_look(s: &crate::Settings) -> bool {
    effective(s).in_look()
}

/// Is the picture of "Lichter zurückholen" shown for `s`?
pub fn of_return(s: &crate::Settings) -> bool {
    matches!(effective(s), Reveal::HighlightReturn { .. })
}

/// Is a picture of the output stage shown for `s`, which the look stage passes on as it is (this one or the tone
/// equalizer's mask)?
pub fn past_look(s: &crate::Settings) -> bool {
    s.tone_eq_mask || of_return(s)
}

/// Does `s` look at a photo of another kind than the finished one (histogram and scopes keep the last finished one)?
pub fn replaces_photo(s: &crate::Settings) -> bool {
    in_look(s) || of_return(s)
}

/// The settings with the film [`crate::Settings::effective`] took away for the picture of "Lichter zurückholen": what the
/// film is exposed with decides there.
pub fn with_its_film(s: &crate::Settings) -> std::borrow::Cow<'_, crate::Settings> {
    if s.reveal != (Reveal::HighlightReturn { film: true }) || s.film.active {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut own = s.clone();
    own.film.active = true;
    std::borrow::Cow::Owned(own)
}

/// Does the look stage stop after the sharpening (its mask or threshold shown)?
pub fn after_sharpening(s: &crate::Settings) -> bool {
    effective(s).of_sharpening()
}

/// Does the look stage stop after the glow (its threshold or reach shown)?
pub fn after_glow(s: &crate::Settings) -> bool {
    effective(s).of_glow()
}

/// Highest 8-bit value that counts as crushed, lowest that counts as clipped (as the clipping warning, J).
const CRUSHED: u8 = 1;
const CLIPPED: u8 = 254;

/// The display picture `r` (in effect, [`effective`]) of a finished 8-bit RGB picture (interleaved), when it is one
/// shown on the display ([`Reveal::on_display`]); `None` otherwise (the picture as it is).
pub fn display_rgb8(r: Reveal, rgb: &[u8]) -> Option<Vec<u8>> {
    if !r.on_display() {
        return None;
    }
    let mut out = rgb.to_vec();
    map_rgb8(r, &mut out);
    Some(out)
}

/// [`display_rgb8`] in place, for the picture in effect for `s`.
pub fn display_rgb8_in_place(s: &crate::Settings, rgb: &mut [u8]) {
    let r = effective(s);
    if r.on_display() {
        map_rgb8(r, rgb);
    }
}

fn map_rgb8(r: Reveal, rgb: &mut [u8]) {
    use rayon::prelude::*;
    rgb.par_chunks_mut(3).for_each(|p| match r {
        // a clipped channel lights up in its colour: red, yellow (red and green), white (all three) …
        Reveal::HighlightClip => p.iter_mut().for_each(|v| *v = if *v >= CLIPPED { 255 } else { 0 }),
        // a crushed channel goes dark: blue crushed leaves yellow, all three black
        Reveal::ShadowClip => p.iter_mut().for_each(|v| *v = if *v <= CRUSHED { 0 } else { 255 }),
        Reveal::Luminance => {
            let y = (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])).round().clamp(0.0, 255.0) as u8;
            p.fill(y);
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    fn with(r: Reveal) -> Settings {
        Settings { reveal: r, ..Settings::default() }
    }

    #[test]
    fn kinds_split_into_look_and_display() {
        for r in [Reveal::HighlightClip, Reveal::ShadowClip, Reveal::Luminance, Reveal::SharpenMask, Reveal::NoiseThreshold, Reveal::GlowThreshold, Reveal::GlowSize] {
            assert!(r.in_look() != r.on_display(), "{r:?}");
            assert!(!r.is_off());
        }
        assert!(!Reveal::Off.in_look() && !Reveal::Off.on_display());
    }

    #[test]
    fn clipped_highlights_light_up_in_their_channels() {
        let rgb = [255, 255, 255, 255, 100, 10, 255, 254, 3, 200, 200, 200];
        let out = display_rgb8(effective(&with(Reveal::HighlightClip)), &rgb).unwrap();
        assert_eq!(out, [255, 255, 255, 255, 0, 0, 255, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn crushed_shadows_go_dark_on_white() {
        let rgb = [0, 0, 0, 40, 30, 0, 128, 128, 128];
        let out = display_rgb8(effective(&with(Reveal::ShadowClip)), &rgb).unwrap();
        assert_eq!(out, [0, 0, 0, 255, 255, 0, 255, 255, 255]);
    }

    #[test]
    fn luminance_is_grey() {
        let out = display_rgb8(effective(&with(Reveal::Luminance)), &[255, 0, 0, 10, 200, 30]).unwrap();
        assert!(out.chunks(3).all(|p| p[0] == p[1] && p[1] == p[2]));
        assert_eq!(out[0], 54);
    }

    #[test]
    fn nothing_without_a_display_picture_or_in_another_view() {
        assert!(display_rgb8(effective(&Settings::default()), &[1, 2, 3]).is_none());
        assert!(display_rgb8(effective(&with(Reveal::SharpenMask)), &[1, 2, 3]).is_none());
        let s = Settings { view: crate::View::RawComposite, ..with(Reveal::HighlightClip) };
        assert!(display_rgb8(effective(&s), &[255, 255, 255]).is_none());
        let s = Settings { tone_eq_mask: true, ..with(Reveal::ShadowClip) };
        assert!(effective(&s).is_off());
    }

    /// The glow's pictures only while the glow acts; the sharpening's pictures also at amount 0 (they show where it
    /// would act).
    #[test]
    fn glow_pictures_need_the_glow() {
        assert!(!in_look(&with(Reveal::GlowSize)));
        let mut s = with(Reveal::GlowSize);
        s.glow.amount = 0.5;
        assert!(in_look(&s) && after_glow(&s) && !after_sharpening(&s));
        s.film.active = true;
        assert_eq!(in_look(&s), !s.film.is_active());
        assert!(after_sharpening(&with(Reveal::SharpenMask)));
        assert!(after_sharpening(&with(Reveal::NoiseThreshold)));
    }

    /// The film gives way to the picture, and its exposure comes back for the computation; also when done twice.
    #[test]
    fn the_picture_of_the_return_knows_the_film() {
        let mut s = with(Reveal::HighlightReturn { film: false });
        assert!(of_return(&s) && past_look(&s) && replaces_photo(&s) && !in_look(&s));
        assert!(!with_its_film(&s.effective()).film.is_active());
        s.film.active = true;
        let e = s.effective().into_owned();
        assert_eq!((e.film.is_active(), e.reveal), (false, Reveal::HighlightReturn { film: true }));
        assert_eq!(*e.effective(), e);
        assert!(with_its_film(&e).film.is_active());
        s.bypass.film = true;
        assert!(!with_its_film(&s.effective()).film.is_active(), "a film switched off is none");
    }

    /// Never stored: the JSON of the settings is the same with and without it, and reading gives `Off`.
    #[test]
    fn never_serialized() {
        let plain = serde_json::to_string(&Settings::default()).unwrap();
        for r in [Reveal::HighlightClip, Reveal::SharpenMask, Reveal::GlowSize, Reveal::HighlightReturn { film: true }] {
            let json = serde_json::to_string(&with(r)).unwrap();
            assert_eq!(json, plain, "{r:?}");
            let back: Settings = serde_json::from_str(&json).unwrap();
            assert!(back.reveal.is_off());
        }
    }
}
