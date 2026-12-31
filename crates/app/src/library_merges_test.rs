//! The merged photos of the library: which there are, whose frames they are, and looking into one of another folder
//! without the grid losing its place. Uses the library of `library_hdr_test.rs`.

use super::*;

fn merge(b: &mut LibraryView, lib: &Lib, images: &[i64]) -> library::merge::Created {
    b.selection = images.iter().copied().collect();
    b.active = Some(images[0]);
    b.nothing_selected = false;
    let req = crate::hdr_ui::request(b.hdr_candidates(Some(images[0]))).unwrap();
    let p = b.prepare_merge(crate::hdr_ui::Request { stack: true, keyword: String::new(), ..req });
    let (c, _, _, _) = create_merge(&lib.db, &p).unwrap();
    b.reload_now();
    c
}

/// Every frame knows its merged photos, the merged photo its frames; after a removal nobody does.
#[test]
fn frames_know_what_they_are_part_of() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let lib = library("part-of");
    let ctx = egui::Context::default();
    let mut b = view(&ctx, &lib);
    assert!(b.merges.all().is_empty());
    let one = merge(&mut b, &lib, &lib.bracket);
    let two = merge(&mut b, &lib, &lib.bracket[..2]);
    let of = |b: &LibraryView, i: i64| { let mut v: Vec<i64> = b.merges_of(i).iter().map(|m| m.image).collect(); v.sort(); v };
    assert_eq!(b.merges.all().len(), 2);
    assert_eq!(of(&b, lib.bracket[0]), [one.image, two.image]);
    assert_eq!(of(&b, lib.bracket[2]), [one.image]);
    assert!(of(&b, lib.singles[0]).is_empty() && of(&b, one.image).is_empty());
    assert_eq!(b.merges.get(one.image).unwrap().frames(), 3, "the frames without the result");
    // the menu of a frame leads into both
    assert_eq!(b.photo_menu_of(lib.bracket[0], vec![lib.bracket[0]]).part_of.len(), 2);
    // the row "Zusammengefügt": each on a tile of its own, though both lie in one stack
    b.set_source(Source::Merged);
    b.apply_filter();
    let mut tiles = shown(&b);
    tiles.sort();
    assert_eq!(tiles, [one.image, two.image]);
    b.remove_merge_now(vec![two.file]);
    settle(&mut b, &ctx);
    b.reload_now();
    assert_eq!(of(&b, lib.bracket[0]), [one.image]);
    b.apply_filter();
    assert_eq!(shown(&b), [one.image]);
    // back with ⌘Z
    assert!(b.manage_undo());
    settle(&mut b, &ctx);
    b.reload_now();
    assert_eq!(b.merges.all().len(), 2);
    drop(b);
    let _ = sysdirs::vfs::remove_dir_all(&lib.dir);
}

/// Folder A with a filter and three photos selected, looked into a merged photo of folder B: source, filter, selection
/// and the place of the grid are as before; the other photo is in the list only meanwhile.
#[test]
fn a_look_into_another_folder_changes_nothing() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let lib = library("guest");
    let ctx = egui::Context::default();
    let mut b = view(&ctx, &lib);
    let c = merge(&mut b, &lib, &lib.bracket);
    let root = b.folder.iter().find(|o| o.path == "sigma/").unwrap().root;
    b.set_source(Source::Folder(root, "sigma/".into()));
    b.filter.stars_min = 0;
    b.refilter = true;
    b.apply_filter();
    let before = shown(&b);
    // (the series is folded: its tile and nothing else)
    let picked: HashSet<i64> = before.iter().copied().collect();
    b.selection = picked.clone();
    b.active = Some(before[0]);
    b.nothing_selected = false;
    let place = b.place(true);
    b.look_at(c.image);
    assert_eq!(b.active, Some(c.image));
    assert_eq!(shown(&b).last(), Some(&c.image), "the guest is there");
    assert!(matches!(&b.source, Source::Folder(_, p) if p == "sigma/"));
    // a reload in between does not send it away
    b.reload_now();
    b.apply_filter();
    assert!(shown(&b).contains(&c.image) && b.active == Some(c.image));
    b.return_to(place);
    assert_eq!(shown(&b), before);
    assert_eq!(b.selection, picked);
    assert_eq!(b.active, Some(before[0]));
    b.selection.clear();
    b.restore_grid();
    assert_eq!(b.selection, picked, "the grid opens as it was left");
    drop(b);
    let _ = sysdirs::vfs::remove_dir_all(&lib.dir);
}

/// Photos chosen in the grid for a merged photo: those of another folder stay chosen, its own frames do not count.
#[test]
fn photos_chosen_in_two_folders_go_together() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let lib = library("pick");
    let ctx = egui::Context::default();
    let mut b = view(&ctx, &lib);
    let c = merge(&mut b, &lib, &lib.bracket[..2]);
    let m = b.merges.get(c.image).unwrap().clone();
    let target = crate::merge_add::Target::merged(&m, b.hdr_rows_of_files(&m.sources));
    let folder_of = |b: &LibraryView, i: i64| { let o = b.rows[b.index[&i]].folder; b.folder.iter().find(|x| x.id == o).map(|x| Source::Folder(x.root, x.path.clone())).unwrap() };
    let (here, there) = (folder_of(&b, lib.far[0]), folder_of(&b, lib.singles[0]));
    assert!(here != there, "two folders");
    let step = |b: &mut LibraryView, to: &Source| { b.set_source(to.clone()); b.apply_filter(); b.pick_step(); };
    step(&mut b, &here);
    let place = b.place(true);
    b.pick_begin(library_merge_pick::Picking::new(target), Vec::new());
    b.pick_step();
    assert!(b.selected_ids().is_empty(), "nothing is chosen at the start");
    b.click(lib.far[0], false, false);
    b.pick_step();
    step(&mut b, &there);
    assert!(b.selected_ids().is_empty(), "the active photo of another folder is not chosen");
    b.click(lib.singles[0], false, false);
    b.pick_step();
    step(&mut b, &here);
    assert!(b.selected_ids().contains(&lib.far[0]), "selected again where it is shown");
    for i in lib.bracket.iter() {
        b.click(*i, true, false);
    }
    b.pick_step();
    let p = b.pick_take().unwrap();
    let mut rows: Vec<i64> = b.pick_rows(&p).iter().map(|r| r.image).collect();
    rows.sort();
    let mut want = vec![lib.far[0], lib.bracket[2]];
    want.sort();
    assert_eq!(rows, want, "neither its own frames nor what is no RAW");
    assert!(b.selected_ids().is_empty());
    b.set_source(there);
    assert!(!b.is_at(&place));
    let again = place.clone();
    b.filter.stars_min = 3;
    b.apply_filter();
    b.return_to(place);
    assert!(b.is_at(&again) && b.source == here && b.filter.stars_min == 0, "back where the choice was begun");
    drop(b);
    let _ = sysdirs::vfs::remove_dir_all(&lib.dir);
}
