//! Pictures kept in memory while the place of the cache is missing: at most 500, the least recently used goes first.

use image::RgbImage;
use library::preview::mem_tiles;

#[test]
fn memory_tiles_are_limited_and_least_recently_used_goes_first() {
    mem_tiles::clear();
    let img = RgbImage::new(4, 4);
    for id in 1..=(mem_tiles::CAP as i64) {
        mem_tiles::put(id, false, &img);
    }
    assert_eq!(mem_tiles::len(), mem_tiles::CAP);
    // asking for 1 makes it recently used; the next one in goes by 2
    assert!(mem_tiles::get(1, false).is_some());
    mem_tiles::put(10_000, false, &img);
    assert_eq!(mem_tiles::len(), mem_tiles::CAP);
    assert!(mem_tiles::has(1, false));
    assert!(!mem_tiles::has(2, false));
    assert!(mem_tiles::has(10_000, false));
    // the same picture again does not grow it; a large level is another entry
    mem_tiles::put(10_000, false, &img);
    assert_eq!(mem_tiles::len(), mem_tiles::CAP);
    assert!(!mem_tiles::has(10_000, true));
    mem_tiles::clear();
    assert_eq!(mem_tiles::len(), 0);
}
