//! The hosts a section of a tray is drawn in (1.8.0 rebuild). Where a
//! section lies is the model's ([`super::model::SectionsState::place_of`], asked per frame by `section_dock::place`);
//! how it is set there is one host each, and all three draw the same section ([`super::Section`], header
//! [`super::head`], card [`super::card`]):
//!
//! - [`TrayHost`] – the tray itself: the scroll area of a side panel's home zone with its column of cards, the sticky
//!   headers, the calm width, the held scroll position, the fades at its edges and its need for the zones' heights;
//!   the tray's code draws its sections into it (`section_dock::scope`).
//! - [`in_tray`] – a section's slot in its tray: drawn where the tray's code draws it; being dragged, its box closes softly and
//!   fades (the cards below move up).
//! - [`ZoneHost`] – a further zone of a side panel (`panel_zones`): its own Ui on the zone's layer, at its slot below
//!   the zone's sections above it, shifted by the zone's scroll offset and the gap of a drag, clipped to the zone. The
//!   zone's sections lie exactly one card gap apart ([`super::card::gap`]); a section the photo does not have stands
//!   there as a dimmed placeholder card ([`ZoneHost::placeholder`]).
//! - [`FieldHost`] – a floating field over the photo: an `Area` as wide as the panel over the blurred photo, the
//!   header row on top, the body scrolled below it with the handle of its height at the lower edge.
//!
//! The hosts only place and frame; header, open state and commands stay with the section (`sections::api`).

use eframe::egui;

use crate::lr;
use crate::panel_zones::{self as zones, Side};

/// The scroll area of a tray in the home zone of a side panel, the same everywhere (Edit and the other tools of
/// Develop, Sensor, Info, the darkroom's trays, Print, the library's left panel): no wider than the panel, the band of its scroll bar always kept
/// free ([`super::card::steady_width`]), its content a column of cards ([`super::card::column_filled`]: the empty fill
/// below the last card; [`TrayHost::column`] without), the sticky headers ([`crate::sticky::scope`]), the fades where
/// more content follows ([`lr::card_scroll_fades`]) and the need of the home zone for the heights of the zones below
/// ([`TrayHost::home`]). While its content changes height (sections opening and closing), its scroll bar keeps what it
/// showed until the height is settled ([`steady_bar`]), and a header held in place in solo mode sets its offset
/// ([`crate::section_solo::take_held_offset`]).
pub struct TrayHost<'a> {
    area: egui::ScrollArea,
    /// the salt of the scroll area's id (egui's default when not set)
    salt: egui::IdSalt,
    width: f32,
    hold: Option<&'a str>,
    sticky: bool,
    cards: Cards,
    home: Option<(Side, f32)>,
    finish: bool,
    /// a list of rows on the panel's ground ([`TrayHost::list`])
    list: bool,
}

/// The column of cards a tray's content is laid into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cards {
    /// cards and the empty fill below the last one (right-hand trays)
    Filled,
    /// cards only (a left-hand tray)
    Plain,
    /// the content brings its own column and sticky headers
    Own,
}

impl<'a> TrayHost<'a> {
    /// A tray filling the rest of `ui` (its width now): a filled column of cards with sticky headers.
    pub fn new(ui: &egui::Ui) -> Self {
        TrayHost { area: egui::ScrollArea::vertical().auto_shrink([false; 2]), salt: egui::IdSalt::new("scroll_area"), width: ui.available_width(), hold: None, sticky: true, cards: Cards::Filled, home: None, finish: true, list: false }
    }

    /// The scroll area's own id (its offset is kept under it).
    pub fn id_salt(mut self, salt: impl egui::AsIdSalt) -> Self {
        self.salt = egui::IdSalt::new(salt);
        self
    }

    /// Content never wider than the panel: overlong lines are clipped instead of widening it.
    pub fn max_width(mut self) -> Self {
        self.area = self.area.max_width(self.width);
        self
    }

    /// Test hook `GRAINEO_SIDEBAR_SCROLL=<points>` (`scroll_hold::first_offset`): scrolled under `key` once `ready`.
    pub fn test_scroll(self, ui: &egui::Ui, key: &str, ready: bool) -> Self {
        let px = crate::scroll_hold::first_offset(ui, key, ready);
        self.offset(px)
    }

    /// Scrolled to `px` this frame.
    pub fn offset(mut self, px: Option<f32>) -> Self {
        if let Some(px) = px {
            self.area = self.area.vertical_scroll_offset(px);
        }
        self
    }

    /// Placeholder frames (photo opened again, another photo loading) keep the scroll position (`scroll_hold`, under
    /// `key`); the content says whether it is such a frame.
    pub fn hold(mut self, key: &'a str) -> Self {
        self.hold = Some(key);
        self
    }

    /// The content brings its own column of cards and sticky headers (it lays out other content in their place).
    pub fn own_column(mut self) -> Self {
        self.cards = Cards::Own;
        self.sticky = false;
        self
    }

    /// Cards without the fill below the last one and without sticky headers: a left-hand tray.
    pub fn plain_column(mut self) -> Self {
        self.cards = Cards::Plain;
        self.sticky = false;
        self
    }

    /// A side panel's list of rows on the panel's ground (the library's left panel: Bibliothek, Nach Datum, Ordner,
    /// Sammlungen): sticky headers, no cards; the content as wide as the room (the scroll bar takes its band only while
    /// shown – rows of a fixed height do not change with the width), the fades in the panel's ground.
    pub fn list(mut self) -> Self {
        self.cards = Cards::Own;
        self.list = true;
        self
    }

    /// Without sticky headers.
    pub fn no_sticky(mut self) -> Self {
        self.sticky = false;
        self
    }

    /// It is the home zone of `side`: its content (and `extra` below the scroll area, a fixed footer) is what the home
    /// zone needs (`panel_zones::note_home`).
    pub fn home(mut self, side: Side, extra: f32) -> Self {
        self.home = Some((side, extra));
        self
    }

    /// Without fades and need: the caller paints and notes them (the tray lies in a Ui of its own).
    pub fn bare(mut self) -> Self {
        self.finish = false;
        self
    }

    /// Draw the tray: `add` its content, returning its result and whether this is a placeholder frame (read only with
    /// [`TrayHost::hold`]).
    pub fn show<R>(self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> (R, bool)) -> egui::scroll_area::ScrollAreaOutput<R> {
        let TrayHost { area, salt, width, hold, sticky, cards, home, finish, list } = self;
        // the scroll area's id (egui makes the same from the salt): the key of what the tray keeps between frames
        let mut area = area.id_salt(salt);
        let id = ui.make_persistent_id(egui::IdSalt::new(salt));
        let now = ui.input(|i| i.time);
        let bar_id = id.with("steady-bar");
        let bar = ui.ctx().data(|d| d.get_temp::<SteadyBar>(bar_id));
        if let Some(b) = bar {
            area = area.scroll_bar_visibility(if b.shown { egui::scroll_area::ScrollBarVisibility::AlwaysVisible } else { egui::scroll_area::ScrollBarVisibility::AlwaysHidden });
        }
        // the right panel: its bar at its left edge, towards the photo ([`zones::edge_bar`], egui's stands at the right),
        // its band kept free on the left instead (a list: only while the bar is shown, as egui does on the right)
        // the left panel: egui's bar hidden as well and the same bar drawn at its right edge, so both sides share the
        // fading of `panel_bar` (its band stays free on the right: `steady_width`, a list's margin while shown)
        let edge = home.map(|(side, _)| (side, bar.is_some_and(|b| b.shown)));
        let left_bar = edge.map(|e| e.1);
        if let Some((side, shown)) = edge {
            area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            match side {
                Side::Right if shown || !list => area = area.content_margin(egui::Margin { left: lr::SCROLL_BAND as i8, ..Default::default() }),
                Side::Left if shown && list => area = area.content_margin(egui::Margin { right: lr::SCROLL_BAND as i8, ..Default::default() }),
                _ => {}
            }
        }
        // a header held in place in solo mode: the offset that puts it back (asked for last frame)
        let held_id = id.with("held-offset");
        if let Some(y) = ui.ctx().data_mut(|d| d.remove_temp::<f32>(held_id)) {
            area = area.vertical_scroll_offset(y);
        }
        let dragged_id = id.with("left-bar-offset");
        if let Some(y) = ui.ctx().data_mut(|d| d.remove_temp::<f32>(dragged_id)) {
            area = area.vertical_scroll_offset(y);
        }
        crate::section_solo::begin_held_area();
        let resizing_outside = RESIZING.with(|r| r.replace(false));
        // where the content begins on screen: the offset it is drawn at
        let content_top = std::cell::Cell::new(None);
        let content_top_ref = &content_top;
        let content = move |ui: &mut egui::Ui| -> (R, bool) {
            content_top_ref.set(Some(ui.max_rect().top()));
            if list {
                ui.set_max_width(ui.available_width().min(width));
            } else {
                super::card::steady_width(ui, width);
            }
            let column = move |ui: &mut egui::Ui| match cards {
                Cards::Filled => super::card::column_filled(ui, add),
                Cards::Plain => super::card::column(ui, add),
                Cards::Own => add(ui),
            };
            if sticky { crate::sticky::scope(ui, column) } else { column(ui) }
        };
        let out = area.show(ui, move |ui| match hold {
            Some(key) => crate::scroll_hold::scope(ui, key, content),
            None => content(ui).0,
        });
        debug_assert_eq!(out.id, id, "the tray's scroll area id");
        if left_bar == Some(true) {
            // dragged: the new offset is set next frame (as the solo header's below)
            let off = out.state.offset().y;
            let side = edge.map_or(Side::Right, |e| e.0);
            let y = zones::edge_bar(ui, id.with("left-bar"), side, out.inner_rect, ui.layer_id(), out.inner_rect.height(), out.content_size.y, off);
            if (y - off).abs() > 0.01 {
                ui.ctx().data_mut(|d| d.insert_temp(dragged_id, y));
                ui.ctx().request_repaint();
            }
        }
        if let Some(y) = content_top.get().and_then(|top| crate::section_solo::take_held_offset(out.inner_rect.top() - top, (out.content_size.y - out.inner_rect.height()).max(0.0))) {
            ui.ctx().data_mut(|d| d.insert_temp(held_id, y));
            ui.ctx().request_repaint();
        }
        // a section of this tray opened or closed (its height animated) while it was drawn; the tray around it (if
        // any) changes with it
        let resizing = RESIZING.with(|r| r.replace(resizing_outside));
        if resizing {
            note_resizing();
        }
        let next = steady_bar(bar, out.content_size.y, out.inner_rect.height(), resizing, now);
        if next.moving_since.is_some() {
            ui.ctx().request_repaint();
        }
        ui.ctx().data_mut(|d| d.insert_temp(bar_id, next));
        let shown = Shown::of(&out, bar.map(|b| b.shown));
        if let Some(key) = hold {
            SHOWN.with(|s| s.borrow_mut().insert(key.to_string(), shown));
        }
        // test hook `GRAINEO_TRAY_TRACE=1` (own data folder): offset, content and view height, bar and width per frame
        if super::test_hooks::on("GRAINEO_TRAY_TRACE") {
            eprintln!("tray-trace {} t {:.3} off {:.1} content {:.1} view {:.1} bar {} inner_w {:.1}", hold.unwrap_or("-"), ui.input(|i| i.time), shown.offset, shown.content, shown.view, shown.bar() as u8, shown.width);
        }
        if finish {
            if list {
                lr::panel_scroll_fades(ui, &out);
            } else {
                lr::card_scroll_fades(ui, &out);
            }
            if let Some((side, extra)) = home {
                // what the tray needs, for the heights of the zones below it (panel_zones.rs)
                zones::note_home(side, out.inner_rect.top(), out.content_size.y + extra);
            }
        }
        out
    }
}

/// What the scroll area of a tray showed in its last frame (the tests of the scroll position and the test hook
/// `GRAINEO_TRAY_TRACE`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// the scroll offset
    pub offset: f32,
    /// the height of the content
    pub content: f32,
    /// the top of the visible room (screen)
    pub top: f32,
    /// the height of the visible room
    pub view: f32,
    /// the width of the visible room (the band of the scroll bar not counted while it is shown)
    pub width: f32,
    /// the scroll bar is shown
    pub bar: bool,
}

impl Shown {
    /// What scroll area output `out` shows (`bar`: the scroll bar as decided, else shown when the content is higher
    /// than the room).
    fn of<R>(out: &egui::scroll_area::ScrollAreaOutput<R>, bar: Option<bool>) -> Self {
        Shown { offset: out.state.clamped_offset().y, content: out.content_size.y, top: out.inner_rect.top(), view: out.inner_rect.height(), width: out.inner_rect.width(), bar: bar.unwrap_or(out.content_size.y > out.inner_rect.height().ceil()) }
    }

    /// Is the scroll bar shown?
    pub fn bar(&self) -> bool {
        self.bar
    }
}

/// The scroll bar of a tray: shown or not, and the content height it was decided on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SteadyBar {
    shown: bool,
    content: f32,
    /// since when the content's height changes frame by frame (`None`: settled)
    moving_since: Option<f64>,
}

/// Longest time the scroll bar waits for a changing content height to settle (something that never stops changing
/// still gets its bar).
const BAR_WAIT_S: f64 = 1.0;

thread_local!(static RESIZING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// A section of the tray being drawn opens or closes: its height animates (`sections::api`). The tray's scroll bar
/// waits for the end ([`steady_bar`]).
pub fn note_resizing() {
    RESIZING.with(|r| r.set(true));
}

/// The scroll bar for the next frame, after a frame with content `content` high in a room `view` high at time `now`
/// (`last`: the bar decided before, `None` for the first frame; `resizing`: a section of the tray opened or closed
/// in that frame). egui shows the bar whenever the content is higher than the room; while sections open and close
/// the content's height passes the room's, and the two animations (one section closing, another opening, its height
/// known only from its second frame) let it dip and rise again – the bar came and went frame by frame (report on
/// 1.8.0-test.8). So the bar only follows the content once it is settled (no section opening or closing, the same
/// height in two frames running): at most one change per change of the content, at its end.
fn steady_bar(last: Option<SteadyBar>, content: f32, view: f32, resizing: bool, now: f64) -> SteadyBar {
    let wanted = content > view.ceil();
    let Some(last) = last else { return SteadyBar { shown: wanted, content, moving_since: None } };
    let moving = resizing || (content - last.content).abs() > 0.5;
    let moving_since = moving.then(|| last.moving_since.unwrap_or(now));
    let follow = moving_since.is_none_or(|t| now - t > BAR_WAIT_S);
    SteadyBar { shown: if follow { wanted } else { last.shown }, content, moving_since }
}

thread_local!(static SHOWN: std::cell::RefCell<std::collections::HashMap<String, Shown>> = Default::default());

/// What the tray with scroll position key `key` ([`TrayHost::hold`]) showed in its last frame.
pub fn shown(key: &str) -> Option<Shown> {
    SHOWN.with(|s| s.borrow().get(key).copied())
}

/// A section in its tray's slot (`key`): `draw` draws it there. Being dragged, its box closes softly (what is left of
/// its last height, clipped) and fades – in the same Ui: a child Ui would give the section other ids (its open state
/// and the press of the drag were lost, 1.8.0-test.4); clip and opacity are put back afterwards.
pub fn in_tray<R>(ui: &mut egui::Ui, key: &str, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fade = crate::section_dock::fade_of(key);
    let r = if fade > 0.0 {
        let top = ui.cursor().top();
        let (clip, opacity) = (ui.clip_rect(), ui.opacity());
        // its height as last measured (being dragged, it was drawn last frame; unknown: not clipped)
        if let Some(h) = crate::section_dock::last_height(key) {
            let h = h * (1.0 - fade);
            ui.set_clip_rect(clip.intersect(egui::Rect::from_min_max(egui::pos2(clip.left(), top), egui::pos2(clip.right(), top + h))));
        }
        ui.multiply_opacity(1.0 - fade);
        let r = draw(ui);
        ui.set_clip_rect(clip);
        ui.set_opacity(opacity);
        r
    } else {
        draw(ui)
    };
    r
}

/// A section drawn into a further zone of a side panel.
pub struct ZoneHost {
    /// the section's item (`<tray>/<key>`)
    item: String,
    /// the top of its slot (scrolled, shifted by the gap of a drag)
    top: f32,
    /// the room it is laid out in: the zone's width inside the card padding, from its slot down
    rect: egui::Rect,
}

impl ZoneHost {
    /// Section `key` of the tray drawn now in zone `zone` of `side`: the host and the Ui to draw the section into
    /// (`None`: the zone is not on screen this frame).
    pub fn open(ui: &egui::Ui, key: &str, side: Side, zone: usize) -> Option<(ZoneHost, egui::Ui)> {
        let panel = crate::section_dock::panel().unwrap_or_default();
        let item = zones::item(&panel, key);
        let f = zones::frame(side, zone)?;
        let top = zones::slot_top(side, zone, &item) + zones::slot_shift(ui.ctx(), side, zone, &item);
        // as wide as inside a scroll area: the band of the zone's own scroll bar stays free; the section is a card
        // across that width, its content inside the card's padding
        let pad = super::card::PAD;
        let room = zones::content_room(side, f.inner);
        let rect = egui::Rect::from_min_max(egui::pos2(room.left() + pad, top), egui::pos2(room.right() - pad, top.max(f.inner.bottom()) + 4000.0));
        let builder = egui::UiBuilder::new().layer_id(f.layer).max_rect(rect).style(ui.style().clone()).layout(egui::Layout::top_down(egui::Align::Min));
        let mut zui = egui::Ui::new(ui.ctx().clone(), egui::Id::new(("zone-section", item.as_str())), builder);
        zui.set_clip_rect(f.inner.intersect(ui.ctx().content_rect()));
        // a tray drawn invisibly (another tool active) still gives usable controls here; a disabled tray (another
        // photo loading) disabled ones
        if !crate::section_dock::scope_enabled() || (!ui.is_enabled() && !crate::section_dock::fields_only_active()) {
            zui.disable();
        }
        Some((ZoneHost { item, top, rect }, zui))
    }

    /// The section's item (`<tray>/<key>`).
    pub fn item(&self) -> &str {
        &self.item
    }

    /// Draw the section into `zui` (no sticky header here: each section of a zone is drawn on its own, a header could
    /// not be pushed away by the next) and report the rectangle it took for the slots of the next sections.
    pub fn show<R>(self, mut zui: egui::Ui, title: &str, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let r = crate::sticky::without(&mut zui, draw);
        let drawn = egui::Rect::from_min_max(egui::pos2(self.rect.left(), self.top), egui::pos2(self.rect.right(), zui.min_rect().bottom().max(self.top)));
        zones::drawn(&self.item, title, drawn);
        r
    }

    /// The slot of a section of a zone that is not drawn this frame (the photo has no such section, e.g. "S/W-Mischung"
    /// of a colour photo): at `top` of zone frame `f`, its header dimmed on a placeholder card. Returns its rectangle.
    pub fn placeholder(ctx: &egui::Context, side: Side, f: zones::Frame, top: f32, title: &str) -> egui::Rect {
        let pad = super::card::PAD;
        let room = zones::content_room(side, f.inner);
        let r = egui::Rect::from_min_size(egui::pos2(room.left() + pad, top), egui::vec2(room.width() - 2.0 * pad, super::card::HEAD_H));
        let p = egui::Painter::new(ctx.clone(), f.layer, f.inner);
        super::card::paint_placeholder(&p, r);
        super::head::paint_placeholder(&p, r, title);
        r
    }
}

/// Where a floating field stands this frame and how wide it is (for its header row).
#[derive(Clone, Copy, Debug)]
pub struct FieldFrame {
    pub id: egui::Id,
    pub pos: egui::Pos2,
    pub width: f32,
}

/// A detached section as a floating field (as wide as the panel, [`lr::PANEL_FLOAT`] over the blurred photo, rounded
/// like the section cards it came from).
pub struct FieldHost<'a> {
    pub panel: &'a str,
    pub key: &'a str,
    pub collapsed: bool,
}

impl FieldHost<'_> {
    /// Draw the field: `head` its header row (returns its output and whether the section is switched off), `body` its
    /// content while open. `None`: the field has no place this frame.
    pub fn show<H: Default>(self, ui: &egui::Ui, head: impl FnOnce(&mut egui::Ui, FieldFrame) -> (H, bool), body: impl FnOnce(&mut egui::Ui)) -> Option<H> {
        use crate::section_dock as dock;
        let FieldHost { panel, key, collapsed } = self;
        let (Some(pos), Some(g)) = (dock::field_place(panel, key), dock::geometry()) else {
            return None;
        };
        // a field of a tray drawn invisibly (another tool active, `section_dock::fields_only`) stays usable
        let enabled = (ui.is_enabled() || dock::fields_only_active()) && dock::scope_enabled();
        let id = egui::Id::new(("float-field", panel, key));
        // as wide as the panel: the controls get the same room as there (never cut off)
        let fw = g.anchors.w;
        // the room down to the window's lower edge; the body is as high as its content, or the height set at its
        // lower edge (`section_dock::body_height`)
        let room = (g.bounds.bottom() - pos.y - dock::FLOAT_HEAD_H - 10.0).max(dock::MIN_BODY);
        let (body_h, full_h) = dock::body_height(panel, key, room);
        // the body keeps the panel's spacing between rows (the header row is laid out without)
        let body_spacing = ui.spacing().item_spacing.y;
        let ping_id = id.with("off-ping");
        // lights dimmed or off: the field fades out (150 ms) and takes no clicks; place and state stay
        let gone = crate::panel_buttons::lights_off_fade(ui.ctx(), id);
        let mut out = H::default();
        let area = egui::Area::new(id).order(egui::Order::Middle).fixed_pos(pos).constrain(false).movable(false).interactable(gone < 0.01).show(ui.ctx(), |ui| {
            if !enabled {
                ui.disable();
            }
            if gone > 0.0 {
                ui.set_opacity(1.0 - gone);
            }
            let slot = crate::float_backdrop::reserve(ui.painter());
            ui.set_width(fw);
            ui.spacing_mut().item_spacing.y = 0.0;
            let (o, is_off) = head(ui, FieldFrame { id, pos, width: fw });
            out = o;
            if !collapsed {
                // the padding of a section card: the body as wide as the section in the panel
                let pad = super::card::PAD;
                let inner = egui::Frame::NONE.inner_margin(egui::Margin { left: pad as i8, right: pad as i8, top: 0, bottom: 12 }).show(ui, |ui| {
                    ui.set_width(fw - 2.0 * pad);
                    ui.spacing_mut().item_spacing.y = body_spacing;
                    // floating scroll bar: it never takes width from the content, so content that sizes itself by the
                    // width (the curve, the colour wheels) cannot swing between "bar shown" and "bar hidden" each
                    // frame; the band for the bar is always kept free on the right instead
                    ui.spacing_mut().scroll.floating_allocated_width = 0.0;
                    let scrolled = egui::ScrollArea::vertical().id_salt(("float-body", key)).max_height(body_h).min_scrolled_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
                        super::context::body(|| {
                            ui.set_max_width((ui.available_width() - lr::SCROLL_BAND).max(0.0));
                            if is_off {
                                ui.multiply_opacity(lr::DIM_OPACITY());
                            }
                            let was = lr::ON_PHOTO.with(|f| f.replace(true));
                            lr::bounded(ui, body);
                            lr::ON_PHOTO.with(|f| f.set(was));
                        })
                    });
                    dock::body_measured(panel, key, scrolled.content_size.y);
                    // Test hook (own data folder only): `GRAINEO_PANEL_HEIGHT=1` prints a floating field's content
                    // size every frame (stable layout: the same numbers frame after frame)
                    if super::test_hooks::panel_height() {
                        eprintln!("field-size {key} {:.1} {:.1} pass {}", scrolled.content_size.x, scrolled.content_size.y, ui.ctx().cumulative_pass_nr());
                    }
                });
                if is_off {
                    super::head::off_ping_note(ui, ping_id, inner.response.rect);
                }
                dock::resize_edge(ui, panel, key, ui.min_rect(), body_h, full_h);
            }
            slot
        });
        let rect = area.response.rect;
        // test hook `GRAINEO_PANEL_HEIGHT=1` (own data folder): a floating field's height whenever it changes
        if super::test_hooks::panel_height() {
            let hid = id.with("reported-height");
            if ui.ctx().data(|d| d.get_temp::<f32>(hid)).is_none_or(|h| (h - rect.height()).abs() > 0.5) {
                ui.ctx().data_mut(|d| d.insert_temp(hid, rect.height()));
                eprintln!("panel-height float:{key} {:.0}", rect.height());
            }
        }
        // rounded like the section cards it came from
        crate::float_backdrop::place_faded(area.inner, rect, super::card::look().radius, 1.0 - gone);
        dock::field_drawn(panel, key, rect);
        Some(out)
    }
}

/// The trays to draw invisibly at the end of the pass ([`hidden`]): those with sections in a zone on screen that were
/// not drawn (`panel_zones::trays_to_pass`), and of `with_fields` those with floating fields that `drawn` says were not
/// drawn – so a tray's sections stay on screen where they lie while another tool is shown. One choice for Develop,
/// Info and the darkroom.
pub fn away_trays(with_fields: &[&str], drawn: impl Fn(&str) -> bool) -> Vec<String> {
    let mut trays = zones::trays_to_pass();
    for t in with_fields {
        if crate::section_dock::has_fields(t) && !drawn(t) && !trays.iter().any(|x| x == t) {
            trays.push(t.to_string());
        }
    }
    trays
}

/// Draw a tray that is not shown invisibly (`add` draws it as usual): only its sections in zones and fields show
/// (`section_dock::fields_only`).
pub fn hidden(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    crate::section_dock::fields_only(ui, add);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The content of a tray dips below the room and rises again while one section closes and another opens: the
    /// scroll bar stays as it was and changes at most once, when the height is settled.
    #[test]
    fn the_scroll_bar_changes_once_per_change_of_the_content() {
        let view = 500.0;
        let run = |heights: &[f32]| {
            let mut b: Option<SteadyBar> = None;
            let mut shown = Vec::new();
            for (i, h) in heights.iter().enumerate() {
                let next = steady_bar(b, *h, view, false, i as f64 / 60.0);
                shown.push(next.shown);
                b = Some(next);
            }
            shown
        };
        let toggles = |s: &[bool]| s.windows(2).filter(|w| w[0] != w[1]).count();
        // shown, dips below the room and back above: always shown
        let s = run(&[600.0, 600.0, 480.0, 495.0, 520.0, 560.0, 560.0]);
        assert!(s.iter().all(|b| *b), "{s:?}");
        // shown, ends below the room: hidden once, at the end
        let s = run(&[600.0, 600.0, 560.0, 501.0, 499.0, 470.0, 470.0]);
        assert_eq!(toggles(&s), 1, "{s:?}");
        assert!(!s[6] && s[5], "hidden once the height is settled: {s:?}");
        // hidden, rises above, dips and rises again: shown once, at the end
        let s = run(&[480.0, 480.0, 510.0, 490.0, 530.0, 530.0]);
        assert_eq!(toggles(&s), 1, "{s:?}");
        assert!(s[5], "{s:?}");
        // a height that never settles still gets its bar after the wait
        let mut h: Vec<f32> = (0..90).map(|i| 520.0 + (i % 2) as f32 * 3.0).collect();
        h.insert(0, 480.0);
        let s = run(&h);
        assert!(!s[1] && *s.last().unwrap(), "{s:?}");
        // the slow end of an opening section: the height stands still for a frame (rounded) while it still opens
        let b = steady_bar(None, 600.0, view, false, 0.0);
        let b = steady_bar(Some(b), 520.0, view, true, 0.1);
        let b = steady_bar(Some(b), 499.6, view, true, 0.2);
        let b = steady_bar(Some(b), 499.6, view, true, 0.3);
        assert!(b.shown, "still opening: the bar stays");
        let b = steady_bar(Some(b), 499.6, view, false, 0.4);
        assert!(!b.shown, "settled: the bar follows");
    }
}
