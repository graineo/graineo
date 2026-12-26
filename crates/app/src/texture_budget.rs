//! Memory budget of the library's textures (thumbnails and large previews), counted in bytes instead of a number of
//! textures: a thumbnail is 0.7–2.8 MB on the GPU depending on the preview level and the aspect, so a fixed count
//! (700 before) allowed anything between 0.5 and 2 GB.

use egui::TextureHandle;

/// Bytes of a texture on the GPU (RGBA8, no mipmaps).
pub fn bytes(t: &TextureHandle) -> u64 {
    let [w, h] = t.size();
    w as u64 * h as u64 * 4
}

/// Budget of all textures: 1/32 of the memory (512 MB on a 16-GB Mac), between 256 MB and 512 MB; in the browser
/// [`BROWSER_TOTAL`].
pub fn total() -> u64 {
    const MB: u64 = 1 << 20;
    if crate::browser::ACTIVE {
        return BROWSER_TOTAL;
    }
    pools::gpu::physical_memory().map_or(512 * MB, |m| m / 32).clamp(256 * MB, 512 * MB)
}

/// Texture budget of the browser version: the visible screen and a few screens around it (a grid tile is 0.2–0.3 MB at
/// 256 px; the large previews have their own limit by count). Textures the page holds count against the browser's
/// memory limit of the tab (WebKit: the WebContent process), not the computer's; the grid reads a tile again when it
/// comes back into view.
pub const BROWSER_TOTAL: u64 = 128 << 20;

/// Budget of all textures as the computer is doing now: half while the system reports short memory, a quarter while it
/// is critical. It decides what is kept beside the screen; what is on screen stays anyway ([`to_drop`]), and that is
/// bounded by the size of the screen: some 200 tiles of `preview::TILE_MAX` px at the smallest tile size, 150 MB.
pub fn total_at(pressure: pools::platform::Pressure) -> u64 {
    use pools::platform::Pressure;
    match pressure {
        Pressure::Normal => total(),
        Pressure::Warn => total() / 2,
        Pressure::Critical => total() / 4,
    }
}

/// Budget left for thumbnails next to the large previews (those have their own limit by count); never below 1/4 of
/// the total `t`.
pub fn for_thumbnails(t: u64, large_bytes: u64) -> u64 {
    t.saturating_sub(large_bytes).max(t / 4)
}

/// Which thumbnails to drop (least recently used first) so that `entries` (key, last use, bytes) fit into `budget`;
/// trims to 90 % so this does not run every frame.
///
/// One used since `in_use` (on screen or asked for just now) is never dropped, however small the budget: it would be
/// read again at once and push out the next one, so the tiles on screen flashed black in turns (1.12.1 with previews
/// of 1280 px).
pub fn to_drop<K: Copy>(mut entries: Vec<(K, u64, u64)>, budget: u64, in_use: u64) -> Vec<K> {
    let sum: u64 = entries.iter().map(|e| e.2).sum();
    if sum <= budget {
        return Vec::new();
    }
    entries.retain(|e| e.1 < in_use);
    entries.sort_by_key(|e| e.1);
    let mut left = sum;
    let target = budget / 10 * 9;
    let mut out = Vec::new();
    for (k, _, b) in entries {
        if left <= target {
            break;
        }
        left -= b;
        out.push(k);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_least_recently_used_down_to_ninety_percent() {
        let e = vec![(1, 5, 100), (2, 1, 100), (3, 9, 100), (4, 3, 100)];
        assert!(to_drop(e.clone(), 400, u64::MAX).is_empty());
        assert_eq!(to_drop(e.clone(), 350, u64::MAX), vec![2], "down to 315");
        assert_eq!(to_drop(e, 300, u64::MAX), vec![2, 4], "down to 270");
    }

    #[test]
    fn what_is_on_screen_is_never_dropped() {
        // 72 tiles of 1280 × 960 on screen and 20 from before, budget for 26: only those from before go
        let tile = 1280 * 960 * 4;
        let e: Vec<(u32, u64, u64)> = (0..92).map(|i| (i, if i < 20 { 1 } else { 100 + u64::from(i) }, tile)).collect();
        let out = to_drop(e, 128 << 20, 100);
        assert_eq!(out, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn budget_is_bounded() {
        assert!(total() >= 256 << 20 && total() <= 512 << 20);
        assert_eq!(for_thumbnails(total(), u64::MAX), total() / 4);
        // the tiles of a large screen fit even while memory is short
        use pools::platform::Pressure;
        assert!([Pressure::Normal, Pressure::Warn, Pressure::Critical].map(total_at).windows(2).all(|w| w[1] < w[0]));
        let edge = u64::from(library::preview::TILE_MAX);
        assert!(200 * edge * edge * 3 / 4 * 4 <= (512 << 20) / 2);
    }
}
