//! Finished pictures (JPEG, TIFF; also PNG and HEIC where the photo opens) as the frames of a focus stack. They are read
//! as the photo itself is opened: linear sRGB, the embedded profile converted, 16 bits kept; a colour outside sRGB is a
//! value below 0 or above 1 and stays one. The camera's white balance and tone are in the picture already, so the stack
//! has a neutral white balance and is developed as a finished picture ([`crate::RawDoc`], `finished`). The orientation
//! is that of the reference, as for a RAW.

use merge_core::frames::{from_planar, Frame};
use std::path::Path;

/// From here on a value counts as blown: the last four steps of an 8-bit picture.
const CLIP: f32 = 0.97;

/// Is `path` a finished picture?
pub fn is_finished(path: &Path) -> bool {
    crate::doc::is_image(path)
}

/// One frame.
pub fn frame(path: &Path) -> Result<Frame, focus::Error> {
    let unreadable = || focus::Error::Read { path: path.to_path_buf(), why: "the picture cannot be decoded".into() };
    let (w, h, px, orientation) = crate::host::get().image_linear_full(path).ok_or_else(unreadable)?;
    Ok(from_planar(path.to_path_buf(), crate::doc::info_for_image(path, w, h, orientation), px, w, h, [CLIP; 3]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merged::MergedSource;
    use develop::export::Format;
    use focus::synth::{scene, score, Shot, Stack};
    use focus::{Settings, Source};
    use graineo_color::Space;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    const SHOT: Shot = Shot { w: 640, h: 420, n: 9, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0002, read: 5e-7 };

    /// The frames as a camera (or a converter) writes them: white-balanced, in the colour space `space`.
    fn write(s: &Stack, dir: &Path, format: Format, space: Space, eight: bool) -> Vec<PathBuf> {
        (0..s.len())
            .map(|i| {
                let f = s.load(i).unwrap();
                let wb = f.info.wb.unwrap();
                let linear: Vec<f32> = f.planar.unwrap().iter().flat_map(|p| [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]]).collect();
                let path = dir.join(format!("{i:03}.{}", if matches!(format, Format::Tiff16) { "tif" } else { "jpg" }));
                let data: Vec<u16> = linear.iter().map(|v| (graineo_color::srgb_encode(v.clamp(0.0, 1.0)) * 65535.0).round() as u16).collect();
                if eight {
                    image::RgbImage::from_raw(f.w as u32, f.h as u32, data.iter().map(|v| (v / 257) as u8).collect()).unwrap().save_with_format(&path, image::ImageFormat::Tiff).unwrap();
                } else {
                    let data = graineo_color::transcode_srgb16(&data, space).unwrap();
                    develop::export::write_finished(&develop::Rgb16 { width: f.w, height: f.h, data }, &path, format, space, &Default::default()).unwrap();
                }
                path
            })
            .collect()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("graineo-finished-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn stack() -> Stack {
        let mut s = Stack::new(scene("slope", &SHOT), SHOT, 3);
        s.sensor = raw::Sensor::Linear;
        s
    }

    fn run<T>(f: impl FnOnce(&focus::Control) -> Result<T, focus::Error>) -> T {
        f(&focus::Control { cancel: &AtomicBool::new(false), progress: &|_| {} }).unwrap()
    }

    /// A stack of pictures is nearly as good as one of the values they were made from, in 8 and 16 bits and whatever
    /// their profile.
    #[test]
    fn finished_pictures_stack_like_raws() {
        let s = stack();
        let merged = |source: &dyn Source| {
            let p = run(|ctl| focus::plan(source, &Settings::default(), None, ctl));
            assert!(p.report.warnings.is_empty(), "{:?}", p.report.warnings);
            let m = run(|ctl| focus::fuse(source, &p, focus::Method::Auto, None, ctl));
            let mut whole = vec![[0f32; 3]; SHOT.w * SHOT.h];
            (0..m.h).for_each(|y| whole[(p.area.y + y) * SHOT.w + p.area.x..][..m.w].copy_from_slice(&m.px[y * m.w..][..m.w]));
            score(&s, &whole, p.area)
        };
        let best = merged(&s);
        println!("linear values: {:.2} dB, colour {:.2}", best.psnr, best.de00);
        for (name, format, space, eight, loss) in [
            ("tiff16-p3", Format::Tiff16, Space::DisplayP3, false, 0.5),
            ("tiff16-prophoto", Format::Tiff16, Space::ProPhotoRgb, false, 0.5),
            ("tiff8", Format::Tiff16, Space::Srgb, true, 1.0),
            ("jpeg-srgb", Format::Jpeg { quality: 92 }, Space::Srgb, false, 1.5),
            ("jpeg-adobe", Format::Jpeg { quality: 92 }, Space::AdobeRgb, false, 1.5),
        ] {
            let dir = folder(name);
            let files = write(&s, &dir, format, space, eight);
            let got = merged(&crate::focus_merged::Files::new(&files));
            println!("{name}: {:.2} dB, colour {:.2}", got.psnr, got.de00);
            assert!(got.psnr > best.psnr - loss && got.de00 < best.de00 + 1.0, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The whole way: the stack opens as a finished picture, turned like its reference, with the pixels of the stack.
    #[test]
    fn a_stack_of_pictures_opens_as_a_picture() {
        let s = stack();
        let dir = folder("open");
        let files = write(&s, &dir, Format::Jpeg { quality: 95 }, Space::Srgb, false);
        // held upright: EXIF orientation 6
        for f in &files {
            let b = std::fs::read(f).unwrap();
            let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
            std::fs::write(f, [&b[..2], &exif[..], &b[2..]].concat()).unwrap();
        }
        let key = format!("finished-test-{}", std::process::id());
        let src = MergedSource::new_focus(-7, files, Settings::default(), key.clone(), String::new());
        let meta = crate::merged::compute(&src, &AtomicBool::new(false), &|_, _| {}, &mut |_, _| {}).unwrap();
        let doc = crate::RawDoc::open_merged(&dir.join("stack"), src, &|| true).unwrap().unwrap();
        assert!(doc.finished && doc.merged.is_some());
        assert_eq!(doc.orientation, 1);
        assert_eq!(Some(doc.full_size), meta.size());
        let full = doc.full_base().unwrap();
        assert_eq!([full.w, full.h], doc.full_size, "the stack, not its reference");
        let stored = crate::merged::read_full(&key).unwrap();
        assert!(full.px == stored.px);
        // developed neutrally it shows its values
        let shown = doc.render_preview(&develop::Settings::default().finished_start());
        assert_eq!([shown.width, shown.height], [full.w, full.h]);
        let off: f64 = shown.data.iter().zip(full.px.iter().flatten()).map(|(a, b)| (*a as f64 / 65535.0 - graineo_color::srgb_encode(b.clamp(0.0, 1.0)) as f64).abs()).sum::<f64>() / shown.data.len() as f64;
        println!("shown against the values: {:.4}", off);
        assert!(off < 0.004);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Watched, held and let go, the stack comes out as it does alone; what is seen on the way are its frames one by one,
    /// and with the computation it is gone. Cancelled while held it ends.
    #[test]
    fn a_stack_can_be_watched_and_held() {
        use crate::merged::{go_on, hold, jobs, run_job_flag, set_live};
        use std::sync::atomic::Ordering::SeqCst;
        use std::sync::Arc;
        const FILE: i64 = 990_071;
        let wait = |what: &str, f: &dyn Fn() -> bool| {
            let t = std::time::Instant::now();
            while !f() {
                assert!(t.elapsed().as_secs() < 60, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let dir = folder("watched");
        let files = write(&stack(), &dir, Format::Tiff16, Space::Srgb, false);
        let src = |key: &str| MergedSource::new_focus(FILE, files.clone(), Settings::default(), format!("{key}-{}", std::process::id()), String::new());
        crate::merged::compute(&src("alone"), &AtomicBool::new(false), &|_, _| {}, &mut |_, _| {}).unwrap();
        let alone = crate::merged::read_full(&src("alone").key).unwrap();
        // (nothing kept: the frames are read again)
        set_live(None);
        set_live(Some(FILE));
        let seen = src("seen");
        let doc = crate::RawDoc::open_merged(&dir.join("stack"), seen.clone(), &|| true).unwrap().unwrap();
        assert!(doc.stands_in());
        let look = |after| crate::focus_build::developed(&doc, after, &develop::Settings::default());
        // (a failed check must not leave the job waiting)
        struct GoOn;
        impl Drop for GoOn {
            fn drop(&mut self) {
                go_on();
            }
        }
        let held = || jobs().iter().any(|j| j.file == FILE && j.held);
        assert!(look(None).is_none(), "nothing runs");
        hold(FILE);
        std::thread::scope(|s| {
            let _go_on = GoOn;
            let job = s.spawn(|| run_job_flag(&seen, "seen", Default::default(), &mut |_, _| {}, &mut |_, _| {}));
            wait("held", &held);
            wait("the reference", &|| look(None).is_some_and(|l| l.1.is_some()));
            let (stand, image) = look(None).unwrap();
            assert_eq!(stand.done, [4], "the reference alone");
            let image = image.unwrap();
            let stands = doc.render_preview(&develop::Settings::default());
            assert!((image.width as f32 / image.height as f32 - stands.width as f32 / stands.height as f32).abs() < 0.02, "the whole sensor");
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(held() && jobs()[0].remaining_secs().is_none());
            let (same, none) = look(Some((stand.build, 1))).unwrap();
            assert!(same == stand && none.is_none(), "nothing new while held");
            go_on();
            wait("more frames", &|| look(None).is_none_or(|l| l.0.done.len() > 1));
            job.join().unwrap().unwrap();
        });
        assert!(look(None).is_none() && !held());
        assert!(crate::merged::read_full(&seen.key).unwrap().px == alone.px, "watching changed the result");
        set_live(None);
        set_live(Some(FILE));
        hold(FILE);
        let (gone, cancel) = (src("gone"), Arc::new(AtomicBool::new(false)));
        std::thread::scope(|s| {
            let _go_on = GoOn;
            let job = s.spawn(|| run_job_flag(&gone, "gone", cancel.clone(), &mut |_, _| {}, &mut |_, _| {}));
            wait("held", &held);
            cancel.store(true, SeqCst);
            assert!(job.join().unwrap().is_err());
        });
        assert!(!crate::merged::cached(&gone.key) && !crate::merged::preview_cached(&gone.key) && jobs().iter().all(|j| j.file != FILE));
        set_live(None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pictures_of_another_size_are_named() {
        let dir = folder("sizes");
        let files: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("{i}.png"))).collect();
        for (i, f) in files.iter().enumerate() {
            image::RgbImage::from_fn(400, 300 + i as u32 / 2 * 20, |x, y| image::Rgb([(x * 7 % 200) as u8, (y * 5 % 200) as u8, 90])).save(f).unwrap();
        }
        let source = crate::focus_merged::Files::new(&files);
        let ctl = focus::Control { cancel: &AtomicBool::new(false), progress: &|_| {} };
        let Err(focus::Error::Mismatch { path }) = focus::plan(&source, &Settings::default(), None, &ctl).map(|_| ()) else { panic!() };
        assert_eq!(path, files[2]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
