// SPDX-License-Identifier: AGPL-3.0-only
//! Regression tests.

use super::*;
fn file(tracks: &[&[u8]], format: u16) -> Vec<u8> {
    file_with_division(tracks, format, 480)
}
fn file_with_division(tracks: &[&[u8]], format: u16, division: u16) -> Vec<u8> {
    let mut b = b"MThd\0\0\0\x06".to_vec();
    b.extend_from_slice(&format.to_be_bytes());
    b.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    b.extend_from_slice(&division.to_be_bytes());
    for t in tracks {
        b.extend_from_slice(b"MTrk");
        b.extend_from_slice(&(t.len() as u32).to_be_bytes());
        b.extend_from_slice(t);
    }
    b
}

#[test]
fn audit_regression_metadata_only_matches_full_parser_and_budgets() {
    let track1 = b"\0\xff\x03\x04Name\0\xff\x02\x03(c)\0\xff\x01\x03one\0\x90\x3c\x64\x60\x80\x3c\0\0\xff\x06\x04mark\0\xff\x2f\0";
    let track2 = b"\0\xff\x04\x05Piano\0\xff\x05\x03two\0\xff\x07\x03cue\0\xff\x2f\0";
    let bytes = file(&[track1, track2], 1);
    let full = parse(&bytes, "test").unwrap();
    let mut expected = full.metadata;
    for track in &mut expected {
        track.marker_events.clear();
        track.key_signatures.clear();
    }
    assert_eq!(parse_metadata(&bytes).unwrap(), expected);
    let (_, _, _, events) = parse_events(&bytes, true).unwrap();
    assert!(
        events
            .iter()
            .all(|event| matches!(event.kind, Kind::Metadata { .. }))
    );
    let malformed = file(&[&[0, 0x90, 255, 1]], 0);
    assert!(parse_metadata(&malformed).is_err());
    let mut budget = EventBudget::new(false);
    budget.weight = MAX_EVENT_BYTES - 1;
    let mut events = Vec::new();
    assert!(
        track_events(track1, 0, 0, &mut budget, &mut events)
            .unwrap_err()
            .is_resource_limit()
    );
    assert!(events.is_empty());
    let mut budget = EventBudget::new(true);
    budget.retained = MAX_INDEX_EVENT_BYTES - 1;
    assert!(
        track_events(track1, 0, 0, &mut budget, &mut events)
            .unwrap_err()
            .is_resource_limit()
    );
    let mut budget = EventBudget::new(false);
    budget.order = MAX_EVENTS;
    assert!(
        track_events(track1, 0, 0, &mut budget, &mut events)
            .unwrap_err()
            .is_resource_limit()
    );
    let mut huge = vec![0, 0xff, 1];
    // 4 MiB + 1 in SMF's variable-length encoding.
    huge.extend_from_slice(&[0x82, 0x80, 0x80, 0x01]);
    huge.resize(huge.len() + MAX_SINGLE_PAYLOAD + 1, b'a');
    let bytes = file(&[&huge], 0);
    assert!(parse_metadata(&bytes).unwrap_err().is_resource_limit());
    assert!(parse(&bytes, "large").unwrap_err().is_resource_limit());
}

#[test]
fn measure_grid_restarts_at_meter_changes_and_keeps_the_last_measure() {
    // 4/4 at 120 BPM, a 6/8 change after one and a half measures, and an
    // end of track halfway through the second 6/8 measure.
    let t = &[
        0, 0xff, 0x58, 4, 4, 2, 24, 8, 0x96, 0x40, 0xff, 0x58, 4, 6, 3, 24, 8, 0x90, 0x70, 0xff,
        0x2f, 0,
    ];
    let bytes = file(&[t], 0);
    let measures = measure_grid(&bytes).unwrap();
    let summary = measures
        .iter()
        .map(|m| (m.start, m.end, m.numerator, m.denominator))
        .collect::<Vec<_>>();
    let expected = [
        (0., 2., 4, 4),
        (2., 3., 4, 4),
        (3., 4.5, 6, 8),
        (4.5, 6., 6, 8),
    ];
    assert_eq!(summary.len(), expected.len(), "{summary:?}");
    for (got, want) in summary.iter().zip(expected) {
        assert!(
            (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9,
            "{summary:?}"
        );
        assert_eq!((got.2, got.3), (want.2, want.3));
    }
    let smpte = file_with_division(&[&[0, 0xff, 0x2f, 0]], 0, 0xe728);
    assert!(measure_grid(&smpte).unwrap().is_empty());
}
#[test]
fn smpte_timebase_loads_notes_at_fixed_wall_clock_rate() {
    // -25 fps, 40 ticks/frame = 1000 ticks/second. A tempo event halfway
    // through must not change the timing of SMPTE-stamped MIDI events.
    let track = &[
        0, 0x90, 60, 100, 0x83, 0x74, 0xff, 0x51, 3, 0x03, 0xd0, 0x90, 0x83, 0x74, 0x80, 60, 0, 0,
        0xff, 0x2f, 0,
    ];
    let bytes = file_with_division(&[track], 0, 0xe728);
    let song = parse(&bytes, "smpte.mid").unwrap();
    assert_eq!(song.ppq, 0, "SMPTE has no quarter-note resolution");
    assert_eq!(song.notes.len(), 1);
    assert!((song.notes[0].start - 0.).abs() < 1e-9);
    assert!((song.notes[0].end - 1.).abs() < 1e-9);
    assert!((song.duration - 1.).abs() < 1e-9);
    assert!(beat_grid(&bytes).unwrap().is_empty());
    assert!(score_timing(&bytes).unwrap().is_none());
}

#[test]
fn native_source_pairing_uses_raw_identity_and_forced_close_without_changing_playback() {
    let track = [
        0, 0x90, 60, 100, 48, 0x90, 64, 90, 72, 0x90, 60, 0, 0x82, 0x68, 0xff, 0x2f,
        0, // EOT at tick 480
    ];
    let bytes = file(&[&track], 0);
    let song = parse(&bytes, "forced.mid").unwrap();
    let (score, native) = score_timing_with_native(&bytes, &song).unwrap();
    let score = score.unwrap();
    let times = native.unwrap();
    assert_eq!(score.notes[1].end_tick, 248);
    assert_eq!(score.note_prefix_max_end[1], 248);
    assert_eq!(
        score_timing(&bytes).unwrap().unwrap().notes[1].end_tick,
        480
    );
    assert_eq!(song.notes[1].end, 0.5);
    assert_eq!(times[&song.notes[0].source_order.unwrap().0], (0, 125_000));
    assert_eq!(
        times[&song.notes[1].source_order.unwrap().0],
        (50_000, 258_333)
    );
    let mut lesson = crate::learning::Lesson::from_song(&song).unwrap();
    lesson.enable_concurrent_with_source(Some(times));
    assert!(lesson.native_source_clock_exact());
    let mut mismatched = song.clone();
    mismatched.notes[0].source_order = None;
    assert!(
        score_timing_with_native(&bytes, &mismatched)
            .unwrap()
            .1
            .is_none()
    );
}

#[test]
fn native_source_pairing_splits_isolated_channels_without_crossing_unisons() {
    let track = [
        0, 0x90, 60, 100, 48, 0x91, 60, 90, 48, 0x81, 60, 0, 48, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ];
    let bytes = file(&[&track], 0);
    let song = parse(&bytes, "isolated.mid").unwrap();
    let (score, times) = score_timing_with_native(&bytes, &song).unwrap();
    let times = times.unwrap();
    assert_eq!(times.len(), 2);
    let expected = [(0, 0, 150_000), (1, 50_000, 100_000)];
    for (channel, start, end) in expected {
        let note = song.notes.iter().find(|n| n.channel == channel).unwrap();
        assert_eq!(times[&note.source_order.unwrap().0], (start, end));
    }
    assert_eq!(score.unwrap().notes.len(), 2);
    // A shared channel and cross-track initial program now have
    // independently proved prepared track indices. Channel remapping
    // itself is intentionally not applied to the playback Song.
    let shared = [0, 0x90, 64, 100, 48, 0x80, 64, 0, 0, 0xff, 0x2f, 0];
    let program = [0, 0xc1, 10, 0, 0xff, 0x2f, 0];
    for other in [&shared[..], &program[..]] {
        let bytes = file(&[&track, other], 1);
        let song = parse(&bytes, "shared.mid").unwrap();
        let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
        for note in &song.notes {
            let expected = if note.track == 1 {
                0
            } else {
                1 + u16::from(note.channel)
            };
            assert_eq!(times.prepared_track(note), Some(expected));
        }
    }
}

#[test]
fn complex_programs_use_distinct_prepared_attacks_without_rewriting_playback() {
    // Higher program comes first in time but its prepared track comes last.
    let track = [
        0, 0xc0, 7, 0, 0x90, 60, 100, 48, 0x80, 60, 0, 0, 0xc0, 3, 0, 0x90, 64, 100, 48, 0x80, 64,
        0, 0, 0xff, 0x2f, 0,
    ];
    let bytes = file(&[&track], 0);
    let song = parse(&bytes, "programs.mid").unwrap();
    let (score, times) = score_timing_with_native(&bytes, &song).unwrap();
    let times = times.unwrap();
    assert_eq!(song.notes.len(), 2);
    assert_eq!(score.unwrap().notes.len(), 2);
    assert_eq!(times.prepared_track(&song.notes[0]), Some(1));
    assert_eq!(times.prepared_track(&song.notes[1]), Some(0));
    assert!(song.notes.iter().all(|n| n.track == 0 && n.channel == 0));
    assert_eq!(times[&song.notes[0].source_order.unwrap().0], (0, 50_000));
    assert_eq!(
        times[&song.notes[1].source_order.unwrap().0],
        (50_000, 100_000)
    );
}

// Construct real format-1 SMF events with independent absolute ticks.
fn role_test_track(events: &[(u32, &[u8])]) -> Vec<u8> {
    let mut last = 0;
    let mut bytes = Vec::new();
    for &(tick, event) in events {
        let mut delta = tick - last;
        let mut stack = [0u8; 5];
        let mut i = 4;
        stack[i] = (delta & 127) as u8;
        delta >>= 7;
        while delta != 0 {
            i -= 1;
            stack[i] = ((delta & 127) as u8) | 128;
            delta >>= 7;
        }
        bytes.extend_from_slice(&stack[i..]);
        bytes.extend_from_slice(event);
        last = tick;
    }
    bytes.extend_from_slice(&[0, 0xff, 0x2f, 0]);
    bytes
}

#[test]
fn prepared_program_color_routes_are_stable_across_mute_backing_and_reload() {
    use crate::parts::{Assignments, Hand, Part, Role};
    let a = role_test_track(&[
        (0, &[0xc0, 7]),
        (0, &[0xb0, 7, 85]),
        (0, &[0x90, 60, 100]),
        (48, &[0x80, 60, 0]),
        (48, &[0xc0, 3]),
        (48, &[0x90, 64, 100]),
        (96, &[0x80, 64, 0]),
        (96, &[0xc0, 7]),
        (96, &[0x90, 61, 100]),
        (144, &[0x80, 61, 0]),
    ]);
    let bytes = file(&[&a], 0);
    let song = parse(&bytes, "prepared-program.mid").unwrap();
    let (_, times) = score_timing_with_native(&bytes, &song).unwrap();
    let times = times.unwrap();
    let dir = std::env::temp_dir().join(format!("osyn-program-color-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut p = Assignments::load("override", &song, &dir);
    let note = |pitch| song.notes.iter().find(|n| n.pitch == pitch).unwrap();
    let one = times.prepared_track(note(60)).unwrap();
    let two = times.prepared_track(note(64)).unwrap();
    assert_ne!(one, two);
    assert_eq!(times.prepared_track(note(61)), Some(one));
    let cards = p.prepared_cards(&song, &times).unwrap();
    assert_eq!(
        cards
            .iter()
            .find(|c| c.track == one)
            .unwrap()
            .original_program,
        7
    );
    assert_eq!(
        cards
            .iter()
            .find(|c| c.track == two)
            .unwrap()
            .original_program,
        3
    );
    p.set_prepared_role(&song, &times, one, Role::Left).unwrap();
    p.set_prepared_role(&song, &times, two, Role::Background)
        .unwrap();
    p.set_prepared_override(&song, &times, two, Some(40), true)
        .unwrap();
    p.set_prepared_override(&song, &times, two, Some(2), false)
        .unwrap();
    assert_eq!(p.prepared_note_color(note(64)), Some(2));
    assert_eq!(p.prepared_note_color(note(60)), None);
    let color = crate::note_visuals::shade(Some(&p), note(64), false).unwrap();
    let expected = crate::advanced_parts_screen::palette(2);
    assert_eq!(
        (color.r, color.g, color.b),
        (expected.r, expected.g, expected.b)
    );
    let audible = p.audible_song(&song);
    let channel = audible
        .notes
        .iter()
        .find(|n| n.pitch == 64)
        .unwrap()
        .channel;
    assert_ne!(channel, 0);
    assert!(
        audible
            .notes
            .iter()
            .filter(|n| n.pitch != 64)
            .all(|n| n.channel == 0)
    );
    assert_eq!(p.program_override_mask(&song), 1 << channel);
    assert!(audible.commands.iter().any(
        |c| matches!(c.command,Command::Controller{channel:c,controller:7,value:85} if c==channel)
    ));
    assert!(
        audible
            .commands
            .iter()
            .filter(|c| matches!(c.command,Command::Program{channel:c,..} if c==channel))
            .all(|c| matches!(c.command, Command::Program { program: 40, .. }))
    );
    assert!(audible.commands.iter().any(|c| matches!(
        c.command,
        Command::Program {
            channel: 0,
            program: 3
        }
    )));
    assert_eq!(
        audible
            .notes
            .iter()
            .map(|n| n.source_order)
            .collect::<Vec<_>>(),
        song.notes
            .iter()
            .map(|n| n.source_order)
            .collect::<Vec<_>>()
    );
    let backing = p.backing(&song, ALL_TRACKS, Hand::Left);
    assert_eq!(backing.notes.len(), 1);
    assert_eq!(backing.notes[0].channel, channel);
    assert_eq!(backing.commands, audible.commands);
    p.set_prepared_audible(&song, &times, one, false).unwrap();
    assert_eq!(p.audible_song(&song).notes[0].channel, channel);
    assert_eq!(p.program_override_mask(&song), 1 << channel);
    let mut restored = Assignments::load("override", &song, &dir);
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    assert_eq!(
        restored.prepared_cards(&song, &times),
        p.prepared_cards(&song, &times)
    );
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.path().extension().is_some_and(|x| x == "tsv"))
        .unwrap()
        .path();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with("OPART7"));
    // Every score channel now occupied by commands: reject the
    // allocation instead of silently changing another instrument.
    let mut saturated = song.clone();
    for ch in 1..16 {
        if ch != 9 {
            saturated.commands.push(TimedCommand {
                at: 0.,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: ch,
                    controller: 7,
                    value: 100,
                },
            });
        }
    }
    assert!(
        restored
            .set_prepared_override(&saturated, &times, one, Some(60), true)
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    let mut stale = Assignments::load("override", &saturated, &dir);
    assert!(!stale.restore_prepared_roles(&saturated, Some(&times)));
    assert!(stale.set(Part::of(note(64)), Role::Right).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    restored
        .set_prepared_override(&song, &times, two, None, true)
        .unwrap();
    restored
        .set_prepared_override(&song, &times, two, None, false)
        .unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("OPART6")
    );
    restored.reset_all().unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("OPART3")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prepared_role_edit_preserves_other_attacks_and_restores_transactionally() {
    use crate::parts::{Assignments, Part, Role};
    let a = role_test_track(&[
        (0, &[0xc0, 7]),
        (0, &[0x90, 60, 100]),
        (48, &[0x80, 60, 0]),
        (48, &[0x90, 61, 100]),
        (96, &[0x80, 61, 0]),
        (96, &[0xc0, 3]),
        (96, &[0x90, 64, 100]),
        (144, &[0x80, 64, 0]),
        (144, &[0x90, 65, 100]),
        (192, &[0x80, 65, 0]),
    ]);
    let bytes = file(&[&a], 0);
    let song = parse(&bytes, "prepared-edit.mid").unwrap();
    let (_, times) = score_timing_with_native(&bytes, &song).unwrap();
    let times = times.unwrap();
    let dir = std::env::temp_dir().join(format!("osyn-prepared-edit-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut parts = Assignments::load("prepared", &song, &dir);
    assert!(parts.apply_catalog_explicit_parts(&song, &times, "t0:LRLL"));
    let note = |pitch| song.notes.iter().find(|n| n.pitch == pitch).unwrap();
    let mixed = times.prepared_track(note(60)).unwrap();
    let other = times.prepared_track(note(64)).unwrap();
    assert_ne!(mixed, other);
    assert_eq!(times.prepared_track(note(61)), Some(mixed));
    assert_eq!(times.prepared_track(note(65)), Some(other));
    let cards = parts.prepared_cards(&song, &times).unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(
        cards
            .iter()
            .find(|c| c.track == mixed)
            .unwrap()
            .uniform_role(),
        None
    );
    assert_eq!(
        cards
            .iter()
            .find(|c| c.track == other)
            .unwrap()
            .uniform_role(),
        Some(Role::Left)
    );
    parts
        .set_prepared_role(&song, &times, other, Role::Discard)
        .unwrap();
    assert_eq!(parts.note_role(note(60)), Some(Role::Left));
    assert_eq!(parts.note_role(note(61)), Some(Role::Right));
    assert_eq!(parts.note_role(note(64)), Some(Role::Discard));
    assert_eq!(parts.note_role(note(65)), Some(Role::Discard));
    assert_eq!(parts.audible_song(&song).notes.len(), 2);
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.path().extension().is_some_and(|x| x == "tsv"))
        .unwrap()
        .path();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with(
        "OPART5
"
    ));
    let mut reopened = Assignments::load("prepared", &song, &dir);
    assert!(reopened.restore_prepared_roles(&song, Some(&times)));
    assert_eq!(
        reopened.prepared_cards(&song, &times),
        parts.prepared_cards(&song, &times)
    );
    // Unassigned/Both cannot coexist with an independent mixed Q layer.
    assert!(
        reopened
            .set_prepared_role(&song, &times, other, Role::Both)
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    reopened
        .set_prepared_role(&song, &times, mixed, Role::Right)
        .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with(
        "OPART4
"
    ));
    assert_eq!(reopened.note_role(note(60)), Some(Role::Right));
    assert_eq!(reopened.note_role(note(64)), Some(Role::Discard));
    let markup_before_mute = reopened.native_markup(&song, &times, true);
    reopened
        .set_prepared_audible(&song, &times, mixed, false)
        .unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("OPART6")
    );
    assert!(!reopened.note_audible(note(60)) && reopened.note_audible(note(64)));
    assert_eq!(reopened.note_role(note(60)), Some(Role::Right));
    assert_eq!(
        reopened.native_markup(&song, &times, true),
        markup_before_mute
    );
    assert!(reopened.audible_song(&song).notes.is_empty());
    assert_eq!(
        reopened
            .exercise_song(&song, crate::parts::Hand::Right)
            .notes
            .len(),
        2
    );
    let mut muted = Assignments::load("prepared", &song, &dir);
    assert!(muted.restore_prepared_roles(&song, Some(&times)));
    assert_eq!(
        muted.prepared_cards(&song, &times),
        reopened.prepared_cards(&song, &times)
    );
    let muted_bytes = std::fs::read_to_string(&path).unwrap();
    let mute_record = muted_bytes.lines().find(|l| l.starts_with("A\t")).unwrap();
    let invalid_dir = dir.join("invalid");
    std::fs::create_dir(&invalid_dir).unwrap();
    let invalid_path = invalid_dir.join(path.file_name().unwrap());
    for invalid in [
        format!("{muted_bytes}{mute_record}\n"),
        format!("{muted_bytes}A\t0\t0\t65535\n"),
    ] {
        std::fs::write(&invalid_path, &invalid).unwrap();
        let mut bad = Assignments::load("prepared", &song, &invalid_dir);
        assert!(!bad.restore_prepared_roles(&song, Some(&times)));
        assert!(
            bad.set_prepared_audible(&song, &times, mixed, true)
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&invalid_path).unwrap(), invalid);
    }
    muted
        .set_prepared_role(&song, &times, other, Role::Background)
        .unwrap();
    assert!(!muted.note_audible(note(60)));
    assert_eq!(muted.audible_song(&song).notes.len(), 2);
    muted.toggle_audible(Part::of(note(60))).unwrap();
    assert!(muted.audible_song(&song).notes.is_empty());
    muted.toggle_audible(Part::of(note(60))).unwrap();
    muted
        .set_prepared_audible(&song, &times, mixed, true)
        .unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("OPART4")
    );
    muted
        .set_prepared_role(&song, &times, other, Role::Discard)
        .unwrap();
    reopened = Assignments::load("prepared", &song, &dir);
    assert!(reopened.restore_prepared_roles(&song, Some(&times)));
    let before = reopened.prepared_cards(&song, &times);
    // External edit makes a stale writer fail without mutating its view.
    parts = Assignments::load("prepared", &song, &dir);
    assert!(parts.restore_prepared_roles(&song, Some(&times)));
    parts
        .set_prepared_role(&song, &times, other, Role::Right)
        .unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with(
        "OPART3
"
    ));
    assert!(
        reopened
            .set_prepared_role(&song, &times, other, Role::Left)
            .is_err()
    );
    assert_eq!(reopened.prepared_cards(&song, &times), before);
    assert_eq!(parts.note_role(note(64)), Some(Role::Right));
    parts.split_from(Part::of(note(60)), 0., 62).unwrap();
    assert!(
        parts
            .set_prepared_role(&song, &times, mixed, Role::Discard)
            .is_err()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn individual_roles_native_anchors_roundtrip_and_mixed_legacy_layers() {
    use crate::parts::{Assignments, Hand, Part, Role};
    // Chord deliberately released in opposite order. Two programs on
    // raw track 1 produce an independent old OPART4 N layer.
    let a = role_test_track(&[
        (0, &[0xc0, 7]),
        (0, &[0x90, 67, 100]),
        (0, &[0x90, 60, 100]),
        (48, &[0x80, 60, 0]),
        (48, &[0x80, 67, 0]),
        (120, &[0x90, 61, 100]),
        (168, &[0x80, 61, 0]),
        (240, &[0x90, 62, 100]),
        (288, &[0x80, 62, 0]),
        (360, &[0x90, 63, 100]),
        (408, &[0x80, 63, 0]),
        (1920, &[0x90, 64, 100]),
        (1968, &[0x80, 64, 0]),
        (3840, &[0x90, 65, 100]),
        (3888, &[0x80, 65, 0]),
    ]);
    let b = role_test_track(&[
        (0, &[0xc1, 7]),
        (0, &[0x91, 48, 100]),
        (48, &[0x81, 48, 0]),
        (48, &[0xc1, 3]),
        (48, &[0x91, 52, 100]),
        (96, &[0x81, 52, 0]),
    ]);
    let bytes = file(&[&a, &b], 1);
    let song = parse(&bytes, "individual.mid").unwrap();
    let (_, times) = score_timing_with_native(&bytes, &song).unwrap();
    let times = times.unwrap();
    assert_eq!(times.anchor_ticks(), Some(&[0, 1920, 3840, 5760][..]));
    let dir = std::env::temp_dir().join(format!("osyn-individual-roles-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = "individual";
    let mut assignments = Assignments::load(source, &song, &dir);
    assert!(assignments.native_markup(&song, &times, true).is_none());
    assert!(assignments.apply_catalog_explicit_parts(&song, &times, "t0:LA m2: X m3: R t1:RL"));
    let expected = [
        (67, Role::Left),
        (60, Role::Left),
        (61, Role::Left),
        (62, Role::Left),
        (63, Role::Left),
        (64, Role::Discard),
        (65, Role::Right),
        (48, Role::Right),
        (52, Role::Left),
    ];
    let roles = |x: &Assignments| {
        for &(pitch, role) in &expected {
            let n = song.notes.iter().find(|n| n.pitch == pitch).unwrap();
            assert_eq!(x.note_role(n), Some(role), "pitch {pitch}");
        }
    };
    roles(&assignments);
    let first = Part {
        track: 0,
        channel: 0,
    };
    let second = Part {
        track: 1,
        channel: 1,
    };
    assert!(assignments.has_prepared_roles(first) && assignments.has_prepared_roles(second));
    let left = assignments.exercise_song(&song, Hand::Left);
    assert_eq!(left.notes.len(), 6);
    assert!(
        !assignments
            .audible_song(&song)
            .notes
            .iter()
            .any(|n| n.pitch == 64)
    );
    assert_eq!(
        assignments
            .backing(&song, ALL_TRACKS, Hand::Left)
            .notes
            .len(),
        2
    );
    let markup = assignments.native_markup(&song, &times, true).unwrap();
    assert!(
        markup.contains(" m2: "),
        "native anchored string {markup:?}"
    );
    let mut exported = Assignments::load("export", &song, &dir);
    assert!(exported.apply_catalog_explicit_parts(&song, &times, &markup));
    roles(&exported);
    assert!(exported.apply_catalog_explicit_parts(&song, &times, "t0:LA t0:R t1:RL"));
    assert_eq!(
        exported.note_role(song.notes.iter().find(|n| n.pitch == 67).unwrap()),
        Some(Role::Right)
    );
    assert_eq!(
        exported.note_role(song.notes.iter().find(|n| n.pitch == 60).unwrap()),
        Some(Role::Left)
    );
    assignments.toggle_audible(first).unwrap();
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.path().extension().is_some_and(|x| x == "tsv"))
        .unwrap()
        .path();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with("OPART5\n"));
    assert_eq!(saved.lines().filter(|l| l.starts_with("Q\t")).count(), 1);
    assert_eq!(saved.lines().filter(|l| l.starts_with("N\t")).count(), 2);
    let mut restored = Assignments::load(source, &song, &dir);
    assert!(!restored.restore_prepared_roles(&song, None));
    assert!(restored.set(first, Role::Right).is_err());
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    roles(&restored);
    assert_eq!(restored.native_markup(&song, &times, true), Some(markup));
    let mut changed = song.clone();
    changed.notes[0].velocity -= 1;
    let mut stale = Assignments::load(source, &changed, &dir);
    assert!(!stale.restore_prepared_roles(&changed, Some(&times)));
    assert!(stale.set(first, Role::Left).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    // A well-formed but unowned boundary must not resolve.
    let corrupt = saved
        .lines()
        .map(|line| {
            if line.starts_with("Q\t") {
                "Q\t0\t0\t0:L,ffffffffffffffff:R"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&path, &corrupt).unwrap();
    let mut bad = Assignments::load(source, &song, &dir);
    assert!(!bad.restore_prepared_roles(&song, Some(&times)));
    assert!(bad.reset_all().is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), corrupt);
    // An external write must roll back the explicit per-part override.
    assert!(restored.set(first, Role::Right).is_err());
    roles(&restored);
    std::fs::write(&path, &saved).unwrap();
    restored.set(first, Role::Right).unwrap();
    let downgraded = std::fs::read_to_string(&path).unwrap();
    assert!(downgraded.starts_with("OPART4\n") && !downgraded.contains("\nQ\t"));
    let mut restored = Assignments::load(source, &song, &dir);
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    assert!(
        song.notes
            .iter()
            .filter(|n| n.track == 0)
            .all(|n| restored.note_role(n) == Some(Role::Right))
    );
    assert!(restored.has_prepared_roles(second));
    restored.reset_all().unwrap();
    assert!(
        std::fs::read_to_string(path)
            .unwrap()
            .starts_with("OPART3\n")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn individual_roles_anchor_conflicts_and_persistence_budget_fail_atomically() {
    use crate::parts::{Assignments, Part, Role};
    let a = role_test_track(&[
        (0, &[0xff, 0x58, 4, 3, 2, 24, 8]),
        (0, &[0x90, 60, 100]),
        (48, &[0x80, 60, 0]),
    ]);
    let b = role_test_track(&[(0, &[0xff, 0x58, 4, 4, 2, 24, 8])]);
    let bytes = file(&[&a, &b], 1);
    let song = parse(&bytes, "conflicting.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    assert!(times.anchor_ticks().is_none());
    let dir = std::env::temp_dir().join(format!("osyn-individual-budget-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut assignments = Assignments::load("conflict", &song, &dir);
    assert!(!assignments.apply_catalog_explicit_parts(&song, &times, "t0:m1:LA"));
    assert_eq!(assignments.revision(), 0);
    assert!(assignments.apply_catalog_explicit_parts(&song, &times, "t0:LA"));
    assert!(assignments.native_markup(&song, &times, true).is_none());
    assert_eq!(
        assignments.native_markup(&song, &times, false).as_deref(),
        Some("t0:LA")
    );
    let mut track = Vec::new();
    for _ in 0..4000 {
        track.extend_from_slice(&[0, 0x90, 60, 100, 1, 0x80, 60, 0]);
    }
    track.extend_from_slice(&[0, 0xff, 0x2f, 0]);
    let bytes = file(&[&track], 0);
    let song = parse(&bytes, "large.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    let mut assignments = Assignments::load("large", &song, &dir);
    assert!(!assignments.apply_catalog_explicit_parts(
        &song,
        &times,
        &format!("t0:{}", "LR".repeat(2000))
    ));
    assert_eq!(assignments.revision(), 0);
    assert_eq!(
        assignments.role(Part {
            track: 0,
            channel: 0
        }),
        Some(Role::Unassigned)
    );
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    // Large uniform passages need only two compact attack boundaries.
    assert!(assignments.apply_catalog_explicit_parts(&song, &times, "t0:L2000R2000"));
    assignments
        .toggle_audible(Part {
            track: 0,
            channel: 0,
        })
        .unwrap();
    let mut restored = Assignments::load("large", &song, &dir);
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    assert_eq!(restored.note_role(&song.notes[1999]), Some(Role::Left));
    assert_eq!(restored.note_role(&song.notes[2000]), Some(Role::Right));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn complex_program_parts_distinct_roles_roundtrip_and_user_roles_are_preserved() {
    use crate::parts::{Assignments, Part, Role};
    let track = [
        0, 0xc0, 7, 0, 0x90, 60, 100, 48, 0x80, 60, 0, 0, 0xc0, 3, 0, 0x90, 64, 100, 48, 0x80, 64,
        0, 0, 0xff, 0x2f, 0,
    ];
    let bytes = file(&[&track], 0);
    let song = parse(&bytes, "programs.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    let dir = std::env::temp_dir().join(format!("osynth-program-parts-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut assignments = Assignments::load("programs", &song, &dir);
    let part = Part::of(&song.notes[0]);
    let before = assignments.role(part);
    let revision = assignments.revision();
    for markup in ["t0:LA junk", "t99:LA", "t0:LA t1:RA", "t0:m2:RA!"] {
        assert!(!assignments.apply_catalog_explicit_parts(&song, &times, markup));
        assert_eq!(assignments.role(part), before);
        assert_eq!(assignments.revision(), revision);
    }
    assert!(assignments.apply_catalog_explicit_parts(&song, &times, "t0:RL"));
    assert!(assignments.has_prepared_roles(part));
    assert_eq!(assignments.note_role(&song.notes[0]), Some(Role::Right));
    assert_eq!(assignments.note_role(&song.notes[1]), Some(Role::Left));
    assert!(assignments.apply_catalog_explicit_parts(&song, &times, "t0:LA"));
    assert_eq!(assignments.note_role(&song.notes[0]), Some(Role::Left));
    assert_eq!(assignments.note_role(&song.notes[1]), Some(Role::Left));
    assert!(assignments.apply_catalog_explicit_parts(&song, &times, "t0:RL"));
    assignments.toggle_audible(part).unwrap();
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.path().extension().is_some_and(|x| x == "tsv"))
        .unwrap()
        .path();
    let saved = std::fs::read(&path).unwrap();
    assert!(saved.starts_with(b"OPART4\n"));
    let mut changed = song.clone();
    changed.notes[0].velocity -= 1;
    let mut stale = Assignments::load("programs", &changed, &dir);
    assert!(!stale.restore_prepared_roles(&changed, Some(&times)));
    assert!(stale.toggle_audible(part).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    let mut restored = Assignments::load("programs", &song, &dir);
    assert!(!restored.restore_prepared_roles(&song, None));
    assert!(restored.set(part, Role::Left).is_err());
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    assert!(restored.has_prepared_roles(part));
    assert_eq!(restored.note_role(&song.notes[0]), Some(Role::Right));
    assert_eq!(restored.note_role(&song.notes[1]), Some(Role::Left));
    assert!(!restored.apply_catalog_explicit_parts(&song, &times, "t0:RA"));
    restored.set(part, Role::Left).unwrap();
    let mut restored = Assignments::load("programs", &song, &dir);
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    assert!(!restored.has_prepared_roles(part));
    assert!(!restored.apply_catalog_explicit_parts(&song, &times, "t0:RA"));
    assert!(
        song.notes
            .iter()
            .all(|n| restored.note_role(n) == Some(Role::Left))
    );
    let mut hands = Assignments::load("handparts", &song, &dir);
    let key = |n: &Note| {
        let (start, end) = times[&n.source_order.unwrap().0];
        crate::native_score_result::track_key(&[crate::native_score_result::ExpectedNote {
            start,
            end,
            pitch: i32::from(n.pitch),
            hand: 0,
        }])
    };
    hands.apply_catalog_hands(
        &song,
        &times,
        &[key(&song.notes[1]), key(&song.notes[0]), String::new()],
    );
    assert_eq!(hands.note_role(&song.notes[0]), Some(Role::Right));
    assert_eq!(hands.note_role(&song.notes[1]), Some(Role::Left));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prepared_hand_palette_is_independent_atomic_and_backward_compatible() {
    use crate::parts::{Assignments, Role};
    let tr = role_test_track(&[
        (0, &[0xc0, 7]),
        (0, &[0x90, 60, 100]),
        (48, &[0x80, 60, 0]),
        (48, &[0x90, 61, 100]),
        (96, &[0x80, 61, 0]),
        (96, &[0xc0, 3]),
        (96, &[0x90, 64, 100]),
        (144, &[0x80, 64, 0]),
    ]);
    let bytes = file(&[&tr], 0);
    let song = parse(&bytes, "hand-palette.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    let track = times.prepared_track(&song.notes[0]).unwrap();
    let other = times.prepared_track(&song.notes[2]).unwrap();
    assert_ne!(track, other);
    let dir =
        std::env::temp_dir().join(format!("osyn-prepared-hand-palette-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut p = Assignments::load("palette", &song, &dir);
    assert!(p.apply_catalog_explicit_parts(&song, &times, "t0:LRB"));
    assert_eq!(p.note_role(&song.notes[0]), Some(Role::Left));
    assert_eq!(p.note_role(&song.notes[1]), Some(Role::Right));
    p.set_prepared_override(&song, &times, track, Some(2), false)
        .unwrap();
    p.set_prepared_hand_color(&song, &times, track, 1, Some(4))
        .unwrap();
    p.set_prepared_hand_color(&song, &times, track, 2, Some(5))
        .unwrap();
    assert_eq!(p.prepared_note_color(&song.notes[0]), Some(4));
    assert_eq!(p.prepared_note_color(&song.notes[1]), Some(5));
    assert_eq!(p.prepared_note_color(&song.notes[2]), None);
    let cards = p.prepared_cards(&song, &times).unwrap();
    let card = cards.iter().find(|c| c.track == track).unwrap();
    assert_eq!(card.color_slots(), [2, 4, 5]);
    assert!(!card.card_palette().has_single_color());
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.path().extension().is_some_and(|x| x == "tsv"))
        .unwrap()
        .path();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with("OPART8"));
    let mut restored = Assignments::load("palette", &song, &dir);
    assert!(restored.restore_prepared_roles(&song, Some(&times)));
    assert_eq!(restored.prepared_cards(&song, &times).unwrap(), cards);
    assert!(
        restored
            .set_prepared_palette(&song, &times, track, [Some(9), None, None])
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    p.set_prepared_palette(&song, &times, other, [Some(0), Some(1), Some(2)])
        .unwrap();
    assert!(
        restored
            .set_prepared_hand_color(&song, &times, track, 1, None)
            .is_err()
    );
    assert_eq!(restored.prepared_cards(&song, &times).unwrap(), cards);
    p.set_prepared_palette(&song, &times, track, [Some(2), None, None])
        .unwrap();
    p.set_prepared_palette(&song, &times, other, [None; 3])
        .unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("OPART7")
    );
    assert_eq!(p.prepared_note_color(&song.notes[0]), Some(2));
    assert_eq!(p.prepared_note_color(&song.notes[1]), Some(2));
    // A malformed OPART8 row cannot be silently discarded by a later edit.
    std::fs::write(
        &path,
        saved.replace(
            &format!("J\t0\t0\t{track}\t4\t5"),
            &format!("J\t0\t0\t{track}\t7\t5"),
        ),
    )
    .unwrap();
    let broken = std::fs::read(&path).unwrap();
    let mut broken_store = Assignments::load("palette", &song, &dir);
    assert!(!broken_store.restore_prepared_roles(&song, Some(&times)));
    assert!(broken_store.reset_all().is_err());
    assert_eq!(std::fs::read(&path).unwrap(), broken);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prepared_audio_shared_owner_reauthenticates_after_copy_on_write() {
    use std::sync::Arc;
    let tr = role_test_track(&[
        (0, &[0x90, 60, 100]),
        (24, &[0xc0, 7]),
        (24, &[0x90, 60, 90]),
        (48, &[0x80, 60, 0]),
        (96, &[0x80, 60, 0]),
    ]);
    let bytes = file(&[&tr], 0);
    let mut source = Arc::new(parse(&bytes, "immutable.mid").unwrap());
    let times = score_timing_with_native(&bytes, &source)
        .unwrap()
        .1
        .unwrap();
    let expected = times.prepared_playback(&source).unwrap();
    let all = |_: &Note, n: &Note| Some(n.clone());
    let first = times
        .prepared_playback_with(&source, Some(&source), all)
        .unwrap();
    assert_eq!(first.notes, expected.notes);
    assert_eq!(first.commands, expected.commands);
    let owner = Arc::downgrade(&source);
    assert!(
        times
            .playback
            .as_ref()
            .unwrap()
            .verified_owner
            .lock()
            .unwrap()
            .ptr_eq(&owner)
    );
    let subset = times
        .prepared_playback_with(&source, Some(&source), |raw, prepared| {
            (raw.velocity == 90).then(|| Note {
                track: raw.track,
                ..prepared.clone()
            })
        })
        .unwrap();
    assert_eq!(subset.notes.len(), 1);
    assert_eq!(subset.notes[0].end, 0.05);
    assert_eq!(subset.commands, expected.commands);
    // A different source may not borrow the cached owner's identity.
    let mut changed = source.as_ref().clone();
    changed.notes[0].end += 0.001;
    assert!(
        times
            .prepared_playback_with(&changed, Some(&source), all)
            .is_none()
    );
    // make_mut must dissociate the weak identity, even when it is the
    // sole strong owner and only a weak cache points at the allocation.
    Arc::make_mut(&mut source).notes[0].end += 0.001;
    assert!(!owner.ptr_eq(&Arc::downgrade(&source)));
    assert!(
        times
            .prepared_playback_with(&source, Some(&source), all)
            .is_none()
    );
    let restored = Arc::new(parse(&bytes, "restored.mid").unwrap());
    assert_eq!(
        times
            .prepared_playback_with(&restored, Some(&restored), all)
            .unwrap()
            .notes,
        expected.notes
    );
}

#[test]
fn parsed_normalized_song_enables_prepared_frame_order_without_overrides() {
    use crate::parts::{Assignments, Hand, Part};
    use crate::playback::{Action, Timeline};
    let tr = role_test_track(&[
        (0, &[0x90, 60, 100]),
        (24, &[0xc0, 7]),
        (24, &[0x90, 60, 90]),
        (48, &[0x80, 60, 0]),
        (96, &[0x80, 60, 0]),
    ]);
    let bytes = file(&[&tr], 0);
    let song = std::sync::Arc::new(parse(&bytes, "frame-order.mid").unwrap());
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    let dir = std::env::temp_dir().join(format!("osyn-native-frame-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut parts = Assignments::load("frame-order", &song, &dir);
    parts.attach_native_playback(Some(&times));
    let (projected, mask, authenticated) = parts.audible_transport_projection(&song);
    assert!(authenticated);
    assert_eq!(mask, 0);
    assert_eq!(projected.notes.len(), 2);
    let mut line = Timeline::with_prepared_frames(&projected, authenticated);
    assert!(line.uses_prepared_frames());
    line.seek(-0.001);
    let actual: Vec<_> = line
        .advance(0.1)
        .into_iter()
        .filter(|action| matches!(action, Action::NoteOn { .. } | Action::NoteOff { .. }))
        .collect();
    let mut notes = projected.notes.clone();
    notes.sort_by_key(|note| note.source_order.unwrap().0);
    let expected: Vec<_> = notes
        .iter()
        .flat_map(|n| {
            [
                Action::NoteOn {
                    channel: n.channel,
                    pitch: n.pitch,
                    velocity: n.velocity,
                },
                Action::NoteOff {
                    channel: n.channel,
                    pitch: n.pitch,
                },
            ]
        })
        .collect();
    assert_eq!(actual, expected);
    let (_, mask, backing_authenticated) =
        parts.backing_projection_shared(&song, ALL_TRACKS, Hand::Left);
    assert_eq!(mask, 0);
    assert!(backing_authenticated);
    let mut changed = song.as_ref().clone();
    changed.notes[0].end += 0.001;
    assert!(!parts.audible_transport_projection(&changed).2);
    parts
        .set_program_index(Part::of(&song.notes[0]), Some(12), &song)
        .unwrap();
    let (_, mask, authenticated) = parts.audible_transport_projection(&song);
    assert_ne!(mask, 0);
    assert!(!authenticated);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prepared_audio_projects_independent_channels_commands_and_releases() {
    use crate::parts::{Assignments, Hand, Part, Role};
    let tr = role_test_track(&[
        (0, &[0xb0, 7, 90]),
        (0, &[0x90, 60, 100]),
        (24, &[0xc0, 7]),
        (24, &[0x90, 60, 90]),
        (30, &[0xe0, 0, 80]),
        (40, &[0xd0, 65]),
        (44, &[0xa0, 60, 42]),
        (48, &[0x80, 60, 0]),
        (96, &[0x80, 60, 0]),
    ]);
    let bytes = file(&[&tr], 0);
    let song = parse(&bytes, "audio-prepared.mid").unwrap();
    let (_, times) = score_timing_with_native(&bytes, &song).unwrap();
    let times = times.unwrap();
    let normalized = times.prepared_playback(&song).unwrap();
    assert_eq!(normalized.notes.len(), 2);
    let (left, right) = (&normalized.notes[0], &normalized.notes[1]);
    assert_ne!(left.channel, right.channel);
    assert_ne!(left.track, right.track);
    assert_eq!(left.end, 0.05);
    assert_eq!(right.end, 0.05);
    assert_eq!(song.notes[1].end, 0.1);
    assert_eq!(times.prepared_program(left.track), Some(0));
    assert_eq!(times.prepared_program(right.track), Some(7));
    for channel in [left.channel, right.channel] {
        assert!(normalized.commands.iter().any(|c|matches!(c.command,Command::Controller{channel:c,controller:7,value:90} if c==channel)));
        assert!(
            normalized.commands.iter().any(
                |c| matches!(c.command,Command::PitchBend{channel:c,value:2048} if c==channel)
            )
        );
        assert!(normalized.commands.iter().any(
            |c| matches!(c.command,Command::ChannelPressure{channel:c,value:65} if c==channel)
        ));
        assert!(normalized.commands.iter().any(
            |c| matches!(c.command,Command::KeyPressure{channel:c,key:60,value:42} if c==channel)
        ));
    }
    assert!(normalized.commands.iter().any(
        |c| matches!(c.command,Command::Program{channel,program:7} if channel==right.channel)
    ));
    let mut changed = song.clone();
    changed.commands[0].at = 0.001;
    assert!(times.prepared_playback(&changed).is_none());
    let dir = std::env::temp_dir().join(format!("osyn-native-audio-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut p = Assignments::load("native-audio", &song, &dir);
    p.attach_native_playback(Some(&times));
    assert!(p.native_playback_enabled());
    let raw_part = Part::of(&song.notes[0]);
    p.set_prepared_role(&song, &times, left.track, Role::Left)
        .unwrap();
    p.set_prepared_role(&song, &times, right.track, Role::Background)
        .unwrap();
    p.set_program_index(raw_part, Some(12), &song).unwrap();
    p.set_prepared_override(&song, &times, right.track, Some(44), true)
        .unwrap();
    let (audible, mask) = p.audible_projection(&song);
    assert_eq!(audible.notes[0].track, raw_part.track);
    assert_eq!(audible.notes[1].track, raw_part.track);
    assert_eq!(mask, (1 << left.channel) | (1 << right.channel));
    assert_eq!(audible.notes[1].end, right.end);
    assert!(audible.commands.iter().any(
        |c| matches!(c.command,Command::Program{channel,program:12} if channel==left.channel)
    ));
    assert!(audible.commands.iter().any(
        |c| matches!(c.command,Command::Program{channel,program:44} if channel==right.channel)
    ));
    let (backing, backing_mask) = p.backing_projection(&song, ALL_TRACKS, Hand::Left);
    assert_eq!(backing.notes, vec![audible.notes[1].clone()]);
    assert_eq!(backing_mask, mask);
    p.set_prepared_audible(&song, &times, right.track, false)
        .unwrap();
    assert_eq!(
        p.audible_projection(&song).0.notes,
        vec![audible.notes[0].clone()]
    );
    p.reset_all().unwrap();
    assert!(p.native_playback_enabled());
    let (reset, mask) = p.audible_projection(&song);
    assert_eq!(mask, 0);
    assert_eq!(
        reset
            .notes
            .iter()
            .map(|n| (n.channel, n.end))
            .collect::<Vec<_>>(),
        normalized
            .notes
            .iter()
            .map(|n| (n.channel, n.end))
            .collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prepared_auto_palette_and_explicit_background_roundtrip() {
    use crate::parts::{Assignments, Role};
    let tr = role_test_track(&[
        (0, &[0x90, 60, 100]),
        (24, &[0x80, 60, 0]),
        (24, &[0xc0, 7]),
        (24, &[0x90, 64, 100]),
        (48, &[0x80, 64, 0]),
        (48, &[0x99, 36, 100]),
        (72, &[0x89, 36, 0]),
    ]);
    let bytes = file(&[&tr], 0);
    let song = parse(&bytes, "auto-palette.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    let dir =
        std::env::temp_dir().join(format!("osyn-prepared-auto-palette-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut a = Assignments::load("auto", &song, &dir);
    let cards = a.prepared_cards(&song, &times).unwrap();
    assert_eq!(cards.len(), 2);
    for c in &cards {
        a.set_prepared_role(&song, &times, c.track, Role::Background)
            .unwrap();
    }
    assert_eq!(a.native_markup(&song, &times, false).as_deref(), Some(""));
    let markup = a.catalog_markup(&song, &times, false).unwrap();
    assert_eq!(markup, "t0:BA");
    let mut b = Assignments::load("import", &song, &dir);
    assert!(!b.apply_catalog_explicit_parts(&song, &times, "t0:LA"));
    assert!(b.apply_catalog_explicit_parts(&song, &times, &markup));
    assert_eq!(b.native_markup(&song, &times, false).as_deref(), Some(""));
    a.set_prepared_override(&song, &times, cards[0].track, Some(12), true)
        .unwrap();
    a.auto_prepared_colors(&song, &times).unwrap();
    let colored = a.prepared_cards(&song, &times).unwrap();
    assert_eq!(
        colored.iter().map(|c| c.color).collect::<Vec<_>>(),
        vec![Some(0), Some(1)]
    );
    assert_eq!(colored[0].program, Some(12));
    a.set_prepared_role(&song, &times, cards[0].track, Role::Left)
        .unwrap();
    a.auto_prepared_colors(&song, &times).unwrap();
    assert!(
        a.prepared_cards(&song, &times)
            .unwrap()
            .iter()
            .all(|c| c.color.is_none() && c.hand_colors == [None, None])
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prepared_audio_refuses_unsupported_global_order_or_forced_release() {
    let a = role_test_track(&[(0, &[0x90, 60, 100]), (48, &[0x80, 60, 0])]);
    let b = role_test_track(&[(0, &[0x90, 64, 100]), (48, &[0x80, 64, 0])]);
    let c = role_test_track(&[
        (0, &[0xff, 0x51, 3, 0x07, 0xa1, 0x20]),
        (0, &[0xff, 0x51, 3, 0x03, 0xd0, 0x90]),
    ]);
    for tracks in [vec![&a[..], &b[..]], vec![&a[..], &b[..], &c[..]]] {
        let bytes = file(&tracks, 1);
        let song = parse(&bytes, "shared-order.mid").unwrap();
        let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
        assert_eq!(times.has_prepared_playback(), tracks.len() == 2);
    }
    let sysex = role_test_track(&[
        (0, &[0xf0, 3, 0x7e, 0x7f, 0xf7]),
        (0, &[0x90, 67, 100]),
        (48, &[0x80, 67, 0]),
    ]);
    let bytes = file(&[&a, &sysex], 1);
    let song = parse(&bytes, "global.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    assert!(!times.has_prepared_playback());
    let forced = role_test_track(&[
        (0, &[0x90, 64, 100]),
        (96, &[0x90, 67, 100]),
        (240, &[0x80, 67, 0]),
    ]);
    let bytes = file(&[&a, &forced], 1);
    let song = parse(&bytes, "forced.mid").unwrap();
    let times = score_timing_with_native(&bytes, &song).unwrap().1.unwrap();
    assert!(!times.has_prepared_playback());
}

#[test]
fn complex_program_duplicate_off_has_independent_native_end_and_identity() {
    let track = [
        0, 0x90, 60, 100, 24, 0xc0, 1, 0, 0x90, 60, 90, 24, 0x80, 60, 0, 48, 0x80, 60, 0, 0, 0xff,
        0x2f, 0,
    ];
    let bytes = file(&[&track], 0);
    let song = parse(&bytes, "duplicate-off.mid").unwrap();
    let raw = score_timing(&bytes).unwrap().unwrap();
    let (score, times) = score_timing_with_native(&bytes, &song).unwrap();
    let score = score.unwrap();
    let times = times.unwrap();
    let (id0, off0) = song.notes[0].source_order.unwrap();
    let (id1, off1) = song.notes[1].source_order.unwrap();
    assert_ne!(off0, off1);
    assert_eq!(times.prepared_release(id0), off0);
    assert_eq!(times.prepared_release(id1), off0);
    assert_eq!(times.prepared_track(&song.notes[0]), Some(0));
    assert_eq!(times.prepared_track(&song.notes[1]), Some(1));
    assert_eq!(times[&id0], (0, 50_000));
    assert_eq!(times[&id1], (25_000, 50_000));
    assert_eq!(raw.notes[1].end_tick, 96);
    assert_eq!(score.notes[1].end_tick, 48);
    assert_eq!(score.notes[1].source_order, raw.notes[1].source_order);
    assert_eq!(score.note_prefix_max_end, vec![48, 48]);
    assert_eq!(song.notes[1].end, 0.1);
}

#[test]
fn native_source_pairing_declines_unproven_normalization_and_transport() {
    let cases: &[&[u8]] = &[
        &[0, 0x90, 60, 100, 48, 0x81, 60, 0, 0, 0xff, 0x2f, 0],
        &[0, 0x90, 60, 100, 0, 0xff, 0x2f, 0],
    ];
    for track in cases {
        let bytes = file(&[track], 0);
        let song = parse(&bytes, "unsupported.mid").unwrap();
        let (score, native) = score_timing_with_native(&bytes, &song).unwrap();
        assert!(score.is_some());
        assert!(native.is_none(), "{track:?}");
    }
}

#[test]
fn score_timing_keeps_note_ticks_and_tempo_meter_changes() {
    let tempo_meter = &[
        0, 0xff, 0x51, 3, 0x07, 0xa1, 0x20, // 500000 us / quarter
        0, 0xff, 0x58, 4, 3, 2, 24, 8, // 3/4
        0, 0xff, 0x59, 2, 2, 0, // two sharps in the conductor track
        0x83, 0x60, 0xff, 0x51, 3, 0x03, 0xd0, 0x90, // tick 480: 250000 us
        0x87, 0x40, 0xff, 0x59, 2, 0xfd, 0, // three flats at tick 1440
        0x83, 0x60, 0xff, 0x2f, 0,
    ];
    let repeated_pitch = &[
        0, 0x90, 60, 80, 0x81, 0x70, 0x90, 60, 90, // tick 240, overlapping same pitch
        0x81, 0x70, 0x80, 60, 0, // tick 480: closes first attack FIFO
        0x81, 0x70, 0x80, 60, 0, // tick 720: closes second attack
        0x81, 0x70, 0xff, 0x2f, 0,
    ];
    let bytes = file(&[tempo_meter, repeated_pitch], 1);
    let timing = score_timing(&bytes).unwrap().unwrap();
    assert_eq!(timing.ppq, 480);
    assert_eq!(
        timing.tempos,
        vec![
            TempoPoint {
                tick: 0,
                microseconds_per_quarter: 500_000
            },
            TempoPoint {
                tick: 480,
                microseconds_per_quarter: 250_000
            },
        ]
    );
    assert_eq!(
        timing.meters,
        vec![MeterPoint {
            tick: 0,
            numerator: 3,
            denominator: 4
        }]
    );
    assert_eq!(timing.key_signature_at(0), Some((2, false)));
    assert_eq!(timing.key_signature_at(480), Some((2, false)));
    assert_eq!(timing.key_signature_at(1440), Some((-3, false)));
    assert_eq!(timing.notes.len(), 2);
    assert!(timing.notes.iter().all(|note| note.notation_lane.is_none()));
    assert_eq!(
        (timing.notes[0].start_tick, timing.notes[0].end_tick),
        (0, 480)
    );
    assert_eq!(
        (timing.notes[1].start_tick, timing.notes[1].end_tick),
        (240, 720)
    );
    let parsed = parse(&bytes, "timing.mid").unwrap();
    for (note, ticks) in parsed.notes.iter().zip(&timing.notes) {
        assert_eq!(note.source_order, Some(ticks.source_order));
    }
    assert!((timing.tick_at_seconds(0.25) - 240.0).abs() < 1e-9);
    assert!((timing.tick_at_seconds(0.75) - 960.0).abs() < 1e-9);
    assert_eq!(timing.measure_bounds(719.0), (0.0, 1440.0));
}

#[test]
fn notation_lane_metadata_rejects_malformed_private_markers() {
    let lane = NotationLane {
        part_id: 7,
        voice_id: 3,
        staff: 2,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    };
    assert_eq!(
        decode_notation_lane_meta(&notation_lane_meta_payload(&lane)),
        Some(lane.clone())
    );
    let v4_lane = {
        let payload = notation_lane_meta_payload(&lane);
        let fields = payload
            .strip_prefix(NOTATION_LANE_META_PREFIX)
            .expect("new marker prefix");
        let mut legacy = NOTATION_LANE_META_V4_PREFIX.to_vec();
        legacy.extend_from_slice(&fields[..21]);
        legacy
    };
    assert_eq!(decode_notation_lane_meta(&v4_lane), Some(lane.clone()));
    let spelled_lane = NotationLane {
        pitch_spelling: Some(NotationPitchSpelling {
            step: 4,
            alter: -1,
            octave: 4,
            accidental: None,
            accidental_smufl: None,
        }),
        ..lane.clone()
    };
    assert_eq!(
        decode_notation_lane_meta(&notation_lane_meta_payload(&spelled_lane)),
        Some(spelled_lane.clone())
    );
    let v5_payload = notation_lane_meta_payload(&NotationLane {
        pitch_spelling: Some(NotationPitchSpelling {
            step: 4,
            alter: -1,
            octave: 4,
            accidental: None,
            accidental_smufl: None,
        }),
        ..lane.clone()
    });
    let mut v5 = NOTATION_LANE_META_V5_PREFIX.to_vec();
    v5.extend_from_slice(
        &v5_payload[NOTATION_LANE_META_PREFIX.len()..NOTATION_LANE_META_PREFIX.len() + 28],
    );
    assert_eq!(decode_notation_lane_meta(&v5), Some(spelled_lane));
    let mut invalid_spelling = notation_lane_meta_payload(&NotationLane {
        pitch_spelling: Some(NotationPitchSpelling {
            step: 4,
            alter: -1,
            octave: 4,
            accidental: None,
            accidental_smufl: None,
        }),
        ..lane.clone()
    });
    invalid_spelling[NOTATION_LANE_META_PREFIX.len() + 22] = 7;
    assert!(decode_notation_lane_meta(&invalid_spelling).is_none());
    invalid_spelling[NOTATION_LANE_META_PREFIX.len() + 22] = 4;
    invalid_spelling[NOTATION_LANE_META_PREFIX.len() + 27] = 10;
    assert!(decode_notation_lane_meta(&invalid_spelling).is_none());
    let mut invalid = notation_lane_meta_payload(&NotationLane {
        part_id: 7,
        voice_id: 0,
        staff: 2,
        staff_count: 2,
        clef: None,
        key_signature: None,
        pitch_spelling: None,
    });
    assert!(decode_notation_lane_meta(&invalid).is_none());
    invalid.pop();
    assert!(decode_notation_lane_meta(&invalid).is_none());
    assert!(decode_notation_lane_meta(b"unrelated sequencer data").is_none());
    let invalid_clef = notation_lane_meta_payload(&NotationLane {
        part_id: 7,
        voice_id: 3,
        staff: 2,
        staff_count: 2,
        clef: Some(NotationClef {
            sign: 9,
            line: 4,
            octave_change: 0,
        }),
        key_signature: None,
        pitch_spelling: None,
    });
    assert!(decode_notation_lane_meta(&invalid_clef).is_none());
    let keyed_lane = NotationLane {
        key_signature: Some(NotationKeySignature {
            sharps_flats: -7,
            minor: true,
        }),
        ..lane.clone()
    };
    assert_eq!(
        decode_notation_lane_meta(&notation_lane_meta_payload(&keyed_lane)),
        Some(keyed_lane)
    );
    let invalid_key = NotationLane {
        key_signature: Some(NotationKeySignature {
            sharps_flats: 8,
            minor: false,
        }),
        ..lane
    };
    assert!(decode_notation_lane_meta(&notation_lane_meta_payload(&invalid_key)).is_none());
}

#[test]
fn notation_key_metadata_roundtrips_cancellations_and_reads_v1() {
    let signature = Some(NotationKeySignature {
        sharps_flats: -3,
        minor: true,
    });
    let shape = NotationKeyShape {
        elements: vec![NotationKeyElement {
            step: 3,
            alter: "1.5".to_owned(),
            octave: Some(4),
            accidental: Some("quarter-sharp".to_owned()),
            smufl: Some("accidentalSharp".to_owned()),
        }],
        cancelled_elements: vec![NotationKeyElement {
            step: 6,
            alter: "-1".to_owned(),
            octave: Some(3),
            accidental: None,
            smufl: None,
        }],
    };
    let v4 = notation_key_meta_payload(
        4,
        2,
        signature,
        Some(&shape),
        Some(5),
        NotationCancelLocation::Right,
    );
    assert_eq!(
        decode_notation_key_meta(&v4),
        Some((
            4,
            2,
            signature,
            Some(shape.clone()),
            Some(5),
            NotationCancelLocation::Right
        ))
    );

    let mut v1 = NOTATION_KEY_META_PREFIX.to_vec();
    v1.extend_from_slice(&4_u32.to_be_bytes());
    v1.extend_from_slice(&2_u32.to_be_bytes());
    v1.extend_from_slice(&[-3_i8 as u8, 1]);
    assert_eq!(
        decode_notation_key_meta(&v1),
        Some((4, 2, signature, None, None, NotationCancelLocation::Left))
    );

    let mut v2 = NOTATION_KEY_META_V2_PREFIX.to_vec();
    v2.extend_from_slice(&4_u32.to_be_bytes());
    v2.extend_from_slice(&2_u32.to_be_bytes());
    v2.extend_from_slice(&[-3_i8 as u8, 1, 5]);
    assert_eq!(
        decode_notation_key_meta(&v2),
        Some((4, 2, signature, None, Some(5), NotationCancelLocation::Left))
    );

    let v3 = {
        let mut payload = NOTATION_KEY_META_V3_PREFIX.to_vec();
        payload.extend_from_slice(&4_u32.to_be_bytes());
        payload.extend_from_slice(&2_u32.to_be_bytes());
        payload.extend_from_slice(&[-3_i8 as u8, 1, 5, 1]);
        payload
    };
    assert_eq!(
        decode_notation_key_meta(&v3),
        Some((
            4,
            2,
            signature,
            None,
            Some(5),
            NotationCancelLocation::Right
        ))
    );

    let mut bad_alteration = v4.clone();
    bad_alteration[NOTATION_KEY_META_V4_PREFIX.len() + 20] = b'x';
    assert!(decode_notation_key_meta(&bad_alteration).is_none());
    let mut bad_octave = v4.clone();
    bad_octave[NOTATION_KEY_META_V4_PREFIX.len() + 15] = 10;
    assert!(decode_notation_key_meta(&bad_octave).is_none());
    let mut bad_location = v4;
    bad_location[NOTATION_KEY_META_V4_PREFIX.len() + 11] = 3;
    assert!(decode_notation_key_meta(&bad_location).is_none());
}

#[test]
fn score_timing_marks_only_silences_shared_by_every_track() {
    let first = &[
        0, 0x90, 60, 80, // C starts at tick 0
        0x83, 0x60, 0x80, 60, 0, // C ends at 480
        0, 0xff, 0x2f, 0,
    ][..];
    let later = &[
        0x87, 0x40, 0x90, 67, 80, // G starts at tick 960
        0x83, 0x60, 0x80, 67, 0, // G ends at 1440
        0, 0xff, 0x2f, 0,
    ][..];
    let timing = score_timing(&file(&[first, later], 1)).unwrap().unwrap();
    assert_eq!(
        timing.rests,
        [ScoreRestTiming {
            start_tick: 480,
            end_tick: 960
        }]
    );

    let long_note = &[
        0, 0x90, 60, 80, // C spans the apparent gap on the other track
        0x87, 0x40, 0x80, 60, 0, // C ends at tick 960
        0, 0xff, 0x2f, 0,
    ][..];
    let middle = &[
        0x81, 0x70, 0x90, 67, 80, // G starts at tick 240
        0x83, 0x60, 0x80, 67, 0, // G ends at tick 720
        0x81, 0x70, 0x90, 69, 80, // A starts at tick 960
        0x81, 0x70, 0x80, 69, 0, // A ends at tick 1200
        0, 0xff, 0x2f, 0,
    ][..];
    let overlapping = score_timing(&file(&[long_note, middle], 1))
        .unwrap()
        .unwrap();
    assert!(overlapping.rests.is_empty());
}

#[test]
fn score_timing_measure_query_keeps_long_overlapping_notes() {
    let timing = ScoreTiming {
        ppq: 480,
        notes: vec![
            ScoreNoteTiming {
                pitch: 60,
                channel: 0,
                track: 0,
                start_tick: 0,
                end_tick: 100,
                source_order: (0, Some(1)),
                notation_lane: None,
            },
            ScoreNoteTiming {
                pitch: 64,
                channel: 0,
                track: 0,
                start_tick: 1_000,
                end_tick: 3_000,
                source_order: (2, Some(3)),
                notation_lane: None,
            },
            ScoreNoteTiming {
                pitch: 67,
                channel: 0,
                track: 0,
                start_tick: 2_000,
                end_tick: 2_100,
                source_order: (4, Some(5)),
                notation_lane: None,
            },
        ],
        note_prefix_max_end: vec![100, 3_000, 3_000],
        rests: vec![],
        tempos: vec![],
        meters: vec![],
        key_signatures: vec![],
        notation_key_signatures: vec![],
    };
    assert_eq!(timing.note_indices_overlapping(1_920.0, 3_840.0), 1..3);
    assert_eq!(
        timing.note_indices_overlapping(3_000.0, 3_840.0),
        3..3,
        "a note ending at the measure start is inactive"
    );
}

#[test]
fn score_key_resolution_refuses_conflicting_part_keys_without_conductor() {
    let first = &[
        0, 0xff, 0x59, 2, 1, 0, 0, 0x90, 60, 80, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let second = &[
        0, 0xff, 0x59, 2, 0xff, 0, 0, 0x90, 64, 80, 0x83, 0x60, 0x80, 64, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let timing = score_timing(&file(&[first, second], 1)).unwrap().unwrap();
    assert_eq!(timing.key_signature_at(0), None);
    let mut timing = timing;
    for (tick, track, sharps_flats, minor, source_order) in [
        (1, 1, 1, false, 3),
        (2, 0, 2, true, 4),
        (2, 1, 2, true, 5),
        (3, 0, -1, false, 6),
        (3, 0, -2, false, 6),
        (4, 1, -1, false, 7),
    ] {
        timing.key_signatures.push(KeySignaturePoint {
            tick,
            track,
            sharps_flats,
            minor,
            source_order,
        });
    }
    for conductor in [false, true] {
        if conductor {
            timing.notes.retain(|n| n.track != 0);
        }
        let cache = KeyTimeline::new(&timing);
        for t in 0..6 {
            assert_eq!(cache.at(t), timing.key_signature_at(t), "{t} {conductor}");
        }
    }
}

#[test]
fn smpte_drop_frame_uses_exact_30000_over_1001_rate() {
    let track = &[0, 0xff, 0x2f, 0];
    let bytes = file_with_division(&[track], 0, 0xe350); // -29 fps, 80 ticks/frame
    let song = parse(&bytes, "drop-frame.mid").unwrap();
    assert_eq!(song.ppq, 0);
    let division = TimeDivision::parse(0xe350).unwrap();
    let TimeDivision::Smpte { ticks_per_second } = division else {
        panic!("expected SMPTE division")
    };
    assert!((ticks_per_second - 30_000. / 1_001. * 80.).abs() < 1e-10);
}

#[test]
fn invalid_smpte_frame_codes_and_zero_ticks_per_frame_are_rejected() {
    for division in [0x8001, 0xe800, 0x8000, 0xff01] {
        assert!(TimeDivision::parse(division).is_err(), "{division:#06x}");
    }
    for division in [0xe828, 0xe728, 0xe350, 0xe228] {
        assert!(matches!(
            TimeDivision::parse(division),
            Ok(TimeDivision::Smpte { .. })
        ));
    }
}
#[test]
fn beat_grid_respects_variable_tempo_and_three_four_meter() {
    let t = &[
        0, 0xff, 0x58, 4, 3, 2, 24, 8, 0, 0xff, 0x51, 3, 0x07, 0xa1, 0x20, 0x87, 0x40, 0xff, 0x51,
        3, 0x03, 0xd0, 0x90, 0x8f, 0x00, 0xff, 0x2f, 0,
    ];
    let beats = beat_grid(&file(&[t], 0)).unwrap();
    let times = beats.iter().map(|b| b.at).collect::<Vec<_>>();
    assert!(times.len() >= 6, "{times:?}");
    for (i, expected) in [0., 0.5, 1., 1.25, 1.5, 1.75].iter().enumerate() {
        assert!(
            (times[i] - expected).abs() < 1e-8,
            "beat {i}: {} != {expected}",
            times[i]
        );
    }
    assert!(beats[0].strong && beats[3].strong);
    assert!(!beats[1].strong && !beats[2].strong);
}

#[test]
fn measure_step_targets_adjacent_bar_starts_across_meter_changes() {
    let measures = [0., 2., 3.5, 5.5];
    assert_eq!(measure_step_target(&measures, 0., 7., true), Some(2.));
    assert_eq!(measure_step_target(&measures, 1.9, 7., true), Some(2.));
    assert_eq!(measure_step_target(&measures, 2., 7., true), Some(3.5));
    assert_eq!(measure_step_target(&measures, 2.4, 7., false), Some(0.));
    assert_eq!(measure_step_target(&measures, 3.5, 7., false), Some(2.));
    assert_eq!(measure_step_target(&measures, 6.8, 7., true), Some(7.));
    assert_eq!(measure_step_target(&measures, 7., 7., false), Some(3.5));
}

#[test]
fn measure_step_from_the_pre_roll_reaches_the_first_bar() {
    let bars = [0., 2., 4.];
    assert_eq!(measure_step_target(&bars, -5.5, 6., true), Some(0.));
    assert_eq!(measure_step_target(&bars, -5.5, 6., false), Some(-5.5));
    assert_eq!(measure_step_target(&bars, 0., 6., true), Some(2.));
    assert_eq!(measure_step_target(&bars, 0.5, 6., false), Some(0.));
}
#[test]
fn measure_step_rejects_invalid_clock_and_handles_missing_grid() {
    assert_eq!(measure_step_target(&[0., 2.], f64::NAN, 8., true), None);
    assert_eq!(
        measure_step_target(&[0., 2.], 1., f64::INFINITY, true),
        None
    );
    assert_eq!(measure_step_target(&[], 1., 8., true), Some(8.));
    assert_eq!(measure_step_target(&[], 1., 8., false), Some(0.));
}

#[test]
fn meter_change_reanchors_accent_without_discarding_tempo() {
    let t = &[
        0, 0xff, 0x58, 4, 4, 2, 24, 8, 0x8f, 0x00, 0xff, 0x58, 4, 3, 2, 24, 8, 0x8f, 0x00, 0xff,
        0x2f, 0,
    ];
    let beats = beat_grid(&file(&[t], 0)).unwrap();
    let anchors = beats
        .iter()
        .filter(|b| b.strong)
        .map(|b| b.at)
        .collect::<Vec<_>>();
    assert!(anchors.len() >= 2, "{anchors:?}");
    assert!((anchors[0] - 0.).abs() < 1e-8);
    assert!((anchors[1] - 2.).abs() < 1e-8, "{anchors:?}");
}
#[test]
fn midi_note_500ms() {
    let song = parse(
        &file(
            &[&[0, 0x90, 60, 100, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0]],
            0,
        ),
        "test.mid",
    )
    .unwrap();
    assert_eq!(song.notes.len(), 1);
    assert!((song.notes[0].end - 0.5).abs() < 1e-8);
}
#[test]
fn tempo_change() {
    let t = &[
        0, 0x90, 60, 100, 0x81, 0x70, 0xff, 0x51, 3, 0x0f, 0x42, 0x40, 0x81, 0x70, 0x90, 60, 0, 0,
        0xff, 0x2f, 0,
    ];
    let song = parse(&file(&[t], 0), "tempo.mid").unwrap();
    assert!((song.notes[0].end - 0.75).abs() < 1e-8);
}
#[test]
fn simultaneous_tracks_do_not_merge() {
    let a = &[0, 0x90, 60, 100, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0][..];
    let b = &[0, 0x90, 60, 70, 0x81, 0x70, 0x90, 60, 0, 0, 0xff, 0x2f, 0][..];
    let song = parse(&file(&[a, b], 1), "multitrack.mid").unwrap();
    assert_eq!(song.notes.len(), 2);
    assert!(
        song.notes
            .iter()
            .any(|n| n.track == 0 && (n.end - 0.5).abs() < 1e-8)
    );
    assert!(
        song.notes
            .iter()
            .any(|n| n.track == 1 && (n.end - 0.25).abs() < 1e-8)
    );
}
#[test]
fn retains_origin_track_for_shared_channel_commands() {
    let first = &[
        0, 0xc0, 40, 0, 0xb0, 64, 127, 0, 0xe0, 0, 80, 0, 0x90, 60, 90, 0x81, 0x70, 0x80, 60, 0, 0,
        0xff, 0x2f, 0,
    ][..];
    let second = &[
        0, 0xc0, 12, 0, 0xb0, 7, 96, 0, 0x90, 65, 90, 0x81, 0x70, 0x80, 65, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[first, second], 1), "shared.mid").unwrap();
    assert_eq!(song.commands.len(), 5);
    assert_eq!(song.commands.iter().filter(|c| c.track == 0).count(), 3);
    assert_eq!(song.commands.iter().filter(|c| c.track == 1).count(), 2);
    assert!(song.commands.iter().any(|c| c.track == 1
        && c.command
            == Command::Program {
                channel: 0,
                program: 12
            }));
}
#[test]
fn running_status() {
    let t = &[
        0, 0x90, 60, 80, 0, 64, 90, 0x83, 0x60, 60, 0, 0, 64, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[t], 0), "running.mid").unwrap();
    assert_eq!(song.notes.len(), 2);
}
#[test]
fn rejects_malformed_and_smpte() {
    assert!(parse(b"bad", "bad").is_err());
    let mut data = file(&[&[0, 0xff, 0x2f, 0]], 0);
    data[12] = 0xe0;
    assert!(parse(&data, "bad").is_err());
}
#[test]
fn bundled_filename_title_is_cleaned() {
    assert_eq!(
        display_name("Au Clair de la Lune.2fa6392877a644122e8685a968010f28.mid"),
        "Au Clair de la Lune"
    );
    assert_eq!(display_name("my.song.mid"), "my.song");
    assert_eq!(display_name("no_extension"), "no_extension");
}
#[test]
fn parses_standard_text_metadata_per_track_without_mixing_fields() {
    let first = &[
        0, 0xff, 0x03, 6, b'P', b'i', b'a', b'n', b'o', b'1', 0, 0xff, 0x02, 13, b'2', b'0', b'2',
        b'6', b' ', b'C', b'o', b'p', b'y', b'r', b'i', b'g', b'h', 0, 0xff, 0x04, 5, b'G', b'r',
        b'a', b'n', b'd', 0, 0xff, 0x01, 8, b'g', b'e', b'n', b'e', b'r', b'i', b'c', b'!', 0,
        0xff, 0x05, 5, b'l', b'y', b'r', b'i', b'c', 0x83, 0x60, 0xff, 0x06, 6, b'm', b'a', b'r',
        b'k', b'e', b'r', 0, 0xff, 0x07, 3, b'c', b'u', b'e', 0, 0xff, 0x2f, 0,
    ][..];
    let second = &[
        0, 0xff, 0x03, 5, b'B', b'a', b's', b's', b' ', 0, 0xff, 0x01, 5, b'o', b't', b'h', b'e',
        b'r', 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[first, second], 1), "metadata.mid").unwrap();
    assert_eq!(song.metadata.len(), 2);
    assert_eq!(song.metadata[0].track_name.as_deref(), Some("Piano1"));
    assert_eq!(song.metadata[0].copyright.as_deref(), Some("2026 Copyrigh"));
    assert_eq!(song.metadata[0].instrument_name.as_deref(), Some("Grand"));
    assert_eq!(song.metadata[0].text, ["generic!"]);
    assert_eq!(song.metadata[0].lyrics, ["lyric"]);
    assert_eq!(song.metadata[0].markers, ["marker"]);
    assert_eq!(song.metadata[0].marker_events.len(), 1);
    assert_eq!(song.metadata[0].marker_events[0].text, "marker");
    assert!((song.metadata[0].marker_events[0].at - 0.5).abs() < 1e-9);
    assert_eq!(song.metadata[0].cue_points, ["cue"]);
    assert_eq!(song.metadata[1].track_name.as_deref(), Some("Bass"));
    assert_eq!(song.metadata[1].text, ["other"]);
}
#[test]
fn parses_timed_key_signature_changes_per_track() {
    let first = &[
        0, 0xff, 0x59, 2, 0xfd, 1, // three flats, minor, at t=0
        0x83, 0x60, 0xff, 0x59, 2, 4, 0, // four sharps, major, at 0.5 s
        0, 0xff, 0x2f, 0,
    ][..];
    let second = &[0, 0xff, 0x59, 2, 0, 0, 0, 0xff, 0x2f, 0][..];
    let song = parse(&file(&[first, second], 1), "keys.mid").unwrap();
    assert_eq!(song.metadata[0].key_signatures.len(), 2);
    assert_eq!(song.metadata[0].key_signatures[0].sharps_flats, -3);
    assert!(song.metadata[0].key_signatures[0].minor);
    assert!((song.metadata[0].key_signatures[1].at - 0.5).abs() < 1e-9);
    assert_eq!(song.metadata[0].key_signatures[1].sharps_flats, 4);
    assert!(!song.metadata[0].key_signatures[1].minor);
    assert_eq!(song.metadata[1].key_signatures.len(), 1);
}
#[test]
fn program_controller_and_pitch_bend_at_tempo() {
    let t = &[
        0, 0xc0, 40, 0, 0xb0, 64, 127, 0, 0xe0, 0x00, 0x40, 0, 0x90, 60, 100, 0x83, 0x60, 0x80, 60,
        0, 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[t], 0), "control.mid").unwrap();
    assert_eq!(song.notes.len(), 1);
    assert_eq!(song.commands.len(), 3);
    assert_eq!(
        song.commands[0].command,
        Command::Program {
            channel: 0,
            program: 40
        }
    );
    assert_eq!(
        song.commands[1].command,
        Command::Controller {
            channel: 0,
            controller: 64,
            value: 127
        }
    );
    assert_eq!(
        song.commands[2].command,
        Command::PitchBend {
            channel: 0,
            value: 0
        }
    );
    assert!(song.commands.iter().all(|c| c.at == 0.));
}
#[test]
fn parses_polyphonic_and_channel_pressure_as_timed_commands() {
    use crate::playback::{Action, Timeline};
    let track = &[
        0, 0xa2, 60, 75, 0, 0xd2, 91, 0, 0x92, 60, 88, 0x83, 0x60, 0x82, 60, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[track], 0), "aftertouch.mid").unwrap();
    assert_eq!(song.commands.len(), 2);
    assert_eq!(
        song.commands[0].command,
        Command::KeyPressure {
            channel: 2,
            key: 60,
            value: 75,
        }
    );
    assert_eq!(
        song.commands[1].command,
        Command::ChannelPressure {
            channel: 2,
            value: 91,
        }
    );
    let mut timeline = Timeline::new(&song);
    assert_eq!(
        timeline.advance(0.),
        vec![
            Action::Command(Command::KeyPressure {
                channel: 2,
                key: 60,
                value: 75,
            }),
            Action::Command(Command::ChannelPressure {
                channel: 2,
                value: 91,
            }),
            Action::NoteOn {
                channel: 2,
                pitch: 60,
                velocity: 88,
            },
        ]
    );
}
#[test]
fn complete_sysex_packet_is_preserved_and_scheduled_in_smf_order() {
    use crate::playback::{Action, Timeline};
    let track = &[
        0, 0xf0, 5, 0x7e, 0x7f, 0x09, 0x01, 0xf7, 0, 0x90, 60, 90, 0x83, 0x60, 0x80, 60, 0, 0,
        0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[track], 0), "sysex.mid").unwrap();
    assert_eq!(
        song.commands[0].command,
        Command::SystemExclusive {
            status: 0xf0,
            data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
        }
    );
    assert!(song.commands[0].source_order.is_some());
    let mut timeline = Timeline::new(&song);
    assert_eq!(
        timeline.advance(0.),
        vec![
            Action::Command(Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            },
        ]
    );
}
#[test]
fn sysex_reset_precedes_later_same_tick_program_and_note_events() {
    use crate::playback::{Action, Timeline};
    // The source deliberately puts ProgramChange before SysEx at tick 0.
    // The regression fixture covers a
    // SysEx-first policy for simultaneous output events.
    let track = &[
        0, 0xc0, 40, 0, 0xf0, 5, 0x7e, 0x7f, 0x09, 0x01, 0xf7, 0, 0x90, 60, 90, 0x83, 0x60, 0x80,
        60, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[track], 0), "sysex-reset-order.mid").unwrap();
    assert!(song.commands[0].source_order < song.commands[1].source_order);
    let mut timeline = Timeline::new(&song);
    assert_eq!(
        timeline.advance(0.),
        vec![
            Action::Command(Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 40,
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            },
        ]
    );
}

#[test]
fn seek_after_gm_system_on_does_not_restore_the_pre_reset_patch() {
    use crate::playback::{Action, Timeline};

    // Establish bank 2/program 41, reset to General MIDI, select bank 3
    // without activating it, then attack a note. Seeking to the held note
    // must retain the post-reset active bank/program (0/0).
    let track = &[
        0, 0xc0, 40, 0, 0xb0, 0, 2, 0, 0xc0, 41, 0x83, 0x60, 0xf0, 5, 0x7e, 0x7f, 0x09, 0x01, 0xf7,
        0x83, 0x60, 0xb0, 0, 3, 0x83, 0x60, 0x90, 60, 90, 0x92, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f,
        0,
    ][..];
    let song = parse(&file(&[track], 0), "gm-reset-seek.mid").unwrap();
    let mut timeline = Timeline::new(&song);
    let seek = timeline.seek_routed(2.0);

    assert!(seek.midi.iter().any(|action| matches!(
        action,
        Action::Command(Command::SystemExclusive { status: 0xf0, data })
            if data == &[0x7e, 0x7f, 0x09, 0x01, 0xf7]
    )));
    assert!(seek.midi.iter().any(|action| matches!(
        action,
        Action::NoteOn {
            channel: 0,
            pitch: 60,
            velocity: 90
        }
    )));
    let restored_banks = seek
        .midi
        .iter()
        .filter_map(|action| match action {
            Action::RestoreBank {
                channel: 0,
                msb,
                lsb,
            } => Some((*msb, *lsb)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(restored_banks, vec![(0, 0), (3, 0)]);
    assert!(
        !seek
            .midi
            .iter()
            .any(|action| matches!(action, Action::RestoreProgram { channel: 0, .. })),
        "the GM reset's default program must remain active"
    );
}

#[test]
fn gm_system_on_resets_sustain_state_before_seek_reconstruction() {
    use crate::playback::{Action, Timeline};

    for (reset_after_note_off, system_on) in [(false, 0x01), (true, 0x03)] {
        let mut track = vec![0, 0xb0, 64, 127];
        track.extend_from_slice(&[0x60, 0x90, 60, 90]);
        if reset_after_note_off {
            track.extend_from_slice(&[0x60, 0xf0, 5, 0x7e, 0x7f, 0x09, system_on, 0xf7]);
            track.extend_from_slice(&[0x60, 0x80, 60, 0]);
        } else {
            track.extend_from_slice(&[0x60, 0x80, 60, 0]);
            track.extend_from_slice(&[0x60, 0xf0, 5, 0x7e, 0x7f, 0x09, system_on, 0xf7]);
        }
        track.extend_from_slice(&[0x60, 0xff, 0x2f, 0]);

        let song = parse(&file(&[&track], 0), "gm-reset-pedal-seek.mid").unwrap();
        let mut timeline = Timeline::new(&song);
        let seek = timeline.seek_routed(0.5);
        assert!(
            !seek
                .midi
                .iter()
                .any(|action| matches!(action, Action::NoteOn { .. })),
            "GM System On {system_on:02x}, reset_after_note_off={reset_after_note_off}, left a ghost sustained note after seek: {:?}",
            seek.midi
        );
    }
}
#[test]
fn fragmented_sysex_waits_for_terminator_then_uses_completion_tick() {
    use crate::playback::{Action, Timeline};
    let track = &[
        0, 0xf0, 4, 0x7e, 0x7f, 0x09, 0x01, 0x78, 0xf7, 1, 0xf7, 0, 0x90, 60, 90, 0x83, 0x60, 0x80,
        60, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[track], 0), "fragmented-sysex.mid").unwrap();
    assert_eq!(song.commands.len(), 1);
    assert!((song.commands[0].at - 0.125).abs() < 1e-8);
    assert_eq!(
        song.commands[0].command,
        Command::SystemExclusive {
            status: 0xf0,
            data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
        }
    );
    let mut timeline = Timeline::new(&song);
    assert!(timeline.advance(0.124).is_empty());
    assert_eq!(
        timeline.advance(0.125),
        vec![
            Action::Command(Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            },
        ]
    );

    let incomplete = &[0, 0xf0, 2, 0x7e, 0x7f, 0, 0xff, 0x2f, 0][..];
    assert!(
        parse(&file(&[incomplete], 0), "incomplete-sysex.mid")
            .unwrap()
            .commands
            .is_empty()
    );
}
#[test]
fn parsed_smf_bank_selects_apply_at_program_change_and_survive_seek() {
    use crate::playback::{Action, Timeline};
    let track = &[
        0, 0xb0, 0, 2, 0, 0xb0, 32, 7, 0, 0xc0, 10, 0, 0x90, 60, 90, 0x81, 0x70, 0xb0, 0, 3, 0,
        0xb0, 32, 4, 0x78, 0xb0, 0, 5, 0, 0xb0, 32, 6, 0, 0xc0, 40, 0x84, 0x58, 0x80, 60, 0, 0,
        0xff, 0x2f, 0,
    ][..];
    let song = parse(&file(&[track], 0), "bank-seek.mid").unwrap();
    assert!(
        song.commands
            .iter()
            .all(|event| event.source_order.is_some())
    );
    let mut timeline = Timeline::new(&song);
    assert_eq!(
        timeline.seek(0.75),
        vec![
            Action::Reset,
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 2
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 7
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 10
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 3
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 4
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 5
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 6
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 40
            }),
            Action::RestoreBank {
                channel: 0,
                msb: 2,
                lsb: 7
            },
            Action::RestoreProgram {
                channel: 0,
                program: 10
            },
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90
            },
            Action::RestoreBank {
                channel: 0,
                msb: 5,
                lsb: 6
            },
            Action::RestoreProgram {
                channel: 0,
                program: 40
            },
        ]
    );
}
#[test]
fn simultaneous_cc64_release_respects_original_smf_byte_order() {
    use crate::playback::{Action, Timeline};
    // A note played with pedal down. NoteOff and CC64 up happen at the
    // same tick, but their byte order is significant to MIDI recipients.
    for release_before_pedal_up in [true, false] {
        let mut track = vec![0, 0xb0, 64, 127, 0, 0x90, 60, 90];
        if release_before_pedal_up {
            track.extend_from_slice(&[0x83, 0x60, 0x80, 60, 0, 0, 0xb0, 64, 0]);
        } else {
            track.extend_from_slice(&[0x83, 0x60, 0xb0, 64, 0, 0, 0x80, 60, 0]);
        }
        track.extend_from_slice(&[0, 0xff, 0x2f, 0]);
        let song = parse(&file(&[&track], 0), "pedal-order.mid").unwrap();
        assert_eq!(song.notes.len(), 1);
        assert!(song.notes[0].source_order.is_some());
        assert_eq!(song.commands.len(), 2);
        assert!(song.commands.iter().all(|c| c.source_order.is_some()));
        let mut timeline = Timeline::new(&song);
        assert!(matches!(
            timeline.advance(0.).as_slice(),
            [
                Action::Command(Command::Controller {
                    controller: 64,
                    value: 127,
                    ..
                }),
                Action::NoteOn { pitch: 60, .. }
            ]
        ));
        let actual = timeline.advance(0.5);
        if release_before_pedal_up {
            assert!(
                matches!(
                    actual.as_slice(),
                    [
                        Action::NoteOff { pitch: 60, .. },
                        Action::Command(Command::Controller {
                            controller: 64,
                            value: 0,
                            ..
                        })
                    ]
                ),
                "{actual:?}"
            );
        } else {
            assert!(
                matches!(
                    actual.as_slice(),
                    [
                        Action::Command(Command::Controller {
                            controller: 64,
                            value: 0,
                            ..
                        }),
                        Action::NoteOff { pitch: 60, .. }
                    ]
                ),
                "{actual:?}"
            );
        }
        assert!(
            !timeline
                .seek(0.5)
                .iter()
                .any(|a| matches!(a, Action::NoteOn { .. }))
        );
    }
}
#[test]
fn simultaneous_note_on_before_program_remains_in_source_order() {
    use crate::playback::{Action, Timeline};
    let track = [
        0, 0x90, 60, 95, 0, 0xc0, 13, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ];
    let song = parse(&file(&[&track], 0), "program-after-attack.mid").unwrap();
    let mut timeline = Timeline::new(&song);
    assert_eq!(
        timeline.advance(0.),
        vec![
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 95
            },
            Action::Command(Command::Program {
                channel: 0,
                program: 13
            })
        ]
    );
}
#[test]
fn seek_at_same_tick_program_change_restores_earlier_voice_patch() {
    use crate::playback::{Action, Timeline};
    // The note begins first and only then a program change follows at tick 0.
    // A program change must not retimbre the already sounding note.
    let track = [
        0, 0x90, 60, 95, 0, 0xc0, 13, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ];
    let song = parse(&file(&[&track], 0), "instant-program-change.mid").unwrap();
    assert_eq!(
        Timeline::new(&song).seek(0.25),
        vec![
            Action::Reset,
            Action::Command(Command::Program {
                channel: 0,
                program: 13
            }),
            Action::RestoreProgram {
                channel: 0,
                program: 0
            },
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 95
            },
            Action::RestoreProgram {
                channel: 0,
                program: 13
            },
        ]
    );
}

#[test]
fn generated_instrument_command_precedes_smf_attack_at_same_time() {
    use crate::playback::{Action, Timeline};
    let track = [0, 0x90, 60, 95, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0];
    let mut song = parse(&file(&[&track], 0), "override.mid").unwrap();
    song.commands.push(TimedCommand {
        source_order: None,
        at: 0.,
        track: 0,
        command: Command::Program {
            channel: 0,
            program: 72,
        },
    });
    assert_eq!(
        Timeline::new(&song).advance(0.),
        vec![
            Action::Command(Command::Program {
                channel: 0,
                program: 72
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 95
            }
        ]
    );
}
#[test]
fn same_pitch_overlapping_notes_pair_fifo() {
    // Two note-ons for C4 on the same track before either note-off.
    // MIDI note-offs must release the oldest started voice first.
    let t = &[
        0, 0x90, 60, 80, 0x81, 0x70, 0x90, 60, 100, 0x81, 0x70, 0x80, 60, 0, 0x81, 0x70, 0x80, 60,
        0, 0, 0xff, 0x2f, 0,
    ];
    let song = parse(&file(&[t], 0), "overlap.mid").unwrap();
    assert_eq!(song.notes.len(), 2);
    let first = song.notes.iter().find(|n| n.velocity == 80).unwrap();
    let second = song.notes.iter().find(|n| n.velocity == 100).unwrap();
    assert!((first.start - 0.).abs() < 1e-8);
    assert!((first.end - 0.5).abs() < 1e-8);
    assert!((second.start - 0.25).abs() < 1e-8);
    assert!((second.end - 0.75).abs() < 1e-8);
}
#[test]
fn multitrack_seek_preserves_onset_program_across_mid_song_change() {
    use crate::playback::{Action, Timeline};
    // Track 0: program 10 + C4 at 0; program 40 at tick 240,
    // C4 off at tick 480. Track 1: G4 starts on the shared channel
    // at tick 240, after track 0's program switch.
    let first = [
        0, 0xc0, 10, 0, 0x90, 60, 100, 0x81, 0x70, 0xc0, 40, 0x81, 0x70, 0x80, 60, 0, 0, 0xff,
        0x2f, 0,
    ];
    let second = [
        0x81, 0x70, 0x90, 67, 75, 0x81, 0x70, 0x80, 67, 0, 0, 0xff, 0x2f, 0,
    ];
    let song = parse(&file(&[&first, &second], 1), "programs-shared-channel.mid").unwrap();
    assert_eq!(song.notes.len(), 2);
    assert_eq!(song.commands.len(), 2);
    let mut line = Timeline::new(&song);
    assert_eq!(
        line.seek(0.3),
        vec![
            Action::Reset,
            Action::Command(Command::Program {
                channel: 0,
                program: 10
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 40
            }),
            Action::RestoreProgram {
                channel: 0,
                program: 10
            },
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 100
            },
            Action::RestoreProgram {
                channel: 0,
                program: 40
            },
            Action::NoteOn {
                channel: 0,
                pitch: 67,
                velocity: 75
            },
        ],
        "Seeking past a program change must not resurrect the older C4 with the new G4 patch"
    );
    assert_eq!(
        line.advance(0.5),
        vec![
            Action::NoteOff {
                channel: 0,
                pitch: 60
            },
            Action::NoteOff {
                channel: 0,
                pitch: 67
            }
        ]
    );
}
#[test]
fn missing_note_off_keeps_duration_long_enough() {
    let song = parse(
        &file(&[&[0, 0x90, 64, 100, 0, 0xff, 0x2f, 0]], 0),
        "dangling.mid",
    )
    .unwrap();
    assert_eq!(song.notes.len(), 1);
    assert!(song.duration >= song.notes[0].end);
    assert!(song.duration >= 0.1);
}
#[test]
fn parsed_multitrack_override_preserves_bank_pedal_and_bend_on_both_channels() {
    use crate::instrument_program::{apply_in_place, program_for_part};
    use crate::parts::Part;
    use crate::playback::{Action, Timeline};
    use std::collections::BTreeMap;
    // Both format-1 tracks share MIDI channel zero. The first track
    // carries channel-global bank selects, CC64 and pitch bend; the
    // second is overridden and routed to a spare channel.
    let first = &[
        0, 0xb0, 0, 2, 0, 0xb0, 32, 7, 0, 0xb0, 64, 127, 0, 0xe0, 0, 80, 0, 0xc0, 41, 0, 0x90, 60,
        92, 0x81, 0x70, 0xb0, 0, 3, 0, 0xb0, 32, 4, 0, 0xc0, 42, 0x81, 0x70, 0x80, 60, 0, 0x83,
        0x60, 0xb0, 64, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let second = &[0, 0x90, 67, 76, 0x83, 0x60, 0x80, 67, 0, 0, 0xff, 0x2f, 0][..];
    let mut score = parse(&file(&[first, second], 1), "shared-bend-pedal.mid").unwrap();
    let part = Part {
        track: 1,
        channel: 0,
    };
    assert_eq!(program_for_part(&score, part), 41);
    apply_in_place(&mut score, &BTreeMap::from([(part, 72)])).unwrap();
    let target = score.notes.iter().find(|n| n.track == 1).unwrap().channel;
    assert_ne!(target, 0);
    assert_eq!(
        program_for_part(
            &score,
            Part {
                track: 1,
                channel: target
            }
        ),
        72
    );
    let mut line = Timeline::new(&score);
    let start = line.advance(0.);
    assert_eq!(
        start
            .iter()
            .filter_map(|action| match action {
                Action::Command(Command::Controller {
                    channel,
                    controller,
                    value,
                }) if matches!(controller, 0 | 32) => {
                    Some((*channel, *controller, *value))
                }
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![(0, 0, 2), (target, 0, 2), (0, 32, 7), (target, 32, 7)]
    );
    assert!(start.contains(&Action::Command(Command::Program {
        channel: target,
        program: 72
    })));
    let target_patch_start = start
        .iter()
        .position(|action| {
            *action
                == Action::Command(Command::Controller {
                    channel: target,
                    controller: 32,
                    value: 7,
                })
        })
        .unwrap();
    let target_override_start = start
        .iter()
        .rposition(|action| {
            *action
                == Action::Command(Command::Program {
                    channel: target,
                    program: 72,
                })
        })
        .unwrap();
    let first_target_program = start
        .iter()
        .position(|action| {
            *action
                == Action::Command(Command::Program {
                    channel: target,
                    program: 72,
                })
        })
        .unwrap();
    assert!(
        first_target_program > target_patch_start,
        "The selected instrument must activate the bank after both source bank selectors"
    );
    let target_attack = start
        .iter()
        .position(|action| {
            *action
                == Action::NoteOn {
                    channel: target,
                    pitch: 67,
                    velocity: 76,
                }
        })
        .unwrap();
    assert!(target_attack > target_override_start);
    assert!(start.contains(&Action::Command(Command::Program {
        channel: 0,
        program: 41
    })));
    assert!(start.contains(&Action::Command(Command::Controller {
        channel: target,
        controller: 64,
        value: 127
    })));
    assert!(start.contains(&Action::Command(Command::PitchBend {
        channel: target,
        value: 2048
    })));
    assert!(start.contains(&Action::NoteOn {
        channel: 0,
        pitch: 60,
        velocity: 92
    }));
    assert!(start.contains(&Action::NoteOn {
        channel: target,
        pitch: 67,
        velocity: 76
    }));
    let prepared = line.advance(0.25);
    assert_eq!(
        prepared
            .iter()
            .filter_map(|action| match action {
                Action::Command(Command::Controller {
                    channel,
                    controller,
                    value,
                }) if matches!(controller, 0 | 32) => {
                    Some((*channel, *controller, *value))
                }
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![(0, 0, 3), (target, 0, 3), (0, 32, 4), (target, 32, 4)]
    );
    let later_bank = prepared
        .iter()
        .rposition(|action| {
            *action
                == Action::Command(Command::Controller {
                    channel: target,
                    controller: 32,
                    value: 4,
                })
        })
        .unwrap();
    let later_override = prepared
        .iter()
        .rposition(|action| {
            *action
                == Action::Command(Command::Program {
                    channel: target,
                    program: 72,
                })
        })
        .unwrap();
    assert!(later_override > later_bank);
    let at_release = line.advance(0.5);
    assert_eq!(
        at_release,
        vec![
            Action::NoteOff {
                channel: 0,
                pitch: 60
            },
            Action::NoteOff {
                channel: target,
                pitch: 67
            },
        ]
    );
    let sustained = line.seek(0.75);
    for expected in [
        Action::RestoreBank {
            channel: 0,
            msb: 2,
            lsb: 7,
        },
        Action::RestoreBank {
            channel: target,
            msb: 2,
            lsb: 7,
        },
        Action::RestoreBank {
            channel: 0,
            msb: 3,
            lsb: 4,
        },
        Action::RestoreBank {
            channel: target,
            msb: 3,
            lsb: 4,
        },
    ] {
        assert!(
            sustained.contains(&expected),
            "Missing bank restoration: {expected:?}"
        );
    }
    for (channel, pitch, velocity) in [(0, 60, 92), (target, 67, 76)] {
        assert!(sustained.contains(&Action::NoteOn {
            channel,
            pitch,
            velocity
        }));
        assert!(sustained.contains(&Action::NoteOff { channel, pitch }));
    }
    assert!(
        line.seek(1.)
            .iter()
            .all(|a| !matches!(a, Action::NoteOn { .. }))
    );
}

#[test]
fn parsed_shared_override_activates_bank_selects_before_first_attack_without_source_program() {
    use crate::instrument_program::apply_in_place;
    use crate::parts::Part;
    use crate::playback::{Action, SynthAction, Timeline};
    use std::collections::BTreeMap;
    let conductor = &[
        0x83, 0x60, 0xb0, 0, 2, 0, 0xb0, 32, 7, 0, 0xb0, 64, 127, 0, 0xe0, 0, 80, 0, 0xff, 0x2f, 0,
    ][..];
    let selected = &[
        0x83, 0x60, 0x90, 60, 90, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let shared = &[
        0x83, 0x60, 0x90, 67, 80, 0x83, 0x60, 0x80, 67, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let mut score = parse(
        &file(&[conductor, selected, shared], 1),
        "bank-no-program.mid",
    )
    .unwrap();
    let part = Part {
        track: 1,
        channel: 0,
    };
    let second_part = Part {
        track: 2,
        channel: 0,
    };
    apply_in_place(&mut score, &BTreeMap::from([(part, 72), (second_part, 40)])).unwrap();
    let target = score
        .notes
        .iter()
        .find(|note| note.track == part.track)
        .unwrap()
        .channel;
    assert_ne!(target, 0);
    let second_target = score
        .notes
        .iter()
        .find(|note| note.track == second_part.track)
        .unwrap()
        .channel;
    assert_ne!(second_target, target);
    assert_eq!(
        score
            .notes
            .iter()
            .find(|note| note.track == part.track)
            .unwrap()
            .start,
        0.5
    );
    assert!(score.commands.iter().any(|event| {
        event.at == 0.5
            && event.source_order.is_some()
            && event.command
                == Command::Program {
                    channel: target,
                    program: 72,
                }
    }));

    let output = Timeline::new(&score).advance_routed(0.5);
    let target_events = output
        .midi
        .iter()
        .filter(|action| match action {
            Action::Command(Command::Controller { channel, .. })
            | Action::Command(Command::Program { channel, .. })
            | Action::Command(Command::PitchBend { channel, .. })
            | Action::NoteOn { channel, .. } => *channel == target,
            _ => false,
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        target_events,
        vec![
            Action::Command(Command::Controller {
                channel: target,
                controller: 0,
                value: 2,
            }),
            Action::Command(Command::Controller {
                channel: target,
                controller: 32,
                value: 7,
            }),
            Action::Command(Command::Controller {
                channel: target,
                controller: 64,
                value: 127,
            }),
            Action::Command(Command::PitchBend {
                channel: target,
                value: 2048,
            }),
            Action::Command(Command::Program {
                channel: target,
                program: 72,
            }),
            Action::NoteOn {
                channel: target,
                pitch: 60,
                velocity: 90,
            },
        ],
        "the synthetic override ProgramChange must activate the pending bank before the first note"
    );
    let target_synth_events = output
        .synth
        .iter()
        .filter(|action| match action {
            SynthAction::Command(Command::Controller { channel, .. })
            | SynthAction::Command(Command::Program { channel, .. })
            | SynthAction::Command(Command::PitchBend { channel, .. })
            | SynthAction::NoteOn { channel, .. } => *channel == target,
            _ => false,
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        target_synth_events,
        vec![
            SynthAction::Command(Command::Controller {
                channel: target,
                controller: 0,
                value: 2,
            }),
            SynthAction::Command(Command::Controller {
                channel: target,
                controller: 32,
                value: 7,
            }),
            SynthAction::Command(Command::Controller {
                channel: target,
                controller: 64,
                value: 127,
            }),
            SynthAction::Command(Command::PitchBend {
                channel: target,
                value: 2048,
            }),
            SynthAction::Command(Command::Program {
                channel: target,
                program: 72,
            }),
            SynthAction::NoteOn {
                note_id: 0,
                channel: target,
                pitch: 60,
                velocity: 90,
            },
        ]
    );
    let second_target_events = output
        .midi
        .iter()
        .filter(|action| match action {
            Action::Command(Command::Controller { channel, .. })
            | Action::Command(Command::Program { channel, .. })
            | Action::Command(Command::PitchBend { channel, .. })
            | Action::NoteOn { channel, .. } => *channel == second_target,
            _ => false,
        })
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        second_target_events,
        vec![
            Action::Command(Command::Controller {
                channel: second_target,
                controller: 0,
                value: 2,
            }),
            Action::Command(Command::Controller {
                channel: second_target,
                controller: 32,
                value: 7,
            }),
            Action::Command(Command::Controller {
                channel: second_target,
                controller: 64,
                value: 127,
            }),
            Action::Command(Command::PitchBend {
                channel: second_target,
                value: 2048,
            }),
            Action::Command(Command::Program {
                channel: second_target,
                program: 40,
            }),
            Action::NoteOn {
                channel: second_target,
                pitch: 67,
                velocity: 80,
            },
        ]
    );
}

#[test]
fn shared_channel_overrides_reserve_percussion_channel_and_preserve_its_events() {
    use crate::instrument_program::apply_in_place;
    use crate::parts::Part;
    use crate::playback::{Action, Timeline};
    use std::collections::BTreeMap;

    let controls = &[
        0, 0xb0, 0, 2, 0, 0xb0, 32, 7, 0, 0xb9, 64, 127, 0, 0xff, 0x2f, 0,
    ][..];
    let first = &[
        0x83, 0x60, 0x90, 60, 90, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let second = &[
        0x83, 0x60, 0x90, 67, 80, 0x83, 0x60, 0x80, 67, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let percussion = &[
        0x83, 0x60, 0x99, 35, 100, 0x83, 0x60, 0x89, 35, 0, 0, 0xff, 0x2f, 0,
    ][..];
    let mut score = parse(
        &file(&[controls, first, second, percussion], 1),
        "shared-overrides-with-percussion.mid",
    )
    .unwrap();
    let parts = BTreeMap::from([
        (
            Part {
                track: 1,
                channel: 0,
            },
            40,
        ),
        (
            Part {
                track: 2,
                channel: 0,
            },
            72,
        ),
    ]);
    apply_in_place(&mut score, &parts).unwrap();

    let targets = score
        .notes
        .iter()
        .filter(|note| note.channel != 9)
        .map(|note| note.channel)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(targets.len(), 2);
    assert!(!targets.contains(&9));
    let drums = score.notes.iter().find(|note| note.channel == 9).unwrap();
    assert_eq!((drums.track, drums.pitch), (3, 35));

    let output = Timeline::new(&score).advance_routed(0.5);
    for target in targets {
        let expected_program = if score
            .notes
            .iter()
            .any(|note| note.channel == target && note.track == 1)
        {
            40
        } else {
            72
        };
        let msb = output
                .midi
                .iter()
                .position(|action| {
                    matches!(action, Action::Command(crate::midi::Command::Controller { channel, controller: 0, value: 2 }) if *channel == target)
                })
                .unwrap();
        let lsb = output
                .midi
                .iter()
                .position(|action| {
                    matches!(action, Action::Command(crate::midi::Command::Controller { channel, controller: 32, value: 7 }) if *channel == target)
                })
                .unwrap();
        let program = output
            .midi
            .iter()
            .position(|action| {
                *action
                    == Action::Command(crate::midi::Command::Program {
                        channel: target,
                        program: expected_program,
                    })
            })
            .unwrap();
        let note = output
            .midi
            .iter()
            .position(
                |action| matches!(action, Action::NoteOn { channel, .. } if *channel == target),
            )
            .unwrap();
        assert!(msb < lsb && lsb < program && program < note);
    }
    assert!(
        output
            .midi
            .contains(&Action::Command(crate::midi::Command::Controller {
                channel: 9,
                controller: 64,
                value: 127,
            }))
    );
    assert!(output.midi.contains(&Action::NoteOn {
        channel: 9,
        pitch: 35,
        velocity: 100,
    }));
}

#[test]
fn shared_override_rejects_when_command_only_tracks_reserve_every_melodic_channel() {
    use crate::instrument_program::apply_in_place;
    use crate::parts::Part;
    use std::collections::BTreeMap;

    let first = vec![0, 0x90, 60, 90, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0];
    let second = vec![0, 0x90, 67, 80, 0x83, 0x60, 0x80, 67, 0, 0, 0xff, 0x2f, 0];
    let mut tracks = vec![first, second];
    for channel in (1u8..16).filter(|channel| *channel != 9) {
        tracks.push(vec![0, 0xb0 | channel, 7, 100, 0, 0xff, 0x2f, 0]);
    }
    let track_refs = tracks.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let mut song = parse(&file(&track_refs, 1), "command-only-channel-exhaustion.mid").unwrap();
    let before = song.clone();
    let result = apply_in_place(
        &mut song,
        &BTreeMap::from([(
            Part {
                track: 1,
                channel: 0,
            },
            40,
        )]),
    );

    assert_eq!(
        result,
        Err("Aucun canal MIDI libre pour isoler cet instrument".into())
    );
    assert_eq!(song.notes, before.notes);
    assert_eq!(song.commands, before.commands);
}

// Lot 8 (ATY-2, ATY-3, ATY-4): atypical but legitimate files, and
// explicit refusals of everything else.
fn rmid(smf: &[u8], info_chunk: bool) -> Vec<u8> {
    let mut body = b"RMID".to_vec();
    if info_chunk {
        // An odd-sized chunk before `data` exercises RIFF padding.
        body.extend_from_slice(b"LIST\x03\0\0\0abc\0");
    }
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(smf.len() as u32).to_le_bytes());
    body.extend_from_slice(smf);
    if smf.len() % 2 == 1 {
        body.push(0);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}
fn err(bytes: &[u8]) -> String {
    parse(bytes, "x.mid").unwrap_err().0
}
const ONE_NOTE: &[u8] = b"\0\x90\x3c\x40\x83\x60\x80\x3c\0\0\xff\x2f\0";
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn smf_format_2_plays_patterns_sequentially_with_reset_tempo() {
    // Pattern 1 runs at 240 BPM and ends at tick 960 (0.5 s).
    let first = b"\0\xff\x51\x03\x03\xd0\x90\0\x90\x3c\x40\x83\x60\x80\x3c\0\x83\x60\xff\x2f\0";
    // Pattern 2 has no tempo: it starts at the SMF default, 120 BPM.
    let second = b"\0\x90\x3e\x40\x83\x60\x80\x3e\0\0\xff\x2f\0";
    // Pattern 3 sets its own tempo, 60 BPM.
    let third = b"\0\xff\x51\x03\x0f\x42\x40\0\x90\x40\x40\x83\x60\x80\x40\0\0\xff\x2f\0";
    let bytes = file(&[first, second, third], 2);
    let song = parse(&bytes, "motifs.mid").unwrap();
    assert_eq!(song.tracks, 3);
    let spans: Vec<_> = song
        .notes
        .iter()
        .map(|n| (n.track, n.pitch, n.start, n.end))
        .collect();
    assert_eq!(spans.len(), 3);
    for (got, want) in spans
        .iter()
        .zip([(0, 60, 0., 0.25), (1, 62, 0.5, 1.0), (2, 64, 1.0, 2.0)])
    {
        assert_eq!((got.0, got.1), (want.0, want.1));
        assert!(close(got.2, want.2) && close(got.3, want.3), "{got:?}");
    }
    assert!(close(song.duration, 2.0));
    // Each pattern restarts its own 4/4 measures.
    let measures = measure_grid(&bytes).unwrap();
    assert!(
        measures
            .iter()
            .any(|m| m.ticks.is_some_and(|t| t.0 == 960.) && close(m.start, 0.5))
    );
    assert!(
        measures
            .iter()
            .any(|m| m.ticks.is_some_and(|t| t.0 == 1440.) && close(m.start, 1.0))
    );
    assert!(score_timing(&bytes).is_ok());
    assert_eq!(parse_metadata(&bytes).unwrap().len(), 3);
    // Format 3 does not exist.
    let mut unknown = bytes.clone();
    unknown[9] = 3;
    assert!(err(&unknown).contains("Format SMF 3 inconnu"));
}

#[test]
fn smf2_closes_hanging_notes_and_resets_channels_before_next_pattern() {
    // First pattern leaves a note and pedal held, with altered bank,
    // program, expression, volume, pan and pitch bend.
    let first = b"\0\xb0\x00\x02\0\xb0\x20\x03\0\xc0\x28\0\xb0\x40\x7f\0\xb0\x07\x20\0\xb0\x0a\x00\0\xb0\x0b\x10\0\xe0\x00\x70\0\x90\x3c\x40\x83\x60\xff\x2f\0";
    let second = b"\0\x90\x3c\x50\x83\x60\x80\x3c\0\0\xff\x2f\0";
    let bytes = file(&[first, second], 2);
    let song = parse(&bytes, "patterns.mid").unwrap();
    assert_eq!(song.notes.len(), 2);
    assert_eq!((song.notes[0].start, song.notes[0].end), (0., 0.5));
    assert_eq!((song.notes[1].start, song.notes[1].end), (0.5, 1.));
    let (score, native) = score_timing_with_native(&bytes, &song).unwrap();
    assert!(native.is_none());
    assert_eq!(
        score
            .unwrap()
            .notes
            .iter()
            .map(|n| (n.start_tick, n.end_tick))
            .collect::<Vec<_>>(),
        vec![(0, 480), (480, 960)]
    );
    let mut timeline = crate::playback::Timeline::new(&song);
    timeline.advance(0.25);
    let events = timeline.advance(0.5);
    use crate::playback::Action;
    let off = events
        .iter()
        .position(|a| {
            matches!(
                a,
                Action::NoteOff {
                    channel: 0,
                    pitch: 60
                }
            )
        })
        .unwrap();
    let on = events
        .iter()
        .position(|a| {
            matches!(
                a,
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 80
                }
            )
        })
        .unwrap();
    assert!(off < on);
    for (controller, value) in [
        (120, 0),
        (121, 0),
        (64, 0),
        (0, 0),
        (32, 0),
        (7, 100),
        (10, 64),
        (11, 127),
    ] {
        let reset = events.iter().position(|a| matches!(a, Action::Command(Command::Controller {channel:0,controller:c,value:v}) if (*c,*v)==(controller,value))).unwrap();
        assert!(off < reset && reset < on);
    }
    assert!(events[..on].contains(&Action::Command(Command::Program {
        channel: 0,
        program: 0
    })));
    assert!(events[..on].contains(&Action::Command(Command::PitchBend {
        channel: 0,
        value: 0
    })));
    let seek = timeline.seek(0.75);
    assert_eq!(
        seek.iter()
            .filter(|a| matches!(a, Action::NoteOn { .. }))
            .count(),
        1
    );
    assert!(seek.contains(&Action::NoteOn {
        channel: 0,
        pitch: 60,
        velocity: 80
    }));
    // Ordinary format-1 files must retain their former independent-track semantics.
    assert!(
        !parse(&file(&[first, second], 1), "parallel.mid")
            .unwrap()
            .commands
            .iter()
            .any(|c| matches!(
                c.command,
                Command::Controller {
                    controller: 120,
                    ..
                }
            ))
    );
}

#[test]
fn rmi_riff_container_is_unwrapped_or_refused_clearly() {
    let smf = file(&[ONE_NOTE], 0);
    let plain = parse(&smf, "a.mid").unwrap();
    for info in [false, true] {
        let rmi = rmid(&smf, info);
        assert_eq!(smf_payload(&rmi).unwrap(), smf.as_slice());
        let song = parse(&rmi, "chanson.rmi").unwrap();
        assert_eq!(song.name, "chanson");
        assert_eq!(song.notes, plain.notes);
        assert_eq!(beat_grid(&rmi).unwrap(), beat_grid(&smf).unwrap());
        assert_eq!(parse_metadata(&rmi).unwrap(), parse_metadata(&smf).unwrap());
    }
    // A wrong (too large) RIFF size is tolerated; reads stay in bounds.
    let mut sized = rmid(&smf, true);
    sized[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(parse(&sized, "a.rmi").unwrap().notes, plain.notes);
    assert_eq!(smf_payload(&smf).unwrap(), smf.as_slice());

    let mut wave = rmid(&smf, false);
    wave[8..12].copy_from_slice(b"WAVE");
    assert!(err(&wave).contains("seul RIFF RMID"));
    assert!(err(b"RIFF\0\0").contains("RIFF tronqué"));
    assert!(err(b"RIFF\x04\0\0\0RMID").contains("sans bloc data"));
    let mut info_only = b"RIFF\x0e\0\0\0RMIDLIST\x02\0\0\0ab".to_vec();
    assert!(err(&info_only).contains("sans bloc data"));
    info_only.extend_from_slice(b"data\xff\0\0\0MThd");
    let riff_size = (info_only.len() - 8) as u32;
    info_only[4..8].copy_from_slice(&riff_size.to_le_bytes());
    assert!(err(&info_only).contains("data RMI tronqué"));
    // The RMI payload must itself be a valid SMF.
    let mut not_smf = rmid(b"MThX", false);
    assert!(err(&not_smf).contains("MThd"));
    not_smf.truncate(not_smf.len() - 2);
    assert!(parse(&not_smf, "x.rmi").is_err());
}

#[test]
fn kar_karaoke_text_and_lyrics_are_kept_with_latin1_fallback() {
    let mut words = Vec::new();
    let entries: [(u8, u8, &[u8]); 8] = [
        (0, 0x03, b"Words"),
        (0, 0x01, b"@KMIDI KARAOKE FILE"),
        (0, 0x01, b"@TChanson"),
        (0, 0x01, b"@LFRA"),
        (0x60, 0x01, b"\\Caf\xe9"),
        (0x60, 0x01, b" au"),
        (0x60, 0x01, b"/lait"),
        (0x60, 0x05, "crème".as_bytes()),
    ];
    for (delta, kind, text) in entries {
        words.extend_from_slice(&[delta, 0xff, kind, text.len() as u8]);
        words.extend_from_slice(text);
    }
    words.extend_from_slice(b"\0\xff\x2f\0");
    let bytes = file(&[ONE_NOTE, &words], 1);
    let song = parse(&bytes, "Chanson.KAR").unwrap();
    assert_eq!(song.name, "Chanson");
    assert_eq!(song.notes.len(), 1);
    let meta = &song.metadata[1];
    assert_eq!(meta.track_name.as_deref(), Some("Words"));
    assert_eq!(
        meta.text,
        [
            "@KMIDI KARAOKE FILE",
            "@TChanson",
            "@LFRA",
            "\\Café",
            "au",
            "/lait"
        ]
    );
    assert_eq!(meta.lyrics, ["crème"]);
    assert_eq!(parse_metadata(&bytes).unwrap()[1].text, meta.text);
    assert_eq!(display_name("Chanson.kar"), "Chanson");
    assert_eq!(display_name("Chanson.RMI"), "Chanson");
}

#[test]
fn extreme_tempos_have_finite_bounded_durations() {
    let track = |tempo: [u8; 3]| {
        let mut t = vec![0, 0xff, 0x51, 3];
        t.extend_from_slice(&tempo);
        t.extend_from_slice(ONE_NOTE);
        t
    };
    // Slowest tempo (2^24 - 1 µs per quarter): 480 ticks last 16.78 s.
    let slow = parse(&file(&[&track([0xff; 3])], 0), "lent.mid").unwrap();
    assert!(close(slow.notes[0].end, 16.777_215));
    // Fastest tempo (1 µs per quarter): the note keeps a minimal length.
    let fast = parse(&file(&[&track([0, 0, 1])], 0), "vite.mid").unwrap();
    assert!(close(fast.notes[0].end, 0.001));
    assert!(fast.duration.is_finite() && fast.duration > 0.);
    // A zero tempo is invalid and ignored: the default tempo remains.
    let zero = parse(&file(&[&track([0; 3])], 0), "zero.mid").unwrap();
    assert!(close(zero.notes[0].end, 0.5));
    // Extreme resolutions.
    for division in [1u16, 0x7fff] {
        let song = parse(&file_with_division(&[ONE_NOTE], 0, division), "r.mid").unwrap();
        assert!(song.duration.is_finite() && song.duration > 0.);
    }
    assert!(err(&file_with_division(&[ONE_NOTE], 0, 0)).contains("Résolution MIDI nulle"));
    assert!(err(&file_with_division(&[ONE_NOTE], 0, 0xe800)).contains("SMPTE"));
    // The slowest tempo, one tick per quarter and the largest delta give
    // decades of silence: refused, by every entry point using the timeline.
    let mut absurd = vec![0, 0xff, 0x51, 3, 0xff, 0xff, 0xff];
    absurd.extend_from_slice(b"\xff\xff\xff\x7f\xff\x2f\0");
    let absurd = file_with_division(&[&absurd], 0, 1);
    assert!(err(&absurd).contains("Durée MIDI aberrante"));
    assert!(beat_grid(&absurd).is_err() && score_timing(&absurd).is_err());
    // The same delta at the fastest tempo stays a short, valid file.
    let mut quick = vec![0, 0xff, 0x51, 3, 0, 0, 1];
    quick.extend_from_slice(b"\xff\xff\xff\x7f\xff\x2f\0");
    let quick = parse(&file_with_division(&[&quick], 0, 0x7fff), "q.mid").unwrap();
    assert!(quick.duration.is_finite() && quick.duration < 1.);
}

#[test]
fn header_extensions_trailing_bytes_and_alien_chunks() {
    let plain = parse(&file(&[ONE_NOTE], 0), "a.mid").unwrap();
    // MThd longer than 6 bytes: extra fields are skipped.
    let mut long = b"MThd\0\0\0\x0a\0\0\0\x01\x01\xe0\xde\xad\xbe\xef".to_vec();
    long.extend_from_slice(&file(&[ONE_NOTE], 0)[14..]);
    assert_eq!(parse(&long, "a.mid").unwrap().notes, plain.notes);
    let mut short = file(&[ONE_NOTE], 0);
    short[7] = 4;
    assert!(err(&short).contains("inférieure à 6"));
    let mut huge = file(&[ONE_NOTE], 0);
    huge[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(err(&huge).contains("En-tête MIDI tronqué"));
    assert!(err(b"MThd\0\0").contains("En-tête MIDI tronqué"));
    assert!(err(b"").contains("MThd"));
    assert!(err(b"not midi").contains("Fichier non MIDI"));
    // Bytes after the last announced track are ignored.
    let mut trailing = file(&[ONE_NOTE], 0);
    trailing.extend_from_slice(b"\0\0\x1a\xff garbage MTrk");
    assert_eq!(parse(&trailing, "a.mid").unwrap().notes, plain.notes);
    // Unknown chunks are skipped, as the SMF specification requires.
    let mut alien = file(&[], 0);
    alien[11] = 1;
    alien.extend_from_slice(b"XFIH\0\0\0\x03abc");
    alien.extend_from_slice(&file(&[ONE_NOTE], 0)[14..]);
    assert_eq!(parse(&alien, "a.mid").unwrap().notes, plain.notes);
    let mut garbage = file(&[], 0);
    garbage[11] = 1;
    garbage.extend_from_slice(b"\0\x90\x3c\x40\0\0\0\0");
    assert!(err(&garbage).contains("Bloc MTrk absent"));
    // Missing or truncated tracks.
    let mut missing = file(&[ONE_NOTE, ONE_NOTE], 1);
    missing[11] = 3;
    assert!(err(&missing).contains("3 piste(s) annoncée(s), 2 trouvée(s)"));
    let mut cut = file(&[ONE_NOTE], 0);
    cut.truncate(cut.len() - 2);
    assert!(err(&cut).contains("piste 1 incomplète"));
    cut.truncate(16);
    assert!(err(&cut).contains("en-tête de la piste 1 incomplet"));
    // Track count limits.
    let mut none = file(&[], 1);
    assert!(err(&none).contains("sans aucune piste"));
    none[10..12].copy_from_slice(&(MAX_TRACKS + 1).to_be_bytes());
    assert!(parse(&none, "x.mid").unwrap_err().is_resource_limit());
}

#[test]
fn empty_tracks_and_missing_end_of_track_are_accepted() {
    let no_eot = b"\0\x90\x3e\x40\x60\x80\x3e\0";
    let bytes = file(&[b"", b"\0\xff\x2f\0", no_eot, ONE_NOTE], 1);
    let song = parse(&bytes, "vides.mid").unwrap();
    assert_eq!(song.tracks, 4);
    assert_eq!(song.metadata.len(), 4);
    let mut tracks: Vec<_> = song.notes.iter().map(|n| n.track).collect();
    tracks.sort_unstable();
    assert_eq!(tracks, [2, 3]);
    // A file made only of empty tracks is valid but silent.
    let silent = parse(&file(&[b"", b""], 1), "rien.mid").unwrap();
    assert!(silent.notes.is_empty());
    assert!(silent.duration.is_finite() && silent.duration > 0.);
    assert!(beat_grid(&file(&[b""], 0)).is_ok());
    assert!(measure_grid(&file(&[b""], 2)).is_ok());
    // Data after End of Track inside its chunk is ignored.
    let mut after = ONE_NOTE.to_vec();
    after.extend_from_slice(b"\x00\x90");
    assert_eq!(parse(&file(&[&after], 0), "a.mid").unwrap().notes.len(), 1);
}

#[test]
fn running_status_stays_inside_its_track() {
    // Running status inside one track, also across a meta event.
    let running = b"\0\x90\x3c\x40\0\xff\x01\x01x\0\x3e\x40\x60\x3c\0\0\x3e\0\0\xff\x2f\0";
    let song = parse(&file(&[running], 0), "a.mid").unwrap();
    assert_eq!(song.notes.len(), 2);
    // The second track cannot inherit the first track's status.
    let orphan = b"\0\x3e\x40\x60\x3e\0\0\xff\x2f\0";
    let message = err(&file(&[running, orphan], 1));
    assert!(
        message.contains("Statut MIDI manquant dans la piste 2"),
        "{message}"
    );
    // Nor can data follow a SysEx message without a new status.
    let sysex = b"\0\x90\x3c\x40\0\xf0\x02\x7e\xf7\0\x3c\0\0\xff\x2f\0";
    assert!(err(&file(&[sysex], 0)).contains("piste 1"));
    // A track opening with a data byte is refused too.
    assert!(err(&file(&[orphan], 0)).contains("Statut MIDI manquant"));
}

/// Deterministic mutation fuzzing of the SMF/RMI parser: no panic, finite
/// durations and bounded run time.
#[test]
fn parser_fuzz_never_panics_and_stays_bounded() {
    let running = b"\0\x90\x3c\x40\0\xff\x01\x01x\0\x3e\x40\x60\x3c\0\0\x3e\0\0\xff\x2f\0";
    let tempo = b"\0\xff\x51\x03\x07\xa1\x20\0\xff\x58\x04\x03\x02\x18\x08\x30\xb0\x40\x7f\x10\xe0\0\x40\x30\xc0\x05\0\xf0\x03\x7e\x7f\xf7\0\xff\x2f\0";
    let seeds = [
        file(&[ONE_NOTE], 0),
        file(&[running, tempo, b""], 1),
        file(&[tempo, ONE_NOTE, running], 2),
        rmid(&file(&[ONE_NOTE, tempo], 1), true),
        file_with_division(&[ONE_NOTE, running], 1, 0xe728),
        file_with_division(&[tempo], 0, 1),
    ];
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let started = std::time::Instant::now();
    let mut accepted = 0;
    for _ in 0..3000 {
        let mut bytes = seeds[next() as usize % seeds.len()].clone();
        for _ in 0..1 + next() % 6 {
            let len = bytes.len().max(1);
            let at = next() as usize % len;
            let value = match next() % 6 {
                0 => 0,
                1 => 0x7f,
                2 => 0x80,
                3 => 0xff,
                _ => next() as u8,
            };
            match next() % 5 {
                0 if !bytes.is_empty() => bytes[at] = value,
                1 if !bytes.is_empty() => bytes[at] ^= 1 << (next() % 8),
                2 => bytes.insert(at.min(bytes.len()), value),
                3 if !bytes.is_empty() => {
                    bytes.remove(at);
                }
                _ => bytes.truncate(at),
            }
        }
        if let Ok(song) = parse(&bytes, "fuzz.mid") {
            accepted += 1;
            assert!(song.duration.is_finite());
            // Each bounded event gap consumes input; the cumulative duration
            // can exceed one gap, but remains bounded by the input length.
            assert!(song.duration >= 0.);
            assert!(song.duration <= MAX_EVENT_GAP_SECONDS * (bytes.len() as f64 + 1.) + 1.);
            assert!(
                song.notes
                    .iter()
                    .all(|n| n.start.is_finite() && n.end >= n.start)
            );
        }
        let _ = parse_metadata(&bytes);
        let _ = score_timing(&bytes);
        let _ = beat_grid(&bytes);
        let _ = measure_grid(&bytes);
    }
    assert!(accepted > 0, "mutations should keep some files valid");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}
