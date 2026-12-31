//! "Herkunft" and "Reicht die Reihe?" of a merged bracket: which frame each place of the picture comes from, as a veil in
//! the colour the frame's mark has on the light ruler, and what the series lacks – places every frame has blown, places
//! even all of them leave noisy. The map is found with the merge ([`hdr::origin`]); nothing here changes the merge.

use eframe::egui;
use egui::Color32;
use hdr::origin::{Facts, Origin, NOISY, WHITE};
use std::sync::Arc;

use crate::bracket::Bracket;
use crate::hdr_paint;
use crate::light_ruler::Flaw;
use crate::menu::i18n::DeComma as _;
use crate::merge_area::Look;
use crate::merge_quality::Row;
use crate::{lr, App};

/// Share of the picture that may be blown or noisy before the series is called too short (a lamp, a black corner).
const WHITE_FINE: f32 = 0.01;
const NOISY_FINE: f32 = 0.02;
/// Step to the exposure that is missing, where the series has none of its own.
const STEP: f32 = 2.0;
const VEIL: u8 = 120;
const VEIL_POINTED: u8 = 180;
const VEIL_BESIDE: u8 = 30;

/// What the veil shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Veil {
    /// every frame in its colour; one of them (its place in the picture's list) stands out
    Frames(Option<usize>),
    /// only the places in this state
    State(u8),
}

/// The document asked, whether its merge was still computed, and whether its base had been seen: "no map" is only the
/// answer for that moment (the document was replaced meanwhile, the base not there yet).
type Asked = (engine::DocId, bool, bool);

#[derive(Default)]
pub(crate) struct State {
    /// base the map belongs to, and the areas painted over it
    key: String,
    areas: Vec<hdr::regions::Area>,
    map: Option<Arc<Origin>>,
    /// the map with the painted areas in it
    painted: Option<Arc<Origin>>,
    pub facts: Option<Facts>,
    /// share of the picture where something moved (`None` inside: not looked for)
    motion: Option<Option<f32>>,
    /// what stood when the map was asked for last
    asked: Option<Asked>,
    texture: Option<(Veil, Vec<Color32>, egui::TextureHandle)>,
    /// the state whose places are shown on the result ("Lichter", "Tiefen" in the card)
    pub places: Option<u8>,
}

impl State {
    fn of(&mut self, key: &str) {
        if self.key != key {
            *self = State { key: key.to_string(), places: self.places, ..Default::default() };
        }
    }

    /// Answer of `Job::MergeOrigin`.
    pub fn arrived(&mut self, base_key: &str, map: Option<Origin>) {
        if self.key == base_key {
            self.map = map.map(Arc::new);
            self.painted = None;
        }
    }

    /// Is the map to be asked for? Once for every state of things until it is there.
    fn asks(&mut self, now: Asked) -> bool {
        self.map.is_none() && self.asked.replace(now) != Some(now)
    }

    fn with_areas(&mut self, areas: &[hdr::regions::Area], n: usize) {
        if self.painted.is_some() && self.areas == areas {
            return;
        }
        let Some(m) = &self.map else { return };
        let o = if areas.is_empty() { m.clone() } else { Arc::new(painted(m, areas)) };
        (self.facts, self.areas, self.texture) = (Some(o.facts(n)), areas.to_vec(), None);
        self.painted = Some(o);
    }

    fn texture(&mut self, ctx: &egui::Context, veil: Veil, colors: &[Color32]) -> Option<egui::TextureId> {
        let o = self.painted.as_ref()?;
        if self.texture.as_ref().is_none_or(|t| t.0 != veil || t.1 != colors) {
            let px = o.frame.iter().zip(&o.state).map(|(f, s)| veil_color(veil, colors, *f as usize, *s)).collect();
            let image = egui::ColorImage { size: [o.w, o.h], source_size: egui::vec2(o.w as f32, o.h as f32), pixels: px };
            match &mut self.texture {
                Some((v, c, t)) => {
                    (*v, *c) = (veil, colors.to_vec());
                    t.set(image, egui::TextureOptions::LINEAR);
                }
                None => self.texture = Some((veil, colors.to_vec(), ctx.load_texture("bracket-origin", image, egui::TextureOptions::LINEAR))),
            }
        }
        self.texture.as_ref().map(|t| t.2.id())
    }
}

fn veil_color(veil: Veil, colors: &[Color32], frame: usize, state: u8) -> Color32 {
    let with = |c: Color32, a: u8| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a);
    match veil {
        Veil::State(s) => if s == state { with(lr::STATE_WARN(), 200) } else { Color32::TRANSPARENT },
        Veil::Frames(one) => {
            let alpha = match one {
                Some(i) if i == frame => VEIL_POINTED,
                Some(_) => VEIL_BESIDE,
                None => VEIL,
            };
            colors.get(frame).map_or(Color32::TRANSPARENT, |c| with(*c, alpha))
        }
    }
}

/// `map` with the areas in it: taken from one frame it is that frame alone; of several the map does not know which
/// leads where the one of the merge is not among them, so the first stands for them.
fn painted(map: &Origin, areas: &[hdr::regions::Area]) -> Origin {
    let mut o = map.clone();
    for a in areas {
        let Some(([x, y, w, h], m)) = hdr::regions::mask(a, o.w, o.h) else { continue };
        let frames = a.frames();
        for (i, _) in m.iter().enumerate().take(w * h).filter(|(_, v)| **v > 0.5) {
            let q = (y + i / w) * o.w + x + i % w;
            if frames.len() == 1 || !frames.contains(&(o.frame[q] as usize)) {
                // (what the frame alone is like there is not known)
                (o.frame[q], o.state[q]) = (a.frame as u8, hdr::origin::CLEAN);
            }
        }
    }
    o
}

/// The colour of place `t` (0 = darkest frame, 1 = brightest): blue over green to yellow.
fn color(t: f32) -> Color32 {
    const STOPS: [[f32; 3]; 3] = [[58.0, 104.0, 224.0], [60.0, 176.0, 150.0], [244.0, 204.0, 56.0]];
    let t = t.clamp(0.0, 1.0) * 2.0;
    let i = (t as usize).min(1);
    let c: [f32; 3] = std::array::from_fn(|k| STOPS[i][k] + (STOPS[i + 1][k] - STOPS[i][k]) * (t - i as f32));
    Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)
}

/// The colour of each frame of the picture (by its place in the picture's list), from its rank in brightness.
pub(crate) fn colors(b: &Bracket) -> Vec<Color32> {
    let mut by_ev: Vec<(usize, f64)> = b.shots.iter().filter_map(|s| Some((s.source?, s.ev.unwrap_or(0.0)))).collect();
    by_ev.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut out = vec![Color32::GRAY; b.info.sources.len()];
    let last = by_ev.len().saturating_sub(1).max(1) as f32;
    for (rank, (i, _)) in by_ev.iter().enumerate() {
        if let Some(c) = out.get_mut(*i) {
            *c = color(rank as f32 / last);
        }
    }
    out
}

/// Exposures of the frames used, dark to bright.
fn used(b: &Bracket) -> Vec<f32> {
    let mut v: Vec<f32> = b.shots.iter().filter(|s| s.used).filter_map(|s| Some(s.ev? as f32)).collect();
    v.sort_by(f32::total_cmp);
    v
}

fn widest(ev: &[f32]) -> Option<f32> {
    ev.windows(2).map(|w| w[1] - w[0]).max_by(f32::total_cmp)
}

/// What the series lacks, for the ruler.
pub(crate) fn flaws(b: &Bracket, facts: Option<&Facts>) -> Vec<Flaw> {
    let ev = used(b);
    let wide = |d: f32| f64::from(d) > hdr::LARGE_GAP_EV;
    let mut out: Vec<Flaw> = ev.windows(2).filter(|w| wide(w[1] - w[0])).map(|w| Flaw::Wide(w[0], w[1])).collect();
    let (Some(f), Some(dark), Some(bright)) = (facts, ev.first(), ev.last()) else { return out };
    let step = widest(&ev).filter(|d| *d >= 0.5 && !wide(*d)).unwrap_or(STEP);
    if f.white > WHITE_FINE {
        out.push(Flaw::Missing(dark - step));
    }
    if f.noisy > NOISY_FINE {
        out.push(Flaw::Missing(bright + step));
    }
    out
}

fn percent(v: f32) -> String {
    let p = v * 100.0;
    if p >= 0.95 || p == 0.0 { format!("{p:.0} %") } else { format!("{:.1} %", p.max(0.1)).de_comma() }
}

/// Highlights, shadows, distance, movement.
fn rows(ev: &[f32], facts: Option<&Facts>, motion: Option<f32>, ghost: bool) -> [Row; 4] {
    let unknown = |name: &'static str| Row { name, value: "–".into(), fine: None, tip: String::new() };
    let clean = || crate::tr("sauber").to_string();
    let next = |found: String, fine: bool, advice: &str| if fine { found } else { format!("{found}\n{advice}") };
    let light = facts.map_or_else(|| unknown("Lichter"), |f| {
        let (fine, p) = (f.white <= WHITE_FINE, percent(f.white));
        let found = crate::trf!("In {p} des Bildes ist jede Aufnahme ausgebrannt", p = p);
        Row { name: "Lichter", value: if fine { clean() } else { crate::trf!("{p} weiß", p = p) }, fine: Some(fine), tip: next(found, fine, crate::tr("Nächstes Mal: eine dunklere Aufnahme dazu")) }
    });
    let dark = facts.map_or_else(|| unknown("Tiefen"), |f| {
        let (fine, p) = (f.noisy <= NOISY_FINE, percent(f.noisy));
        let found = crate::trf!("In {p} des Bildes rauscht auch die hellste Aufnahme sichtbar", p = p);
        Row { name: "Tiefen", value: if fine { clean() } else { crate::trf!("{p} rauschig", p = p) }, fine: Some(fine), tip: next(found, fine, crate::tr("Nächstes Mal: eine hellere Aufnahme dazu")) }
    });
    let step = widest(ev).map_or_else(|| unknown("Abstand"), |d| {
        let fine = f64::from(d) <= hdr::LARGE_GAP_EV;
        let v = format!("{:.1}", d).trim_end_matches(".0").to_string().de_comma();
        let found = crate::trf!("Zwischen zwei Aufnahmen liegen höchstens {ev} EV", ev = v);
        Row { name: "Abstand", value: format!("{v} EV"), fine: Some(fine), tip: next(found, fine, crate::tr("Nächstes Mal: höchstens 3 EV Abstand")) }
    });
    let moved = match motion.filter(|_| ghost) {
        Some(m) => Row { name: "Bewegung", value: if m <= 0.0 { crate::tr("keine").to_string() } else { percent(m) }, fine: Some(true), tip: crate::trf!("Bewegung in {p} % des Bildes", p = format!("{:.1}", m * 100.0).de_comma()) },
        None => unknown("Bewegung"),
    };
    [light, dark, step, moved]
}

impl App {
    /// Each frame: the map of the bracket on screen, asked for once the merge is there.
    pub(crate) fn bracket_origin_step(&mut self, b: &Bracket) {
        let s = &mut self.merge_area.bracket.origin;
        s.of(&b.info.base_key);
        if b.open() || b.info.pending {
            return;
        }
        // (the merge of these frames is on screen: before that there is nothing to ask for)
        let shown = self.current.as_ref().filter(|c| c.loaded.facts.as_ref().and_then(|f| f.merged.as_ref()).is_some_and(|m| m.source.base_key == b.info.base_key));
        if let Some(id) = shown.map(|c| c.loaded.doc()) {
            if s.asks((id, b.info.busy, s.motion.is_some())) {
                self.worker.send(engine::jobs::Job::MergeOrigin { id, base_key: b.info.base_key.clone() });
            }
        }
        s.with_areas(&b.info.settings.regions, b.info.sources.len());
        if s.motion.is_none() {
            s.motion = hdr_paint::motion_share(&b.info.base_key);
        }
    }

    /// The veil over the picture, where one is asked for.
    pub(crate) fn bracket_origin_photo(&mut self, photo: &crate::merge_corrections::Photo, b: &Bracket) {
        let look = self.merge_area.look;
        let s = &mut self.merge_area.bracket;
        let veil = match look {
            _ if s.held().is_some() => return,
            Look::Origin => Veil::Frames(s.pointed.and_then(|f| b.shots.iter().find(|x| x.file == f)).and_then(|x| x.source)),
            Look::Result => match s.origin.places {
                Some(state) => Veil::State(state),
                None => return,
            },
            _ => return,
        };
        let full = photo.full;
        if let Some(t) = s.origin.texture(photo.ui.ctx(), veil, &colors(b)) {
            crate::paint_src_quad(photo.painter, t, [0.0, 0.0, full[0], full[1]], photo.frame, photo.rect, Color32::WHITE);
        }
    }

    /// What the card "Reihe" says, and which of its lines can show their places (`Some`: shown now?).
    pub(crate) fn bracket_enough(&self, b: &Bracket) -> Enough {
        let s = &self.merge_area.bracket.origin;
        let facts = s.facts.as_ref().filter(|_| !b.open() && !b.info.pending);
        let shown = s.places.filter(|_| self.merge_area.look == Look::Result);
        let line = |state: u8, share: fn(&Facts) -> f32| facts.is_some_and(|f| share(f) > 0.0).then(|| shown == Some(state));
        Enough { rows: rows(&used(b), facts, s.motion.flatten(), b.info.settings.ghost != hdr::ghost::Level::Off), on: [line(WHITE, |f| f.white), line(NOISY, |f| f.noisy), None, None] }
    }

    /// Lines of the card were clicked: show the places of a state on the result, or none.
    pub(crate) fn bracket_places(&mut self, places: Option<u8>) {
        self.merge_area.bracket.origin.places = places;
        if places.is_some() {
            self.merge_area.look = Look::Result;
        }
    }
}

pub(crate) struct Enough {
    rows: [Row; 4],
    on: [Option<bool>; 4],
}

/// The card "Reihe", always of the same height. Returns the state whose places are to be shown from now on
/// (`Some(None)`: none).
pub(crate) fn card(ui: &mut egui::Ui, e: &Enough) -> Option<Option<u8>> {
    crate::merge_area_panels::heading(ui, "Reihe", "");
    ui.add_space(4.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut clicked = None;
    for (k, (r, on)) in e.rows.iter().zip(e.on).enumerate() {
        if crate::merge_quality::line(ui, r, on, crate::tr("Klick zeigt die Stellen im Bild")) {
            clicked = Some((on == Some(false)).then_some(if k == 0 { WHITE } else { NOISY }));
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_that_reaches_everything_is_quiet() {
        let f = Facts { shares: vec![0.2, 0.5, 0.3], white: 0.004, noisy: 0.0 };
        let r = rows(&[-2.0, 0.0, 2.0], Some(&f), Some(0.0), true);
        assert!(r.iter().all(|r| r.fine == Some(true) && !r.tip.contains('\n')), "{r:?}");
        let r = rows(&[-2.0, 0.0, 2.0], None, None, true);
        assert_eq!(r.map(|r| r.fine), [None, None, Some(true), None]);
    }

    #[test]
    fn what_is_missing_is_named_with_what_helps() {
        let f = Facts { shares: vec![0.5, 0.5], white: 0.03, noisy: 0.05 };
        let r = rows(&[-2.0, 2.0], Some(&f), None, false);
        assert_eq!(r.each_ref().map(|r| r.fine), [Some(false), Some(false), Some(false), None]);
        assert!(r[0].value.contains("3 %") && r[1].value.contains("5 %") && r[2].value.contains("4 EV"), "{r:?}");
        assert!(r[..3].iter().all(|r| r.tip.lines().count() == 2), "{r:?}");
    }

    #[test]
    fn no_map_is_asked_for_again_when_something_changed() {
        let (a, b) = (engine::DocId::new(), engine::DocId::new());
        let mut s = State { key: "k".into(), ..Default::default() };
        assert!(s.asks((a, true, false)));
        s.arrived("k", None);
        assert!(!s.asks((a, true, false)), "not every frame");
        assert!(s.asks((a, true, true)), "the base is there now");
        assert!(s.asks((a, false, true)) && s.asks((b, false, true)));
        s.arrived("k", Some(Origin { w: 1, h: 1, frame: vec![0], state: vec![0] }));
        assert!(!s.asks((a, false, true)));
    }

    #[test]
    fn a_painted_area_comes_from_its_frame() {
        let map = Origin { w: 40, h: 40, frame: vec![0; 1600], state: vec![WHITE; 1600] };
        let area = hdr::regions::Area::of(2, vec![hdr::regions::AreaStroke { erase: false, radius: 0.2, points: vec![[0.5, 0.5]] }]);
        let o = painted(&map, &[area]);
        assert_eq!((o.frame[20 * 40 + 20], o.state[20 * 40 + 20]), (2, hdr::origin::CLEAN));
        assert_eq!((o.frame[0], o.state[0]), (0, WHITE));
    }

    #[test]
    fn colors_run_from_blue_to_yellow() {
        let (a, b) = (color(0.0), color(1.0));
        assert!(a.b() > a.r() && b.r() > b.b() && color(0.5) != a);
    }
}
