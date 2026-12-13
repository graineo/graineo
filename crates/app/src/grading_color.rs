//! Colours of the colour grading controls (circle, wheels, tracks, points, value sign, start chips), all from one
//! source: the tint the picture gets ([`develop::color_balance::tint`], the same kernel as the rendering of the photo's
//! process version, each wheel measured in its own tonal range). The interface shows that tint's direction and its
//! chroma times one fixed display factor, at a constant lightness of the theme (neutral grey in the centre), softly
//! limited at the sRGB gamut.
//!
//! The kernel is sampled once per process version and wheel into a table (360 hues × 33 strengths) and interpolated.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32};

use crate::lr;

/// Oklab chroma the controls show for the strongest tint of a wheel (strength 1): near the sRGB boundary, so the
/// directions read clearly. The tints of the picture are subtle; each wheel's tints are scaled by one factor
/// ([`gain`]), so the ratios between strengths and hues stay.
pub const DISPLAY_CHROMA: f32 = 0.17;
/// Width of the ring at the rim of the circle that shows every hue at full display chroma (points).
pub const RIM_RING: f32 = 7.0;
/// Strength steps of the table (linear 0 … 1).
const STEPS: usize = 32;

/// Process class of the tables: 1, 2 or 3 (newer counts as 3).
fn class(process: u8) -> u8 {
    process.clamp(develop::process::LEGACY, develop::process::CURRENT)
}

type Table = Arc<Vec<[f32; 2]>>;
type Key = (u8, usize);

/// Every table key: process classes 1 … 3, wheels 0 … 3 (wheel 3 of an older class is the neutral global wheel).
const ALL_KEYS: [Key; 12] = [(3, 0), (3, 1), (3, 2), (3, 3), (2, 0), (2, 1), (2, 2), (2, 3), (1, 0), (1, 1), (1, 2), (1, 3)];

fn key(process: u8, wheel: usize) -> Key {
    (class(process), wheel.min(3))
}

/// Builds the tint table of `key`: the kernel sampled at 360 hues × (STEPS + 1) strengths. Takes about a second per
/// table, more under memory pressure: never on the UI thread, see [`table`].
fn build(key: Key) -> Vec<[f32; 2]> {
    (0..360).flat_map(|h| (0..=STEPS).map(move |k| develop::color_balance::tint(key.0, key.1, h as f32, k as f32 / STEPS as f32))).collect()
}

/// Built tables and the queue of the background builder.
#[derive(Default)]
struct Store {
    tables: HashMap<Key, Table>,
    /// keys still to build, the next one first
    queue: Vec<Key>,
    /// the key the builder thread works on (not queued again meanwhile)
    building: Option<Key>,
    /// keys the controls asked for (a wheel on screen): built at "utility" instead of background priority, the
    /// person looks at a grey circle until then (background priority took 2–3 s per table on a busy machine, about
    /// 0.5 s otherwise)
    shown: Vec<Key>,
    /// a builder thread is running
    running: bool,
    /// woken after every finished table (the controls repaint with the real colours)
    wake: Option<egui::Context>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    f(STORE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Store::default))
}

/// Queues `keys` (the first one built first) and starts the builder thread if none runs. The thread has background
/// priority; it ends when the queue is empty.
fn request(keys: &[Key]) {
    let start = with_store(|st| enqueue(st, keys));
    if !start {
        return;
    }
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    sysdirs::thread::background("grading-tables", || {
        let t0 = sysdirs::clock::Instant::now();
        let mut n = 0;
        while build_next() {
            n += 1;
        }
        engine::log(&format!("grading tables: {n} built in {:.1} s (background)", t0.elapsed().as_secs_f64()));
    });
    // the browser's interface module has no threads: one table per frame after drawing, so the interface stays
    // responsive while the queue empties
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    queue_one();
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn queue_one() {
    sysdirs::thread::background("grading-tables", || {
        if build_next() {
            queue_one();
        }
    });
}

/// Builds the first queued table; false (and the builder marked as stopped) when the queue was empty.
fn build_next() -> bool {
    let Some(k) = with_store(|st| {
        let k = (!st.queue.is_empty()).then(|| st.queue.remove(0));
        st.running = k.is_some();
        st.building = k;
        k
    }) else {
        return false;
    };
    let shown = with_store(|st| st.shown.contains(&k));
    pools::platform::set_priority(if shown { pools::platform::Priority::Utility } else { pools::platform::Priority::Background });
    let t: Table = Arc::new(build(k));
    let wake = with_store(|st| {
        st.tables.insert(k, t);
        st.building = None;
        st.wake.clone()
    });
    if let Some(ctx) = wake {
        ctx.request_repaint();
    }
    true
}

/// Puts `keys` at the front of the queue (the first one first), except those built or being built; true when a
/// builder thread has to be started.
fn enqueue(st: &mut Store, keys: &[Key]) -> bool {
    for k in keys.iter().rev() {
        if !st.tables.contains_key(k) && st.building != Some(*k) {
            st.queue.retain(|q| q != k);
            st.queue.insert(0, *k);
        }
    }
    let start = !st.running && !st.queue.is_empty();
    st.running |= start;
    start
}

/// At the start of the app: build every table in the background, so the colour grading shows its colours at once
/// when it is first opened; `ctx` is repainted after each table.
pub fn start(ctx: &egui::Context) {
    with_store(|st| st.wake = Some(ctx.clone()));
    request(&ALL_KEYS);
}

/// The tint table of a wheel (0 shadows, 1 midtones, 2 highlights, 3 global) for a process: `[hue][strength]`;
/// `None` while it is still being built in the background (the controls show neutral grey until then).
fn table(process: u8, wheel: usize) -> Option<Table> {
    let k = key(process, wheel);
    if let Some(t) = with_store(|st| {
        let t = st.tables.get(&k).cloned();
        if t.is_none() && !st.shown.contains(&k) {
            st.shown.push(k);
        }
        t
    }) {
        return Some(t);
    }
    request(&[k]);
    None
}

/// Whether the colours of this wheel are ready (its table built).
pub fn ready(process: u8, wheel: usize) -> bool {
    let k = key(process, wheel);
    with_store(|st| st.tables.contains_key(&k))
}

/// Tests: wait until every table is built.
#[cfg(test)]
fn wait_all() {
    let t0 = sysdirs::clock::Instant::now();
    for (p, w) in ALL_KEYS {
        while table(p, w).is_none() {
            assert!(t0.elapsed().as_secs() < 600, "grading table not built");
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// Tint (Oklab a, b) of wheel value (h, s), interpolated from the table.
/// Neutral (0, 0) while the table is still being built.
pub fn tint(process: u8, wheel: usize, h: f32, s: f32) -> [f32; 2] {
    let Some(t) = table(process, wheel) else {
        return [0.0, 0.0];
    };
    let h = h.rem_euclid(360.0);
    let (h0, fh) = (h.floor() as usize % 360, h - h.floor());
    let h1 = (h0 + 1) % 360;
    let x = s.clamp(0.0, 1.0) * STEPS as f32;
    let (k0, fk) = ((x.floor() as usize).min(STEPS - 1), x - (x.floor()).min((STEPS - 1) as f32));
    let at = |hh: usize, k: usize| t[hh * (STEPS + 1) + k];
    let lerp = |a: [f32; 2], b: [f32; 2], f: f32| [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
    let a = lerp(at(h0, k0), at(h0, k0 + 1), fk);
    let b = lerp(at(h1, k0), at(h1, k0 + 1), fk);
    lerp(a, b, fh)
}

/// Display factor of a wheel for a process: [`DISPLAY_CHROMA`] over the largest tint chroma at strength 1.
pub fn gain(process: u8, wheel: usize) -> f32 {
    static G: Mutex<Option<HashMap<(u8, usize), f32>>> = Mutex::new(None);
    let key = key(process, wheel);
    if let Some(g) = G.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&key) {
        return *g;
    }
    // not cached while the table is missing (the tints are neutral then anyway)
    let Some(t) = table(key.0, key.1) else {
        return 1.0;
    };
    let max = (0..360).map(|h| {
        let v = t[h * (STEPS + 1) + STEPS];
        v[0].hypot(v[1])
    }).fold(0.0f32, f32::max);
    let g = if max > 1e-6 { DISPLAY_CHROMA / max } else { 1.0 };
    G.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, g);
    g
}

/// Lightness (Oklab) of the neutral centre: the theme's middle grey, a little darker on dark panels.
pub fn ui_lightness() -> f32 {
    let p = lr::PANEL();
    if (p.r() as u32 + p.g() as u32 + p.b() as u32) < 3 * 128 {
        0.60
    } else {
        0.72
    }
}

fn in_gamut(lab: [f32; 3]) -> bool {
    develop::harmony::from_lch(lab[0], lab[1].hypot(lab[2]), lab[2].atan2(lab[1]).to_degrees()).iter().all(|v| (-0.001..=1.001).contains(v))
}

/// Largest chroma inside sRGB at lightness `l` and Oklab hue angle (radians, as atan2(b, a)).
fn max_chroma(l: f32, ang: f32) -> f32 {
    let (mut lo, mut hi) = (0.0f32, 0.4f32);
    for _ in 0..14 {
        let m = (lo + hi) / 2.0;
        if in_gamut([l, m * ang.cos(), m * ang.sin()]) {
            lo = m;
        } else {
            hi = m;
        }
    }
    lo
}

/// Display colour for an Oklab offset `d` (the tint, already scaled) at lightness `l`: linear up to 80 % of the gamut
/// boundary, then softly towards it (no hard clip, the hue stays).
pub fn display_lab(l: f32, d: [f32; 2]) -> Color32 {
    let rgb = display_rgb(l, d).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// [`display_lab`] before 8-bit rounding (encoded sRGB 0 … 1).
pub fn display_rgb(l: f32, d: [f32; 2]) -> [f32; 3] {
    let c = d[0].hypot(d[1]);
    if c <= 1e-6 {
        return develop::harmony::from_lch(l, 0.0, 0.0);
    }
    let ang = d[1].atan2(d[0]);
    let m = max_chroma(l, ang);
    let knee = 0.8 * m;
    let shown = if c <= knee { c } else { knee + (m - knee) * (1.0 - (-(c - knee) / (m - knee).max(1e-6)).exp()) };
    develop::harmony::from_lch(l, shown, ang.to_degrees())
}

/// Display colour of wheel value (h, s) of `wheel` for a photo of `process`.
pub fn color(process: u8, wheel: usize, h: f32, s: f32) -> Color32 {
    let t = tint(process, wheel, h, s);
    let g = gain(process, wheel);
    display_lab(ui_lightness(), [t[0] * g, t[1] * g])
}

/// The direction of hue `h` at full display chroma (start chips, value sign, hue track, rim ring).
pub fn strong(process: u8, wheel: usize, h: f32) -> Color32 {
    color(process, wheel, h, 1.0)
}

/// Colour stops of a hue track: every hue at full display chroma.
pub fn hue_stops(process: u8, wheel: usize, _s: f32) -> Vec<Color32> {
    (0..=24).map(|i| strong(process, wheel, i as f32 * 15.0)).collect()
}

/// Colour stops of a strength track at hue `h`: neutral → full strength.
pub fn strength_stops(process: u8, wheel: usize, h: f32) -> Vec<Color32> {
    (0..=8).map(|i| color(process, wheel, h, i as f32 / 8.0)).collect()
}

/// Pixels (RGBA, premultiplied) of the circle, `n` × `n`, for `wheel` of `process` at lightness `l`: strength = radius²
/// (the scale of the points), hue = angle (0° right, counter-clockwise); outside the circle transparent with a soft
/// edge. (pure, tested)
pub fn disc_pixels(process: u8, wheel: usize, n: usize, l: f32, ring_px: f32) -> Vec<Color32> {
    let half = n as f32 / 2.0;
    let g = gain(process, wheel);
    let mut out = vec![Color32::TRANSPARENT; n * n];
    for y in 0..n {
        for x in 0..n {
            let dx = x as f32 + 0.5 - half;
            let dy = half - (y as f32 + 0.5);
            let d = (dx * dx + dy * dy).sqrt();
            let alpha = (half - d + 0.5).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
            // the ring at the rim: full display chroma for orientation; inside it the strength scale (r² of the inner
            // radius, so a point at the inner edge of the ring has strength 1)
            let inner = (half - ring_px).max(1.0);
            let r = (d / inner).min(1.0);
            let t = tint(process, wheel, hue, r * r);
            let c = display_lab(l, [t[0] * g, t[1] * g]);
            let a = (alpha * 255.0).round() as u8;
            out[y * n + x] = Color32::from_rgba_premultiplied((c.r() as f32 * alpha).round() as u8, (c.g() as f32 * alpha).round() as u8, (c.b() as f32 * alpha).round() as u8, a);
        }
    }
    out
}

/// The circle texture for this process, wheel, size (pixels) and theme, cached; a neutral grey circle while the
/// wheel's table is still being built (the builder repaints `ctx` when it is done).
pub fn disc_texture(ctx: &egui::Context, process: u8, wheel: usize, n: usize) -> egui::TextureHandle {
    let n = n.clamp(16, 1024);
    let l = ui_lightness();
    let ready = ready(process, wheel);
    if !ready {
        with_store(|st| {
            if st.wake.is_none() {
                st.wake = Some(ctx.clone());
            }
        });
    }
    let key = egui::Id::new(("grading-disc", class(process), wheel, n, (l * 100.0) as u32, ready));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(key)) {
        return t;
    }
    let ring = RIM_RING * ctx.pixels_per_point();
    let img = egui::ColorImage { size: [n, n], source_size: egui::vec2(n as f32, n as f32), pixels: disc_pixels(class(process), wheel, n, l, ring) };
    let t = ctx.load_texture("grading-disc", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, t.clone()));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab_of(c: [f32; 3]) -> [f32; 2] {
        let v = develop::harmony::lch(c.map(|x| x.clamp(0.0, 1.0)));
        let r = v.2.to_radians();
        [v.1 * r.cos(), v.1 * r.sin()]
    }

    fn hue(d: [f32; 2]) -> f32 {
        d[1].atan2(d[0]).to_degrees().rem_euclid(360.0)
    }

    fn dh(a: f32, b: f32) -> f32 {
        (a - b + 540.0).rem_euclid(360.0) - 180.0
    }

    /// The display follows the kernel: for every wheel and process, hue every 5°, the shown colour has the tint's Oklab
    /// direction (±3°) and its chroma in a constant ratio (±10 %).
    #[test]
    fn display_is_the_kernel() {
        wait_all();
        let l = 0.6;
        for process in [1u8, 2, 3] {
            for wheel in 0..if process >= 3 { 4 } else { 3 } {
                let mut ratios = Vec::new();
                for k in 0..72 {
                    let h = k as f32 * 5.0;
                    for s in [0.05f32, 0.1, 0.2, 0.37, 0.7] {
                        let t = develop::color_balance::tint(process, wheel, h, s);
                        if t[0].hypot(t[1]) < 1e-4 {
                            continue;
                        }
                        let g = gain(process, wheel);
                        let d = lab_of(display_rgb(l, [t[0] * g, t[1] * g]));
                        if d[0].hypot(d[1]) > 1e-3 {
                            assert!(dh(hue(d), hue(t)).abs() <= 3.0, "p{process} w{wheel} h{h} s{s}: shown {} kernel {}", hue(d), hue(t));
                        }
                        if t[0].hypot(t[1]) * g < 0.8 * max_chroma(l, t[1].atan2(t[0])) && d[0].hypot(d[1]) > 1e-3 {
                            ratios.push(d[0].hypot(d[1]) / t[0].hypot(t[1]));
                        }
                    }
                }
                let mean = ratios.iter().sum::<f32>() / ratios.len().max(1) as f32;
                assert!(ratios.iter().all(|r| (r / mean - 1.0).abs() <= 0.10), "p{process} w{wheel}: chroma ratio not constant");
            }
        }
    }

    /// A wheel drawn while the builder works on its table does not queue that table again (it was built twice:
    /// "14 built" for 12 tables when the colour grading was open at the start).
    #[test]
    fn the_table_being_built_is_not_queued_again() {
        let mut st = Store { running: true, building: Some((3, 0)), ..Default::default() };
        st.queue = vec![(3, 1), (3, 2)];
        assert!(!enqueue(&mut st, &[(3, 0)]), "the builder runs already");
        assert_eq!(st.queue, vec![(3, 1), (3, 2)]);
        // another missing table moves to the front
        enqueue(&mut st, &[(3, 2)]);
        assert_eq!(st.queue, vec![(3, 2), (3, 1)]);
        // nothing runs: a builder is started
        let mut idle = Store::default();
        assert!(enqueue(&mut idle, &[(1, 1)]) && idle.running && idle.queue == vec![(1, 1)]);
    }

    /// A wheel drawn before its table is there marks it as shown: the builder takes it at "utility" priority.
    #[test]
    fn a_wheel_on_screen_marks_its_table_shown() {
        let k = key(2, 1);
        if table(2, 1).is_none() {
            assert!(with_store(|st| st.shown.contains(&k)));
        }
    }

    /// The table matches the kernel between its samples.
    #[test]
    fn table_interpolates_the_kernel() {
        wait_all();
        for (h, s) in [(17.3f32, 0.21f32), (205.0, 0.37), (299.9, 0.66)] {
            let a = tint(3, 1, h, s);
            let b = develop::color_balance::tint(3, 1, h, s);
            assert!((a[0] - b[0]).abs() < 2e-3 && (a[1] - b[1]).abs() < 2e-3, "{a:?} {b:?}");
        }
    }

    /// The circle: neutral in the centre, at radius r the colour of strength r² (the points' scale), round.
    #[test]
    fn disc_follows_the_radial_scale() {
        wait_all();
        let n = 201;
        let l = 0.6;
        let ring = 10.0;
        let px = disc_pixels(3, 1, n, l, ring);
        let at = |x: usize, y: usize| px[y * n + x];
        let c = at(100, 100);
        assert!((c.r() as i32 - c.g() as i32).abs() <= 2 && (c.g() as i32 - c.b() as i32).abs() <= 2, "grey centre {c:?}");
        // a pixel half way out (hue 0°, to the right) shows strength 0.25
        let r = 0.5f32;
        let x = (100.5 + r * (100.5 - ring)) as usize;
        let want = display_lab(l, tint(3, 1, 0.0, r * r).map(|v| v * gain(3, 1)));
        let got = at(x, 100);
        assert!((got.r() as i32 - want.r() as i32).abs() <= 6 && (got.g() as i32 - want.g() as i32).abs() <= 6 && (got.b() as i32 - want.b() as i32).abs() <= 6, "{got:?} {want:?}");
        assert_eq!(at(0, 0), Color32::TRANSPARENT);
        // the ring shows full strength
        let rim = at(196, 100);
        let full = strong(3, 1, 0.0);
        assert!((rim.r() as i32 - full.r() as i32).abs() <= 8 && (rim.g() as i32 - full.g() as i32).abs() <= 8, "{rim:?} {full:?}");
    }

    /// Strong enough to read: at strength 1 every wheel reaches the display chroma, the centre stays neutral.
    #[test]
    fn strength_one_is_vivid() {
        wait_all();
        for process in [1u8, 2, 3] {
            for wheel in 0..if process >= 3 { 4 } else { 3 } {
                let max = (0..72).map(|k| { let t = tint(process, wheel, k as f32 * 5.0, 1.0); t[0].hypot(t[1]) * gain(process, wheel) }).fold(0.0f32, f32::max);
                assert!((max - DISPLAY_CHROMA).abs() < 0.01, "p{process} w{wheel}: {max}");
            }
        }
    }

    /// Tracks: the hue track runs through the kernel's colours, the strength track from neutral to the colour.
    #[test]
    fn tracks_come_from_the_kernel() {
        wait_all();
        let stops = hue_stops(3, 0, 0.5);
        for (i, c) in stops.iter().enumerate() {
            assert_eq!(*c, strong(3, 0, i as f32 * 15.0));
        }
        let s = strength_stops(3, 2, 40.0);
        assert_eq!(s[0], color(3, 2, 40.0, 0.0));
        assert_eq!(*s.last().unwrap(), color(3, 2, 40.0, 1.0));
    }

    /// The tables built in the background are bit-identical to the kernel at every sample (the former synchronous
    /// table), and the interpolation at a sample returns it unchanged.
    #[test]
    fn background_tables_are_the_kernel() {
        wait_all();
        for (p, w) in ALL_KEYS {
            let t = table(p, w).unwrap();
            assert_eq!(t.len(), 360 * (STEPS + 1));
            for h in 0..360 {
                for k in 0..=STEPS {
                    let want = develop::color_balance::tint(p, w, h as f32, k as f32 / STEPS as f32);
                    let got = t[h * (STEPS + 1) + k];
                    assert_eq!(got.map(f32::to_bits), want.map(f32::to_bits), "p{p} w{w} h{h} k{k}");
                }
            }
            // at sample points (hue integer, strength a multiple of 1/STEPS below 1) nothing is mixed in
            for (h, k) in [(0usize, 0usize), (17, 5), (359, 31)] {
                let got = tint(p, w, h as f32, k as f32 / STEPS as f32);
                assert_eq!(got.map(f32::to_bits), t[h * (STEPS + 1) + k].map(f32::to_bits), "p{p} w{w} h{h} k{k}");
            }
        }
    }

    /// Time of one table and of one circle texture (cargo test --release grading_color::tests::timing -- --ignored
    /// --nocapture).
    #[test]
    #[ignore]
    fn timing() {
        for k in [(3u8, 1usize), (1, 1)] {
            let t0 = sysdirs::clock::Instant::now();
            let v = build(k);
            println!("table {k:?}: {:.0} ms ({} samples)", t0.elapsed().as_secs_f64() * 1e3, v.len());
        }
        let t0 = sysdirs::clock::Instant::now();
        start(&egui::Context::default());
        wait_all();
        println!("all 12 tables in the background: {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
        for n in [200usize, 400] {
            let t0 = sysdirs::clock::Instant::now();
            let _ = disc_pixels(3, 1, n, 0.6, 14.0);
            println!("disc {n}x{n}: {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
        }
    }
}
