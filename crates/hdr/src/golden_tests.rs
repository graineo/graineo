//! Checksums of synthetic brackets: the merge of exposure brackets stays the same to the last bit when the code it
//! shares with other merges (`merge_core`) changes. The values were taken before that code was split off. Only on the
//! platform they were measured on (the libm of other systems rounds differently).
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use super::tests::{frame, frame_obj, planar_frame};
use super::*;
use std::sync::atomic::AtomicBool;

fn fnv(h: u64, px: &[[f32; 3]]) -> u64 {
    px.iter().flatten().flat_map(|v| v.to_bits().to_le_bytes()).fold(h, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Preview, single frames, full resolution and the alignment of one bracket in one checksum.
fn checksum(make: &dyn Fn() -> Vec<frames::Frame>, settings: Settings) -> u64 {
    checksum_by(ALGO_VERSION, make, settings)
}

/// [`checksum`] of a merge stored by this version of the algorithm.
fn checksum_by(algo: u32, make: &dyn Fn() -> Vec<frames::Frame>, settings: Settings) -> u64 {
    let cancel = AtomicBool::new(false);
    let p = |_: f32| {};
    let ctl = Control { cancel: &cancel, progress: &p };
    let mut plan = plan_from_frames(make(), &settings, &ctl).unwrap();
    plan.algo = algo;
    let mut h = fnv(0xcbf2_9ce4_8422_2325, &merge::preview(&plan, 200, &ctl).unwrap().px);
    for f in merge::preview_frames(&plan, 200, &ctl).unwrap() {
        h = fnv(h, &f);
    }
    for w in &plan.warps {
        for v in w.p {
            h = (h ^ v.to_bits()).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    let m = merge::full(&mut plan, &ctl).unwrap();
    for v in m.noise.a.iter().chain(&m.noise.b) {
        h = (h ^ v.to_bits() as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    fnv(h, &m.px)
}

#[test]
fn brackets_stay_the_same_to_the_bit() {
    let (w, h) = (480, 320);
    let shifted = || vec![frame(w, h, 0.25, 3.0, -2.0, 11), frame(w, h, 1.0, 0.0, 0.0, 12), frame(w, h, 4.0, -4.5, 1.5, 13)];
    let moving = || vec![frame_obj(w, h, 0.25, Some((60, 90)), 21), frame_obj(w, h, 1.0, Some((180, 100)), 22), frame_obj(w, h, 4.0, None, 23)];
    let planar = || vec![planar_frame(w, h, 0.25, 2.0, -1.0, 31), planar_frame(w, h, 1.0, 0.0, 0.0, 32), planar_frame(w, h, 4.0, 1.5, 2.5, 33)];
    let level = |ghost| Settings { ghost, ..Default::default() };
    let fused = Settings { output: fusion::Output::Fusion, fusion_strength: 0.7, ..Default::default() };
    let got = [
        ("shifted", checksum(&shifted, Settings::default())),
        ("moving, off", checksum(&moving, level(ghost::Level::Off))),
        ("moving, fine", checksum(&moving, level(ghost::Level::Fine))),
        ("moving, fine, version 5", checksum_by(5, &moving, level(ghost::Level::Fine))),
        ("moving, default", checksum(&moving, Settings::default())),
        ("fusion", checksum(&shifted, fused)),
        ("planar", checksum(&planar, Settings::default())),
    ];
    let want: [(&str, u64); 7] = [
        ("shifted", 0xb73d031f0454d984),
        ("moving, off", 0xe549ac2da6357705),
        ("moving, fine", 0x4ed7c2d29f55fce5),
        ("moving, fine, version 5", 0xdcb5faf6379b175b),
        ("moving, default", 0x842f3e28f0133bcc),
        ("fusion", 0x07c7dc2c8d3f487e),
        ("planar", 0xdf1ed1eeb1e606dd),
    ];
    assert!(got == want, "{}", got.map(|(n, v)| format!("(\"{n}\", {v:#018x})")).join(", "));
}
