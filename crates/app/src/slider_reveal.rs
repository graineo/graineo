//! ⌥ while dragging a slider shows where it acts, only while the button is down ([`develop::reveal`]): exposure,
//! highlights and whites the clipped highlights, shadows and blacks the crushed shadows, the sharpening its luminance,
//! edge mask or noise threshold, the glow its threshold or
//! reach, "Lichter zurückholen" what is still white, brought back or clipped. The speed of the drag stays ([`crate::drag_keys`]).
//!
//! The owner of [`develop::Settings::reveal`]: which slider has which picture ([`of`], the one place for sliders of
//! the register; the sharpening options under the detail graph pass theirs to [`row`]), where such a slider was drawn
//! lately (its section, the section "Favoriten", a floating section: each place counts) and the picture that follows
//! from the pointer ([`update`]).

use develop::reveal::Reveal;
use develop::Settings;

/// The picture of the register's slider `id` (`Off`: none). Fill Light has none (it never clips by itself).
pub fn of(id: &str) -> Reveal {
    match id {
        "tone.exposure" | "tone.highlights" | "tone.whites" => Reveal::HighlightClip,
        "tone.highlight_return" => Reveal::HighlightReturn { film: false },
        "tone.shadows" | "tone.blacks" => Reveal::ShadowClip,
        "sharpening.amount" => Reveal::Luminance,
        "effects.glow_size" => Reveal::GlowSize,
        "effects.glow_threshold" => Reveal::GlowThreshold,
        _ => Reveal::Off,
    }
}

/// The line of the help card under a slider with a picture (translation key; the plain line otherwise).
pub fn controls(kind: Reveal) -> Option<&'static str> {
    Some(match kind {
        Reveal::HighlightClip => "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ⌥ zeigt ausgefressene Lichter · ↑/↓ über dem Regler",
        Reveal::HighlightReturn { .. } => "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ⌥ zeigt orange: noch weiß, blau: zurückgeholt, weiß: nichts zu holen · ↑/↓ über dem Regler",
        Reveal::ShadowClip => "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ⌥ zeigt abgesoffene Tiefen · ↑/↓ über dem Regler",
        Reveal::Luminance => "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ⌥ zeigt das Schärfen in Graustufen · ↑/↓ über dem Regler",
        Reveal::SharpenMask => "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ⌥ zeigt die Maske (weiß = wird geschärft) · ↑/↓ über dem Regler",
        Reveal::NoiseThreshold => "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ⌥ zeigt die Details über der Schwelle (weiß) · ↑/↓ über dem Regler",
        _ => return None,
    })
}

/// Draws a slider row with the picture `kind` (`add`), notes where it was drawn and sets the picture of `s` from the
/// pointer. With `Off`, locked or without anything to show it only draws.
pub fn row<R>(ui: &mut egui::Ui, kind: Reveal, s: &mut Settings, add: impl FnOnce(&mut egui::Ui, &mut Settings) -> R) -> R {
    let nothing = matches!(kind, Reveal::HighlightReturn { .. }) && !crate::highlight_return_ui::can_show(s);
    if kind.is_off() || nothing || !ui.is_enabled() {
        return add(ui, s);
    }
    let r = ui.scope(|ui| crate::lr::with_slider_controls(controls(kind), || add(ui, s)));
    note_row(ui, kind, r.response.rect);
    update(ui, s);
    r.inner
}

/// A slider row with a picture, with the pass it was drawn in.
type Row = (Reveal, egui::Rect, u64);

fn rows_id() -> egui::Id {
    egui::Id::new("slider-reveal-rows")
}

/// Remembers where a row was drawn in this pass. A slider can be on screen twice (its section and "Favoriten");
/// rows not drawn in this or the previous pass are forgotten.
fn note_row(ui: &egui::Ui, kind: Reveal, rect: egui::Rect) {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|d| {
        let rows = d.get_temp_mut_or_default::<Vec<Row>>(rows_id());
        rows.retain(|&(k, r, p)| p + 1 >= pass && !(k == kind && r == rect));
        rows.push((kind, rect, pass));
    });
}

/// Sets the picture of `s` from the input and every row drawn lately.
fn update(ui: &egui::Ui, s: &mut Settings) {
    let pass = ui.ctx().cumulative_pass_nr();
    let rows: Vec<Row> = ui.data(|d| d.get_temp::<Vec<Row>>(rows_id())).unwrap_or_default();
    let rows: Vec<_> = rows.into_iter().filter(|&(_, _, p)| p + 1 >= pass).map(|(k, r, _)| (k, r)).collect();
    let (down, alt, origin) = ui.input(|i| (i.pointer.primary_down(), i.modifiers.alt, i.pointer.press_origin()));
    let reveal = reveal_of(down, alt, origin, &rows);
    if s.reveal != reveal {
        s.reveal = reveal;
    }
}

/// The picture while the button is down with ⌥ and the press began on one of the `rows` (its kind); otherwise none
/// (released, ⌥ let go, another control).
fn reveal_of(down: bool, alt: bool, origin: Option<egui::Pos2>, rows: &[(Reveal, egui::Rect)]) -> Reveal {
    match origin {
        Some(p) if down && alt => rows.iter().find(|(_, r)| r.contains(p)).map_or(Reveal::Off, |&(k, _)| k),
        _ => Reveal::Off,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_needs_option_and_a_press_on_its_row() {
        let size = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 20.0));
        let threshold = size.translate(egui::vec2(0.0, 24.0));
        let at = |y: f32| Some(egui::pos2(50.0, y));
        let rows = [(Reveal::GlowSize, size), (Reveal::HighlightClip, threshold)];
        assert_eq!(reveal_of(true, true, at(10.0), &rows), Reveal::GlowSize);
        assert_eq!(reveal_of(true, true, at(30.0), &rows), Reveal::HighlightClip);
        assert_eq!(reveal_of(true, false, at(10.0), &rows), Reveal::Off, "without ⌥");
        assert_eq!(reveal_of(false, true, at(10.0), &rows), Reveal::Off, "released");
        assert_eq!(reveal_of(true, true, at(80.0), &rows), Reveal::Off, "another control");
        assert_eq!(reveal_of(true, true, None, &rows), Reveal::Off);
        // a favourite of the same slider (section "Favoriten") starts it as well
        let favourite = size.translate(egui::vec2(0.0, 300.0));
        let rows = [(Reveal::GlowSize, size), (Reveal::HighlightClip, threshold), (Reveal::HighlightClip, favourite)];
        assert_eq!(reveal_of(true, true, at(310.0), &rows), Reveal::HighlightClip);
    }

    /// The sliders of the register with a picture exist, and each picture that the panel shows has its card line.
    #[test]
    fn sliders_and_their_pictures() {
        for id in ["tone.exposure", "tone.highlights", "tone.highlight_return", "tone.whites", "tone.shadows", "tone.blacks", "sharpening.amount", "effects.glow_size", "effects.glow_threshold"] {
            assert!(crate::slider_registry::find(id).is_some(), "{id}");
            assert!(!of(id).is_off(), "{id}");
        }
        assert!(of("tone.fill_light").is_off() && of("tone.contrast").is_off());
        for k in [Reveal::HighlightClip, Reveal::HighlightReturn { film: false }, Reveal::ShadowClip, Reveal::Luminance, Reveal::SharpenMask, Reveal::NoiseThreshold] {
            assert!(controls(k).is_some_and(|c| c.contains('⌥')), "{k:?}");
        }
    }

    /// Dragging a registered slider with ⌥ sets the picture; releasing takes it away again.
    #[test]
    fn dragging_with_option_sets_and_release_clears() {
        assert_eq!(held("tone.exposure"), Reveal::HighlightClip);
        // "Lichter zurückholen": only where the slider can be used and the photo is measured
        let photo = |too_bright| Some(develop::highlight_return::Shown { auto: 0.4, too_bright });
        for (shown, picture) in [(photo(true), Reveal::HighlightReturn { film: false }), (photo(false), Reveal::Off), (None, Reveal::Off)] {
            crate::highlight_return_ui::pretend(shown);
            assert_eq!(held("tone.highlight_return"), picture, "{shown:?}");
        }
    }

    /// The picture while the slider `id` is dragged with ⌥; checks that it goes with the button.
    fn held(id: &str) -> Reveal {
        let ctx = egui::Context::default();
        let mut s = Settings::default();
        let e = crate::slider_registry::find(id).unwrap();
        let frame = |ctx: &egui::Context, s: &mut Settings, mut events: Vec<egui::Event>, alt: bool| {
            // egui 0.37 takes the modifiers from this event (as egui-winit sends it)
            events.insert(0, egui::Event::ModifiersChanged(egui::Modifiers { alt, ..Default::default() }));
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                crate::slider_registry::draw_favorite(ui, e, s, None);
            });
        };
        let at = egui::pos2(100.0, 25.0);
        let alt = egui::Modifiers { alt: true, ..Default::default() };
        frame(&ctx, &mut s, vec![egui::Event::PointerMoved(at)], true);
        frame(&ctx, &mut s, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: alt }], true);
        frame(&ctx, &mut s, vec![egui::Event::PointerMoved(at + egui::vec2(10.0, 0.0))], true);
        let picture = s.reveal;
        frame(&ctx, &mut s, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: alt }], true);
        frame(&ctx, &mut s, vec![], true);
        assert_eq!(s.reveal, Reveal::Off);
        picture
    }
}
