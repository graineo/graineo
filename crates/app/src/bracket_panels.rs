//! The panels of the merge area for exposure brackets (`bracket.rs`): on the left the frames, dark to bright, on the
//! right what the merge is made with. They stand in the same frame as those of the focus stacks
//! (`merge_area_panels.rs`), with the same foot.

use eframe::egui;
use egui::Rect;
use std::rc::Rc;

use crate::area_tray::{AreaTray, PartOptions, Parts};
use crate::bracket::{self, Bracket, Plan, Shot};
use crate::hdr_paint;
use crate::merge_foot::{Clicked, Foot};
use crate::merge_kind::Kind;
use crate::panel_zones::Side;
use crate::{lr, App};

const ROW_H: f32 = 44.0;
const TICK_W: f32 = 24.0;
const STAR_W: f32 = 26.0;
const PICTURE: egui::Vec2 = egui::vec2(48.0, 32.0);

const LEVELS: [(hdr::ghost::Level, &str); 3] = [(hdr::ghost::Level::Off, "Aus"), (hdr::ghost::Level::Standard, "Standard"), (hdr::ghost::Level::Fine, "Fein")];
const LEVEL_TIPS: [&str; 3] = ["Alle Aufnahmen überall verrechnen (für ruhige Motive)", "Bewegte Stellen aus der Referenz, weich überblendet", "Jede Aufnahme einzeln dort ausschließen, wo sie abweicht"];
const OUTPUTS: [(hdr::fusion::Output, &str); 2] = [(hdr::fusion::Output::Linear, "Linear"), (hdr::fusion::Output::Fusion, "Fusion")];
const OUTPUT_TIPS: [&str; 2] = ["Szenenlinear, die Lichter bleiben über Weiß erhalten (für die eigene Entwicklung)", "Natürlicher Look: die Belichtungen werden überblendet, der Umfang auf 0 bis 1 verdichtet"];

/// "1/250", "2,5 s".
fn shutter(t: f64) -> String {
    use crate::menu::i18n::DeComma as _;
    if t < 0.5 { format!("1/{:.0}", 1.0 / t.max(1e-6)) } else { format!("{} s", ((t * 10.0).round() / 10.0).to_string().de_comma()) }
}

/// What was done to a row.
#[derive(Default)]
struct Row {
    tick: bool,
    star: bool,
    go: bool,
    down: bool,
    /// the pointer is on it
    over: bool,
}

fn row(ui: &mut egui::Ui, s: &Shot, current: bool, locked: Option<&str>, tex: Option<&egui::TextureHandle>) -> Row {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), ROW_H), egui::Sense::hover());
    let id = ui.id().with(("bracket-frame", s.file));
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    let tick = ui.interact(Rect::from_min_size(rect.min, egui::vec2(TICK_W, ROW_H)), id.with("tick"), egui::Sense::click());
    let star_at = Rect::from_min_max(egui::pos2(rect.right() - STAR_W, rect.top()), rect.max);
    let star = ui.interact(star_at, id.with("star"), if s.used { egui::Sense::click() } else { egui::Sense::hover() });
    let p = ui.painter();
    if current || resp.hovered() {
        p.rect_filled(rect, 0.0, lr::gray(if current { 0x34 } else { 0x22 }));
    }
    let faint = if locked.is_some() { 0.45 } else { 1.0 };
    let b = Rect::from_center_size(tick.rect.center(), egui::vec2(13.0, 13.0));
    p.rect_stroke(b, 0.0, egui::Stroke::new(1.0, if tick.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() }.gamma_multiply(faint)), egui::StrokeKind::Inside);
    if s.used {
        lr::paint_icon(p, b.shrink(1.0), lr::Icon::Check, lr::TEXT().gamma_multiply(faint));
    }
    let picture = Rect::from_min_size(egui::pos2(tick.rect.right() + 2.0, rect.center().y - PICTURE.y / 2.0), PICTURE);
    bracket::thumb(p, picture, tex, s.used);
    let left = picture.right() + 9.0;
    let color = if s.used { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
    let font = lr::semibold(lr::UI_SIZE);
    let title = lr::middle_ellipsis_font(p, &s.title(), &font, (star_at.left() - left - 4.0).max(20.0));
    let time = if s.lost { crate::tr("fehlt").to_string() } else { s.time.map(shutter).unwrap_or_default() };
    let two = !time.is_empty();
    p.text(egui::pos2(left, rect.center().y - if two { 8.0 } else { 0.0 }), egui::Align2::LEFT_CENTER, title, font, color);
    p.text(egui::pos2(left, rect.center().y + 8.0), egui::Align2::LEFT_CENTER, time, egui::FontId::proportional(lr::SMALL_SIZE), if s.lost { lr::STATE_WARN() } else { lr::TEXT_DIM() });
    if s.used {
        let c = if s.reference { lr::GOLD() } else if star.hovered() { lr::TEXT_STRONG() } else { lr::gray(0x5a) };
        lr::paint_icon(p, Rect::from_center_size(star_at.center(), egui::vec2(14.0, 14.0)), lr::Icon::Star, c.gamma_multiply(faint));
    }
    lr::hover_tip(ui, &tick, locked.unwrap_or(crate::tr(if s.used { "Aufnahme nicht benutzen" } else { "Aufnahme dazunehmen" })));
    if s.used {
        lr::hover_tip(ui, &star, locked.unwrap_or(crate::tr(if s.reference { "Referenz" } else { "Als Referenz nehmen" })));
    }
    lr::hover_tip(ui, &resp, &s.name);
    let free = locked.is_none();
    let down = resp.is_pointer_button_down_on() && !tick.contains_pointer() && !star.contains_pointer();
    Row { tick: free && tick.clicked() || free && resp.double_clicked(), star: free && star.clicked(), go: resp.clicked(), down, over: resp.contains_pointer() }
}

/// Heading of the frames with "+" at its right end. Returns the button.
fn frames_heading(ui: &mut egui::Ui, count: &str) -> Rect {
    let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
    let title = lr::caps(ui.painter(), crate::tr("Aufnahmen"), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
    let help = egui::pos2(line.left() + title.size().x + 15.0, line.center().y);
    ui.painter().galley(egui::pos2(line.left(), line.center().y - title.size().y / 2.0), title, lr::TEXT_STRONG());
    crate::help::question_mark(ui, help, ui.id().with("hdr-frames-help"), true, "Aufnahmen", "", &crate::help::HDR_FRAMES, "");
    ui.painter().text(egui::pos2(line.right() - 30.0, line.center().y), egui::Align2::RIGHT_CENTER, count, egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
    Rect::from_min_size(egui::pos2(line.right() - 24.0, line.top()), egui::vec2(24.0, 24.0))
}

impl App {
    /// "HDR · Fokus": what the photos at hand become. (What is merged is what it is, and has no such choice.)
    pub(crate) fn merge_kind_part(&mut self, ui: &mut egui::Ui, parts: &Parts, kind: Kind) {
        let mut k = kind;
        parts.part(ui, "kind", "Art", PartOptions { modified: false, open_at_start: true }, |ui| {
            lr::segmented_full(ui, &mut k, &[(Kind::Hdr, "HDR"), (Kind::Focus, "Fokus")]);
        });
        if k != kind {
            self.merge_series_becomes(k);
        }
    }

    /// The home fach: series and frames.
    pub(crate) fn bracket_left(&mut self, ui: &mut egui::Ui, b: &Rc<Bracket>) {
        let count = crate::dialog::count(b.shots.len(), crate::tr("Aufnahme"), crate::tr("Aufnahmen"));
        let facts = self.bracket_enough(b);
        let mut places = None;
        let mut enough = |ui: &mut egui::Ui| places = crate::bracket_origin::card(ui, &facts);
        let tray = self.merge_back_button(AreaTray::new("merge", "Zusammenfügen", &[]));
        let out = tray.state_counted(&b.info.name, &count).top_block().side(Side::Left).show_with(
            ui,
            &mut 0,
            self,
            |ui, app| {
                app.merge_series_card(ui);
                let (n, used) = (b.shots.len(), b.used());
                let count = if used == n { n.to_string() } else { crate::trf!("{a} von {b}", a = used, b = n) };
                let plus = frames_heading(ui, &count);
                ui.scope_builder(egui::UiBuilder::new().max_rect(plus), |ui| app.merge_add_button(ui));
            },
            Some(&mut enough as &mut dyn FnMut(&mut egui::Ui)),
            |ui, _, _, app| app.bracket_frames(ui, b),
        );
        if out.back {
            self.merge_back_clicked();
            return;
        }
        if let Some(p) = places {
            self.bracket_places(p);
        }
    }

    /// "Mehr …" under the list of series: where the results go and what they are called by.
    pub(crate) fn merge_series_more(&mut self, ui: &mut egui::Ui) {
        if !self.merge_area.series.entries.iter().any(|s| s.open()) {
            return;
        }
        ui.add_space(4.0);
        let open = self.merge_area.bracket.more;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 22.0), egui::Sense::click());
        let color = if resp.hovered() { lr::TEXT() } else { lr::TEXT_DIM() };
        lr::paint_icon(ui.painter(), Rect::from_center_size(egui::pos2(rect.left() + 6.0, rect.center().y), egui::vec2(10.0, 10.0)), if open { lr::Icon::CaretDown } else { lr::Icon::CaretRight }, color);
        ui.painter().text(egui::pos2(rect.left() + 17.0, rect.center().y), egui::Align2::LEFT_CENTER, crate::tr("Mehr …"), egui::FontId::proportional(lr::UI_SIZE), color);
        if resp.clicked() {
            self.merge_area.bracket.more = !open;
        }
        if !open {
            return;
        }
        ui.add_space(4.0);
        let was = crate::hdr_ui::stack_setting();
        let mut on = was;
        lr::switch_label(ui, &mut on, "Ergebnis in den Stapel legen");
        if on != was {
            crate::hdr_ui::set_stack_setting(on);
        }
        if self.merge_area.series.open_brackets() > 0 {
            ui.add_space(6.0);
            crate::focus_panel::small(ui, crate::tr("Stichwort für das Ergebnis"));
            let text = self.merge_area.bracket.keyword.get_or_insert_with(crate::hdr_ui::keyword_setting);
            let width = lr::visible_width(ui);
            let r = lr::edit_field(ui, egui::TextEdit::singleline(text).desired_width(width).hint_text(crate::tr("leer = keins")));
            if r.lost_focus() {
                crate::hdr_ui::set_keyword_setting(text.trim());
            }
        }
    }

    fn bracket_frames(&mut self, ui: &mut egui::Ui, b: &Rc<Bracket>) {
        let locked = b.frames_locked();
        let mut missing = Vec::new();
        let (mut held, at) = (None, self.merge_area.bracket.at);
        // (a frame that is not in the library: as shot, with one gain for all; the others keep the picture they had before
        // the merge)
        let shot = if b.open() || b.info.pending || b.shots.iter().all(|s| s.file > 0) { Vec::new() } else { hdr_paint::frame_thumbs(ui.ctx(), &b.info, self.current.as_ref().map_or(0, |c| develop::geometry::quarters(&crate::Settings::default(), c.loaded.cal.orientation))) };
        ui.spacing_mut().item_spacing.y = 0.0;
        // the way out of a change of the frames that was cancelled or failed: back to those of the picture shown (above
        // the frames, which are locked until then: below them it would be out of sight)
        if !b.info.in_step && !b.info.busy && !b.locked() {
            let r = lr::secondary_button_full(ui, None, "Auswahl zurücknehmen");
            lr::hover_tip(ui, &r, crate::tr("Das Rezept nimmt wieder die Aufnahmen des gezeigten Bildes; danach lässt sich die Liste wieder ändern"));
            self.merge_area.bracket.clicks.restore = r.clicked();
            ui.add_space(6.0);
        }
        for s in &b.shots {
            let kept = Some(s.file).filter(|f| *f > 0).and_then(|f| self.lib.thumbnail_or_note(f, &mut missing));
            let tex = kept.or_else(|| s.source.and_then(|i| shot.get(i).cloned()));
            let current = s.file == at && self.merge_area.look == crate::merge_area::Look::Frame;
            let did = row(ui, s, current, locked.as_deref(), tex.as_ref());
            if did.down {
                held = Some(s.file);
            }
            if did.over {
                self.merge_area.bracket.row = Some(s.file);
            }
            if did.tick {
                self.bracket_toggle(s.file);
            } else if did.star {
                self.bracket_refer_to(s.file);
            } else if did.go && self.merge_area.bracket.held().is_none() {
                self.bracket_go(s.file);
            }
        }
        self.merge_area.bracket.hold(held);
        self.lib.request_thumbnails(&missing);
        ui.add_space(8.0);
        let mut align = b.plan.as_ref().map_or_else(|| hdr_paint::held(ui.ctx(), &b.info).1.align, |p| p.settings.align);
        let was = align;
        let why = b.locked().then(|| hdr_paint::locked_text(&b.info));
        lr::locked(ui, why.as_deref(), |ui| {
            let r = lr::switch_label(ui, &mut align, "Ausrichten");
            lr::hover_tip(ui, &r, crate::tr("Gleicht Verschiebung, Drehung und Maßstab zwischen den Aufnahmen aus"));
        });
        ui.add_space(4.0);
        if align != was {
            match &b.plan {
                Some(p) => self.bracket_plan(Plan { settings: hdr::Settings { align, ..p.settings.clone() }, ..p.clone() }),
                None => self.merge_area.bracket.clicks.align = Some(align),
            }
        }
    }

    /// The right fach.
    pub(crate) fn bracket_right(&mut self, ui: &mut egui::Ui, b: &Rc<Bracket>) {
        let refused = b.open().then(|| self.merge_area.series.current().and_then(|c| c.refusal())).flatten();
        let foot = Foot::of(&b.info, b.open(), refused, false, self.merge_series_discardable());
        let mut did = Clicked::default();
        let (merged, open) = (["Zurücksetzen", "Aufnahmen zeigen", "HDR entfernen (Quellen bleiben)"], ["Zurücksetzen", "Für alle offenen HDR-Reihen übernehmen"]);
        let menu: &[&'static str] = if !b.open() { &merged } else { &open[..if self.merge_area.series.open_brackets() > 1 { 2 } else { 1 }] };
        let out = AreaTray::new("merge-right", "HDR", &[]).state("", false).menu(menu).side(Side::Right).show_with(ui, &mut 0, self, |_, _| {}, Some(&mut |ui: &mut egui::Ui| foot.show(ui, &mut did)), |ui, _, parts, app| {
            if b.open() {
                app.merge_kind_part(ui, parts, Kind::Hdr);
            }
            app.bracket_right_body(ui, parts, b);
        });
        self.merge_foot_clicked(did, |app| app.merge_area.bracket.clicks.recompute = true);
        match out.menu {
            Some(0) => match &b.plan {
                Some(p) => self.bracket_plan(Plan { settings: hdr::Settings::new_merge(), ..p.clone() }),
                None if !b.locked() => self.merge_area.bracket.clicks.reset = true,
                None => {}
            },
            Some(1) if b.open() => self.merge_area.series.plan_for_all(),
            Some(1) => {
                self.merge_back_drop();
                if let Some(image) = self.active_photo() {
                    let mut actions = Vec::new();
                    self.lib.show_sources(image, &mut actions);
                    self.library_actions(actions);
                }
            }
            Some(2) => {
                let mut actions = Vec::new();
                self.lib.remove_merge(b.info.file, &mut actions);
                self.library_actions(actions);
            }
            _ => {}
        }
    }

    fn bracket_right_body(&mut self, ui: &mut egui::Ui, parts: &Parts, b: &Rc<Bracket>) {
        let now = b.plan.as_ref().map_or_else(|| hdr_paint::held(ui.ctx(), &b.info).1, |p| p.settings.clone());
        let mut s = now.clone();
        let locked = b.locked().then(|| hdr_paint::locked_text(&b.info));
        let start = hdr::Settings::new_merge();
        let part = |modified| PartOptions { modified, open_at_start: true };
        let reset = parts.part(ui, "motion", "Bewegung", part(now.ghost != start.ghost), |ui| {
            lr::locked(ui, locked.as_deref(), |ui| lr::segmented_full_with_tips(ui, &mut s.ghost, &LEVELS, &LEVEL_TIPS));
            if !b.open() {
                ui.add_space(6.0);
                let off = (now.ghost == hdr::ghost::Level::Off).then(|| crate::tr("Bewegung ist aus"));
                let mut on = hdr_paint::motion_shown(ui.ctx()) && off.is_none();
                let was = on;
                lr::locked(ui, off, |ui| {
                    let r = lr::switch_label(ui, &mut on, "Erkannte Bewegung zeigen");
                    lr::hover_tip(ui, &r, crate::tr("Färbt die Stellen ein, an denen eine Aufnahme abweicht"));
                });
                if on != was {
                    hdr_paint::show_motion(ui.ctx(), on);
                    self.merge_area.look = crate::merge_area::Look::Result;
                }
            }
        });
        if reset {
            s.ghost = start.ghost;
        }
        if !b.open() {
            let reset = parts.part(ui, "areas", "Korrekturen", part(!now.regions.is_empty()), |ui| {
                lr::locked(ui, locked.as_deref(), |ui| self.bracket_areas(ui, b));
            });
            if reset && locked.is_none() {
                self.merge_area.bracket.clicks.no_areas = true;
            }
        }
        let mut strength = None;
        let reset = parts.part(ui, "output", "Ausgabe", part(now.output != start.output), |ui| {
            lr::locked(ui, locked.as_deref(), |ui| {
                lr::segmented_full_with_tips(ui, &mut s.output, &OUTPUTS, &OUTPUT_TIPS);
                ui.add_space(4.0);
                strength = hdr_paint::strength_slider(ui, &now, &b.info);
            });
            if !b.open() {
                if let Some(i) = self.shown_merged().map(|m| m.0) {
                    crate::hdr_output_ui::section(ui, &mut self.entries[i].settings, true);
                }
            }
        });
        if reset {
            s.output = start.output;
        }
        match &b.plan {
            Some(p) => {
                if let Some(v) = strength {
                    let k = (v / 100.0).clamp(0.0, 1.0) as f32;
                    match s.output {
                        hdr::fusion::Output::Fusion => s.fusion_strength = k,
                        hdr::fusion::Output::Linear => s.auto_tone = Some(hdr::AutoTone { strength: k, applied: None }),
                    }
                }
                if s != now {
                    self.bracket_plan(Plan { settings: s, ..p.clone() });
                }
            }
            None if locked.is_none() => {
                let c = &mut self.merge_area.bracket.clicks;
                c.ghost = (s.ghost != now.ghost).then_some(s.ghost);
                c.output = (s.output != now.output).then_some(s.output);
                c.strength = strength;
            }
            None => {}
        }
        let mut lines: Vec<String> = locked.into_iter().collect();
        if b.info.offline {
            lines.push(crate::tr("Referenzaufnahme nicht erreichbar: Objektivkorrektur vereinfacht").to_string());
        }
        let names: Vec<String> = (0..b.info.sources.len()).map(|i| b.shots.iter().find(|s| s.source == Some(i)).map_or_else(|| (i + 1).to_string(), Shot::title)).collect();
        // (the steps between the frames are told by the card "Reihe" and the ruler)
        lines.extend(b.info.warnings.iter().filter(|w| !matches!(w, hdr::Warning::LargeGap { .. })).map(|w| crate::hdr_ui::warning_text(w, &names)));
        if !lines.is_empty() {
            parts.part(ui, "notes", "Hinweise", part(false), |ui| lines.into_iter().for_each(|l| crate::focus_panel::small(ui, l)));
        }
    }

    /// The brush and the list of the corrected places.
    fn bracket_areas(&mut self, ui: &mut egui::Ui, b: &Rc<Bracket>) {
        let ctx = ui.ctx().clone();
        self.bracket_place_tools(ui, b);
        let mut t = hdr_paint::brush(&ctx);
        if t.on {
            ui.add_space(6.0);
            lr::segmented_full(ui, &mut t.erase, &[(false, "Hinzufügen"), (true, "Verkleinern")]);
            let r = ui.scope(|ui| lr::slider_plain_log_f32(ui, "Größe", &mut t.size, 4.0..=150.0, 24.0, 1.0));
            let probe = ui.interact(r.response.rect, ui.scope_id().with("brush_size_tip"), egui::Sense::hover());
            let keys = |id| crate::shortcuts::display(id);
            lr::hover_tip(ui, &probe, &crate::trf!("Pinselgröße, bleibt beim Zoomen auf dem Bildschirm gleich ({a} kleiner, {b} größer, {c})", a = keys("brush_smaller"), b = keys("brush_larger"), c = keys("brush_wheel_size")));
            if t.selected.is_some() && lr::secondary_button(ui, None, "Neuer Bereich").clicked() {
                (t.selected, t.erase) = (None, false);
            }
            hdr_paint::set_brush(&ctx, t);
        }
        ui.add_space(6.0);
        let areas = hdr_paint::held(&ctx, &b.info).1.regions;
        if areas.is_empty() {
            crate::focus_panel::small(ui, crate::tr("Keine").to_string());
        }
        for (i, a) in areas.iter().enumerate() {
            let from = crate::bracket_place::names(b, &a.frames());
            let (rect, _) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 28.0), egui::Sense::hover());
            let id = ui.id().with(("bracket-area", i));
            let resp = ui.interact(rect, id, egui::Sense::click());
            let hidden = hdr_paint::area_hidden(&ctx, i);
            if t.selected == Some(i) || resp.hovered() {
                ui.painter().rect_filled(rect, 0.0, lr::gray(if t.selected == Some(i) { 0x34 } else { 0x22 }));
            }
            ui.painter().text(rect.left_center() + egui::vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, crate::trf!("Aus {a}", a = from), egui::TextStyle::Body.resolve(ui.style()), if hidden { lr::TEXT_DIM() } else { lr::TEXT() });
            let mut button = |right: f32, icon, tip: &str| {
                let at = Rect::from_min_size(egui::pos2(rect.right() - right, rect.top() + 2.0), egui::vec2(24.0, 24.0));
                let r = lr::ghost_icon_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(at).id_salt((i, tip))), icon, 24.0, 13.0, false, true);
                lr::hover_tip(ui, &r, crate::tr(tip));
                r.clicked()
            };
            let eye = button(50.0, if hidden { lr::Icon::EyeSlash } else { lr::Icon::Eye }, if hidden { "Bereich wieder einsetzen" } else { "Bereich ausblenden (vorher sehen)" });
            let delete = button(26.0, lr::Icon::X, "Bereich löschen");
            let c = &mut self.merge_area.bracket.clicks;
            if eye {
                c.eye = Some(i);
            } else if delete {
                c.delete = Some(i);
            } else if resp.clicked() {
                self.merge_area.look = crate::merge_area::Look::Result;
                t.selected = if t.selected == Some(i) { None } else { Some(i) };
                (t.on, t.again) = (true, a.frames().len() > 1);
                hdr_paint::set_brush(&ctx, t);
            }
        }
    }
}
