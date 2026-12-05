//! Update to keys without orientation in a library like the user's (scaled to 6 000 of ~60 000 photos, most from the
//! Lightroom import): every preview the old version showed is taken over, nothing is made again; only entries that
//! would show a photo turned the wrong way go (they were never shown before either). Synthetic previews (tiny JPEGs).

use image::RgbImage;
use library::preview::{self, legacy_keys, Cache};

/// Small deterministic random numbers (no extra dependency).
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// What a photo is, and what the old version stored for it.
struct Synth {
    key: u64,
    orientation: Option<i64>,
    from_lightroom: bool,
    /// width × height as shown
    upright: (u32, u32),
    nas: bool,
}

fn tile(portrait: bool) -> RgbImage {
    if portrait { RgbImage::new(8, 12) } else { RgbImage::new(12, 8) }
}

#[test]
fn takeover_without_rebuild_for_lightroom_photos_without_a_different_turn() {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("graineo-legacy-{}-{n}", std::process::id()));
    std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    let mut cache = Cache::open(&dir);
    cache.min_free = 0;
    let (small, large) = (preview::small(), preview::large());
    let mut rng = Rng(7);
    let total = 6_000u64;
    let (mut lr_rotated, mut forum_dupes, mut lr_first_unknown, mut wrong_plain) = (0, 0, 0, 0);
    let mut photos = Vec::new();
    for i in 0..total {
        let key = (i + 1) << 20;
        let from_lightroom = rng.below(100) < 75;
        let nas = rng.below(100) < 30;
        let r = rng.below(100);
        // 68 % landscape, 2 % without orientation, 25 % portrait by the camera (EXIF 6/8), 5 % of the Lightroom
        // photos turned in Lightroom against a landscape file
        let (orientation, portrait, rotated_in_lr) = match r {
            0..68 => (Some(1), false, false),
            68..70 => (None, false, false),
            70..95 => (Some(if r % 2 == 0 { 6 } else { 8 }), true, false),
            _ if from_lightroom => (Some(if r % 2 == 0 { 6 } else { 8 }), true, true),
            _ => (Some(1), false, false),
        };
        let upright = if portrait { (4000, 6000) } else { (6000, 4000) };
        // the old version: the previews under the key with the orientation (the ones shown)
        let old = legacy_keys::legacy_key(key, orientation);
        assert!(cache.write(old, small, &tile(portrait)));
        if nas {
            assert!(cache.write_marked(old, large, &tile(portrait)));
        }
        if old != key {
            // entries under the plain key, made while the orientation was not known yet
            if !from_lightroom && portrait && rng.below(100) < 20 {
                // forum case: own import, shooting data read afterwards – same picture, upright by the file
                assert!(cache.write(key, small, &tile(true)));
                if nas {
                    assert!(cache.write_marked(key, large, &tile(true)));
                }
                forum_dupes += 1;
            } else if from_lightroom && rotated_in_lr && rng.below(100) < 50 {
                // turned in Lightroom after the first import: the old plain entry is the unturned landscape file,
                // and a level the old key never got
                assert!(cache.write(key, small, &tile(false)));
                assert!(cache.write(key, 1024, &tile(false)));
                wrong_plain += 2;
                lr_rotated += 1;
            } else if from_lightroom && portrait && !rotated_in_lr && rng.below(100) < 10 {
                // Lightroom photo whose orientation came later (camera portrait): right shape, an extra level
                assert!(cache.write(key, small, &tile(true)));
                assert!(cache.write(key, 1024, &tile(true)));
                lr_first_unknown += 1;
            }
        }
        photos.push(Synth { key, orientation, from_lightroom, upright, nas });
    }
    let entries_before = cache.occupied().1;
    let t = std::time::Instant::now();
    let (moved, removed) = legacy_keys::adopt(
        &cache,
        photos.iter().map(|p| legacy_keys::Photo { key: p.key, orientation: p.orientation, from_lightroom: p.from_lightroom, upright: Some(p.upright) }),
    );
    let ms = t.elapsed().as_millis();
    let lr = photos.iter().filter(|p| p.from_lightroom).count();
    eprintln!(
        "{total} photos ({lr} from Lightroom), {entries_before} entries: {moved} moved, {removed} removed (turned the wrong way) in {ms} ms; \
         forum duplicates {forum_dupes}, Lightroom photos turned there with an old plain entry {lr_rotated}, Lightroom photos whose orientation came later {lr_first_unknown}"
    );
    // nothing is made again: every photo has every level the old version showed, under the new key, upright
    let mut missing = 0;
    for p in &photos {
        for (level, wanted) in [(small, true), (large, p.nas)] {
            if !wanted {
                continue;
            }
            if !cache.has(p.key, level) {
                missing += 1;
                continue;
            }
            let (w, h) = image::image_dimensions(cache.path(p.key, level)).unwrap();
            assert_eq!(w > h, p.upright.0 > p.upright.1, "shown upright: {:x}", p.key);
        }
    }
    assert_eq!(missing, 0, "previews to be made again");
    // only the entries that would show a photo turned the wrong way went (never shown by the old version)
    assert_eq!(removed, wrong_plain - lr_rotated, "the extra level of the turned Lightroom photos (the small one is replaced)");
    // the extra levels of Lightroom photos with the right shape stay
    let kept = photos.iter().filter(|p| p.from_lightroom && cache.has(p.key, 1024)).count();
    assert_eq!(kept, lr_first_unknown);
    let _ = std::fs::remove_dir_all(&dir);
}
