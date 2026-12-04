// SPDX-License-Identifier: AGPL-3.0-only
//! Regression tests.

use super::*;
#[test]
fn sheet_native_raster_truncates_accumulated_rationals_and_separate_height_margin() {
    for em in 16..=64 {
        let p = RasterProjection::new(32. * 671. / 1000., em, em).unwrap();
        let x = 32. * 295. / 1000.;
        let projected = p.x(x);
        let expected = f64::from(crate::sheet_metrics::raster_units(966, 1000, em).unwrap()) * 32.
            / f64::from(em);
        assert!((projected + 32. * 671. / 1000. - expected).abs() < 1e-8);
        for n in [-875, 0, 125, 750, 1098] {
            let y = p.y(60., 60. - 32. * f64::from(n) / 1000.);
            let expected = 60.
                - f64::from(crate::sheet_metrics::raster_units(n, 1000, em).unwrap()) * 32.
                    / f64::from(em);
            assert!((y - expected).abs() < 1e-8);
        }
        let mut b = NativeBands::default();
        b.include(1, -816, 2696);
        b.include(2, 0, 2024);
        let g = StaffGeometry::from_native_bands(b, 2, b.required_gap()).rasterized(em);
        let span = 6696 * em / 2000;
        let margin = em / 2;
        assert!((g.height * f64::from(em) / 32. - f64::from(span + margin)).abs() < 1e-8);
        assert!((g.bottom(1) * f64::from(em) / 32. - f64::from(3196 * em / 2000)).abs() < 1e-8);
    }
}

#[test]
fn sheet_native_vertical_geometry_uses_symbol_bounds_and_two_em_gap() {
    use crate::sheet_header::{Clef, Symbols};
    let header = Symbols {
        clefs: [Some(Clef::Treble), Some(Clef::Bass)],
        fifths: 0,
        previous_fifths: 0,
        key_changed: false,
        meter: (4, 4),
        meter_changed: true,
        terminal: false,
    }
    .header(true);
    let empty = NativeBands::default();
    let b = empty.header(header);
    assert_eq!(
        b.0[0],
        StaffBand {
            low: -816,
            high: 2696
        }
    );
    assert_eq!(b.0[1], StaffBand { low: 0, high: 2024 });
    let g = StaffGeometry::from_native_bands(b, 2, b.required_gap());
    assert!((g.bottom(1) - 51.136).abs() < 1e-9);
    assert!((g.bottom(2) - g.bottom(1) - 64.).abs() < 1e-9);
    assert!((g.height - 123.136).abs() < 1e-9);
    let bass_only = NativeBands::default().header(
        Symbols {
            clefs: [Some(Clef::Bass), None],
            ..header.symbols
        }
        .header(true),
    );
    let g = StaffGeometry::from_native_bands(bass_only, 1, bass_only.required_gap());
    assert!((g.height - 48.384).abs() < 1e-9);
    let mut crowded = empty;
    crowded.include(1, -3000, 2000);
    crowded.include(2, 0, 5000);
    let g = StaffGeometry::from_native_bands(crowded, 2, crowded.required_gap());
    assert_eq!(g.bottom(1), 40.);
    assert_eq!(g.bottom(2), 176.);
    assert_eq!(g.height, 184.);
    assert_eq!((g.bottom(2) - 80.) - (g.bottom(1) + 48.), 8.);
}

#[test]
fn sheet_native_vertical_uses_painted_stems_beams_and_accidentals() {
    use crate::sheet_chord::{self, Head};
    let h = |staff, steps, category, accidental| Head {
        staff,
        steps,
        collision_steps: steps,
        category,
        symbol: if category == 4 {
            '\u{e0a2}'
        } else {
            '\u{e0a4}'
        },
        dotted: false,
        staccato: false,
        accidental,
    };
    let mut chords = vec![
        sheet_chord::prepare(0, 0, vec![h(1, 10, 3, Some('\u{e262}')), h(2, -8, 4, None)]),
        sheet_chord::prepare(2, 120, vec![h(1, 11, 3, None)]),
    ];
    let beam = crate::sheet_beam::connect(&mut chords, |i| if i == 0 { 120 } else { 240 });
    assert_eq!(beam.len(), 1);
    let b = NativeBands::body(&chords, &beam, &[]);
    // Downward beam: second bar reaches 3/16 em toward the head,
    // plus a half-thickness of 1/16. The sharp extends above the
    // first note; the second head itself is higher than the sharp.
    let expected = chords[0].heads[0].head.y() + 700;
    assert_eq!(b.0[0].high, expected.max(3000));
    assert_eq!(b.0[1].low, -2250);
    assert_eq!(b.0[1].high, 2000);
    let mut long = sheet_chord::prepare(0, 0, vec![h(1, -16, 2, None), h(1, 7, 2, None)]);
    let stem = long.stems[0];
    assert!(stem.up);
    let unpaired = NativeBands::body(std::slice::from_ref(&long), &[], &[]);
    assert_eq!(unpaired.0[0].high, stem.high + 18);
    long.stems[0].beamed = true;
    let suppressed = NativeBands::body(&[long], &[], &[]);
    assert_eq!(suppressed.0[0].high, stem.high);
}

#[test]
fn clef_drawing_leaves_no_current_point_for_the_next_shape() {
    let surface = gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 60, 40).unwrap();
    let ctx = Context::new(&surface).unwrap();
    draw_clef_mark(&ctx, "F4", None, 2.0, 20.0);
    // A notehead-like arc must not start with a line from the clef.
    assert!(!ctx.has_current_point().unwrap());
}

#[test]
fn key_signatures_stay_on_the_staff_for_every_clef() {
    // Treble: Bb4 on the middle line (step 4), Eb5 (7).
    assert_eq!(key_signature_steps((2, 4), -2), [4, 7]);
    // Bass (bottom G2): Bb2 (2), Eb3 (5), as the former bass table.
    assert_eq!(key_signature_steps((4, 2), -2), [2, 5]);
    assert_eq!(key_signature_steps((4, 2), 2), [6, 3]);
    // Alto (bottom F3): Bb3 (3), Eb4 (6), inside the 0..=8 staff range;
    // the treble table placed them at 10 and 13, above the staff.
    let alto = key_signature_steps((3, 3), -7);
    assert_eq!(&alto[..2], [3, 6]);
    assert!(alto.iter().all(|step| (-1..=9).contains(step)), "{alto:?}");
}

fn timed_note(
    index: u64,
    pitch: u8,
    track: u16,
    channel: u8,
    start: u64,
    end: u64,
) -> crate::midi::ScoreNoteTiming {
    crate::midi::ScoreNoteTiming {
        pitch,
        channel,
        track,
        start_tick: start,
        end_tick: end,
        source_order: (index, None),
        notation_lane: None,
    }
}

fn common_time() -> crate::midi::MeterPoint {
    crate::midi::MeterPoint {
        tick: 0,
        numerator: 4,
        denominator: 4,
    }
}

#[test]
fn beams_follow_contiguous_eighth_and_sixteenth_notes_within_each_beat() {
    let notes = vec![
        timed_note(0, 60, 1, 0, 0, 240),
        timed_note(1, 62, 1, 0, 240, 480),
        timed_note(2, 64, 1, 0, 480, 720),
        timed_note(3, 65, 1, 0, 720, 960),
        timed_note(4, 67, 1, 0, 960, 1080),
        timed_note(5, 69, 1, 0, 1080, 1200),
        timed_note(6, 71, 1, 0, 1200, 1320),
        timed_note(7, 72, 1, 0, 1320, 1440),
    ];
    let groups = beam_groups(&notes, 0..notes.len(), 0, 1920, 480, common_time());
    assert_eq!(
        groups,
        vec![
            BeamGroup {
                note_indices: vec![0, 1],
                flags: 1,
            },
            BeamGroup {
                note_indices: vec![2, 3],
                flags: 1,
            },
            BeamGroup {
                note_indices: vec![4, 5, 6, 7],
                flags: 2,
            },
        ]
    );
}

#[test]
fn explicit_pitch_spellings_do_not_split_a_single_beam_voice() {
    let mut notes = vec![
        timed_note(0, 60, 1, 0, 0, 240),
        timed_note(1, 62, 1, 0, 240, 480),
    ];
    for (i, n) in notes.iter_mut().enumerate() {
        n.notation_lane = Some(crate::midi::NotationLane {
            part_id: 1,
            voice_id: 1,
            staff: 1,
            staff_count: 1,
            clef: None,
            key_signature: None,
            pitch_spelling: Some(crate::midi::NotationPitchSpelling {
                step: i as u8,
                alter: 0,
                octave: 4,
                accidental: None,
                accidental_smufl: None,
            }),
        });
    }
    assert_eq!(
        beam_groups(&notes, 0..2, 0, 1920, 480, common_time()),
        vec![BeamGroup {
            note_indices: vec![0, 1],
            flags: 1
        }]
    );
}

#[test]
fn beams_use_compound_meter_groups_and_stop_at_barline() {
    let six_eight = crate::midi::MeterPoint {
        tick: 0,
        numerator: 6,
        denominator: 8,
    };
    let compound = vec![
        timed_note(0, 60, 1, 0, 0, 240),
        timed_note(1, 62, 1, 0, 240, 480),
        timed_note(2, 64, 1, 0, 480, 720),
        timed_note(3, 65, 1, 0, 720, 960),
        timed_note(4, 67, 1, 0, 960, 1200),
        timed_note(5, 69, 1, 0, 1200, 1440),
    ];
    let groups = beam_groups(&compound, 0..compound.len(), 0, 1440, 480, six_eight);
    assert_eq!(
        groups
            .iter()
            .map(|group| group.note_indices.clone())
            .collect::<Vec<_>>(),
        vec![vec![0, 1, 2], vec![3, 4, 5]]
    );

    let barline = vec![
        timed_note(0, 60, 1, 0, 1680, 1920),
        timed_note(1, 62, 1, 0, 1920, 2160),
    ];
    assert!(beam_groups(&barline, 0..barline.len(), 0, 1920, 480, common_time()).is_empty());
}

#[test]
fn beams_reject_chords_overlaps_gaps_dots_and_unmatched_lanes() {
    let chord = vec![
        timed_note(0, 60, 1, 0, 0, 240),
        timed_note(1, 64, 1, 0, 0, 240),
    ];
    assert!(beam_groups(&chord, 0..chord.len(), 0, 1920, 480, common_time()).is_empty());

    let overlap = vec![
        timed_note(0, 60, 1, 0, 0, 360),
        timed_note(1, 62, 1, 0, 240, 480),
        timed_note(2, 64, 1, 0, 480, 720),
    ];
    assert!(beam_groups(&overlap, 0..overlap.len(), 0, 1920, 480, common_time()).is_empty());

    let ambiguous = vec![
        timed_note(0, 60, 1, 0, 0, 240),
        timed_note(1, 62, 2, 0, 240, 480),
    ];
    assert!(beam_groups(&ambiguous, 0..ambiguous.len(), 0, 1920, 480, common_time()).is_empty());

    let dotted = vec![
        timed_note(0, 60, 1, 0, 0, 360),
        timed_note(1, 62, 1, 0, 360, 600),
    ];
    assert!(beam_groups(&dotted, 0..dotted.len(), 0, 1920, 480, common_time()).is_empty());

    let gap = vec![
        timed_note(0, 60, 1, 0, 0, 240),
        timed_note(1, 62, 1, 0, 300, 540),
    ];
    assert!(beam_groups(&gap, 0..gap.len(), 0, 1920, 480, common_time()).is_empty());
}

#[test]
fn explicit_musicxml_voices_do_not_share_beams_and_staff_wins_over_pitch() {
    let mut first = timed_note(0, 76, 0, 0, 0, 240);
    first.notation_lane = Some(crate::midi::NotationLane {
        part_id: 0,
        voice_id: 1,
        staff: 1,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    let mut second = timed_note(1, 55, 0, 0, 240, 480);
    second.notation_lane = Some(crate::midi::NotationLane {
        part_id: 0,
        voice_id: 2,
        staff: 1,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    assert!(beam_groups(&[first.clone(), second], 0..2, 0, 1_920, 480, common_time()).is_empty());

    let mut another_part = timed_note(1, 55, 0, 0, 240, 480);
    another_part.notation_lane = Some(crate::midi::NotationLane {
        part_id: 1,
        voice_id: 1,
        staff: 1,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    assert!(
        beam_groups(
            &[first.clone(), another_part],
            0..2,
            0,
            1_920,
            480,
            common_time()
        )
        .is_empty()
    );

    let mut bass_staff_high_note = first;
    bass_staff_high_note.notation_lane = Some(crate::midi::NotationLane {
        part_id: 0,
        voice_id: 1,
        staff: 2,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    assert!(!note_treble_staff(&bass_staff_high_note));
}

#[test]
fn musicxml_part_staves_are_stacked_in_part_order() {
    let mut first = timed_note(0, 60, 0, 0, 0, 240);
    first.notation_lane = Some(crate::midi::NotationLane {
        part_id: 0,
        voice_id: 1,
        staff: 1,
        staff_count: 3,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    let mut second = timed_note(1, 67, 1, 0, 0, 240);
    second.notation_lane = Some(crate::midi::NotationLane {
        part_id: 1,
        voice_id: 1,
        staff: 1,
        staff_count: 1,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    let (slots, count) = notation_staff_layout(&[first, second]);
    assert_eq!(count, 4);
    assert_eq!(slots.get(&(0, 1)), Some(&1));
    assert_eq!(slots.get(&(0, 3)), Some(&3));
    assert_eq!(slots.get(&(1, 1)), Some(&4));
}

#[test]
fn musicxml_clef_line_and_octave_change_define_staff_pitch_anchor() {
    let clef_note = |sign, line, octave_change| crate::midi::ScoreNoteTiming {
        notation_lane: Some(crate::midi::NotationLane {
            part_id: 0,
            voice_id: 1,
            staff: 3,
            staff_count: 3,
            clef: Some(crate::midi::NotationClef {
                sign,
                line,
                octave_change,
            }),
            key_signature: None,
            pitch_spelling: None,
        }),
        ..timed_note(0, 60, 0, 0, 0, 240)
    };
    let treble = clef_note(1, 2, 0);
    let bass = clef_note(2, 4, 0);
    let alto = clef_note(3, 3, 0);
    let octave_treble = clef_note(1, 2, 1);
    assert_eq!(note_staff_reference(&treble), (2, 4)); // E4 bottom line
    assert_eq!(note_staff_reference(&bass), (4, 2)); // G2 bottom line
    assert_eq!(note_staff_reference(&alto), (3, 3)); // F3 bottom line
    assert_eq!(spell_pitch_from_bottom(60, 0, 2, 4).staff_steps, -2);
    assert_eq!(spell_pitch_from_bottom(60, 0, 4, 2).staff_steps, 10);
    assert_eq!(spell_pitch_from_bottom(60, 0, 3, 3).staff_steps, 4);
    assert_eq!(note_staff_reference(&octave_treble), (2, 5));
}

#[test]
fn cairo_score_uses_musicxml_clef_for_note_position_and_label() {
    fn render(clef: crate::midi::NotationClef) -> Vec<u8> {
        let note = crate::midi::ScoreNoteTiming {
            notation_lane: Some(crate::midi::NotationLane {
                part_id: 0,
                voice_id: 1,
                staff: 1,
                staff_count: 1,
                clef: Some(clef),
                key_signature: None,
                pitch_spelling: None,
            }),
            ..timed_note(0, 60, 0, 0, 0, 240)
        };
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![note],
            note_prefix_max_end: vec![240],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![common_time()],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 190).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 285.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }

    let treble = render(crate::midi::NotationClef {
        sign: 1,
        line: 2,
        octave_change: 0,
    });
    let bass = render(crate::midi::NotationClef {
        sign: 2,
        line: 4,
        octave_change: 0,
    });
    assert_ne!(treble, bass, "clef changes the Cairo score pixels");
}

#[test]
fn explicit_musicxml_staff_changes_the_rendered_note_position() {
    fn render(notation_lane: Option<crate::midi::NotationLane>) -> Vec<u8> {
        let mut note = timed_note(0, 76, 0, 0, 0, 240);
        note.notation_lane = notation_lane;
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![note],
            note_prefix_max_end: vec![240],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![common_time()],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 285.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }

    let inferred = render(None);
    let explicit_bass = render(Some(crate::midi::NotationLane {
        part_id: 0,
        voice_id: 1,
        staff: 2,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    }));
    // Note origin: panel x (5) + 48 (clef and inset, no key signature).
    let center = (64 * 300 + 53) * 4;
    assert_ne!(
        &inferred[center..center + 3],
        &explicit_bass[center..center + 3],
        "a high note assigned to MusicXML staff 2 must move to the bass staff"
    );
}

#[test]
fn declared_third_staff_is_drawn_even_when_it_has_no_note_in_the_measure() {
    let note = crate::midi::ScoreNoteTiming {
        notation_lane: Some(crate::midi::NotationLane {
            part_id: 0,
            voice_id: 1,
            staff: 1,
            staff_count: 3,
            clef: None,
            key_signature: None,
            pitch_spelling: None,
        }),
        ..timed_note(0, 60, 0, 0, 0, 240)
    };
    let score = crate::midi::ScoreTiming {
        ppq: 480,
        notes: vec![note],
        note_prefix_max_end: vec![240],
        rests: vec![],
        tempos: vec![crate::midi::TempoPoint {
            tick: 0,
            microseconds_per_quarter: 500_000,
        }],
        meters: vec![common_time()],
        key_signatures: vec![],
        notation_key_signatures: vec![],
    };
    let mut surface =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 280).unwrap();
    {
        let ctx = Context::new(&surface).unwrap();
        draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 285.0, 1.0);
    }
    surface.flush();
    let pixels = surface.data().unwrap();
    let pixel = |x: usize, y: usize| {
        let index = (y * 300 + x) * 4;
        &pixels[index..index + 3]
    };
    let staff_line = pixel(100, 211);
    let panel_background = pixel(100, 207);
    assert_ne!(
        staff_line, panel_background,
        "third staff line must be visible"
    );
    assert_ne!(
        staff_line,
        pixel(100, 218),
        "third staff line is drawn inside the panel, with background below"
    );
}

#[test]
fn treble_staff_positions_are_correct() {
    assert_eq!(
        placement(60),
        Placement {
            staff_steps: -2,
            sharp: false
        }
    ); // C4 ledger line
    assert_eq!(
        placement(64),
        Placement {
            staff_steps: 0,
            sharp: false
        }
    ); // E4 bottom line
    assert_eq!(
        placement(66),
        Placement {
            staff_steps: 1,
            sharp: true
        }
    ); // F#4
    assert_eq!(
        placement(67),
        Placement {
            staff_steps: 2,
            sharp: false
        }
    ); // G4
    assert_eq!(
        placement(69),
        Placement {
            staff_steps: 3,
            sharp: false
        }
    ); // A4
    assert_eq!(
        placement(72),
        Placement {
            staff_steps: 5,
            sharp: false
        }
    ); // C5
    assert_eq!(
        placement(77),
        Placement {
            staff_steps: 8,
            sharp: false
        }
    ); // F5 top line
}

#[test]
fn sheet_size_cycles_through_resource_slider_values() {
    assert_eq!(SHEET_POINTS, [16, 24, 32, 40, 48, 56, 64]);
    assert_eq!(DEFAULT_SHEET_SIZE, 32);
    assert_eq!(sheet_scale(DEFAULT_SHEET_SIZE), 1.);
    for (index, &points) in SHEET_POINTS.iter().enumerate() {
        assert_eq!(
            next_sheet_size(points),
            SHEET_POINTS[(index + 1) % SHEET_POINTS.len()]
        );
        assert_eq!(sheet_size_from_fraction(index as f64 / 6.), points);
    }
    assert_eq!(sheet_size_from_fraction(-1.), 16);
    assert_eq!(sheet_size_from_fraction(2.), 64);
    assert_eq!(sheet_scale(37), 37. / 32.);
    assert_eq!(next_sheet_size(37), 40);
}

#[test]
fn sheet_size_preferences_keep_exact_points_and_refuse_corrupt_data() {
    let dir = std::env::temp_dir().join(format!("osyn-notation-prefs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notation-prefs.tsv");
    assert_eq!(SizePreference::load(&path), SizePreference(32));
    for points in 16..=64 {
        SizePreference(points).save(&path).unwrap();
        assert_eq!(SizePreference::load(&path), SizePreference(points));
    }
    assert!(SizePreference(65).save(&path).is_err());
    assert_eq!(SizePreference::load(&path), SizePreference(64));
    let corrupt = "OSNOTATION2\tpoints=40\n";
    std::fs::write(&path, corrupt).unwrap();
    assert_eq!(SizePreference::load(&path), SizePreference(32));
    assert!(SizePreference(48).save(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), corrupt);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn midi_pitch_spelling_uses_key_signature_and_staff_position() {
    assert_eq!(
        spell_pitch_from_bottom(66, 1, 2, 4),
        Spelling {
            letter: 3,
            octave: 4,
            staff_steps: 1,
            alteration: 1,
        }
    ); // F sharp in G major
    assert_eq!(
        spell_pitch_from_bottom(70, -1, 2, 4),
        Spelling {
            letter: 6,
            octave: 4,
            staff_steps: 4,
            alteration: -1,
        }
    ); // B flat in F major
    assert_eq!(spell_pitch_from_bottom(71, -1, 2, 4).alteration, 0); // natural B needs ♮
    assert_eq!(key_alteration(6, -1), -1);
    assert_eq!(key_alteration(6, 1), 0);
    assert_eq!(spell_pitch_from_bottom(61, -5, 2, 4).letter, 1); // D flat in D-flat major
    assert_eq!(key_alteration(1, -5), -1);
    let c_flat = spell_pitch_from_bottom(71, -7, 2, 4);
    assert_eq!(
        (c_flat.letter, c_flat.octave, c_flat.alteration),
        (0, 5, -1)
    );
    let b_sharp = spell_pitch_from_bottom(72, 7, 2, 4);
    assert_eq!(
        (b_sharp.letter, b_sharp.octave, b_sharp.alteration),
        (6, 4, 1)
    );
    assert_eq!(spell_pitch_from_bottom(53, 0, 4, 2).staff_steps, 6); // F3 in bass clef
}
#[test]
fn local_accidentals_apply_until_the_measure_resets() {
    let mut measure = BTreeMap::new();
    let f_sharp = spell_pitch_from_bottom(66, 0, 2, 4);
    let f_natural = spell_pitch_from_bottom(65, 0, 2, 4);
    assert_eq!(
        consume_accidental(&mut measure, 1, f_sharp, 0),
        Some(Accidental::Sharp)
    );
    assert_eq!(consume_accidental(&mut measure, 1, f_sharp, 0), None);
    assert_eq!(
        consume_accidental(&mut measure, 1, f_natural, 0),
        Some(Accidental::Natural)
    );
    assert_eq!(
        consume_accidental(&mut measure, 1, f_sharp, 0),
        Some(Accidental::Sharp)
    );
    measure.clear();
    assert_eq!(
        consume_accidental(&mut measure, 1, f_sharp, 0),
        Some(Accidental::Sharp)
    );
}

#[test]
fn native_note_duration_uses_ceiling_and_clamps() {
    for (duration, canonical) in [
        (0, 120),
        (1, 120),
        (119, 120),
        (120, 120),
        (121, 240),
        (239, 240),
        (240, 240),
        (241, 360),
        (360, 360),
        (361, 480),
        (479, 480),
        (480, 480),
        (481, 720),
        (720, 720),
        (721, 960),
        (960, 960),
        (961, 1440),
        (1440, 1440),
        (1441, 1920),
        (1920, 1920),
        (9999, 1920),
    ] {
        assert_eq!(
            native_note_glyph(duration, 480),
            note_glyph(canonical, 480),
            "{duration}"
        );
    }
    assert_eq!(native_note_glyph(1, 1), note_glyph(1, 1));
    assert_eq!(native_note_glyph(0, 1), note_glyph(1, 4));
    assert_eq!(native_note_glyph(1, 0), None);
}

#[test]
fn note_glyph_uses_only_exact_standard_durations() {
    assert_eq!(
        note_glyph(1920, 480),
        Some(NoteGlyph {
            hollow_head: true,
            stem: false,
            flags: 0,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(1440, 480),
        Some(NoteGlyph {
            hollow_head: true,
            stem: true,
            flags: 0,
            dotted: true
        })
    );
    assert_eq!(
        note_glyph(960, 480),
        Some(NoteGlyph {
            hollow_head: true,
            stem: true,
            flags: 0,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(720, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 0,
            dotted: true
        })
    );
    assert_eq!(
        note_glyph(480, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 0,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(360, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 1,
            dotted: true
        })
    );
    assert_eq!(
        note_glyph(240, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 1,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(180, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 2,
            dotted: true
        })
    );
    assert_eq!(
        note_glyph(120, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 2,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(90, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 3,
            dotted: true
        })
    );
    assert_eq!(
        note_glyph(60, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 3,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(45, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 4,
            dotted: true
        })
    );
    assert_eq!(
        note_glyph(30, 480),
        Some(NoteGlyph {
            hollow_head: false,
            stem: true,
            flags: 4,
            dotted: false
        })
    );
    assert_eq!(
        note_glyph(479, 480),
        None,
        "nonstandard durations must not be rounded"
    );
    assert_eq!(note_glyph(0, 480), None);
    assert_eq!(note_glyph(480, 0), None);
    assert_eq!(note_glyph(384, 96), note_glyph(1920, 480));
}

#[test]
fn rest_glyphs_share_exact_duration_classes_without_rounding() {
    assert_eq!(
        rest_glyph(1920, 480),
        Some(RestGlyph {
            kind: RestKind::Whole,
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(960, 480),
        Some(RestGlyph {
            kind: RestKind::Half,
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(480, 480),
        Some(RestGlyph {
            kind: RestKind::Quarter,
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(240, 480),
        Some(RestGlyph {
            kind: RestKind::Flagged(1),
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(120, 480),
        Some(RestGlyph {
            kind: RestKind::Flagged(2),
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(60, 480),
        Some(RestGlyph {
            kind: RestKind::Flagged(3),
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(30, 480),
        Some(RestGlyph {
            kind: RestKind::Flagged(4),
            dotted: false
        })
    );
    assert_eq!(
        rest_glyph(720, 480),
        Some(RestGlyph {
            kind: RestKind::Quarter,
            dotted: true
        })
    );
    assert_eq!(rest_glyph(479, 480), None);
}

#[test]
fn note_glyph_rendering_distinguishes_whole_and_quarter_notes() {
    fn render(glyph: NoteGlyph) -> Vec<u8> {
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 64, 64).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            ctx.set_source_rgb(1.0, 1.0, 1.0);
            draw_note_glyph(&ctx, 32.0, 32.0, glyph, true, 0, PREVIEW_PALETTE.paper);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }
    let whole = render(note_glyph(1920, 480).unwrap());
    let quarter = render(note_glyph(480, 480).unwrap());
    assert_ne!(whole, quarter);
}

#[test]
fn contiguous_eighth_notes_render_a_shared_beam() {
    fn render(second_track: u16) -> Vec<u8> {
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![
                timed_note(0, 64, 1, 0, 0, 240),
                timed_note(1, 65, second_track, 0, 240, 480),
            ],
            note_prefix_max_end: vec![240, 480],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![common_time()],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 285.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }

    let beamed = render(1);
    let separate_lanes = render(2);
    let stride = 300 * 4;
    let center_beam_pixel = (44 * stride) + 62 * 4;
    assert_ne!(
        &beamed[center_beam_pixel..center_beam_pixel + 3],
        &separate_lanes[center_beam_pixel..center_beam_pixel + 3],
        "same-track eighths should paint a beam between their stems"
    );
}

#[test]
fn global_silence_is_drawn_as_a_rest_on_the_grand_staff() {
    let score = crate::midi::ScoreTiming {
        ppq: 480,
        notes: vec![
            crate::midi::ScoreNoteTiming {
                pitch: 60,
                channel: 0,
                track: 0,
                start_tick: 0,
                end_tick: 480,
                source_order: (0, Some(1)),
                notation_lane: None,
            },
            crate::midi::ScoreNoteTiming {
                pitch: 67,
                channel: 0,
                track: 0,
                start_tick: 960,
                end_tick: 1440,
                source_order: (2, Some(3)),
                notation_lane: None,
            },
        ],
        note_prefix_max_end: vec![480, 1440],
        rests: vec![crate::midi::ScoreRestTiming {
            start_tick: 480,
            end_tick: 960,
        }],
        tempos: vec![crate::midi::TempoPoint {
            tick: 0,
            microseconds_per_quarter: 500_000,
        }],
        meters: vec![crate::midi::MeterPoint {
            tick: 0,
            numerator: 4,
            denominator: 4,
        }],
        key_signatures: vec![],
        notation_key_signatures: vec![],
    };
    fn render(score: &crate::midi::ScoreTiming) -> Vec<u8> {
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, score, 0.0, 5.0, 4.0, 285.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }
    let with_rest = render(&score);
    let mut without_rest = score;
    without_rest.rests.clear();
    assert_ne!(with_rest, render(&without_rest));
}

#[test]
fn hollow_notehead_masks_the_staff_line_behind_it() {
    let mut surface =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 64, 64).unwrap();
    {
        let ctx = Context::new(&surface).unwrap();
        ctx.set_source_rgb(0.025, 0.06, 0.095);
        let _ = ctx.paint();
        ctx.set_source_rgb(0.95, 0.78, 0.37);
        stroke(&ctx, 8.0, 32.0, 56.0, 32.0);
        draw_note_glyph(
            &ctx,
            32.0,
            32.0,
            note_glyph(1920, 480).unwrap(),
            true,
            0,
            PREVIEW_PALETTE.paper,
        );
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let pixels = surface.data().unwrap();
    let pixel = |x: usize| {
        let i = 32 * stride + x * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    };
    assert_eq!(
        pixel(32),
        pixel(5),
        "open notehead must break the staff line"
    );
}

#[test]
fn stave_rendering_works_without_a_window() {
    let surface = gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    let ctx = Context::new(&surface).unwrap();
    draw_staff(&ctx, &[60, 64, 66, 72, 84], 5., 4., 285.);
    assert!(ctx.status().is_ok());
}

#[test]
fn rhythmic_measure_rendering_uses_timed_notes_without_a_window() {
    let surface = gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    let ctx = Context::new(&surface).unwrap();
    let score = crate::midi::ScoreTiming {
        ppq: 480,
        notes: vec![crate::midi::ScoreNoteTiming {
            pitch: 60,
            channel: 0,
            track: 0,
            start_tick: 0,
            end_tick: 480,
            source_order: (0, Some(1)),
            notation_lane: None,
        }],
        note_prefix_max_end: vec![480],
        rests: vec![],
        tempos: vec![crate::midi::TempoPoint {
            tick: 0,
            microseconds_per_quarter: 500_000,
        }],
        meters: vec![crate::midi::MeterPoint {
            tick: 0,
            numerator: 4,
            denominator: 4,
        }],
        key_signatures: vec![crate::midi::KeySignaturePoint {
            tick: 0,
            track: 0,
            sharps_flats: 2,
            minor: false,
            source_order: 0,
        }],
        notation_key_signatures: vec![],
    };
    draw_score_measure(&ctx, &score, 0.25, 5.0, 4.0, 285.0, 1.0);
    assert!(ctx.status().is_ok());
}

#[test]
fn sustained_note_is_drawn_into_the_following_measure() {
    let score = crate::midi::ScoreTiming {
        ppq: 480,
        notes: vec![crate::midi::ScoreNoteTiming {
            pitch: 64,
            channel: 0,
            track: 0,
            start_tick: 0,
            end_tick: 2_400,
            source_order: (0, Some(1)),
            notation_lane: None,
        }],
        note_prefix_max_end: vec![2_400],
        rests: vec![],
        tempos: vec![crate::midi::TempoPoint {
            tick: 0,
            microseconds_per_quarter: 500_000,
        }],
        meters: vec![crate::midi::MeterPoint {
            tick: 0,
            numerator: 4,
            denominator: 4,
        }],
        key_signatures: vec![],
        notation_key_signatures: vec![],
    };
    fn pixel(score: &crate::midi::ScoreTiming, x: usize, y: usize) -> [u8; 4] {
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, score, 2.5, 5.0, 4.0, 285.0, 1.0);
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let bytes = surface.data().unwrap();
        let index = y * stride + x * 4;
        [
            bytes[index],
            bytes[index + 1],
            bytes[index + 2],
            bytes[index + 3],
        ]
    }
    // 10 px into the measure body, after the clef/inset origin.
    let with_continuation = pixel(&score, 60, 69);
    let mut silent = score;
    silent.notes.clear();
    silent.note_prefix_max_end.clear();
    let without_note = pixel(&silent, 60, 69);
    assert_ne!(
        with_continuation, without_note,
        "the sustained-note continuation should cross the next measure"
    );
}

#[test]
fn key_signature_changes_the_rendered_measure() {
    let score = crate::midi::ScoreTiming {
        ppq: 480,
        notes: vec![crate::midi::ScoreNoteTiming {
            pitch: 71,
            channel: 0,
            track: 0,
            start_tick: 0,
            end_tick: 240,
            source_order: (0, Some(1)),
            notation_lane: None,
        }],
        note_prefix_max_end: vec![240],
        rests: vec![],
        tempos: vec![crate::midi::TempoPoint {
            tick: 0,
            microseconds_per_quarter: 500_000,
        }],
        meters: vec![crate::midi::MeterPoint {
            tick: 0,
            numerator: 4,
            denominator: 4,
        }],
        key_signatures: vec![crate::midi::KeySignaturePoint {
            tick: 0,
            track: 0,
            sharps_flats: -3,
            minor: false,
            source_order: 0,
        }],
        notation_key_signatures: vec![],
    };
    let mut keyed =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    let keyed_context = Context::new(&keyed).unwrap();
    draw_score_measure(&keyed_context, &score, 0.0, 5.0, 4.0, 285.0, 1.0);
    drop(keyed_context);
    keyed.flush();
    let keyed_pixels = keyed.data().unwrap().to_vec();

    let mut unkeyed_score = score.clone();
    unkeyed_score.key_signatures.clear();
    let mut unkeyed =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    let unkeyed_context = Context::new(&unkeyed).unwrap();
    draw_score_measure(&unkeyed_context, &unkeyed_score, 0.0, 5.0, 4.0, 285.0, 1.0);
    drop(unkeyed_context);
    unkeyed.flush();
    assert_ne!(keyed_pixels, unkeyed.data().unwrap().to_vec());
}

#[test]
fn staff_specific_musicxml_keys_change_the_rendered_measure() {
    fn render(lower_key: i8) -> Vec<u8> {
        let lane = |staff, sign, fifths| crate::midi::NotationLane {
            part_id: 0,
            voice_id: 1,
            staff,
            staff_count: 2,
            clef: Some(crate::midi::NotationClef {
                sign,
                line: if sign == 1 { 2 } else { 4 },
                octave_change: 0,
            }),
            key_signature: Some(crate::midi::NotationKeySignature {
                sharps_flats: fifths,
                minor: false,
            }),
            pitch_spelling: None,
        };
        let notes = vec![
            crate::midi::ScoreNoteTiming {
                pitch: 71,
                channel: 0,
                track: 1,
                start_tick: 0,
                end_tick: 480,
                source_order: (0, Some(1)),
                notation_lane: Some(lane(1, 1, -2)),
            },
            crate::midi::ScoreNoteTiming {
                pitch: 71,
                channel: 0,
                track: 1,
                start_tick: 480,
                end_tick: 960,
                source_order: (1, Some(2)),
                notation_lane: Some(lane(2, 2, lower_key)),
            },
        ];
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            note_prefix_max_end: notes.iter().map(|note| note.end_tick).collect(),
            notes,
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![crate::midi::MeterPoint {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 420, 260).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 400.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }
    assert_ne!(render(3), render(-2));
}

#[test]
fn musicxml_key_change_is_drawn_at_its_measure_tick() {
    let key = |fifths| crate::midi::NotationKeySignature {
        sharps_flats: fifths,
        minor: false,
    };
    let note = crate::midi::ScoreNoteTiming {
        pitch: 71,
        channel: 0,
        track: 1,
        start_tick: 0,
        end_tick: 240,
        source_order: (0, Some(1)),
        notation_lane: Some(crate::midi::NotationLane {
            part_id: 0,
            voice_id: 1,
            staff: 1,
            staff_count: 1,
            clef: Some(crate::midi::NotationClef {
                sign: 1,
                line: 2,
                octave_change: 0,
            }),
            key_signature: Some(key(-2)),
            pitch_spelling: None,
        }),
    };
    let render = |include_change: bool, location, change_tick| {
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![note.clone()],
            note_prefix_max_end: vec![240],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![crate::midi::MeterPoint {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
            key_signatures: vec![],
            notation_key_signatures: std::iter::once(crate::midi::NotationKeySignaturePoint {
                tick: 0,
                part_id: 0,
                staff: 1,
                key_signature: Some(key(-2)),
                key_shape: None,
                cancel_fifths: None,
                cancel_location: crate::midi::NotationCancelLocation::Left,
                source_order: 0,
            })
            .chain(
                include_change.then_some(crate::midi::NotationKeySignaturePoint {
                    tick: change_tick,
                    part_id: 0,
                    staff: 1,
                    key_signature: Some(key(3)),
                    key_shape: None,
                    cancel_fifths: Some(-2),
                    cancel_location: location,
                    source_order: 1,
                }),
            )
            .collect(),
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 420, 160).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 400.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    };
    let left = render(true, crate::midi::NotationCancelLocation::Left, 960);
    let right = render(true, crate::midi::NotationCancelLocation::Right, 960);
    let before_barline_mid = render(
        true,
        crate::midi::NotationCancelLocation::BeforeBarline,
        960,
    );
    assert_ne!(
        left,
        render(false, crate::midi::NotationCancelLocation::Left, 960)
    );
    assert_ne!(left, right);
    assert_eq!(left, before_barline_mid);
    assert_ne!(
        render(
            true,
            crate::midi::NotationCancelLocation::BeforeBarline,
            1920,
        ),
        render(false, crate::midi::NotationCancelLocation::Left, 1920)
    );
}

#[test]
fn musicxml_nontraditional_key_and_octave_are_drawn() {
    fn render(octave: Option<i8>) -> Vec<u8> {
        let note = crate::midi::ScoreNoteTiming {
            pitch: 60,
            channel: 0,
            track: 1,
            start_tick: 0,
            end_tick: 240,
            source_order: (0, Some(1)),
            notation_lane: Some(crate::midi::NotationLane {
                part_id: 0,
                voice_id: 1,
                staff: 1,
                staff_count: 1,
                clef: None,
                key_signature: None,
                pitch_spelling: None,
            }),
        };
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![note],
            note_prefix_max_end: vec![240],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![crate::midi::MeterPoint {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
            key_signatures: vec![],
            notation_key_signatures: vec![crate::midi::NotationKeySignaturePoint {
                tick: 0,
                part_id: 0,
                staff: 1,
                key_signature: None,
                key_shape: Some(crate::midi::NotationKeyShape {
                    elements: vec![crate::midi::NotationKeyElement {
                        step: 3,
                        alter: "1.5".to_owned(),
                        octave,
                        accidental: Some("quarter-sharp".to_owned()),
                        smufl: None,
                    }],
                    cancelled_elements: vec![],
                }),
                cancel_fifths: None,
                cancel_location: crate::midi::NotationCancelLocation::Left,
                source_order: 0,
            }],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 420, 180).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 400.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }
    assert_ne!(render(Some(4)), render(Some(5)));
}

#[test]
fn written_musicxml_spelling_uses_custom_key_alteration_and_staff_step() {
    fn render(use_written_spelling: bool) -> Vec<u8> {
        let note = crate::midi::ScoreNoteTiming {
            pitch: 66,
            channel: 0,
            track: 1,
            start_tick: 0,
            end_tick: 240,
            source_order: (0, Some(1)),
            notation_lane: Some(crate::midi::NotationLane {
                part_id: 0,
                voice_id: 1,
                staff: 1,
                staff_count: 1,
                clef: None,
                key_signature: None,
                pitch_spelling: use_written_spelling.then_some(
                    crate::midi::NotationPitchSpelling {
                        step: 4,
                        alter: -1,
                        octave: 4,
                        accidental: None,
                        accidental_smufl: None,
                    },
                ),
            }),
        };
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![note],
            note_prefix_max_end: vec![240],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![crate::midi::MeterPoint {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
            key_signatures: vec![],
            notation_key_signatures: vec![crate::midi::NotationKeySignaturePoint {
                tick: 0,
                part_id: 0,
                staff: 1,
                key_signature: None,
                key_shape: Some(crate::midi::NotationKeyShape {
                    elements: vec![crate::midi::NotationKeyElement {
                        step: 4,
                        alter: "-1".to_owned(),
                        octave: None,
                        accidental: Some("flat".to_owned()),
                        smufl: None,
                    }],
                    cancelled_elements: vec![],
                }),
                cancel_fifths: None,
                cancel_location: crate::midi::NotationCancelLocation::Left,
                source_order: 0,
            }],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 500, 180).unwrap();
        {
            let context = Context::new(&surface).unwrap();
            draw_score_measure(&context, &score, 0.0, 5.0, 4.0, 480.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }

    assert_ne!(
        render(true),
        render(false),
        "G-flat must retain its written staff position and obey the custom key"
    );
}

#[test]
fn explicit_musicxml_accidental_is_drawn_even_when_inference_would_omit_it() {
    fn render(explicit: bool) -> Vec<u8> {
        let note = crate::midi::ScoreNoteTiming {
            pitch: 60,
            channel: 0,
            track: 1,
            start_tick: 0,
            end_tick: 240,
            source_order: (0, Some(1)),
            notation_lane: Some(crate::midi::NotationLane {
                part_id: 0,
                voice_id: 1,
                staff: 1,
                staff_count: 1,
                clef: None,
                key_signature: None,
                pitch_spelling: Some(crate::midi::NotationPitchSpelling {
                    step: 0,
                    alter: 0,
                    octave: 4,
                    accidental: explicit.then(|| "natural".to_owned()),
                    accidental_smufl: None,
                }),
            }),
        };
        let score = crate::midi::ScoreTiming {
            ppq: 480,
            notes: vec![note],
            note_prefix_max_end: vec![240],
            rests: vec![],
            tempos: vec![crate::midi::TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000,
            }],
            meters: vec![common_time()],
            key_signatures: vec![],
            notation_key_signatures: vec![],
        };
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
        {
            let ctx = Context::new(&surface).unwrap();
            draw_score_measure(&ctx, &score, 0.0, 5.0, 4.0, 285.0, 1.0);
        }
        surface.flush();

        surface.data().unwrap().to_vec()
    }
    assert_ne!(render(false), render(true));
}

#[test]
fn preview_draws_a_bass_staff_for_low_notes() {
    let mut surface =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    {
        let ctx = Context::new(&surface).unwrap();
        draw_staff(&ctx, &[48, 64], 5., 4., 285.);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    let brightness = |x: usize, y: usize| -> u32 {
        let i = y * stride + x * 4;
        u32::from(data[i]) + u32::from(data[i + 1]) + u32::from(data[i + 2])
    };
    assert!(
        brightness(30, 139) > brightness(30, 137) + 30,
        "the lower staff must have a visible bottom line"
    );
}

#[test]
fn simultaneous_notes_are_vertically_aligned_on_their_staff() {
    let mut surface =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    {
        let ctx = Context::new(&surface).unwrap();
        draw_staff(&ctx, &[64, 67], 5., 4., 285.);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    for y in [61, 69] {
        let i = y * stride + 161 * 4;
        assert!(
            data[i + 2] > data[i] + 40,
            "missing chord notehead at y={y}"
        );
    }
    assert_eq!(bass_steps(43), 0); // G2, bottom bass line.
    assert_eq!(bass_steps(48), 3); // C3, second bass space.
    assert_eq!(bass_steps(59), 9); // B3, above the bass staff.
}

#[test]
fn neighbouring_chord_notes_have_separate_noteheads() {
    let mut surface =
        gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 180).unwrap();
    {
        let ctx = Context::new(&surface).unwrap();
        draw_staff(&ctx, &[64, 65], 5., 4., 285.);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().unwrap();
    for (x, y) in [(161, 69), (173, 65)] {
        let i = y * stride + x * 4;
        assert!(data[i + 2] > data[i] + 40, "missing notehead at {x},{y}");
    }
}
