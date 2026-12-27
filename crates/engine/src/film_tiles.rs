//! Small previews of the photo in every film, Sigma colour mode and camera look (the tiles of "Film & Look" and the
//! darkroom's film shelf), computed from the preview the engine already holds: once per photo a small whole image
//! ([`EDGE`] px long side), then each tile on it. The interface keeps the textures and decides what to ask for
//! (`film_previews` of the app).

use std::sync::{Arc, Mutex};

use develop::Settings;

use crate::docs::Previews;

/// Long side of the small whole image (pixels): sharp enough for the tiles of "Film & Look" (≈ 95 points wide) at
/// 2× and for the shelf rows (64 × 40 points).
pub const EDGE: usize = 240;

/// Tile key of Sigma's black and white.
pub const SIGMA_MONO_KEY: &str = "sigma-mono";

/// Tile key of the look "Foveon 2003" (older Foveon cameras): the colour parts of the variant on the base on hand.
pub const FOVEON_2003_KEY: &str = "foveon-2003";

/// Tiles computed so far: `(mode, RGB image upright)`; the last answer of a run has `end` set and no tiles. `key`: the
/// state ([`crate::live::Latest::key`]) the tiles belong to.
pub struct Tiles {
    pub key: u64,
    pub thumbs: Vec<(String, Option<(usize, usize, Vec<u8>)>)>,
    pub end: bool,
}

/// Settings of a film tile: the film's defaults for development, push, paper and grade, no grain. The rest (exposure,
/// white balance, film sliders such as halation) stays as set.
pub fn tile_settings(s: &Settings) -> Settings {
    let mut t = s.clone();
    t.film.paper = None;
    t.film.film_dev = 0.0;
    t.film.paper_grade = -1.0;
    t.film.push = 0.0;
    t.film.grain = 0.0;
    t
}

/// The small whole image of a photo on the worker side, kept while the preview behind it is the same.
enum Small {
    /// Sigma: the scaled preview (`None`: the preview itself is already small enough)
    Sigma(Option<Arc<develop::session::Preview>>),
    /// other formats: the scaled preview stage
    Foreign(Arc<rawdev::Stage>),
}

/// The preview a small image was derived from, held weakly: a weak reference keeps the allocation (not the pixels), so
/// its address cannot be handed to a later preview of another photo or state while the slot remembers it. A bare
/// address can be reused by the allocator; a new preview then got the small image of an old one (another photo), or
/// one of the other kind, which ended in a panic that repeated with every request.
type Origin = std::sync::Weak<dyn std::any::Any + Send + Sync>;
type Slot<V> = Mutex<Option<(Origin, V)>>;

/// Identity of the preview and the small image derived from it.
static SOURCE: Slot<Arc<Small>> = Mutex::new(None);
/// The same for the own pipeline's preview while the tiles also use Sigma's exact base (colour modes of a photo set to
/// black and white), so that the two do not push each other out.
static SOURCE_OWN: Slot<Arc<Small>> = Mutex::new(None);

/// The value cached in `slot` for exactly this `origin` (same allocation, still alive), or a new one from `make`.
fn cached<T: std::any::Any + Send + Sync, V: Clone>(slot: &Slot<V>, origin: &Arc<T>, make: impl FnOnce() -> V) -> V {
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((o, v)) = slot.as_ref() {
        if o.strong_count() > 0 && std::ptr::addr_eq(o.as_ptr(), Arc::as_ptr(origin)) {
            return v.clone();
        }
    }
    let v = make();
    let any: Arc<dyn std::any::Any + Send + Sync> = origin.clone();
    *slot = Some((Arc::downgrade(&any), v.clone()));
    v
}

fn small_of<T: std::any::Any + Send + Sync>(origin: &Arc<T>, make: impl FnOnce() -> Small) -> Arc<Small> {
    cached(&SOURCE, origin, || Arc::new(make()))
}

/// Compute the tiles `modes` (film IDs, `sigma:<mode>`, `sigma-mono`, `look:<name>`, `dcp:<path>`) one after the other and send each at once;
/// stop at the next tile once `valid` != `key`. The last answer has `end` set.
#[allow(clippy::too_many_arguments)]
pub fn compute(previews: &Previews, cal: &develop::Calibration, settings: &Settings, latest: &crate::live::Latest, modes: &[String], background: bool, send: &dyn Fn(Tiles)) {
    let key = latest.key();
    let t0 = sysdirs::clock::Instant::now();
    let tiles = tile_settings(settings);
    let live = || latest.is_latest();
    let log = crate::env::var_os("GRAINEO_LOG").is_some();
    let out = |id: &str, img: Option<(usize, usize, Vec<u8>)>, q: u8| {
        if log {
            eprintln!("film previews: tile {id} after {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        }
        let img = img.map(|(w, h, rgb)| crate::pixels::rotate_rgb(w, h, rgb, q));
        send(Tiles { key, thumbs: vec![(id.to_string(), img)], end: false });
    };
    let mut n = 0;
    if let Some(doc) = &previews.foreign {
        let mut base = tiles.clone();
        base.film.active = false;
        base.profile_amount = 1.0;
        let stage = doc.preview_stage(&base);
        let small = small_of(&stage, || Small::Foreign(Arc::new(doc.small(&base, EDGE))));
        let Small::Foreign(st) = &*small else { unreachable!() };
        let mut scene = None;
        for m in modes {
            if !live() {
                break;
            }
            let img = if let Some(look) = m.strip_prefix("look:") {
                let mut t = base.clone();
                t.raw.look = look.to_string();
                t.raw.camera_profile = None;
                let img = doc.render_stage(st, &t);
                Some((img.width, img.height, img.to_rgb8()))
            } else if let Some(path) = m.strip_prefix("dcp:") {
                // camera profile (DCP) on the neutral development
                let mut t = base.clone();
                t.raw.look = String::new();
                t.raw.camera_profile = Some(path.to_string());
                let img = doc.render_stage(st, &t);
                Some((img.width, img.height, img.to_rgb8()))
            } else {
                let (lin, geo) = scene.get_or_insert_with(|| doc.film_scene(st, &tiles));
                develop::film::thumbnails(lin, &tiles.film, *geo, Some(&[m.as_str()])).into_iter().next().and_then(|t| t.image.ok()).map(|img| (img.width, img.height, img.to_rgb8()))
            };
            out(m, img, doc.orientation);
            n += 1;
        }
    } else {
        // Sigma's colour modes of a photo set to black and white are shown in colour: they start from a colour preview
        // (the own pipeline while the base on screen is a grey one, see `developed_preview`); everything else from the
        // preview of the settings. The small image is derived once per preview.
        let colour = |mode: &str| {
            let mut s = tiles.clone();
            s.film.active = false;
            s.profile_amount = 1.0;
            develop::process::set_monochrome(&mut s, false);
            s.color_mode = if mode.is_empty() { None } else { Some(mode.to_string()) };
            s
        };
        let mono = || {
            let mut s = tiles.clone();
            s.film.active = false;
            s.profile_amount = 1.0;
            develop::process::set_monochrome(&mut s, true);
            s
        };
        let foveon_2003 = || {
            let mut s = colour("");
            s.variant = develop::RenderVariant::Foveon2003;
            s
        };
        for m in modes {
            if !live() {
                break;
            }
            let tile = match m.strip_prefix("sigma:") {
                Some(mode) => Some(colour(mode)),
                None if m == SIGMA_MONO_KEY => Some(mono()),
                None if m == FOVEON_2003_KEY => Some(foveon_2003()),
                None => None,
            };
            let preview = previews.developed_for(tile.as_ref().unwrap_or(settings));
            let slot = if previews.spp.is_some() && Arc::ptr_eq(preview, &previews.developed) { &SOURCE_OWN } else { &SOURCE };
            let small = cached(slot, preview, || Arc::new(Small::Sigma(preview.scaled(cal, EDGE).map(Arc::new))));
            let Small::Sigma(small) = &*small else { unreachable!() };
            let p: &develop::session::Preview = small.as_deref().unwrap_or(preview);
            let img = if let Some(s) = &tile {
                // Sigma's colour modes and black and white: the small preview with these settings
                let img = p.render(cal, s);
                Some((img.width, img.height, img.to_rgb8()))
            } else {
                // as the main image with this film: layer exposure and grain balance per film (Sigma-Analog)
                develop::analog::thumbnails(cal, &tiles, &[m.as_str()], |s| p.film_scene(cal, s, EDGE))
                    .into_iter()
                    .next()
                    .and_then(|t| t.image.ok())
                    .map(|img| (img.width, img.height, img.to_rgb8()))
            };
            out(m, img, cal.orientation);
            n += 1;
        }
    }
    if n > 0 && log {
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("film previews: {n} tiles in {ms:.0} ms ({:.0} ms each){}", ms / n as f64, if background { ", background" } else { "" });
    }
    send(Tiles { key, thumbs: Vec::new(), end: true });
}


#[cfg(test)]
mod tests {
    use super::*;

    /// The small image belongs to one preview, not to an address: after the preview is gone, a new one (another photo
    /// or state) never gets the old small image, even where the allocator hands out the same memory again.
    #[test]
    fn source_follows_the_preview_not_its_address() {
        static SLOT: Slot<u32> = Mutex::new(None);
        for i in 0..2000u32 {
            let a = Arc::new([i; 8]);
            assert_eq!(cached(&SLOT, &a, || i), i);
            assert_eq!(cached(&SLOT, &a, || u32::MAX), i, "same preview: from the slot");
            drop(a);
            let b = Arc::new([i + 1; 8]);
            assert_eq!(cached(&SLOT, &b, || i + 1_000_000), i + 1_000_000, "a new preview gets its own small image");
        }
        // another kind of preview never gets the value of the first kind
        let a = Arc::new(1u64);
        cached(&SLOT, &a, || 1);
        drop(a);
        let b = Arc::new(2u64 as f64);
        assert_eq!(cached(&SLOT, &b, || 2), 2);
    }
}
