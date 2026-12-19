//! The library's previews made by the engine (browser): a [`library::preview::Maker`] that sends each job as
//! `Job::PreviewLoad` through the engine link (the interface worker has no threads; the engine reads the file as the
//! desktop's generator threads do).

use engine::jobs::{Job, JobResult};
use library::preview::{Maker, Meta};

pub struct EngineMaker;

impl Maker for EngineMaker {
    fn make(&self, job: library::preview::Job, done: Box<dyn FnOnce(Result<(image::RgbImage, Meta), String>) + Send>) {
        let request = engine::preview_maker::Request { path: job.path, format: job.format, key: job.key, level: job.level, orientation: job.orientation };
        let done = std::sync::Arc::new(std::sync::Mutex::new(Some(done)));
        let at_end = done.clone();
        engine::link::current().submit(
            Job::PreviewLoad { job: request },
            Box::new(move |r| {
                let JobResult::PreviewLoaded { result, .. } = r else { return };
                let Some(done) = done.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
                done(result.and_then(|l| {
                    let meta = Meta { width: l.photo_width, height: l.photo_height, capture: l.capture, camera: l.camera };
                    image::RgbImage::from_raw(l.width, l.height, l.rgb).map(|img| (img, meta)).ok_or_else(|| "preview: size does not match".to_string())
                }));
            }),
            // a job that ended without its answer still ends the generator's job (an error tile, not a tile that loads
            // for ever)
            Box::new(move || {
                if let Some(done) = at_end.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    done(Err("preview: the engine ended the job without an answer".into()));
                }
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The generator with the engine as its maker (the browser's way, here through the in-process link) hands back
    /// the same preview as reading it directly.
    #[test]
    fn engine_maker_gives_the_generators_preview() {
        let dir = sysdirs::process::temp_dir().join(format!("graineo-maker-{}", sysdirs::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("a.jpg");
        image::RgbImage::from_fn(64, 32, |x, y| image::Rgb([x as u8 * 3, y as u8 * 7, 90])).save(&path).unwrap();
        let cache = std::sync::Arc::new(library::preview::Cache::open(&dir.join("cache")));
        let g = library::preview::Generator::with_maker(cache, std::sync::Arc::new(EngineMaker), Box::new(|_| {}));
        let job = library::preview::Job { file: 1, path: path.clone(), format: "JPG".into(), key: 11, level: 256, orientation: None, image: 0, copy: false };
        g.visible(vec![job]);
        let t = sysdirs::clock::Instant::now();
        let got = loop {
            if let Some(o) = g.fetch().into_iter().next() {
                break o;
            }
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let (want, _) = library::preview::load_upright(&path, "JPG", 256, None).unwrap();
        assert_eq!((got.key, got.level, got.error), (11, 256, None));
        assert!(got.image.expect("image") == want);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
