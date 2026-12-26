//! Turning photos by 90° from the library (grid and filmstrip): the buttons and ⌘R / ⇧⌘R act on all selected photos.
//!
//! The turn is the same as in Develop: `Settings::rotate` (quarter turns clockwise, on top of the camera
//! orientation, which stays the basis) and the crop turning with it. It is stored through the usual library path
//! (`sidecar::save_entry`, XMP only when "write sidecars" is on), originals are never touched.
//!
//! Display: the tile turns at once (the shown preview is drawn turned until the turned preview arrives); the
//! filmstrip cell changes its shape at once. ⌘Z / ⇧⌘Z undo and redo a turn of several photos together.
//!
//! Previews: a turn changes nothing but the orientation, so the stored previews that show the development (developed
//! grid previews, the offline copy if it shows the state before, the last developed view) are turned in place
//! ([`turn_previews`], `library::preview::turn`) in the same ordered helper thread that saves the turn – nothing is
//! developed. Only a photo without a developed preview of its state before (never edited, only the camera preview
//! stored, or another edit still being rendered) is developed by the normal thumbnail job.

use eframe::egui::{self, Color32, Pos2, Rect, TextureId, Vec2};
use std::collections::HashMap;
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::App;
use develop::Settings;

/// Settings after one more 90° turn: rotation counter and crop (centre and size swap axes).
pub fn turn_settings(s: &mut Settings, clockwise: bool) {
    s.rotate = (s.rotate + if clockwise { 1 } else { 3 }) % 4;
    let [cx, cy, w, h] = s.crop;
    s.crop = if clockwise { [1.0 - cy, cx, h, w] } else { [cy, 1.0 - cx, h, w] };
}

/// Rotation state of one photo, as far as undo needs it.
pub type State = (u8, [f32; 4]);

/// One photo of a turn: state before and after (virtual copies by name).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub image: i64,
    pub copy: Option<String>,
    pub before: State,
    pub after: State,
}

/// The steps of one turn command for the given photos (image, virtual copy, current settings): state before and
/// after, per photo, in the same order.
pub fn plan_steps(items: &[(i64, Option<String>, Settings)], clockwise: bool) -> Vec<Step> {
    items
        .iter()
        .map(|(image, copy, s)| {
            let mut t = s.clone();
            turn_settings(&mut t, clockwise);
            Step { image: *image, copy: copy.clone(), before: (s.rotate, s.crop), after: (t.rotate, t.crop) }
        })
        .collect()
}

/// One undoable command for several photos: a turn, or new develop settings (transfer, paste, reset – see
/// `settings_group.rs`).
#[derive(Clone, Debug, PartialEq)]
pub enum Undoable {
    Turn(Vec<Step>),
    /// with the command as the develop history knows it (one id for the steps of all its photos)
    Settings(Vec<crate::settings_group::Change>, crate::history::Command),
}

/// Photos kept in the undo stack of commands for several photos (memory: two settings per photo).
pub const PHOTOS_MAX: usize = 20_000;

impl Undoable {
    /// Number of photos of the command.
    pub fn photos(&self) -> usize {
        match self {
            Undoable::Turn(s) => s.len(),
            Undoable::Settings(c, _) => c.len(),
        }
    }
}

/// Undo and redo stack of turns and settings commands (one entry = one command for all photos it touched).
#[derive(Default)]
pub struct TurnUndo {
    undo: Vec<Undoable>,
    redo: Vec<Undoable>,
    /// when each entry was done / taken back ([`crate::undo_order::tick`], parallel to `undo` / `redo`)
    undo_at: Vec<u64>,
    redo_at: Vec<u64>,
    /// the last undoable action was one of these (or its undo/redo); anything else resets it
    pub recent: bool,
}

impl TurnUndo {
    pub fn record(&mut self, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        self.push(Undoable::Turn(steps));
    }

    /// New settings for several photos as one command (one ⌘Z for all of them).
    pub fn record_settings(&mut self, changes: Vec<crate::settings_group::Change>, cmd: crate::history::Command) {
        if changes.is_empty() {
            return;
        }
        self.push(Undoable::Settings(changes, cmd));
    }

    fn push(&mut self, u: Undoable) {
        self.undo.push(u);
        self.undo_at.push(crate::undo_order::tick());
        // at most 100 commands and – commands for thousands of photos keep two settings per photo – at most
        // [`PHOTOS_MAX`] photos in all (the newest command always stays)
        while self.undo.len() > 100 || (self.undo.len() > 1 && self.undo.iter().map(Undoable::photos).sum::<usize>() > PHOTOS_MAX) {
            self.undo.remove(0);
            self.undo_at.remove(0);
        }
        self.redo.clear();
        self.redo_at.clear();
        self.recent = true;
    }

    /// Is the command ⌘Z would take back a turn? (turns are taken back only in the grid)
    pub fn next_undo_is_turn(&self) -> bool {
        self.recent && matches!(self.undo.last(), Some(Undoable::Turn(_)))
    }

    /// Is the command ⇧⌘Z would do again a turn?
    pub fn next_redo_is_turn(&self) -> bool {
        self.recent && matches!(self.redo.last(), Some(Undoable::Turn(_)))
    }

    /// ⌘Z: the command to take back (`None`: the last action was none of these).
    pub fn undo(&mut self) -> Option<Undoable> {
        if !self.recent {
            return None;
        }
        let s = self.undo.pop()?;
        self.undo_at.pop();
        self.redo.push(s.clone());
        self.redo_at.push(crate::undo_order::tick());
        self.recent = !self.undo.is_empty() || !self.redo.is_empty();
        Some(s)
    }

    /// ⇧⌘Z: the command to do again.
    pub fn redo(&mut self) -> Option<Undoable> {
        if !self.recent {
            return None;
        }
        let s = self.redo.pop()?;
        self.redo_at.pop();
        self.undo.push(s.clone());
        self.undo_at.push(crate::undo_order::tick());
        Some(s)
    }

    /// Command id of the settings command ⌘Z / ⇧⌘Z would take back / do again (its steps in the develop history).
    pub fn undo_command(&self) -> Option<i64> {
        match self.undo.last()? {
            Undoable::Settings(_, c) => Some(c.id),
            Undoable::Turn(_) => None,
        }
    }

    pub fn redo_command(&self) -> Option<i64> {
        match self.redo.last()? {
            Undoable::Settings(_, c) => Some(c.id),
            Undoable::Turn(_) => None,
        }
    }

    /// When the command ⌘Z would take back was done, and whether it is a turn (`None`: none).
    pub fn undo_stamp(&self) -> Option<(u64, bool)> {
        Some((*self.undo_at.last()?, matches!(self.undo.last()?, Undoable::Turn(_))))
    }

    /// When the command ⇧⌘Z would do again was taken back, and whether it is a turn.
    pub fn redo_stamp(&self) -> Option<(u64, bool)> {
        Some((*self.redo_at.last()?, matches!(self.redo.last()?, Undoable::Turn(_))))
    }

    /// Another action came after the last command: ⌘Z belongs to that one.
    pub fn other_action(&mut self) {
        self.recent = false;
    }
}

/// Quarter turns still to be shown on tiles whose re-rendered preview has not arrived yet.
#[derive(Default)]
pub struct Turned {
    map: HashMap<i64, (u8, Instant)>,
}

/// A preview that does not arrive within this time (job lost) no longer counts as pending.
const PENDING_MAX: Duration = Duration::from_secs(90);

impl Turned {
    /// `quarters` more clockwise turns are visible on this photo's tile.
    pub fn add(&mut self, image: i64, quarters: u8) {
        let q = (self.map.get(&image).map_or(0, |v| v.0) + quarters) % 4;
        if q == 0 {
            self.map.remove(&image);
        } else {
            self.map.insert(image, (q, Instant::now()));
        }
    }

    /// The re-rendered preview arrived: it carries the turn itself.
    pub fn clear(&mut self, image: i64) {
        self.map.remove(&image);
    }

    pub fn quarters(&self, image: i64) -> u8 {
        match self.map.get(&image) {
            Some(&(q, t)) if t.elapsed() < PENDING_MAX => q,
            _ => 0,
        }
    }
}

/// Size of a texture as shown after `quarters` turns.
pub fn turned_size(size: Vec2, quarters: u8) -> Vec2 {
    if quarters % 2 == 1 {
        Vec2::new(size.y, size.x)
    } else {
        size
    }
}

/// Texture coordinates of the destination corners (top left, top right, bottom right, bottom left) for a picture
/// turned `quarters` times clockwise.
pub fn turned_uv(quarters: u8) -> [Pos2; 4] {
    let base = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
    let q = (quarters % 4) as usize;
    [base[(4 - q) % 4], base[(5 - q) % 4], base[(6 - q) % 4], base[(7 - q) % 4]]
}

/// Draw a texture into `rect` (already the turned shape), turned `quarters` times clockwise.
pub fn paint_image(painter: &egui::Painter, id: TextureId, rect: Rect, quarters: u8, tint: Color32) {
    if quarters % 4 == 0 {
        painter.image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), tint);
        return;
    }
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    let uv = turned_uv(quarters);
    let mut mesh = egui::Mesh::with_texture(id);
    for k in 0..4 {
        mesh.vertices.push(egui::epaint::Vertex { pos: corners[k], uv: uv[k], color: tint });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

// ───────────────────────────────────────────── Saving (background, in order)

/// Work of the ordered helper thread: save a turn, then turn the photo's previews.
enum Job {
    Save(std::path::PathBuf, Option<String>, Settings, engine::meta::Meta),
    Previews(PreviewTurn),
    /// a turn in Develop: the open photo is rendered anyway, only its large level is turned
    Large(LargeTurn),
    /// another write of a photo's developed previews ([`in_order`])
    Write(Box<dyn FnOnce() + Send>),
}

/// The large level (offline copy, developed large preview) of a photo turned in Develop.
pub(crate) struct LargeTurn {
    pub image: i64,
    pub file: i64,
    pub key: u64,
    pub path: std::path::PathBuf,
    pub quarters: u8,
    pub cache: std::sync::Arc<library::preview::Cache>,
}

/// Turning the stored previews of one photo after a turn by hand.
pub(crate) struct PreviewTurn {
    pub image: i64,
    /// a virtual copy: the developed grid previews of its file belong to the original
    pub copy: bool,
    pub file: i64,
    pub key: u64,
    pub path: std::path::PathBuf,
    /// clockwise quarter turns from `before` to `after`
    pub quarters: u8,
    /// settings before and after (fingerprints of what the stored previews show)
    pub before: (Settings, bool),
    pub after: Settings,
    pub cache: std::sync::Arc<library::preview::Cache>,
    pub ctx: Option<egui::Context>,
}

/// Photos whose previews were turned by hand-turns in this run (measurements, `GRAINEO_PREVIEW_TRACE`).
pub static TURNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Turned previews handed back to the UI: (image, the turned small developed preview; `None`: nothing to turn,
/// the photo is developed instead).
static TURNED: std::sync::Mutex<Vec<(i64, Option<image::RgbImage>)>> = std::sync::Mutex::new(Vec::new());

/// Turns handed to the writer and not yet saved (the app waits for them when closing).
static WRITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Is a turn still being saved?
pub fn writing() -> bool {
    WRITING.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// One helper thread writes the turns in the order they were made, so the UI never waits for the database.
fn writer() -> &'static std::sync::mpsc::Sender<Job> {
    static W: std::sync::OnceLock<std::sync::mpsc::Sender<Job>> = std::sync::OnceLock::new();
    W.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        sysdirs::thread::Builder::new()
            .name("turn-writer".into())
            .spawn(move || {
                let _user = library::conn::as_user();
                for job in rx {
                    match job {
                        Job::Save(path, copy, s, meta) => {
                            if let Err(e) = crate::sidecar::save_entry(&path, copy.as_deref(), &s, &meta) {
                                engine::log(&format!("turn not saved: {e}"));
                            }
                        }
                        Job::Large(t) => turn_large(&t.cache, t.image, t.key, t.file, t.quarters),
                        Job::Write(f) => f(),
                        Job::Previews(t) => {
                            let small = turn_previews(&t);
                            if small.is_some() {
                                TURNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            engine::log(&format!("turn by hand {}: {}", t.path.display(), if small.is_some() { "previews turned, nothing developed" } else { "no developed preview, developed" }));
                            TURNED.lock().unwrap_or_else(|e| e.into_inner()).push((t.image, small));
                            if let Some(c) = &t.ctx {
                                c.request_repaint();
                            }
                        }
                    }
                    WRITING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                }
            })
            .ok();
        tx
    })
}

/// Save one photo's settings through the same ordered background writer (the UI never waits for the database).
pub(crate) fn save_background(path: std::path::PathBuf, copy: Option<String>, s: Settings, meta: engine::meta::Meta) {
    send(Job::Save(path, copy, s, meta));
}

/// Write developed previews in the same ordered helper thread as the turns: a render stored before a turn is on disk
/// before the turn turns it, never written over the turned one afterwards.
pub(crate) fn in_order(write: impl FnOnce() + Send + 'static) {
    send(Job::Write(Box::new(write)));
}

fn send(job: Job) {
    WRITING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if writer().send(job).is_err() {
        WRITING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Turn the stored previews of a photo by hand-turn quarters instead of developing it again. What is turned: the
/// developed grid previews (they show the state before: no other render of the photo was pending), the offline copy
/// and the developed large level if they show the state before (fingerprint), and the last developed view. A large
/// level showing an older state goes (the background makes it anew, as after any edit). A missing developed small
/// level is derived from the turned large one. Returns: the turned small developed preview, `None` if there is none
/// (the photo is developed instead).
pub(crate) fn turn_previews(t: &PreviewTurn) -> Option<image::RgbImage> {
    use library::preview;
    let (small, large) = (preview::small(), preview::large());
    let q = t.quarters;
    let before_fp = crate::browse::expected(&t.before.0, t.before.1, &t.path, None);
    let after_fp = engine::fingerprint::settings_fp(&t.after);
    let large_current = crate::browse::large(&t.path, large) == Some(before_fp);
    use preview::store::{Kind, Look, Mark};
    let store = t.cache.store();
    // the small developed preview: in the store by image ID (the older developed grid preview of the file, if any,
    // until the migration has moved it over)
    store.turn_kind(t.image, Kind::Small, q, true);
    if !t.copy {
        preview::turn::turn_developed_level(t.file, small, q);
    }
    if large_current {
        turn_large(&t.cache, t.image, t.key, t.file, q);
        crate::browse::set_large(&t.path, large, after_fp);
    } else if preview::offline_enabled() || !t.cache.is_protected(t.key) {
        // shows an older state: goes, the background makes it anew (as after any edit)
        store.remove(t.image, Kind::Offline);
        if !t.copy {
            preview::remove_developed(t.file, &[large]);
        }
        for l in heavy_developed(&t.cache, t.key) {
            t.cache.remove(t.key, l);
        }
    }
    let small_developed = || store.mark(t.image, Kind::Small).is_some_and(|m| m.look == Look::Developed);
    if !small_developed() && (t.copy || !preview::has_developed(t.file, small)) && large_current {
        let from_large = store.read(t.image, Kind::Offline).filter(|(_, m)| m.look == Look::Developed).map(|(img, _)| img)
            .or_else(|| if t.copy { None } else { preview::read_developed(t.file, large) })
            .or_else(|| heavy_developed(&t.cache, t.key).into_iter().find_map(|l| t.cache.read(t.key, l)));
        if let Some(img) = from_large {
            store.write(t.image, Kind::Small, &preview::downscale(img, small), &Mark { look: Look::Developed, fp: Some(after_fp), src: None, rev: 0 }, preview::store::Space::Force);
        }
    }
    let turned = match store.read(t.image, Kind::Small) {
        Some((img, m)) if m.look == Look::Developed => img,
        _ if t.copy => return None,
        _ => preview::read_developed(t.file, small)?,
    };
    // a development of the earlier stores stands in for the small preview: its camera preview in the older cache would
    // come first, it goes (the store by image ID has no such pair)
    if !small_developed() {
        t.cache.remove(t.key, small);
    }
    // the stored fingerprint of the last view counts for the state after the turn
    crate::developed_cache::turn(t.image, q, before_fp, after_fp);
    Some(turned)
}

/// Levels of the store above the small one that show the development (offline copy).
fn heavy_developed(cache: &library::preview::Cache, key: u64) -> Vec<u32> {
    cache.levels_of(key).into_iter().filter(|&l| library::preview::is_heavy(l) && cache.is_developed(key, l)).collect()
}

/// Turn the large level of a photo: its developed large preview and the offline copy in the store.
fn turn_large(cache: &library::preview::Cache, image: i64, key: u64, file: i64, quarters: u8) {
    cache.store().turn_kind(image, library::preview::store::Kind::Offline, quarters, true);
    library::preview::turn::turn_developed_level(file, library::preview::large(), quarters);
    for l in heavy_developed(cache, key) {
        cache.turn_level(key, l, quarters);
    }
}

/// A turn in Develop whose render arrived: if the large level showed the state before (`before` fingerprint), it is
/// turned in the helper thread and counts for the state after at once – the offline copy is not developed again.
/// Returns: the large level is current now.
pub(crate) fn turn_large_after_develop(t: LargeTurn, before: u64, after: u64) -> bool {
    let large = library::preview::large();
    if crate::browse::large(&t.path, large) != Some(before) {
        return false;
    }
    crate::browse::set_large(&t.path, large, after);
    send(Job::Large(t));
    true
}

/// 90° turns in Develop per photo whose render has not arrived yet: fingerprint before the first of them, fingerprint
/// after the last, quarter turns in all. Another edit in between changes the fingerprint – then nothing is turned.
#[derive(Default)]
pub struct DevelopTurn {
    map: HashMap<i64, (u64, u64, u8)>,
}

impl DevelopTurn {
    /// One more turn of `image` from the state `before` to `after`.
    pub fn record(&mut self, image: i64, before: u64, after: u64, quarters: u8) {
        let entry = match self.map.get(&image) {
            // turned again before the render arrived: from the first state on
            Some(&(first, last, q)) if last == before => (first, after, (q + quarters) % 4),
            _ => (before, after, quarters % 4),
        };
        self.map.insert(image, entry);
    }

    /// The render of `image` with fingerprint `now` arrived: (fingerprint before the turns, quarter turns) if it shows
    /// exactly the turned state.
    pub fn take(&mut self, image: i64, now: u64) -> Option<(u64, u8)> {
        let (before, after, q) = self.map.remove(&image)?;
        (after == now && q != 0).then_some((before, q))
    }
}

/// Leftovers nobody took (photos no longer shown) kept at most: the oldest go.
const TURNED_KEEP: usize = 64;

/// Turned previews of the photos `mine` owns, finished by the helper thread since the last call. The others stay for
/// their owner (in tests several app instances run side by side and must not take each other's results).
pub(crate) fn take_turned(mine: impl Fn(i64) -> bool) -> Vec<(i64, Option<image::RgbImage>)> {
    let mut all = TURNED.lock().unwrap_or_else(|e| e.into_inner());
    let (taken, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *all).into_iter().partition(|(image, _)| mine(*image));
    *all = rest;
    let over = all.len().saturating_sub(TURNED_KEEP);
    all.drain(..over);
    taken
}

impl App {
    /// ⌘R / ⇧⌘R and the buttons of the library: turn all selected photos (in Develop: the open photo).
    pub(crate) fn rotate_command(&mut self, clockwise: bool) {
        if let Some(i) = self.current.as_ref().map(|c| c.index) {
            crate::history::hint(i, crate::history::Hint::rotate(clockwise));
        }
        if self.in_grid() {
            self.rotate_selection(clockwise);
        } else {
            self.rotate_image(clockwise);
        }
    }

    /// Turn the selected photos of the library by 90°. Photos whose original is not reachable or that cannot be
    /// developed (video, damaged) are left out and named in the status line.
    pub(crate) fn rotate_selection(&mut self, clockwise: bool) {
        if self.lib.nothing_selected() {
            self.status = crate::tr("Kein Foto ausgewählt").to_string();
            return;
        }
        let images: std::collections::HashSet<i64> = self.lib.target_images().into_iter().collect();
        let (mut targets, mut skipped) = (Vec::new(), 0usize);
        for (i, e) in self.entries.iter().enumerate().filter(|(_, e)| images.contains(&e.image)) {
            if engine::image_kind::of(&e.path).editable() && crate::developable_state(e.state) {
                targets.push(i);
            } else {
                skipped += 1;
            }
        }
        for &i in &targets {
            self.ensure_entry(i);
        }
        let items: Vec<(i64, Option<String>, Settings)> = targets.iter().map(|&i| (self.entries[i].image, self.entries[i].copy.clone(), self.entries[i].settings.clone())).collect();
        let steps = plan_steps(&items, clockwise);
        for (&i, st) in targets.iter().zip(&steps) {
            self.set_turn(i, st.after);
        }
        let n = steps.len();
        self.status = match (n, skipped) {
            (0, _) => crate::tr("Nicht gedreht: Original nicht erreichbar oder kein entwickelbares Foto").to_string(),
            (1, 0) => if clockwise { crate::tr("Nach rechts gedreht") } else { crate::tr("Nach links gedreht") }.to_string(),
            (_, 0) => crate::trf!("{n} Fotos gedreht", n = n),
            (_, k) => crate::trf!("{n} Fotos gedreht, {k} übersprungen", n = n, k = k),
        };
        self.after_other_edit();
        self.turn_undo.record(steps);
        self.compute_thumbnails();
    }

    /// Put photo `i` into the given rotation state: settings, save in the background, tile and strip cell follow.
    fn set_turn(&mut self, i: usize, to: State) {
        let from = (self.entries[i].settings.rotate, self.entries[i].settings.crop);
        let quarters = (to.0 + 4 - from.0) % 4;
        let before = (self.entries[i].settings.clone(), self.entries[i].stored);
        {
            let e = &mut self.entries[i];
            e.settings.rotate = to.0;
            e.settings.crop = to.1;
            e.stored = true;
        }
        let e = &self.entries[i];
        save_background(e.path.clone(), e.copy.clone(), e.settings.clone(), e.meta.clone());
        self.saved.insert(e.image, (crate::sidecar_settings(&e.settings), e.meta.clone()));
        // an open photo (Develop) must not count this as an edit of its own for the undo history
        if let Some((ci, c)) = self.committed.as_mut() {
            if *ci == i {
                *c = develop::Settings { view: develop::View::Developed, ..self.entries[i].settings.clone() };
            }
        }
        // only photos with their own preview job change on the tile (virtual copies share the file preview)
        let (image, shows) = (self.entries[i].image, self.entries[i].copy.is_none() && self.entries[i].file > 0);
        // the stored previews show the state before (no other render of this photo pending): turned, not developed
        let rendering = self.thumbnails_pending.contains(&image) || self.thumbnails_running.contains(&image);
        let cache = self.lib.preview_cache();
        let turn = match cache {
            Some(cache) if shows && quarters != 0 && !rendering => {
                let e = &self.entries[i];
                let key = self.lib.preview_key(e.file);
                key.map(|key| PreviewTurn { image, copy: e.copy.is_some(), file: e.file, key, path: e.path.clone(), quarters, before, after: e.settings.clone(), cache, ctx: self.lib.repaint_ctx() })
            }
            _ => None,
        };
        if shows && quarters != 0 {
            self.lib.turned.add(image, quarters);
            if quarters % 2 == 1 {
                let e = &mut self.entries[i];
                if e.aspect > 0.0 {
                    e.aspect = 1.0 / e.aspect;
                }
                self.strip_layout = None;
            }
        }
        match turn {
            Some(t) => send(Job::Previews(t)),
            None => self.queue_thumbnail(i),
        }
    }

    /// Every frame: take over previews turned in the helper thread (tile and filmstrip show them, the overlay turn
    /// ends); a photo with nothing to turn is developed instead.
    pub(crate) fn take_turned_previews(&mut self, ctx: &egui::Context) {
        let done = take_turned(|image| self.entries.iter().any(|e| e.image == image && e.copy.is_none()));
        if done.is_empty() {
            return;
        }
        let mut develop = false;
        for (image, small) in done {
            let Some(i) = self.entries.iter().position(|e| e.image == image && e.copy.is_none()) else { continue };
            match small {
                Some(img) => {
                    self.lib.turned.clear(image);
                    if let Some(t) = self.entries[i].thumb.as_mut() {
                        t.set(egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()), egui::TextureOptions::LINEAR);
                    }
                    // stored already: only the textures (the large one is read again, turned)
                    self.lib.store_developed(ctx, image, img, None, false, false);
                }
                None => {
                    self.queue_thumbnail(i);
                    develop = true;
                }
            }
        }
        if develop {
            self.compute_thumbnails();
        }
    }

    /// Other undoable actions come after a turn: their ⌘Z first.
    pub(crate) fn after_other_edit(&mut self) {
        self.lib.rating_not_recent();
    }

    /// ⌘Z: take back the last turn or settings command for all its photos. `false`: the last action was neither
    /// (turns only in the grid, settings commands in every view).
    pub(crate) fn undo_turn(&mut self) -> bool {
        // a change for many photos is still being applied: stop it, then take back what was saved
        if self.multi_busy() {
            self.multi_cancel_then_undo();
            return true;
        }
        if self.turn_undo.next_undo_is_turn() && !self.in_grid() {
            return false;
        }
        match self.turn_undo.undo() {
            Some(Undoable::Turn(steps)) => {
                let n = self.apply_steps(&steps, false);
                self.status = crate::trf!("Rückgängig: Drehung ({n} Fotos)", n = n);
            }
            Some(Undoable::Settings(changes, cmd)) => {
                let n = self.apply_changes(&changes, false, &cmd);
                self.status = crate::trf!("Rückgängig: Einstellungen ({n} Fotos)", n = n);
            }
            None => return false,
        }
        true
    }

    /// ⇧⌘Z: do the taken-back command again.
    pub(crate) fn redo_turn(&mut self) -> bool {
        if self.multi_busy() {
            self.status = crate::tr("Wird noch gespeichert …").to_string();
            return true;
        }
        if self.turn_undo.next_redo_is_turn() && !self.in_grid() {
            return false;
        }
        match self.turn_undo.redo() {
            Some(Undoable::Turn(steps)) => {
                let n = self.apply_steps(&steps, true);
                self.status = crate::trf!("Wiederholt: Drehung ({n} Fotos)", n = n);
            }
            Some(Undoable::Settings(changes, cmd)) => {
                let n = self.apply_changes(&changes, true, &cmd);
                self.status = crate::trf!("Wiederholt: Einstellungen ({n} Fotos)", n = n);
            }
            None => return false,
        }
        true
    }

    fn apply_steps(&mut self, steps: &[Step], forward: bool) -> usize {
        let mut n = 0;
        for s in steps {
            let Some(i) = self.entries.iter().position(|e| e.image == s.image && e.copy == s.copy) else { continue };
            self.ensure_entry(i);
            self.set_turn(i, if forward { s.after } else { s.before });
            n += 1;
        }
        self.lib.rating_not_recent();
        self.compute_thumbnails();
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn by hand turns the stored previews instead of developing (developed grid previews, the offline copy that
    /// shows the state before, its fingerprint); ⌘Z turns them back. A photo without a developed preview is developed.
    #[test]
    fn a_turn_by_hand_turns_the_stored_previews_and_undo_turns_them_back() {
        use library::preview;
        let (small, large) = (preview::small(), preview::large());
        let dir = sysdirs::temp_dir().join(format!("graineo-turn-app-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("A.DNG");
        let mut cache = preview::Cache::open(&dir.join("store"));
        cache.min_free = 0;
        let cache = std::sync::Arc::new(cache);
        let (file, image, key) = (9_100_001, 9_100_002, 77u64 << 56);
        let pic = |w: u32, h: u32| image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 60]));
        let s0 = Settings { exposure: 0.5, ..Settings::default() };
        let mut s1 = s0.clone();
        turn_settings(&mut s1, true);
        assert!(preview::write_developed(file, small, &pic(512, 341)));
        assert!(cache.write_marked(key, large, &pic(2560, 1707)));
        assert!(cache.write(key, small, &pic(512, 341)));
        crate::browse::set_large(&path, large, engine::fingerprint::settings_fp(&s0));
        let original = cache.read(key, large).unwrap();
        let job = |q: u8, before: &Settings, after: &Settings| PreviewTurn { image, copy: false, file, key, path: path.clone(), quarters: q, before: (before.clone(), true), after: after.clone(), cache: cache.clone(), ctx: None };

        let shown = turn_previews(&job(1, &s0, &s1)).expect("turned, not developed");
        assert_eq!(shown.dimensions(), (341, 512));
        assert_eq!(preview::read_developed(file, small).unwrap().dimensions(), (341, 512));
        assert_eq!(cache.read(key, large).unwrap().dimensions(), (1707, 2560));
        assert!(cache.is_developed(key, large));
        assert_eq!(crate::browse::large(&path, large), Some(engine::fingerprint::settings_fp(&s1)), "the offline copy counts for the turned state");
        assert!(!cache.has(key, small), "the camera preview of the store no longer comes first");

        // ⌘Z: back to the state before
        turn_previews(&job(3, &s1, &s0)).expect("turned back");
        let back = cache.read(key, large).unwrap();
        assert_eq!(back.dimensions(), (2560, 1707));
        let diff = back.as_raw().iter().zip(original.as_raw()).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / back.as_raw().len() as f64;
        assert!(diff < 2.0, "{diff}");
        assert_eq!(crate::browse::large(&path, large), Some(engine::fingerprint::settings_fp(&s0)));

        // never developed by graineo, only a camera preview: developed instead
        let other = PreviewTurn { image: 9_100_004, file: 9_100_003, key: 78u64 << 56, path: dir.join("B.DNG"), ..job(1, &s0, &s1) };
        assert!(cache.write(78u64 << 56, small, &pic(512, 341)));
        assert!(turn_previews(&other).is_none());
        assert_eq!(cache.read(78u64 << 56, small).unwrap().dimensions(), (512, 341), "the camera preview stays as it is");
        preview::remove_all_developed(file);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// The same turn with the store by image ID: the developed small preview and the developed offline copy of a
    /// photo are turned, the virtual copy's own files too, and the camera preview of the original is left alone.
    #[test]
    fn a_turn_by_hand_turns_the_store_by_image_id() {
        use library::preview::{self, store::{Kind, Look, Mark, Space}};
        let (small, large) = (preview::small(), preview::large());
        let dir = sysdirs::temp_dir().join(format!("graineo-turn-store-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("S.DNG");
        let mut cache = preview::Cache::open(&dir.join("store"));
        cache.min_free = 0;
        let cache = std::sync::Arc::new(cache);
        let (file, image, copy_image, key) = (9_100_021, 9_100_022, 9_100_023, 80u64 << 56);
        let pic = |w: u32, h: u32| image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 60]));
        let s0 = Settings { exposure: 0.5, ..Settings::default() };
        let mut s1 = s0.clone();
        turn_settings(&mut s1, true);
        let dev = Mark { look: Look::Developed, fp: Some(engine::fingerprint::settings_fp(&s0)), src: None, rev: 0 };
        let st = cache.store();
        st.write(image, Kind::Small, &pic(small.min(512), 341), &dev, Space::Force);
        st.write(image, Kind::Offline, &pic(large.min(1000), 667), &dev, Space::Force);
        st.write(copy_image, Kind::Small, &pic(small.min(512), 341), &Mark::camera(None), Space::Force);
        crate::browse::set_large(&path, large, engine::fingerprint::settings_fp(&s0));
        let job = PreviewTurn { image, copy: false, file, key, path: path.clone(), quarters: 1, before: (s0.clone(), true), after: s1.clone(), cache: cache.clone(), ctx: None };
        let shown = turn_previews(&job).expect("turned, not developed");
        assert_eq!(shown.dimensions(), (341, small.min(512)), "the turned small development");
        assert_eq!(st.read(image, Kind::Offline).unwrap().0.dimensions(), (667, large.min(1000)), "the offline copy turned along");
        assert_eq!(st.read(copy_image, Kind::Small).unwrap().0.dimensions(), (small.min(512), 341), "other images keep their files");
        // a virtual copy with its own development: turned on its own, nothing of the file's older stores is touched
        st.write(copy_image, Kind::Small, &pic(small.min(512), 341), &dev, Space::Force);
        let copy_job = PreviewTurn { image: copy_image, copy: true, file, key, path, quarters: 1, before: (s0, true), after: s1, cache: cache.clone(), ctx: None };
        let shown = turn_previews(&copy_job).expect("the copy's own development is turned");
        assert_eq!(shown.dimensions(), (341, small.min(512)));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// A developed preview written just before a turn (the render that arrived right before ⌘R) is on disk before the
    /// turn turns it: same ordered helper thread, no window in which the old render lands on the turned preview.
    #[test]
    fn a_render_stored_just_before_a_turn_is_turned_not_written_over_it() {
        use library::preview;
        let small = preview::small();
        let dir = sysdirs::temp_dir().join(format!("graineo-turn-order-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let mut cache = preview::Cache::open(&dir.join("store"));
        cache.min_free = 0;
        let (file, image) = (9_100_011, 9_100_012);
        let s0 = Settings::default();
        let mut s1 = s0.clone();
        turn_settings(&mut s1, true);
        // a slow write (the render's) queued first, the turn right after
        in_order(move || {
            sysdirs::thread::sleep(std::time::Duration::from_millis(300));
            preview::write_developed(file, small, &image::RgbImage::new(512, 341));
        });
        send(Job::Previews(PreviewTurn { image, copy: false, file, key: 79u64 << 56, path: dir.join("C.DNG"), quarters: 1, before: (s0, true), after: s1, cache: std::sync::Arc::new(cache), ctx: None }));
        let t = sysdirs::clock::Instant::now();
        let got = loop {
            if let Some(d) = take_turned(|i| i == image).pop() {
                break d.1;
            }
            assert!(t.elapsed().as_secs() < 30, "turn not done");
            sysdirs::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(got.expect("turned the written render").dimensions(), (341, 512));
        assert_eq!(preview::read_developed(file, small).unwrap().dimensions(), (341, 512));
        preview::remove_all_developed(file);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// Develop: turns before the render add up from the first state; another edit in between turns nothing.
    #[test]
    fn develop_turns_add_up_and_another_edit_turns_nothing() {
        let mut t = DevelopTurn::default();
        t.record(1, 10, 11, 1);
        t.record(1, 11, 12, 1);
        assert_eq!(t.take(1, 12), Some((10, 2)));
        assert_eq!(t.take(1, 12), None, "taken once");
        t.record(2, 20, 21, 1);
        assert_eq!(t.take(2, 99), None, "rendered with another edit on top");
        t.record(3, 30, 31, 1);
        t.record(3, 31, 30, 3);
        assert_eq!(t.take(3, 30), None, "turned back: nothing to turn");
    }

    #[test]
    fn four_turns_are_the_identity_and_left_undoes_right() {
        let mut s = Settings { crop: [0.4, 0.3, 0.5, 0.2], ..Settings::default() };
        let start = s.clone();
        for _ in 0..4 {
            turn_settings(&mut s, true);
        }
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert_eq!(s.rotate, start.rotate);
        assert!(near(s.crop, start.crop));
        turn_settings(&mut s, true);
        turn_settings(&mut s, false);
        assert_eq!(s.rotate, start.rotate);
        assert!(near(s.crop, start.crop));
        turn_settings(&mut s, false);
        assert_eq!(s.rotate, 3);
        assert!(near(s.crop, [0.3, 0.6, 0.2, 0.5]));
    }

    #[test]
    fn plan_gives_each_photo_its_own_step_and_undo_restores_them() {
        let a = Settings { rotate: 1, crop: [0.5, 0.5, 1.0, 1.0], ..Settings::default() };
        let b = Settings { rotate: 3, crop: [0.4, 0.6, 0.5, 0.2], ..Settings::default() };
        let items = vec![(10, None, a.clone()), (11, Some("Kopie 1".to_string()), b.clone())];
        let steps = plan_steps(&items, true);
        assert_eq!(steps.len(), 2);
        assert_eq!((steps[0].image, steps[0].after.0), (10, 2));
        assert_eq!((steps[1].image, steps[1].copy.as_deref(), steps[1].after.0), (11, Some("Kopie 1"), 0));
        assert_eq!(steps[1].before, (3, b.crop));
        // one command, one undo step for both photos
        let mut u = TurnUndo::default();
        u.record(steps.clone());
        assert_eq!(u.undo().unwrap(), Undoable::Turn(steps.clone()));
        // counter-clockwise from the new state returns to the start
        let after: Vec<_> = steps.iter().zip(&items).map(|(st, (i, c, s))| (*i, c.clone(), Settings { rotate: st.after.0, crop: st.after.1, ..s.clone() })).collect();
        let back = plan_steps(&after, false);
        assert_eq!(back[0].after.0, 1);
        assert_eq!(back[1].after.0, 3);
    }

    #[test]
    fn turn_changes_only_rotation_and_crop() {
        let mut s = Settings { exposure: 0.7, ..Settings::default() };
        turn_settings(&mut s, true);
        assert_eq!(s.exposure, 0.7);
        assert_eq!(s.rotate, 1);
    }

    fn step(image: i64, before: u8, after: u8) -> Step {
        Step { image, copy: None, before: (before, [0.5, 0.5, 1.0, 1.0]), after: (after, [0.5, 0.5, 1.0, 1.0]) }
    }

    #[test]
    fn undo_takes_back_all_photos_of_one_command_together() {
        let mut u = TurnUndo::default();
        assert!(u.undo().is_none());
        u.record(vec![step(1, 0, 1), step(2, 3, 0), step(3, 1, 2)]);
        u.record(vec![step(1, 1, 2)]);
        let last = u.undo().unwrap();
        assert_eq!(last, Undoable::Turn(vec![step(1, 1, 2)]));
        let Undoable::Turn(before) = u.undo().unwrap() else { panic!("turn expected") };
        assert_eq!(before.len(), 3);
        assert!(u.undo().is_none());
        // redo returns the commands in the order they were taken back
        assert!(matches!(u.redo().unwrap(), Undoable::Turn(v) if v.len() == 3));
        assert_eq!(u.redo().unwrap(), Undoable::Turn(vec![step(1, 1, 2)]));
        assert!(u.redo().is_none());
    }

    #[test]
    fn another_action_hands_cmd_z_to_that_action_and_a_new_turn_clears_redo() {
        let mut u = TurnUndo::default();
        u.record(vec![step(1, 0, 1)]);
        u.other_action();
        assert!(u.undo().is_none());
        u.record(vec![step(1, 1, 2)]);
        assert!(u.undo().is_some());
        u.record(vec![step(1, 1, 0)]);
        assert!(u.redo().is_none());
    }

    #[test]
    fn undo_stack_keeps_at_most_photos_max_photos() {
        let mut u = TurnUndo::default();
        let big = |n: usize| (0..n as i64).map(|i| step(i, 0, 1)).collect::<Vec<_>>();
        u.record(big(8_000));
        u.record(big(8_000));
        u.record(big(8_000));
        assert_eq!(u.undo.iter().map(Undoable::photos).sum::<usize>(), 16_000, "the oldest command went");
        u.record(big(30_000));
        assert_eq!(u.undo.len(), 1, "the newest command always stays");
    }

    #[test]
    fn pending_quarters_add_up_and_clear() {
        let mut t = Turned::default();
        t.add(7, 1);
        t.add(7, 1);
        assert_eq!(t.quarters(7), 2);
        t.add(7, 2);
        assert_eq!(t.quarters(7), 0);
        t.add(8, 3);
        assert_eq!(t.quarters(8), 3);
        t.clear(8);
        assert_eq!(t.quarters(8), 0);
    }

    #[test]
    fn display_turn_swaps_the_shape_and_the_corners() {
        assert_eq!(turned_size(Vec2::new(300.0, 200.0), 0), Vec2::new(300.0, 200.0));
        assert_eq!(turned_size(Vec2::new(300.0, 200.0), 1), Vec2::new(200.0, 300.0));
        assert_eq!(turned_size(Vec2::new(300.0, 200.0), 2), Vec2::new(300.0, 200.0));
        let uv = turned_uv(0);
        assert_eq!(uv[0], Pos2::new(0.0, 0.0));
        // clockwise: the top left of the picture ends up at the top right
        let uv = turned_uv(1);
        assert_eq!(uv[1], Pos2::new(0.0, 0.0));
        assert_eq!(uv[0], Pos2::new(0.0, 1.0));
        // counter-clockwise (three turns): the top left ends up at the bottom left
        let uv = turned_uv(3);
        assert_eq!(uv[3], Pos2::new(0.0, 0.0));
        let uv = turned_uv(2);
        assert_eq!(uv[2], Pos2::new(0.0, 0.0));
    }
}
