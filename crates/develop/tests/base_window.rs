//! A part of Sigma's Merrill base computed on its own (`spp::window_key`: only the tiles of the noise reduction it
//! needs) equals the same part of the whole base bit for bit – values and detail image – for the reference and the fast
//! way, at random places, at the edges and corners; and a crop rendered from the part (`region_from_base`, `Session`
//! serving it) equals the crop rendered from the whole base, with and without sharpening.
//!
//! Runs only with `GRAINEO_TEST_WINDOW_X3F=<Merrill X3F>[,…]` (copies). `GRAINEO_GPU=0` checks the processor way of
//! the fast engine (with a card the fast engine computes the whole base, which is trivially equal).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_WINDOW_X3F").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
}

fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

#[test]
fn window_equals_the_whole_base() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_WINDOW_X3F not set, skipped");
        return;
    }
    // `GRAINEO_GPU=0` keeps the card out (the fast engine then computes on the processor)
    pools::set_gpu_allowed(true);
    let cancel = AtomicBool::new(false);
    for path in &files {
        for engine in [develop::SppEngine::Reference, develop::SppEngine::Fast] {
            let s = develop::Settings { sigma_engine: Some(engine), ..develop::Settings::default() };
            let key = s.spp_key(path);
            assert!(develop::spp::window_possible(path, &key));
            let whole = develop::spp::working_key(path, &key, &cancel).unwrap();
            let (w, h) = (whole.width, whole.height);
            let mut seed = 0x51f1_5eed_u64;
            let mut rnd = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 11) as usize % n.max(1)
            };
            let mut rects = vec![[0, 0, 900, 700], [w - 1100, h - 800, 1100, 800], [w - 300, 0, 300, 2000], [0, h - 50, w, 50]];
            for _ in 0..4 {
                let (rw, rh) = (200 + rnd(2200), 200 + rnd(1600));
                rects.push([rnd(w - rw), rnd(h - rh), rw, rh]);
            }
            for rect in rects {
                let (part, at) = develop::spp::window_key(path, &key, rect, &cancel).unwrap();
                assert_eq!(at, rect, "rectangle inside the base");
                for row in 0..at[3] {
                    let a = &part.data[row * at[2] * 3..(row + 1) * at[2] * 3];
                    let b = &whole.data[((at[1] + row) * w + at[0]) * 3..((at[1] + row) * w + at[0] + at[2]) * 3];
                    assert!(same(a, b), "{} {engine:?} {rect:?}: values differ in row {row}", path.display());
                    let (dl, wl) = (&part.detail.as_ref().unwrap().l, &whole.detail.as_ref().unwrap().l);
                    assert_eq!(&dl[row * at[2]..(row + 1) * at[2]], &wl[(at[1] + row) * w + at[0]..(at[1] + row) * w + at[0] + at[2]], "{rect:?}: detail differs");
                }
                // a crop rendered from the part (through the session, as the app asks) equals the crop of the whole base
                let session = develop::Session::open(path).unwrap();
                let window = Arc::new(develop::session::SppBase::window_of(key.clone(), part, path, [at[0], at[1]]));
                session.add_window(window);
                let base = Arc::new(develop::session::SppBase::new(key.clone(), whole.clone(), path));
                for sharp in [0.0, 1.0] {
                    let s = develop::Settings { sigma_sharpness: sharp, ..s.clone() };
                    let m = develop::region::margin(&s, [w, h]) + 1;
                    if at[2] <= 2 * m + 8 || at[3] <= 2 * m + 8 {
                        continue;
                    }
                    // inside the part by the reach of the output stages
                    let crop = [at[0] + m, at[1] + m, at[2] - 2 * m, at[3] - 2 * m];
                    assert!(session.spp_ready_for(&s, crop), "{rect:?}: the part serves the crop {crop:?}");
                    let from_part = session.spp_for_region(&s, crop).unwrap();
                    assert!(!from_part.is_whole());
                    let a = develop::session::region_from_base(&session.cal, &from_part, &s, crop).unwrap();
                    let b = develop::session::region_from_base(&session.cal, &base, &s, crop).unwrap();
                    assert!(a.data == b.data, "{rect:?} crop {crop:?} sharpness {sharp}: rendering from the part differs");
                }
            }
            eprintln!("{} {engine:?}: parts equal the whole base (card used: {})", path.display(), develop::spp::last_used_gpu());
        }
    }
}
