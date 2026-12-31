//! The rows of the photo menu (`library_photo_menu.rs`): every entry with its symbol in one column, a calm grey, the
//! shortcut or the arrow of a submenu on the right; above them the number of photos and the row to rate them.
//!
//! An entry that cannot act is greyed and says why under the pointer. The reason is what greys it ([`Row::why`]), so
//! none can be greyed without one.

use eframe::egui;
use egui::containers::menu::{is_in_menu, MenuButton, SubMenuButton};

use crate::lr;
use crate::rating::Change;

/// Width of the symbol column in front of the text, and the edge of the symbol.
const ICON_COLUMN: f32 = 24.0;
const ICON: f32 = 15.0;
/// Longest text of an entry that carries a name (look, collection, chapter); longer ones are cut with "…".
const NAME_W: f32 = 260.0;

/// The symbol of an entry: one of the icon font, or a drawn one of the tool bars.
#[derive(Clone, Copy)]
pub enum Sign {
    Font(lr::Icon),
    Drawn(lr::DrawnIcon),
}

impl From<lr::Icon> for Sign {
    fn from(i: lr::Icon) -> Self {
        Sign::Font(i)
    }
}

impl From<lr::DrawnIcon> for Sign {
    fn from(i: lr::DrawnIcon) -> Self {
        Sign::Drawn(i)
    }
}

/// One entry of the menu.
pub struct Row<'a> {
    pub sign: Sign,
    pub text: &'a str,
    /// shown shortcut (`crate::shortcuts::display`), empty: none
    pub key: String,
    /// why it cannot act now (greyed, the reason as its tooltip); `None`: it can
    pub why: Option<String>,
    /// removes photos: symbol and text in a muted red
    pub danger: bool,
}

impl<'a> Row<'a> {
    pub fn new(sign: impl Into<Sign>, text: &'a str) -> Self {
        Row { sign: sign.into(), text, key: String::new(), why: None, danger: false }
    }

    pub fn key(self, id: &str) -> Self {
        self.key_text(crate::shortcuts::display(id))
    }

    pub fn key_text(self, key: String) -> Self {
        Row { key, ..self }
    }

    /// Greyed with this reason unless `can`.
    pub fn unless(self, can: bool, why: &str) -> Self {
        self.why((!can).then(|| why.to_string()))
    }

    pub fn why(self, why: Option<String>) -> Self {
        Row { why: self.why.or(why), ..self }
    }

    pub fn danger(self) -> Self {
        Row { danger: true, ..self }
    }

    fn button(&self, ui: &egui::Ui) -> egui::Button<'static> {
        let font = egui::TextStyle::Button.resolve(ui.style());
        // PLACEHOLDER: the text takes the button's own colour (hover, disabled)
        let color = if self.danger { lr::STATE_ERROR() } else { egui::Color32::PLACEHOLDER };
        let mut job = egui::text::LayoutJob::default();
        job.append(self.text, ICON_COLUMN, egui::TextFormat { font_id: font, color, ..Default::default() });
        egui::Button::new(job).wrap_mode(egui::TextWrapMode::Extend)
    }

    /// Draw the symbol into the finished row and tell the reason of a greyed one.
    fn finish(&self, ui: &egui::Ui, resp: &egui::Response) {
        let enabled = self.why.is_none();
        let x = resp.rect.left() + ui.spacing().button_padding.x + ICON / 2.0;
        let at = egui::Rect::from_center_size(egui::pos2(x, resp.rect.center().y), egui::vec2(ICON, ICON));
        let color = match (enabled, self.danger) {
            (false, _) => lr::DIMMED(),
            (true, true) => lr::STATE_ERROR(),
            (true, false) if resp.hovered() => lr::TEXT(),
            (true, false) => lr::TEXT_DIM(),
        };
        match self.sign {
            Sign::Font(i) => lr::paint_icon(ui.painter(), at, i, color),
            Sign::Drawn(i) => lr::paint_drawn_icon(ui.painter(), at, i, color),
        }
        if let Some(why) = &self.why {
            // a disabled widget reports no hover: a hover area of its own over the same place
            let probe = ui.interact(resp.rect, resp.id.with("warum"), egui::Sense::hover());
            lr::hover_tip(ui, &probe, why);
        }
    }

    /// The entry; clicked (the menu closes then).
    pub fn show(self, ui: &mut egui::Ui) -> bool {
        self.show_with(ui, |_, _| {})
    }

    /// [`Self::show`], `more` sees the row (e.g. a tooltip with the whole name).
    pub fn show_with(self, ui: &mut egui::Ui, more: impl FnOnce(&egui::Ui, &egui::Response)) -> bool {
        let mut b = self.button(ui);
        if !self.key.is_empty() {
            b = b.shortcut_text(egui::RichText::new(&self.key).color(lr::TEXT_DIM()));
        }
        let resp = ui.add_enabled(self.why.is_none(), b);
        self.finish(ui, &resp);
        more(ui, &resp);
        let clicked = resp.clicked();
        if clicked {
            ui.close();
        }
        clicked
    }

    /// The entry of a submenu; what its body returned while open.
    pub fn sub<R>(self, ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
        if self.why.is_some() {
            let arrow = SubMenuButton::arrow_atom(Some(lr::DIMMED()));
            let resp = ui.add_enabled(false, self.button(ui).right_text(arrow));
            self.finish(ui, &resp);
            return None;
        }
        let button = self.button(ui).right_text(SubMenuButton::arrow_atom(Some(lr::TEXT_DIM())));
        // (outside a menu only the test aid that draws the menu open)
        let (resp, inner) = if is_in_menu(ui) { SubMenuButton::from_button(button).ui(ui, body) } else { MenuButton::from_button(button).ui(ui, body) };
        self.finish(ui, &resp);
        inner.map(|i| i.inner)
    }
}

/// An entry that carries a name of the user's or of a look: cut at [`NAME_W`], then the whole name (or `tip`) as its
/// tooltip.
pub fn named(ui: &mut egui::Ui, sign: impl Into<Sign>, name: &str, tip: &str) -> bool {
    let text = cut(ui, name);
    let tip = if tip.is_empty() && text != name { name } else { tip };
    Row::new(sign, &text).show_with(ui, |ui, resp| {
        if !tip.is_empty() {
            lr::hover_tip(ui, resp, tip);
        }
    })
}

/// `name` cut at [`NAME_W`].
pub fn cut(ui: &egui::Ui, name: &str) -> String {
    let font = egui::TextStyle::Button.resolve(ui.style());
    shorten(name, |t| ui.painter().layout_no_wrap(t.to_string(), font.clone(), egui::Color32::WHITE).size().x <= NAME_W)
}

/// `name`, with "…" at its end if it does not fit whole.
fn shorten(name: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(name) {
        return name.to_string();
    }
    let chars: Vec<char> = name.chars().collect();
    let cut = |n: usize| format!("{}…", chars[..n].iter().collect::<String>().trim_end());
    // the longest that fits (halving: the width grows with the length)
    let (mut lo, mut hi) = (0, chars.len());
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if fits(&cut(mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cut(lo)
}

/// A small heading over a group of entries ("Zuletzt benutzt").
pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().button_padding.x);
        ui.add(egui::Label::new(egui::RichText::new(text).small().color(lr::TEXT_DIM())).selectable(false).wrap_mode(egui::TextWrapMode::Extend));
    });
}

/// First line of the menu for several photos: how many it acts on.
pub fn count(ui: &mut egui::Ui, photos: usize) {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().button_padding.x);
        let text = crate::trf!("{n} Fotos ausgewählt", n = crate::library_ui::thousands(photos));
        ui.add(egui::Label::new(egui::RichText::new(text).strong().color(lr::TEXT_STRONG())).selectable(false).wrap_mode(egui::TextWrapMode::Extend));
    });
}

/// What all photos of the menu have in common (`None`: they differ).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marks {
    pub stars: Option<u8>,
    pub flag: Option<i8>,
    pub label: Option<u8>,
}

impl Marks {
    pub fn common(photos: impl IntoIterator<Item = (u8, i8, u8)>) -> Self {
        let mut it = photos.into_iter();
        let Some((s, f, l)) = it.next() else { return Marks::default() };
        let mut m = Marks { stars: Some(s), flag: Some(f), label: Some(l) };
        for (s, f, l) in it {
            m.stars = m.stars.filter(|x| *x == s);
            m.flag = m.flag.filter(|x| *x == f);
            m.label = m.label.filter(|x| *x == l);
        }
        m
    }

    /// What a click on star `n` sets: the star all of them have already takes the rating off (as in the info bar).
    fn star(&self, n: u8) -> Change {
        Change::Stars(if self.stars == Some(n) { 0 } else { n })
    }
}

const STAR_W: f32 = 18.0;
const FLAG_W: f32 = 22.0;
const LABEL_W: f32 = 20.0;
const RATING_H: f32 = 24.0;

/// The row stars, flag, label: shows what the photos have in common, a click sets it for all of them.
pub fn rating(ui: &mut egui::Ui, now: Marks) -> Option<Change> {
    let pad = ui.spacing().button_padding.x;
    let least = 2.0 * pad + 5.0 * STAR_W + 3.0 * FLAG_W + 5.0 * LABEL_W + 28.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(least, RATING_H), egui::Sense::hover());
    let mut chosen = None;
    let cell = |x: f32, w: f32| egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, RATING_H));
    let id = ui.id().with("photo-menu-rating");
    let left = rect.left() + pad;
    let labels = rect.right() - pad - 5.0 * LABEL_W;
    // stars: those up to the one under the pointer light up
    let star_cells: Vec<egui::Response> = (0..5).map(|k| ui.interact(cell(left - 2.0 + k as f32 * STAR_W, STAR_W), id.with(("star", k)), egui::Sense::click())).collect();
    let hovered = star_cells.iter().rposition(|r| r.hovered());
    for (k, r) in star_cells.iter().enumerate() {
        let n = k as u8 + 1;
        lr::paint_rating_star(ui.painter(), r.rect.center(), 15.0, now.stars.is_some_and(|s| s >= n), hovered.is_some_and(|h| k <= h));
        lr::hover_tip(ui, r, &format!("{} ({n})", if n == 1 { crate::tr("1 Stern").to_string() } else { crate::trf!("{n} Sterne", n = n) }));
        if r.clicked() {
            chosen = Some(now.star(n));
        }
    }
    // pick, none, reject: in the middle of the room between stars and labels
    let start = (left + 5.0 * STAR_W + labels - 3.0 * FLAG_W) / 2.0;
    let flags = [(1i8, lr::Icon::Check, lr::with_shortcut("Als Auswahl markieren", "pick")), (0, lr::Icon::CircleDashed, lr::with_shortcut("Markierung aufheben", "unflag")), (-1, lr::Icon::X, lr::with_shortcut("Ablehnen", "reject"))];
    for (k, (flag, icon, tip)) in flags.into_iter().enumerate() {
        let r = ui.interact(cell(start + k as f32 * FLAG_W, FLAG_W), id.with(("flag", k)), egui::Sense::click());
        let on = now.flag == Some(flag);
        if on || r.hovered() {
            ui.painter().rect_filled(egui::Rect::from_center_size(r.rect.center(), egui::vec2(20.0, 20.0)), lr::RADIUS_INNER, if on { lr::ICON_BTN_ON() } else { lr::HOVER_FILL() });
        }
        lr::paint_icon(ui.painter(), egui::Rect::from_center_size(r.rect.center(), egui::vec2(14.0, 14.0)), icon, if on { lr::TEXT_STRONG() } else { lr::TEXT() });
        lr::hover_tip(ui, &r, &tip);
        if r.clicked() {
            chosen = Some(Change::Flag(flag));
        }
    }
    let tips = crate::label_names_ui::tips(true);
    for k in 0..5u8 {
        let r = ui.interact(cell(labels + k as f32 * LABEL_W, LABEL_W), id.with(("label", k)), egui::Sense::click());
        let square = egui::Rect::from_center_size(r.rect.center(), egui::vec2(12.0, 12.0));
        ui.painter().rect_filled(square, 2.0, lr::LABEL(k + 1));
        if now.label == Some(k + 1) || r.hovered() {
            let line = if now.label == Some(k + 1) { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
            ui.painter().rect_stroke(square.expand(2.5), 3.0, egui::Stroke::new(1.0, line), egui::StrokeKind::Inside);
        }
        lr::hover_tip(ui, &r, &tips[k as usize]);
        if r.clicked() {
            chosen = Some(Change::Label(k + 1));
        }
    }
    if chosen.is_some() {
        ui.close();
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_show_only_what_all_photos_share() {
        let m = Marks::common([(3, 1, 2), (3, 0, 2), (3, 1, 0)]);
        assert_eq!(m, Marks { stars: Some(3), flag: None, label: None });
        assert_eq!(m.star(3), Change::Stars(0), "all have three: the third star takes them off");
        assert_eq!(m.star(4), Change::Stars(4));
        let mixed = Marks::common([(3, 0, 0), (1, 0, 0)]);
        assert_eq!(mixed.star(3), Change::Stars(3), "one of them has three: all get three");
        assert_eq!(Marks::common([]), Marks::default());
    }

    #[test]
    fn long_names_are_cut_to_the_width() {
        let fits = |t: &str| t.chars().count() <= 8;
        assert_eq!(shorten("Island", fits), "Island");
        assert_eq!(shorten("Sommerreise 2015", fits), "Sommerr…");
    }
}
