//! Settings of an output (export, print) derived from the settings of the photo.

use develop::Settings;

/// The settings without the darkroom border and film edges (an export not "as print").
pub fn without_border(mut s: Settings) -> Settings {
    s.film.print_border = 0.0;
    s.film.print_border_bottom = 0.0;
    s.film.film_border = false;
    s.film.film_strip = false;
    s
}

/// The tone equalizer's mask view and the pictures of sliders held with ⌥ are display aids: never part of an output or a
/// stored preview.
pub fn without_views(s: &mut Settings) {
    s.tone_eq_mask = false;
    s.reveal = develop::reveal::Reveal::Off;
}
