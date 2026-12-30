//! Wide-angle correction: settings with the fitted crop, and the time of the geometry remap with and without it.
//!
//! `cargo run --release -p develop --example wide_angle_check -- fit W H FOCAL35 AMOUNT DIR [L R T B] [whole]`
//!   prints settings JSON (crop fitted as in the app) for an upright image W × H; DIR = h|v|b
//! `cargo run --release -p develop --example wide_angle_check -- time`
//!   times `geometry::apply_f32` for Merrill, Quattro H and 45 MP sizes: crop only vs. crop + correction

use develop::wide_angle::{Direction, WideAngle};
use develop::Settings;

fn wide(focal: f32, amount: f32, dir: &str, sides: [f32; 4]) -> WideAngle {
    let direction = match dir {
        "v" => Direction::Vertical,
        "b" => Direction::Both,
        _ => Direction::Horizontal,
    };
    WideAngle { on: true, amount, direction, left: sides[0], right: sides[1], top: sides[2], bottom: sides[3], focal35: focal }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("fit") => {
            let n = |i: usize| a.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let (w, h) = (n(1) as usize, n(2) as usize);
            let mut s = Settings::default();
            s.wide_angle = wide(n(3), n(4), a.get(5).map_or("h", String::as_str), [n(6), n(7), n(8), n(9)]);
            develop::geometry::fit_crop(&mut s, w, h, 0, a.iter().any(|v| v == "whole"));
            println!("{}", serde_json::to_string(&s).unwrap());
        }
        Some("time") => {
            for (name, w, h) in [("Merrill", 4704usize, 3136usize), ("Quattro H", 6192, 4128), ("45 MP", 8256, 5504)] {
                let img = develop::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data: (0..w * h * 3).map(|i| (i % 997) as f32 / 997.0).collect(), detail: None };
                // reference: a slight crop (the same remap stage without the correction)
                let mut base = Settings::default();
                base.crop = [0.5, 0.5, 0.9, 0.9];
                let mut on = Settings::default();
                on.wide_angle = wide(14.0, 1.0, "h", [0.3, 0.3, 0.0, 0.0]);
                develop::geometry::fit_crop(&mut on, w, h, 0, false);
                for (label, s) in [("crop only", &base), ("crop + wide angle", &on)] {
                    let mut best = f64::MAX;
                    for _ in 0..3 {
                        let t = std::time::Instant::now();
                        let out = develop::geometry::apply_f32(img.clone(), s, 0);
                        best = best.min(t.elapsed().as_secs_f64() * 1e3);
                        std::hint::black_box(out.data.len());
                    }
                    println!("{name:10} {w}×{h} {label:18} {best:7.1} ms");
                }
            }
        }
        _ => eprintln!("usage: wide_angle_check fit W H FOCAL35 AMOUNT DIR [L R T B] [whole] | time"),
    }
}
