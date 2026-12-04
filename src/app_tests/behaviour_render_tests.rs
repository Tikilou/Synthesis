// SPDX-License-Identifier: AGPL-3.0-only

/// A private, uniquely created fixture directory. Never reuse or remove a
/// pre-existing directory, even when another test process runs concurrently.
struct LibraryFixture(std::path::PathBuf);

impl LibraryFixture {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "synthesis-library-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("Could not create library fixture: {e}"),
            }
        }
    }
}

impl Drop for LibraryFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn midi_output_screen_draws_the_music_backend_header() {
    // The music backend label occupies the free band y=116..138
    // above the output device list.
    let mut state = quiet_state();
    state.screen = Screen::MidiOutputs;
    let image = render(&state, |s, c| s.draw_midi_outputs(c));
    let background = region(&image, 900, 902, 200, 202);
    let band = region(&image, 20, 400, 118, 136);
    let ink = band
        .chunks(4)
        .filter(|p| (0..3).any(|i| (p[i] as i32 - background[i] as i32).abs() > 8))
        .count();
    assert!(
        ink > 20,
        "l'en-tete musicBackend doit etre dessine au-dessus des sorties, pixels differents du fond: {ink}"
    );
}

#[test]
fn library_scrollbar_tracks_the_offset() {
    let fixture = LibraryFixture::new();
    let mut state = quiet_state();
    state.library_data.library_all_songs = false; // explicitly exercise the metadata/all-titles view
    state.screen = Screen::Library;
    Arc::make_mut(&mut state.library_data.songs).clear();
    for index in 0..40 {
        Arc::make_mut(&mut state.library_data.songs)
            .push(fixture.0.join(format!("S{index:02}.mid")));
    }
    state.library_feedback_data.library_feedback =
        library_feedback::Store::open(fixture.0.join("ratings.tsv"));
    let column = |state: &mut State| {
        let image = render(state, |state, ctx| state.library(ctx));
        let layout = state.visual_layout.library_layout.clone();
        let x = (layout.rows.x + layout.rows.w - 5.) as i32;
        (0..layout.rows.h as i32)
            .flat_map(|y| region(&image, x, x + 1, y, y + 1))
            .collect::<Vec<u8>>()
    };
    state.library_data.offset = 0;
    let top = column(&mut state);
    state.library_data.offset = 30;
    let bottom = column(&mut state);
    assert_ne!(top, bottom, "la barre doit suivre le defilement");
    Arc::make_mut(&mut state.library_data.songs).truncate(3);
    state.library_data.offset = 0;
    let short = column(&mut state);
    let image = render(&state, |state, ctx| state.library(ctx));
    let layout = state.visual_layout.library_layout.clone();
    let x = (layout.rows.x + layout.rows.w - 5.) as i32;
    let painted = (0..layout.rows.h as i32)
        .flat_map(|y| region(&image, x, x + 1, y, y + 1))
        .collect::<Vec<u8>>();
    assert_eq!(painted, short, "sans debordement la colonne ne change pas");
}

#[test]
fn keyboard_moves_the_settings_focus_and_applies_the_focused_row() {
    let mut state = quiet_state();
    state.settings_nav.settings_detail = settings_ui::DetailMode(true);
    state.screen = Screen::Settings;
    state.settings_nav.settings_tab = 2;
    state.settings_nav.settings_scroll_px = 0.;
    state.settings_nav.keyboard_focus = 0;
    state.settings_nav.keyboard_nav_visible = false;
    // The Audio tab's fifth row opens MIDI output settings without writing state.
    for _ in 0..5 {
        state.key(gdk::Key::Down, true);
    }
    assert_eq!(
        state.settings_nav.keyboard_focus, 5,
        "Bas doit avancer le focus"
    );
    state.key(gdk::Key::Return, true);
    assert!(
        matches!(state.screen, Screen::MidiOutputs),
        "Entree doit appliquer la ligne focalisee"
    );
    // Scroll follows keyboard focus to the last row.
    let mut state = quiet_state();
    state.settings_nav.settings_detail = settings_ui::DetailMode(true);
    state.screen = Screen::Settings;
    state.settings_nav.settings_tab = 2;
    state.settings_nav.settings_scroll_px = 0.;
    state.settings_nav.keyboard_focus = 0;
    for _ in 0..40 {
        state.key(gdk::Key::Down, true);
    }
    let rows = state.settings_rows().len();
    assert_eq!(
        state.settings_nav.keyboard_focus,
        rows - 1,
        "Bas doit s'arreter a la derniere ligne"
    );
    assert!(
        state.settings_nav.settings_scroll_px > 0.,
        "le focus doit faire defiler la liste jusqu'a la ligne visee"
    );
    // Left and Right navigate tabs.
    state.key(gdk::Key::Left, true);
    assert_eq!(
        state.settings_nav.settings_tab, 1,
        "Gauche doit reculer d'un onglet"
    );
    state.key(gdk::Key::Right, true);
    state.key(gdk::Key::Right, true);
    assert_eq!(
        state.settings_nav.settings_tab, 3,
        "Droite doit avancer d'un onglet"
    );
    // Show the focus indicator only after keyboard navigation.
    let mut plain = quiet_state();
    plain.settings_nav.settings_detail = settings_ui::DetailMode(true);
    plain.screen = Screen::Settings;
    plain.settings_nav.settings_tab = 2;
    plain.settings_nav.keyboard_focus = 0;
    plain.settings_nav.keyboard_nav_visible = false;
    let unfocused = render(&plain, |s, c| s.settings(c));
    plain.settings_nav.keyboard_nav_visible = true;
    let focused = render(&plain, |s, c| s.settings(c));
    assert!(
        unfocused.0 != focused.0,
        "la ligne focalisee doit se distinguer visuellement"
    );
}

#[test]
fn clicking_a_library_row_selects_the_row_under_the_pointer() {
    let fixture = LibraryFixture::new();
    let mut state = quiet_state();
    state.screen = Screen::Library;
    Arc::make_mut(&mut state.library_data.songs).clear();
    for index in 0..30 {
        let path = fixture.0.join(format!("S{index:02}.mid"));
        let track = b"\0\x90\x3c\x64\x83\x60\x80\x3c\0\0\xff\x2f\0";
        std::fs::write(
            &path,
            [
                b"MThd".as_slice(),
                &6u32.to_be_bytes(),
                b"\0\0\0\x01\x01\xe0",
                b"MTrk",
                &(track.len() as u32).to_be_bytes(),
                track,
            ]
            .concat(),
        )
        .unwrap();
        Arc::make_mut(&mut state.library_data.songs).push(path);
    }
    state.library_feedback_data.library_feedback =
        library_feedback::Store::open(fixture.0.join("ratings.tsv"));
    let _ = render(&state, |state, ctx| state.library(ctx));
    let layout = state.visual_layout.library_layout.clone();
    for offset in [0usize, 1, 5] {
        // Reset the root view for each case to avoid state drift.
        state.library_data.library_group.clear();
        state.library_data.library_folder = None;
        state.library_data.library_all_songs = false;
        state.library_feedback_data.library_click = None;
        state.library_data.offset = offset;
        let children = state.library_view().groups.clone();
        let base = usize::from(children.iter().any(|e| matches!(e, LibraryEntry::AllSongs)));
        let groups = children
            .iter()
            .filter(|e| !matches!(e, LibraryEntry::AllSongs))
            .count();
        let songs = state.filtered_songs();
        let row = base + groups; // first song row
        if offset + row >= songs.len() + row {
            continue;
        }
        let x = layout.rows.x + 120.;
        let y = layout.rows.y + (row as f64 + 0.5) * layout.row_height;
        let _ = state.press(x, y);
        let expected = songs
            .get(offset)
            .cloned()
            .expect("la ligne cliquee doit exister");
        let selected = state
            .library_feedback_data
            .library_click
            .as_ref()
            .map(|(path, _)| path.clone())
            .expect("un clic doit selectionner un morceau");
        assert_eq!(
            selected, expected,
            "offset {offset} ligne {row} : la ligne selectionnee doit etre celle cliquee"
        );
        // Highlight only the row that was clicked.
        let image = render(&state, |state, ctx| state.library(ctx));
        let sample = |row: usize| {
            let x = (layout.rows.x + 4.) as i32;
            let y = (layout.rows.y + (row as f64 + 0.5) * layout.row_height) as i32;
            let pixels = region(&image, x, x + 1, y, y + 1);
            (pixels[0], pixels[1], pixels[2])
        };
        let clicked = sample(row);
        let title = region(
            &image,
            (layout.rows.x + 19.) as i32,
            (layout.rows.x + 230.) as i32,
            (layout.rows.y + row as f64 * layout.row_height + 3.) as i32,
            (layout.rows.y + (row + 1) as f64 * layout.row_height - 3.) as i32,
        );
        let ink = title
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] > 170 && pixel[1] > 170 && pixel[2] > 170)
            .count();
        assert!(
            ink > 20,
            "Selected row must still show its title: {ink} light pixels"
        );
        let visible = state.visual_layout.library_layout.visible_rows();
        let painted: Vec<usize> = (0..visible).filter(|r| sample(*r) == clicked).collect();
        assert_eq!(
            painted,
            vec![row],
            "offset {offset} ligne {row} : le fond de selection doit n'apparaitre que sur la ligne cliquee"
        );
    }
}

#[test]
fn all_songs_entry_is_the_first_library_row() {
    let fixture = LibraryFixture::new();
    let mut state = quiet_state();
    state.library_data.library_all_songs = false; // explicitly exercise the metadata/all-titles view
    state.screen = Screen::Library;
    Arc::make_mut(&mut state.library_data.songs).push(fixture.0.join("Aaa.mid"));
    Arc::make_mut(&mut state.library_data.songs).push(fixture.0.join("Zzz.mid"));
    let image = render(&state, |s, c| s.library(c));
    let green = |y0: i32, y1: i32| {
        region(&image, 20, 620, y0, y1)
            .chunks(4)
            .filter(|px| {
                px.len() == 4
                    && px[1] > px[0].saturating_add(40)
                    && px[1] > px[2].saturating_add(40)
            })
            .count()
    };
    let first = green(120, 146);
    let second = green(150, 176);
    assert!(
        first > 20,
        "l'entree Toutes les chansons doit occuper la premiere ligne: {first}"
    );
    assert!(
        second < first,
        "aucun libelle vert ne doit suivre la premiere ligne: {first} vs {second}"
    );
}

use super::*;
// Same source in the current tree and in the pre-backlog tree: only
// fields and methods that exist in both are used.
fn render(state: &State, draw: impl Fn(&State, &Context)) -> (Vec<u8>, i32) {
    let width = state.visual_layout.stage_width as i32;
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, width, UI_H as i32).unwrap();
    {
        let ctx = Context::new(&surface).unwrap();
        draw(state, &ctx);
    }
    surface.flush();
    let stride = surface.stride();
    let data = surface.data().unwrap().to_vec();
    (data, stride)
}
fn region(image: &(Vec<u8>, i32), x0: i32, x1: i32, y0: i32, y1: i32) -> Vec<u8> {
    let (data, stride) = image;
    let mut out = Vec::new();
    for y in y0..y1 {
        let row = (y * stride) as usize;
        out.extend_from_slice(&data[row + 4 * x0 as usize..row + 4 * x1 as usize]);
    }
    out
}
#[test]
fn note_caption_title_pixels_are_fixed_and_dense_chords_fit() {
    let many = (0..128)
        .map(learning::note_name)
        .collect::<Vec<_>>()
        .join(" + ");
    for width in [1024, 1600] {
        for title in [
            "Clair de lune".to_owned(),
            "Titre particulièrement long ".repeat(12),
        ] {
            let row = layout::Rect {
                x: 0.,
                y: 0.,
                w: f64::from(width),
                h: 47.,
            };
            let capture = |held: &str, fresh: &str| {
                let mut surface =
                    cairo::ImageSurface::create(cairo::Format::ARgb32, width, 47).unwrap();
                {
                    let ctx = Context::new(&surface).unwrap();
                    draw_centered_song_caption(
                        &ctx,
                        row,
                        &title,
                        (held, fresh),
                        &mut CaptionVisual::default(),
                        Instant::now(),
                        true,
                    );
                }
                surface.flush();
                let stride = surface.stride();
                let data = surface.data().unwrap().to_vec();
                (data, stride)
            };
            let baseline = capture("", "");
            let sample = capture("(Do4 + Mi4 + Sol4) + ", "La4 + Si4");
            let dense = capture("", &many);
            // The title may occupy 48% of the stage, so the central
            // 50% must remain bit-for-bit unchanged.
            let title_region =
                |image: &(Vec<u8>, i32)| region(image, width / 4, width * 3 / 4, 0, 47);
            assert!(title_region(&baseline).iter().any(|&b| b != 0));
            // For short titles notes can legitimately extend into the
            // right quarter of the central 50%; compare actual title ink.
            for y in 0..47 {
                for x in width / 4..width * 3 / 4 {
                    let i = (y * baseline.1 + 4 * x) as usize;
                    if baseline.0[i + 3] != 0 {
                        assert_eq!(&baseline.0[i..i + 4], &sample.0[i..i + 4]);
                        assert_eq!(&baseline.0[i..i + 4], &dense.0[i..i + 4]);
                    }
                }
            }
            assert_ne!(
                region(&baseline, width * 3 / 4, width, 0, 47),
                region(&sample, width * 3 / 4, width, 0, 47)
            );
            let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, 47).unwrap();
            let ctx = Context::new(&surface).unwrap();
            let size = single_line_size(&ctx, &many, 15., f64::from(width) * 0.2, true);
            assert!(size > 0. && size < 15.);
            assert!(text_width(&ctx, &many, size, true) <= f64::from(width) * 0.2);
        }
    }
}

#[test]
fn note_caption_stable_positions_colors_and_short_fades() {
    let row = layout::Rect {
        x: 0.,
        y: 0.,
        w: 1024.,
        h: 47.,
    };
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1024, 47).unwrap();
    let ctx = Context::new(&surface).unwrap();
    let mut visual = CaptionVisual::default();
    let t = Instant::now();
    let draw = |visual: &mut CaptionVisual, held, fresh, millis, reduce| {
        draw_centered_song_caption(
            &ctx,
            row,
            "Clair de lune",
            (held, fresh),
            visual,
            t + Duration::from_millis(millis),
            reduce,
        );
    };
    draw(&mut visual, "", "Do4 + Mi4", 0, false);
    let first = visual.active.clone();
    assert!(visual.needs_frame);
    assert_eq!(first["Do4"].sample(t, false).a, 0.70);
    draw(&mut visual, "", "Do4 + Mi4", 100, false);
    assert!(!visual.needs_frame);
    assert_eq!(
        visual.active["Do4"].sample(t + Duration::from_millis(100), false),
        WHITE
    );
    draw(
        &mut visual,
        "(Do4 + Mi4) + ",
        "Sol4 + La4 + Si4",
        120,
        false,
    );
    for pitch in ["Do4", "Mi4"] {
        assert!(visual.active[pitch].x <= first[pitch].x);
        assert_eq!(
            visual.active[pitch].sample(t + Duration::from_millis(120), false),
            WHITE
        );
    }
    draw(
        &mut visual,
        "(Do4 + Mi4) + ",
        "Sol4 + La4 + Si4",
        220,
        false,
    );
    assert_eq!(
        visual.active["Do4"].sample(t + Duration::from_millis(220), false),
        caption_color(true)
    );
    let long = visual.active.clone();
    draw(&mut visual, "(Do4 + Mi4) + ", "Sol4", 240, false);
    for pitch in ["Do4", "Mi4", "Sol4"] {
        assert!(
            visual.active[pitch].x <= long[pitch].x + 0.001,
            "{pitch} moved right"
        );
    }
    assert!(visual.retiring.len() <= 2);
    assert!(visual.needs_frame);
    draw(&mut visual, "(Do4 + Mi4 + Sol4) + ", "Ré5", 260, false);
    assert!(visual.active["Do4"].size >= long["Do4"].size);
    assert!(visual.active["Mi4"].size >= long["Mi4"].size);
    draw(&mut visual, "(Do4 + Mi4 + Sol4)", "", 400, true);
    assert!(visual.retiring.is_empty());
    assert!(!visual.needs_frame);
    assert_eq!(
        visual.active["Sol4"].sample(t + Duration::from_millis(400), true),
        caption_color(true)
    );
    // Repeated overlapping changes must not accumulate arbitrary
    // left shifts or inherit a progressively smaller point size.
    for i in 0..1000 {
        let (held, fresh) = match i % 4 {
            0 => ("(Do4 + Mi4) + ", "Sol4 + La4 + Si4"),
            1 => ("(Do4 + Sol4) + ", "Ré5"),
            2 => ("(Do4 + Ré5) + ", "Mi4 + Fa4"),
            _ => ("(Do4 + Fa4) + ", "Mi4"),
        };
        draw(&mut visual, held, fresh, 500 + i, true);
        assert_eq!(visual.active["Do4"].size, 15.);
        assert!(visual.active["Do4"].x > 600.);
    }
    let dense = (0..128)
        .map(learning::note_name)
        .collect::<Vec<_>>()
        .join(" + ");
    draw(&mut visual, "", &dense, 1501, true);
    assert!(visual.active["Do4"].size < 15.);
    draw(&mut visual, "", "Do4", 1502, true);
    assert_eq!(visual.active["Do4"].size, 15.);
    draw(&mut visual, "", "", 1600, true);
    assert!(visual.active.is_empty());
    assert!(visual.retiring.is_empty());
    draw(&mut visual, "", "Do4", 1640, true);
    assert!(
        visual.active["Do4"].x > first["Do4"].x,
        "new phrase did not reset anchor"
    );
}

#[test]
fn note_caption_migration_and_pulse_follow_live_identity() {
    let row = layout::Rect {
        x: 0.,
        y: 0.,
        w: 1024.,
        h: 47.,
    };
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1024, 47).unwrap();
    let ctx = Context::new(&surface).unwrap();
    let mut visual = CaptionVisual::default();
    let t = Instant::now();
    let draw = |v: &mut CaptionVisual, held, fresh, ms, reduce| {
        draw_centered_song_caption(
            &ctx,
            row,
            "Titre",
            (held, fresh),
            v,
            t + Duration::from_millis(ms),
            reduce,
        )
    };
    visual.details.notes.insert(
        "Sol4".into(),
        CaptionDetail {
            attack: Some((1f64.to_bits(), None)),
            ..Default::default()
        },
    );
    draw(&mut visual, "(Do4 + Mi4) + ", "Sol4", 0, false);
    let initial = visual.active["Sol4"].x;
    let paren = visual.punctuation[")"].to_x;
    draw(
        &mut visual,
        "(Do4 + Mi4 + Sol4) + ",
        "La4 + Si4",
        200,
        false,
    );
    let motion = visual.motions["Sol4"];
    assert_eq!(motion.from_x, initial);
    assert!(motion.to_x < initial);
    let halfway = motion.position(t + Duration::from_millis(265), false);
    assert!(halfway.0 < initial && halfway.0 > motion.to_x && halfway.1 < 0.);
    assert_eq!(visual.punctuation[")"].from_x, paren);
    draw(
        &mut visual,
        "(Do4 + Mi4 + Sol4) + ",
        "La4 + Si4",
        265,
        false,
    );
    assert_eq!(visual.motions["Sol4"].started, motion.started);
    draw(
        &mut visual,
        "(Do4 + Mi4 + Sol4) + ",
        "La4 + Si4",
        350,
        false,
    );
    assert_eq!(
        visual.motions["Sol4"].position(t + Duration::from_millis(350), false),
        (motion.to_x, 0.)
    );
    visual.details.notes.get_mut("Sol4").unwrap().attack = Some((2f64.to_bits(), None));
    draw(&mut visual, "(Do4 + Mi4) + ", "Sol4", 400, false);
    assert_eq!(
        visual.active["Sol4"].pulse_since,
        Some(t + Duration::from_millis(400))
    );
    draw(&mut visual, "(Do4 + Mi4) + ", "Sol4", 600, true);
    assert!(visual.motions.is_empty());
    assert!(!visual.needs_frame);
}

#[test]
fn falling_note_names_follow_visible_bar_end_and_stay_inside() {
    let clip = layout::Rect {
        x: 10.,
        y: 30.,
        w: 160.,
        h: 120.,
    };
    let render = |note, reserve| {
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 180, 180).unwrap();
        let ctx = Context::new(&surface).unwrap();
        paint_falling_note_name(&ctx, note, clip, "Do#4", 14., reserve);
        drop(ctx);
        surface.flush();
        let stride = surface.stride() as usize;
        let pixels = surface.data().unwrap();
        let mut ink = Vec::new();
        for y in 0..180usize {
            for x in 0..180usize {
                if pixels[y * stride + x * 4 + 3] > 0 {
                    ink.push((x, y));
                }
            }
        }
        ink
    };
    let a = falling_geometry::NoteRect {
        x: 40.,
        y: 40.,
        w: 50.,
        h: 60.,
    };
    let b = falling_geometry::NoteRect { y: 60., ..a };
    let c = falling_geometry::NoteRect { y: 110., ..a };
    let first = render(a, 0.);
    let next = render(b, 0.);
    let clipped = render(c, 0.);
    assert!(!first.is_empty() && !next.is_empty() && !clipped.is_empty());
    let bottom = |ink: &[(usize, usize)]| ink.iter().map(|p| p.1).max().unwrap();
    assert_eq!(bottom(&next) - bottom(&first), 20);
    assert!(
        clipped
            .iter()
            .all(|&(x, y)| (40..90).contains(&x) && (110..150).contains(&y))
    );
    assert!(render(falling_geometry::NoteRect { h: 4., ..a }, 0.).is_empty());
    assert!(render(a, 24.).iter().all(|&(_, y)| y >= 64));
}

#[test]
fn keyboard_explicit_zoom_and_single_black_key_share_bar_hit_geometry() {
    for (low, high) in [(61, 61), (61, 68), (60, 72), (21, 108)] {
        for width in [1024., 1800.] {
            let g = PianoGeometry::new(low, high, width, true);
            assert!(g.white_width.is_finite() && g.white_width <= 56.);
            let projection = falling_geometry::Projection {
                low,
                high,
                first_white: g.first_white,
                origin_x: g.origin,
                white_width: g.white_width,
                seconds: 0.,
                extra_y: 0.,
                scale: 1.,
            };
            for pitch in low..=high {
                let center = g.x(pitch) + if black(pitch) { 0. } else { g.white_width / 2. };
                let note = midi::Note {
                    pitch,
                    start: 1.,
                    end: 2.,
                    source_order: None,
                    track: 0,
                    channel: 0,
                    velocity: 100,
                };
                let bar = projection.project(&note, white_before, black).unwrap();
                assert!((bar.x + bar.w / 2. - center).abs() < 1e-9);
                assert!(bar.x >= 0. && bar.x + bar.w <= width + 1e-9);
                assert_eq!(
                    piano_hit_geometry(
                        center,
                        if black(pitch) { 650. } else { 742. },
                        low,
                        high,
                        width,
                        g
                    ),
                    Some(pitch)
                );
            }
        }
    }
}

#[test]
fn keyboard_named_profile_survives_discovery_and_zoom_uses_displayed_range() {
    let mut state = quiet_state();
    let previous = state.zoom;
    state.zoom.mode = keyboard_zoom::Mode::MyKeys;
    state.save_zoom(previous);
    state.midi_input_state.midi_input_mode = midi_prefs::Mode::Named("Test named MIDI".into());
    state.midi_input_state.midi_device_names.clear();
    state
        .midi_input_state
        .midi_profiles
        .set(
            "Test named MIDI",
            midi_devices::DeviceSettings {
                low: 48,
                high: 84,
                volume: 0,
            },
        )
        .unwrap();
    assert_eq!(state.note_range(), (48, 84));
    state.hardware_octave = -1;
    assert_eq!(state.note_range(), (36, 72));
    state.hardware_octave = 0;
    state.popup_action(popups::Kind::Zoom, "zoomIn");
    assert_eq!(state.zoom.mode, keyboard_zoom::Mode::Custom);
    assert_eq!(state.note_range(), (49, 83));
    let previous = state.zoom;
    state.zoom.mode = keyboard_zoom::Mode::MyKeys;
    state.save_zoom(previous);
    state.popup_action(popups::Kind::Zoom, "octaveRight");
    assert_eq!(state.note_range(), (60, 96));
}

#[test]
fn speed_repeat_linear_frequency_and_no_duplicate_steps() {
    let t = Instant::now();
    let mut repeat = SpeedRepeat::new(SpeedInput::Mouse, 0.05, t);
    assert_eq!(repeat.due(t + Duration::from_millis(349)), 0);
    assert_eq!(repeat.due(t + Duration::from_millis(350)), 1);
    assert_eq!(repeat.due(t + Duration::from_millis(350)), 0);
    assert_eq!(repeat.due(t + Duration::from_millis(1350)), 8);
    assert_eq!(repeat.due(t + Duration::from_millis(2350)), 16);
    assert_eq!(repeat.due(t + Duration::from_millis(3350)), 20);
}

#[test]
fn speed_controls_limits_and_release_without_audio() {
    let mut app = quiet_state();
    app.screen = Screen::Play;
    app.song = Some(std::sync::Arc::new(midi::Song {
        name: "Speed test".into(),
        metadata: vec![],
        notes: vec![],
        commands: vec![],
        duration: 60.,
        ppq: 480,
        tracks: 1,
    }));
    app.playing = true;
    app.adjust_playback_speed(-0.95);
    assert_eq!(app.transport_clock.speed, 0.05);
    app.adjust_playback_speed(-0.05);
    assert_eq!(app.transport_clock.speed, 0.);
    assert!(!app.playing && app.transport_clock.speed_paused_playback);
    assert!(app.note_caption.is_frozen());
    app.adjust_playback_speed(0.05);
    assert_eq!(app.transport_clock.speed, 0.05);
    assert!(app.playing);
    app.adjust_playback_speed(100.);
    assert_eq!(app.transport_clock.speed, 5.);
    app.adjust_playback_speed(0.05);
    assert_eq!(app.transport_clock.speed, 5.);
    app.pause();
    app.adjust_playback_speed(-100.);
    assert_eq!(app.transport_clock.speed, 0.);
    app.adjust_playback_speed(0.05);
    assert!(!app.playing);
    app.begin_speed_repeat(SpeedInput::Mouse, 0.05);
    let t = app.transport_clock.speed_repeat.unwrap().start;
    assert_eq!(app.transport_clock.speed, 0.1);
    assert!(!app.tick_speed_repeat(t + Duration::from_millis(349)));
    assert!(app.tick_speed_repeat(t + Duration::from_millis(350)));
    assert_eq!(app.transport_clock.speed, 0.15);
    app.release_mouse();
    assert!(!app.tick_speed_repeat(t + Duration::from_secs(5)));
    assert_eq!(app.transport_clock.speed, 0.15);
    app.begin_speed_repeat(SpeedInput::Key(gdk::Key::Up), 0.05);
    app.begin_speed_repeat(SpeedInput::Key(gdk::Key::Up), 0.05);
    assert_eq!(app.transport_clock.speed, 0.2);
    app.key(gdk::Key::Up, false);
    assert!(app.transport_clock.speed_repeat.is_none());
    app.toggle_playback();
    assert!(app.playing);
}

fn quiet_state() -> State {
    let mut state = State::new();
    state.audio_state.synth = None;
    state
}
#[test]
fn desktop_octave_preserves_held_note_identity_and_physical_input() {
    let mut state = quiet_state();
    state.screen = Screen::Play;
    state.free_session.free_play = true;
    state.key(gdk::Key::q, true);
    assert!(state.pressed.contains(&(0, 60)));
    state.shift_desktop_octave(1);
    assert_eq!(state.desktop_octave, 0);
    state.key(gdk::Key::q, false);
    state.shift_desktop_octave(1);
    assert_eq!(state.desktop_key_range(), (72, 89));
    state.key(gdk::Key::q, true);
    assert!(state.pressed.contains(&(0, 72)));
    state.key(gdk::Key::q, false);
    assert!(state.pressed.is_empty());
    state.receive_midi(
        midi_input::MidiMessage::NoteOn {
            channel: 17,
            pitch: 60,
            velocity: 90,
        },
        0.,
        false,
    );
    assert!(state.midi_pressed.contains(&(17, 60)));
    state.receive_midi(
        midi_input::MidiMessage::NoteOff {
            channel: 17,
            pitch: 60,
        },
        0.,
        false,
    );
    assert!(state.midi_pressed.is_empty());
    for _ in 0..12 {
        state.shift_desktop_octave(-1);
    }
    assert_eq!(state.desktop_key_range(), (24, 41));
    state.zoom.mode = keyboard_zoom::Mode::MyKeys;
    state.midi_input_state.midi_input_mode = midi_prefs::Mode::Disabled;
    assert_eq!(state.note_range(), (24, 41));
    for _ in 0..12 {
        state.shift_desktop_octave(1);
    }
    assert_eq!(state.note_range(), (84, 101));
    state.midi_input_state.midi_device_names = vec!["Configured virtual keyboard".into()];
    state.midi_input_state.midi_input_mode =
        midi_prefs::Mode::Named(state.midi_input_state.midi_device_names[0].clone());
    state
        .midi_input_state
        .midi_profiles
        .set(
            &state.midi_input_state.midi_device_names[0],
            midi_devices::DeviceSettings {
                low: 48,
                high: 72,
                volume: 100,
            },
        )
        .unwrap();
    assert_eq!(state.note_range(), (48, 72));
}
#[test]
fn released_right_hand_turns_its_instruction_keyboard_into_a_shadow() {
    let setup = |state: &mut State, hand| {
        state.screen = Screen::SongSetup;
        state.song_setup_mode = song_setup::Mode::Melody;
        state.practice_hand = hand;
    };
    let mut released = quiet_state();
    setup(&mut released, parts::Hand::Both);
    render(&released, |s, c| s.song_setup(c));
    setup(&mut released, parts::Hand::Left);
    let released = render(&released, |s, c| s.song_setup(c));
    let mut fresh = quiet_state();
    setup(&mut fresh, parts::Hand::Left);
    let first = render(&fresh, |s, c| s.song_setup(c));
    assert_eq!(
        first,
        render(&fresh, |s, c| s.song_setup(c)),
        "deterministic render"
    );
    assert!(
        released.0 != first.0,
        "after Both -> Left the right keyboard must show simple_shadow_right"
    );
}

/// Four-second MIDI fixture: 60 BPM (480 ticks per second), two notes held for two seconds
/// each. FluidSynth's file driver renders the preview.
fn write_preview_midi(path: &std::path::Path) {
    let track = b"\0\xff\x51\x03\x0f\x42\x40\
                  \0\x90\x3c\x64\
                  \x83\x60\x80\x3c\x00\
                  \x83\x60\x90\x3e\x64\
                  \x83\x60\x80\x3e\x00\
                  \0\xff\x2f\x00";
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"MThd");
    bytes.extend_from_slice(&6u32.to_be_bytes());
    bytes.extend_from_slice(b"\0\0\0\x01\x01\xe0");
    bytes.extend_from_slice(b"MTrk");
    bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
    bytes.extend_from_slice(track);
    std::fs::write(path, bytes).expect("le fixture MIDI doit s'ecrire");
}
#[test]
fn a_single_library_click_starts_the_preview_and_leaving_stops_it() {
    let fixture = LibraryFixture::new();
    let mut state = quiet_state();
    state.library_data.library_all_songs = false; // explicitly exercise the metadata/all-titles view
    state.screen = Screen::Library;
    let path = fixture.0.join("preview.mid");
    write_preview_midi(&path);
    state.library_data.songs = Arc::new(vec![path.clone()]);
    state.library_feedback_data.library_feedback =
        library_feedback::Store::open(fixture.0.join("ratings.tsv"));
    let _ = render(&state, |state, ctx| state.library(ctx));
    let layout = state.visual_layout.library_layout.clone();
    // Row zero is All songs; the first song follows it.
    let row = 1usize;
    let x = layout.rows.x + 120.;
    let y = layout.rows.y + (row as f64 + 0.5) * layout.row_height;
    let _ = state.press(x, y);
    assert!(
        matches!(state.screen, Screen::Library),
        "un clic simple preecoute sans quitter la bibliotheque"
    );
    assert!(state.song.is_some(), "le morceau doit etre charge");
    assert!(
        state.playing,
        "un seul clic doit lancer la preecoute, pas seulement surligner"
    );
    assert_eq!(state.song_source, path.to_string_lossy());
    assert!(
        state.transport_clock.seconds.abs() < 1e-9,
        "la preecoute part de la premiere note sans pre-roll, position {}",
        state.transport_clock.seconds
    );
    // Leaving the library stops the preview.
    let _ = state.press(60., 25.);
    assert!(
        matches!(state.screen, Screen::Home),
        "Retour ramene a l'accueil"
    );
    assert!(
        !state.playing,
        "quitter la bibliotheque doit arreter la preecoute"
    );
}
#[test]
fn keyboard_moves_the_home_cursor_and_enters_the_library() {
    let mut state = quiet_state();
    assert!(
        state.library_data.library_all_songs,
        "la navigation par dossiers est la vue initiale"
    );
    state.screen = Screen::Home;
    state.title_hover = None;
    state.key(gdk::Key::Down, true);
    assert_eq!(
        state.title_hover,
        Some(0),
        "Bas doit cibler Jouer un morceau"
    );
    state.key(gdk::Key::Down, true);
    assert_eq!(state.title_hover, Some(1), "Bas doit cibler Session libre");
    state.key(gdk::Key::Up, true);
    assert_eq!(
        state.title_hover,
        Some(0),
        "Haut doit revenir a Jouer un morceau"
    );
    state.key(gdk::Key::Return, true);
    assert!(
        matches!(state.screen, Screen::Library),
        "Entree doit ouvrir la bibliotheque"
    );
}

#[test]
fn audit_regression_library_view_cache_and_displayed_row_identity() {
    let mut state = quiet_state();
    state.library_data.library_all_songs = false; // explicitly exercise the metadata/all-titles view
    state.screen = Screen::Library;
    let a = PathBuf::from("/tmp/osyn-audit-view/B2.mid");
    let b = PathBuf::from("/tmp/osyn-audit-view/B10.mid");
    let c = PathBuf::from("/tmp/osyn-audit-view/A1.mid");
    state.library_data.songs = Arc::new(vec![a.clone(), b.clone()]);
    state.library_feedback_data.library_sort = library_sort::Preferences::default();
    let first = state.library_view();
    assert_eq!(first.songs, [a.clone(), b.clone()]);
    assert!(Rc::ptr_eq(&first, &state.library_view()));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1024, 768).unwrap();
    let ctx = Context::new(&surface).unwrap();
    state.draw(&ctx, 1024, 768);
    assert!(Rc::ptr_eq(
        &first,
        &state.library_data.displayed_library.as_ref().unwrap().view
    ));
    state.library_feedback_data.library_click = Some((a.clone(), Instant::now()));
    state.library_feedback_data.library_nav = Some((first.key.clone(), first.groups.len()));
    // A publication inserts a row before the one that was displayed.
    state.library_data.songs = Arc::new(vec![c.clone(), a.clone(), b.clone()]);
    let next = state.library_view();
    assert!(!Rc::ptr_eq(&first, &next));
    assert_eq!(next.songs, [c.clone(), a.clone(), b.clone()]);
    assert_eq!(
        state.library_selected_row(&next),
        Some(next.groups.len() + 1)
    );
    // Even a differently sized offscreen capture must not republish
    // the target of an on-screen click.
    state.draw_capture(&ctx, 640, 480);
    assert!(Rc::ptr_eq(
        &first,
        &state.library_data.displayed_library.as_ref().unwrap().view
    ));
    let x = state.visual_layout.stage_width - 33.;
    let y = state.visual_layout.library_layout.rows.y
        + (first.groups.len() as f64 + 0.5) * state.visual_layout.library_layout.row_height;
    let _ = state.press(x, y);
    assert_eq!(state.library_data.recycle_candidate.as_ref(), Some(&a));
    state.screen = Screen::Library;
    state.library_data.recycle_candidate = None;
    state.draw(&ctx, 1024, 768);
    let _ = state.press(x, y);
    assert_eq!(state.library_data.recycle_candidate.as_ref(), Some(&c));
    state.screen = Screen::Library;
    state.library_data.library_search = "title:B10".into();
    assert_eq!(
        state.library_view().songs.as_slice(),
        std::slice::from_ref(&b)
    );
    state.library_data.library_search.clear();
    state.library_feedback_data.library_sort.descending = true;
    assert_eq!(state.library_view().songs, [b, a, c]);
}

#[test]
fn library_query_worker_discards_superseded_snapshot() {
    let mut state = quiet_state();
    state.screen = Screen::Library;
    state.library_data.songs = Arc::new(
        (0..2000)
            .map(|i| PathBuf::from(format!("/tmp/osyn-query/Song{i:04}.mid")))
            .collect(),
    );
    state.library_data.library_search = "title:Song0001".into();
    assert!(state.library_view().status == LibraryViewStatus::Pending);
    state.library_data.library_search = "title:Song1999".into();
    assert!(state.library_view().songs.is_empty());
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        state.poll_library_view();
        let view = state.library_view();
        if view.status == LibraryViewStatus::Ready {
            assert_eq!(view.songs, [PathBuf::from("/tmp/osyn-query/Song1999.mid")]);
            break;
        }
        assert!(view.status == LibraryViewStatus::Pending && Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
}
#[test]
fn audit_regression_capture_does_not_change_interaction_geometry() {
    let mut state = quiet_state();
    state.settings_nav.settings_detail = settings_ui::DetailMode(true);
    state.screen = Screen::Settings;
    state.settings_nav.settings_tab = 2;
    state.update_stage_size(1680., 840.);
    state.settings_nav.settings_scroll_px = 47.;
    let geometry = (
        state.visual_layout.stage_width,
        state.visual_layout.stage_height,
        state.settings_nav.settings_scroll_px,
    );
    let fps = (state.fps_started, state.fps_frames, state.fps_value);
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 320, 960).unwrap();
    let ctx = Context::new(&surface).unwrap();
    state.draw_capture(&ctx, 320, 960);
    assert_eq!(
        (
            state.visual_layout.stage_width,
            state.visual_layout.stage_height,
            state.settings_nav.settings_scroll_px
        ),
        geometry
    );
    assert_eq!((state.fps_started, state.fps_frames, state.fps_value), fps);
    let vp = viewport::Viewport::playback(1680, 840);
    state.update_stage_size(vp.scene_width(), vp.scene_height());
    let anchor = state
        .visual_layout
        .play_layout
        .toolbox
        .iter()
        .find(|item| item.id == "display")
        .unwrap()
        .rect;
    state.popup = Some((popups::Kind::Display, anchor));
    state.draw_capture(&ctx, 320, 960);
    let (_, restored) = state.popup.unwrap();
    assert_eq!(
        (anchor.x, anchor.y, anchor.w, anchor.h),
        (restored.x, restored.y, restored.w, restored.h)
    );
}

#[test]
fn audit_regression_output_startup_refusal_is_visible() {
    let mut state = quiet_state();
    state.midi_output_state.output_active = false;
    state.midi_output_state.output_save_requested = false;
    state.midi_output_state.output_saved = midi_output::Settings {
        selected: Some("missing device".into()),
        ..Default::default()
    };
    state.midi_output_state.output_settings = state.midi_output_state.output_saved.clone();
    state.midi_output_state.output_pending = Some(state.midi_output_state.output_saved.clone());
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    tx.send(Err("device disconnected".into())).unwrap();
    state.midi_output_state.output_result = Some(rx);
    state.message = "Journal en attente".into();
    assert!(state.poll_output_change());
    assert!(!state.midi_output_state.output_active);
    assert!(
        state
            .midi_output_state
            .output_status
            .contains("device disconnected")
    );
    assert!(state.message.contains("Journal en attente"));
    assert!(state.message.contains("device disconnected"));
    assert_eq!(
        state.midi_output_state.output_settings,
        state.midi_output_state.output_saved
    );
    state.settings_nav.settings_tab = 2;
    assert!(
        state
            .settings_rows()
            .iter()
            .any(|(_, value)| value.contains("missing device (non active)"))
    );
}

#[test]
fn settings_steppers_match_real_button_bounds() {
    let mut state = quiet_state();
    state.settings_nav.settings_detail = settings_ui::DetailMode(true);
    state.screen = Screen::Settings;
    for (tab, index) in [
        (1, 4),
        (1, 5),
        (1, 6),
        (2, 3),
        (3, 3),
        (2, 18),
        (2, 19),
        (2, 20),
    ] {
        state.settings_nav.settings_tab = tab;
        let [minus, plus] = state.settings_stepper_rects(index);
        assert!(state.settings_row_has_steppers(index));
        assert!(matches!(
            state.settings_row_zone(index, minus.x + minus.w / 2.),
            SettingsRowZone::Minus
        ));
        assert!(matches!(
            state.settings_row_zone(index, plus.x + plus.w / 2.),
            SettingsRowZone::Plus
        ));
        assert!(matches!(
            state.settings_row_zone(index, (minus.x + minus.w + plus.x) / 2.),
            SettingsRowZone::Whole
        ));
    }
    state.settings_nav.settings_tab = 1;
    assert!(!state.settings_row_has_steppers(7));
}

#[test]
fn settings_simple_advanced_preserve_all_rows_and_keyboard_viewport() {
    let mut state = quiet_state();
    state.screen = Screen::Settings;
    state.play_title_preferences.reduce_motion = Some(false);
    for (w, h) in [(1024., 768.), (1366., 768.), (1024., 1000.), (1600., 900.)] {
        state.update_stage_size(w, h);
        for tab in 0..State::SETTINGS_TABS.len() {
            state.settings_nav.settings_tab = tab;
            state.settings_nav.settings_scroll_px = 0.;
            state.settings_nav.settings_detail = settings_ui::DetailMode(false);
            let simple = state.settings_visible_ids();
            assert!(simple.iter().all(|&id| id < state.settings_rows().len()));
            for id in 0..state.settings_rows().len() {
                let r = state.settings_item_rect(id);
                if !simple.contains(&id) {
                    assert!(r.y + r.h < 0.);
                }
            }
            state.settings_nav.settings_detail = settings_ui::DetailMode(true);
            assert_eq!(
                state.settings_visible_ids(),
                (0..state.settings_rows().len()).collect::<Vec<_>>()
            );
            for pair in state.settings_visible_ids().windows(2) {
                let a = state.settings_item_rect(pair[0]);
                let b = state.settings_item_rect(pair[1]);
                assert!(b.y >= a.y + a.h + 8.);
            }
            if tab == 1 {
                let last = state.settings_item_rect(8);
                let k = state.midi_keyboard_bounds();
                assert!(k.y - 20. > last.y + last.h);
                state.settings_nav.settings_scroll_px = state.settings_scroll_max();
                let k = state.midi_keyboard_bounds();
                let v = state.settings_viewport();
                assert!(k.y >= v.y && k.y + k.h + 13. <= v.y + v.h);
                assert!(
                    state
                        .midi_keyboard_hit(k.x + k.w / 2., k.y + k.h - 2.)
                        .is_some()
                );
                assert!(
                    state
                        .midi_keyboard_hit(k.x + k.w / 2., v.y + v.h + 1.)
                        .is_none()
                );
            }
        }
    }
    state.settings_nav.settings_tab = 2;
    state.settings_nav.settings_detail = settings_ui::DetailMode(false);
    state.settings_nav.settings_scroll_px = 0.;
    let before = state.audio_state.audio_preferences.clone();
    let hidden = state.settings_item_rect(7);
    assert!(
        state
            .settings_row_at(hidden.x + 5., hidden.y + 5.)
            .is_none()
    );
    let toggle = state.settings_toggle_rect();
    let _ = state.press(toggle.x + toggle.w / 2., toggle.y + toggle.h / 2.);
    assert!(state.settings_nav.settings_detail.0);
    assert_eq!(state.audio_state.audio_preferences, before);
    let _ = state.press(toggle.x + toggle.w / 2., toggle.y + toggle.h / 2.);
    assert!(!state.settings_nav.settings_detail.0);
    assert_eq!(state.audio_state.audio_preferences, before);
}

#[test]
fn settings_click_keeps_its_rows_after_the_shared_action_path() {
    // A pointer click on a row without steppers invokes the same action as keyboard navigation.
    let mut state = quiet_state();
    state.settings_nav.settings_detail = settings_ui::DetailMode(true);
    state.screen = Screen::Settings;
    state.settings_nav.settings_tab = 2;
    state.settings_nav.settings_scroll_px = 0.;
    let row = state.settings_item_rect(5);
    let _ = state.press(row.x + row.w / 2., row.y + row.h / 2.);
    assert!(
        matches!(state.screen, Screen::MidiOutputs),
        "le clic sur la ligne Sortie MIDI doit ouvrir les sorties"
    );
    let mut state = quiet_state();
    state.settings_nav.settings_detail = settings_ui::DetailMode(true);
    state.screen = Screen::Settings;
    state.settings_nav.settings_tab = 3;
    state.settings_nav.settings_scroll_px = 0.;
    let before = state.show_staff;
    let row = state.settings_item_rect(4);
    let _ = state.press(row.x + row.w / 2., row.y + row.h / 2.);
    assert_ne!(
        state.show_staff, before,
        "le clic sur la ligne Portee doit la basculer"
    );
}

#[test]
fn keyboard_walks_the_song_setup_choices() {
    let mut state = quiet_state();
    state.screen = Screen::SongSetup;
    state.settings_nav.keyboard_focus = 0;
    state.settings_nav.keyboard_nav_visible = false;
    state.key(gdk::Key::Return, true);
    assert!(
        matches!(state.screen, Screen::Library),
        "Entree sur Retour doit quitter la preparation"
    );
}

#[test]
fn keyboard_reaches_the_profile_and_folder_actions() {
    let mut state = quiet_state();
    state.screen = Screen::Profiles;
    state.profile_data.profile_page = 1;
    state.settings_nav.keyboard_nav_visible = false;
    // Navigate through Back, Add, Delete, Activate and Previous Page.
    for _ in 0..4 {
        state.key(gdk::Key::Down, true);
    }
    assert_eq!(
        state.settings_nav.keyboard_focus, 4,
        "Bas doit atteindre la page precedente"
    );
    state.key(gdk::Key::Return, true);
    assert_eq!(
        state.profile_data.profile_page, 0,
        "Entree sur la page precedente"
    );
    state.screen = Screen::Folders;
    state.key(gdk::Key::Return, true);
    assert!(
        matches!(state.screen, Screen::Library),
        "Entree sur Retour des dossiers surveilles"
    );
}

#[test]
fn keyboard_enters_a_folder_in_the_default_library_view() {
    let mut state = quiet_state();
    let root = music_root();
    let folder = root.join("keyboard-folder-fixture");
    state.screen = Screen::Library;
    state.library_data.songs = Arc::new(vec![folder.join("S00.mid"), folder.join("S01.mid")]);
    assert!(
        state.library_data.library_all_songs,
        "folders must be the default"
    );
    // The root view exposes watched roots, then their immediate children.
    for target in [&root, &folder] {
        let view = state.library_view();
        let row = view
            .groups
            .iter()
            .position(|entry| matches!(entry, LibraryEntry::Folder(path, _) if path == target))
            .expect("the folder must be a navigable row");
        for _ in 0..=row {
            state.key(gdk::Key::Down, true);
        }
        assert_eq!(
            state
                .library_feedback_data
                .library_nav
                .as_ref()
                .map(|(_, i)| *i),
            Some(row)
        );
        state.key(gdk::Key::Return, true);
        assert_eq!(
            state.library_data.library_folder.as_deref(),
            Some(target.as_path())
        );
    }
    assert_eq!(state.library_view().songs.len(), 2);
}

#[test]
fn keyboard_selection_stays_visible_while_scrolling() {
    let fixture = LibraryFixture::new();
    let mut state = quiet_state();
    state.library_data.library_all_songs = false;
    // The root also contains navigable group rows. Exercise song selection
    // in a search result, where all rows are songs, rather than expecting
    // a preview from a group row.
    state.library_data.library_search = "S".into();
    state.screen = Screen::Library;
    Arc::make_mut(&mut state.library_data.songs).clear();
    for index in 0..30 {
        Arc::make_mut(&mut state.library_data.songs)
            .push(fixture.0.join(format!("S{index:02}.mid")));
    }
    state.library_feedback_data.library_feedback =
        library_feedback::Store::open(fixture.0.join("ratings.tsv"));
    for _ in 0..25 {
        state.key(gdk::Key::Down, true);
        let selected = state
            .library_feedback_data
            .library_click
            .as_ref()
            .expect("une selection doit exister")
            .0
            .clone();
        let songs = state.filtered_songs();
        let index = songs
            .iter()
            .position(|song| *song == selected)
            .expect("la selection doit appartenir a la liste");
        let _ = render(&state, |state, ctx| state.library(ctx));
        let visible = state.visual_layout.library_layout.visible_rows();
        assert!(
            index >= state.library_data.offset && index < state.library_data.offset + visible,
            "la ligne {index} doit rester visible (offset {}, {visible} lignes)",
            state.library_data.offset
        );
    }
}

#[test]
fn a_rated_library_row_draws_the_original_star_strip() {
    let fixture = LibraryFixture::new();
    let mut state = quiet_state();
    state.library_data.library_all_songs = false; // explicitly exercise the metadata/all-titles view
    state.screen = Screen::Library;
    let path = fixture.0.join("Rated.mid");
    std::fs::write(&path, b"MThd").unwrap();
    Arc::make_mut(&mut state.library_data.songs).clear();
    Arc::make_mut(&mut state.library_data.songs).push(path.clone());
    // Isolate the library and store from the user's music and scores.
    state.library_feedback_data.library_feedback =
        library_feedback::Store::open(fixture.0.join("ratings.tsv"));
    state
        .library_feedback_data
        .library_feedback
        .set(&path.to_string_lossy(), library_feedback::Field::Rating, 75)
        .unwrap();
    state.library_data.offset = 0;
    let image = render(&state, |s, c| s.library(c));
    let left = (state.visual_layout.stage_width - 170.) as i32;
    let right = (state.visual_layout.stage_width - 70.) as i32;
    let gold = region(&image, left, right, 140, 200)
        .chunks(4)
        .filter(|px| px.len() == 4 && px[2] > 150 && px[1] > 110 && px[0] < 110)
        .count();
    assert!(
        gold > 40,
        "une note renseignee doit dessiner les etoiles d'origine: {gold}"
    );
}

#[test]
fn long_song_title_never_covers_the_continue_button() {
    // The song title must remain between Back and Continue, even for long names.
    let mut short = quiet_state();
    short.screen = Screen::SongSetup;
    short.song_source = "/tmp/Ode.mid".into();
    let mut long = quiet_state();
    long.screen = Screen::SongSetup;
    long.song_source = "/tmp/12345_[Example]-An-Invented-Song-With-A-Very-Long-Name-That-Keeps-Going-And-Going-Forever-And-Ever.mid".into();
    let a = render(&short, |s, c| s.song_setup(c));
    let b = render(&long, |s, c| s.song_setup(c));
    let u = long.song_setup_layout.continue_button;
    let x0 = u.x as i32 + 2;
    let x1 = (u.x + u.w) as i32 - 2;
    let y0 = u.y as i32 + 2;
    let y1 = (u.y + u.h) as i32 - 2;
    assert_eq!(
        region(&a, x0, x1, y0, y1),
        region(&b, x0, x1, y0, y1),
        "le titre ne doit pas recouvrir le bouton Continuer"
    );
}

#[test]
fn interface_symbols_get_a_font_that_has_their_glyph() {
    // Cairo's toy API has no fallback: these symbols were drawn as empty
    // boxes when "Sans" lacks them.
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 8, 8).unwrap();
    let ctx = Context::new(&surface).unwrap();
    for ch in ['−', '●', '▸', '↑', '↓', '←', '→', '♪'] {
        let family = glyph_family(&ctx, ch, false).unwrap_or("Sans");
        assert!(
            face_has_glyph(&ctx, family, false, ch),
            "no installed font draws {ch:?} (tried Sans and {FALLBACK_FONT_FAMILIES:?})"
        );
    }
    let runs = text_runs(&ctx, "Enregistrer ●", false);
    assert_eq!(runs[0], (None, "Enregistrer ".to_string()));
}
fn native_publication_test_state(dir: &Path, hand: parts::Hand) -> State {
    // Plain single-channel SMF; note at 480..720, exact 4/4 bar.
    let track = [
        0x83, 0x60, 0x90, 60, 100, 0x81, 0x70, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ];
    let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&track);
    let song = midi::parse(&bytes, "publication.mid").unwrap();
    let (score, times) = midi::score_timing_with_native(&bytes, &song).unwrap();
    let mut state = quiet_state();
    state.profile_data.history = history::History::open(dir.join("scores.tsv"));
    state.hand_history = hand_history::History::open(dir.join("hand_scores.tsv"));
    state.practice_session.rhythm_history = rhythm_history::History::open(dir.join("rhythm.tsv"));
    state.song_source = "native-publication.mid".into();
    let mut parts = parts::Assignments::load(&state.song_source, &song, &dir.join("parts"));
    parts
        .set(parts::Part::of(&song.notes[0]), parts::Role::Right)
        .unwrap();
    state.parts = Some(parts);
    state.practice_hand = hand;
    state.play_span = play_span::PlaySpan::new(
        Some(song.notes[0].start),
        midi::measure_grid(&bytes).unwrap().last().map(|m| m.end),
        song.duration,
    );
    state.visible_notes = Some(visible_notes::VisibleNotes::new(&song));
    state.score_timing = score;
    state.native_source_times = times;
    state.song = Some(Arc::new(song));
    state.screen = Screen::Play;
    state.transport_clock.seconds = 0.;
    state.transport_clock.speed = 1.;
    state.concurrent_chords = true;
    state.hold_mode = false;
    state.loop_state.loop_playback = false;
    state.toggle_learning();
    assert!(
        state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_active()
    );
    state
}

#[test]
fn shared_history_refresh_retries_without_new_epoch_and_merges_two_windows() {
    let dir = std::env::temp_dir().join(format!("osyn-history-refresh-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut a = native_publication_test_state(&dir, parts::Hand::Both);
    let mut b = native_publication_test_state(&dir, parts::Hand::Both);
    let mut refresh = HistoryRefresh::default();
    let (mut seen_a, mut seen_b) = (None, None);
    let mut entry = history::ResultEntry {
        version: history::Version::V2,
        profile: "Default".into(),
        song: "refresh-test.mid".into(),
        track: 0,
        good: 1,
        errors: 0,
        steps_done: 1,
        steps_total: 1,
        completed: true,
        at_unix: 1,
        hold_correct: 0,
        hold_errors: 0,
    };
    a.profile_data.history.save(entry.clone()).unwrap();
    let now = Instant::now();
    refresh.poll(&mut a, &mut seen_a, 1, now);
    assert!(refresh.job.is_some());
    let deadline = now + Duration::from_secs(10);
    while seen_b != Some(1) {
        refresh.poll(&mut b, &mut seen_b, 1, now);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    refresh.poll(&mut a, &mut seen_a, 1, now);
    assert_eq!(
        a.profile_data.history.entries(),
        std::slice::from_ref(&entry)
    );
    assert_eq!(
        b.profile_data.history.entries(),
        std::slice::from_ref(&entry)
    );
    assert!(refresh.job.is_none());

    entry.at_unix = 2;
    a.profile_data.history.save(entry.clone()).unwrap();
    // A non-contention I/O error must not silently acknowledge epoch 2.
    let bad = dir.join("rhythm.tsv");
    std::fs::create_dir(&bad).unwrap();
    refresh.poll(&mut a, &mut seen_a, 2, now);
    let deadline = Instant::now() + Duration::from_secs(10);
    while refresh.retry_at.is_none() {
        refresh.poll(&mut b, &mut seen_b, 2, now);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seen_a, Some(1));
    assert_eq!(seen_b, Some(1));
    assert_eq!(b.profile_data.history.entries().len(), 1);
    std::fs::remove_dir(&bad).unwrap();
    let retry = now + Duration::from_secs(31);
    let deadline = Instant::now() + Duration::from_secs(10);
    while seen_b != Some(2) {
        refresh.poll(&mut b, &mut seen_b, 2, retry);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    refresh.poll(&mut a, &mut seen_a, 2, retry);
    assert_eq!(
        a.profile_data.history.entries(),
        b.profile_data.history.entries()
    );
    assert_eq!(b.profile_data.history.entries().len(), 2);
    assert_eq!(b.profile_data.history.entries().last(), Some(&entry));
    assert!(refresh.job.is_none());
    assert_eq!(refresh.failures, 0);
    drop(a);
    drop(b);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn combined_publication_test_state(dir: &Path) -> State {
    let mut state = native_publication_test_state(dir, parts::Hand::Both);
    state.toggle_learning();
    let mut bytes = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
    for (channel, pitch) in [(0, 48), (1, 60)] {
        let track = [
            0x83,
            0x60,
            0x90 | channel,
            pitch,
            100,
            0x81,
            0x70,
            0x80 | channel,
            pitch,
            0,
            0,
            0xff,
            0x2f,
            0,
        ];
        bytes.extend_from_slice(b"MTrk");
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&track);
    }
    let song = midi::parse(&bytes, "combined.mid").unwrap();
    let (score, times) = midi::score_timing_with_native(&bytes, &song).unwrap();
    state.song_source = "combined.mid".into();
    let mut parts = parts::Assignments::load(&state.song_source, &song, &dir.join("parts"));
    for note in &song.notes {
        parts
            .set(
                parts::Part::of(note),
                if note.track == 0 {
                    parts::Role::Left
                } else {
                    parts::Role::Right
                },
            )
            .unwrap();
    }
    assert!(
        parts
            .backing(&song, midi::ALL_TRACKS, parts::Hand::Both)
            .notes
            .is_empty()
    );
    state.parts = Some(parts);
    state.play_span = play_span::PlaySpan::new(
        Some(song.notes[0].start),
        midi::measure_grid(&bytes).unwrap().last().map(|m| m.end),
        song.duration,
    );
    state.visible_notes = Some(visible_notes::VisibleNotes::new(&song));
    state.score_timing = score;
    state.native_source_times = times;
    state.song = Some(Arc::new(song));
    state.transport_clock.seconds = 0.;
    // Earlier GUI tests may save a custom keyboard range. The score
    // fixture explicitly includes every note of its two selected parts.
    state.zoom = keyboard_zoom::Zoom::default();
    state.toggle_learning_scope(true);
    assert_eq!(
        state.practice_session.lesson.as_ref().unwrap().track(),
        midi::ALL_TRACKS
    );
    let selected = state.explicit_native_selection(midi::ALL_TRACKS).unwrap();
    assert_eq!(selected.len(), 2);
    assert!(
        state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_selection_matches(selected)
    );
    assert!(state.native_transport_span_verified());
    state
}
#[test]
fn practice_modes_keep_musical_scope_without_exact_source_metadata() {
    for mode in [
        song_setup::Mode::Melody,
        song_setup::Mode::Rhythm,
        song_setup::Mode::Recital,
    ] {
        let dir = LibraryFixture::new();
        let mut state = combined_publication_test_state(&dir.0);
        state.practice_session.lesson = None;
        state.native_source_times = None;
        state.parts = None;
        state.concurrent_chords = false;
        state.accompaniment = false;
        state.loop_state.loop_playback = false;
        state.transport_clock.speed = 0.75;
        state.screen = Screen::SongSetup;
        state.song_setup_mode = mode;
        state.continue_song_setup();
        assert!(state.screen == Screen::Play);
        assert_eq!(
            state.practice_session.lesson.as_ref().unwrap().track(),
            midi::ALL_TRACKS
        );
        if mode == song_setup::Mode::Melody {
            assert!(state.practice_session.rhythm.is_none());
            let position = state.transport_clock.seconds;
            assert_eq!(
                state.practice_session.lesson.as_ref().unwrap().steps_done(),
                0
            );
            state.toggle_playback();
            assert!(state.practice_session.melody_paused);
            state.learning_hit(48, 0.);
            assert_eq!(state.practice_session.lesson.as_ref().unwrap().good(), 0);
            assert_eq!(state.transport_clock.seconds, position);
            state.toggle_playback();
            assert!(!state.practice_session.melody_paused);
            state.learning_hit(49, 0.);
            assert_eq!(
                state.practice_session.lesson.as_ref().unwrap().steps_done(),
                0
            );
            state.learning_hit(48, 0.);
            assert_eq!(
                state.practice_session.lesson.as_ref().unwrap().steps_done(),
                0
            );
            state.learning_hit(60, 0.);
            assert!(state.practice_session.lesson.as_ref().unwrap().completed());
        } else {
            assert_eq!(
                state
                    .practice_session
                    .rhythm
                    .as_ref()
                    .unwrap()
                    .expected_count(),
                2
            );
            assert_eq!(
                state.transport_clock.speed,
                if mode == song_setup::Mode::Recital {
                    1.
                } else {
                    0.75
                }
            );
            assert_eq!(
                state.practice_session.recital_active,
                mode == song_setup::Mode::Recital
            );
            assert!(state.rhythm_countdown.is_some());
            let octave = state.desktop_octave;
            assert!(state.dispatch_shortcut(gdk::Key::z, gdk::ModifierType::CONTROL_MASK));
            assert_eq!(state.desktop_octave, octave - 1);
            state.stop_rhythm(false);
            assert!(state.practice_session.lesson.is_none());
            assert!(state.practice_session.rhythm.is_none());
            assert!(!state.playing);
            assert!(!state.practice_session.recital_active);
            assert_eq!(state.transport_clock.speed, 0.75);
        }
    }
}

#[test]
fn practice_melody_native_clock_remains_gated_when_pausing_and_resuming() {
    let dir = LibraryFixture::new();
    let mut state = combined_publication_test_state(&dir.0);
    state.accompaniment = false;
    state.loop_state.loop_playback = false;
    state.transport_clock.speed = 1.;
    state.advance_native_melody(state.transport_clock.previous + Duration::from_secs(5));
    let before = state.transport_clock.seconds;
    assert!(!state.practice_session.lesson.as_ref().unwrap().completed());
    state.toggle_playback();
    assert!(state.practice_session.melody_paused);
    assert!(!state.advance_native_melody(state.transport_clock.previous + Duration::from_secs(60)));
    state.learning_hit(48, 0.);
    assert_eq!(state.practice_session.lesson.as_ref().unwrap().good(), 0);
    assert_eq!(state.transport_clock.seconds, before);
    state.toggle_playback();
    assert!(!state.practice_session.melody_paused);
    state.learning_hit(48, 0.);
    state.advance_native_melody(state.transport_clock.previous + Duration::from_secs(5));
    assert_eq!(
        state.practice_session.lesson.as_ref().unwrap().steps_done(),
        0
    );
    assert!(state.transport_clock.seconds <= before + 0.001);
    state.learning_hit(60, 0.);
    assert!(state.practice_session.lesson.as_ref().unwrap().completed());
}

fn wait_score_worker(state: &mut State, retry: bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let pending = state
            .practice_session
            .pending_lesson_score
            .as_ref()
            .or(state.practice_session.pending_rhythm_score.as_ref());
        let Some(pending) = pending else {
            return;
        };
        if !retry && pending.native_retry_at.is_some() {
            return;
        }
        assert!(
            pending.running() || pending.native_retry_at.is_some(),
            "score not progressing: {}",
            state.message
        );
        assert!(
            Instant::now() < deadline,
            "score worker timeout: {}",
            state.message
        );
        state.poll_native_save(
            Instant::now()
                + if retry {
                    Duration::from_secs(2)
                } else {
                    Duration::ZERO
                },
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
#[test]
fn combined_native_publication_all_modes() {
    for mode in 0..3 {
        let dir = std::env::temp_dir().join(format!("osyn-combined-{}-{mode}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = combined_publication_test_state(&dir);
        if mode == 0 {
            state.learning_hit(48, 0.);
            state.learning_hit(60, 0.);
            assert!(state.practice_session.lesson.as_ref().unwrap().completed());
            assert!(state.native_publication_scope());
            assert!(
                state
                    .advance_native_melody(state.transport_clock.previous + Duration::from_secs(5))
            );
            wait_score_worker(&mut state, true);
            assert!(state.lesson_saved);
            assert!(
                state
                    .practice_session
                    .lesson
                    .as_ref()
                    .unwrap()
                    .native_persisted()
            );
        } else {
            if mode == 1 {
                state.toggle_rhythm();
            } else {
                state.start_recital();
            }
            assert!(
                state
                    .practice_session
                    .rhythm
                    .as_ref()
                    .unwrap()
                    .native_active()
            );
            assert_eq!(
                state
                    .practice_session
                    .rhythm
                    .as_ref()
                    .unwrap()
                    .expected_count(),
                2
            );
            state.rhythm_countdown = None;
            state.transport_clock.seconds = 0.5;
            state.learning_hit(48, 0.);
            state.learning_hit(60, 0.);
            assert_eq!(
                state
                    .practice_session
                    .rhythm
                    .as_ref()
                    .unwrap()
                    .stats()
                    .hits(),
                2
            );
            state.transport_clock.seconds = 0.75;
            state.learning_release(48);
            state.learning_release(60);
            state.transport_clock.seconds = state.play_span.end();
            assert!(!state.stop_rhythm(true));
            wait_score_worker(&mut state, true);
            assert!(state.stop_rhythm(false));
        }
        let raw = std::fs::read_to_string(dir.join("scores.xml")).unwrap();
        let records = native_score_result::parse(&raw).unwrap();
        let result = records.values().flatten().collect::<Vec<_>>();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].hits, 2);
        let file = ["scores.tsv", "rhythm.tsv", "hand_scores.tsv"][mode];
        let raw = std::fs::read_to_string(dir.join(file)).unwrap();
        assert_eq!(raw.lines().count(), 1);
        assert!(raw.split('\t').any(|field| field == "65535"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
#[test]
fn visual_preferences_refresh_only_when_idle_and_valid() {
    let dir = std::env::temp_dir().join(format!("osyn-visual-sync-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut state = native_publication_test_state(&dir, parts::Hand::Both);
    let size = dir.join("size.tsv");
    let zoom = dir.join("zoom.tsv");
    notation::SizePreference(48).save(&size).unwrap();
    let old = state.staff_size_points;
    assert!(!state.refresh_visual_preferences_from(&size, &zoom));
    assert_eq!(state.staff_size_points, old);
    state.practice_session.lesson = None;
    state.staff_size_points = 32;
    assert!(state.refresh_visual_preferences_from(&size, &zoom));
    assert_eq!(state.staff_size_points, 48);
    std::fs::write(&size, "corrupt").unwrap();
    assert!(!state.refresh_visual_preferences_from(&size, &zoom));
    assert_eq!(state.staff_size_points, 48);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn idle_window_refresh_preserves_running_lesson_identity() {
    let dir = std::env::temp_dir().join(format!("osyn-shared-prefs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut state = native_publication_test_state(&dir, parts::Hand::Both);
    let path = dir.join("profiles.tsv");
    state.profile_data.profile_store = profiles::Store::load(path.clone());
    state.profile_data.profile_idx = 0;
    state.profile_data.profile_selected = 0;
    let mut other = profiles::Store::load(path);
    let idx = other.add("Other window").unwrap();
    state
        .profile_data
        .history
        .set_active_profile("Other window")
        .unwrap();
    assert!(!state.refresh_shared_preferences());
    assert_eq!(state.profile(), "Joueur 1");
    assert!(state.practice_session.lesson.is_some());
    state.practice_session.lesson = None;
    assert!(state.refresh_shared_preferences());
    assert_eq!(state.profile_data.profile_idx, idx);
    assert_eq!(state.profile(), "Other window");
    assert_eq!(state.profile_data.profile_selected, 0);
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn native_sequential_application_holds_toggle_and_publication() {
    let dir = std::env::temp_dir().join(format!("osyn-sequential-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut state = native_publication_test_state(&dir, parts::Hand::Both);
    state.toggle_learning();
    state.concurrent_chords = false;
    state.transport_clock.seconds = 0.;
    state.toggle_learning();
    assert!(
        state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_active()
    );
    state.toggle_hold_mode();
    assert!(state.hold_mode);
    assert!(
        !state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_active()
    );
    state.toggle_hold_mode();
    assert!(!state.hold_mode);
    assert!(
        state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_active()
    );
    state.learning_hit(60, 0.);
    assert!(state.native_score_deferred);
    assert!(state.advance_native_melody(state.transport_clock.previous + Duration::from_secs(5)));
    wait_score_worker(&mut state, true);
    assert!(state.lesson_saved);
    assert!(
        state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_persisted()
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("scores.tsv"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn native_publication_automatic_pair_and_retry_without_duplicate() {
    for hand in [parts::Hand::Both, parts::Hand::Right] {
        let dir =
            std::env::temp_dir().join(format!("osyn-publish-app-{}-{hand:?}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = native_publication_test_state(&dir, hand);
        let legacy = dir.join(if hand == parts::Hand::Both {
            "scores.tsv"
        } else {
            "hand_scores.tsv"
        });
        state.learning_hit(60, 0.);
        assert!(state.practice_session.lesson.as_ref().unwrap().completed());
        assert!(
            state.native_score_deferred,
            "scope must accept this exact full selection"
        );
        assert!(!state.lesson_saved && !legacy.exists());
        let xml = dir.join("scores.xml");
        let lock = persistence::lock(&xml).unwrap();
        let now = state.transport_clock.previous + Duration::from_secs(5);
        assert!(state.advance_native_melody(now));
        assert!(
            state
                .practice_session
                .pending_lesson_score
                .as_ref()
                .unwrap()
                .native
                .is_some()
        );
        assert!(!state.lesson_saved && !xml.exists() && !legacy.exists());
        wait_score_worker(&mut state, false);
        assert!(
            state
                .practice_session
                .pending_lesson_score
                .as_ref()
                .unwrap()
                .native_retry_at
                .is_some()
        );
        assert!(!state.save_lesson_result());
        wait_score_worker(&mut state, false);
        assert!(
            !state.play_stop(),
            "close/transition must not discard the receipt"
        );
        wait_score_worker(&mut state, false);
        drop(lock);
        wait_score_worker(&mut state, true);
        assert!(
            state.lesson_saved
                && state
                    .practice_session
                    .lesson
                    .as_ref()
                    .unwrap()
                    .native_persisted()
        );
        let raw = std::fs::read_to_string(&xml).unwrap();
        let records = native_score_result::parse(&raw).unwrap();
        let result = records.values().flatten().collect::<Vec<_>>();
        assert_eq!(result.len(), 1);
        assert_eq!(
            (
                result[0].attempts,
                result[0].hits,
                result[0].events,
                result[0].speed_integral
            ),
            (1, 1, 1, 100)
        );
        assert_eq!(result[0].expected_total, 250_000);
        assert!(result[0].score > 0);
        let tsv = std::fs::read_to_string(&legacy).unwrap();
        assert_eq!(tsv.lines().count(), 1);
        assert!(state.save_lesson_result());
        assert_eq!(std::fs::read_to_string(&xml).unwrap(), raw);
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), tsv);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn native_timed_publication_all_history_targets_and_no_duplicate() {
    for (recital, hand) in [
        (false, parts::Hand::Both),
        (false, parts::Hand::Right),
        (true, parts::Hand::Both),
    ] {
        let dir = std::env::temp_dir().join(format!(
            "osyn-publish-timed-{}-{recital}-{hand:?}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = native_publication_test_state(&dir, hand);
        if recital {
            state.start_recital();
        } else {
            state.toggle_rhythm();
        }
        assert!(
            state
                .practice_session
                .rhythm
                .as_ref()
                .unwrap()
                .native_active()
        );
        assert_eq!(state.rhythm_to, state.play_span.end());
        state.rhythm_countdown = None;
        state.transport_clock.seconds = 0.5;
        state.learning_hit(60, 0.);
        assert_eq!(
            state
                .practice_session
                .rhythm
                .as_ref()
                .unwrap()
                .stats()
                .hits(),
            1
        );
        state.transport_clock.seconds = 0.75;
        state.learning_release(60);
        assert!((state.weighted_score() - 177.5).abs() < 1e-9);
        state.transport_clock.seconds = state.play_span.end();
        let xml = dir.join("scores.xml");
        let lock = persistence::lock(&xml).unwrap();
        assert!(!state.stop_rhythm(true));
        assert!(
            state
                .practice_session
                .pending_rhythm_score
                .as_ref()
                .unwrap()
                .native
                .is_some()
        );
        wait_score_worker(&mut state, false);
        assert!(
            state
                .practice_session
                .pending_rhythm_score
                .as_ref()
                .unwrap()
                .native_retry_at
                .is_some()
        );
        drop(lock);
        wait_score_worker(&mut state, true);
        assert!(state.practice_session.pending_rhythm_score.is_none());
        let raw = std::fs::read_to_string(&xml).unwrap();
        let parsed = native_score_result::parse(&raw).unwrap();
        let results = parsed.values().flatten().collect::<Vec<_>>();
        assert_eq!(results.len(), 1);
        let r = results[0];
        assert!(!r.practice);
        assert_eq!(r.recital, recital);
        assert_eq!(
            (r.attempts, r.hits, r.speed_integral, r.score),
            (1, 1, 100, 177)
        );
        let legacy = dir.join(if !recital && hand == parts::Hand::Both {
            "rhythm.tsv"
        } else {
            "hand_scores.tsv"
        });
        assert_eq!(std::fs::read_to_string(&legacy).unwrap().lines().count(), 1);
        assert!(state.stop_rhythm(false));
        assert_eq!(std::fs::read_to_string(&xml).unwrap(), raw);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn native_publication_early_seek_keeps_legacy_once() {
    let dir = std::env::temp_dir().join(format!("osyn-publish-early-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut state = native_publication_test_state(&dir, parts::Hand::Both);
    state.learning_hit(60, 0.);
    assert!(state.native_score_deferred);
    state.seek(0.);
    assert!(!state.native_score_deferred);
    wait_score_worker(&mut state, true);
    state.seek(0.);
    assert!(!dir.join("scores.xml").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("scores.tsv"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(!state.lesson_saved);
    assert!(state.save_lesson_result());
    assert_eq!(
        std::fs::read_to_string(dir.join("scores.tsv"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn midi_batch_scores_complete_chord_before_release_but_not_incomplete_chord() {
    let mut state = quiet_state();
    let song = midi::Song {
        name: "batch".into(),
        metadata: vec![],
        commands: vec![],
        duration: 4.,
        ppq: 480,
        tracks: 1,
        notes: [60, 64]
            .into_iter()
            .map(|pitch| midi::Note {
                source_order: None,
                start: 1.,
                end: 1.5,
                pitch,
                channel: 0,
                velocity: 100,
                track: 0,
            })
            .collect(),
    };
    let mut lesson = learning::Lesson::from_song(&song).unwrap();
    lesson.enable_concurrent_with_source(None);
    state.transport_clock.seconds = lesson.current_wait_position().unwrap();
    state.practice_session.lesson = Some(lesson);
    state.song = Some(Arc::new(song));
    state.screen = Screen::Play;
    state.midi_batch_active = true;
    state.learning_hit(60, 0.);
    state.learning_release(60);
    state.learning_hit(64, 0.);
    state.finish_midi_batch();
    assert_eq!(state.practice_session.lesson.as_ref().unwrap().good(), 0);
    state.midi_batch_active = true;
    state.learning_hit(60, 0.);
    assert_eq!(state.practice_session.lesson.as_ref().unwrap().good(), 2);
    state.learning_release(60);
    state.finish_midi_batch();
    assert_eq!(state.practice_session.lesson.as_ref().unwrap().good(), 2);
    assert!(
        (state
            .practice_session
            .lesson
            .as_ref()
            .unwrap()
            .native_stats()
            .unwrap()
            .score
            - 280.)
            .abs()
            < 1e-9
    );
    state.learning_release(64);
    assert!((state.weighted_score() - 330.).abs() < 1e-9);
}
#[test]
fn rhythmic_unisons_score_at_playback_speed_and_credit_release() {
    let song = midi::Song {
        name: "score".into(),
        metadata: Vec::new(),
        commands: vec![],
        duration: 4.,
        ppq: 480,
        tracks: 1,
        notes: [0, 1]
            .into_iter()
            .map(|channel| midi::Note {
                source_order: None,
                start: 1.,
                end: 2.,
                pitch: 60,
                channel,
                velocity: 100,
                track: 0,
            })
            .collect(),
    };
    let mut state = quiet_state();
    state.transport_clock.speed = 0.5;
    state.practice_session.lesson = learning::Lesson::from_song(&song);
    state.practice_session.rhythm = Some(rhythm::RhythmPractice::new_in_range_filtered(
        &song,
        0,
        0.5,
        None,
        |_| true,
    ));
    state.song = Some(Arc::new(song));
    state.screen = Screen::Play;
    state.transport_clock.seconds = 1.;
    state.learning_hit(60, 0.);
    assert_eq!(state.practice_session.praise.combo(), 2);
    assert!((state.practice_session.praise.score() - 120.75).abs() < 1e-9);
    state.transport_clock.seconds = 1.1;
    assert!((state.weighted_score() - 220.75).abs() < 1e-9);
    assert!((state.practice_session.praise.score() - 120.75).abs() < 1e-9);
    state.learning_release(60);
    assert!((state.practice_session.praise.score() - 220.75).abs() < 1e-9);
    state.learning_release(60);
    assert!((state.practice_session.praise.score() - 220.75).abs() < 1e-9);
    state.learning_hit(61, 0.);
    assert_eq!(state.practice_session.praise.combo(), 0);
    assert!((state.practice_session.praise.score() - 210.75).abs() < 1e-9);
}
#[test]
fn a_run_of_timed_hits_shows_combo_and_praise_on_the_play_screen() {
    let song = midi::Song {
        name: "praise".into(),
        metadata: Vec::new(),
        notes: (0..8)
            .map(|i| midi::Note {
                source_order: None,
                start: 1. + i as f64,
                end: 1.5 + i as f64,
                pitch: 48,
                channel: 0,
                velocity: 100,
                track: 0,
            })
            .collect(),
        commands: vec![],
        duration: 10.,
        ppq: 480,
        tracks: 1,
    };
    let mut state = quiet_state();
    state.practice_session.lesson = learning::Lesson::from_song(&song);
    state.practice_session.rhythm = Some(rhythm::RhythmPractice::new_in_range_filtered(
        &song,
        0,
        1.,
        None,
        |_| true,
    ));
    state.song = Some(Arc::new(song));
    state.screen = Screen::Play;
    state.falling_notes = true;
    state.transport_clock.seconds = 0.5;
    let w = state.visual_layout.stage_width as i32;
    // Combo frame centred at x = 512, below the 91-px menu drawer.
    let area = |image: &(Vec<u8>, i32)| region(image, w / 2 - 150, w / 2 + 150, 100, 175);
    let before = area(&render(&state, |s, c| s.play(c)));
    for i in 0..7 {
        state.transport_clock.seconds = 1. + f64::from(i);
        state.learning_hit(48, 0.);
    }
    state.transport_clock.seconds = 0.5;
    let after = area(&render(&state, |s, c| s.play(c)));
    // Same state without the combo/praise feedback: only it differs.
    state.practice_session.praise.reset();
    let without = area(&render(&state, |s, c| s.play(c)));
    assert!(before != after, "combo 7 and Perfect! must be drawn");
    assert!(
        after != without,
        "combo and praise must be drawn in the centred frame"
    );
}

#[test]
fn playback_header_popovers_toggle_on_the_same_icon_in_both_modes() {
    let mut s = quiet_state();
    s.screen = Screen::Play;
    for free in [false, true] {
        s.free_session.free_play = free;
        let tools = if free {
            s.visual_layout.free_play_header.toolbox.clone()
        } else {
            s.visual_layout.play_layout.toolbox.clone()
        };
        for tool in tools.iter().filter(|t| {
            matches!(
                t.id.as_str(),
                "display" | "zoom" | "labels" | "bookmarks" | "metronome"
            )
        }) {
            let r = tool.rect;
            let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
            s.press(x, y);
            assert!(s.popup.is_some(), "{}", tool.id);
            s.press(x, y);
            assert!(s.popup.is_none(), "{}", tool.id);
        }
        let display = tools.iter().find(|t| t.id == "display").unwrap().rect;
        let zoom = tools.iter().find(|t| t.id == "zoom").unwrap().rect;
        s.press(display.x + 10., display.y + 10.);
        s.press(zoom.x + 10., zoom.y + 10.);
        assert_eq!(s.popup.unwrap().0, popups::Kind::Zoom);
        s.press(zoom.x + 10., zoom.y + 10.);
        assert!(s.popup.is_none());
    }
    // When the display panel is open, free-play track controls must not
    // draw over it or intercept its header.
    let a = s
        .visual_layout
        .free_play_header
        .toolbox
        .iter()
        .find(|t| t.id == "display")
        .unwrap()
        .rect;
    s.popup = Some((popups::Kind::Display, a));
    let (with_controls, _) = render(&s, |s, ctx| {
        s.paint_popup(ctx);
        s.draw_free_record_controls(ctx);
    });
    let (panel_only, _) = render(&s, |s, ctx| s.paint_popup(ctx));
    assert_eq!(with_controls, panel_only);
}

#[test]
fn metronome_popup_switch_and_volume_are_independent() {
    let mut state = quiet_state();
    let previous = state.metronome;
    state.screen = Screen::Play;
    state.free_session.free_play = false;
    let kind = popups::Kind::Metronome;
    let anchor = state
        .visual_layout
        .play_layout
        .toolbox
        .iter()
        .find(|t| t.id == "metronome")
        .unwrap()
        .rect;
    state.popup = Some((kind, anchor));
    let spec = state.popup_layout(kind);
    let bounds = spec.bounds_in(anchor, state.visual_layout.stage_width);
    let toggle = spec.row_bounds(bounds, 0).unwrap();
    let slider = State::metronome_slider_track(spec.row_bounds(bounds, 1).unwrap());
    assert_eq!(
        spec.action_at(bounds, toggle.x + 10., toggle.y + 10.),
        Some("metEnabled")
    );
    assert_eq!(
        spec.action_at(bounds, slider.x + 20., slider.y + 20.),
        Some("velocity")
    );
    let initial = metronome::Settings {
        active: false,
        velocity: 100,
        ..previous
    };
    state.set_metronome(initial);
    assert_eq!(state.popup_row_info(kind, "metEnabled").1, "Désactivé");
    state.press(slider.x + slider.w * 0.5, slider.y + slider.h / 2.);
    assert_eq!(state.metronome.velocity, 63);
    assert!(!state.metronome.enabled());
    state.press(toggle.x + toggle.w / 2., toggle.y + toggle.h / 2.);
    assert_eq!(state.popup_row_info(kind, "metEnabled").1, "Activé");
    assert_eq!(state.metronome.velocity, 63);
    state.press(toggle.x + toggle.w / 2., toggle.y + toggle.h / 2.);
    assert!(!state.metronome.enabled());
    assert_eq!(state.metronome.velocity, 63);
    state.set_metronome(previous);
}
