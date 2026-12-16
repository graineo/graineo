use super::*;
fn group() -> Group {
    Group {
        name: "Synthetic package".into(),
        package: true,
        entries: (0..189)
            .map(|i| Entry {
                key: format!("look:film:SYNTHETIC-{i}"),
                name: format!("Look {i:03}"),
                choice: Choice::Look(format!("film:SYNTHETIC-{i}")),
                available: true,
            })
            .collect(),
    }
}
fn draw(state: &mut State, group: &Group) -> (usize, egui::FullOutput) {
    let ctx = egui::Context::default();
    let mut requested = Vec::new();
    let output = crate::ui_test::run(
        &ctx,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300., 400.),
            )),
            ..Default::default()
        },
        |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                group_ui(
                    ui,
                    state,
                    LookView::Large,
                    group,
                    "look:film:SYNTHETIC-87",
                    &Settings::default(),
                    &HashMap::new(),
                    &HashSet::new(),
                    &mut requested,
                    &|_| None,
                );
            });
        },
    );
    (requested.len(), output)
}
#[test]
fn packs_collapsed_by_default_search_without_persistent_expansion() {
    let group = group();
    let mut state = State::default();
    state.area = Area::Look;
    assert_eq!(draw(&mut state, &group).0, 0);
    state.open_packages.insert(group.name.clone());
    let count = draw(&mut state, &group).0;
    assert!(
        count > 0 && count < 24,
        "{count} Vorschauen statt sichtbarer Teilmenge"
    );
    state.open_packages.clear();
    state.search = "Look 087".into();
    assert_eq!(draw(&mut state, &group).0, 1);
    assert!(state.open_packages.is_empty());
    state.search.clear();
    assert_eq!(draw(&mut state, &group).0, 0);
}
#[test]
fn offline_entries_request_no_thumbnails() {
    let mut group = group();
    for e in &mut group.entries {
        e.available = false;
    }
    let mut state = State::default();
    state.open_packages.insert(group.name.clone());
    let (count, output) = draw(&mut state, &group);
    assert_eq!(count, 0);
    assert!(output.shapes.iter().any(|s|matches!(&s.shape,egui::epaint::Shape::Text(t) if t.galley.text().contains("Nicht verfügbar"))));
}
#[test]
fn film_shelf_only_materials_bw_first_and_sorted_by_name() {
    let groups = film_groups();
    assert!(!groups.is_empty());
    // under "Film & Look" the plain films are collapsed behind the film looks
    assert_eq!(groups[0].name, "Schwarzweiß-Filme");
    for g in groups {
        assert!(g.package);
        let names: Vec<_> = g.entries.iter().map(|e| e.name.to_lowercase()).collect();
        assert!(names.windows(2).all(|w| w[0] <= w[1]));
        for e in g.entries {
            assert!(matches!(e.choice, Choice::Film(_)));
            assert!(develop::film::stock(&e.key).is_some());
            assert!(!e.key.starts_with("look:"));
        }
    }
}
#[test]
fn selection_keeps_saved_look_and_darkroom_values() {
    let mut s = Settings::default();
    s.raw.look = "film:OLD".into();
    s.film.paper = Some("test-paper".into());
    s.film.grain = 0.42;
    s.exposure = 0.7;
    let film = Choice::Film("test-film".into()).apply(&s);
    assert!(film.film.active);
    assert_eq!(film.raw, s.raw);
    assert_eq!(film.exposure, s.exposure);
    assert_eq!(film.film.grain, 0.42);
    assert!(film.film.paper.is_none());
    let look = Choice::Look("film:NEW".into()).apply(&film);
    assert!(!look.film.active);
    assert_eq!(look.film.stock, "test-film");
    assert_eq!(look.film.grain, 0.42);
    assert_eq!(look.raw.look, "film:NEW");
    let sigma = Choice::Sigma("Neutral".into()).apply(&film);
    assert!(!sigma.film.active);
    assert_eq!(sigma.raw, s.raw);
    assert_eq!(sigma.color_mode.as_deref(), Some("Neutral"));
}
/// A Sigma colour mode switches black and white off; the black-and-white entry switches it on and keeps the mode.
#[test]
fn sigma_colour_mode_switches_black_and_white_off() {
    let mono = Settings { monochrome: true, color_mode: Some("Vivid".into()), ..Settings::default() };
    let colour = Choice::Sigma("Neutral".into()).apply(&mono);
    assert!(!colour.monochrome);
    assert_eq!(colour.color_mode.as_deref(), Some("Neutral"));
    let camera = Choice::Sigma(String::new()).apply(&mono);
    assert!(!camera.monochrome && camera.color_mode.is_none());
    let mut film = colour.clone();
    film.film.active = true;
    let back = Choice::SigmaMono.apply(&film);
    assert!(back.monochrome && !back.film.active);
    assert_eq!(back.color_mode.as_deref(), Some("Neutral"));
    // other choices leave black and white as it is
    assert!(Choice::Film("x".into()).apply(&mono).monochrome);
    assert!(Choice::Look("y".into()).apply(&mono).monochrome);
}
/// Sigma photo set to black and white: the camera group offers black and white (selected, own key) and all colour modes.
#[test]
fn sigma_black_and_white_offers_the_colour_modes() {
    let modes = vec!["Neutral".to_string(), "Vivid".to_string()];
    let mono = Settings { monochrome: true, ..Settings::default() };
    let groups = look_groups(&mono, None, "Standard", &modes);
    let keys: Vec<_> = groups[0].entries.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, [SIGMA_MONO_KEY, "sigma:", "sigma:Neutral", "sigma:Vivid", "sigma:Linear", FOVEON_2003_KEY]);
    assert!(matches!(groups[0].entries[0].choice, Choice::SigmaMono));
    assert!(groups[0].entries[1..5].iter().all(|e| matches!(e.choice, Choice::Sigma(_))));
    assert_eq!(look_card(&mono, None, "Standard").0, SIGMA_MONO_KEY, "black and white is the selected tile");
    // in colour: the colour modes and the look "Foveon 2003"
    let colour = look_groups(&Settings::default(), None, "Standard", &modes);
    let keys: Vec<_> = colour[0].entries.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, ["sigma:", "sigma:Neutral", "sigma:Vivid", "sigma:Linear", FOVEON_2003_KEY]);
    assert_eq!(look_card(&Settings::default(), None, "Standard").0, "sigma:");
}
/// "Linear (Szene)": RAW look and Sigma mode set their start values (no noise reduction or sharpening); the white
/// balance and everything else stay as they were.
#[test]
fn linear_scene_sets_start_values() {
    let mut s = Settings::default();
    s.exposure = 0.3;
    s.sharpen = 0.5;
    let raw = Choice::Look(rawdev::learn::LINEAR_LOOK.into()).apply(&s);
    assert_eq!(raw.raw.look, "linear");
    assert_eq!((raw.raw.wb_mode.as_str(), raw.raw.temperature, raw.raw.tint), (s.raw.wb_mode.as_str(), s.raw.temperature, s.raw.tint));
    assert_eq!((raw.raw.nr_luma, raw.raw.nr_color, raw.sharpen), (0.0, 0.0, 0.0));
    assert_eq!(raw.exposure, 0.3);
    let sigma = Choice::Sigma(develop::settings::LINEAR_MODE.into()).apply(&s);
    assert!(sigma.is_linear());
    assert_eq!((sigma.white_balance.clone(), sigma.wb_mult, sigma.wb_temp), (s.white_balance.clone(), s.wb_mult, s.wb_temp));
    // no look of the browser changes the white balance
    for c in [Choice::Look("neutral".into()), Choice::Look(rawdev::learn::MATCHED_LOOK.into()), Choice::Sigma("Neutral".into()), Choice::SigmaMono] {
        let t = c.apply(&s);
        assert_eq!((t.raw.wb_mode.clone(), t.raw.temperature, t.white_balance.clone()), (s.raw.wb_mode.clone(), s.raw.temperature, s.white_balance.clone()));
    }
    assert_eq!((sigma.nr_luma, sigma.nr_chroma, sigma.sigma_sharpness), (develop::NR_OFF, develop::NR_OFF, -2.0));
    // other modes and looks leave these sliders alone
    let other = Choice::Sigma("Vivid".into()).apply(&s);
    assert_eq!((other.nr_luma, other.sharpen, other.white_balance.clone()), (s.nr_luma, s.sharpen, s.white_balance.clone()));
    assert_eq!(look_card(&sigma, None, "Standard").0, "sigma:Linear");
}
#[test]
fn fold_state_persisted_in_english_and_foreign_version_kept() {
    let root = std::path::PathBuf::from(engine::env::var_os("GRAINEO_DATA_DIR").unwrap())
        .join("profile-browser-state-test");
    sysdirs::vfs::create_dir_all(&root).unwrap();
    let p = root.join("profile-browser.json");
    let mut state = State::default();
    state.area = Area::Look;
    state.open_packages.insert("Synthetic package".into());
    state.search = "transient".into();
    state.to_file(&p).unwrap();
    let bytes = sysdirs::vfs::read(&p).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["area"], serde_json::json!("look"));
    assert!(json["openLookPackages"].is_array());
    assert!(json.get("suche").is_none());
    assert_eq!(
        json.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["area", "closedLookGroups", "openLookPackages", "version"]
    );
    let again = State::from_file(&p);
    assert_eq!(again.area, Area::Look);
    assert!(again.open_packages.contains("Synthetic package"));
    assert!(again.search.is_empty());
    let future = br#"{"version":99,"future":42}"#;
    sysdirs::vfs::write(&p, future).unwrap();
    let future_state = State::from_file(&p);
    future_state.to_file(&p).unwrap();
    assert_eq!(sysdirs::vfs::read(&p).unwrap(), future);
}
#[test]
fn selected_missing_look_stays_visible_in_browser_header() {
    let root = std::path::PathBuf::from(engine::env::var_os("GRAINEO_DATA_DIR").unwrap())
        .join("profile-browser-photo-test");
    sysdirs::vfs::create_dir_all(&root).unwrap();
    image::RgbImage::from_pixel(900, 600, image::Rgb([100, 80, 60]))
        .save(root.join("sample.png"))
        .unwrap();
    let ctx = egui::Context::default();
    let _app_lock = crate::ui_test::app_lock();
    let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
    app.open_folder_inner(root);
    app.to_single_image();
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while app.current.as_ref().is_none_or(|c| c.texture.is_none()) || app.loading.is_some() {
        app.handle_results(&ctx);
        app.schedule(0.);
        assert!(sysdirs::clock::Instant::now() < deadline);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    }
    let index = app.current.as_ref().unwrap().index;
    let s = &mut app.entries[index].settings;
    s.raw.look = "film:SYNTHETIC-NOT-INSTALLED".into();
    s.raw.look_name = "Selected hidden look".into();
    s.raw.look_package = "Synthetic package".into();
    app.profile_choice.area = Area::Look;
    app.profile_browser = true;
    let output = crate::ui_test::run(
        &ctx,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300., 700.),
            )),
            ..Default::default()
        },
        |ui| app.profile_browser_ui(ui),
    );
    assert!(output.shapes.iter().any(|s|matches!(&s.shape,egui::epaint::Shape::Text(t) if t.galley.text().contains("Selected hidden look"))));
    assert!(output.shapes.iter().any(|s|matches!(&s.shape,egui::epaint::Shape::Text(t) if t.galley.text().contains("Nicht verfügbar"))));
}

#[test]
fn pack_header_click_toggles_without_jumping() {
    let ctx = egui::Context::default();
    let mut state = State::default();
    let group = group();
    let mut point = egui::Pos2::ZERO;
    let mut frame = |time: f64, events: Vec<egui::Event>| {
        let mut requested = Vec::new();
        let mut changed = false;
        let _ = crate::ui_test::run(
            &ctx,
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300., 400.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                point = ui.cursor().min + egui::vec2(20., 16.);
                let result = group_ui(
                    ui,
                    &mut state,
                    LookView::Large,
                    &group,
                    "",
                    &Settings::default(),
                    &HashMap::new(),
                    &HashSet::new(),
                    &mut requested,
                    &|_| None,
                );
                changed = result.state_dirty;
            },
        );
        (
            point,
            changed,
            requested.len(),
            state.open_packages.contains(&group.name),
        )
    };
    let (p, _, count, open) = frame(1., vec![]);
    assert_eq!(count, 0);
    assert!(!open);
    let event = |pressed| egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(2., vec![egui::Event::PointerMoved(p), event(true)]);
    let (p2, changed, count, open) = frame(2.05, vec![event(false)]);
    assert_eq!(p, p2);
    assert!(changed && open && count > 0 && count < 24);
    frame(3., vec![event(true)]);
    let (p3, changed, count, open) = frame(3.05, vec![event(false)]);
    assert_eq!(p, p3);
    assert!(changed && !open);
    assert_eq!(count, 0);
}
#[test]
fn offline_tile_is_not_selected_or_previewed() {
    for available in [false, true] {
        let ctx = egui::Context::default();
        let mut click = None;
        let p = egui::pos2(35., 35.);
        for (time, events) in [
            (1., vec![]),
            (
                2.,
                vec![
                    egui::Event::PointerMoved(p),
                    egui::Event::PointerButton {
                        pos: p,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            ),
            (
                2.05,
                vec![egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            ),
        ] {
            let _ = crate::ui_test::run(
                &ctx,
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300., 400.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let r = lr::thumb_grid_fav_available(
                        ui,
                        "availability-test",
                        &[(None, "Synthetic look")],
                        None,
                        3,
                        &[],
                        true,
                        &[available],
                    );
                    click = r.clicked;
                    if !available {
                        assert!(r.hovered.is_none());
                    }
                },
            );
        }
        assert_eq!(click, available.then_some(0));
    }
}
#[test]
fn favorites_read_legacy_and_write_only_new_english_file() {
    let root = std::path::PathBuf::from(engine::env::var_os("GRAINEO_DATA_DIR").unwrap())
        .join("profile-favorites-test");
    sysdirs::vfs::create_dir_all(&root).unwrap();
    let old = root.join("favoriten.txt");
    let current = root.join("favorites.json");
    sysdirs::vfs::write(&old, b"sigma:Neutral\nfilm-stock\n").unwrap();
    let saved_old = sysdirs::vfs::read(&old).unwrap();
    let expected: HashSet<_> = ["sigma:Neutral".to_string(), "film-stock".to_string()]
        .into_iter()
        .collect();
    // A fresh alternative filename makes repeated test runs independent.
    let fresh = root.join(format!(
        "favorites-{}.json",
        sysdirs::clock::now()
            .duration_since(sysdirs::clock::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert_eq!(favorites_from(&fresh, &old), expected);
    favorites_to_file(&fresh, &expected).unwrap();
    assert_eq!(favorites_from(&fresh, &old), expected);
    assert_eq!(sysdirs::vfs::read(&old).unwrap(), saved_old);
    sysdirs::vfs::write(&current, b"broken").unwrap();
    assert!(favorites_to_file(&current, &expected).is_err());
    assert_eq!(sysdirs::vfs::read(&current).unwrap(), b"broken");
}

/// The head of "Film & Look" is as tall as its text: a short name leaves no empty rows before the strength row.
#[test]
fn look_header_height_follows_the_text() {
    let below = |title: &str| {
        let ctx = egui::Context::default();
        let mut y = 0.;
        crate::ui_test::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(330., 300.))),
                ..Default::default()
            },
            |ui| {
                let presentation = (String::new(), title.to_string(), "Schwarzweiß · Ilford Multigrade IV RC".to_string());
                look_header(ui, &presentation, None, &HashMap::new());
                y = ui.cursor().top();
            },
        );
        y
    };
    let short = below("Neutral");
    let long = below("Ilford Delta 100 Professional Black and White, a very long name");
    assert!(short < long, "{short} {long}");
    // one name row and one subline: no reserved second name row
    assert!(short < 48., "{short}");
}

#[test]
fn look_header_text_uses_the_full_width_without_a_placeholder_square() {
    for width in [200.0, 300.0] {
        let ctx = egui::Context::default();
        let mut left = 0.0;
        let mut right = 0.0;
        let output = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
            ui.set_width(width);
            left = ui.cursor().left();
            right = left + ui.available_width();
            let presentation = (String::new(), "A very long film look name with several words".into(), "Colour · standard paper".into());
            look_header(ui, &presentation, Some("Not available"), &HashMap::new());
        });
        let text: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t),
            _ => None,
        }).collect();
        assert!(!text.is_empty());
        // no thumbnail: the text starts at the left edge (no black square) and stays inside the width
        assert!(text.iter().all(|t| (t.pos.x - left).abs() < 0.5), "text is indented at {width} pt");
        for t in text {
            assert!(t.pos.x + t.galley.size().x <= right + 0.5, "text overflows at {width} pt");
        }
    }
}

#[test]
fn look_view_setting_round_trip_and_default() {
    assert_eq!(LookView::from_value(&serde_json::Value::Null), DEFAULT_LOOK_VIEW);
    assert_eq!(LookView::from_value(&serde_json::json!("unknown")), DEFAULT_LOOK_VIEW);
    assert_eq!(LookView::from_value(&serde_json::json!("roll")), LookView::List);
    for view in LookView::ALL {
        library::settings::set_checked("lookView", serde_json::json!(view.key())).unwrap();
        assert_eq!(LookView::from_value(&library::settings::value("lookView")), view);
    }
}

#[test]
fn compact_columns_fit_both_panel_widths() {
    assert_eq!(compact_columns(200.0), 2);
    assert_eq!(compact_columns(300.0), 4);
    for width in [140.0, 200.0, 230.0, 300.0] {
        let cols = compact_columns(width);
        assert!((width - 6.0 * (cols - 1) as f32) / cols as f32 >= 64.0);
    }
}

/// The list draws no tiles and requests no previews, but hovering a row reports that look's state for the photo
/// (`action.hover`), and leaving the list reports nothing again.
#[test]
fn list_hover_reports_the_look_without_requesting_previews() {
    assert!(!LookView::List.previews());
    for width in [200.0, 300.0] {
        let ctx = egui::Context::default();
        let mut state = State::default();
        let group = group();
        state.search = "Look 087".into();
        let mut requested = Vec::new();
        let mut frame = |events: Vec<egui::Event>| {
            let mut hover = None;
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0))), ..Default::default() };
            crate::ui_test::run(&ctx, input, |ui| {
                let action = group_ui(ui, &mut state, LookView::List, &group, "", &Settings::default(), &HashMap::new(), &HashSet::new(), &mut requested, &|_| None);
                hover = action.hover;
            });
            hover
        };
        assert!(frame(vec![]).is_none());
        let mut found = false;
        for y in (20..160).step_by(4) {
            frame(vec![egui::Event::PointerMoved(egui::pos2(100.0, y as f32))]);
            if frame(vec![]).is_some() {
                found = true;
                break;
            }
        }
        assert!(found, "hovering a list row reports a preview at {width} pt");
        frame(vec![egui::Event::PointerGone]);
        assert!(frame(vec![]).is_none(), "leaving the list reports nothing");
        assert!(requested.is_empty());
    }
}

/// "Foveon 2003": offered on every Sigma photo; it sets the variant in the camera's colour mode, a colour mode or black
/// and white takes the standard development back; the card and the stored settings name it. (`look_card` of a RAW photo
/// answers from its own facts before it looks at the variant, so a variant that came along by pasting is never shown.)
#[test]
fn foveon_2003_look() {
    use develop::RenderVariant;
    let modes = vec!["Neutral".to_string(), "Vivid".to_string()];
    let keys = |classic| look_groups_for(&Settings::default(), None, "Standard", &modes, classic)[0].entries.iter().map(|e| e.key.clone()).collect::<Vec<_>>();
    for classic in [false, true] {
        assert_eq!(keys(classic).last().map(String::as_str), Some(FOVEON_2003_KEY));
    }
    let vivid = Settings { color_mode: Some("Vivid".into()), monochrome: true, profile_amount: 0.4, ..Settings::default() };
    let s = Choice::Foveon2003 { classic: false }.apply(&vivid);
    assert_eq!(s.variant, RenderVariant::Foveon2003);
    assert!(s.color_mode.is_none() && !s.monochrome && !s.film.active);
    assert_eq!(s.profile_amount, Settings::default().profile_amount, "a new look starts at full intensity");
    assert_eq!(look_card(&s, None, "Standard").0, FOVEON_2003_KEY);
    assert_eq!(look_card(&s, None, "Standard").2, crate::tr("Foveon · Look"));
    for back in [Choice::Sigma("Neutral".into()), Choice::Sigma(String::new()), Choice::SigmaMono] {
        assert_eq!(back.apply(&s).variant, RenderVariant::Standard);
    }
    // the tooltip names what it changes, one line, and is the same for every camera (the look adds warmth and colour separation everywhere)
    let tip = |classic| look_groups_for(&Settings::default(), None, "Standard", &modes, classic)[0].entries.last().and_then(entry_tip).unwrap();
    assert!(!tip(true).contains('\n') && tip(true) == tip(false));
    let first = &look_groups_for(&Settings::default(), None, "Standard", &modes, false)[0].entries[0];
    assert!(entry_tip(first).is_none());
}

/// Every group of the Look fach folds the same way: the packs start closed, the others open, and a click keeps it.
#[test]
fn groups_fold_with_one_building_block() {
    let mut state = State::default();
    assert!(!state.group_open("Pack", false));
    assert!(state.group_open("Kamera", true));
    state.toggle_group("Pack", false);
    state.toggle_group("Kamera", true);
    assert!(state.group_open("Pack", false));
    assert!(!state.group_open("Kamera", true));
    state.toggle_group("Kamera", true);
    assert!(state.group_open("Kamera", true));
}

/// Films sit side by side per maker; shortened names, one maker line per run, the stored name stays untouched.
#[test]
fn film_group_is_ordered_by_maker_with_short_names() {
    let film = |id: &str, name: &str| Entry { key: format!("look:film:{id}"), name: name.into(), choice: Choice::Film(id.into()), available: true };
    let all = vec![
        film("a", "Kodak T-MAX 100 Professional Negative Film (TMX), T-MAX developer"),
        film("b", "Ilford Delta 100 Professional Black and White Negative Film, ID-11"),
        film("c", "Kodak Tri-X 400 Negative Film (TX 400), T-MAX developer"),
    ];
    let mut items: Vec<&Entry> = all.iter().collect();
    let l = film_labels(&mut items).unwrap();
    assert_eq!(l.names.iter().map(|n| n.short.as_str()).collect::<Vec<_>>(), ["T-MAX 100", "Tri-X 400", "Delta 100"]);
    assert_eq!(l.starts, vec![Some("Kodak"), None, Some("Ilford")]);
    assert!(items[2].name.starts_with("Ilford Delta 100 Professional"));
}
