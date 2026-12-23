//! Statistics of the semantic search on a copy of a real library (only numbers, no photos).
//! `GRAINEO_SEM_PROBE_DB=<copy of library.sqlite> GRAINEO_SEM_PROBE_TEXT=<text-encoder module folder>
//!  cargo test -p library --test semantic_threshold_probe -- --ignored --nocapture`
use library::similar::{keep, limits, scored, Vectors};

#[test]
#[ignore]
fn probe() {
    let (Some(db), Some(dir)) = (std::env::var_os("GRAINEO_SEM_PROBE_DB"), std::env::var_os("GRAINEO_SEM_PROBE_TEXT")) else {
        eprintln!("GRAINEO_SEM_PROBE_DB / GRAINEO_SEM_PROBE_TEXT missing, skipped");
        return;
    };
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut v = Vectors::empty();
    let mut st = conn.prepare("SELECT file, vec FROM image_vector").unwrap();
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))).unwrap();
    let mut norms = Vec::new();
    for r in rows {
        let (f, b) = r.unwrap();
        let x: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        norms.push(x.iter().map(|a| a * a).sum::<f32>().sqrt());
        v.insert_into(f, &x);
    }
    let n = v.count();
    let nmin = norms.iter().cloned().fold(f32::MAX, f32::min);
    let nmax = norms.iter().cloned().fold(0.0, f32::max);
    // pairwise similarity of the images (degenerate vectors would all be near 1)
    let all: Vec<(i64, Vec<f32>)> = v.entries().map(|(f, x)| (f, x.to_vec())).collect();
    let mut pair = Vec::new();
    for i in (0..all.len()).step_by(7) {
        for j in (i + 1..all.len()).step_by(11) {
            pair.push(all[i].1.iter().zip(&all[j].1).map(|(a, b)| a * b).sum::<f32>());
        }
    }
    let pm = pair.iter().sum::<f32>() / pair.len() as f32;
    println!("vectors {n}, norm {nmin:.4}..{nmax:.4}, image-image cos mean {pm:.3}");
    if let Some(img_dir) = std::env::var_os("GRAINEO_SEM_PROBE_IMAGE") {
        // recompute a sample from the original files (read only) and compare with the stored vectors
        let ie = library::semantic::ImageEncoder::load(std::path::Path::new(&img_dir)).unwrap();
        let mut st = conn.prepare("SELECT f.id, r.path || d.path || f.name, f.format FROM file f JOIN folder d ON d.id = f.folder JOIN root_folder r ON r.id = d.root JOIN image_vector v ON v.file = f.id ORDER BY f.id").unwrap();
        let items: Vec<(i64, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect();
        let sample: Vec<&(i64, String, String)> = items.iter().step_by((items.len() / 16).max(1)).collect();
        let mut fresh: Vec<(i64, Vec<f32>)> = Vec::new();
        for (f, p, fmt) in sample {
            match library::preview::load(std::path::Path::new(p), fmt, 512) {
                Ok((img, _)) => fresh.push((*f, ie.embed(&img))),
                Err(e) => println!("file {f}: unreadable {e}"),
            }
        }
        let stored: std::collections::HashMap<i64, Vec<f32>> = v.entries().map(|(f, x)| (f, x.to_vec())).collect();
        let mut right = 0;
        for (f, x) in &fresh {
            let own = x.iter().zip(&stored[f]).map(|(a, b)| a * b).sum::<f32>();
            let best = fresh.iter().map(|(g, _)| (*g, x.iter().zip(&stored[g]).map(|(a, b)| a * b).sum::<f32>())).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            right += (best.0 == *f) as usize;
            println!("recompute file {f}: cos(fresh, stored own) {own:.3}, best stored match file {} ({:.3})", best.0, best.1);
        }
        println!("recompute: own stored vector is the best match for {right}/{}", fresh.len());
    }
    let enc = library::semantic::TextEncoder::load(std::path::Path::new(&dir)).unwrap();
    let anchors = library::semantic_anchor::Anchors::build(&|t| enc.embed(t), &v, None);
    let (floor, gap) = limits(library::similar::DEFAULT_STRICTNESS, n);
    println!("limits at default strictness: floor z {floor:.2}, gap {gap:.2}");
    let nulls: Vec<Vec<f32>> = ["a photo", "a picture", "an image", "photo"].iter().map(|t| enc.embed(t)).collect();
    let null_sim: std::collections::HashMap<i64, f32> = v
        .entries()
        .map(|(f, x)| (f, nulls.iter().map(|q| q.iter().zip(x).map(|(a, b)| a * b).sum::<f32>()).sum::<f32>() / nulls.len() as f32))
        .collect();
    let mut beach_top: Vec<i64> = Vec::new();
    let bank = ["a dog", "a cat", "a car", "a city street", "a building", "food on a plate", "a person", "a portrait of a face", "a forest", "a mountain", "a flower", "a room interior", "a document with text", "a bird", "a bicycle", "a tree", "a computer", "a child", "a crowd", "a road", "a field of grass", "a night scene", "a river", "a beach", "the sea", "a sunset", "snow", "a boat", "a horse", "a shop", "a kitchen", "a toy", "a painting", "a window", "a wall", "a cup of coffee", "a sign", "a train", "an airplane", "a garden"];
    let bvec: Vec<Vec<f32>> = bank.iter().map(|t| enc.embed(t)).collect();
    let stats: std::collections::HashMap<i64, (f32, f32)> = v.entries().map(|(f, x)| {
        let c: Vec<f32> = bvec.iter().map(|q| q.iter().zip(x).map(|(a, b)| a * b).sum::<f32>()).collect();
        let m = c.iter().sum::<f32>() / c.len() as f32;
        let sd = (c.iter().map(|y| (y - m).powi(2)).sum::<f32>() / c.len() as f32).sqrt();
        (f, (m, sd))
    }).collect();
    for q in ["sea", "beach", "sand", "waves", "sky", "water", "a photo of the sea", "people", "red", "meer", "car", "snow", "a cat", "xyzzy"] {
        let e = enc.embed(q);
        let mut s: Vec<f32> = v.all_similarities(&e).into_iter().map(|x| x.1).collect();
        s.sort_by(|a, b| b.total_cmp(a));
        let mean = s.iter().sum::<f32>() / s.len() as f32;
        let sd = (s.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / s.len() as f32).sqrt();
        let med = s[s.len() / 2];
        let l = scored(&v, None, &anchors, &e, 500);
        let mad = { let mut d: Vec<f32> = s.iter().map(|x| (x - med).abs()).collect(); d.sort_by(|a, b| a.total_cmp(b)); d[d.len() / 2] * 1.4826 };
        let mut diff: Vec<(i64, f32)> = v.all_similarities(&e).into_iter().map(|(f, c)| (f, c - null_sim[&f])).collect();
        diff.sort_by(|a, b| b.1.total_cmp(&a.1));
        let cnt = |t: f32| diff.iter().filter(|x| x.1 >= t).count();
        let mut pz: Vec<(i64, f32)> = v.all_similarities(&e).into_iter().map(|(f, c)| (f, (c - stats[&f].0) / stats[&f].1)).collect();
        pz.sort_by(|a, b| b.1.total_cmp(&a.1));
        let pc = |t: f32| pz.iter().filter(|x| x.1 >= t).count();
        let pov = pz.iter().take(40).filter(|x| beach_top.contains(&x.0)).count();
        println!("{q:>20}: prompt-z max {:.2} p10 {:.2} med {:.2} | n>=1.5 {} >=2 {} >=2.5 {} >=3 {} | top40∩beach {pov}", pz[0].1, pz[pz.len()/10].1, pz[pz.len()/2].1, pc(1.5), pc(2.0), pc(2.5), pc(3.0));
        if q == "beach" { beach_top = diff.iter().take(40).map(|x| x.0).collect(); }
        let ov = diff.iter().take(40).filter(|x| beach_top.contains(&x.0)).count();
        println!("{q:>20}: robust z top1 {:.2} top20 {:.2} | diff-null max {:.3} p10 {:.3} median {:.3} | n>=.02 {} >=.03 {} >=.04 {} >=.05 {} | top40∩beach {ov}",
            (s[0]-med)/mad, (s[19]-med)/mad, diff[0].1, diff[diff.len()/10].1, diff[diff.len()/2].1, cnt(0.02), cnt(0.03), cnt(0.04), cnt(0.05));
        println!(
            "{q:>20}: cos max {:.3} p10 {:.3} median {med:.3} mean {mean:.3} sd {sd:.3} | z top1 {:.2} top5 {:.2} top20 {:.2} | keep@0 {} keep@0.3 {} keep@1 {}",
            s[0], s[s.len() / 10], l[0].z, l[4].z, l[19].z, keep(&l, 0.0, n), keep(&l, 0.3, n), keep(&l, 1.0, n)
        );
    }
}
