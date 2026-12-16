//! When the overlay of the selected mask is visible: the choice "Aus / Beim Malen / Automatisch / Immer" and what goes on (painting,
//! handles, shape or effect controls held), as small pure functions. Drawing stays in `masks_ui`.

/// What a press with the primary button is held on, from the press until release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Held {
    /// nothing, or the photo itself (handles, brush)
    #[default]
    None,
    /// a control that forms the selection (softness, edge, ranges, brush settings, refined edge)
    Shape,
    /// any other control outside the photo (corrections of the mask, "Stärke", every other panel)
    Effect,
}

/// One frame of the press state: `pressed` is what the press landed on in the frame the primary button went down,
/// `origin` the same for egui's press origin, a fallback if that frame was missed. The state is kept until release:
/// egui clears its press origin when any other button is released while the primary one is still down.
pub(crate) fn held_step(prev: Held, down: bool, pressed: Option<Held>, origin: Option<Held>) -> Held {
    if !down {
        return Held::None;
    }
    match pressed {
        Some(h) => h,
        None if prev != Held::None => prev,
        None => origin.unwrap_or(Held::None),
    }
}

/// The choice of the user for the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Visibility {
    /// never, also not while painting
    Off,
    /// only while a brush stroke or a new shape is being drawn, gone at once when it ends (forum feedback 1.9.4:
    /// "Automatisch" also shows while shaping and lingers)
    Painting,
    /// while the mask is being formed (painting, handles, shape controls, hovering a mask) and briefly after
    #[default]
    Auto,
    /// always, except while an effect control is held
    Always,
}

impl Visibility {
    pub(crate) const ALL: [Visibility; 4] = [Visibility::Off, Visibility::Painting, Visibility::Auto, Visibility::Always];

    /// German name (translated when shown).
    pub(crate) fn label(self) -> &'static str {
        match self {
            Visibility::Off => "Aus",
            Visibility::Painting => "Beim Malen",
            Visibility::Auto => "Automatisch",
            Visibility::Always => "Immer",
        }
    }
}

/// What goes on around the overlay in this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Activity {
    /// the brush is ready or painting
    pub painting: bool,
    /// a brush stroke or a new shape is being drawn right now (primary button down)
    pub stroking: bool,
    /// the mask is being formed: a handle or shape control held, a handle or the mask's row hovered
    pub shaping: bool,
    /// an effect control is held
    pub effect_held: bool,
    /// seconds since shaping last went on (none yet: `None`)
    pub since_shaping: Option<f64>,
}

/// How long the overlay stays after shaping ends, and how long it then fades out (seconds).
pub(crate) const LINGER: f64 = 1.0;
pub(crate) const FADE: f64 = 0.2;

/// Opacity of the overlay (0 = hidden, 1 = fully shown).
pub(crate) fn overlay_visible(v: Visibility, a: Activity) -> f32 {
    match v {
        Visibility::Off => 0.0,
        _ if a.effect_held => 0.0,
        Visibility::Always => 1.0,
        Visibility::Painting => if a.stroking { 1.0 } else { 0.0 },
        Visibility::Auto if a.painting || a.shaping => 1.0,
        Visibility::Auto => a.since_shaping.map_or(0.0, |t| (1.0 - (t - LINGER).max(0.0) / FADE).clamp(0.0, 1.0) as f32),
    }
}

/// Is the overlay still fading out (more frames needed)?
pub(crate) fn fading(v: Visibility, a: Activity) -> bool {
    v == Visibility::Auto && !a.painting && !a.shaping && !a.effect_held && a.since_shaping.is_some_and(|t| t < LINGER + FADE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(painting: bool, shaping: bool, effect_held: bool, since: Option<f64>) -> Activity {
        Activity { painting, shaping, effect_held, since_shaping: since, stroking: false }
    }

    /// "Beim Malen": only while a stroke or a new shape is drawn; not for a ready brush, not while shaping, no linger.
    #[test]
    fn only_while_painting() {
        use Visibility::*;
        let stroke = Activity { painting: true, stroking: true, ..Default::default() };
        assert_eq!(overlay_visible(Painting, stroke), 1.0, "stroke in progress");
        assert_eq!(overlay_visible(Painting, Activity { stroking: true, ..Default::default() }), 1.0, "new shape drawn");
        assert_eq!(overlay_visible(Painting, act(true, false, false, None)), 0.0, "brush ready, not painting");
        assert_eq!(overlay_visible(Painting, act(false, true, false, Some(0.0))), 0.0, "shape slider or handle");
        assert_eq!(overlay_visible(Painting, act(false, false, false, Some(0.3))), 0.0, "no linger after shaping");
        assert_eq!(overlay_visible(Painting, Activity { stroking: true, effect_held: true, ..Default::default() }), 0.0);
        assert!(!fading(Painting, act(false, false, false, Some(0.5))));
        // the other choices keep their behaviour while stroking
        assert_eq!(overlay_visible(Off, stroke), 0.0);
        assert_eq!(overlay_visible(Auto, stroke), 1.0);
        assert_eq!(overlay_visible(Always, stroke), 1.0);
        assert_eq!(Visibility::ALL, [Off, Painting, Auto, Always], "order of the segments");
        assert_eq!(Visibility::default(), Auto, "the default stays");
    }

    /// Off: never. Always: except while an effect control is held. Auto: while painting or shaping, then 1 s more and
    /// a fade of 0.2 s; effect controls and "Stärke" hide it at once.
    #[test]
    fn the_three_choices() {
        use Visibility::*;
        for a in [act(true, false, false, None), act(false, true, false, Some(0.0)), act(false, false, false, None)] {
            assert_eq!(overlay_visible(Off, a), 0.0, "off is off, also while painting");
        }
        assert_eq!(overlay_visible(Always, act(false, false, false, None)), 1.0);
        assert_eq!(overlay_visible(Always, act(false, false, true, None)), 0.0, "effect slider: steps aside");
        assert_eq!(overlay_visible(Auto, act(true, false, false, None)), 1.0, "painting");
        assert_eq!(overlay_visible(Auto, act(false, true, false, Some(0.0))), 1.0, "shape slider or handle");
        assert_eq!(overlay_visible(Auto, act(false, false, false, None)), 0.0, "nothing going on");
        assert_eq!(overlay_visible(Auto, act(false, false, true, Some(0.1))), 0.0, "effect slider right after shaping");
        // linger and fade after releasing a shape control
        assert_eq!(overlay_visible(Auto, act(false, false, false, Some(0.5))), 1.0);
        assert_eq!(overlay_visible(Auto, act(false, false, false, Some(LINGER))), 1.0);
        let mid = overlay_visible(Auto, act(false, false, false, Some(LINGER + FADE / 2.0)));
        assert!((mid - 0.5).abs() < 1e-3, "{mid}");
        assert_eq!(overlay_visible(Auto, act(false, false, false, Some(LINGER + FADE + 0.01))), 0.0);
        assert!(fading(Auto, act(false, false, false, Some(1.1))));
        assert!(!fading(Auto, act(false, false, false, Some(2.0))));
        assert!(!fading(Always, act(false, false, false, Some(0.5))));
    }

    /// The press is kept until release, also when egui loses its press origin; a new press replaces it.
    #[test]
    fn a_press_is_remembered_until_release() {
        let mut h = held_step(Held::None, true, Some(Held::Effect), Some(Held::Effect));
        assert_eq!(h, Held::Effect);
        h = held_step(h, true, None, None);
        assert_eq!(h, Held::Effect, "press origin lost while still down");
        assert_eq!(held_step(h, false, None, None), Held::None);
        assert_eq!(held_step(Held::Effect, true, Some(Held::None), None), Held::None, "a new press on the photo");
        assert_eq!(held_step(Held::None, true, Some(Held::Shape), None), Held::Shape);
        assert_eq!(held_step(Held::None, true, None, Some(Held::Effect)), Held::Effect, "missed press frame");
    }
}
