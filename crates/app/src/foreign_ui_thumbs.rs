//! Small example photos of a foreign label value (the questions of `foreign_ui_mapping.rs`), from the library's
//! preview cache only: read on a thread (never in the drawing), nothing is generated for them; a photo without a
//! cached preview shows an empty square.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use eframe::egui;

#[derive(Default)]
struct Cache {
    ready: HashMap<i64, Option<egui::ColorImage>>,
    textures: HashMap<i64, egui::TextureHandle>,
    asked: HashSet<i64>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Cache::default))
}

/// The texture of photo `image`, loaded once in the background; `None` while it loads or when there is none.
pub fn texture(ctx: &egui::Context, image: i64) -> Option<egui::TextureHandle> {
    let ask = with(|c| {
        if let Some(t) = c.textures.get(&image) {
            return Err(Some(t.clone()));
        }
        if let Some(Some(img)) = c.ready.remove(&image) {
            let t = ctx.load_texture(format!("foreign-example-{image}"), img, egui::TextureOptions::LINEAR);
            c.textures.insert(image, t.clone());
            return Err(Some(t));
        }
        Ok(c.asked.insert(image))
    });
    match ask {
        Err(t) => t,
        Ok(true) => {
            let ctx = ctx.clone();
            sysdirs::thread::background("foreign-example", move || {
                let img = load(image);
                with(|c| c.ready.insert(image, img));
                ctx.request_repaint();
            });
            None
        }
        Ok(false) => None,
    }
}

/// The cached small preview of the photo's file, made small enough for a 40 pt square.
fn load(image: i64) -> Option<egui::ColorImage> {
    let db = library::db::Db::read_only(&library::db_path()).ok()?;
    let (path, size, mtime): (String, Option<i64>, Option<i64>) = db
        .conn
        .query_row(
            "SELECT s.path || o.path || d.name, d.size, d.mtime FROM image i JOIN file d ON d.id = i.file JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root WHERE i.id = ?1",
            [image],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    let key = library::preview::cache_key(&path, size.unwrap_or(0), mtime.unwrap_or(0));
    let file = library::preview::file_in(&library::cache_folder(), key, library::preview::small());
    let bytes = sysdirs::vfs::read(file).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.thumbnail(160, 160).to_rgb8();
    Some(egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()))
}
