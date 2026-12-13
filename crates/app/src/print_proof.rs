//! Printer profile and soft proof in the module Print: the list of the system's printer profiles (read once in the
//! background), the soft proof of the page preview (the page shown, rendered by the print's own page computation at the
//! screen's resolution and taken through the printer profile, [`print::icc::proof_for`]) and its switches in the middle
//! under the page.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use eframe::egui;
use print::icc::PrinterProfile;
use print::layout::Layout;
use print::template::ColorMode;

use crate::{lr, App};

/// A profile as listed: shown name and path.
#[derive(Clone, Debug)]
pub(super) struct Listed {
    pub name: String,
    pub path: String,
    /// printer model of a driver's profile (`print::icc::model_of`)
    pub model: Option<String>,
}

/// A page (or a tile of it) being computed: what for, its cancel flag and the channel of its result.
struct Job {
    key: String,
    base: String,
    tile: Option<(i64, i64)>,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Page, String>>,
}

/// A computed page or tile: plain and (with a printer profile) with the colours outside the printable range marked,
/// and how long it took.
struct Page {
    plain: egui::ColorImage,
    marked: Option<egui::ColorImage>,
    seconds: f64,
}

/// A computed page or tile on screen, when it arrived (it fades in over [`FADE`]) and was last shown.
struct Shown {
    key: String,
    base: String,
    plain: egui::TextureHandle,
    marked: Option<egui::TextureHandle>,
    arrived: f64,
    used: f64,
}

impl Shown {
    fn texture(&self, gamut: bool) -> egui::TextureId {
        self.marked.as_ref().filter(|_| gamut).unwrap_or(&self.plain).id()
    }
}

/// What the page view draws over the draft page (library previews): the page at the screen's resolution, the tiles of
/// the 1:1 view (rect in page pixels), each with its opacity (fading in).
pub(super) struct PageView {
    pub full: Option<(egui::TextureId, f32)>,
    pub tiles: Vec<(egui::TextureId, [i64; 4], f32)>,
    /// the draft page is fully covered: no need to draw it
    pub covered: bool,
}

/// Side of a tile of the 1:1 view in page pixels.
pub(super) const TILE: i64 = 1024;
/// Most tiles kept (as textures, 4 MB each).
const MAX_TILES: usize = 32;
/// Fade of a sharp page over the draft.
const FADE: f64 = 0.25;

/// 16-bit RGB in the page space → 8-bit sRGB for the screen.
fn to_screen8(data: &[u16], space: graineo_color::Space) -> Vec<u8> {
    use rayon::prelude::*;
    if space == graineo_color::Space::Srgb {
        return data.par_iter().map(|&v| ((v as u32 + 128) / 257) as u8).collect();
    }
    let m = graineo_color::matrix(space, graineo_color::Space::Srgb).unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let lin: Vec<f32> = (0..65536u32).step_by(16).map(|i| space.decode(i as f32 / 65535.0)).collect();
    let enc: Vec<u8> = (0..4096u32).map(|i| (graineo_color::Space::Srgb.encode(i as f32 / 4095.0) * 255.0).round() as u8).collect();
    let mut out = vec![0u8; data.len()];
    out.par_chunks_mut(3).zip(data.par_chunks(3)).for_each(|(o, p)| {
        let q = graineo_color::pixel(m, [lin[p[0] as usize >> 4], lin[p[1] as usize >> 4], lin[p[2] as usize >> 4]]);
        for c in 0..3 {
            o[c] = enc[(q[c].clamp(0.0, 1.0) * 4095.0).round() as usize];
        }
    });
    out
}

#[derive(Default)]
pub(super) struct SoftProof {
    /// switched on (session)
    pub on: bool,
    /// the soft proof is in what is computed (switched on and a printer profile chosen)
    proofing: bool,
    /// show the paper's white (and black)
    pub paper_white: bool,
    /// mark colours outside the printable range
    pub gamut: bool,
    /// printer profiles of the system (`None` until read)
    pub listed: Option<Vec<Listed>>,
    listed_rx: Option<mpsc::Receiver<(Vec<Listed>, Vec<String>)>>,
    /// the printers set up in the system (CUPS queue names, the default first), read with the profiles
    pub installed: Vec<String>,
    job: Option<Job>,
    shown: Option<Shown>,
    /// tiles of the 1:1 view, by key (state, ppi, tile)
    tiles: std::collections::HashMap<String, Shown>,
    /// the key wanted and since when (a new job starts once it stayed the same for [`SETTLE`])
    wanted: Option<(String, f64)>,
    /// developed photos kept between proofs of the same settings
    sources: Arc<crate::print_job::SourceCache>,
    /// the photos' part of the key, per layout and page (built only when the layout changes)
    photo_key: Option<(usize, usize, String)>,
    /// time of the last proofed page (log, report)
    pub seconds: Option<f64>,
    /// error of the last proof (shown under the switches)
    pub error: Option<String>,
}

/// A changed key waits this long before its proof starts (sliders, typing): once per settled state.
const SETTLE: f64 = 0.25;

impl SoftProof {
    /// Is the sharp page (or a tile) being computed for what is shown (or about to start)?
    pub fn computing(&self) -> bool {
        self.job.is_some() || self.wanted.is_some()
    }
}

/// What `ColorOptions::printer` holds for a printer set up in the system (queue `queue`): the profile model it matches,
/// else its name as shown (no profiles: printed by the printer).
pub(super) fn printer_key(listed: &[Listed], queue: &str) -> String {
    listed.iter().filter_map(|l| l.model.as_deref()).find(|m| !print::icc::generic_model(m) && print::icc::printer_matches(queue, m)).map_or_else(|| print::icc::display_name(queue), str::to_string)
}

/// The profile of printer `model` that suits the paper (`glossy`: Glanz, else Matt), from the listed profiles.
pub(super) fn auto_profile<'a>(listed: &'a [Listed], model: &str, glossy: bool) -> Option<&'a Listed> {
    let own: Vec<&Listed> = listed.iter().filter(|l| l.model.as_deref() == Some(model)).collect();
    let names: Vec<&str> = own.iter().map(|l| l.name.as_str()).collect();
    print::icc::pick_for_media(&names, glossy).map(|i| own[i])
}

impl App {
    /// Read the printer profiles of the system once, in the background.
    pub(super) fn print_profiles_poll(&mut self, ctx: &egui::Context) {
        let sp = &mut self.print_room.proof;
        if let Some(rx) = &sp.listed_rx {
            if let Ok((v, installed)) = rx.try_recv() {
                // the system's default printer chosen for a page still printed "by the printer"
                let c = &mut self.print_room.t.job.color;
                if c.mode == ColorMode::PrinterManaged && c.printer.is_none() && c.profile.is_none() {
                    if let Some(q) = installed.first() {
                        c.printer = Some(printer_key(&v, q));
                    }
                }
                // test hook (own data folder only): GRAINEO_PRINT_PRINTER=<model> chooses that printer
                if let Some(m) = engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_PRINT_PRINTER").ok()) {
                    self.print_room.t.job.color.printer = Some(m);
                }
                let sp = &mut self.print_room.proof;
                sp.listed = Some(v);
                sp.installed = installed;
                sp.listed_rx = None;
            }
            return;
        }
        if sp.listed.is_none() {
            let (tx, rx) = mpsc::channel();
            sp.listed_rx = Some(rx);
            let ctx = ctx.clone();
            sysdirs::thread::spawn(move || {
                pools::platform::set_priority(pools::platform::Priority::Background);
                let v = print::icc::printer_profiles(&print::icc::profile_folders())
                    .into_iter()
                    .map(|p| Listed { model: print::icc::model_of(&p.path, &p.name), name: p.name, path: p.path.display().to_string() })
                    .collect();
                let _ = tx.send((v, print::icc::installed_printers()));
                ctx.request_repaint();
            });
        }
    }

    /// The sharp page view of page `page` of `l`: the page rendered by the print's own page computation
    /// ([`crate::print_job::render_page`]: full development, Lanczos, output sharpening as far as the screen shows it)
    /// at `fit_ppi` (the page's resolution on screen), or at 1:1 (`zoom`: the print's ppi and the visible part in page
    /// pixels) as tiles of [`TILE`] pixels, only those in view. With the soft proof switched on it goes page → printer →
    /// screen ([`print::icc::proof_for`]), otherwise page space → screen. Computed once per state of the settings, in
    /// the background, one page or tile at a time (a running one for an older state is cancelled); never blocks the
    /// drawing. The developed photos are kept for all of them ([`crate::print_job::SourceCache`]).
    pub(super) fn print_page_view(&mut self, ctx: &egui::Context, l: &Layout, page: usize, fit_ppi: f64, zoom: Option<(f64, [i64; 4])>) -> PageView {
        let c = self.print_room.t.job.color.clone();
        let profile = c.profile.clone().filter(|_| c.mode == ColorMode::Profile && self.print_room.proof.on);
        self.print_room.proof.proofing = profile.is_some();
        // the photos' part: their files and settings (only rebuilt when the layout or the page changes)
        let lp = l as *const Layout as usize;
        if self.print_room.proof.photo_key.as_ref().is_none_or(|(p, pg, _)| *p != lp || *pg != page) {
            let film = self.print_room.film.clone();
            let mut v = String::new();
            if let Some(pg) = l.pages.get(page) {
                for pl in &pg.photos {
                    let Some(rp) = self.print_room.photos.get(pl.photo) else { continue };
                    if let Some(e) = self.entries.get(rp.pos).filter(|e| e.image == rp.image) {
                        let mut st = e.settings.clone();
                        if let Some(f) = &film {
                            st.film = f.clone();
                        }
                        v.push_str(&format!("{}|{}|{};", e.path.display(), e.loaded, serde_json::to_string(&st).unwrap_or_default()));
                    }
                }
            }
            self.print_room.proof.photo_key = Some((lp, page, v));
        }
        let t = &self.print_room.t;
        let sp = &self.print_room.proof;
        let colour = match &profile {
            Some(path) => format!("{path}|{:?}|{}|{}", c.intent, c.black_point, sp.paper_white),
            None => "screen".to_string(),
        };
        // everything but the resolution and the part: the ppi (from the template) and sharpening are in `to_json`
        let base = format!("{colour}|{page}|{}|{}|{}|{}", l.fingerprint(), t.to_json(), sp.photo_key.as_ref().map_or("", |k| k.2.as_str()), self.print_room.unprintable.map_or(String::new(), |u| format!("{u:?}")));
        let full_key = format!("{base}|{fit_ppi}");
        let now = ctx.input(|i| i.time);
        let sp = &mut self.print_room.proof;
        // the result of the running job
        if let Some(job) = &sp.job {
            match job.rx.try_recv() {
                Ok(r) => {
                    let done = sp.job.take().expect("job");
                    match r {
                        Ok(p) if done.base == base => {
                            let name = if done.tile.is_some() { "print-tile" } else { "print-page" };
                            let opt = if done.tile.is_some() { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
                            let plain = ctx.load_texture(name, p.plain, opt);
                            let marked = p.marked.map(|m| ctx.load_texture(format!("{name}-marked"), m, opt));
                            let shown = Shown { key: done.key.clone(), base: done.base, plain, marked, arrived: now, used: now };
                            sp.seconds = Some(p.seconds);
                            sp.error = None;
                            match done.tile {
                                Some((x, y)) => {
                                    engine::log(&format!("print: page {} tile {x},{y} at 1:1 in {:.2} s", page + 1, p.seconds));
                                    sp.tiles.insert(done.key, shown);
                                }
                                None => {
                                    engine::log(&format!("print: sharp page {} at {fit_ppi:.0} ppi{} in {:.2} s", page + 1, if profile.is_some() { " (soft proof)" } else { "" }, p.seconds));
                                    sp.shown = Some(shown);
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(e) if done.base == base && !done.cancel.load(Ordering::SeqCst) => sp.error = Some(e),
                        Err(_) => {}
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => sp.job = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        // what is shown: the page at the screen's resolution (also under the 1:1 tiles while they come), the tiles
        let fade = |s: &Shown| ((now - s.arrived) / FADE).clamp(0.0, 1.0) as f32;
        let gamut = sp.gamut && profile.is_some();
        let full = sp.shown.as_ref().filter(|s| s.base == base && (zoom.is_some() || s.key == full_key)).map(|s| (s.texture(gamut), fade(s)));
        sp.tiles.retain(|_, s| s.base == base);
        let mut tiles = Vec::new();
        let mut missing = Vec::new();
        let mut covered = full.is_some_and(|f| f.1 >= 1.0);
        if let Some((ppi, vis)) = zoom {
            let mut all = true;
            for ty in vis[1].div_euclid(TILE)..=(vis[3] - 1).div_euclid(TILE) {
                for tx in vis[0].div_euclid(TILE)..=(vis[2] - 1).div_euclid(TILE) {
                    let key = format!("{base}|{ppi}|{tx}|{ty}");
                    match sp.tiles.get_mut(&key) {
                        Some(s) => {
                            s.used = now;
                            let a = fade(s);
                            all &= a >= 1.0;
                            tiles.push((s.texture(gamut), [tx * TILE, ty * TILE, (tx + 1) * TILE, (ty + 1) * TILE], a));
                        }
                        None => {
                            all = false;
                            missing.push((key, tx, ty));
                        }
                    }
                }
            }
            covered |= all;
            // nearest to the middle of the view first
            let (cx, cy) = ((vis[0] + vis[2]) / 2, (vis[1] + vis[3]) / 2);
            missing.sort_by_key(|(_, x, y)| (x * TILE + TILE / 2 - cx).pow(2) + (y * TILE + TILE / 2 - cy).pow(2));
            if sp.tiles.len() > MAX_TILES {
                let mut by_use: Vec<(f64, String)> = sp.tiles.iter().map(|(k, s)| (s.used, k.clone())).collect();
                by_use.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (_, k) in by_use.into_iter().take(sp.tiles.len() - MAX_TILES) {
                    sp.tiles.remove(&k);
                }
            }
        }
        if full.is_some_and(|f| f.1 < 1.0) || tiles.iter().any(|t| t.2 < 1.0) {
            ctx.request_repaint();
        }
        let view = PageView { full, tiles, covered };
        // the next thing to compute: the visible tiles at 1:1, otherwise the page
        let next: Option<(String, Option<(i64, i64)>)> = match zoom {
            Some(_) => missing.first().map(|(k, x, y)| (k.clone(), Some((*x, *y)))),
            None => sp.shown.as_ref().is_none_or(|s| s.key != full_key).then(|| (full_key.clone(), None)),
        };
        // another state: cancel what runs for an older one
        if sp.job.as_ref().is_some_and(|j| j.base != base || (zoom.is_none() && j.tile.is_some()) || (zoom.is_some() && j.tile.is_none())) {
            if let Some(j) = &sp.job {
                j.cancel.store(true, Ordering::SeqCst);
            }
        }
        let Some((key, tile)) = next.filter(|_| !l.pages.is_empty()) else {
            sp.wanted = None;
            return view;
        };
        if sp.error.is_some() && sp.wanted.as_ref().is_some_and(|(k, _)| *k == base) && sp.job.is_none() {
            // failed for this state: not again until something changes
            return view;
        }
        match &sp.wanted {
            Some((k, _)) if *k == base => {}
            _ => {
                sp.wanted = Some((base.clone(), now));
                sp.error = None;
            }
        }
        let since = sp.wanted.as_ref().map_or(now, |w| w.1);
        if sp.job.is_some() || now - since < SETTLE {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
            return view;
        }
        // start: the request as the print makes it, only for this page
        let page_info = self.print_page_info();
        let mut photos = match self.print_job_photos() {
            Ok(v) => v,
            Err(name) => {
                self.print_room.proof.error = Some(crate::trf!("{name}: nicht mehr in der Liste", name = name));
                return view;
            }
        };
        let previews = self.print_draft_previews(&mut photos);
        let room = &self.print_room;
        let fixed = super::fixed_cells(&room.t, &room.photos);
        let req = crate::print_job::Request { template: room.t.clone(), photos, unprintable: room.unprintable, page_info, destination: crate::print_job::Destination::File(Default::default()), previews, fixed };
        let sp = &mut self.print_room.proof;
        // keep only the developed photos of this page's state
        let keep: Vec<String> = req.photos.iter().map(|p| crate::print_job::source_key(p, &req.template)).collect();
        if let Ok(mut c) = sp.sources.lock() {
            if c.len() > 64 {
                c.retain(|k, _| keep.contains(k));
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        sp.job = Some(Job { key, base, tile, cancel: cancel.clone(), rx });
        let sources = sp.sources.clone();
        let (intent, bpc, paper_white) = (c.intent, c.black_point, sp.paper_white);
        let (ppi, region) = match (zoom, tile) {
            (Some((ppi, _)), Some((x, y))) => (ppi, Some([x * TILE, y * TILE, (x + 1) * TILE, (y + 1) * TILE])),
            _ => (fit_ppi, None),
        };
        let ctx = ctx.clone();
        sysdirs::thread::Builder::new()
            .name("print-page-view".into())
            .spawn(move || {
                pools::platform::set_priority(pools::platform::Priority::UserInitiated);
                let t0 = sysdirs::clock::Instant::now();
                let r = (|| -> Result<Page, String> {
                    let space = crate::print_job::space(&req.template);
                    let proof = match &profile {
                        Some(path) => {
                            let printer = PrinterProfile::load(std::path::Path::new(path))?;
                            Some(print::icc::proof_for(&space.profile(), &|x| space.decode(x), &|x| space.encode(x), &printer, intent, bpc, paper_white)?)
                        }
                        None => None,
                    };
                    let img = crate::print_job::render_region(&req, page, ppi, region, &cancel, &sources)?;
                    if cancel.load(Ordering::SeqCst) {
                        return Err(String::new());
                    }
                    let size = [img.width.max(1), img.height.max(1)];
                    if img.width == 0 || img.height == 0 {
                        return Ok(Page { plain: egui::ColorImage::new(size, vec![egui::Color32::TRANSPARENT]), marked: None, seconds: t0.elapsed().as_secs_f64() });
                    }
                    let (plain, marked) = match proof {
                        Some(proof) => {
                            let (plain, marked) = proof.apply16_to8(&img.data);
                            (plain, Some(egui::ColorImage::from_rgb(size, &marked)))
                        }
                        None => (to_screen8(&img.data, space), None),
                    };
                    Ok(Page { plain: egui::ColorImage::from_rgb(size, &plain), marked, seconds: t0.elapsed().as_secs_f64() })
                })();
                let _ = tx.send(r);
                ctx.request_repaint();
            })
            .expect("print page view thread");
        view
    }

    /// The switches of the soft proof, in the middle under the page.
    pub(super) fn print_proof_bar(&mut self, ui: &mut egui::Ui) {
        let r = lr::switch_label(ui, &mut self.print_room.zoom, crate::tr("1:1"));
        lr::hover_tip(ui, &r, "Seite in Druckauflösung zeigen (Z, Klick auf die Seite): ein Druckpixel je Bildschirmpixel, verschieben durch Ziehen, Mausrad oder Trackpad");
        ui.add_space(14.0);
        let c = &self.print_room.t.job.color;
        let available = c.mode == ColorMode::Profile && c.profile.is_some();
        let sp = &mut self.print_room.proof;
        let mut on = sp.on && available;
        // without a printer profile the switch stays clickable: a click shows where the profile is chosen (Ausgabe →
        // Farbe, opened and highlighted) instead of switching the soft proof on (user: a locked switch was a riddle)
        let r = lr::switch_label(ui, &mut on, crate::tr("Softproof"));
        lr::hover_tip(ui, &r, if available { "Zeigt die Seite so, wie der Drucker sie mit dem gewählten Profil wiedergibt" } else { "Softproof braucht ein Druckerprofil: Klick zeigt die Wahl unter Ausgabe → Drucker" });
        // test hook (own data folder only): GRAINEO_PRINT_REVEAL=<s> asks for the printer choice once after s seconds
        let now = ui.input(|i| i.time);
        static TEST_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let test = engine::env::var_os("GRAINEO_DATA_DIR").is_some()
            && engine::env::var("GRAINEO_PRINT_REVEAL").ok().and_then(|v| v.parse::<f64>().ok()).is_some_and(|t| now >= t)
            && !TEST_DONE.swap(true, std::sync::atomic::Ordering::Relaxed);
        if test {
            super::panels::reveal_color(now);
        }
        if available {
            sp.on = on;
        } else {
            if r.clicked() {
                super::panels::reveal_color(now);
            }
            // the hint only where it fits whole (a narrow window, a large UI size): the switch's tooltip says the same
            let hint_text = egui::RichText::new(crate::tr("Druckerprofil wählen")).color(lr::TEXT_DIM()).small();
            let hint_w = egui::WidgetText::from(hint_text.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Small).size().x;
            if ui.available_width() >= hint_w + 6.0 {
                ui.add_space(6.0);
                let hint = ui.label(hint_text);
                lr::hover_tip(ui, &hint, "Softproof braucht ein Druckerprofil: Klick zeigt die Wahl unter Ausgabe → Drucker");
            }
        }
        if sp.on && available {
            ui.add_space(10.0);
            let r = lr::switch_label(ui, &mut sp.paper_white, crate::tr("Papierweiß"));
            lr::hover_tip(ui, &r, "Weiß und Schwarz des Papiers zeigen statt Bildschirmweiß");
            ui.add_space(10.0);
            let r = lr::switch_label(ui, &mut sp.gamut, crate::tr("Außerhalb markieren"));
            lr::hover_tip(ui, &r, "Farben, die der Drucker nicht wiedergeben kann, magenta markieren");
        }
        if let Some(e) = &sp.error {
            ui.add_space(10.0);
            let text = if sp.proofing { crate::trf!("Softproof nicht möglich: {e}", e = e) } else { crate::trf!("Seite nicht berechenbar: {e}", e = e) };
            // the bar under the page has a fixed width: a long state is shortened ("…", whole on hover), never cut
            ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT_DIM()).small()).truncate());
        } else if sp.computing() && ui.available_width() > 10.0 + 11.0 {
            ui.add_space(10.0);
            let spin = ui.add(egui::Spinner::new().size(11.0));
            // no room left for the words: the spinner alone, the state in its tooltip
            if ui.available_width() < 60.0 {
                lr::hover_tip(ui, &spin, if sp.proofing { crate::tr("Softproof wird berechnet …") } else { crate::tr("Seite wird scharf berechnet …") });
                return;
            }
            ui.add(egui::Label::new(egui::RichText::new(if sp.proofing { crate::tr("Softproof wird berechnet …") } else { crate::tr("Seite wird scharf berechnet …") }).color(lr::TEXT_DIM()).small()).truncate());
        }
    }
}

#[cfg(test)]
mod auto_profile_tests {
    use super::*;

    fn l(name: &str, model: &str) -> Listed {
        Listed { name: name.into(), path: format!("/p/{name}.icc"), model: Some(model.into()) }
    }

    #[test]
    fn the_paper_picks_the_printer_profile() {
        let v = vec![l("EPSON XP-8500 Premium Glossy", "EPSON XP-8500"), l("EPSON XP-8500 Velvet Fine Art", "EPSON XP-8500"), l("EPSON XP-6100 Matte", "EPSON XP-6100")];
        assert_eq!(auto_profile(&v, "EPSON XP-8500", true).map(|x| x.name.as_str()), Some("EPSON XP-8500 Premium Glossy"));
        assert_eq!(auto_profile(&v, "EPSON XP-8500", false).map(|x| x.name.as_str()), Some("EPSON XP-8500 Velvet Fine Art"));
        assert!(auto_profile(&v, "EPSON XP-6100", true).is_none(), "no glossy profile of that printer");
        assert_eq!(printer_key(&v, "EPSON_XP_8500_Series"), "EPSON XP-8500");
        assert_eq!(printer_key(&v, "Brother_HL"), "Brother HL", "set up without a profile");
    }
}
