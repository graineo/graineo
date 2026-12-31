//! Many small highlights on a slope (dew on a leaf): each tells of its own place only.

use crate::synth::{grain, paint, texture, Layer, Shot, Stack};
use crate::tests::{fuse, plan, quiet, whole};
use crate::{Method, Settings};

/// A slope from front to back strewn with drops that are blown out in the frames near their own focus: one per field of
/// `every` pixels.
fn dew(s: &Shot, every: f64, share: f64, light: f64) -> Vec<Layer> {
    let (w, h, last) = (s.w as f64, s.h as f64, (s.n - 1) as f64);
    // somewhere in its field, with a radius of one to three pixels
    let drop = move |x: f64, y: f64| {
        let (i, j) = ((x / every).floor(), (y / every).floor());
        let some = |seed: u64| grain(i, j, 1.0, seed);
        let (cx, cy, r) = ((i + 0.3 + 0.4 * some(1)) * every, (j + 0.3 + 0.4 * some(2)) * every, 1.0 + 2.0 * some(3));
        let blown = if some(4) < share { light } else { 0.3 + 0.4 * some(5) };
        blown * (r - (x - cx).hypot(y - cy) + 0.5).clamp(0.0, 1.0)
    };
    vec![Layer {
        colour: Box::new(move |x, y| {
            let ground = paint(texture(x, y, 71), [0.03, 0.025, 0.015], [0.3, 0.24, 0.16]);
            let hot = drop(x, y);
            ground.map(|v| v + hot)
        }),
        alpha: Box::new(|_, _| 1.0),
        depth: Box::new(move |x, y| last * (0.85 * y / h + 0.15 * x / w)),
    }]
}

/// A highlight tells the depth of the place it lies on, however many others there are. (All that hung together once
/// counted as one: blown in the first and in the last frame somewhere, it was placed at either end.)
#[test]
fn dew_lies_on_its_leaf() {
    let sh = Shot { w: 720, h: 480, n: 16, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0004, read: 1e-6 };
    // (pixels per drop, share of the blown ones, their light, share of the places told by them that may be off)
    for (every, share, light, may) in [(26.0, 1.0, 3.0, 0.05), (16.0, 0.05, 1.5, 0.1), (16.0, 0.05, 3.0, 0.05), (12.0, 0.02, 3.0, 0.05)] {
        let s = Stack::new(dew(&sh, every, share, light), sh, 7);
        quiet(|ctl| {
            let p = plan(&s, &Settings::default(), None, ctl).unwrap();
            let depth = s.depth();
            let (mut off, mut lit) = (0, 0);
            for (i, _) in p.depth.cells.iter().enumerate().filter(|(_, c)| c.lit) {
                let (x, y) = ((i % p.depth.w) * p.depth.cell + p.depth.cell / 2, (i / p.depth.w) * p.depth.cell + p.depth.cell / 2);
                if (40..sh.w - 40).contains(&x) && (40..sh.h - 40).contains(&y) {
                    (off, lit) = (off + ((p.depth.cells[i].at - depth[y * sh.w + x]).abs() > 2.5) as usize, lit + 1);
                }
            }
            let run = |m| crate::synth::score(&s, &whole(&fuse(&s, &p, m, None, ctl).unwrap(), p.area, sh.w, sh.h), p.area);
            let (auto, plain) = (run(Method::Auto), run(Method::Sharpest));
            println!("dew {every} {share} {light}: {off} of {lit} lit places off; psnr {:.2}, without a depth map {:.2}; glare {:.1}, {:.1}", auto.psnr, plain.psnr, auto.glare, plain.glare);
            assert!(lit > 0 && off as f32 <= may * lit as f32, "{off} of {lit}");
            assert!(auto.psnr > plain.psnr && auto.glare < plain.glare, "{:.2} {:.2}", auto.psnr, plain.psnr);
        });
    }
}
