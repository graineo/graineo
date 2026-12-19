//! An edit stored before process versions existed (no `process` field) must render the same bytes as before:
//! its look stage output is pinned by a checksum taken with graineo 1.6.3 (main 20ab8f59) on the same picture.

use develop::look::Geo;
use develop::{Rgb16, Settings};

/// Stored edit with every look slider whose kernel changed in process 2 (colour mixer, colour grading, clarity),
/// plus sharpening, curve-free.
const LEGACY_JSON: &str = r#"{"hsl":[[0.3,-0.4,0.2],[0.2,0.3,-0.2],[0,0.5,0],[0.4,-0.3,-0.3],[0,0.4,0.2],[-0.3,0.5,-0.4],[0,0,0],[0,-0.5,0]],
"grade_shadows":[220,0.5],"grade_midtones":[40,0.3],"grade_highlights":[45,0.4],"grade_balance":0.2,"clarity":0.4,"sharpen":0.5,"vibrance":0.2}"#;

/// Pinned checksum of the look stage on [`picture`] with [`LEGACY_JSON`] (graineo 1.6.3 until 1.10.1: 0xc7431f22).
/// Changed on purpose on 19.12.2026 (user decision): sharpening and clarity in saturated colours no longer carry the
/// noise of the weak channels onto the strong one (`look::luma_gain`, speckle fix). A bug fix, so stored edits may
/// change here; every other pinned value of this file stays.
const PINNED: u32 = 0x2405_c1d0;

fn picture() -> Rgb16 {
    let (w, h) = (96usize, 64usize);
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let hue = x as f32 / w as f32 * 6.0;
            let v = 0.15 + 0.8 * y as f32 / h as f32;
            let f = hue.fract();
            let rgb = match hue as u32 {
                0 => [1.0, f, 0.0],
                1 => [1.0 - f, 1.0, 0.0],
                2 => [0.0, 1.0, f],
                3 => [0.0, 1.0 - f, 1.0],
                4 => [f, 0.0, 1.0],
                _ => [1.0, 0.0, 1.0 - f],
            };
            // some texture so clarity and sharpening have something to act on
            let t = if (x / 3 + y / 3) % 2 == 0 { 0.9 } else { 1.0 };
            for c in rgb {
                data.push(((0.25 + 0.6 * c) * v * t * 65535.0) as u16);
            }
        }
    }
    Rgb16 { width: w, height: h, data }
}

#[test]
fn legacy_edit_renders_the_same_bytes() {
    let s: Settings = serde_json::from_str(LEGACY_JSON).unwrap();
    let mut img = picture();
    let geo = Geo::full(img.width, img.height);
    develop::look::apply(&mut img, &s, geo);
    let bytes: Vec<u8> = img.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let crc = crc32fast::hash(&bytes);
    eprintln!("legacy look checksum {crc:#010x}");
    if PINNED != 0 {
        assert_eq!(crc, PINNED, "a stored legacy edit renders differently");
    }
}

#[test]
fn legacy_edit_keeps_its_json_and_new_edits_are_current() {
    let s: Settings = serde_json::from_str(LEGACY_JSON).unwrap();
    assert_eq!(s.process, develop::process::LEGACY);
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("\"process\""), "legacy edits never get the field written");
    assert_eq!(Settings::default().process, develop::process::CURRENT);
    let modern = Settings { process: develop::process::CURRENT, ..s.clone() };
    assert!(serde_json::to_string(&modern).unwrap().contains(&format!("\"process\":{}", develop::process::CURRENT)));
    // the current kernels give a different picture, neutral settings the same bytes in both
    let (mut a, mut b) = (picture(), picture());
    let geo = Geo::full(a.width, a.height);
    develop::look::apply(&mut a, &s, geo);
    develop::look::apply(&mut b, &modern, geo);
    assert_ne!(a.data, b.data);
    let (mut a, mut b) = (picture(), picture());
    develop::look::apply(&mut a, &Settings { process: develop::process::LEGACY, ..Settings::default() }, geo);
    develop::look::apply(&mut b, &Settings::default(), geo);
    assert_eq!(a.data, b.data);
    assert_eq!(a.data, picture().data);
}

/// All process-2 look kernels at once, cold, from several threads in parallel (as preview and export do): must finish
/// (regression for a lazily built table inside the parallel pixel loop that deadlocked).
#[test]
fn current_kernels_in_parallel_never_hang() {
    let (tx, rx) = std::sync::mpsc::channel();
    for t in 0..4 {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut s: Settings = serde_json::from_str(LEGACY_JSON).unwrap();
            s.process = develop::process::CURRENT;
            s.raw.texture = 0.3;
            s.grade_fine.saturation = [0.2, 0.0, -0.1 * t as f32];
            let mut img = picture();
            let geo = Geo::full(img.width, img.height);
            develop::look::apply(&mut img, &s, geo);
            let _ = tx.send(());
        });
    }
    for _ in 0..4 {
        assert!(rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok(), "a look stage of process 2 hung");
    }
}

/// Pinned checksum of the look stage of a process-2 edit with texture and clarity (graineo 1.8 before texture moved
/// to medium detail, claude/v18 cda59e0e): process 2 keeps its fine-detail texture.
const PINNED_P2_TEXTURE: u32 = 0xcd20_c752;

#[test]
fn process_2_texture_renders_the_same_bytes() {
    let (w, h) = (640usize, 400usize);
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            // fine checks, medium stripes and a slow ramp
            let fine = if (x / 2 + y / 2) % 2 == 0 { 0.95 } else { 1.0 };
            let mid = 1.0 + 0.1 * ((x as f32 / 9.0).sin() * (y as f32 / 13.0).cos());
            let v = 0.2 + 0.6 * x as f32 / w as f32;
            for c in [1.0f32, 0.8, 0.6] {
                data.push((c * v * fine * mid * 60000.0) as u16);
            }
        }
    }
    let mut s = Settings { process: develop::process::MODERN, clarity: 0.2, ..Settings::default() };
    s.raw.texture = 0.6;
    let mut img = Rgb16 { width: w, height: h, data };
    // the pinned bytes are the processor's (the card path is compared with it in `look_chain`/`look_pixel` tests)
    develop::look_gpu::cpu_only(|| develop::look::apply(&mut img, &s, Geo::full(w, h)));
    let bytes: Vec<u8> = img.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let crc = crc32fast::hash(&bytes);
    eprintln!("process 2 texture checksum {crc:#010x}");
    assert_eq!(crc, PINNED_P2_TEXTURE, "a stored process-2 edit with texture renders differently");
}
